//! SQLite-backed EventStore. A single connection behind a mutex serializes
//! writes, so concurrent appenders queue instead of deadlocking on the
//! lock-upgrade (SQLITE_BUSY) class. Per-stream revisions and a `UNIQUE(stream,
//! revision)` index give optimistic concurrency; `$all` is `ORDER BY position`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use rigger_domain::contextgraph::TYPE_DECISION_MADE;
use rigger_domain::questions::{concerns_a_question, RECORD_KEYS};
use rigger_domain::quoting::single_quoted;
use rigger_domain::run::stamp::Stamp;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::sqlite::{open_connection, open_read_only, truncate_log};

use super::{
    blocks::{self, Sealed},
    frame::WINDOW_LOG,
    from_nanos, to_nanos, AliasHistory, Appended, ContentIdentity, Direction, Error, Event,
    EventBatchSink, EventStore, ExpectedRevision, FactIdentity, Filter, GroupHead, Place, Position,
    Revision, Subscription, TypeSelection, META_GROUP, NO_STREAM,
};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
  position    INTEGER PRIMARY KEY AUTOINCREMENT,
  stream      TEXT NOT NULL,
  type        TEXT NOT NULL,
  id          TEXT NOT NULL,
  data        BLOB NOT NULL,
  meta        TEXT NOT NULL,
  valid_from  INTEGER NOT NULL,
  recorded_at INTEGER NOT NULL,
  revision    INTEGER NOT NULL,
  UNIQUE(stream, revision)
);
CREATE INDEX IF NOT EXISTS idx_events_stream ON events(stream);
CREATE INDEX IF NOT EXISTS idx_events_stream_type ON events(stream, type, position);
";

/// The mark of a file whose record moved onto `server`: the one row that names it, and the trigger that
/// refuses each event with the words `refusal`, whichever process appends it, one that opened the file
/// before the mark or one built before there was a mark included.
fn moved_mark_sql(server: &str, refusal: &str) -> String {
    format!(
        "CREATE TABLE moved (server TEXT NOT NULL);
         INSERT INTO moved VALUES ({});
         CREATE TRIGGER moved_takes_no_record BEFORE INSERT ON events
         BEGIN SELECT RAISE(ABORT, {}); END;",
        single_quoted(server, SQL_ESCAPED_QUOTE),
        single_quoted(refusal, SQL_ESCAPED_QUOTE)
    )
}

/// The boundary lookup behind [`EventStore::last_position`]: one seek of
/// `idx_events_stream_type` to the stream-and-type run's highest position.
const LAST_POSITION_SQL: &str =
    "SELECT revision FROM events WHERE stream = ?1 AND type = ?2 ORDER BY position DESC LIMIT 1";

/// The expression the group index and the group lookup both name: the [`META_GROUP`] entry of a
/// row's `meta` as [`key_expr`] reads it, and NULL for a row whose `meta` is not JSON - so a row a
/// broken writer left undecodable is simply not indexed, never an error that fails every later
/// write or the open that creates the index.
fn group_expr() -> String {
    format!(
        "CASE WHEN json_valid(meta) THEN {} END",
        key_expr(META_GROUP)
    )
}

/// The group index behind [`EventStore::latest_in_group`] (spec 101) and [`EventStore::read_group`]:
/// a PARTIAL expression index over the stream and [`group_expr`], holding only the rows that carry a
/// group, created with the schema. Each query's `WHERE` is [`in_group`], which names the identical
/// expression, so the planner seeks it.
fn group_index_sql() -> String {
    let group = group_expr();
    format!(
        "CREATE INDEX IF NOT EXISTS idx_events_group ON events(stream, {group}, position) \
         WHERE {group} IS NOT NULL"
    )
}

/// The rows of the stream `?1` that carry the group `?2`, found by the group index.
fn in_group() -> String {
    let group = group_expr();
    format!(
        "events INDEXED BY idx_events_group \
         WHERE stream = ?1 AND {group} = ?2 AND {group} IS NOT NULL"
    )
}

/// The group lookup: one seek of `idx_events_group` to the group's highest position, handing back
/// the row's position, type and metadata - never its data.
fn latest_in_group_sql() -> String {
    format!(
        "SELECT position, type, meta FROM {} ORDER BY position DESC LIMIT 1",
        in_group()
    )
}

/// The group read: one range of `idx_events_group`, the group's rows past the position `?3`, in log
/// order.
fn read_group_sql() -> String {
    format!(
        "SELECT {COLS} FROM {} AND position > ?3 ORDER BY position",
        in_group()
    )
}

/// The expression the record index and both record reads name, indexed or not: the string under
/// a row's top-level `"id"` key, as SQLite's JSON reads it, and NULL for a data that is not JSON or
/// holds no string id - so a row a broken writer left undecodable is simply not indexed, never an
/// error that fails every later write or the open that creates the index. It agrees with
/// [`super::record_id_of`] on every row a rigger writer makes.
const RECORD_ID_EXPR: &str = "CASE WHEN json_valid(CAST(data AS TEXT)) \
     AND json_type(CAST(data AS TEXT), '$.id') = 'text' \
     THEN json_extract(CAST(data AS TEXT), '$.id') END";

/// The record index behind [`EventStore::read_by_record_id`]: a PARTIAL expression index over the
/// stream and [`RECORD_ID_EXPR`], holding only the rows whose data carries a record id, created
/// with the schema of a new store; a store recorded before it gains it at `rigger setup`
/// ([`Store::index_record_ids`]), and is read without it until then. Its rows go with the events
/// they index. The read's `WHERE` names the identical expression, so the planner seeks it.
fn record_index_sql() -> String {
    format!(
        "CREATE INDEX IF NOT EXISTS idx_events_record ON events(stream, {RECORD_ID_EXPR}, position) \
         WHERE {RECORD_ID_EXPR} IS NOT NULL"
    )
}

/// The filter the question index and both reads of the records of questions name, indexed or not:
/// a `DecisionMade` whose data is a JSON object holding one of [`RECORD_KEYS`] at its top, whatever
/// value it holds, a null or a repeated key's included - so it admits every event
/// [`concerns_a_question`] accepts, which decides among them. A row whose data is not JSON is not
/// admitted, never an error that fails a later write or the statement that creates the index.
fn question_filter() -> String {
    let held = RECORD_KEYS.map(|key| format!("json_type(CAST(data AS TEXT), '$.{key}')"));
    format!(
        "type = {} AND CASE WHEN json_valid(CAST(data AS TEXT)) THEN COALESCE({}) END IS NOT NULL",
        single_quoted(TYPE_DECISION_MADE, SQL_ESCAPED_QUOTE),
        held.join(", ")
    )
}

/// The question index behind [`EventStore::read_question_records`]: a PARTIAL index over the stream
/// holding only the rows [`question_filter`] admits, given to a store as the record index is
/// ([`record_index_sql`]).
fn question_index_sql() -> String {
    format!(
        "CREATE INDEX IF NOT EXISTS idx_events_question ON events(stream, position) WHERE {}",
        question_filter()
    )
}

/// The read of the stream's rows [`question_filter`] admits, in log order - one search of
/// `idx_events_question` when the store holds it, else the same filter over the stream's decisions,
/// so the two cannot answer apart.
fn question_read_sql(indexed: bool) -> String {
    let index = if indexed {
        "idx_events_question"
    } else {
        "idx_events_stream_type"
    };
    format!(
        "SELECT {COLS} FROM events INDEXED BY {index} WHERE stream = ?1 AND {} ORDER BY position",
        question_filter()
    )
}

/// Whether the schema of `conn`'s file holds a table, a view or an index named `name`.
pub(super) fn holds(conn: &Connection, name: &str) -> Result<bool, Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = ?1)",
        params![name],
        |r| r.get(0),
    )
    .map_err(be)
}

/// The id `e` is written under: its own, or a fresh one where it has none.
fn id_of(e: &Event) -> std::borrow::Cow<'_, str> {
    match e.id.is_empty() {
        true => super::ids::new_id().into(),
        false => (&*e.id).into(),
    }
}

const COLS: &str = "position, stream, type, id, data, meta, valid_from, recorded_at, revision";

/// The record read: the stream's events holding the record id `?2`, of the types bound from `?3`
/// on, in log order - one seek of `idx_events_record` when the store holds it, else the same
/// filter on the same [`RECORD_ID_EXPR`] over the stream's rows, so the two cannot answer apart.
fn record_read_sql(types: usize, indexed: bool) -> String {
    let binds = (0..types)
        .map(|i| format!("?{}", i + 3))
        .collect::<Vec<_>>()
        .join(", ");
    let index = if indexed {
        "INDEXED BY idx_events_record "
    } else {
        ""
    };
    format!(
        "SELECT {COLS} FROM events {index}\
         WHERE stream = ?1 AND {RECORD_ID_EXPR} = ?2 AND {RECORD_ID_EXPR} IS NOT NULL \
         AND type IN ({binds}) ORDER BY position"
    )
}

/// The global read behind [`EventStore::read_all`] in `dir`: the events past position `?1`
/// (exclusive) whose stream matches the slice pattern `?2`, in log order.
fn all_sql(dir: Direction) -> String {
    format!(
        "SELECT {COLS} FROM events WHERE position > ?1 AND stream LIKE ?2 ORDER BY position {}",
        direction_sql(dir)
    )
}

/// THE PAGE behind [`EventStore::read_all_page`] (spec 124): the forward global read cut at `?3`
/// rows - one range seek of the position key that stops at the page's last row, so a page past a
/// long run of events reads the page and never the run.
fn page_sql() -> String {
    format!("{} LIMIT ?3", all_sql(Direction::Forward))
}

/// The head behind [`EventStore::log_head`]: the AUTOINCREMENT sequence's row for `events`, the
/// highest position the table has issued. Deleting the top event leaves the row standing, and a
/// table that has issued no position has no row.
const LOG_HEAD_SQL: &str = "SELECT seq FROM sqlite_sequence WHERE name = 'events'";

/// The last position the log `conn` opened has handed out, or `None` for a log that has handed out
/// none ([`LOG_HEAD_SQL`]).
fn head_of(conn: &Connection) -> Result<Option<Position>, Error> {
    let seq: Option<i64> = conn
        .query_row(LOG_HEAD_SQL, [], |r| r.get(0))
        .optional()
        .map_err(be)?;
    Ok(seq.map(|seq| seq as Position))
}

/// Which file of a log and archive pair a fault is of ([`is_the_logs_archive`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairFile {
    Log,
    Archive,
}

/// Whether the episode archive file `archive` is that of the log file `log` (spec 315), judged over
/// the two whole files, every stream in them. It is not where it holds a row past the last position
/// the log has handed out ([`head_of`]), so a move that emptied the log's top changes nothing, or
/// where the two hold events of different ids at one position. An archive that holds no record, one with
/// no table included, is any log's; a log file that is not there has handed out no position. Of a sealed
/// archive (spec 237) the sealed positions and ids are read, and no block. The error is of the file it
/// names, the archive or the log, which cannot be opened or read.
///
/// Neither file is written, and none is created ([`open_read_only`]). The archive's newest position is
/// read before the log's head, so an append or a move between the two reads makes no archive look
/// foreign to its own log.
pub fn is_the_logs_archive(log: &str, archive: &str) -> Result<bool, (PairFile, Error)> {
    let of_archive = |e| (PairFile::Archive, be(e));
    let of_log = |e| (PairFile::Log, be(e));
    let archived = open_read_only(archive).map_err(of_archive)?;
    let unread = |e| (PairFile::Archive, e);
    let records = if blocks::is_sealed(&archived).map_err(unread)? {
        blocks::SEALED
    } else if holds(&archived, "events").map_err(unread)? {
        "events"
    } else {
        return Ok(true);
    };
    let newest = format!("SELECT MAX(position) FROM {records}");
    let newest: Option<i64> = archived
        .query_row(&newest, [], |r| r.get(0))
        .map_err(of_archive)?;
    let Some(newest) = newest else {
        return Ok(true);
    };
    if matches!(std::path::Path::new(log).try_exists(), Ok(false)) {
        return Ok(false);
    }
    let conn = open_read_only(log).map_err(of_log)?;
    let head = head_of(&conn).map_err(|e| (PairFile::Log, e))?;
    if head.is_none_or(|head| head < newest as Position) {
        return Ok(false);
    }
    conn.execute("ATTACH DATABASE ?1 AS archive", params![archive])
        .map_err(of_archive)?;
    let no_other_event = format!(
        "SELECT NOT EXISTS (SELECT 1 FROM archive.{records} a JOIN main.events l \
         ON l.position = a.position WHERE l.id <> a.id)"
    );
    conn.query_row(&no_other_event, [], |r| r.get(0))
        .map_err(|e| {
            // The join reads both files: the fault is the log's where the log's ids do not read alone.
            let ids = "SELECT MAX(LENGTH(id)) FROM main.events NOT INDEXED";
            match conn.query_row(ids, [], |r| r.get::<_, Option<i64>>(0)) {
                Err(fault) => of_log(fault),
                Ok(_) => of_archive(e),
            }
        })
}

/// The episode archive file `path` as an event store that is only read: a sealed one ([`Sealed`]), of
/// whose blocks those alone are opened that may hold a record of `run` or one naming no run, where a run
/// is given; or one from before the blocks, which holds a row for each record, every one handed over
/// whatever `run` is. Neither writes a record to the file. A file with no table holds no record, and
/// stays as it is.
pub fn open_archive(path: &str, run: Option<&str>) -> Result<Box<dyn EventStore>, Error> {
    let archive = open_read_only(path).map_err(be)?;
    if a_row_each(&archive)? {
        return Ok(Box::new(Store::open(path)?));
    }
    Ok(Box::new(Sealed::of(archive, run)?))
}

/// Whether the archive `archive` holds a row for each record, as one from before the blocks does.
fn a_row_each(archive: &Connection) -> Result<bool, Error> {
    Ok(holds(archive, "events")? && !blocks::is_sealed(archive)?)
}

/// Whether more of `conn`'s file is free than used.
fn mostly_free(conn: &Connection) -> Result<bool, Error> {
    let pages = |of: &str| -> Result<i64, Error> {
        let pragma = format!("PRAGMA {of}");
        conn.query_row(&pragma, [], |r| r.get(0)).map_err(be)
    };
    Ok(pages("freelist_count")? * 2 > pages("page_count")?)
}

/// Where a typed read from revision `?2` starts in the log: the position of the stream's first
/// event at or above that revision - one seek of the `(stream, revision)` index.
const TYPED_READ_START_SQL: &str =
    "SELECT position FROM events WHERE stream = ?1 AND revision >= ?2 \
     ORDER BY revision ASC LIMIT 1";

/// The typed read behind [`EventStore::read_stream_typed`] for `selection`, from the log position
/// `?2`, with the named types bound from `?3` on: `Only` seeks `idx_events_stream_type` once per
/// named type, so its cost is the selected events alone; `Except` walks the stream from `?2` on
/// the stream index and refuses the named types in the query, so a refused row never leaves the
/// store. Both hand back log (position) order.
fn typed_read_sql(selection: TypeSelection) -> String {
    let (types, index, op) = match selection {
        TypeSelection::Only(types) => (types, "INDEXED BY idx_events_stream_type ", "IN"),
        TypeSelection::Except(types) => (types, "", "NOT IN"),
    };
    let binds = (0..types.len())
        .map(|i| format!("?{}", i + 3))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "SELECT {COLS} FROM events {index}WHERE stream = ?1 AND position >= ?2 \
         AND type {op} ({binds}) ORDER BY position ASC"
    )
}

/// Where [`Store::read_live_selection`] hands each batch of the selection, with the stream's last
/// position - each row an [`Event`], or what another reader of the selection reads of it.
pub type SelectionSink<'s, T = Event> = dyn FnMut(&[T], Position) -> Result<(), Error> + 's;

/// Store is the SQLite-backed EventStore. The connection is shared (Arc) so a
/// subscription's polling thread reads the same database the writers append to.
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl Store {
    /// Open (creating if needed) the store at path. Use ":memory:" in tests.
    ///
    /// A new store is created with the record index and the question index in the transaction that
    /// creates its table; an existing one is never given either here ([`Store::index_record_ids`],
    /// [`Store::index_questions`]), so an open of a store that holds its table writes nothing the
    /// store did not already hold.
    pub fn open(path: &str) -> Result<Self, Error> {
        let mut conn = open_connection(path).map_err(be)?;
        if holds(&conn, "events")? {
            conn.execute_batch(SCHEMA).map_err(be)?;
            conn.execute_batch(&group_index_sql()).map_err(be)?;
        } else {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(be)?;
            tx.execute_batch(SCHEMA).map_err(be)?;
            tx.execute_batch(&group_index_sql()).map_err(be)?;
            tx.execute_batch(&record_index_sql()).map_err(be)?;
            tx.execute_batch(&question_index_sql()).map_err(be)?;
            tx.commit().map_err(be)?;
        }
        Ok(Store {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Whether the store holds the record index behind [`EventStore::read_by_record_id`].
    pub fn has_record_index(&self) -> Result<bool, Error> {
        holds(&self.conn.lock().unwrap(), "idx_events_record")
    }

    /// Index the record ids of every event the store holds, when it does not yet: one write
    /// transaction reading every row's data, which `rigger setup` runs on a store recorded before
    /// the index once no run is live. A record read answers the same without it, filtering the
    /// stream's rows on the same expression the index holds.
    pub fn index_record_ids(&self) -> Result<(), Error> {
        (self.conn.lock().unwrap())
            .execute_batch(&record_index_sql())
            .map_err(be)
    }

    /// Whether the store holds the question index behind [`EventStore::read_question_records`].
    pub fn has_question_index(&self) -> Result<bool, Error> {
        holds(&self.conn.lock().unwrap(), "idx_events_question")
    }

    /// Index the records of questions the store holds, when it does not yet, as
    /// [`Store::index_record_ids`] does the record ids: one write transaction reading every
    /// decision's data. A read of those records answers the same without it, from the stream's
    /// decisions.
    pub fn index_questions(&self) -> Result<(), Error> {
        (self.conn.lock().unwrap())
            .execute_batch(&question_index_sql())
            .map_err(be)
    }

    /// Whether the log holds the event of this id at this position, in whichever stream: one seek of the
    /// position, which hands back no event. Since an id is one event's own and a log only grows, a reader
    /// whose last event is held so reads on in the log it was reading, and one whose is not has another
    /// before it, or an earlier copy put back.
    pub fn holds_event(&self, (position, id): &Place) -> Result<bool, Error> {
        let held = "SELECT EXISTS(SELECT 1 FROM events WHERE position = ?1 AND id = ?2)";
        (self.conn.lock().unwrap())
            .query_row(held, params![*position as i64, id], |r| r.get(0))
            .map_err(be)
    }

    /// Whether the log holds the event of this id at this position, or held it until `rigger reset --runs` moved
    /// it: the log has issued that position, and no event stands there. Another event there is another log's, as
    /// a log that has not come so far is.
    pub fn has_held_event(&self, place: &Place) -> Result<bool, Error> {
        if self.holds_event(place)? {
            return Ok(true);
        }
        let conn = self.conn.lock().unwrap();
        let another = "SELECT EXISTS(SELECT 1 FROM events WHERE position = ?1)";
        let is_another: bool = conn
            .query_row(another, params![place.0 as i64], |r| r.get(0))
            .map_err(be)?;
        Ok(!is_another && head_of(&conn)?.is_some_and(|head| head >= place.0))
    }

    /// Whether any stream whose name starts with `prefix` holds an event. An EXACT
    /// prefix comparison (`substr(stream, 1, length(prefix)) = prefix`), never a `LIKE`
    /// pattern, so a prefix carrying SQL wildcards (`_` / `%` - e.g. a project namespace
    /// derived from a directory basename such as `my_repo`) matches literally rather than
    /// as a wildcard. This is a store-level maintenance read: the spec-09 identity
    /// migration uses it to decide whether a project namespace is populated.
    pub fn has_stream_prefix(&self, prefix: &str) -> Result<bool, Error> {
        let conn = self.conn.lock().unwrap();
        let present: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE substr(stream, 1, length(?1)) = ?1)",
                params![prefix],
                |r| r.get(0),
            )
            .map_err(be)?;
        Ok(present != 0)
    }

    /// Rename every stream whose name starts with `from` to the same name with `from`
    /// replaced by `to`, in place, returning the number of DISTINCT streams moved. A
    /// store-level maintenance operation (the spec-09 identity migration): it moves a
    /// project's whole history from one namespace to another while preserving each
    /// event's position, revision, and payload. The prefix comparison is exact (not
    /// `LIKE`), and the caller guarantees the `to` namespace is empty, so the
    /// `UNIQUE(stream, revision)` index never collides. Renaming when nothing matches
    /// `from` moves nothing and returns 0 (idempotent shape).
    pub fn rename_stream_prefix(&self, from: &str, to: &str) -> Result<usize, Error> {
        let mut guard = self.conn.lock().unwrap();
        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let renamed: i64 = tx
            .query_row(
                "SELECT COUNT(DISTINCT stream) FROM events WHERE substr(stream, 1, length(?1)) = ?1",
                params![from],
                |r| r.get(0),
            )
            .map_err(be)?;
        tx.execute(
            "UPDATE events SET stream = ?2 || substr(stream, length(?1) + 1) \
             WHERE substr(stream, 1, length(?1)) = ?1",
            params![from, to],
        )
        .map_err(be)?;
        tx.commit().map_err(be)?;
        Ok(renamed as usize)
    }

    /// How many rows of the derived types ([`crate::retention::DERIVED_TYPES`]) `stream` holds:
    /// the rows [`Store::delete_derived`] deletes, read through the same predicate
    /// ([`typed_rows`]), so the count never drifts from the delete. `stream` is one stream's
    /// whole name, matched exactly: a stream whose name only starts with it is never counted. It
    /// writes nothing.
    pub fn count_derived(&self, stream: &str) -> Result<usize, Error> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM events WHERE {}",
                    typed_rows(&crate::retention::DERIVED_TYPES)
                ),
                params![stream],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n as usize)
            .map_err(be)
    }

    /// Delete every row of the derived types `stream` holds ([`typed_rows`]), in one immediate
    /// transaction, and answer how many: the code store re-derives each of them from the tree, so
    /// no fold reads one and nothing derived is kept. A failure rolls the whole of it back. Every
    /// other row keeps its position, stream, revision and bytes; deleting from a stream leaves
    /// holes in its revisions, which [`Store::append`] tolerates (see the comment there).
    pub fn delete_derived(&self, stream: &str) -> Result<usize, Error> {
        let mut guard = self.conn.lock().unwrap();
        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let deleted = tx
            .execute(
                &format!(
                    "DELETE FROM events WHERE {}",
                    typed_rows(&crate::retention::DERIVED_TYPES)
                ),
                params![stream],
            )
            .map_err(be)?;
        tx.commit().map_err(be)?;
        Ok(deleted)
    }

    /// Move `project`'s episodic rows ([`crate::retention::EPISODIC_TYPES`]) of `stream` at the
    /// positions `ended` out of the log into the sqlite file `archive`, which seals them into compressed
    /// blocks ([`blocks::seal`], spec 237) under the bare name `stream`, and answer how many moved of how
    /// many were due (spec 143, THE MOVE): a position of another type, stream or project is passed over.
    /// Nothing due answers zero of zero and creates no file.
    ///
    /// TWO ORDERED COMMITS, since sqlite commits each write-ahead-logged file of a transaction
    /// alone: the due rows are sealed in one transaction of the archive's own connection, each block
    /// read back before the one it takes the place of is removed; then an immediate one of the log's,
    /// with the archive attached, deletes each due row sealed at its position with its id, counted as
    /// moved. Stopped anywhere, each due row is in the log, in the archive or in both, the blocks are
    /// those of before or all of the new ones, and a rerun completes the move, sealing no row twice. It
    /// first finds each due row sealed before in the block that holds it, as the log holds it; where one
    /// does not read there, it is an error, with both files as they were. An archive record the move did
    /// not seal at a due row's position keeps that row in the log, so `moved` falls short of `due`. The
    /// archive is detached on every path, the error paths included.
    ///
    /// An archive from before the blocks, with a row for each record, is sealed in the same transaction
    /// as the due rows, and where no row is due too. It gives its space back once most of it is free
    /// ([`mostly_free`]), which the file says and not the caller, so a stop before that, or a failure of
    /// it, is made good by the next move. That failure is no error of the move, whose commits both stand:
    /// it is said beside what moved ([`Archived::compaction_error`]). A block taken in frees no more than
    /// it fills, so no other move rewrites the file.
    pub fn archive_episodes(
        &self,
        archive: &str,
        project: &str,
        stream: &str,
        ended: &[Position],
    ) -> Result<Archived, Error> {
        self.archive_episodes_compacting_with(archive, project, stream, ended, compact_in_place)
    }

    /// [`Store::archive_episodes`] with its compacting step injected, as
    /// [`Store::reclaim_space_compacting_with`] has it and for the same reason; production passes
    /// [`compact_in_place`] alone.
    fn archive_episodes_compacting_with(
        &self,
        archive: &str,
        project: &str,
        stream: &str,
        ended: &[Position],
        compact: impl FnOnce(&Connection) -> Result<Compaction, Error>,
    ) -> Result<Archived, Error> {
        let scoped = super::namespace::Namespaced::scoped_name(project, stream);
        let due_rows = format!(
            "{} AND position IN (SELECT value FROM json_each(?2))",
            typed_rows(&crate::retention::EPISODIC_TYPES)
        );
        let ended = serde_json::to_string(ended).map_err(be)?;
        let mut guard = self.conn.lock().unwrap();
        let any_due = format!("SELECT EXISTS (SELECT 1 FROM events WHERE {due_rows})");
        let any_due: bool = guard
            .query_row(&any_due, params![scoped, ended], |r| r.get(0))
            .map_err(be)?;
        if !any_due && !is_unfinished(archive)? {
            return Ok(Archived::default());
        }
        let mut sealing = open_connection(archive).map_err(be)?;
        let due = format!(
            "SELECT {} FROM events WHERE {due_rows} ORDER BY position",
            COLS.replacen("stream", "?3", 1)
        );
        let due = seal_rows(&mut sealing, &guard, &due, params![scoped, ended, stream])?;
        guard
            .execute("ATTACH DATABASE ?1 AS archive", params![archive])
            .map_err(be)?;
        let moved = delete_sealed(&mut guard, &due_rows, &scoped, &ended);
        let detached = guard.execute_batch("DETACH DATABASE archive").map_err(be);
        let moved = moved?;
        detached?;
        let compacted = mostly_free(&sealing).and_then(|free| match free {
            true => compact(&sealing).map(drop),
            false => Ok(()),
        });
        Ok(Archived {
            moved,
            due,
            compaction_error: compacted.err().map(|e| e.to_string()),
        })
    }

    /// Hold this store's file for a move of its record (spec 217): until [`Store::moved_onto`], or until
    /// this store is dropped, which leaves the file as it was, no other connection writes to it. Each
    /// still reads it, and so does this one, but for the reads made in a transaction of their own
    /// ([`EventStore::read_stream_batched`], [`Store::read_live_selection`]): the hold is one, and no
    /// other opens inside it.
    pub fn hold_for_a_move(&self) -> Result<(), Error> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").map_err(be)
    }

    /// Mark the file held by [`Store::hold_for_a_move`], whose whole record is on `server` now, as one
    /// that takes no more events ([`moved_mark_sql`]), and let go of it, in one commit: what waited to
    /// write to it is refused, with the words `refusal`. A file marked before keeps its mark. No event of
    /// it changes. A file that is not held is refused, and left as it is.
    pub fn moved_onto(&self, server: &str, refusal: &str) -> Result<(), Error> {
        let marked = self.moved_to()?.is_some();
        let conn = self.conn.lock().unwrap();
        if conn.is_autocommit() {
            let unheld = "a file is marked as moved only while it is held for the move";
            return Err(Error::Backend(unheld.into()));
        }
        if !marked {
            let mark = moved_mark_sql(server, refusal);
            conn.execute_batch(&mark).map_err(be)?;
        }
        conn.execute_batch("COMMIT").map_err(be)
    }

    /// The server the record of this store's file moved onto, as [`Store::moved_onto`] was told it;
    /// `None` for a file that still takes events.
    pub fn moved_to(&self) -> Result<Option<String>, Error> {
        let conn = self.conn.lock().unwrap();
        if !holds(&conn, "moved")? {
            return Ok(None);
        }
        conn.query_row("SELECT server FROM moved", [], |r| r.get(0))
            .optional()
            .map_err(be)
    }

    /// The bytes this store's log occupies on disk: the main file plus its write-ahead log, which
    /// is where a WAL-mode database's most recent pages live until a checkpoint folds them back.
    /// Counting only the main file would report a reclamation over a log whose `-wal` had just
    /// grown by more than the file shrank. `None` for a database with no file behind it
    /// (`:memory:`, a temporary database): there are no bytes on disk to measure.
    ///
    /// A file that is not there counts as zero rather than failing: the `-wal` does not exist
    /// before the first write and is deleted on a clean close, and neither absence is an error
    /// about the space the log occupies.
    pub fn bytes_on_disk(&self) -> Option<u64> {
        let guard = self.conn.lock().unwrap();
        let db = guard.path().filter(|p| !p.is_empty())?;
        let len = |p: &str| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        Some(len(db) + len(&format!("{db}-wal")))
    }

    /// Reclaim on disk the space the log's file is holding free, and report the bytes the log
    /// lost against `on_disk_before`: the size ([`Store::bytes_on_disk`]) the caller measured
    /// BEFORE its own transaction opened, so the figure spans the whole command and is the one an
    /// operator reproduces by measuring the log either side of it. A page count is no substitute:
    /// it is the database's LOGICAL size, it counts pages living only in an un-checkpointed
    /// `-wal`, and a figure computed from it can name a reclamation over a file that grew.
    ///
    /// It returns a [`Reclamation`], never a `Result`, because it runs AFTER its caller's commit:
    /// the caller's change is durable whatever happens here, so a step that fails is NAMED in the
    /// report rather than returned as an error about a log that was in fact changed.
    ///
    /// WHETHER THE FILE IS REWRITTEN IS DECIDED BY THE FILE, never by what the caller deleted
    /// (see [`compact_in_place`]). A file holding no free page is left exactly as it stands
    /// rather than rewritten in full to reclaim nothing; a file holding free pages is reclaimed
    /// whoever freed them, which is what makes calling this again the remedy for a reclamation
    /// that failed. The copy the rewrite stages is held in the process's memory, never in a
    /// temporary directory, so a crash leaves nothing behind to reap.
    pub fn reclaim_space(&self, on_disk_before: Option<u64>) -> Reclamation {
        self.reclaim_space_compacting_with(on_disk_before, compact_in_place)
    }

    /// [`Store::reclaim_space`] with its compacting step INJECTED.
    ///
    /// The seam exists because that step's real failures - too little memory for the copy the
    /// rewrite stages, a writer holding the file past the busy timeout - are properties of the
    /// machine, not of this code, so the only way to pin what a reclamation reports WITH a failure
    /// is to hand it one. Production has exactly one implementation ([`compact_in_place`]) and
    /// the public entry point above passes it; nothing chooses.
    fn reclaim_space_compacting_with(
        &self,
        on_disk_before: Option<u64>,
        compact: impl FnOnce(&Connection) -> Result<Compaction, Error>,
    ) -> Reclamation {
        // The connection is released as soon as the step returns, so the after-size below is
        // read through the same `bytes_on_disk` the caller's before was.
        let outcome = compact(&self.conn.lock().unwrap());
        let on_disk_measured = on_disk_before.is_some();
        match outcome {
            // Nothing to reclaim, nothing rewritten: zero bytes is the MEASUREMENT here, not a
            // measurement that could not be taken - but only where a FILE existed to measure.
            // A database with no file behind it has no reading to report, and a `Some(0)`
            // beside `on_disk_measured: false` would claim a measurement the flag denies.
            Ok(Compaction::Skipped) => Reclamation {
                reclaimed_bytes: on_disk_before.map(|_| 0),
                compaction_ran: false,
                on_disk_measured,
                compaction_error: None,
            },
            // The rewrite ran and its result is on disk NOW, so the caller's before and the
            // after taken here bracket the whole command: their difference is what the log lost.
            Ok(Compaction::Landed) => Reclamation {
                reclaimed_bytes: on_disk_before
                    .zip(self.bytes_on_disk())
                    .map(|(before, after)| before.saturating_sub(after)),
                compaction_ran: true,
                on_disk_measured,
                compaction_error: None,
            },
            // The rewrite ran but its result has NOT landed: the freed frames are still in the
            // write-ahead log, so any difference measured now is between two states of a move
            // that has not finished. Unmeasured is the honest report.
            Ok(Compaction::Pending) => Reclamation {
                reclaimed_bytes: None,
                compaction_ran: true,
                on_disk_measured,
                compaction_error: None,
            },
            Err(e) => Reclamation {
                reclaimed_bytes: None,
                compaction_ran: true,
                on_disk_measured,
                compaction_error: Some(e.to_string()),
            },
        }
    }

    /// Stream the LIVE SELECTION of `stream_prefix` + `stream` after position `after` (spec 101):
    /// every non-derived event, and of the derived index each identity's latest generation at the
    /// latest recording of each key, its valid-time carried back to the earliest the fact has
    /// held without a break - the rows the one selection, [`plan_derived_prune`], keeps over the
    /// same `stream_prefix`.
    ///
    /// The stream is read ONCE, in position order, and handed to `sink` in batches of at most
    /// `batch` events, never materialized whole; each batch goes with the stream's last position,
    /// so a caller can say how far along it is. The selection and the stream are read inside one
    /// read transaction, so they describe one state of the log, and nothing is written.
    pub fn read_live_selection(
        &self,
        stream_prefix: &str,
        stream: &str,
        identity: &ContentIdentity,
        after: Position,
        batch: usize,
        sink: &mut SelectionSink,
    ) -> Result<(), Error> {
        self.read_live(
            (stream_prefix, stream, identity),
            after,
            batch,
            COLS,
            &|row, carried| {
                let mut e = row_to_event(row)?;
                if let Some(earliest) = carried {
                    e.valid_from = from_nanos(earliest);
                }
                Ok(e)
            },
            sink,
        )
    }

    /// Stream the POSITIONS of the live selection of `stream_prefix` + `stream` (spec 101) - the
    /// selection [`Store::read_live_selection`] hands, read the same way from the same plan, but
    /// the positions alone, never an event's payload - to `sink` in batches of at most `batch`:
    /// what `rigger setup` reads a graph's ledger of folded positions against.
    pub fn read_live_positions(
        &self,
        stream_prefix: &str,
        stream: &str,
        identity: &ContentIdentity,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.read_live(
            (stream_prefix, stream, identity),
            0,
            batch,
            "position",
            &|row, _| row.get::<_, i64>(0).map(|p| p as Position),
            &mut |positions, _| sink(positions),
        )
    }

    /// When the event at `position` was recorded - its store stamp - read by one point lookup of
    /// the position, or none where the store holds no event there: what `rigger setup`'s seeding of
    /// a graph's `caught_up` cursor reads a missing position's age through (spec 124, THE CLOCKS).
    pub fn recorded_at(&self, position: Position) -> Result<Option<SystemTime>, Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT recorded_at FROM events WHERE position = ?1",
            [position as i64],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map(|stamp| stamp.map(from_nanos))
        .map_err(be)
    }

    /// The one reader of a live selection: plan it ([`plan_derived_prune`]) for the
    /// `(stream_prefix, stream, identity)` it names, then read the stream's rows past `after` -
    /// the columns `cols`, the position first - in position order, skip every row the plan sheds,
    /// and hand `sink` each surviving row as `row` reads it, given the earliest valid-time the plan
    /// carries onto it, in batches of at most `batch` with the stream's last position.
    fn read_live<T>(
        &self,
        (stream_prefix, stream, identity): (&str, &str, &ContentIdentity),
        after: Position,
        batch: usize,
        cols: &str,
        row: &dyn Fn(&rusqlite::Row, Option<i64>) -> rusqlite::Result<T>,
        sink: &mut SelectionSink<T>,
    ) -> Result<(), Error> {
        let reasserting = reasserting_types(identity)?;
        let mut guard = self.conn.lock().unwrap();
        let tx = guard.transaction().map_err(be)?;
        let plan = plan_derived_prune(&tx, stream_prefix, identity, &reasserting)?;
        let shed: std::collections::HashSet<i64> = plan.deletes.iter().copied().collect();
        let carried: std::collections::HashMap<i64, i64> = plan.carries.into_iter().collect();
        let stream = format!("{stream_prefix}{stream}");
        let Some(head) = stream_head(&tx, &stream)? else {
            return Ok(());
        };
        let mut stmt = tx
            .prepare(&format!(
                "SELECT {cols} FROM events WHERE stream = ?1 AND position > ?2 ORDER BY position"
            ))
            .map_err(be)?;
        let rows = stmt
            .query_map(params![stream, after as i64], |r| {
                let position: i64 = r.get(0)?;
                if shed.contains(&position) {
                    return Ok(None);
                }
                row(r, carried.get(&position).copied()).map(Some)
            })
            .map_err(be)?;
        super::in_batches(
            rows.filter_map(|kept| kept.map_err(be).transpose()),
            batch,
            &mut |kept| sink(kept, head),
        )
    }
}

/// THE FORWARD READ: the ONE forward read of a stream this adapter drives - `stream`'s events from
/// revision `from` (inclusive) on, in revision order, handed to `read` as the statement steps, so
/// a caller collects them ([`EventStore::read_stream`]), batches them
/// ([`EventStore::read_stream_batched`]) or polls past a revision a stream subscription has
/// delivered ([`poll_stream`]) and never spells the read a second time. A failure of the read is
/// spelled by `fail`: the interface's error for an interface read, the database's own for a subscription.
fn read_forward<R, E>(
    conn: &Connection,
    stream: &str,
    from: Revision,
    fail: fn(rusqlite::Error) -> E,
    read: impl FnOnce(&mut dyn Iterator<Item = Result<Event, E>>) -> Result<R, E>,
) -> Result<R, E> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLS} FROM events WHERE stream = ?1 AND revision >= ?2 ORDER BY revision"
        ))
        .map_err(fail)?;
    let mut events = stmt
        .query_map(params![stream, from], row_to_event)
        .map_err(fail)?
        .map(|e| e.map_err(fail));
    read(&mut events)
}

/// The position of `stream`'s last event - the head a batched read hands with each batch - or
/// `None` for a stream the store does not hold, which a batched read hands nothing of. Read on the
/// caller's connection, inside the read transaction its rows are read in.
fn stream_head(conn: &Connection, stream: &str) -> Result<Option<Position>, Error> {
    conn.query_row(
        "SELECT MAX(position) FROM events WHERE stream = ?1",
        params![stream],
        |r| r.get::<_, Option<i64>>(0),
    )
    .map(|head| head.map(|position| position as Position))
    .map_err(be)
}

/// THE ONE PREDICATE over the rows of `types` in one stream, its whole name bound as `?1`, the
/// stream matched exactly: the derived rows over [`crate::retention::DERIVED_TYPES`], the episode
/// move's over [`crate::retention::EPISODIC_TYPES`].
fn typed_rows(types: &[&str]) -> String {
    format!(
        "stream = ?1 AND type IN ({})",
        type_list(&types.iter().map(|t| t.to_string()).collect::<Vec<_>>())
    )
}

/// What [`Store::archive_episodes`] did: the rows it deleted from the log once the archive held
/// them (`moved`), of the rows due, counted as it sealed them (`due`), and why the archive's free space
/// could not be given back where that was tried and failed, which the move stands beside and the next
/// reset tries again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Archived {
    pub moved: usize,
    pub due: usize,
    pub compaction_error: Option<String>,
}

/// Whether the archive file `archive` stands and is one a move seals or compacts with no row due.
fn is_unfinished(archive: &str) -> Result<bool, Error> {
    if !std::path::Path::new(archive).is_file() {
        return Ok(false);
    }
    let archive = open_read_only(archive).map_err(be)?;
    Ok(a_row_each(&archive)? || mostly_free(&archive)?)
}

/// The first of [`Store::archive_episodes`]'s commits: seal into the file `archive` is open on each row
/// it holds from before the blocks, then the rows `due` reads of `log`, and answer how many those were.
fn seal_rows(
    archive: &mut Connection,
    log: &Connection,
    due: &str,
    binds: impl rusqlite::Params,
) -> Result<usize, Error> {
    let tx = archive
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(be)?;
    if a_row_each(&tx)? {
        let rows = format!("SELECT {COLS} FROM events ORDER BY position");
        seal_read(&tx, &tx, &rows, [])?;
        tx.execute_batch("DROP TABLE events").map_err(be)?;
    }
    let due = seal_read(&tx, log, due, binds)?;
    tx.commit().map_err(be)?;
    Ok(due)
}

/// Seal what `sql` over `binds` reads of `from` into `archive` a row at a time, and answer how many rows
/// that was. A block is full once it holds what the widest window of its compression reaches back over.
fn seal_read(
    archive: &rusqlite::Transaction,
    from: &Connection,
    sql: &str,
    binds: impl rusqlite::Params,
) -> Result<usize, Error> {
    let mut stmt = from.prepare(sql).map_err(be)?;
    let mut read = 0;
    let rows = stmt.query_map(binds, row_to_event).map_err(be)?;
    let rows = rows.inspect(|_| read += 1).map(|row| row.map_err(be));
    blocks::seal(archive, rows, 1 << WINDOW_LOG)?;
    Ok(read)
}

/// The second of [`Store::archive_episodes`]'s commits, over the log `conn` with the archive attached as
/// `archive`: delete from the log each row of `due_rows` (bound to `scoped` and `ended`) the archive
/// sealed at its position with its id, and answer how many. That a block holds each such row is what the
/// sealing before it found ([`blocks::seal`]). The transaction is over when it returns, whatever it
/// answers, so the caller's detach finds none open.
fn delete_sealed(
    conn: &mut Connection,
    due_rows: &str,
    scoped: &str,
    ended: &str,
) -> Result<usize, Error> {
    let delete = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(be)?;
    let sql = format!(
        "DELETE FROM main.events WHERE {due_rows} AND {}",
        blocks::sealed_at("archive", "events.position", "events.id")
    );
    let moved = delete.execute(&sql, params![scoped, ended]).map_err(be)?;
    delete.commit().map_err(be)?;
    Ok(moved)
}

/// What the live selection sets aside and re-dates, decided by [`plan_derived_prune`].
struct DerivedPrunePlan {
    /// The position of every row the selection sets aside.
    deletes: Vec<i64>,
    /// `(position, earliest valid-time)` of every surviving re-asserting row whose fact was
    /// first recorded earlier than its own valid-time.
    carries: Vec<(i64, i64)>,
}

/// One re-asserted fact's valid-time as the selection walks its recordings newest first: the
/// earliest valid-time of its UNBROKEN run of generations, the run (see [`plan_derived_prune`])
/// it was last met in, and whether an older generation that did not assert it has already ended
/// the run.
struct FactRun {
    earliest: i64,
    run: usize,
    broken: bool,
}

/// The aliases each stream under `stream_prefix` defines, replayed from the log in position order
/// through the policy's own reading of a definition ([`FactIdentity::alias`]).
fn alias_histories(
    conn: &Connection,
    stream_prefix: &str,
    facts: &FactIdentity,
) -> Result<std::collections::HashMap<String, AliasHistory>, Error> {
    let mut stmt = conn
        .prepare(
            "SELECT position, stream, data FROM events
              WHERE type = ?2 AND substr(stream, 1, length(?1)) = ?1
              ORDER BY position",
        )
        .map_err(be)?;
    let mut rows = stmt
        .query(params![stream_prefix, facts.alias_type])
        .map_err(be)?;
    let mut histories: std::collections::HashMap<String, AliasHistory> =
        std::collections::HashMap::new();
    while let Some(row) = rows.next().map_err(be)? {
        let position: i64 = row.get(0).map_err(be)?;
        let stream: String = row.get(1).map_err(be)?;
        let data: Vec<u8> = row.get(2).map_err(be)?;
        if let Some((alias, canonical)) = (facts.alias)(&data) {
            histories
                .entry(stream)
                .or_default()
                .define(position as Position, alias, canonical);
        }
    }
    Ok(histories)
}

/// The types `identity` declares as re-asserting a fact in place - the valid-time partition every
/// act on [`plan_derived_prune`]'s carries needs - refused rather than defaulted when it is
/// undeclared or names a type the policy does not cover. Both failures are silent when they are
/// wrong - a re-dated fact leaves every row looking perfectly intact.
fn reasserting_types(identity: &ContentIdentity) -> Result<Vec<String>, Error> {
    let Some(declared) = identity.reasserting() else {
        return Err(Error::Backend(format!(
            "the live selection: the content-identity policy for {:?} has not declared which \
             of its types re-assert a fact in place (ContentIdentity::with_reasserting_types). \
             Without it the selection cannot know whether a key's EARLIEST recorded valid-time \
             is the one the projection holds, and either default silently re-dates facts. \
             Refusing rather than guessing.",
            identity.types()
        )));
    };
    if let Some(stray) = declared.iter().find(|t| !identity.covers(t)) {
        return Err(Error::Backend(format!(
            "the live selection: the content-identity policy declares {stray:?} as \
             re-asserting, but does not cover that type ({:?}). A declaration naming a type \
             this policy will never select describes some other policy, so it cannot be the \
             partition for this one. Refusing rather than selecting against a declaration that \
             does not fit.",
            identity.types()
        )));
    }
    Ok(identity
        .types()
        .iter()
        .filter(|t| identity.reasserts(t) == Some(true))
        .cloned()
        .collect())
}

/// The ONE live selection of the derived index, shared by the rebuild's read and the migration's
/// choice of the rows it converts: which rows are set aside, and which surviving rows take an
/// earlier valid-time.
///
/// One pass over the covered, keyed rows under `stream_prefix`, NEWEST FIRST, so the first row
/// met for a `(stream, batch identity)` names that identity's LATEST recorded generation
/// ([`ContentIdentity::key_parts`]) and the first row met for a `(stream, type, key)` is that
/// key's latest recording. A row is deleted when its generation is not its identity's latest
/// (a superseded generation: a file that later returns to that content re-emits its batch, so
/// the recording is never needed again), or when a later recording of its exact key exists (the
/// exact-key dedup). A key the policy cannot parse is its own identity, so it is only ever
/// deduplicated, never shed as superseded.
///
/// For the `reasserting` types the fold keeps the EARLIEST valid-time of a fact that has held
/// WITHOUT A BREAK: a newer generation revives each fact its prior generation asserted, and a
/// fact a generation dropped is new again when a later one asserts it. So the walk numbers each
/// identity's RUNS - maximal stretches of recordings of one generation, run 0 the latest - and a
/// surviving row takes the minimum valid-time over the recordings of the same identity asserting
/// the same fact - keyed by the policy's [`FactIdentity`], the fold's own key, with names resolved
/// through the aliases its stream defined before each recording - in consecutive runs from its own,
/// stopping at the first run that does not assert it, and over the earlier recordings of its own
/// exact key in its own run, however their payloads are spelled. That carries a fact every
/// generation re-asserted back to the generation that first asserted it, and never past a
/// generation that dropped it.
fn plan_derived_prune(
    conn: &Connection,
    stream_prefix: &str,
    identity: &ContentIdentity,
    reasserting: &[String],
) -> Result<DerivedPrunePlan, Error> {
    use std::collections::{HashMap, HashSet};
    let key = key_expr(identity.meta_key());
    let types = identity.types();
    let sql = format!(
        "SELECT position, stream, type, {key}, valid_from,
                CASE WHEN type IN ({reasserting}) THEN data END
           FROM events
          WHERE type IN ({covered})
            AND substr(stream, 1, length(?1)) = ?1
            AND {key} IS NOT NULL
          ORDER BY position DESC",
        reasserting = type_list(reasserting),
        covered = type_list(types),
    );
    let mut stmt = conn.prepare(&sql).map_err(be)?;
    let mut rows = stmt.query(params![stream_prefix]).map_err(be)?;
    let aliases = match identity.facts() {
        Some(facts) => alias_histories(conn, stream_prefix, facts)?,
        None => std::collections::HashMap::new(),
    };
    // (stream, identity) -> (latest generation, generation of the run being walked, its number).
    let mut runs: HashMap<(String, String), (String, String, usize)> = HashMap::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    // (stream, type, identity, fact key) -> the fact's run so far.
    type Fact = (String, String, String, Vec<u8>);
    let mut facts: HashMap<Fact, FactRun> = HashMap::new();
    // (stream, type, key) of a surviving re-asserting row -> (its run, the earliest valid-time of
    // the key's recordings in that run): the exact-key carry, blind to how a payload is spelled.
    type Key = (String, String, String);
    let mut keys: HashMap<Key, (usize, i64)> = HashMap::new();
    // position of a surviving re-asserting row -> (its own valid-time, its fact, its key).
    let mut survivors: Vec<(i64, i64, Fact, Key)> = Vec::new();
    let mut plan = DerivedPrunePlan {
        deletes: Vec::new(),
        carries: Vec::new(),
    };
    while let Some(row) = rows.next().map_err(be)? {
        let position: i64 = row.get(0).map_err(be)?;
        let stream: String = row.get(1).map_err(be)?;
        let type_: String = row.get(2).map_err(be)?;
        let content_key: String = row.get(3).map_err(be)?;
        let valid_from: i64 = row.get(4).map_err(be)?;
        let payload: Option<Vec<u8>> = row.get(5).map_err(be)?;
        if !identity.covers(&type_) {
            continue;
        }
        let (batch, generation) = identity
            .key_parts(&content_key)
            .unwrap_or((content_key.as_str(), ""));
        let batch = batch.to_string();
        let walk = runs
            .entry((stream.clone(), batch.clone()))
            .or_insert_with(|| (generation.to_string(), generation.to_string(), 0));
        if walk.1 != generation {
            walk.1 = generation.to_string();
            walk.2 += 1;
        }
        let run = walk.2;
        let superseded = walk.0 != generation;
        let exact = (stream.clone(), type_.clone(), content_key);
        let survives = !superseded && seen.insert(exact.clone());
        if !survives {
            plan.deletes.push(position);
        }
        let fact = payload.and_then(|payload| match identity.facts() {
            Some(facts) => {
                let history = aliases.get(&stream);
                let resolve = |mention: &str| match history {
                    Some(h) => h.resolve(mention, position as Position),
                    None => mention.to_string(),
                };
                (facts.fact)(&type_, &payload, &resolve)
            }
            None => Some(payload),
        });
        if let Some(fact) = fact {
            if let Some((key_run, earliest)) = keys.get_mut(&exact) {
                if *key_run == run {
                    *earliest = (*earliest).min(valid_from);
                }
            }
            let fact_key = (stream, type_, batch, fact);
            let fact = facts.entry(fact_key.clone()).or_insert(FactRun {
                earliest: valid_from,
                run,
                broken: false,
            });
            fact.broken |= run > fact.run + 1;
            if !fact.broken {
                fact.earliest = fact.earliest.min(valid_from);
                fact.run = run;
            }
            if survives {
                keys.insert(exact.clone(), (run, valid_from));
                survivors.push((position, valid_from, fact_key, exact));
            }
        }
    }
    for (position, own, fact, exact) in survivors {
        let earliest = facts[&fact].earliest.min(keys[&exact].1);
        // `earliest` is a minimum over a set holding `own`, so inequality is the one case with
        // an earlier date to carry.
        if earliest != own {
            plan.carries.push((position, earliest));
        }
    }
    plan.carries.sort_unstable();
    Ok(plan)
}

/// What the compacting step did to the file, which is the only thing about a reclamation its
/// caller cannot work out for itself.
///
/// Three outcomes rather than a byte count, because HOW MANY bytes the log lost is a property of
/// the whole command (measured either side of it, see [`Store::reclaim_space`]) while WHETHER
/// the file was rewritten, and whether the rewrite has landed on disk yet, are properties only
/// this step knows. Reported as a value rather than inferred by the caller from a zero, because
/// "was not rewritten" and "was rewritten and reclaimed nothing" are different things to tell an
/// operator and neither can be read off a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compaction {
    /// The file held no reclaimable free space, so it was NOT rewritten at all.
    Skipped,
    /// The file was rewritten and the result is on disk now: the truncating checkpoint folded the
    /// write-ahead log back into the main file.
    Landed,
    /// The file was rewritten, but the freed frames are still in the `-wal`: a concurrent reader
    /// held a snapshot of the write-ahead log, so they land at some later checkpoint instead.
    Pending,
}

/// Reclaim on disk the space the file is holding free, and report whether that reclamation has
/// landed - or that there was none to do.
///
/// It runs AFTER its caller's commit, where a failure is a fact to report rather than an outcome
/// to propagate: by the time this is called the caller's change is durable, so its `Err`
/// describes an un-reclaimed log rather than an unchanged one.
fn compact_in_place(conn: &Connection) -> Result<Compaction, Error> {
    // WHAT THERE IS TO RECLAIM DECIDES WHETHER THE FILE IS TOUCHED - not what this pass deleted.
    // The freelist is where every delete's freed pages go and where they stay until something
    // vacuums, so it is the exact question "is a rewrite worth its cost", asked of the file
    // rather than of the caller. It answers the two directions the caller must not get wrong:
    // a file with nothing to reclaim is never rewritten to reclaim nothing, and a file that IS
    // holding free space is reclaimed even when this pass deleted none of it - which is what
    // makes re-running the command the real remedy for a reclamation that failed.
    let free_pages: i64 = conn
        .query_row("PRAGMA freelist_count", [], |r| r.get(0))
        .map_err(be)?;
    if free_pages == 0 {
        return Ok(Compaction::Skipped);
    }
    // VACUUM cannot run inside a transaction, so it follows the commit. THE COPY IT STAGES IS
    // HELD IN MEMORY: `temp_store` is set on this connection first and left there for the
    // connection's life, so the rewrite never writes a second copy of the log into the temporary
    // directory SQLite resolves (often a far smaller filesystem than the one holding the log).
    // The setting is the connection's own, never the process's, and a crash leaves no file
    // behind to reap.
    conn.execute_batch("PRAGMA temp_store = MEMORY; VACUUM")
        .map_err(be)?;
    // Fold the WAL back into the main file so the shrink lands on disk NOW rather than at some
    // later checkpoint: the reported reclamation must match what the operator sees on disk.
    //
    // The truncating checkpoint RETURNS ITS OUTCOME: it declines while a reader still holds a
    // snapshot of the write-ahead log, in which case the frames stay in the `-wal` file and the
    // file on disk did NOT shrink - total bytes on disk can even go UP. So the outcome is read,
    // and when it is still blocked the reclamation is reported as UNKNOWN rather than as a
    // number the operator's own `ls` contradicts.
    Ok(if truncate_log(conn).map_err(be)? {
        Compaction::Landed
    } else {
        Compaction::Pending
    })
}

/// What one [`Store::reclaim_space`] call did to the log's file: the bytes the log lost on disk,
/// whether it was rewritten to lose them at all, whether there was a before-size to measure them
/// against in the first place, and - when the compacting step failed - what went wrong with it.
///
/// The failure is a FIELD rather than an error return because the reclamation follows its
/// caller's commit: the caller's change is durable before it is attempted, so an `Err` carrying
/// only the failure would describe a log that was in fact changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reclamation {
    /// Bytes the LOG LOST ON DISK since the before-size the caller handed in, saturating at zero,
    /// or `None` when that could not be measured because a concurrent reader still held a write-ahead-log snapshot when the
    /// truncating checkpoint ran, because the reclamation itself failed (see
    /// [`Reclamation::compaction_error`]), or because the database has no file behind it (see
    /// [`Reclamation::on_disk_measured`], which is what tells those last two `None`s apart).
    ///
    /// MEASURED, NOT DERIVED, and measured over the pair of files an operator's own `du` would
    /// add up: the main database plus its `-wal`, sampled by the caller before its
    /// transaction and again here after the rewrite has landed. A page-count delta is a tempting substitute and is not the same
    /// number - it is the database's LOGICAL size, it counts pages living only in an
    /// un-checkpointed write-ahead log, and a report built from it can name a reclamation over a
    /// file that grew.
    ///
    /// An `Option`, not a `0`. The bytes are on disk only once the checkpoint folds the
    /// write-ahead log back into the main file and truncates it; while a reader holds a snapshot
    /// that fold is declined, the freed frames stay in the `-wal`, and any difference measured
    /// then is between two states of a move that has not finished. `None` says "unmeasured, the
    /// pages land at the next checkpoint" and is the honest report; `Some(0)` would claim a
    /// measurement that found nothing.
    ///
    /// ONE case is `Some(0)` and is exact: a pass over a file holding NO FREE SPACE, where the
    /// rewrite is deliberately not run at all (see [`Reclamation::compaction_ran`]). There
    /// "zero bytes reclaimed" is the measurement rather than a measurement that could not be
    /// taken, and reporting it as `None` would send an operator looking for pages that some later
    /// checkpoint will land.
    pub reclaimed_bytes: Option<u64>,
    /// Whether the file was REWRITTEN at all.
    ///
    /// `false` says the rewrite was deliberately skipped because the file held no reclaimable
    /// free page - the most expensive thing this command can do, declined because it would have
    /// reclaimed nothing. It is carried as its own fact because it cannot be read off the byte
    /// count: "not rewritten" and "rewritten, and it reclaimed nothing" are different things to
    /// tell an operator watching a compaction, and both would be `Some(0)`.
    ///
    /// It is NOT "this pass deleted nothing". A pass that deleted nothing still rewrites a file
    /// that has space to reclaim, which is exactly what makes re-running the command the remedy
    /// for a reclamation that failed after the deletes committed.
    pub compaction_ran: bool,
    /// Whether the before-measurement was TAKEN AT ALL: `true` when the caller handed in a
    /// before-size, so the pair of sizes the reclamation is a difference of were both sampled;
    /// `false` when it handed in none, as for a database with no file behind it (`:memory:`, a
    /// temporary database), where there was never anything on disk to measure.
    ///
    /// It exists because `reclaimed_bytes: None` alongside `compaction_ran: true` has TWO causes
    /// and the difference is invisible in the numbers: the truncating checkpoint was declined by
    /// a concurrent reader (the bytes exist and land later), or this database has no file (there
    /// are no bytes and none ever land). A consumer told only "unmeasured" cannot tell them
    /// apart, so it either reports one cause for both - asserting a reader it was never told
    /// about - or reports neither. Only the reclamation knows, so it carries it.
    ///
    /// It says nothing about whether the AFTER measurement was usable: a checkpoint a reader
    /// declined leaves this `true` and the byte count `None`, which is exactly the pair that
    /// separates the two causes.
    pub on_disk_measured: bool,
    /// Why the space reclamation did not complete, when it was attempted and failed - `None` when
    /// it succeeded, and `None` when there was no free space for it to reclaim.
    ///
    /// It is reported rather than returned because it happens AFTER the caller's commit: the
    /// caller's change stands whatever this says, so it names a log that is changed but not
    /// shrunk, and running the command again is safe AND useful - the space this call failed to
    /// reclaim is still free in the file, so the reclamation is tried again over it.
    pub compaction_error: Option<String>,
}

pub(super) fn be<E: std::fmt::Display>(e: E) -> Error {
    Error::Backend(e.to_string())
}

/// How a single-quoted SQL string literal spells an embedded quote: doubled. Such a literal is
/// used only for policy values rendered into maintenance SQL - never for per-append data, which
/// is always bound.
const SQL_ESCAPED_QUOTE: &str = "''";

/// The SQL expression that reads an event's content key out of its metadata, rendered
/// from one function so every maintenance statement reads the key identically.
///
/// TWO nested quotings, and both are the caller's string: the metadata key is a JSON
/// member name inside a path, and that whole path is then a SQL string literal. So the
/// key is escaped for JSON (a backslash or a quote inside a member name is spelled with a
/// backslash) and the finished path goes through [`single_quoted`] like any other literal,
/// rather than being pasted between hand-written quotes - a single apostrophe in a
/// consumer's key would otherwise end the literal early and leave the rest of the path as
/// stray SQL.
///
/// ONE SHAPE THIS CANNOT ADDRESS, and it fails safe rather than silently wrong: SQLite's
/// JSON path parser accepts an escaped backslash inside a quoted member name but NOT an
/// escaped double quote (3.46). A metadata key carrying a `"` is therefore not reachable
/// by any `json_extract` path, so such a key reads as absent and is never mistaken for
/// another.
fn key_expr(meta_key: &str) -> String {
    format!("json_extract(meta, {})", key_path(meta_key))
}

/// The quoted JSON path a content key is addressed by (`$."<meta_key>"`), as a SQL literal - the
/// ONE rendering of the path, shared by every expression that reads a content key.
fn key_path(meta_key: &str) -> String {
    let path = format!(
        "$.\"{}\"",
        meta_key.replace('\\', "\\\\").replace('"', "\\\"")
    );
    single_quoted(&path, SQL_ESCAPED_QUOTE)
}

/// The `IN (...)` list of the covered event types.
///
/// A policy that covers NO type renders `NULL`, not an empty list: `type IN ()` is not
/// parsable SQL, while `type IN (NULL)` is never true - so a policy with no covered types
/// matches nothing, which is what covering no type means.
fn type_list(types: &[String]) -> String {
    if types.is_empty() {
        return "NULL".to_string();
    }
    types
        .iter()
        .map(|t| single_quoted(t, SQL_ESCAPED_QUOTE))
        .collect::<Vec<_>>()
        .join(", ")
}

fn meta_json(m: &BTreeMap<String, String>) -> String {
    serde_json::to_string(m).unwrap_or_else(|_| "{}".to_string())
}

fn parse_meta(s: &str) -> BTreeMap<String, String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn like_of(filter: &Filter) -> String {
    filter
        .stream_prefix
        .as_ref()
        .map(|p| format!("{p}%"))
        .unwrap_or_else(|| "%".to_string())
}

fn row_to_event(r: &rusqlite::Row) -> rusqlite::Result<Event> {
    let meta: String = r.get(5)?;
    Ok(Event {
        position: r.get::<_, i64>(0)? as Position,
        stream: r.get(1)?,
        type_: r.get(2)?,
        id: r.get(3)?,
        data: r.get(4)?,
        meta: parse_meta(&meta),
        valid_from: from_nanos(r.get(6)?),
        recorded_at: from_nanos(r.get(7)?),
        revision: r.get::<_, i64>(8)? as Revision,
    })
}

impl EventStore for Store {
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        super::refuse_derived(events)?;
        let mut guard = self.conn.lock().unwrap();
        // BEGIN IMMEDIATE, not the default BEGIN DEFERRED: acquire the write lock up
        // front so a second connection (a separate process - the host's liveness-fault
        // record racing the worker's self-report) QUEUES on `busy_timeout` instead of
        // starting a read snapshot it must later upgrade. A deferred read->write upgrade
        // under WAL with a concurrent writer cannot be resolved by the busy handler
        // (SQLITE_BUSY_SNAPSHOT) and surfaces as a hard `database is locked` backend error; taking
        // the write lock immediately makes concurrent appenders serialize cleanly, so a stale
        // expectation surfaces as the interface's `Error::Conflict` (which callers retry) and never as a
        // spurious lock error. This is what the module header promises ("concurrent appenders queue
        // instead of deadlocking on the SQLITE_BUSY class") and what the optimistic-concurrency
        // contract needs to hold across connections, not just within one in-process `Store`.
        let tx = guard
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;

        // The stream's cursor is the revision its LAST ROW IN POSITION ORDER holds - the
        // most recently written row, whatever revision number it carries - not its row
        // count minus one and not the highest revision value the stream holds ANYWHERE.
        // Position order and "the highest revision value" agree on every stream that has
        // only ever been written through this function: a write only ever lands at
        // `last_revision + 1`, so each new row is simultaneously the newest by position
        // AND the highest by revision, and deleting an arbitrary subset of rows (what
        // `Store::delete_derived` does, leaving holes in the revision sequence) cannot
        // change that relative order among whatever survives.
        // A count-derived cursor would reissue a revision the stream still holds and
        // collide on the `UNIQUE(stream, revision)` index; the position-order seek is
        // exactly as gap-tolerant (it is a seek on the same `idx_events_stream` index,
        // reverse-ordered, not a table walk), so a compacted stream still gets its true
        // next revision. What position order buys OVER the highest-revision-value seek is
        // honesty when the two have already come apart: read below.
        let last_revision: Revision = tx
            .query_row(
                "SELECT revision FROM events WHERE stream = ?1 ORDER BY position DESC LIMIT 1",
                params![stream],
                |r| r.get(0),
            )
            .optional()
            .map_err(be)?
            .unwrap_or(NO_STREAM);
        if !expected.admits(last_revision) {
            return Err(Error::Conflict {
                stream: stream.to_string(),
                expected,
                actual: last_revision,
            });
        }

        // Spec 71 - APPEND REFUSES DISORDER. The candidate revision this call is about
        // to assign, `last_revision + 1`, must exceed the HIGHEST revision the stream
        // records anywhere - not just the one at its newest position. On every stream
        // this function has ever written to alone the two seeks agree (the correct
        // writer's cursor IS the max, so this never fires and costs one indexed seek in
        // the transaction already open). They can only disagree once the stream already
        // carries the incident's signature: a row at an EARLIER position holding a
        // HIGHER revision than the row at the NEWEST position, left behind by a write
        // that came from outside this function entirely (this function itself can never
        // produce it - see the seek above). Refusing here, before the insert, is what
        // stops that signature from silently compounding one honest append at a time,
        // and turns what would otherwise be a bare `UNIQUE(stream, revision)` failure
        // into a named refusal that says why.
        let recorded_max: Revision = tx
            .query_row(
                "SELECT COALESCE(MAX(revision), ?2) FROM events WHERE stream = ?1",
                params![stream, NO_STREAM],
                |r| r.get(0),
            )
            .map_err(be)?;
        if last_revision < recorded_max {
            return Err(Error::OutOfOrder {
                stream: stream.to_string(),
                attempted: last_revision + 1,
                recorded: recorded_max,
            });
        }

        // The store stamps recorded_at on ingest (one clock per batch).
        let now = SystemTime::now();
        // One slot per handed event, in input order.
        let mut placements: Vec<Option<Position>> = Vec::with_capacity(events.len());
        for (revision, e) in (last_revision + 1..).zip(events) {
            tx.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    stream,
                    e.type_,
                    id_of(e),
                    e.data,
                    meta_json(&e.meta),
                    to_nanos(e.became_true(now)),
                    to_nanos(now),
                    revision
                ],
            )
            .map_err(be)?;
            // The position the STORE issued for this row - read back from sqlite, not
            // derived from any other event's position.
            placements.push(Some(tx.last_insert_rowid() as Position));
        }
        tx.commit().map_err(be)?;
        Ok(Appended::from_placements(placements).made_at(now))
    }

    /// The forward read ([`read_forward`]) collected, and reversed for a backward read: `from` is
    /// an inclusive lower bound on revision in both directions, and the direction only orders.
    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut events: Vec<Event> =
            read_forward(&conn, stream, from, be, |events| events.collect())?;
        if matches!(dir, Direction::Backward) {
            events.reverse();
        }
        Ok(events)
    }

    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        let like = like_of(filter);
        let conn = self.conn.lock().unwrap();
        queried_events(&conn, &all_sql(dir), params![from as i64, like]).map_err(be)
    }

    /// One seek of the position key cut at `max` rows ([`page_sql`]).
    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        let like = like_of(filter);
        let conn = self.conn.lock().unwrap();
        queried_events(&conn, &page_sql(), params![from as i64, like, max as i64]).map_err(be)
    }

    fn log_head(&self) -> Result<Option<Position>, Error> {
        head_of(&self.conn.lock().unwrap())
    }

    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error> {
        let conn = Arc::clone(&self.conn);
        let like = like_of(filter);
        Ok(spawn_subscription(
            move |state: &mut Watermark| {
                let guard = conn.lock().unwrap();
                poll_all(&guard, state.position, &like)
            },
            Watermark {
                position: from,
                revision: NO_STREAM,
            },
        ))
    }

    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error> {
        let conn = Arc::clone(&self.conn);
        let stream = stream.to_string();
        Ok(spawn_subscription(
            move |state: &mut Watermark| {
                let guard = conn.lock().unwrap();
                poll_stream(&guard, &stream, state.revision)
            },
            // `revision > from-1` includes `from`.
            Watermark {
                position: 0,
                revision: from - 1,
            },
        ))
    }

    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(LAST_POSITION_SQL, params![stream, event_type], |r| r.get(0))
            .optional()
            .map_err(be)
    }

    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        let types = match selection {
            TypeSelection::Only(types) | TypeSelection::Except(types) => types,
        };
        let conn = self.conn.lock().unwrap();
        // The read is anchored on the EVENT at revision `from`, never on the revision number:
        // everything the log recorded from that event on is read, so a row a stale writer
        // reissued later at a lower revision is still read where the log holds it. Revision 0
        // (or below) is the stream's start.
        let start: i64 = if from > 0 {
            match conn
                .query_row(TYPED_READ_START_SQL, params![stream, from], |r| r.get(0))
                .optional()
                .map_err(be)?
            {
                Some(position) => position,
                None => return Ok(Vec::new()),
            }
        } else {
            0
        };
        let binds: Vec<rusqlite::types::Value> = [stream.to_string().into(), start.into()]
            .into_iter()
            .chain(types.iter().map(|t| t.to_string().into()))
            .collect();
        let mut stmt = conn.prepare(&typed_read_sql(selection)).map_err(be)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds), row_to_event)
            .map_err(be)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(be)
    }

    /// The stream's positions straight off the events table's `(stream, position)` rows, never a
    /// payload column, streamed row by row in position order.
    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT position FROM events WHERE stream = ?1 ORDER BY position")
            .map_err(be)?;
        let positions = stmt
            .query_map(params![stream], |r| r.get::<_, i64>(0))
            .map_err(be)?;
        super::in_batches(
            positions.map(|p| p.map(|p| p as Position).map_err(be)),
            batch,
            sink,
        )
    }

    /// The forward read ([`read_forward`]) streamed row by row off the events table in batches,
    /// each handed with the stream's head ([`stream_head`]), read in the same read transaction as
    /// the rows so the two describe one state of the log.
    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(be)?;
        let Some(head) = stream_head(&tx, stream)? else {
            return Ok(());
        };
        read_forward(&tx, stream, from, be, |events| {
            super::in_batches(events, batch, &mut |events| sink(events, head))
        })
    }
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(&latest_in_group_sql(), params![stream, group], |r| {
            let meta: String = r.get(2)?;
            Ok(GroupHead {
                position: r.get::<_, i64>(0)? as Position,
                type_: r.get(1)?,
                meta: parse_meta(&meta),
            })
        })
        .optional()
        .map_err(be)
    }

    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        let conn = self.conn.lock().unwrap();
        let binds = params![stream, group, after as i64];
        queried_events(&conn, &read_group_sql(), binds).map_err(be)
    }

    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        if types.is_empty() {
            return Ok(Vec::new());
        }
        let indexed = self.has_record_index()?;
        let binds: Vec<rusqlite::types::Value> = [stream.to_string().into(), id.to_string().into()]
            .into_iter()
            .chain(types.iter().map(|t| t.to_string().into()))
            .collect();
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(&record_read_sql(types.len(), indexed))
            .map_err(be)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds), row_to_event)
            .map_err(be)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(be)
    }

    /// The rows [`question_read_sql`] finds, less each [`concerns_a_question`] does not accept.
    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        let indexed = self.has_question_index()?;
        let conn = self.conn.lock().unwrap();
        let mut events =
            queried_events(&conn, &question_read_sql(indexed), params![stream]).map_err(be)?;
        events.retain(concerns_a_question);
        Ok(events)
    }

    fn whose(&self) -> Option<&Stamp> {
        None
    }
    fn new_id(&self) -> String {
        super::ids::new_id()
    }
}

/// The watermark a subscription's polling thread advances as it delivers events.
struct Watermark {
    position: Position,
    revision: Revision,
}

/// Spawn a polling subscription: `poll` returns the next batch given the current
/// watermark; the thread advances the watermark from each delivered event.
fn spawn_subscription<F>(poll: F, start: Watermark) -> Subscription
where
    F: Fn(&mut Watermark) -> rusqlite::Result<Vec<Event>> + Send + 'static,
{
    let (tx, rx) = channel();
    let err = Arc::new(Mutex::new(None));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);
    let err_thread = Arc::clone(&err);
    let handle = std::thread::spawn(move || {
        let mut state = start;
        while !stop_thread.load(Ordering::Relaxed) {
            match poll(&mut state) {
                Ok(events) => {
                    for e in events {
                        state.position = e.position;
                        state.revision = e.revision;
                        if tx.send(e).is_err() {
                            return; // the subscriber was dropped
                        }
                    }
                }
                Err(e) => {
                    *err_thread.lock().unwrap() = Some(e.to_string());
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });
    Subscription::new(rx, err, stop, handle)
}

fn poll_all(conn: &Connection, after: Position, like: &str) -> rusqlite::Result<Vec<Event>> {
    queried_events(
        conn,
        &all_sql(Direction::Forward),
        params![after as i64, like],
    )
}

/// The events `sql` over `binds` answers, each row as an [`Event`], in the order the query hands
/// them back. The read behind [`EventStore::read_all`], its page, the global subscription's poll,
/// [`EventStore::read_group`] and [`EventStore::read_question_records`].
fn queried_events(
    conn: &Connection,
    sql: &str,
    binds: impl rusqlite::Params,
) -> rusqlite::Result<Vec<Event>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(binds, row_to_event)?;
    rows.collect()
}

/// The events of `stream` past revision `after`, read through the one forward read
/// ([`read_forward`]); a failure is the database's own, which the subscription reports as it is.
fn poll_stream(conn: &Connection, stream: &str, after: Revision) -> rusqlite::Result<Vec<Event>> {
    read_forward(conn, stream, after + 1, std::convert::identity, |events| {
        events.collect()
    })
}

fn direction_sql(dir: Direction) -> &'static str {
    match dir {
        Direction::Forward => "ASC",
        Direction::Backward => "DESC",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{file_len, insert_pre_ledger_rows, plant_free_pages, pragma_i64};

    #[test]
    fn passes_the_contract() {
        crate::eventstore::contract::assert_contract(&Store::open(":memory:").unwrap());
    }

    /// EVERY LOOKUP IS ONE SEEK (spec 101): sqlite's own plan for the boundary lookup is one search
    /// of the stream-and-type index, and for the group lookup one search of the partial group index
    /// over the stream and the group entry, and for the group read one range of it past a position, and for the record read one search of the partial
    /// record index over the stream and the record id, and for the read of the records of questions
    /// one search of the partial question index over the stream - never a scan of the table and never a sort
    /// step, so no cost grows with the events the stream holds. The page (spec 124) is one range
    /// search of the position key with no sort step, so its `LIMIT` stops the read at the page's
    /// last row.
    #[test]
    fn each_lookup_is_one_seek_of_its_index() {
        let s = Store::open(":memory:").unwrap();
        let conn = s.conn.lock().unwrap();
        let rows: [(String, &[&dyn rusqlite::ToSql], &str); 6] = [
            (
                LAST_POSITION_SQL.to_string(),
                &[&"rigger", &"RunStarted"],
                "SEARCH events USING INDEX idx_events_stream_type (stream=? AND type=?)",
            ),
            (
                latest_in_group_sql(),
                &[&"rigger", &"gc/a.rs"],
                "SEARCH events USING INDEX idx_events_group (stream=? AND <expr>=?)",
            ),
            (
                read_group_sql(),
                &[&"rigger", &"gc/a.rs", &7_i64],
                "SEARCH events USING INDEX idx_events_group (stream=? AND <expr>=? AND position>?)",
            ),
            (
                page_sql(),
                &[&0_i64, &"proj-a-%", &256_i64],
                "SEARCH events USING INTEGER PRIMARY KEY (rowid>?)",
            ),
            (
                record_read_sql(2, true),
                &[&"rigger", &"d-1", &"DecisionMade", &"LessonLearned"],
                "SEARCH events USING INDEX idx_events_record (stream=? AND <expr>=?)",
            ),
            (
                question_read_sql(true),
                &[&"rigger"],
                "SEARCH events USING INDEX idx_events_question (stream=?)",
            ),
        ];
        for (sql, bound, plan) in rows {
            let got: Vec<String> = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(bound, |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(
                got,
                [plan],
                "a single index search with no scan and no sort step"
            );
        }
    }

    /// A RECORD THAT MOVED TAKES NO MORE (spec 217): given a file held for a move and a writer that had
    /// it open before and is waiting to append, when the move ends in the mark, then that append and one
    /// through a store opened since are refused, saying the record moved and where, and every event
    /// stands as it was; and when the hold is dropped without one, then the append lands and the file
    /// says of no move. While it is held, the file is read as before.
    #[test]
    fn a_held_file_takes_a_waiting_append_only_when_the_move_did_not_end_in_its_mark() {
        use crate::test_support::ev;
        // Quoted, as a name in SQL must be.
        const SERVER: &str = "kurrentdb://o'brien:2113";
        const REFUSAL: &str = "o'brien's has it";
        let refused = format!("event store: {REFUSAL}");
        for marked in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("events.db");
            let open = || Store::open(path.to_str().unwrap()).unwrap();
            let append = |store: &Store, type_: &str| {
                let appended = store.append("a", ExpectedRevision::Any, &[ev(type_, "{}")]);
                appended.map(drop).map_err(|e| e.to_string())
            };
            let types = |store: &Store| -> Vec<String> {
                let all = store.read_all(0, Direction::Forward, &Filter::default());
                all.unwrap().into_iter().map(|e| e.type_).collect()
            };
            let writer = open();
            append(&writer, "A0").unwrap();

            let moving = open();
            moving.hold_for_a_move().unwrap();
            let waited = std::thread::scope(|scope| {
                let waiting = scope.spawn(|| append(&writer, "A1"));
                std::thread::sleep(Duration::from_millis(200));
                assert!(!waiting.is_finished(), "an append waits for the hold");
                assert_eq!(
                    (types(&moving), types(&open())),
                    (vec!["A0".into()], vec!["A0".into()])
                );
                assert_eq!(moving.moved_to().unwrap(), None);
                match marked {
                    true => moving.moved_onto(SERVER, REFUSAL).unwrap(),
                    false => drop(moving),
                }
                waiting.join().unwrap()
            });

            let since = open();
            if !marked {
                assert_eq!((waited, append(&since, "A2")), (Ok(()), Ok(())));
                assert_eq!(
                    (types(&since), since.moved_to().unwrap()),
                    (["A0", "A1", "A2"].map(String::from).to_vec(), None)
                );
                continue;
            }
            assert_eq!(
                (waited, append(&since, "A2")),
                (Err(refused.clone()), Err(refused.clone()))
            );
            assert_eq!(
                (types(&since), since.moved_to().unwrap()),
                (vec!["A0".into()], Some(SERVER.to_string()))
            );
            // A move run again on the marked file ends as the first did, and leaves its mark.
            since.hold_for_a_move().unwrap();
            since.moved_onto(SERVER, "another").unwrap();
            assert_eq!(
                (append(&writer, "A3"), writer.moved_to().unwrap()),
                (Err(refused.clone()), Some(SERVER.to_string()))
            );
        }
    }

    /// ONLY A HELD FILE IS MARKED: given a file no move holds, when it is told that its record moved, then
    /// it is refused, carries no mark and goes on taking events.
    #[test]
    fn a_file_that_is_not_held_is_not_marked_as_moved() {
        use crate::test_support::ev;
        let store = Store::open(":memory:").unwrap();
        let refused = store.moved_onto("kurrentdb://h:2113", "moved");
        assert_eq!(
            refused.map_err(|e| e.to_string()),
            Err(
                "event store: a file is marked as moved only while it is held for the move"
                    .to_string()
            )
        );
        assert_eq!(store.moved_to().unwrap(), None);
        let appended = store.append("a", ExpectedRevision::Any, &[ev("A0", "{}")]);
        assert_eq!(appended.map(drop).map_err(|e| e.to_string()), Ok(()));
    }

    /// THE HEAD (spec 124): the embedded log's head is the newest position its `AUTOINCREMENT`
    /// sequence issued - none on a log that issued none, the newest append's whatever its stream,
    /// and kept when the row it was issued to is gone, since sqlite never issues that position
    /// again.
    #[test]
    fn the_head_is_the_newest_position_the_sequence_issued_whether_or_not_the_row_is_held() {
        use crate::test_support::ev;
        let s = Store::open(":memory:").unwrap();
        assert_eq!(
            s.log_head().unwrap(),
            None,
            "a log that issued no position has no head"
        );
        s.append(
            "a",
            ExpectedRevision::Any,
            &[ev("A0", "{}"), ev("A1", "{}")],
        )
        .unwrap();
        s.append("b", ExpectedRevision::Any, &[ev("B0", "{}")])
            .unwrap();
        assert_eq!(
            s.log_head().unwrap(),
            Some(3),
            "the head is the newest position issued, whatever its stream"
        );
        s.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM events WHERE position = 3", [])
            .unwrap();
        assert_eq!(
            s.log_head().unwrap(),
            Some(3),
            "a position issued to a row the log no longer holds still counts"
        );
        s.append("a", ExpectedRevision::Any, &[ev("A2", "{}")])
            .unwrap();
        assert_eq!(
            s.log_head().unwrap(),
            Some(4),
            "the next append lands above the head"
        );
    }

    /// An events file written before the group index existed gains it when it is opened, so the
    /// first lookup on an upgraded store is answered by the index over the rows already recorded.
    #[test]
    fn an_events_file_from_before_the_group_index_is_indexed_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path = path.to_str().unwrap();
        {
            let old = Connection::open(path).unwrap();
            old.execute_batch(SCHEMA).unwrap();
            old.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
                 VALUES ('rigger', 'X', 'e0', x'', ?1, 0, 0, 0)",
                params![r#"{"group":"gc/a.rs","tag":"before"}"#],
            )
            .unwrap();
            // A row a broken writer left with undecodable metadata: the index skips it.
            old.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
                 VALUES ('rigger', 'X', 'e1', x'', x'ff', 0, 0, 1)",
                [],
            )
            .unwrap();
        }
        let s = Store::open(path).expect("an undecodable row never fails the index's creation");
        s.conn
            .lock()
            .unwrap()
            .execute("UPDATE events SET meta = x'ff' WHERE id = 'e1'", [])
            .expect("nor a later write of one");
        let head = s.latest_in_group("rigger", "gc/a.rs").unwrap();
        assert_eq!(
            head,
            Some(GroupHead {
                position: 1,
                type_: "X".to_string(),
                meta: [("group", "gc/a.rs"), ("tag", "before")]
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            })
        );
    }

    /// An events file as a binary from before the record index wrote it at `path`: the schema and
    /// the group index, a row holding the record id `r-1` and a row whose data is not JSON.
    fn an_events_file_from_before_the_record_index(path: &str) {
        let old = Connection::open(path).unwrap();
        old.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch(&group_index_sql()).unwrap();
        for (id, data, revision) in [("e0", &br#"{"id":"r-1"}"#[..], 0), ("e1", b"\xff", 1)] {
            old.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
                 VALUES ('rigger', 'X', ?1, ?2, '{}', 0, 0, ?3)",
                params![id, data, revision],
            )
            .unwrap();
        }
    }

    /// Whether the file at `path` holds the record index, read through a connection of its own.
    fn holds_the_record_index(path: &str) -> bool {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'idx_events_record')",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// The ids of the events of type `X` on `rigger` holding the record id `r-1`.
    fn r1_read(s: &Store) -> Vec<String> {
        let read = s.read_by_record_id("rigger", &["X"], "r-1").unwrap();
        read.into_iter().map(|e| e.id).collect()
    }

    /// AN OPEN OF AN EXISTING STORE NEVER WRITES IT: GIVEN an events file from before the record
    /// index, WHEN it is opened as each opener finds it - free, held by another connection's
    /// write transaction, or a file the process cannot write - THEN the open succeeds, the record
    /// read answers the row holding the id without the index, and once every connection has
    /// closed the file's bytes are the ones it held before and it holds no record index.
    #[test]
    fn opening_an_events_file_from_before_the_record_index_writes_nothing_and_reads_records() {
        // (opener, whether another connection holds a write transaction, whether the file is
        // read-only)
        let rows = [
            ("a free file", false, false),
            ("a file another connection is writing", true, false),
            ("a read-only file", false, true),
        ];
        for (opener, held, read_only) in rows {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("events.db");
            let path = path.to_str().unwrap();
            an_events_file_from_before_the_record_index(path);
            let before = std::fs::read(path).unwrap();
            let writer = held.then(|| {
                let w = Connection::open(path).unwrap();
                w.execute_batch("BEGIN IMMEDIATE").unwrap();
                w
            });
            let set_read_only = |on: bool| {
                let mut perms = std::fs::metadata(path).unwrap().permissions();
                perms.set_readonly(on);
                std::fs::set_permissions(path, perms).unwrap();
            };
            if read_only {
                set_read_only(true);
            }
            let s = Store::open(path).unwrap_or_else(|e| panic!("{opener}: the open fails: {e}"));
            assert_eq!(r1_read(&s), ["e0"], "{opener}: the record read");
            drop(s);
            drop(writer);
            if read_only {
                set_read_only(false);
            }
            assert_eq!(
                (
                    std::fs::read(path).unwrap() == before,
                    holds_the_record_index(path)
                ),
                (true, false),
                "{opener}: the file is left as it stood"
            );
        }
    }

    /// GIVEN an events file from before the record index, WHEN the store indexes its record ids,
    /// THEN it holds the index, the record read is one seek of it answering the row holding the
    /// id, and a row whose data is not JSON fails neither the index's creation nor a later write.
    #[test]
    fn indexing_an_events_file_from_before_the_record_index_seeks_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path = path.to_str().unwrap();
        an_events_file_from_before_the_record_index(path);
        let s = Store::open(path).unwrap();
        let before = s.has_record_index().unwrap();
        s.index_record_ids()
            .expect("an undecodable row never fails the index's creation");
        s.conn
            .lock()
            .unwrap()
            .execute("UPDATE events SET data = x'ff' WHERE id = 'e1'", [])
            .expect("nor a later write of one");
        let plan: Vec<String> = {
            let conn = s.conn.lock().unwrap();
            let mut stmt = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {}", record_read_sql(1, true)))
                .unwrap();
            let rows = stmt.query_map(params!["rigger", "r-1", "X"], |r| r.get::<_, String>(3));
            rows.unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(
            (before, s.has_record_index().unwrap(), plan, r1_read(&s)),
            (
                false,
                true,
                vec!["SEARCH events USING INDEX idx_events_record (stream=? AND <expr>=?)".into()],
                vec!["e0".to_string()]
            )
        );
    }

    /// A store created new holds the record index and the question index from its first open.
    #[test]
    fn a_new_events_file_holds_the_indexes_of_its_records_from_its_first_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let s = Store::open(path.to_str().unwrap()).unwrap();
        assert!(s.has_record_index().unwrap());
        assert!(s.has_question_index().unwrap());
        assert!(holds_the_record_index(path.to_str().unwrap()));
    }

    /// THE RECORD READS WITHOUT THEIR INDEXES: a store whose record index and question index are
    /// absent answers the contract's rows for each, and every other, as the indexed store does.
    #[test]
    fn passes_the_contract_without_the_indexes_of_its_records() {
        let s = Store::open(":memory:").unwrap();
        (s.conn.lock().unwrap())
            .execute_batch("DROP INDEX idx_events_record; DROP INDEX idx_events_question")
            .unwrap();
        assert!(!s.has_record_index().unwrap());
        assert!(!s.has_question_index().unwrap());
        crate::eventstore::contract::assert_contract(&s);
    }

    /// THE QUESTION INDEX NEVER LOSES A QUESTION: GIVEN decisions whose question a strict JSON
    /// decoder reads from a key SQLite's JSON path reads another way - repeated after a null, or
    /// spelled with an escape - and one whose data is not JSON, WHEN the store reads the records of
    /// questions with its index, without it, and once it has indexed them again, THEN each read
    /// hands back every question, and the rebuilt index is on the store.
    #[test]
    fn the_question_read_answers_alike_with_its_index_without_it_and_once_rebuilt() {
        use crate::test_support::a_question;
        let asking = |key: &str| format!(r#"{{"id":"q-1",{key}:{}}}"#, a_question());
        let rows = [
            asking(r#""question""#),
            asking(r#""question":null,"question""#),
            asking(r#""\u0071uestion""#),
            r#"{"id":"d-1","summary":"\"question\": none"}"#.to_string(),
            "not json".to_string(),
        ];
        let s = Store::open(":memory:").unwrap();
        let events = rows.map(|data| Event::new("DecisionMade", data.into_bytes()));
        s.append("rigger", ExpectedRevision::NoStream, &events)
            .unwrap();
        let read = || -> Vec<Revision> {
            let read = s.read_question_records("rigger").unwrap();
            read.into_iter().map(|e| e.revision).collect()
        };
        let indexed = read();
        (s.conn.lock().unwrap())
            .execute_batch("DROP INDEX idx_events_question")
            .unwrap();
        let unindexed = read();
        s.index_questions()
            .expect("an undecodable row never fails the index's creation");
        let all = vec![0, 1, 2];
        assert_eq!(
            (indexed, unindexed, s.has_question_index().unwrap(), read()),
            (all.clone(), all.clone(), true, all),
            "(with the index, without it, whether it is rebuilt, with it rebuilt)"
        );
    }

    /// BOTH SQLITE RECORD READS SHARE ONE EXPRESSION: GIVEN rows no rigger writer makes, on which
    /// SQLite's JSON and a strict JSON decoder disagree, WHEN the record read runs with its index
    /// and then without it, THEN both answer exactly the rows SQLite's JSON reads the id from, so
    /// one log answers alike before and after `rigger setup` indexes it.
    #[test]
    fn the_record_read_answers_alike_with_its_index_and_without_it() {
        let deep = format!(
            r#"{{"id":"r-1","x":{}{}}}"#,
            "[".repeat(1000),
            "]".repeat(1000)
        );
        // (row, its data, whether SQLite's JSON reads the id `r-1` from it)
        let rows: [(&str, Vec<u8>, bool); 4] = [
            (
                "an object holding the id",
                br#"{"id":"r-1"}"#.to_vec(),
                true,
            ),
            (
                "a key holding a lone surrogate escape",
                br#"{"\ud800":1,"id":"r-1"}"#.to_vec(),
                true,
            ),
            (
                "a key holding a raw 0xff byte",
                b"{\"\xff\":1,\"id\":\"r-1\"}".to_vec(),
                true,
            ),
            (
                "a value nested 1000 deep after the id",
                deep.into_bytes(),
                false,
            ),
        ];
        let s = Store::open(":memory:").unwrap();
        let events: Vec<Event> = rows
            .iter()
            .map(|(_, data, _)| Event::new("X", data.clone()))
            .collect();
        s.append("rigger", ExpectedRevision::NoStream, &events)
            .unwrap();
        let read = |s: &Store| -> Vec<&str> {
            let held = s.read_by_record_id("rigger", &["X"], "r-1").unwrap();
            held.into_iter()
                .map(|e| rows[e.revision as usize].0)
                .collect()
        };
        let expected: Vec<&str> = rows.iter().filter(|r| r.2).map(|r| r.0).collect();
        let indexed = read(&s);
        (s.conn.lock().unwrap())
            .execute_batch("DROP INDEX idx_events_record")
            .unwrap();
        let unindexed = read(&s);
        assert_eq!(
            (indexed, unindexed),
            (expected.clone(), expected),
            "(with the index, without it)"
        );
    }

    /// `rigger reset --derived`'s rewrite keeps the record index: GIVEN a store holding free pages,
    /// WHEN its derived events are deleted and its space reclaimed, the file rewritten in full,
    /// THEN the file still holds the record index.
    #[test]
    fn reclaiming_a_store_s_space_keeps_the_record_index() {
        let dir = tempfile::tempdir().unwrap();
        let (s, path) = store_holding_free_pages(dir.path(), 400);
        let on_disk = s.bytes_on_disk();
        s.delete_derived("run").unwrap();
        let reclaimed = s.reclaim_space(on_disk);
        assert_eq!(
            (
                reclaimed.compaction_ran,
                s.has_record_index().unwrap(),
                holds_the_record_index(path.to_str().unwrap())
            ),
            (true, true, true)
        );
    }

    #[test]
    fn assigns_per_stream_revisions() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "a",
            ExpectedRevision::Any,
            &[
                Event::new("A0", b"".to_vec()),
                Event::new("A1", b"".to_vec()),
            ],
        )
        .unwrap();
        s.append(
            "a",
            ExpectedRevision::Any,
            &[Event::new("A2", b"".to_vec())],
        )
        .unwrap();
        s.append(
            "b",
            ExpectedRevision::Any,
            &[Event::new("B0", b"".to_vec())],
        )
        .unwrap();
        let a = s.read_stream("a", 0, Direction::Forward).unwrap();
        assert_eq!(a.iter().map(|e| e.revision).collect::<Vec<_>>(), [0, 1, 2]);
        let b = s.read_stream("b", 0, Direction::Forward).unwrap();
        assert_eq!(b[0].revision, 0);
        // stream + valid_from round-trip
        assert_eq!(a[0].stream, "a");
    }

    #[test]
    fn has_stream_prefix_matches_literally_not_as_a_like_pattern() {
        let s = Store::open(":memory:").unwrap();
        // A project namespace whose basename carries a SQL `LIKE` wildcard (`_`).
        s.append(
            "proj-my_repo-run",
            ExpectedRevision::Any,
            &[Event::new("A", b"".to_vec())],
        )
        .unwrap();
        assert!(s.has_stream_prefix("proj-my_repo-").unwrap());
        // The `_` is a LITERAL, not a single-char wildcard: a different name must NOT match.
        assert!(!s.has_stream_prefix("proj-myXrepo-").unwrap());
        assert!(!s.has_stream_prefix("proj-absent-").unwrap());
    }

    /// AN EVENT IS HELD where its own id stands at its own position, in whichever stream: not at the position
    /// of another, not by an id the log does not hold there, and not past the log's end.
    #[test]
    fn an_event_is_held_by_its_id_at_its_position_alone() {
        let s = Store::open(":memory:").unwrap();
        for stream in ["one", "two"] {
            let event = Event::new("A", b"{}".to_vec());
            s.append(stream, ExpectedRevision::Any, &[event]).unwrap();
        }
        let all = s.read_all(0, Direction::Forward, &Filter::default());
        let [first, second] = &all.unwrap()[..] else {
            panic!("two events");
        };
        let another = s.new_id();
        for (position, id, held) in [
            (1, &first.id, true),
            (2, &second.id, true),
            (1, &second.id, false),
            (2, &first.id, false),
            (2, &another, false),
            (3, &second.id, false),
        ] {
            let is_held = s.holds_event(&(position, id.clone())).unwrap();
            assert_eq!(is_held, held, "{id} at {position}");
        }
    }

    /// AN EVENT A RESET MOVED was held, where nothing stands at its position and the log has issued it; not one in
    /// whose place another stands, nor one past the log's end, as in a copy from before it was recorded.
    #[test]
    fn an_event_that_left_the_log_was_held_at_a_position_the_log_has_issued() {
        let s = Store::open(":memory:").unwrap();
        let another = s.new_id();
        assert!(
            !s.has_held_event(&(1, another.clone())).unwrap(),
            "an empty log"
        );
        let events = ["A", "B", "C"].map(|type_| Event {
            id: s.new_id(),
            ..Event::new(type_, b"{}".to_vec())
        });
        s.append("one", ExpectedRevision::Any, &events).unwrap();
        let leaves = "DELETE FROM events WHERE position IN (2, 3)";
        s.conn.lock().unwrap().execute(leaves, []).unwrap();
        for (position, id, held) in [
            (1, &events[0].id, true),
            (1, &another, false),
            (2, &events[1].id, true),
            (3, &events[2].id, true),
            (4, &events[2].id, false),
        ] {
            let was_held = s.has_held_event(&(position, id.clone())).unwrap();
            assert_eq!(was_held, held, "{id} at {position}");
        }
    }

    #[test]
    fn rename_stream_prefix_moves_history_preserving_revisions() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "proj-old-run",
            ExpectedRevision::Any,
            &[
                Event::new("A", b"1".to_vec()),
                Event::new("B", b"2".to_vec()),
            ],
        )
        .unwrap();
        s.append(
            "proj-old-graph",
            ExpectedRevision::Any,
            &[Event::new("C", b"3".to_vec())],
        )
        .unwrap();
        // An unrelated namespace must be left untouched by the rename.
        s.append(
            "proj-keep-run",
            ExpectedRevision::Any,
            &[Event::new("K", b"".to_vec())],
        )
        .unwrap();

        let n = s.rename_stream_prefix("proj-old-", "proj-new-").unwrap();
        assert_eq!(n, 2, "two distinct streams (run + graph) moved");

        assert!(
            s.read_stream("proj-old-run", 0, Direction::Forward)
                .unwrap()
                .is_empty(),
            "the legacy stream is empty after the rename"
        );
        let run = s
            .read_stream("proj-new-run", 0, Direction::Forward)
            .unwrap();
        assert_eq!(
            run.iter().map(|e| e.type_.as_str()).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(
            run.iter().map(|e| e.revision).collect::<Vec<_>>(),
            [0, 1],
            "per-stream revisions are preserved across the rename"
        );
        assert_eq!(
            s.read_stream("proj-new-graph", 0, Direction::Forward)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            s.read_stream("proj-keep-run", 0, Direction::Forward)
                .unwrap()
                .len(),
            1,
            "an unrelated namespace is untouched"
        );

        // Renaming again with nothing left under `from` is a no-op returning 0.
        assert_eq!(s.rename_stream_prefix("proj-old-", "proj-new-").unwrap(), 0);
    }

    #[test]
    fn conflict_reports_actual_revision() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "run",
            ExpectedRevision::NoStream,
            &[Event::new("A", b"".to_vec()), Event::new("B", b"".to_vec())],
        )
        .unwrap();
        let err = s.append(
            "run",
            ExpectedRevision::NoStream,
            &[Event::new("C", b"".to_vec())],
        );
        match err {
            Err(Error::Conflict { actual, .. }) => {
                assert_eq!(actual, 1, "two events => last revision 1")
            }
            other => panic!("expected a conflict with actual revision, got {other:?}"),
        }
    }

    #[test]
    fn subscribe_stream_replays_then_goes_live() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "one",
            ExpectedRevision::Any,
            &[Event::new("PRE", b"".to_vec())],
        )
        .unwrap();
        s.append(
            "two",
            ExpectedRevision::Any,
            &[Event::new("OTHER", b"".to_vec())],
        )
        .unwrap();
        let sub = s.subscribe_stream("one", 0).unwrap();
        let first = sub
            .recv_timeout(Duration::from_secs(2))
            .expect("replay PRE");
        assert_eq!(first.type_, "PRE");
        s.append(
            "one",
            ExpectedRevision::Any,
            &[Event::new("LIVE", b"".to_vec())],
        )
        .unwrap();
        let second = sub.recv_timeout(Duration::from_secs(2)).expect("live LIVE");
        assert_eq!(second.type_, "LIVE");
        // the "two" stream's event must never arrive on a "one" subscription
        assert!(
            sub.try_recv().is_none() || sub.try_recv().map(|e| e.stream == "one").unwrap_or(true)
        );
    }

    #[test]
    fn subscribe_all_replays_then_goes_live() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "run",
            ExpectedRevision::Any,
            &[Event::new("A", b"1".to_vec())],
        )
        .unwrap();
        let sub = s.subscribe_all(0, &Filter::default()).unwrap();
        let first = sub.recv_timeout(Duration::from_secs(2)).expect("replay A");
        assert_eq!(first.type_, "A");
        s.append(
            "run",
            ExpectedRevision::Any,
            &[Event::new("B", b"2".to_vec())],
        )
        .unwrap();
        let second = sub.recv_timeout(Duration::from_secs(2)).expect("live B");
        assert_eq!(second.type_, "B");
    }

    #[test]
    fn read_all_filters_by_prefix() {
        let s = Store::open(":memory:").unwrap();
        s.append(
            "run-a",
            ExpectedRevision::Any,
            &[Event::new("X", b"1".to_vec())],
        )
        .unwrap();
        s.append(
            "other",
            ExpectedRevision::Any,
            &[Event::new("Y", b"2".to_vec())],
        )
        .unwrap();
        let filter = Filter {
            stream_prefix: Some("run-".to_string()),
        };
        let events = s.read_all(0, Direction::Forward, &filter).unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].type_, "X");
        assert_eq!(events[0].stream, "run-a");
    }

    #[test]
    fn concurrent_cross_connection_appends_serialize_without_spurious_lock_errors() {
        // Two SEPARATE connections (two `Store` handles on one on-disk db - the
        // two-process shape of a host's liveness-fault record racing a worker's
        // self-report) append to the SAME stream at once, with NO shared in-process mutex to
        // serialize them.
        // Under the default BEGIN DEFERRED a read->write upgrade with a concurrent writer
        // under WAL cannot be resolved by `busy_timeout` (SQLITE_BUSY_SNAPSHOT) and
        // surfaces as a hard `database is locked` backend error the optimistic layer
        // cannot retry. BEGIN IMMEDIATE takes the write lock up front, so the appenders
        // QUEUE and every write lands - which is what the module header promises and what
        // record_result_if_absent's compare-and-append relies on across connections. The
        // in-process contract test (`concurrent_appends_to_distinct_streams...`) cannot
        // reach this: its single `Mutex<Connection>` serializes the appends so they never
        // contend at the sqlite layer.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.db");
        let path = path.to_str().unwrap().to_string();

        // Open both connections up front (serialized) so we race only the appends.
        let a = Arc::new(Store::open(&path).unwrap());
        let b = Arc::new(Store::open(&path).unwrap());

        const ROUNDS: usize = 40;
        let barrier = Arc::new(std::sync::Barrier::new(2));

        let spawn_writer = |s: Arc<Store>, bar: Arc<std::sync::Barrier>| {
            std::thread::spawn(move || {
                let mut hard_errs = 0usize;
                for _ in 0..ROUNDS {
                    bar.wait();
                    match s.append(
                        "run",
                        ExpectedRevision::Any,
                        &[Event::new("R", b"x".to_vec())],
                    ) {
                        // A stale-expectation conflict is a legitimate optimistic outcome;
                        // a lock error is the regression this test guards against.
                        Ok(_) | Err(Error::Conflict { .. }) => {}
                        Err(_) => hard_errs += 1,
                    }
                }
                hard_errs
            })
        };

        let ha = spawn_writer(a.clone(), barrier.clone());
        let hb = spawn_writer(b.clone(), barrier.clone());
        let hard_errs = ha.join().unwrap() + hb.join().unwrap();
        assert_eq!(
            hard_errs, 0,
            "concurrent cross-connection appends must queue, never hard-fail with a lock error"
        );

        // Every one of the 2 * ROUNDS appends is durably recorded, with contiguous,
        // unique per-stream revisions - no lost write, no gap, no duplicated revision.
        let events = a.read_stream("run", 0, Direction::Forward).unwrap();
        assert_eq!(
            events.len(),
            2 * ROUNDS,
            "every concurrent append must be durably recorded"
        );
        let revs: Vec<Revision> = events.iter().map(|e| e.revision).collect();
        let expected: Vec<Revision> = (0..2 * ROUNDS as Revision).collect();
        assert_eq!(
            revs, expected,
            "per-stream revisions must stay contiguous and unique under concurrency"
        );
    }

    /// THE TYPED READ IS ANCHORED ON THE EVENT (spec 101): a typed read from a revision starts at
    /// that revision's EVENT and hands back everything the log recorded after it, in log order -
    /// so a row a stale writer reissued at the newest position under revision 0 (spec 71's
    /// corruption signature) is read after a run boundary at revision 1, where a fold can see the
    /// disorder, and a read from revision 0 still reads the whole stream rather than starting at
    /// the reissued row.
    #[test]
    fn a_typed_read_hands_back_a_reissued_row_where_the_log_recorded_it() {
        let store = Store::open(":memory:").unwrap();
        let events: Vec<Event> = ["Pre", "RunStarted", "Work", "Lesson"]
            .iter()
            .map(|t| Event::new(*t, b"{}".to_vec()))
            .collect();
        store
            .append("s", ExpectedRevision::NoStream, &events)
            .unwrap();
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("DELETE FROM events WHERE stream = 's' AND revision = 0", [])
                .unwrap();
            conn.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, \
                 revision) VALUES ('s', 'Pre', 'reissued', X'7b7d', '{}', 0, 0, 0)",
                [],
            )
            .unwrap();
        }
        let read = |from: Revision, selection: TypeSelection| -> Vec<(String, Revision)> {
            store
                .read_stream_typed("s", from, selection)
                .unwrap()
                .into_iter()
                .map(|e| (e.type_, e.revision))
                .collect()
        };
        let pairs = |v: &[(&str, Revision)]| -> Vec<(String, Revision)> {
            v.iter().map(|(t, r)| (t.to_string(), *r)).collect()
        };
        assert_eq!(
            read(0, TypeSelection::Except(&[])),
            pairs(&[("RunStarted", 1), ("Work", 2), ("Lesson", 3), ("Pre", 0)]),
            "revision 0 is the stream's start, whatever row now holds it"
        );
        assert_eq!(
            read(0, TypeSelection::Only(&["Pre", "Lesson"])),
            pairs(&[("Lesson", 3), ("Pre", 0)]),
            "an Only read hands back log order too"
        );
        assert_eq!(
            read(1, TypeSelection::Except(&["Lesson"])),
            pairs(&[("RunStarted", 1), ("Work", 2), ("Pre", 0)]),
            "the reissued row sits after the boundary event, so the slice from it holds it"
        );
        assert_eq!(
            read(3, TypeSelection::Only(&["Pre"])),
            pairs(&[("Pre", 0)]),
            "anchored on the event at revision 3, not on revisions at or above 3"
        );
        assert_eq!(
            read(4, TypeSelection::Except(&[])),
            pairs(&[]),
            "a revision past the stream's last reads nothing"
        );
    }

    /// Spec 71 - APPEND REFUSES DISORDER. Reproduces the incident's exact signature
    /// out of band: this shape is UNREACHABLE through the safe `append` API alone (a
    /// correct writer's revision cursor always strictly extends both position and
    /// revision order together, so it can never land at or below a revision the
    /// stream already holds - see [`Store::append`]'s own comment on that seek). A
    /// compaction that deletes a stream's revision-1 row leaves a hole; a stale
    /// writer (an older build, running its OWN insert - never this function) then
    /// reissues that freed revision at the stream's NEWEST position, exactly as the
    /// recorded incident's writer did after the log's derived-index compaction ran.
    /// The next honest append onto that stream must refuse rather than silently
    /// build past the disagreement, naming the stream, both revisions, and the
    /// likely cause.
    #[test]
    fn append_refuses_a_stream_whose_position_order_and_revision_order_already_disagree() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.db");
        let path = path.to_str().unwrap().to_string();
        let store = Store::open(&path).unwrap();

        // A healthy stream: revisions 0..=4, position order and revision order agree.
        for i in 0..5u8 {
            store
                .append("s", ExpectedRevision::Any, &[Event::new("E", vec![i])])
                .unwrap();
        }

        // Out-of-band: delete revision 1's row (the compaction's hole), then reissue
        // that freed revision as a brand-new row at the stream's newest position (the
        // stale writer's insert - this is exactly what `append` refuses to do itself,
        // so it can only be reproduced by going around it).
        {
            let conn = store.conn.lock().unwrap();
            conn.execute("DELETE FROM events WHERE stream = 's' AND revision = 1", [])
                .unwrap();
            conn.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, \
                 revision) VALUES ('s', 'E', 'reissued', X'00', '{}', 0, 0, 1)",
                [],
            )
            .unwrap();
        }
        // Position order for "s" is now: rev 0, rev 3, rev 4, rev 2, rev 1 (newest).
        // MAX(revision) is still 4; the position-order tail is revision 1.

        let err = store
            .append("s", ExpectedRevision::Any, &[Event::new("E", vec![9])])
            .expect_err("an append onto an already-disordered stream must refuse");
        match &err {
            Error::OutOfOrder {
                stream,
                attempted,
                recorded,
            } => {
                assert_eq!(stream, "s", "the refusal names the stream: {err}");
                assert_eq!(
                    *attempted, 2,
                    "names the revision it would have written: {err}"
                );
                assert_eq!(
                    *recorded, 4,
                    "names the revision already recorded that it would not sort after: {err}"
                );
            }
            other => panic!("expected Error::OutOfOrder, got {other:?}"),
        }
        let message = err.to_string();
        assert!(
            message.to_lowercase().contains("stale"),
            "the refusal names the likely cause: {message}"
        );
        assert!(
            message.contains("compaction"),
            "the refusal points at the likely cause's origin: {message}"
        );

        // Nothing was written: the disordered stream is exactly as it was before the
        // refused attempt.
        assert_eq!(
            store.read_stream("s", 0, Direction::Forward).unwrap().len(),
            5,
            "a refused append writes nothing"
        );

        // A correct append on a DIFFERENT, never-disordered stream is untouched: it
        // succeeds and reads back at revision 0, exactly as any first append does.
        store
            .append(
                "clean",
                ExpectedRevision::NoStream,
                &[Event::new("E", vec![1])],
            )
            .expect("a correct append on a healthy stream proceeds normally");
        let clean = store.read_stream("clean", 0, Direction::Forward).unwrap();
        assert_eq!(clean.len(), 1);
        assert_eq!(clean[0].revision, 0);
    }

    // --- Spec 60, criterion 5: the reclamation after a commit is reported, never propagated ---

    /// A store holding `rounds` recordings of one derived-index replay key, in one namespaced
    /// stream, plus a non-derived event the migration never touches. The duplication the migration sheds.
    fn seeded_with_duplicated_key(path: &str, rounds: usize) -> Store {
        let mut events = vec![Event::new("RunStarted", b"{}".to_vec())];
        for _ in 0..rounds {
            events.push(keyed(
                crate::contextgraph::TYPE_CODE_ENTITY_EXTRACTED,
                "gc/src/a.rs@h1#0",
            ));
        }
        pre_ledger_store_with(path, &[("run", events)])
    }

    /// An event of `type_` carrying the derived-index replay key `key`.
    fn keyed(type_: &str, key: &str) -> Event {
        Event::new(type_, b"{}".to_vec()).with_meta(rigger_domain::ingest::META_REPLAY_KEY, key)
    }

    /// A derived event of `type_` under the replay key `key`, valid from `secs`.
    fn derived_at(type_: &str, key: &str, secs: u64) -> Event {
        keyed(type_, key).with_valid_from(std::time::UNIX_EPOCH + Duration::from_secs(secs))
    }

    /// A store at `path` holding each `(stream, events)` batch, appended in order.
    fn store_with(path: &str, batches: &[(&str, Vec<Event>)]) -> Store {
        let s = Store::open(path).unwrap();
        for (stream, events) in batches {
            s.append(stream, ExpectedRevision::Any, events).unwrap();
        }
        s
    }

    /// A store at `path` holding each `(stream, events)` batch as the rows of a store recorded
    /// before the ledger, inserted in order: the derived events among them are rows this store
    /// refuses to append.
    fn pre_ledger_store_with(path: &str, batches: &[(&str, Vec<Event>)]) -> Store {
        let s = Store::open(path).unwrap();
        for (stream, events) in batches {
            insert_pre_ledger_rows(std::path::Path::new(path), stream, events);
        }
        s
    }

    /// THE PRE-LEDGER ROW INSERTER writes the rows a store recorded before it refused a derived
    /// append: each lands at the tail of its stream, at the stream's next revision and the log's
    /// next position, and reads back through the store as the event given - its id, type,
    /// payload, metadata and valid-time. A derived row inserted above a kept member of its group
    /// is the group's newest member, and the store appends after the rows at the revision they
    /// left the stream on.
    #[test]
    fn pre_ledger_rows_land_at_the_streams_tail_and_read_back_as_the_events_given() {
        use crate::contextgraph::{TYPE_CODE_ENTITY_EXTRACTED as CE, TYPE_EDGE_INFERRED as EI};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let s = store_with(
            path.to_str().unwrap(),
            &[
                ("run", vec![Event::new("RunStarted", b"{}".to_vec())]),
                ("other", vec![Event::new("RunStarted", b"{}".to_vec())]),
                (
                    "run",
                    vec![
                        Event::new("DecisionMade", b"{}".to_vec()).with_meta(META_GROUP, "gc/a.rs")
                    ],
                ),
            ],
        );
        let mut derived = derived_at(CE, "gc/a.rs@h2#0", 40).with_meta(META_GROUP, "gc/a.rs");
        derived.id = "derived".to_string();
        let mut unkeyed = Event::new(EI, vec![7])
            .with_valid_from(std::time::UNIX_EPOCH + Duration::from_secs(50));
        unkeyed.id = "unkeyed".to_string();

        let positions = insert_pre_ledger_rows(&path, "run", &[derived.clone(), unkeyed.clone()]);

        assert_eq!(positions, [4, 5], "the log's next positions, in order");
        let read: Vec<_> = s
            .read_stream("run", 2, Direction::Forward)
            .unwrap()
            .into_iter()
            .map(|e| {
                (
                    (e.stream, e.revision, e.position),
                    (e.id, e.type_, e.data, e.meta, e.valid_from),
                )
            })
            .collect();
        let given = |e: &Event| {
            (
                e.id.clone(),
                e.type_.clone(),
                e.data.clone(),
                e.meta.clone(),
                e.valid_from,
            )
        };
        assert_eq!(
            read,
            [
                (("run".to_string(), 2, 4), given(&derived)),
                (("run".to_string(), 3, 5), given(&unkeyed)),
            ]
        );
        assert_eq!(
            derived.valid_from,
            std::time::UNIX_EPOCH + Duration::from_secs(40),
            "the valid-time read back is the one the row was given"
        );
        assert_eq!(
            s.latest_in_group("run", "gc/a.rs").unwrap(),
            Some(GroupHead {
                position: 4,
                type_: CE.to_string(),
                meta: derived.meta.clone(),
            }),
            "a derived row above a kept member of its group is the group's newest member"
        );
        let next = s
            .append(
                "run",
                ExpectedRevision::Exact(3),
                &[Event::new("DecisionMade", b"{}".to_vec())],
            )
            .expect("the store appends at the revision the rows left the stream on");
        assert_eq!(next.last(), Some(6));
    }

    /// A value rendered into maintenance SQL stays one string literal, an embedded quote doubled.
    #[test]
    fn a_rendered_value_stays_one_sql_literal() {
        let types = ["it's".to_string(), "plain".to_string()];
        assert_eq!(
            [key_path("it's"), type_list(&types)],
            [r#"'$."it''s"'"#, "'it''s', 'plain'"]
        );
    }

    /// The number of rows the log holds for the seeded replay key, read through a connection of
    /// its own so the count is the file's and not the store's view of it.
    fn recordings_of_the_key(path: &str) -> i64 {
        // Read through the store's OWN key expression, so the count can never be of a key this
        // store spells differently from the way the test wrote it.
        let sql = format!(
            "SELECT COUNT(*) FROM events WHERE {} = ?1",
            key_expr(rigger_domain::ingest::META_REPLAY_KEY)
        );
        Connection::open(path)
            .unwrap()
            .query_row(&sql, params!["gc/src/a.rs@h1#0"], |r| r.get(0))
            .unwrap()
    }

    /// Spec 60, criterion 5: the post-commit step this store guards against failing really can
    /// fail, so the capture `a_compaction_that_fails_after_the_commit_still_reports_what_was_deleted`
    /// pins is not a defense against an imaginary error.
    ///
    /// A file the process cannot write is the reachable shape of every trigger: the rewrite needs
    /// to write both the database and a full copy of it, and either can be refused.
    ///
    /// FREE PAGES ARE PLANTED FIRST because the rewrite is triggered by the space there is to
    /// reclaim: on a file holding none, the honest answer is to skip the rewrite entirely, and a
    /// step that was never asked to write cannot report that it could not.
    #[test]
    fn the_real_compaction_step_reports_a_file_it_cannot_rewrite_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        drop(Store::open(path.to_str().unwrap()).unwrap());
        plant_free_pages(&path, 400);
        let readonly = Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )
        .unwrap();
        let err = compact_in_place(&readonly)
            .expect_err("a database this connection cannot write cannot be rewritten in place");
        assert!(
            matches!(err, Error::Backend(_)),
            "the step reports a backend failure; got {err:?}"
        );
    }

    // --- Spec 107, criterion 14: RECLAMATION STAGES IN MEMORY (`Store::reclaim_space`) ---

    /// A file-backed store at `dir`/events.db holding one event and roughly `rows` blobs' worth
    /// of free pages, with the path of its file.
    fn store_holding_free_pages(dir: &std::path::Path, rows: u64) -> (Store, std::path::PathBuf) {
        let path = dir.join("events.db");
        let s = store_with(
            path.to_str().unwrap(),
            &[("run", vec![Event::new("RunStarted", b"{}".to_vec())])],
        );
        plant_free_pages(&path, rows);
        (s, path)
    }

    /// `PRAGMA temp_store` as the store's OWN connection reports it: 0 is the build's default
    /// (a file in the temporary directory), 2 is memory.
    fn temp_store_of(s: &Store) -> i64 {
        s.conn
            .lock()
            .unwrap()
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap()
    }

    /// A file holding free pages is rewritten smaller, the bytes reported are the before-size the
    /// CALLER handed in less what the file occupies afterwards, and the copy the rewrite stages is
    /// held in memory: the store's own connection reports `temp_store` as memory after the call.
    #[test]
    fn reclaim_space_rewrites_a_file_holding_free_pages_smaller_and_stages_the_copy_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let (s, path) = store_holding_free_pages(dir.path(), 3_000);
        // The planted pages are folded out of the write-ahead log first, so the free space sits
        // in the main file and the main file is what the rewrite has to shrink.
        assert_eq!(pragma_i64(&path, "wal_checkpoint(TRUNCATE)"), 0);
        let measured_before = s.bytes_on_disk().expect("a file-backed store has a size");
        let main_before = file_len(&path);
        let pages_before = pragma_i64(&path, "page_count");
        assert_eq!(
            temp_store_of(&s),
            0,
            "the connection starts on the default, so memory afterwards is this call's doing"
        );
        // A before that is NOT the file's own size at the call: the report must be taken against
        // the figure handed in, never against a size the store measured again for itself.
        let handed = measured_before + 4_096;

        let reclaimed = s.reclaim_space(Some(handed));

        let after = s.bytes_on_disk().expect("a file-backed store has a size");
        assert!(
            after < measured_before,
            "the log must occupy less than it did: {measured_before} before, {after} after"
        );
        assert_eq!(
            reclaimed,
            Reclamation {
                reclaimed_bytes: Some(handed - after),
                compaction_ran: true,
                on_disk_measured: true,
                compaction_error: None,
            }
        );
        assert!(
            file_len(&path) < main_before,
            "the main file itself is rewritten smaller, not only its write-ahead log"
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), 0);
        assert!(pragma_i64(&path, "page_count") < pages_before);
        assert_eq!(
            temp_store_of(&s),
            2,
            "the rewrite's copy is staged in memory, on the store's own connection"
        );
    }

    /// The bytes the log lost saturate at zero: a caller whose before-size is below what the file
    /// occupies after the rewrite is told zero, never a wrapped figure.
    #[test]
    fn reclaim_space_reports_zero_when_the_file_ends_larger_than_the_before_it_was_handed() {
        let dir = tempfile::tempdir().unwrap();
        let (s, path) = store_holding_free_pages(dir.path(), 400);

        let reclaimed = s.reclaim_space(Some(1));

        assert_eq!(
            reclaimed,
            Reclamation {
                reclaimed_bytes: Some(0),
                compaction_ran: true,
                on_disk_measured: true,
                compaction_error: None,
            }
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), 0);
    }

    /// A caller with no before-size (a store with no file to measure) still has its free pages
    /// reclaimed, and is told the bytes were never measured rather than that they were zero.
    #[test]
    fn reclaim_space_handed_no_before_size_rewrites_and_reports_the_bytes_unmeasured() {
        let dir = tempfile::tempdir().unwrap();
        let (s, path) = store_holding_free_pages(dir.path(), 400);

        let reclaimed = s.reclaim_space(None);

        assert_eq!(
            reclaimed,
            Reclamation {
                reclaimed_bytes: None,
                compaction_ran: true,
                on_disk_measured: false,
                compaction_error: None,
            }
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), 0);
    }

    /// A file holding no free page is left exactly as it stands: not rewritten, zero bytes
    /// reported as the measurement whatever before-size was handed in, and the connection's
    /// `temp_store` untouched because no copy was staged.
    #[test]
    fn reclaim_space_leaves_a_file_holding_no_free_pages_unrewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let s = store_with(
            path.to_str().unwrap(),
            &[("run", vec![Event::new("RunStarted", b"{}".to_vec())])],
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), 0);
        let measured_before = s.bytes_on_disk().expect("a file-backed store has a size");
        let bytes_before = std::fs::read(&path).unwrap();
        let wal = format!("{}-wal", path.to_str().unwrap());
        let wal_before = std::fs::read(&wal).unwrap();

        let measured = s.reclaim_space(Some(measured_before + 4_096));
        let unmeasured = s.reclaim_space(None);

        assert_eq!(
            measured,
            Reclamation {
                reclaimed_bytes: Some(0),
                compaction_ran: false,
                on_disk_measured: true,
                compaction_error: None,
            }
        );
        assert_eq!(
            unmeasured,
            Reclamation {
                reclaimed_bytes: None,
                compaction_ran: false,
                on_disk_measured: false,
                compaction_error: None,
            }
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes_before,
            "the main file is byte-for-byte the file the call found"
        );
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            wal_before,
            "and nothing was written to its write-ahead log either"
        );
        assert_eq!(
            temp_store_of(&s),
            0,
            "no rewrite ran, so no copy was staged"
        );
    }

    /// The size a caller measures before its transaction is the main file PLUS its write-ahead
    /// log, the pair an operator's own `du` adds up; a store with no file behind it has none.
    #[test]
    fn bytes_on_disk_is_the_main_file_plus_its_write_ahead_log_and_none_without_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let s = store_with(
            path.to_str().unwrap(),
            &[("run", vec![Event::new("RunStarted", b"{}".to_vec())])],
        );
        let main = file_len(&path);
        let wal = file_len(std::path::Path::new(&format!(
            "{}-wal",
            path.to_str().unwrap()
        )));
        assert!(
            main > 1 && wal > 1,
            "both files must hold bytes, or a sum, a difference and a product could agree: \
             main {main}, wal {wal}"
        );

        assert_eq!(s.bytes_on_disk(), Some(main + wal));
        assert_eq!(Store::open(":memory:").unwrap().bytes_on_disk(), None);
    }

    // --- Spec 143, criterion 1: THE MOVE LOSES NO ROW ---

    /// What a move that left the archive nothing to give back, or gave it back, answers.
    fn archived(moved: usize, due: usize) -> Archived {
        Archived {
            moved,
            due,
            compaction_error: None,
        }
    }

    /// The seeded log and the files a row of the move's table acts on.
    struct Moving {
        log: std::path::PathBuf,
        archive: std::path::PathBuf,
        /// Every row the log held before the first move.
        before: Vec<Row>,
        /// The rows seeded due: the owner's episodic run stream rows below the cut.
        due: Vec<Row>,
        /// The position of the first seeded row at or above the cut, an episodic row of the
        /// owner's run stream, one position above a due row.
        cut: Position,
        /// The position of the first due row: nothing sits below it but kept rows.
        first_due: Position,
    }

    impl Moving {
        /// The log's rows less the due ones, `plus` the due rows of these positions.
        fn log_keeping(&self, plus: &[i64]) -> Vec<Row> {
            (self.before.iter())
                .filter(|r| !self.due.contains(r) || plus.contains(&r.0))
                .cloned()
                .collect()
        }

        /// The positions of the due rows.
        fn due_at(&self) -> Vec<i64> {
            self.due.iter().map(|r| r.0).collect()
        }

        /// The due rows but those at `less`, as the archive holds them (the bare stream name),
        /// with `foreign` among them, in position order.
        fn archived(&self, less: &[i64], foreign: Option<Row>) -> Option<Vec<Row>> {
            let mut rows: Vec<Row> = (self.due.iter())
                .filter(|r| !less.contains(&r.0))
                .map(|r| {
                    let mut r = r.clone();
                    r.1 = "run".to_string();
                    r
                })
                .chain(foreign)
                .collect();
            rows.sort_by_key(|r| r.0);
            Some(rows)
        }

        /// An archive row no move wrote, at `position` and `revision`, its id `id`.
        fn foreign(&self, position: i64, id: &str, revision: i64) -> Row {
            let mut row = self.archived(&[], None).unwrap()[0].clone();
            row.0 = position;
            row.3 = id.to_string();
            row.8 = revision;
            row
        }

        /// Write `row` into the archive file, creating it with a row for each record, as a rigger from
        /// before the blocks did.
        fn plant(&self, row: Row) {
            drop(Store::open(self.archive.to_str().unwrap()).unwrap());
            Connection::open(&self.archive)
                .unwrap()
                .execute(
                    &format!(
                        "INSERT INTO events ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
                    ),
                    params![row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8],
                )
                .unwrap();
        }
    }

    /// The message a file's refusing trigger aborts every delete with.
    const DELETE_REFUSED: &str = "the file refuses the delete";

    /// Refuse every delete from `table` of the file at `path` with [`DELETE_REFUSED`], or take that
    /// back.
    fn refuse_deletes(path: &std::path::Path, table: &str, refused: bool) {
        let sql = match refused {
            true => format!(
                "CREATE TRIGGER refuse BEFORE DELETE ON {table} \
                 BEGIN SELECT RAISE(ABORT, '{DELETE_REFUSED}'); END;"
            ),
            false => "DROP TRIGGER refuse;".to_string(),
        };
        Connection::open(path).unwrap().execute_batch(&sql).unwrap();
    }

    /// One step of a row of the move's table: what the test does to the files first, then what
    /// the move answers, what the log holds after it and what the archive holds (`None`: no file,
    /// absent or a directory).
    #[derive(Clone, Copy)]
    struct MoveStep {
        first: fn(&Moving),
        answer: fn(&Moving) -> Result<Archived, String>,
        log: fn(&Moving) -> Vec<Row>,
        archive: fn(&Moving) -> Option<Vec<Row>>,
    }

    /// One row of the move's table: the case, the positions the move is handed and the steps in
    /// order.
    type MoveCase = (&'static str, fn(&Moving) -> Vec<Position>, Vec<MoveStep>);

    /// THE MOVE LOSES NO ROW (spec 143): `Store::archive_episodes` moves the owner's episodic run
    /// stream rows at the positions it is handed to the archive file under the bare stream name, each
    /// once, and whatever stops it, the rewrite of the newest block included, leaves each due row in the
    /// log, in the archive or in both, the archive never left attached. An archive row the move did not
    /// write at a due row's position keeps that due row in the log; one at another position keeps none
    /// there, whatever its id and its revision. Kept types and another project's run stream stay in the
    /// log though their positions are handed over, a kept row the archive holds a copy of included, and
    /// so does an episodic row whose position is not, wherever it stands among those that are. The
    /// archive is left sealed (spec 237), one that held a row for each record too, with no row due
    /// included.
    #[test]
    fn archive_episodes_moves_each_due_row_once() {
        use crate::test_support::seed_episode_rows;

        let moved_all: MoveStep = MoveStep {
            first: |_| {},
            answer: |m| Ok(archived(m.due.len(), m.due.len())),
            log: |m| m.log_keeping(&[]),
            archive: |m| m.archived(&[], None),
        };
        let none_due = |first: fn(&Moving)| MoveStep {
            first,
            answer: |_| Ok(Archived::default()),
            log: |m| m.log_keeping(&[]),
            archive: |m| m.archived(&[], None),
        };
        // (case, the positions the move is handed, the steps in order)
        let below_the_cut: fn(&Moving) -> Vec<Position> = |m| (0..m.cut).collect();
        let cases: [MoveCase; 13] = [
            ("a fresh move", below_the_cut, vec![moved_all]),
            (
                "a rerun changes neither file",
                below_the_cut,
                vec![moved_all, none_due(|_| {})],
            ),
            (
                "a delete the log refuses, then a rerun without the refusal",
                below_the_cut,
                vec![
                    MoveStep {
                        first: |m| refuse_deletes(&m.log, "events", true),
                        answer: |_| Err(Error::Backend(DELETE_REFUSED.into()).to_string()),
                        log: |m| m.before.clone(),
                        archive: |m| m.archived(&[], None),
                    },
                    MoveStep {
                        first: |m| refuse_deletes(&m.log, "events", false),
                        ..moved_all
                    },
                ],
            ),
            (
                "an archive with a row for each due row, left by a stop before the delete",
                below_the_cut,
                vec![MoveStep {
                    first: |m| {
                        let copied = m.archived(&[], None).unwrap();
                        copied.into_iter().for_each(|row| m.plant(row));
                    },
                    ..moved_all
                }],
            ),
            (
                "a stop while the newest block is rewritten, then a rerun without it",
                below_the_cut,
                vec![
                    MoveStep {
                        first: |m| {
                            let archive = m.archive.to_str().unwrap();
                            (Store::open(m.log.to_str().unwrap()).unwrap())
                                .archive_episodes(archive, "alpha", "run", &[m.due[1].0 as u64])
                                .unwrap();
                            refuse_deletes(&m.archive, "blocks", true);
                        },
                        answer: |_| Err(Error::Backend(DELETE_REFUSED.into()).to_string()),
                        log: |m| m.log_keeping(&[m.due[0].0, m.due[2].0]),
                        archive: |m| m.archived(&[m.due[0].0, m.due[2].0], None),
                    },
                    MoveStep {
                        first: |m| refuse_deletes(&m.archive, "blocks", false),
                        answer: |_| Ok(archived(2, 2)),
                        ..moved_all
                    },
                ],
            ),
            (
                "an archive row at a due position with another id",
                below_the_cut,
                vec![MoveStep {
                    first: |m| m.plant(m.foreign(m.first_due as i64, "foreign", 1000)),
                    answer: |m| Ok(archived(m.due.len() - 1, m.due.len())),
                    log: |m| m.log_keeping(&[m.first_due as i64]),
                    archive: |m| {
                        m.archived(
                            &[m.first_due as i64],
                            Some(m.foreign(m.first_due as i64, "foreign", 1000)),
                        )
                    },
                }],
            ),
            (
                "an archive row at a due row's revision with its id and another position",
                below_the_cut,
                vec![MoveStep {
                    first: |m| m.plant(m.foreign(1_000_000, &m.due[0].3, m.due[0].8)),
                    archive: |m| {
                        m.archived(&[], Some(m.foreign(1_000_000, &m.due[0].3, m.due[0].8)))
                    },
                    ..moved_all
                }],
            ),
            (
                "an archive row copying a kept row below the cut",
                below_the_cut,
                vec![MoveStep {
                    first: |m| m.plant(m.before[0].clone()),
                    archive: |m| m.archived(&[], Some(m.before[0].clone())),
                    ..moved_all
                }],
            ),
            (
                "nothing due: every position below the first due row",
                |m| (0..m.first_due).collect(),
                vec![MoveStep {
                    log: |m| m.before.clone(),
                    archive: |_| None,
                    ..none_due(|_| {})
                }],
            ),
            (
                "nothing due, beside an archive with a row for each record",
                |_| Vec::new(),
                vec![MoveStep {
                    log: |m| m.before.clone(),
                    archive: |m| m.archived(&m.due_at(), Some(m.before[0].clone())),
                    ..none_due(|m| m.plant(m.before[0].clone()))
                }],
            ),
            (
                "no position",
                |_| Vec::new(),
                vec![MoveStep {
                    log: |m| m.before.clone(),
                    archive: |_| None,
                    ..none_due(|_| {})
                }],
            ),
            (
                "an episodic row passed over between two that move",
                |m| (0..m.cut).filter(|at| *at as i64 != m.due[1].0).collect(),
                vec![MoveStep {
                    answer: |_| Ok(archived(2, 2)),
                    log: |m| m.log_keeping(&[m.due[1].0]),
                    archive: |m| m.archived(&[m.due[1].0], None),
                    ..moved_all
                }],
            ),
            (
                "a directory at the archive path",
                below_the_cut,
                vec![MoveStep {
                    first: |m| std::fs::create_dir(&m.archive).unwrap(),
                    answer: |m| {
                        Err(Store::open(m.archive.to_str().unwrap())
                            .err()
                            .expect("a directory is no store file")
                            .to_string())
                    },
                    log: |m| m.before.clone(),
                    archive: |_| None,
                }],
            ),
        ];

        for (case, positions, steps) in cases {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("events.db");
            let s = Store::open(log.to_str().unwrap()).unwrap();
            let (due_at, seeded_cut) = seed_episode_rows(&s, "run");
            let before = rows_of(&log);
            let due: Vec<Row> = (due_at.iter())
                .map(|p| before.iter().find(|r| r.0 == *p as i64).unwrap().clone())
                .collect();
            let m = Moving {
                archive: dir.path().join("episodes.db"),
                log,
                first_due: due_at[0],
                cut: seeded_cut,
                before,
                due,
            };
            for (i, step) in steps.iter().enumerate() {
                (step.first)(&m);
                let answer = s
                    .archive_episodes(m.archive.to_str().unwrap(), "alpha", "run", &positions(&m))
                    .map_err(|e| e.to_string());
                let attached: Vec<String> = (s.conn.lock().unwrap())
                    .prepare("PRAGMA database_list")
                    .unwrap()
                    .query_map([], |r| r.get(1))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                assert_eq!(
                    (
                        answer,
                        rows_of(&m.log),
                        m.archive.is_file().then(|| sealed_rows(&m.archive)),
                        attached
                    ),
                    (
                        (step.answer)(&m),
                        (step.log)(&m),
                        (step.archive)(&m),
                        vec!["main".to_string()]
                    ),
                    "{case}, step {i}: the answer, the log's rows, the archive's rows and the \
                     databases the log's connection holds attached"
                );
            }
        }
    }

    /// THE PAIR IS JUDGED BY ITS TWO FILES (spec 315): an archive is the log's unless it holds a row
    /// past the last position the log handed out, a position whose row a move took still counting, or
    /// another id at a position both hold, whatever stream each row is of. Neither file is created or
    /// changed. One of the two that cannot be read is the error, which names that file: as the store's own
    /// error for a file that is no database, and for one whose rows alone are damaged as SQLite's.
    #[test]
    fn an_archive_is_the_logs_unless_a_row_of_it_is_past_the_log_or_another_event() {
        use crate::test_support::NOT_A_DATABASE_BYTES;
        /// What stands at a file's path.
        #[derive(Clone, Copy)]
        enum File {
            /// Nothing.
            Absent,
            /// No byte: what a move stopped before its schema committed leaves.
            Empty,
            /// [`NOT_A_DATABASE_BYTES`].
            NotADatabase,
            /// A store that handed out positions up to the first, and holds these `(position, id)`.
            Store(i64, &'static [(i64, &'static str)]),
            /// A store holding rows 1 and 2, each on a page of its own, the page of row 1 overwritten.
            Damaged,
            /// An archive whose records, these `(position, id)`, are sealed into blocks.
            Sealed(&'static [(i64, &'static str)]),
        }
        use File::{Absent, Damaged, Empty, NotADatabase, Sealed, Store as Holds};
        const PAGE: usize = 4096;
        let long = |id: &str| id.repeat(PAGE * 3 / 4);
        let plant = |path: &std::path::Path, stream: &str, file: File| match file {
            Absent => {}
            Empty => std::fs::write(path, b"").unwrap(),
            NotADatabase => std::fs::write(path, NOT_A_DATABASE_BYTES).unwrap(),
            Holds(head, rows) => {
                drop(Store::open(path.to_str().unwrap()).unwrap());
                let conn = Connection::open(path).unwrap();
                let insert = "INSERT OR IGNORE INTO events \
                              VALUES (?1, ?3, 't', ?2, x'', '{}', 0, 0, ?1)";
                let top = [(head, "moved")];
                for (position, id) in rows.iter().chain(top.iter().filter(|_| head > 0)) {
                    conn.execute(insert, params![position, id, stream]).unwrap();
                }
                conn.execute("DELETE FROM events WHERE id = 'moved'", [])
                    .unwrap();
            }
            Sealed(rows) => {
                let mut conn = Connection::open(path).unwrap();
                let tx = conn.transaction().unwrap();
                let rows = rows.iter().map(|(position, id)| {
                    let mut record =
                        Event::new("t", Vec::new()).appended_at(stream, *position as u64, None);
                    record.id = id.to_string();
                    Ok(record)
                });
                blocks::seal(&tx, rows, PAGE).unwrap();
                tx.commit().unwrap();
            }
            Damaged => {
                drop(Store::open(path.to_str().unwrap()).unwrap());
                let conn = Connection::open(path).unwrap();
                for (position, id) in [(1, "a"), (2, "b")] {
                    let insert = "INSERT INTO events VALUES (?1, ?3, 't', ?2, x'', '{}', 0, 0, ?1)";
                    (conn.execute(insert, params![position, long(id), stream])).unwrap();
                }
                drop(conn);
                let mut bytes = std::fs::read(path).unwrap();
                let row = long("a").into_bytes();
                let holding: Vec<usize> = (0..bytes.len() / PAGE)
                    .filter(|page| {
                        let page = &bytes[page * PAGE..][..PAGE];
                        page.windows(row.len()).any(|at| at == row)
                    })
                    .collect();
                assert_eq!(holding.len(), 1, "one page holds the row");
                bytes[holding[0] * PAGE..][..PAGE].fill(0xff);
                std::fs::write(path, bytes).unwrap();
            }
        };
        let no_database = {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("none.db");
            std::fs::write(&file, NOT_A_DATABASE_BYTES).unwrap();
            (Store::open(file.to_str().unwrap()).err())
                .expect("no store opens on it")
                .to_string()
        };
        let damaged = Error::Backend("database disk image is malformed".into()).to_string();
        // (case, the log, the archive, whether it is the log's, or the file at fault and its error)
        type Judged<'a> = Result<bool, (PairFile, &'a str)>;
        let cases: [(&str, File, File, Judged); 21] = [
            (
                "the log's top row moved",
                Holds(3, &[(1, "a")]),
                Holds(3, &[(3, "c")]),
                Ok(true),
            ),
            (
                "both hold a row, a move stopped",
                Holds(3, &[(2, "b"), (3, "c")]),
                Holds(3, &[(2, "b"), (3, "c")]),
                Ok(true),
            ),
            (
                "the log is past the archive",
                Holds(4, &[(4, "d")]),
                Holds(3, &[(3, "c")]),
                Ok(true),
            ),
            (
                "a row one past the log's head",
                Holds(3, &[(3, "c")]),
                Holds(4, &[(4, "d")]),
                Ok(false),
            ),
            (
                "another event at the head",
                Holds(3, &[(3, "c")]),
                Holds(3, &[(3, "z")]),
                Ok(false),
            ),
            (
                "another event below the head",
                Holds(9, &[(2, "b"), (9, "i")]),
                Holds(3, &[(2, "z"), (3, "c")]),
                Ok(false),
            ),
            (
                "a log with no position handed out",
                Holds(0, &[]),
                Holds(1, &[(1, "a")]),
                Ok(false),
            ),
            ("no log file", Absent, Holds(1, &[(1, "a")]), Ok(false)),
            (
                "no log file, an archive with no row",
                Absent,
                Holds(0, &[]),
                Ok(true),
            ),
            (
                "an archive with no row",
                Holds(1, &[(1, "a")]),
                Holds(0, &[]),
                Ok(true),
            ),
            (
                "an archive whose rows were taken out",
                Holds(1, &[(1, "a")]),
                Holds(9, &[]),
                Ok(true),
            ),
            (
                "an archive with no schema",
                Holds(1, &[(1, "a")]),
                Empty,
                Ok(true),
            ),
            (
                "a sealed archive, the log's top row moved",
                Holds(3, &[(1, "a")]),
                Sealed(&[(2, "b"), (3, "c")]),
                Ok(true),
            ),
            (
                "a sealed archive, a row one past the log's head",
                Holds(3, &[(3, "c")]),
                Sealed(&[(2, "b"), (4, "d")]),
                Ok(false),
            ),
            (
                "a sealed archive, another event below the head",
                Holds(9, &[(2, "b"), (9, "i")]),
                Sealed(&[(2, "z"), (3, "c")]),
                Ok(false),
            ),
            (
                "a sealed archive with no record, no log file",
                Absent,
                Sealed(&[]),
                Ok(true),
            ),
            (
                "an archive that is no database",
                Holds(1, &[(1, "a")]),
                NotADatabase,
                Err((PairFile::Archive, &no_database)),
            ),
            (
                "a log that is no database",
                NotADatabase,
                Holds(1, &[(1, "a")]),
                Err((PairFile::Log, &no_database)),
            ),
            (
                "neither is a database",
                NotADatabase,
                NotADatabase,
                Err((PairFile::Archive, &no_database)),
            ),
            (
                "a log with a damaged row",
                Damaged,
                Holds(1, &[(1, "a")]),
                Err((PairFile::Log, &damaged)),
            ),
            (
                "an archive with a damaged row",
                Holds(2, &[(1, "a"), (2, "b")]),
                Damaged,
                Err((PairFile::Archive, &damaged)),
            ),
        ];
        for (case, log_file, archive_file, expected) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (log, archive) = (dir.path().join("events.db"), dir.path().join("episodes.db"));
            plant(&log, "proj-p-run", log_file);
            plant(&archive, "run", archive_file);
            let bytes = || (std::fs::read(&log).ok(), std::fs::read(&archive).ok());
            let before = bytes();
            let judged = is_the_logs_archive(log.to_str().unwrap(), archive.to_str().unwrap());
            assert_eq!(
                judged.map_err(|(file, e)| (file, e.to_string())),
                expected.map_err(|(file, e)| (file, e.to_string())),
                "{case}"
            );
            assert!(
                bytes() == before,
                "{case}: neither file is created or changed"
            );
        }
    }

    /// What `archive` answers each read of the event interface with, by the read.
    fn answers(archive: &dyn EventStore) -> Vec<(String, String)> {
        let mut answers = Vec::new();
        let mut told = |read: String, answer: &dyn std::fmt::Debug| {
            answers.push((read, format!("{answer:?}")));
        };
        for (stream, from, dir) in [
            ("run", 0, Direction::Forward),
            ("run", 3, Direction::Backward),
            ("run", 99, Direction::Forward),
            ("none", 0, Direction::Forward),
        ] {
            let read = archive.read_stream(stream, from, dir);
            told(format!("read_stream {stream} {from} {dir:?}"), &read);
        }
        let prefixed = |prefix: &str| Filter {
            stream_prefix: Some(prefix.to_string()),
        };
        for (from, dir, filter) in [
            (0, Direction::Forward, Filter::default()),
            (2, Direction::Backward, prefixed("run")),
            (0, Direction::Forward, prefixed("runn")),
        ] {
            let read = archive.read_all(from, dir, &filter);
            told(format!("read_all {from} {dir:?} {filter:?}"), &read);
        }
        for filter in [Filter::default(), prefixed("runn")] {
            for (from, max) in (0..10).flat_map(|from| [(from, 0), (from, 1), (from, 3)]) {
                let read = archive.read_all_page(from, &filter, max);
                told(format!("read_all_page {from} {max} {filter:?}"), &read);
            }
        }
        told("log_head".into(), &archive.log_head());
        for type_ in ["GateVerdict", "none"] {
            let read = archive.last_position("run", type_);
            told(format!("last_position {type_}"), &read);
        }
        for selection in [
            TypeSelection::Only(&["SpawnRequested", "DecisionMade"]),
            TypeSelection::Except(&["SpawnRequested"]),
        ] {
            for from in [0, 3, 99] {
                let read = archive.read_stream_typed("run", from, selection);
                told(format!("read_stream_typed {from} {selection:?}"), &read);
            }
        }
        for stream in ["run", "none"] {
            let mut batches = Vec::new();
            let mut positions = Vec::new();
            for from in [0, 3, 99] {
                let sink = &mut |events: &[Event], head| {
                    batches.push((from, events.to_vec(), head));
                    Ok(())
                };
                archive.read_stream_batched(stream, from, 2, sink).unwrap();
            }
            let sink = &mut |some: &[Position]| {
                positions.push(some.to_vec());
                Ok(())
            };
            archive.read_stream_positions(stream, 2, sink).unwrap();
            told(format!("batches of {stream}"), &(batches, positions));
        }
        for group in ["g", "none"] {
            told(
                format!("group {group}"),
                &(
                    archive.latest_in_group("run", group),
                    archive.read_group("run", group, 0),
                    archive.read_group("run", group, 2),
                ),
            );
        }
        for types in [&["DecisionMade"][..], &["LessonLearned"], &[]] {
            let read = archive.read_by_record_id("run", types, "d-1");
            told(format!("read_by_record_id {types:?}"), &read);
        }
        let questions = archive.read_question_records("run");
        told("read_question_records".into(), &questions);
        told("whose".into(), &archive.whose());
        answers
    }

    /// A SEALED ARCHIVE READS AS ITS ROWS DID (spec 237): given an archive with a row for each record,
    /// some taken out of its streams' middle, when the next reset seals it with no row of the log due,
    /// then each read of the event interface answers as it did, and an append and both subscriptions are
    /// refused. Opened for one run it reads the records of that run and those that name none.
    #[test]
    fn a_sealed_archive_answers_each_read_as_its_rows_did() {
        use crate::test_support::{at, positions_of, prose};
        let dir = tempfile::tempdir().unwrap();
        let [log, archive] = ["events.db", "episodes.db"].map(|f| dir.path().join(f));
        let path = archive.to_str().unwrap();
        let of = |type_: &str, body: &str, run: &str| {
            let event = Event::new(type_, body.as_bytes().to_vec()).with_valid_from(at(7));
            match run {
                "" => event,
                run => event.with_meta(crate::run::META_RUN_ID, run),
            }
        };
        let question = r#"{"id":"d-1","question":{"spec":"s"}}"#;
        let rows = [
            ("run", of("SpawnRequested", &prose(1), "a")),
            (
                "run",
                of("GateVerdict", "{}", "a").with_meta(META_GROUP, "g"),
            ),
            ("runner", of("GateVerdict", "{}", "a")),
            ("run", of("AgentProgress", "{}", "a")),
            (
                "run",
                of("GateVerdict", "{}", "b").with_meta(META_GROUP, "g"),
            ),
            ("run", of("DecisionMade", question, "b")),
            ("run", of("DecisionMade", r#"{"id":"d-2"}"#, "")),
            ("run", of("SpawnRequested", &prose(2), "b")),
        ];
        let store = Store::open(path).unwrap();
        for (stream, event) in rows {
            (store.append(stream, ExpectedRevision::Any, &[event])).unwrap();
        }
        drop(store);
        let taken_out = "DELETE FROM events WHERE position = 4";
        Connection::open(path)
            .unwrap()
            .execute(taken_out, [])
            .unwrap();
        let before = answers(open_archive(path, None).unwrap().as_ref());
        let rows = rows_of(&archive);

        let log = Store::open(log.to_str().unwrap()).unwrap();
        let moved = log.archive_episodes(path, "alpha", "run", &[]).unwrap();

        assert_eq!(moved, Archived::default());
        assert_eq!(sealed_rows(&archive), rows);
        let sealed = open_archive(path, None).unwrap();
        for (was, is) in before.iter().zip(answers(sealed.as_ref())) {
            assert_eq!(*was, is);
        }
        let more = [Event::new("GateVerdict", Vec::new())];
        let refused = [
            (sealed.append("run", ExpectedRevision::Any, &more)).map(drop),
            (sealed.subscribe_all(0, &Filter::default())).map(drop),
            sealed.subscribe_stream("run", 0).map(drop),
        ];
        assert_eq!(
            refused.map(|answer| answer.unwrap_err().to_string()),
            ["event store: a sealed archive takes no more records"; 3]
        );
        for (run, its) in [("a", vec![1, 2, 7]), ("b", vec![5, 6, 7, 8])] {
            let of_run = open_archive(path, Some(run)).unwrap();
            let read = of_run.read_stream("run", 0, Direction::Forward).unwrap();
            assert_eq!(positions_of(&read), its, "run {run}");
            let page = of_run.read_all_page(0, &Filter::default(), 9).unwrap();
            let and_the_other_stream = page.iter().filter(|e| e.stream == "run").cloned();
            assert_eq!(read, and_the_other_stream.collect::<Vec<_>>(), "run {run}");
        }
    }

    /// A READER IS NOT DISTURBED BY A MOVE: an archive open to be read answers with the records it held
    /// when it was opened, each once, after a move took its one block in and replaced it; opened anew it
    /// answers with them all.
    #[test]
    fn an_archive_open_to_be_read_answers_as_it_was_while_a_move_replaces_its_block() {
        use crate::test_support::positions_of;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("episodes.db");
        let archive = archive.to_str().unwrap();
        let log = Store::open(dir.path().join("events.db").to_str().unwrap()).unwrap();
        let verdicts = [1, 2, 3].map(|n| Event::new("GateVerdict", vec![n]));
        (log.append("proj-alpha-run", ExpectedRevision::Any, &verdicts)).unwrap();
        let moves = |ended: &[Position]| {
            let moved = log.archive_episodes(archive, "alpha", "run", ended);
            assert_eq!(moved.unwrap(), archived(ended.len(), ended.len()));
        };
        let read = |archive: &dyn EventStore| {
            let all = archive.read_all(0, Direction::Forward, &Filter::default());
            positions_of(&all.unwrap())
        };
        moves(&[1, 2]);

        let open = open_archive(archive, None).unwrap();
        let first = open.read_all_page(0, &Filter::default(), 1).unwrap();
        moves(&[3]);

        assert_eq!(positions_of(&first), [1]);
        let rest = open.read_all_page(1, &Filter::default(), 9).unwrap();
        assert_eq!(positions_of(&rest), [2]);
        assert_eq!(read(open.as_ref()), [1, 2]);
        assert_eq!(
            read(open_archive(archive, None).unwrap().as_ref()),
            [1, 2, 3]
        );
    }

    /// A READ WRITES NOTHING TO A FILE WITH NO TABLE, which a sealing stopped before its commit leaves:
    /// it is an archive with no record.
    #[test]
    fn an_archive_file_with_no_table_reads_as_no_record_and_stays_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("episodes.db");
        std::fs::write(&path, b"").unwrap();
        let archive = open_archive(path.to_str().unwrap(), None).unwrap();
        let all = archive.read_all(0, Direction::Forward, &Filter::default());
        assert_eq!(
            (all.unwrap(), archive.log_head().unwrap()),
            (Vec::new(), None)
        );
        drop(archive);
        assert_eq!(file_len(&path), 0);
    }

    /// THE SPACE IS GIVEN BACK (spec 237): an archive of which more is free than used, as the sealing of
    /// one with a row for each record leaves it, is rewritten without what is free, by the next reset
    /// where that one stopped before it, no row due; and one of which no more is free than used, as the
    /// rewrite of its newest block leaves it, is not.
    #[test]
    fn an_archive_more_free_than_used_gives_its_space_back() {
        use crate::test_support::prose;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("episodes.db");
        let path = archive.to_str().unwrap();
        let log = Store::open(dir.path().join("events.db").to_str().unwrap()).unwrap();
        let reset = || log.archive_episodes(path, "alpha", "run", &[]).unwrap();
        let said: String = (0..80).map(prose).collect();
        let starts: Vec<Event> = (0..20)
            .map(|_| Event::new("SpawnRequested", said.clone().into_bytes()))
            .collect();
        (Store::open(path).unwrap())
            .append("run", ExpectedRevision::Any, &starts)
            .unwrap();
        let on_disk = || file_len(&archive) + file_len(&dir.path().join("episodes.db-wal"));
        let before = on_disk();
        let pages = || ["page_count", "freelist_count"].map(|of| pragma_i64(&archive, of));

        reset();
        assert_eq!(pages()[1], 0, "no page is left free");
        assert!(on_disk() * 10 < before, "{} of {before}", on_disk());

        let used = pages()[0];
        // (the pages free beside as many used, the pages the file is left with)
        for (free, left) in [(used, [2 * used, used]), (used + 1, [used, 0])] {
            // One page for the table, and the rest for what its one row does not hold there.
            let plant = format!(
                "CREATE TABLE junk (x BLOB);
                 INSERT INTO junk VALUES (zeroblob({}));
                 DROP TABLE junk;",
                (free - 1) * (pragma_i64(&archive, "page_size") - 4)
            );
            Connection::open(&archive)
                .unwrap()
                .execute_batch(&plant)
                .unwrap();
            assert_eq!(pages(), [used + free, free], "as planted");
            reset();
            assert_eq!(pages(), left, "{free} free beside {used}");
        }
    }

    /// A MOVE STANDS WHERE ITS ARCHIVE IS NOT COMPACTED: both its commits are made by then, so the failure
    /// is said beside what moved and is no error of the move, and the next gives the space back, no row
    /// due. The failure is injected, as the log's is in
    /// `a_compaction_that_fails_after_the_commit_still_reports_what_was_deleted`.
    #[test]
    fn a_move_whose_archive_is_not_compacted_still_answers_what_it_moved() {
        use crate::test_support::prose;
        let dir = tempfile::tempdir().unwrap();
        let [events, archive] = ["events.db", "episodes.db"].map(|f| dir.path().join(f));
        let path = archive.to_str().unwrap();
        let said: String = (0..80).map(prose).collect();
        let starts = |n: usize| vec![Event::new("SpawnRequested", said.clone().into_bytes()); n];
        store_with(path, &[("run", starts(20))]);
        // The archive's twenty places are the log's first, which the two due rows follow.
        let kept = vec![Event::new("DecisionMade", b"{}".to_vec()); 20];
        let seeded = [("proj-alpha-run", [kept, starts(2)].concat())];
        let log = store_with(events.to_str().unwrap(), &seeded);
        let mostly_free =
            || pragma_i64(&archive, "freelist_count") * 2 > pragma_i64(&archive, "page_count");

        let moved = log.archive_episodes_compacting_with(path, "alpha", "run", &[21, 22], |_| {
            Err(Error::Backend("database or disk is full".into()))
        });

        let answer = Archived {
            compaction_error: Some("event store: database or disk is full".into()),
            ..archived(2, 2)
        };
        assert_eq!(moved.map_err(|e| e.to_string()), Ok(answer));
        let places = |rows: Vec<Row>| rows.iter().map(|row| row.0).collect::<Vec<_>>();
        assert_eq!(places(rows_of(&events)), Vec::from_iter(1..=20));
        assert_eq!(places(sealed_rows(&archive)), Vec::from_iter(1..=22));
        assert!(mostly_free(), "the archive is as the failure left it");

        let again = log.archive_episodes(path, "alpha", "run", &[]).unwrap();
        assert_eq!((again, mostly_free()), (archived(0, 0), false));
    }

    /// Everything after a caller's commit is a REPORT, never an error return: the compacting step
    /// that fails is named in the `Reclamation` beside what the committed transaction deleted,
    /// which stays deleted.
    ///
    /// The failing step is INJECTED rather than provoked, because the real triggers (too little
    /// memory for the copy the rewrite stages, a writer holding the file past the busy timeout)
    /// are properties of the machine the test runs on. That the real step can fail at all is
    /// pinned separately by `the_real_compaction_step_reports_a_file_it_cannot_rewrite_as_an_error`.
    #[test]
    fn a_compaction_that_fails_after_the_commit_still_reports_what_was_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path_str = path.to_str().unwrap();
        let s = seeded_with_duplicated_key(path_str, 4);
        assert_eq!(s.delete_derived("run").unwrap(), 4);
        plant_free_pages(&path, 400);
        let free_before = pragma_i64(&path, "freelist_count");
        let before = s.bytes_on_disk();

        let reclaimed = s.reclaim_space_compacting_with(before, |_| {
            Err(Error::Backend("database or disk is full".into()))
        });

        assert_eq!(
            reclaimed,
            Reclamation {
                reclaimed_bytes: None,
                compaction_ran: true,
                on_disk_measured: true,
                compaction_error: Some(
                    Error::Backend("database or disk is full".into()).to_string()
                ),
            },
            "a reclamation whose step failed is unmeasured, not zero, and names the failure"
        );
        assert_eq!(
            pragma_i64(&path, "freelist_count"),
            free_before,
            "a step that failed reclaimed nothing: the free pages are still in the file"
        );
        assert_eq!(
            recordings_of_the_key(path_str),
            0,
            "and the committed migration stands whatever the reclamation reports"
        );
    }

    /// THE REMEDY THE REPORT PROMISES EXISTS. What triggers the rewrite is the space the file is
    /// holding free, never what an earlier step deleted, so the call after a failed reclamation
    /// reclaims what that failure left behind.
    ///
    /// The failure is injected on the first call and the REAL step runs on the second, over a
    /// file whose free pages are still sitting in it.
    #[test]
    fn a_rerun_reclaims_the_space_a_failed_reclamation_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (s, path) = store_holding_free_pages(dir.path(), 3_000);
        let free_before = pragma_i64(&path, "freelist_count");
        let pages_before = pragma_i64(&path, "page_count");
        assert!(
            free_before > 100,
            "the fixture must leave real free pages, or a reclaimed file and an untouched one \
             look identical; the freelist holds {free_before} page(s)"
        );
        let before = s.bytes_on_disk().expect("a file-backed store has a size");

        let first = s.reclaim_space_compacting_with(Some(before), |_| {
            Err(Error::Backend("database or disk is full".into()))
        });
        assert_eq!(
            first.compaction_error,
            Some(Error::Backend("database or disk is full".into()).to_string())
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), free_before);

        let second = s.reclaim_space(Some(before));

        let after = s.bytes_on_disk().expect("a file-backed store has a size");
        assert!(
            after < before,
            "the rerun must shrink the log: {before} before, {after} after"
        );
        assert_eq!(
            second,
            Reclamation {
                reclaimed_bytes: Some(before - after),
                compaction_ran: true,
                on_disk_measured: true,
                compaction_error: None,
            }
        );
        assert_eq!(pragma_i64(&path, "freelist_count"), 0);
        assert!(pragma_i64(&path, "page_count") < pages_before);
    }

    // --- THE DELETE OF THE DERIVED ROWS AND ITS COUNT ---

    /// One row of the events table, every column.
    type Row = (i64, String, String, String, Vec<u8>, String, i64, i64, i64);

    /// Every row the file at `path` holds, in position order, read through a connection of its
    /// own.
    fn rows_of(path: &std::path::Path) -> Vec<Row> {
        Connection::open(path)
            .unwrap()
            .prepare(&format!("SELECT {COLS} FROM events ORDER BY position"))
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every record the sealed archive at `path` holds, as [`rows_of`] reads a log's rows; and the
    /// statement a rigger from before the blocks reads an archive with first fails there, saying that a
    /// newer one sealed it.
    fn sealed_rows(path: &std::path::Path) -> Vec<Row> {
        let newest = "SELECT MAX(position) FROM events";
        let older = Connection::open(path)
            .unwrap()
            .query_row(newest, [], |r| r.get::<_, Option<i64>>(0));
        let refused = older.expect_err("an older rigger reads no sealed archive");
        let refused = refused.to_string();
        assert!(refused.contains("a newer rigger sealed"), "{refused}");
        let archive = open_archive(path.to_str().unwrap(), None).unwrap();
        let all = archive.read_all(0, Direction::Forward, &Filter::default());
        let row = |e: Event| {
            (
                e.position as i64,
                e.stream,
                e.type_,
                e.id,
                e.data,
                meta_json(&e.meta),
                to_nanos(e.valid_from),
                to_nanos(e.recorded_at),
                e.revision,
            )
        };
        all.unwrap().into_iter().map(row).collect()
    }

    /// A store at `path` whose stream `p-run` holds a run event, one row of each derived type
    /// ([`crate::retention::DERIVED_TYPES`]), keyed and not, an alias definition and a decision;
    /// the streams `p-run-x`, whose name starts with that stream's, and `q-run` hold one derived
    /// row each.
    fn store_holding_every_derived_type(path: &std::path::Path) -> Store {
        let derived = crate::retention::DERIVED_TYPES
            .iter()
            .enumerate()
            .map(|(i, type_)| match i % 2 {
                0 => keyed(type_, &format!("gc/a.rs@h1#{i}")),
                _ => Event::new(*type_, b"{}".to_vec()),
            });
        pre_ledger_store_with(
            path.to_str().unwrap(),
            &[
                (
                    "p-run",
                    std::iter::once(Event::new("RunStarted", b"{}".to_vec()))
                        .chain(derived)
                        .chain([
                            Event::new(
                                crate::contextgraph::TYPE_ALIAS_DEFINED,
                                br#"{"alias":"x","canonical":"y"}"#.to_vec(),
                            ),
                            Event::new("DecisionMade", b"{}".to_vec()),
                        ])
                        .collect(),
                ),
                (
                    "p-run-x",
                    vec![Event::new(
                        crate::retention::DERIVED_TYPES[0],
                        b"{}".to_vec(),
                    )],
                ),
                (
                    "q-run",
                    vec![Event::new(
                        crate::retention::DERIVED_TYPES[7],
                        b"{}".to_vec(),
                    )],
                ),
            ],
        )
    }

    /// Deleting the derived events and reclaiming the space they held leaves the log's
    /// write-ahead log empty while another connection holds the file open: the delete frees
    /// pages, so the reclamation rewrites the file and ends with the truncating checkpoint.
    #[test]
    fn a_derived_delete_and_its_reclamation_leave_the_write_ahead_log_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let derived = crate::retention::DERIVED_TYPES[0];
        let events: Vec<Event> = (0..3_000)
            .map(|i| match i % 3 {
                0 => Event::new("DecisionMade", vec![b'r'; 200]),
                _ => keyed(derived, &format!("gc/a{i}.rs@h1")),
            })
            .collect();
        let s = pre_ledger_store_with(path.to_str().unwrap(), &[("p-run", events)]);
        let held_open = crate::sqlite::open_connection(path.to_str().unwrap()).unwrap();

        let deleted = s.delete_derived("p-run").unwrap();
        let reclaimed = s.reclaim_space(s.bytes_on_disk());
        let wal = std::fs::metadata(format!("{}-wal", path.display())).map_or(0, |m| m.len());
        assert_eq!(
            (deleted, reclaimed.compaction_ran, wal),
            (2_000, true, 0),
            "the delete freed pages, so the reclamation ran and emptied the log"
        );
        drop(held_open);
    }

    /// The count and the delete reach every derived type of the one stream they are handed, and
    /// never a row of a stream whose name only starts with it, another stream, or a non-derived
    /// row: the count changes nothing, the delete removes exactly what it counted and answers
    /// that, and a second delete removes nothing.
    #[test]
    fn delete_derived_deletes_every_derived_type_of_one_stream_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let s = store_holding_every_derived_type(&path);
        let before = rows_of(&path);
        let counted = (
            s.count_derived("p-run").unwrap(),
            s.count_derived("p-run-x").unwrap(),
            s.count_derived("p-").unwrap(),
            rows_of(&path) == before,
        );
        let kept: Vec<Row> = before
            .iter()
            .filter(|row| {
                row.1 != "p-run" || !crate::retention::DERIVED_TYPES.contains(&row.2.as_str())
            })
            .cloned()
            .collect();

        assert_eq!(
            (
                counted,
                s.delete_derived("p-run").unwrap(),
                rows_of(&path),
                s.count_derived("p-run").unwrap(),
                s.delete_derived("p-run").unwrap(),
            ),
            ((8, 1, 0, true), 8, kept, 0, 0)
        );
    }
}
