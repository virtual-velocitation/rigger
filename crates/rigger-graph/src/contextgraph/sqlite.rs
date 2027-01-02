//! The context graph's SQLite file: its schema and migrations, the one transaction frame, the
//! [`Projector`] and what it is opened with, and its reads and prunes. A single connection behind a
//! mutex serializes the read-then-write of a fold.
//!
//! What keeps the file with the event log stands in the modules under it: what each event means to
//! the graph (`event_fold`), which positions of the log the file has folded ([`log_position`]), the
//! catch-up ([`catch_up`]), the appender (`appender`) and the rebuild ([`rebuild`]).

mod appender;
pub mod catch_up;
mod event_fold;
pub mod log_position;
pub mod rebuild;
#[cfg(test)]
mod test_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::{
    Edge, Error, Graph, Neighbors, Node, Rows, KIND_CODE_ENTITY, OWED_OLDER_RULE, PLACEHOLDER_SIGIL,
};
use crate::eventstore::{EventStore, Position};
use crate::sqlite::{open_connection, truncate_log};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS nodes (
  id TEXT NOT NULL, kind TEXT NOT NULL, attrs TEXT,
  project TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (id, project)
);
CREATE TABLE IF NOT EXISTS edges (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  from_id TEXT NOT NULL, to_id TEXT NOT NULL, rel TEXT NOT NULL,
  valid_from INTEGER NOT NULL, valid_to INTEGER, source INTEGER NOT NULL,
  project TEXT NOT NULL DEFAULT '',
  tier TEXT NOT NULL DEFAULT 'extracted'
);
CREATE INDEX IF NOT EXISTS idx_edges_from ON edges(from_id);
CREATE INDEX IF NOT EXISTS idx_edges_to ON edges(to_id);
CREATE TABLE IF NOT EXISTS aliases (alias TEXT PRIMARY KEY, canonical_id TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS applied (position INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS node_assertions (
  project TEXT NOT NULL, identity TEXT NOT NULL, generation TEXT NOT NULL, node_id TEXT NOT NULL,
  kind TEXT NOT NULL, attrs TEXT,
  PRIMARY KEY (project, identity, node_id)
);
CREATE INDEX IF NOT EXISTS idx_node_assertions_node ON node_assertions(project, node_id);
CREATE TABLE IF NOT EXISTS passed_over (position INTEGER PRIMARY KEY, cause TEXT NOT NULL);
";

/// The fold rule `graph.db` was folded under, recorded as the file's `user_version`. Rule 1 is
/// generations superseding their predecessors (spec 101): a file folded before it holds facts a
/// superseded generation asserted and has no assertion ledgers to retire them from. Rule 2 is
/// the shared node's one kind (spec 116): a file folded before it gave
/// a node the definitions of one file share the kind and line of the last one folded. Rule 3 is
/// the node addressed by its path (spec 119): a file folded before it holds a nested definition
/// at its flat `<file>::<leaf>` id rather than its path's, with no `CONTAINS` from its parent.
/// Rule 4 is a record's reference read as the id it names
/// ([`referenced_id`](super::query::referenced_id)): a file folded before it holds a record citing
/// lines of a file (`path:line`) ABOUT or GOVERNING an artifact at the citation rather than the
/// file. Rule 5 is a lesson's or finding's `file` read as one more location
/// ([`locations`](super::locations)): a file folded before it holds a record naming its location
/// by `file` with no ABOUT edge to that file. Rule 6 is a community membership held only by code
/// ([`holds_attachment`](super::holds_attachment)): a file folded before it keeps an `IN_COMMUNITY` edge live on a path whose
/// code retired while a record still names it. Rule 7 is the records-only fold: every derived type
/// is skipped, so a file folded before it holds the code, document and grouping facts the code
/// store's view now answers, and its rebuild swaps in only a refold that keeps every record fact it
/// holds (`rebuild::refuse_a_lossy_refold`). Rule 8 is the receipt of what an orchestrator's reader was given
/// folding to nothing (spec 245): a file folded before it holds a decision for each receipt a clone
/// of that rule or a later one entered on the record it shares, which its rebuild's refold leaves
/// out. A file at an older version that folded anything owes
/// one cold rebuild from the log ([`Projector::rebuild`], which only `rigger setup` runs) and
/// nothing folds into it incrementally until then. A rebuild's shadow records the rule it is
/// folded under the same way, from the moment it is opened, so one a binary of another rule left
/// is never resumed (`rebuild::open_shadow`).
pub const PROJECTION_VERSION: i64 = 8;

/// The assertion ledgers, dropped from a file at an older [`PROJECTION_VERSION`] so [`SCHEMA`]
/// recreates them in their current shape, and every table and view an older rule kept for the code
/// fold, which no rule since holds.
const DROP_LEDGERS: &str = "
DROP VIEW IF EXISTS live_node_assertions;
DROP VIEW IF EXISTS live_edge_assertions;
DROP TABLE IF EXISTS generations;
DROP TABLE IF EXISTS node_assertions;
DROP TABLE IF EXISTS edge_assertions;
DROP TABLE IF EXISTS retired_nodes;
DROP TABLE IF EXISTS detached_attachments;
DROP TABLE IF EXISTS relabel_owed;
DROP TABLE IF EXISTS refs;
DROP TABLE IF EXISTS proofs_owed;
DROP TABLE IF EXISTS pending_proof;
DROP TABLE IF EXISTS proofs;
";

/// Every table of [`SCHEMA`] beside `nodes` and `edges` that carries a `project` column: the
/// rows [`Projector::migrate_project`] re-keys with the facts, each only when the file holds it
/// with that column, since a file that owes its rebuild is opened as it stands and may predate
/// any of them.
const PROJECT_KEYED_LEDGERS: [&str; 1] = ["node_assertions"];

/// The bound [`catch_up::CATCH_UP_HORIZON`] adds its margin to (spec 124, THE CLOCKS): ten minutes, the
/// longest an appender ([`Projector::guarded`]) waits, counted from its lowest own position's
/// stamp, for its positions to fold - by its calls, or by its direct fold's retried opens past
/// another writer's write lock - before it returns them not folded, the gap left in the ledger.
const FOLD_LOCK_CEILING: Duration = Duration::from_secs(600);

/// Projector is the SQLite-backed RecordFold.
///
/// `project` is the plain project string `Namespaced::new` uses to build the `proj-<id>-`
/// stream prefix (spec 28): every node and edge this projector folds is stamped with it, so a
/// single shared backend can hold many projects without their nodes/edges ever mixing. It is
/// injected at construction, never derived a second way - the SAME identity that namespaces
/// the streams is the ONE source of truth for project scope on the graph.
pub struct Projector {
    conn: Mutex<Connection>,
    project: String,
    /// The graph file this projector was opened on, the one [`Projector::rebuild`] rebuilds.
    path: String,
    /// Where an older binary's failed fold left its mark beside this file ([`owed_mark`]): no cause
    /// of its rebuild, only what setup and the rebuild's swap remove.
    owed_mark: Option<PathBuf>,
    /// The event log [`Projector::catch_up`] folds this file forward from, once installed
    /// ([`Projector::with_log`]): none folds nothing forward.
    log: Option<CatchUpLog>,
    /// The identity of the event log this projector folds ([`Projector::with_store_identity`]):
    /// what the seeding and a rebuild record beside the `caught_up` cursor they create, and what
    /// the seeding and every catch-up compare the cursor's with ([`log_position::log_switched`]); empty for a
    /// projector told none.
    store: String,
    /// The longest an appender in [`Projector::guarded`] waits for its own positions to fold
    /// (spec 124, THE APPENDER): [`FOLD_LOCK_CEILING`], unless a test injects another
    /// (`with_lock_ceiling`, compiled for this crate's tests alone).
    lock_ceiling: Duration,
    /// Whether this projector's process holds the rebuild lock of its file
    /// ([`Projector::with_rebuild_lock`], which states what its appender answers then).
    holds_rebuild_lock: bool,
}

/// The event log a [`Projector::catch_up`] folds forward from: the opener installed
/// ([`Projector::with_log`]) and the log it opened, kept once an open succeeds so it is opened
/// once for the projector's life; a failed open keeps nothing, so the next call opens again.
struct CatchUpLog {
    open: Box<dyn Fn() -> Result<Arc<dyn EventStore>, Error> + Send + Sync>,
    opened: Mutex<Option<Arc<dyn EventStore>>>,
}

impl CatchUpLog {
    /// The log, opened by the first call that asks it and kept: the kept one when an open has
    /// succeeded, else what the opener answers now, kept when it is the log. The cache's lock is
    /// released as this returns, so no lock of it is held across a read of the log.
    fn opened(&self) -> Result<Arc<dyn EventStore>, Error> {
        let mut opened = self.opened.lock().unwrap();
        if let Some(log) = &*opened {
            return Ok(Arc::clone(log));
        }
        let log = (self.open)()?;
        *opened = Some(Arc::clone(&log));
        Ok(log)
    }
}

/// The file an older binary wrote beside the graph file at `path` when a fold into it failed - a
/// write lost to another writer's lock left the file current but missing an event; no fold writes
/// it now, and it is no cause of a rebuild (spec 124, THE MARK): the debt is the position missing
/// from the file's `applied` ledger, which `rigger setup`'s seeding of a file not yet carrying the
/// `caught_up` cursor reads against the log up to the bound [`Projector::seed_cursor`] names. It is
/// only removed: by setup once the file carries `caught_up` ([`Projector::forget_cursored_mark`]),
/// by the rebuild's swap ([`Projector::rebuild`]), and once the file is gone
/// ([`Projector::forget_orphaned_mark`]). `None` for an in-memory graph, which no rebuild outlives.
fn owed_mark(path: &str) -> Option<PathBuf> {
    (path != ":memory:").then(|| PathBuf::from(format!("{path}.owed")))
}

/// Why the graph file behind `conn` says it owes its rebuild: the older fold rule it records
/// ([`OWED_OLDER_RULE`]), or no cause - the [`owed_mark`] beside it is none (spec 124, THE MARK).
/// The one reading of the file's own records that [`Projector::owed_because`] answers and
/// [`Projector::rebuild`] pays on.
fn owed_by_file(conn: &Connection) -> Result<Vec<&'static str>, Error> {
    let mut causes = Vec::new();
    if rebuild_owed(conn)? {
        causes.push(OWED_OLDER_RULE);
    }
    Ok(causes)
}

/// What one [`Projector::prune`] reclaimed, both in the same transaction: the dead-run
/// decision/finding nodes it dropped (spec 21) and the superseded structural edges it reclaimed
/// beyond the retention boundary (spec 41). A plain count pair so `rigger reset --runs` reports
/// both, and a test can assert the superseded-edge reclamation off the return value without
/// reaching into the private edge table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneStats {
    /// Dead-run / pre-boundary decision and finding nodes removed (spec 21).
    pub nodes: usize,
    /// Superseded structural edges (`valid_to IS NOT NULL`) reclaimed because they were retired
    /// before the retention boundary - a prior run's cruft the log can re-derive (spec 41). A LIVE
    /// edge (`valid_to IS NULL`) is never counted here, because it is never reclaimed.
    pub superseded_edges: usize,
}

/// Why a graph file folds no catch-up of its own ([`catch_up::CatchUp::Inert`]): each is a file whose rebuild
/// seeds or repairs its cursor, or one no seeding has given a cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inert {
    /// The file a rebuild swapped in still owes that rebuild's tail ([`rebuild::REBUILD_STATE`]).
    RebuildState,
    /// The file records an older fold rule ([`OWED_OLDER_RULE`]).
    OlderRule,
    /// The file's `caught_up` cursor was recorded beside another log than the one its projector
    /// folds, or beside none ([`log_position::log_switched`]; spec 124, A LOG SWITCHED UNDER A STANDING GRAPH):
    /// the prefix it claims is not of this log, so the rebuild setup's seeding owes the file
    /// ([`catch_up::Seeding::Ran`]) seeds it anew.
    LogSwitched,
    /// The file carries no `caught_up` cursor.
    NoCursor,
}

/// What the one transaction frame ([`in_transaction`]) answers when it does not answer its
/// body's value (spec 124, EXISTING MECHANISMS): CONTENTION is read at the frame's IMMEDIATE open,
/// before [`be`] stringifies anything, so a caller decides by the variant, never by an error's
/// text.
#[derive(Debug)]
enum FrameError {
    /// The open met another connection's write lock past the busy timeout: SQLite's busy or
    /// locked code (CONTENTION), the error as SQLite gave it.
    Contended(rusqlite::Error),
    /// Every other failure: another open error, the body's, the settlement's or the commit's.
    Failed(Error),
    /// A direct fold met its own position already passed over: that position's `passed_over`
    /// cause, a recorded outcome rather than a lost fold, so the appender commits what the fold
    /// wrote beside it ([`Projector::guarded`]).
    Recorded(String),
    /// A catch-up cut (`catch_up::CatchUpCut`) found the `caught_up` cursor, read again under its write
    /// lock, at the position named outside the call's read - at or past the cut's last position,
    /// another writer having folded it, or below the position the page read from, a swap having
    /// lowered it - and folded nothing: the call reads one page again from there.
    Reread(Position),
    /// A catch-up cut found, under its write lock, that the file folds no catch-up of its own, for
    /// the cause named, and folded nothing.
    Inert(Inert),
}

impl From<Error> for FrameError {
    fn from(e: Error) -> Self {
        FrameError::Failed(e)
    }
}

impl FrameError {
    /// The domain's error for this frame error, for a caller that is not a fold, and for a rebuild
    /// pass, which fails on CONTENTION as on any failure: the text the open's error gives as
    /// [`be`] gives it, the failure's own error, or the recorded cause. A catch-up cut's decline
    /// ([`FrameError::Reread`], [`FrameError::Inert`]) is never unframed: only a catch-up cut
    /// declines, and its call answers each decline itself ([`Projector::catch_up`]).
    fn unframed(self) -> Error {
        match self {
            FrameError::Contended(e) => be(e),
            FrameError::Failed(e) => e,
            FrameError::Recorded(cause) => Error(cause),
            FrameError::Reread(_) | FrameError::Inert(_) => {
                unreachable!("a catch-up cut's decline is answered by its call, never unframed")
            }
        }
    }
}

impl Projector {
    /// Open (or create) the graph at `path`, scoped to `project` - the plain project string
    /// that namespaces this project's streams (`project_identity` / `StoreLocation::identity`).
    /// Every fold stamps that scope on each node and edge. A pre-spec-28 graph.db (no `project`
    /// column) that owes no rebuild is migrated in place, backfilling its existing rows with this
    /// identity, so a single-project deployment behaves exactly as before; one that owes it is
    /// refolded under this identity by that rebuild.
    pub fn open(path: &str, project: &str) -> Result<Self, Error> {
        let conn = open_connection(path).map_err(be)?;
        // A file that owes its rebuild is opened exactly as it stands: no schema, no migration,
        // no ledger drop. Every write it needs happens inside the rebuild's one transaction, so an
        // open racing that rebuild - a read, or a folding command about to refuse - can neither
        // undo nor observe half of it, and never waits on its lock.
        if !rebuild_owed(&conn)? {
            open_current(&conn, project)?;
        }
        Ok(Projector {
            conn: Mutex::new(conn),
            project: project.to_string(),
            path: path.to_string(),
            owed_mark: owed_mark(path),
            log: None,
            store: String::new(),
            lock_ceiling: FOLD_LOCK_CEILING,
            holds_rebuild_lock: false,
        })
    }

    /// Why this file says it owes its rebuild (spec 101): the older fold rule it records
    /// ([`OWED_OLDER_RULE`]), and none when it records none - the [`owed_mark`] beside it is no
    /// cause (spec 124, THE MARK). Read from the file on every call, so another process's
    /// [`Projector::rebuild`] is seen at once; it reads nothing else and writes nothing.
    pub fn owed_because(&self) -> Result<Vec<&'static str>, Error> {
        owed_by_file(&self.conn.lock().unwrap())
    }

    /// This projector, folding forward from the event log `open` opens ([`Projector::catch_up`],
    /// spec 124, WIRING): the store holding the log this file folds, already scoped to this
    /// projector's project, which each call reads as it is handed, laying no scope of its own over
    /// it. `open` is called by the first call that reads the log, never
    /// here, and the log it opens is kept for the projector's life; an open that fails keeps
    /// nothing, so the next call opens again.
    pub fn with_log(
        mut self,
        open: impl Fn() -> Result<Arc<dyn EventStore>, Error> + Send + Sync + 'static,
    ) -> Self {
        self.log = Some(CatchUpLog {
            open: Box::new(open),
            opened: Mutex::new(None),
        });
        self
    }

    /// This projector, folding the event log whose identity is `store` (spec 124, A LOG SWITCHED
    /// UNDER A STANDING GRAPH): the text its seeding ([`Projector::seed_cursor`]) and its rebuild's
    /// shadow open and drop ([`Projector::rebuild`]) record beside the `caught_up` cursor they
    /// create ([`log_position::create_cursor`]), and that the seeding and every [`Projector::catch_up`] call
    /// compare the cursor's with ([`log_position::log_switched`]).
    pub fn with_store_identity(mut self, store: String) -> Self {
        self.store = store;
        self
    }

    /// This projector, its appender waiting at most `ceiling` for its own positions to fold
    /// ([`Projector::guarded`], spec 124, THE APPENDER) in place of [`FOLD_LOCK_CEILING`]: what a
    /// test injects, compiled for this crate's tests alone, since production never calls it.
    #[cfg(test)]
    pub(crate) fn with_lock_ceiling(mut self, ceiling: Duration) -> Self {
        self.lock_ceiling = ceiling;
        self
    }

    /// Drop the [`owed_mark`] of the graph file at `path` once that file is gone: the mark speaks
    /// of a fold an older binary lost from that file alone, never of a file made in its place. A
    /// mark whose file stands is kept.
    pub fn forget_orphaned_mark(path: &str) -> Result<(), Error> {
        match owed_mark(path).filter(|_| !Path::new(path).exists()) {
            Some(mark) => remove_if_present(mark),
            None => Ok(()),
        }
    }

    /// Run `body` in ONE transaction on this file's connection, held under its lock for the
    /// whole of it ([`in_transaction`]): the one lock -> transaction -> body -> commit frame,
    /// taken by each method that writes in a transaction. The lock is released when this returns.
    fn transact<T, E>(
        &self,
        body: impl FnOnce(&Transaction) -> Result<T, E>,
    ) -> Result<T, FrameError>
    where
        FrameError: From<E>,
    {
        in_transaction(&mut self.conn.lock().unwrap(), body)
    }

    /// The WHOLE live projection for this project: every node plus every currently-valid edge
    /// (`valid_to IS NULL`), read DIRECTLY (spec 45, criterion 2 - the direct-projection read the
    /// dedicated `/api/graph` provider consults). Unlike
    /// [`ContextGraph::subgraph`](super::ContextGraph::subgraph) it takes no seed and walks no hop -
    /// it returns the full graph, so a whole-graph overview and a
    /// seeded neighborhood both reach any node the projection holds (the fix for the never-built
    /// repo whose run-seed set is empty). Read isolation (spec 28, criterion 2): scoped to
    /// `self.project` exactly like `subgraph`, so on a shared backend it returns only this project's
    /// nodes and edges. Deterministic by construction (spec 45): the rows are ORDERed so the read
    /// itself sorts, independent of any downstream fold. Read-only; a fresh/empty graph yields an
    /// empty [`Graph`], never an error.
    pub fn whole(&self) -> Result<Graph, Error> {
        let conn = self.conn.lock().unwrap();
        let mut nstmt = conn
            .prepare(
                "SELECT id, kind, attrs FROM nodes
                 WHERE project = ?1
                 ORDER BY id",
            )
            .map_err(be)?;
        let nodes: Vec<Node> = nstmt
            .query_map(params![self.project], row_to_node)
            .map_err(be)?
            .collect::<Result<_, _>>()
            .map_err(be)?;

        let mut estmt = conn
            .prepare(
                "SELECT from_id, to_id, rel, valid_from, source, tier FROM edges
                 WHERE valid_to IS NULL AND project = ?1
                 ORDER BY from_id, to_id, rel, valid_from",
            )
            .map_err(be)?;
        let edges: Vec<Edge> = estmt
            .query_map(params![self.project], row_to_edge)
            .map_err(be)?
            .collect::<Result<_, _>>()
            .map_err(be)?;

        Ok(Graph { nodes, edges })
    }

    /// Prune the given nodes and every edge that touches them from the graph, returning the
    /// number of nodes actually removed (spec 21, unit 2). This is the single graph-mutation
    /// authority `rigger reset --runs` uses to shed dead-run noise: the composition root
    /// derives the superseded / pre-boundary decision and finding node ids from the ONE
    /// run-attribution primitive (`run::run_attribution` + `run::live::kept`) and passes
    /// them here. A `LessonLearned` node is never in that set (a lesson is exempt from
    /// attribution) and no node of a clone's newest run is ever in it, so this deletes EXACTLY what
    /// it is given - the keep invariant (every lesson plus each clone's newest run, including an id
    /// reused across a dead run AND a kept one) is the caller's derivation, this is only
    /// the mutation.
    ///
    /// The `applied` position ledger is left UNTOUCHED, so a later replay of the same events
    /// is a no-op that never resurrects a pruned node: the prune drops from the graph WITHOUT
    /// wiping the store, which is exactly `reset --runs`'s contract. Both deletes run in one
    /// transaction so a pruned node never outlives its edges (or the reverse) on a crash.
    ///
    /// `superseded_before` extends the SAME prune authority to reclaim the superseded-edge
    /// accumulation (spec 41): when `Some(boundary)` it also reclaims every SUPERSEDED structural
    /// edge (`valid_to IS NOT NULL`) retired before `boundary` - a nanosecond-since-epoch cutoff in
    /// the graph's own [`crate::eventstore::to_nanos`] time base, derived by the composition root from the first kept
    /// run's `RunStarted` (of the SAME runs whose nodes are kept). Such an edge is a
    /// prior run's dead cruft: no live query reads it (grounding filters `valid_to IS NULL`) and the
    /// log re-derives it on a rebuild. A LIVE edge (`valid_to IS NULL`) is NEVER matched, so the safe
    /// superset grounding reads is untouched; an edge retired at or after the boundary (recent
    /// history) is kept, so the window is a bounded, not cumulative, tail. `None` reclaims no edge
    /// (a legacy store with no run boundary, or a node-only prune), preserving the pre-spec-41
    /// behavior. Project-scoped like the node deletes, and in the SAME transaction, so the whole
    /// prune is atomic.
    pub fn prune(
        &self,
        node_ids: &[String],
        superseded_before: Option<i64>,
    ) -> Result<PruneStats, Error> {
        self.transact(|tx| prune_in(tx, &self.project, node_ids, superseded_before))
            .map_err(FrameError::unframed)
    }

    /// A read-only PREVIEW of what [`Projector::prune`] would remove (spec 68, "the reset surface"): the
    /// SAME two predicates [`Projector::prune`]'s deletes select, each run as a `SELECT COUNT(*)` instead of
    /// a `DELETE` - how many of `node_ids` are actually present as this project's nodes, and how
    /// many edges are retired before `superseded_before`. No transaction, no row touched, no
    /// write lock taken, so `rigger reset`'s bare-menu preview can read this on every invocation
    /// without ever pruning anything itself, and its printed numbers can never drift from what a
    /// real `--runs` removes because both read the identical WHERE clauses.
    ///
    /// Scoped to `self.project` exactly like [`Projector::prune`] - a shared backend never counts another
    /// project's same-id node or edge.
    ///
    /// The `superseded_edges` count EXCLUDES any edge that touches a `node_ids` member. `prune`
    /// deletes every edge referencing a dropped node FIRST, unconditionally, via the same
    /// transaction's node-cascade delete - so such an edge is already gone by the time `prune`'s
    /// own boundary delete runs and is never counted toward ITS `superseded_edges`. A decision
    /// that superseded a prior GOVERNS-bearing decision (invalidating that predecessor's edges)
    /// and is itself later dropped as a dead-run node is the exact shape this closes: without the
    /// exclusion, this preview would count that predecessor's edges under BOTH `nodes` (via the
    /// node cascade) and `superseded_edges` (via the boundary predicate), overstating what a real
    /// prune actually removes - the one drift this function exists to make impossible.
    pub fn count_prunable(
        &self,
        node_ids: &[String],
        superseded_before: Option<i64>,
    ) -> Result<PruneStats, Error> {
        let ids_json = serde_json::to_string(node_ids).map_err(be)?;
        let conn = self.conn.lock().unwrap();
        let nodes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM nodes
                 WHERE id IN (SELECT value FROM json_each(?1)) AND project = ?2",
                params![ids_json, self.project],
                |r| r.get(0),
            )
            .map_err(be)?;
        let superseded_edges: i64 = match superseded_before {
            Some(before) => conn
                .query_row(
                    &superseded_edges_sql(
                        "SELECT COUNT(*)",
                        "AND from_id NOT IN (SELECT value FROM json_each(?3))
                         AND to_id NOT IN (SELECT value FROM json_each(?3))",
                    ),
                    params![before, self.project, ids_json],
                    |r| r.get(0),
                )
                .map_err(be)?,
            None => 0,
        };
        Ok(PruneStats {
            nodes: nodes.max(0) as usize,
            superseded_edges: superseded_edges.max(0) as usize,
        })
    }

    /// Compact the on-disk graph file after a [`Projector::prune`], returning the bytes reclaimed, or `None`
    /// when a reader held the write-ahead log (spec 46, criterion 3). [`Projector::prune`] drops superseded
    /// projection ROWS, but SQLite keeps the freed pages inside `graph.db` on a freelist for
    /// reuse, so the file stays as LARGE on disk as before the prune even though those rows are
    /// gone. `VACUUM` rebuilds the database without those free pages, then a `TRUNCATE`
    /// checkpoint ([`truncate_log`]) folds the WAL side-file back so the MAIN file actually
    /// shrinks on disk immediately, which is what a consumer inspecting the file then sees. A
    /// reader holding a snapshot of the log declines that checkpoint, so the shrink lands only at
    /// a later one and the bytes reclaimed are unmeasured: `None`, never a count the file on disk
    /// contradicts.
    ///
    /// This reclaims DISK ONLY. `VACUUM` changes NO query result and gives NO query or fold
    /// speedup: the row-count reduction that speeds reads is [`Projector::prune`]'s job, not `compact`'s. The
    /// projection is a persistent, incrementally-maintained file - `apply` folds only unseen log
    /// positions and `open` runs idempotent migrations without re-folding history - so a
    /// freelist-bloated file is never itself a slower query or a slower open; the only thing
    /// `compact` changes is the file's SIZE on disk.
    ///
    /// It is the DISK counterpart to `prune`'s ROW reclamation and the SAME graph-mutation
    /// authority - never a second connection opened elsewhere. It is a pure projection-file
    /// rebuild: it never touches the event log (the source of truth) and never changes a query
    /// result, only the file size, so it is safe to run unconditionally after every prune. The
    /// reclaimed byte count is the drop in `page_count * page_size` across the `VACUUM`; a
    /// no-op-shaped compaction (nothing was freed) simply reclaims 0 bytes.
    pub fn compact(&self) -> Result<Option<u64>, Error> {
        let conn = self.conn.lock().unwrap();
        let page_size: i64 = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .map_err(be)?;
        // `page_count` counts the freelist pages the prune's deletes freed, so this is the
        // pre-VACUUM file size; after the VACUUM it is the compacted count.
        let before: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(be)?;
        conn.execute_batch("VACUUM").map_err(be)?;
        // Fold the WAL back into the main file so the shrink lands on disk now, not at some later
        // checkpoint - the reported reclamation must match the file size on disk, so a checkpoint
        // a reader declined reports none.
        if !truncate_log(&conn).map_err(be)? {
            return Ok(None);
        }
        let after: i64 = conn
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(be)?;
        let reclaimed_pages = before.saturating_sub(after).max(0) as u64;
        Ok(Some(reclaimed_pages * page_size.max(0) as u64))
    }

    /// Re-scope every row tagged `from` to `to` - every node and edge, and every row of each
    /// [`PROJECT_KEYED_LEDGERS`] table the file holds - in ONE transaction, returning the number
    /// of NODES moved. Moving the ledgers with the facts keeps the migrated identity's current
    /// generation and its assertions live under `to`, so its next generation supersedes the one
    /// it held under `from` rather than folding as its first. A file that owes its rebuild is
    /// opened as it stands and may hold none of the ledgers, or, folded before spec 28, `nodes`
    /// and `edges` with no `project` column; each table it does not hold, or holds without that
    /// column, is skipped, since it tags no row to move and the rebuild the file owes refolds it
    /// under the current identity.
    /// This is the graph analog of
    /// [`Store::rename_stream_prefix`](rigger_persistence::eventstore::sqlite::Store::rename_stream_prefix) for
    /// the spec-09 identity migration (spec 28 GC5 backward-compat): a single-project deployment
    /// runs under its basename identity, folding graph rows tagged with it, then mints
    /// `.rigger/project.id`; the migration renames its event streams `proj-<legacy>-` ->
    /// `proj-<minted>-`, but because the graph folds incrementally the renamed streams are NEVER
    /// re-folded, so the pre-mint rows keep the legacy scope. Re-keying them to the minted
    /// identity keeps the read filter (criterion 2) returning that history, so the deployment
    /// behaves EXACTLY as before the mint. The SAME injected identity that namespaces the
    /// streams stays the ONE source of truth for the graph's project scope - this only re-derives
    /// it onto the pre-mint rows, never a second source of truth.
    ///
    /// The caller (the identity migration) re-keys BEFORE recording the migration decision, so
    /// the minted scope is still empty on the graph and no re-keyed table's composite key, each
    /// carrying `project`, collides. A failed update in any table fails the whole migration with
    /// its error and moves nothing. A no-op returning 0 when nothing is tagged `from`, so a
    /// re-open after the migration re-keys nothing (idempotent, mirroring `rename_stream_prefix`).
    pub fn migrate_project(&self, from: &str, to: &str) -> Result<usize, Error> {
        self.transact(|tx| {
            // Every table re-keys in the same transaction so a crash never leaves an edge under
            // the old scope while its endpoint node moved, or a generation behind its facts, on a
            // shared backend.
            // A table the file lacks, or holds without its `project` column, has no row to move.
            let rekey = |table: &str| {
                column_exists(tx, table, "project").and_then(|keyed| match keyed {
                    true => tx
                        .execute(
                            &format!("UPDATE {table} SET project = ?2 WHERE project = ?1"),
                            params![from, to],
                        )
                        .map_err(be),
                    false => Ok(0),
                })
            };
            rekey("edges")?;
            let nodes = rekey("nodes")?;
            for table in PROJECT_KEYED_LEDGERS {
                rekey(table)?;
            }
            Ok::<_, Error>(nodes)
        })
        .map_err(FrameError::unframed)
    }
}

/// The run-closure prune [`Projector::prune`] applies, inside the caller's transaction `tx` on the
/// graph of `project`: the one body `rigger reset --runs` and a rebuild's pruned copy both prune
/// through.
fn prune_in(
    tx: &Transaction,
    project: &str,
    node_ids: &[String],
    superseded_before: Option<i64>,
) -> Result<PruneStats, Error> {
    let ids_json = serde_json::to_string(node_ids).map_err(be)?;
    // Delete every edge referencing a pruned node from EITHER end - a superseded
    // decision's DECIDED/GOVERNS/SUPERSEDES edges and a finding's ABOUT/RAISED edges,
    // whether currently valid or already invalidated - so no edge dangles to a gone node.
    // Scoped to THIS project (spec 28 criterion 3): on a shared backend another project may
    // hold an edge that shares a from_id/to_id with a pruned id, and `reset --runs` must
    // never touch it - the SAME injected project the fold stamps is the ONE scope. An empty
    // `node_ids` yields `[]`, so `json_each` matches nothing and this is a 0-row no-op - the
    // superseded-edge reclamation below still runs.
    tx.execute(
        "DELETE FROM edges
         WHERE (from_id IN (SELECT value FROM json_each(?1))
             OR to_id IN (SELECT value FROM json_each(?1)))
           AND project = ?2",
        params![ids_json, project],
    )
    .map_err(be)?;
    // Scoped identically: the composite (id, project) key lets the SAME id live under many
    // projects, so pruning project P's dead-run node leaves project Q's same-id node intact.
    let nodes = tx
        .execute(
            "DELETE FROM nodes
             WHERE id IN (SELECT value FROM json_each(?1)) AND project = ?2",
            params![ids_json, project],
        )
        .map_err(be)?;
    // Spec 41: reclaim superseded structural edges retired before the retention boundary
    // ([`superseded_edges_sql`]). `valid_to < ?1` makes this LIVE-safe by construction - a live
    // edge's NULL `valid_to` is before no boundary, so it is never matched, so grounding, blast-radius, and the two-view safe superset are untouched. STRICT
    // `<`: an edge whose `valid_to` equals the boundary was retired at the instant the active
    // run began, so it is recent history the window keeps, not cumulative cruft. Project-scoped
    // like the node deletes and in this same transaction, so the whole prune is atomic. `None`
    // reclaims nothing (a legacy store with no run boundary, or a node-only prune).
    let superseded_edges = match superseded_before {
        Some(before) => tx
            .execute(
                &superseded_edges_sql("DELETE", ""),
                params![before, project],
            )
            .map_err(be)?,
        None => 0,
    };
    Ok(PruneStats {
        nodes,
        superseded_edges,
    })
}

/// Run `body` in ONE transaction on `conn` and commit it: the one IMMEDIATE transaction -> body ->
/// commit frame of this file; [`open_current`] keeps its own immediate transaction
/// on the shared connection it is handed. The open takes the write lock (spec 122), so a frame
/// meeting a lock another connection holds fails at its open once the busy timeout passes, before
/// `body` runs - [`FrameError::Contended`] for SQLite's busy or locked code, read there before
/// anything stringifies it, and [`FrameError::Failed`] for any other open error (spec 124) - and a
/// `body` that reads before it writes never finds its read outdated by another's commit. A `body`
/// that fails - with the domain's error, which is [`FrameError::Failed`], or a frame error of its
/// own - or a commit that does, leaves nothing written - the transaction rolls back whole as it drops.
fn in_transaction<T, E>(
    conn: &mut Connection,
    body: impl FnOnce(&Transaction) -> Result<T, E>,
) -> Result<T, FrameError>
where
    FrameError: From<E>,
{
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                FrameError::Contended(e)
            }
            _ => FrameError::Failed(be(e)),
        })?;
    let answer = body(&tx)?;
    tx.commit().map_err(be)?;
    Ok(answer)
}

/// Remove the file at `path`, if there is one: a file already gone is what removing it asks for,
/// and any other failure is reported naming the file ([`failed_at`]).
fn remove_if_present(path: impl AsRef<Path>) -> Result<(), Error> {
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error(failed_at(path, e))),
        _ => Ok(()),
    }
}

/// The one spelling of a filesystem failure on the file at `path`: `<path>: <io error>`.
fn failed_at(path: impl AsRef<Path>, e: std::io::Error) -> String {
    format!("{}: {e}", path.as_ref().display())
}

/// Whether the file behind `conn` holds a table named `name`.
fn has_table(conn: &Connection, name: &str) -> Result<bool, Error> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
    .map_err(be)
}

/// The fold rule `conn`'s file records ([`PROJECTION_VERSION`]): 0 for a file that records none.
fn fold_rule(conn: &Connection) -> Result<i64, Error> {
    conn.pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(be)
}

/// Whether `conn`'s file records a fold rule older than [`PROJECTION_VERSION`].
fn stale(conn: &Connection) -> Result<bool, Error> {
    Ok(fold_rule(conn)? < PROJECTION_VERSION)
}

/// Whether the file behind `conn` owes its cold rebuild: it records an older fold rule AND folded
/// something under it. A file at the old rule that never folded anything holds nothing a rebuild
/// could change.
fn rebuild_owed(conn: &Connection) -> Result<bool, Error> {
    if !stale(conn)? {
        return Ok(false);
    }
    if !has_table(conn, "applied")? {
        return Ok(false);
    }
    conn.query_row("SELECT EXISTS (SELECT 1 FROM applied)", [], |r| r.get(0))
        .map_err(be)
}

/// Bring a file that owes no rebuild to the current schema. One at an older fold rule has folded
/// nothing, so it takes the current shape and version at once, in one immediate transaction that
/// reads the version again under its lock: two first opens never both drop ledgers the other has
/// begun to fill.
fn open_current(conn: &Connection, project: &str) -> Result<(), Error> {
    if !stale(conn)? {
        return schema(conn, project);
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(be)?;
    if stale(&tx)? {
        tx.execute_batch(DROP_LEDGERS).map_err(be)?;
        tx.pragma_update(None, "user_version", PROJECTION_VERSION)
            .map_err(be)?;
    }
    schema(&tx, project)?;
    tx.commit().map_err(be)
}

/// Create what [`SCHEMA`] declares and run the in-place migrations, so a file of any earlier
/// shape answers every query in the current one. A pre-spec-28 graph.db (no `project` column) is
/// migrated in place, backfilling its rows with `project`.
fn schema(conn: &Connection, project: &str) -> Result<(), Error> {
    conn.execute_batch(SCHEMA).map_err(be)?;
    migrate_project_scope(conn, project)?;
    migrate_edge_tier(conn)?;
    migrate_indexes(conn)
}

/// Additive backward-compat migration (spec 28, criterion 1). A graph.db created before the
/// project scope existed has `nodes(id, kind, attrs)` and `edges(..., source)` with no
/// `project` column. Bring it to the scoped shape WITHOUT wiping it: recreate `nodes` with the
/// composite `(id, project)` primary key (so the SAME node id can coexist across projects on a
/// shared backend) and add `project` to `edges`, BACKFILLING every existing row with the
/// opener's own identity. So an upgraded single-project graph.db reads identically once the
/// read filter (criterion 2) lands - its rows carry its own project. Idempotent: a fresh or
/// already-migrated db already has the column and both arms are skipped.
fn migrate_project_scope(conn: &Connection, project: &str) -> Result<(), Error> {
    if !column_exists(conn, "nodes", "project")? {
        // SQLite cannot alter a primary key in place, so copy the old rows through a renamed
        // table into the new composite-keyed `nodes`, stamping the opener's project on each.
        conn.execute("ALTER TABLE nodes RENAME TO nodes_pre_project", [])
            .map_err(be)?;
        conn.execute_batch(
            "CREATE TABLE nodes (
               id TEXT NOT NULL, kind TEXT NOT NULL, attrs TEXT,
               project TEXT NOT NULL DEFAULT '',
               PRIMARY KEY (id, project)
             );",
        )
        .map_err(be)?;
        conn.execute(
            "INSERT INTO nodes (id, kind, attrs, project)
             SELECT id, kind, attrs, ?1 FROM nodes_pre_project",
            params![project],
        )
        .map_err(be)?;
        conn.execute("DROP TABLE nodes_pre_project", [])
            .map_err(be)?;
    }
    if !column_exists(conn, "edges", "project")? {
        conn.execute(
            "ALTER TABLE edges ADD COLUMN project TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(be)?;
        conn.execute("UPDATE edges SET project = ?1", params![project])
            .map_err(be)?;
    }
    Ok(())
}

/// Additive backward-compat migration for the confidence tier (spec 29a, addendum 6.2). A graph.db
/// written before the tier existed has an `edges` table with no `tier` column. Bring it to the
/// tiered shape WITHOUT wiping it: add the column, defaulting every existing row to
/// [`super::TIER_EXTRACTED`]. That default IS the correct backfill - every pre-29a edge is a dev-loop fact
/// (DECIDED / GOVERNS / ABOUT / SUPERSEDES / ...), which addendum 6.2 tags EXTRACTED - so unlike the
/// project backfill this needs no second UPDATE. Idempotent: a fresh or already-migrated db already
/// has the column (the `SCHEMA` literal carries it) and the arm is skipped. The literal must match
/// [`super::TIER_EXTRACTED`], which `tier_default_matches_the_extracted_const` pins.
fn migrate_edge_tier(conn: &Connection) -> Result<(), Error> {
    if !column_exists(conn, "edges", "tier")? {
        conn.execute(
            "ALTER TABLE edges ADD COLUMN tier TEXT NOT NULL DEFAULT 'extracted'",
            [],
        )
        .map_err(be)?;
    }
    Ok(())
}

/// Additive read-path indexes (spec 45, unit 4). Pure additions - no column, no data migration,
/// no result change - that keep the whole-graph and directed-call reads sub-linear as a repository
/// grows. Run AFTER [`migrate_project_scope`] and [`migrate_edge_tier`] so every index lands on the
/// FINAL table shapes: on a pre-spec-28 graph.db the scope migration DROPS and recreates
/// `nodes`, which would strand a `nodes` index created any earlier, so this must fire last. Unlike
/// the column migrations, `CREATE INDEX IF NOT EXISTS` is inherently idempotent, so it needs no
/// [`column_exists`] guard - a fresh db and an existing one both gain every index on open, and a
/// re-open is a no-op.
///
/// - `idx_edges_live_rel_from` is a PARTIAL index on `(rel, from_id) WHERE valid_to IS NULL`: the
///   relationship-scoped forward scan a directed CALLS/REFERENCES traversal (spec 46) walks reads
///   only LIVE edges, so restricting the index to `valid_to IS NULL` keeps it small and lets SQLite
///   seek by `rel` then `from_id` instead of scanning every historical edge. A query MUST carry the
///   exact `valid_to IS NULL` term for SQLite to use a partial index.
/// - `idx_nodes_leaf` is the LEAF index (spec 119) on `(project, <leaf>, id)`, `<leaf>` the pinned
///   [`node_leaf_sql`] expression: the node side of a leaf's nodes ([`Neighbors::leaf_nodes`])
///   seeks it, the `id` column serving a file's `<file>::` id range ([`Neighbors::members`]). SQLite uses an expression index only when the query's expression
///   MATCHES the indexed one, so every reader embeds [`node_leaf_sql`] verbatim or it silently
///   misses the index.
/// - `idx_edges_live_to_name_suffix` is a PARTIAL EXPRESSION index on a live edge's target text,
///   the pinned [`edge_text_sql`] expression, which every edge-side reader seeks by binding a leaf
///   ([`edge_binds_leaf_sql`], embedding the same expression, so index and readers cannot drift).
///
/// The node name-suffix index `idx_nodes_name_suffix` an older open created on
/// `substr(id, instr(id, '::') + 2)` is dropped: no reader keys a node by its id's rest since every
/// node-side reader keys it by its leaf (spec 119).
fn migrate_indexes(conn: &Connection) -> Result<(), Error> {
    conn.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS idx_edges_live_rel_from
             ON edges(rel, from_id) WHERE valid_to IS NULL;
         DROP INDEX IF EXISTS idx_nodes_name_suffix;
         CREATE INDEX IF NOT EXISTS idx_nodes_leaf ON nodes(project, {}, id);
         CREATE INDEX IF NOT EXISTS idx_edges_live_to_name_suffix
             ON edges({}) WHERE valid_to IS NULL;",
        node_leaf_sql(),
        edge_text_sql("to_id")
    ))
    .map_err(be)
}

/// Whether `table` (a trusted schema-literal name, never caller input) has a column named
/// `col`, via `PRAGMA table_info` - so [`migrate_project_scope`] fires exactly once and leaves
/// a fresh or already-migrated db untouched. A table the file does not hold has no column:
/// `PRAGMA table_info` answers it with no row, so [`Projector::migrate_project`] skips a table
/// absent and one without its `project` column through this one check.
fn column_exists(conn: &Connection, table: &str, col: &str) -> Result<bool, Error> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(be)?;
    let mut rows = stmt.query([]).map_err(be)?;
    while let Some(row) = rows.next().map_err(be)? {
        let name: String = row.get(1).map_err(be)?;
        if name == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn be<E: std::fmt::Display>(e: E) -> Error {
    Error(e.to_string())
}

/// The record half's reads (7.2): each scoped to `self.project`, so on a shared backend a same-id
/// row of another project is never returned (spec 28, criterion 2). The walks over them are
/// [`Composed`](rigger_domain::composed::Composed)'s, one for both halves.
impl Neighbors for Projector {
    fn node(&self, id: &str) -> Result<Option<Node>, Error> {
        node_row(&self.conn.lock().unwrap(), id, &self.project)
    }

    fn out(&self, id: &str) -> Result<Vec<Edge>, Error> {
        self.live_edges("from_id", id)
    }

    fn incoming(&self, id: &str) -> Result<Vec<Edge>, Error> {
        self.live_edges("to_id", id)
    }

    /// The nodes in `file`'s `<file>::` id range ([`id_range_sql`]) whose [`member_sql`] is
    /// `file` (THE MEMBER RULE, spec 119).
    fn members(&self, file: &str) -> Result<Vec<Node>, Error> {
        let sql = format!(
            "SELECT id, kind, attrs FROM nodes
              WHERE {} AND +project = ?1 AND {} = ?2
              ORDER BY id",
            id_range_sql("id", "?2"),
            member_sql()
        );
        self.nodes_where(&sql, file)
    }

    /// The nodes named `leaf` ([`node_leaf_sql`], a seek of `idx_nodes_leaf`) and the nodes a live
    /// edge targets whose target text binds `leaf` ([`edge_binds_leaf_sql`], THE EDGE SIDE BINDS
    /// THE LEAF): no reader keys a node by its id's rest but through an edge into it.
    fn leaf_nodes(&self, leaf: &str) -> Result<Vec<Node>, Error> {
        let sql = format!(
            "SELECT id, kind, attrs FROM nodes WHERE project = ?1 AND {} = ?2
             UNION
             SELECT id, kind, attrs FROM nodes
              WHERE project = ?1 AND id IN (
                SELECT to_id FROM edges
                 WHERE valid_to IS NULL AND project = ?1 AND {})
             ORDER BY id",
            node_leaf_sql(),
            edge_binds_leaf_sql("to_id", "?2")
        );
        self.nodes_where(&sql, leaf)
    }

    fn of_kind(&self, kind: &str) -> Result<Vec<Node>, Error> {
        self.nodes_where(
            "SELECT id, kind, attrs FROM nodes WHERE project = ?1 AND kind = ?2 ORDER BY id",
            kind,
        )
    }

    /// The record graph stages no reference rows, so it holds no unresolved leaf.
    fn unresolved(&self, _node: &Node) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }

    /// The `aliases` table, which carries no project column and is shared.
    fn aliases(&self) -> Result<Vec<(String, String)>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT canonical_id, alias FROM aliases ORDER BY alias")
            .map_err(be)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(1)?, r.get(0)?)))
            .map_err(be)?;
        rows.collect::<Result<_, _>>().map_err(be)
    }

    fn whole(&self) -> Result<Graph, Error> {
        Projector::whole(self)
    }

    /// One read per relation for all of `ids`: their nodes, their live edges out and their live
    /// edges in, each a seek of its id column per id.
    fn rows(&self, ids: &[&str]) -> Result<Vec<Rows>, Error> {
        let list = serde_json::to_string(ids).map_err(|e| Error(e.to_string()))?;
        let mut at: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (place, id) in ids.iter().enumerate() {
            at.entry(id).or_default().push(place);
        }
        let mut rows = vec![Rows::default(); ids.len()];
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(NODES_ONE_OF_LIST).map_err(be)?;
        let nodes = stmt.query_map(params![self.project, list], row_to_node);
        for node in nodes.map_err(be)? {
            let node = node.map_err(be)?;
            for &place in &at[node.id.as_str()] {
                rows[place].node = Some(node.clone());
            }
        }
        for e in live_edges_where(&conn, &self.project, "from_id", ONE_OF_LIST, &list)? {
            for &place in &at[e.from.as_str()] {
                rows[place].out.push(e.clone());
            }
        }
        for e in live_edges_where(&conn, &self.project, "to_id", ONE_OF_LIST, &list)? {
            for &place in &at[e.to.as_str()] {
                rows[place].incoming.push(e.clone());
            }
        }
        Ok(rows)
    }
}

/// The SQL test that a value is one of the JSON array `?2`.
const ONE_OF_LIST: &str = "IN (SELECT value FROM json_each(?2))";

/// The nodes of this project (`?1`) whose id is [`ONE_OF_LIST`].
const NODES_ONE_OF_LIST: &str = "SELECT id, kind, attrs FROM nodes
  WHERE id IN (SELECT value FROM json_each(?2)) AND project = ?1";

/// The live edges of a project (`?1`) whose `column` (`from_id` or `to_id`) passes `test` over
/// `?2`, ordered by their ends then relation.
fn live_edges_sql(column: &str, test: &str) -> String {
    format!(
        "SELECT from_id, to_id, rel, valid_from, source, tier FROM edges
          WHERE valid_to IS NULL AND project = ?1 AND {column} {test}
          ORDER BY from_id, to_id, rel, valid_from"
    )
}

/// The live edges of `project` whose `column` (`from_id` or `to_id`) passes `test` over `arg`
/// ([`live_edges_sql`]).
fn live_edges_where(
    conn: &Connection,
    project: &str,
    column: &str,
    test: &str,
    arg: &str,
) -> Result<Vec<Edge>, Error> {
    let mut stmt = conn.prepare(&live_edges_sql(column, test)).map_err(be)?;
    let edges = stmt
        .query_map(params![project, arg], row_to_edge)
        .map_err(be)?
        .collect::<Result<_, _>>()
        .map_err(be);
    edges
}

impl Projector {
    /// The live edges of this project whose `column` (`from_id` or `to_id`) is `id`, ordered by
    /// their ends then relation.
    fn live_edges(&self, column: &str, id: &str) -> Result<Vec<Edge>, Error> {
        live_edges_where(
            &self.conn.lock().unwrap(),
            &self.project,
            column,
            "= ?2",
            id,
        )
    }

    /// The nodes `sql` reads, `?1` this project and `?2` the one value `arg`.
    fn nodes_where(&self, sql: &str, arg: &str) -> Result<Vec<Node>, Error> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(sql).map_err(be)?;
        let nodes = stmt
            .query_map(params![self.project, arg], row_to_node)
            .map_err(be)?
            .collect::<Result<_, _>>()
            .map_err(be);
        nodes
    }
}

fn row_to_node(r: &rusqlite::Row) -> rusqlite::Result<Node> {
    let attrs_str: Option<String> = r.get(2)?;
    let attrs = attrs_str
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Ok(Node {
        id: r.get(0)?,
        kind: r.get(1)?,
        attrs,
    })
}

fn row_to_edge(r: &rusqlite::Row) -> rusqlite::Result<Edge> {
    Ok(Edge {
        from: r.get(0)?,
        to: r.get(1)?,
        rel: r.get::<_, String>(2)?.into(),
        valid_from: r.get(3)?,
        valid_to: None,
        source: r.get::<_, i64>(4)? as Position,
        tier: r.get::<_, String>(5)?.into(),
    })
}

/// Fetch a node's `(id, kind, attrs)` scoped to `project`, or `None` when it does not exist there
/// (spec 52). Read isolation matches
/// [`ContextGraph::subgraph`](super::ContextGraph::subgraph): a same-id row in another project is
/// never returned. Used to seed the directed walk on real nodes only and to materialize each
/// reached node's kind/attrs for the result.
fn node_row(conn: &Connection, id: &str, project: &str) -> Result<Option<Node>, Error> {
    conn.query_row(
        "SELECT id, kind, attrs FROM nodes WHERE id = ?1 AND project = ?2",
        params![id, project],
        row_to_node,
    )
    .optional()
    .map_err(be)
}

/// The store form of [`node_leaf`](super::query::node_leaf) over a node row's `attrs` (spec 119):
/// its non-empty `name`, NULL for an absent or empty one, where `node_leaf` reads the id. ONE pinned
/// expression the leaf index (`idx_nodes_leaf`, [`migrate_indexes`]) is built on and every
/// node-side reader embeds verbatim, since SQLite serves an expression index only to the identical
/// expression; `IS NOT NULL` over it is the store's one name-presence test.
fn node_leaf_sql() -> &'static str {
    "NULLIF(json_extract(attrs, '$.name'), '')"
}

/// The `<file>::` id range (spec 119): `column` holds an id whose file half is the SQL value
/// `file`, an id `<file>::<rest>` sorting at or after `<file>::` and before `<file>:;` (`;` the
/// byte after `:`), so a seek of an index on `column` answers it and no `LIKE`/`GLOB` wildcard a
/// real path could hold is read: the spelling a file's members ([`Neighbors::members`]) embed.
fn id_range_sql(column: &str, file: &str) -> String {
    format!("{column} >= {file} || '::' AND {column} < {file} || ':;'")
}

/// The store form of [`member_file`](super::query::member_file) over a node row's `kind`, `id`
/// and `attrs` (spec 119, THE MEMBER RULE): the file half of a `code-entity` row's id when its
/// [`node_leaf_sql`] is not NULL, else NULL, and NULL too for an id holding no `::` or an empty
/// file half, where `query::node_file` names none. The expression a file's members
/// ([`Neighbors::members`]) embed, so a placeholder, a bare parent, a bare caller or a
/// knowledge-held flat id enters a reach only through an edge.
fn member_sql() -> String {
    let leaf = node_leaf_sql();
    format!(
        "CASE WHEN kind = '{KIND_CODE_ENTITY}' AND {leaf} IS NOT NULL
              THEN {} END",
        file_half_sql("id")
    )
}

/// The text of an edge's target after its first `::`, `to_id` naming the target column: ONE pinned
/// expression the partial index `idx_edges_live_to_name_suffix` ([`migrate_indexes`]) is built on
/// over `to_id` and every edge-side reader embeds through [`edge_binds_leaf_sql`], since SQLite
/// serves an expression index only to the identical expression.
fn edge_text_sql(to_id: &str) -> String {
    format!("substr({to_id}, instr({to_id}, '::') + 2)")
}

/// THE EDGE SIDE BINDS THE LEAF (spec 119): the live edge's target text ([`edge_text_sql`], the
/// expression the partial index `idx_edges_live_to_name_suffix` is built on), compared with the
/// SQL value `leaf` and that value prefixed by [`PLACEHOLDER_SIGIL`]: two seeks of the index, the
/// first matching a target spelled `<file>::<leaf>`, the second one spelled `<file>::%<leaf>`, so
/// the binding holds under both spellings and decides nothing about where a reference lands.
/// `to_id` names the edge's target column. The spelling a leaf's nodes ([`Neighbors::leaf_nodes`])
/// embed.
fn edge_binds_leaf_sql(to_id: &str, leaf: &str) -> String {
    let text = edge_text_sql(to_id);
    format!("{text} IN ({leaf}, '{PLACEHOLDER_SIGIL}' || {leaf})")
}

/// The statement `verb` over the `edges` rows the history prune reclaims (spec 41), past the
/// further conditions `exclusions`, so [`Projector::count_prunable`] counts and [`prune_in`]
/// deletes one set: an edge retired before the boundary `?1` - a live edge's NULL `valid_to` is
/// before no boundary - in project `?2`.
fn superseded_edges_sql(verb: &str, exclusions: &str) -> String {
    format!("{verb} FROM edges WHERE valid_to < ?1 AND project = ?2 {exclusions}")
}

/// The file half of the id `column` holds, cut in SQL at its first `::`: NULL for an id with no
/// `::` or an empty file half, where [`split_id`](super::query::split_id) names the whole id or an empty file.
fn file_half_sql(column: &str) -> String {
    format!("NULLIF(substr({column}, 1, instr({column}, '::') - 1), '')")
}

#[cfg(test)]
mod tests {
    use super::super::{
        RecordFold, KIND_AGENT, KIND_ARTIFACT, KIND_DECISION, KIND_FILE, KIND_FINDING, KIND_LESSON,
        REL_ABOUT, REL_CALLS, REL_GOVERNS, REL_REFERENCES, TIER_AMBIGUOUS, TIER_EXTRACTED,
        TIER_INFERRED, TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING,
    };
    use super::event_fold::{add_edge, ensure_node};
    use super::log_position::record_applied;
    use super::test_support::{
        apply_decision_by, connection_to, edge_projects, node_projects, projection_but_ledger,
        raw_rows, seeded_at,
    };
    use super::*;
    use crate::eventstore::Event;
    use crate::test_support::{apply_decision, edge_tier, records_graph, RecordsRead};
    use rigger_domain::contextgraph::{Direction, Located};
    use std::collections::BTreeSet;

    #[test]
    fn prune_drops_the_named_nodes_and_their_edges_and_a_replay_does_not_resurrect_them() {
        // Spec 21, unit 2: the single graph-mutation authority `rigger reset --runs` uses. It
        // deletes the named decision/finding nodes plus EVERY edge touching them, leaves the
        // rest (including any lesson, which the caller never puts in the drop set, and the
        // shared file itself), and - because the `applied` position ledger is untouched - a
        // replay of a pruned node's own event never resurrects it (drop from the graph WITHOUT
        // wiping the store).
        let p = Projector::open(":memory:", "test").unwrap();
        apply_decision(&p, 1, "keep-d", "keep", &["shared.rs"], "");
        apply_decision(&p, 2, "drop-d", "drop", &["shared.rs"], "");
        // A finding to drop, about the same file, raised by a reviewer (so it has a RAISED
        // edge INTO it and an ABOUT edge OUT of it - both must be swept).
        let finding = serde_json::json!({
            "id": "drop-f", "by": "lens", "summary": "x", "about": ["shared.rs"],
        });
        let mut fe = Event::new(TYPE_REVIEW_FINDING, serde_json::to_vec(&finding).unwrap());
        fe.position = 3;
        crate::test_support::folds(&p, std::slice::from_ref(&fe));
        // A lesson about the same file: the caller never drops a lesson, so it must survive.
        let lesson =
            serde_json::json!({"id": "keep-lesson", "summary": "y", "about": ["shared.rs"]});
        let mut le = Event::new(TYPE_LESSON_LEARNED, serde_json::to_vec(&lesson).unwrap());
        le.position = 4;
        crate::test_support::folds(&p, std::slice::from_ref(&le));

        // Before: every node is reachable from the shared file.
        let before = p.subgraph(&["shared.rs".to_string()], 2).unwrap();
        for id in ["keep-d", "drop-d", "drop-f", "keep-lesson"] {
            assert!(
                before.nodes.iter().any(|n| n.id == id),
                "{id} present before prune"
            );
        }

        let removed = p
            .prune(&["drop-d".to_string(), "drop-f".to_string()], None)
            .unwrap();
        assert_eq!(removed.nodes, 2, "exactly the two named nodes are removed");
        assert_eq!(
            removed.superseded_edges, 0,
            "a node-only prune (None boundary) reclaims no superseded edges"
        );

        let after = p.subgraph(&["shared.rs".to_string()], 2).unwrap();
        for id in ["drop-d", "drop-f"] {
            assert!(
                !after.nodes.iter().any(|n| n.id == id),
                "{id} is pruned from the graph"
            );
            assert!(
                !after.edges.iter().any(|e| e.from == id || e.to == id),
                "every edge touching {id} is pruned"
            );
        }
        for id in ["keep-d", "keep-lesson", "shared.rs"] {
            assert!(
                after.nodes.iter().any(|n| n.id == id),
                "{id} is preserved (only the named nodes are pruned)"
            );
        }

        // A replay of the pruned decision's event (same position) does NOT resurrect it: the
        // position is still marked applied, so the fold is a no-op - the prune is durable.
        apply_decision(&p, 2, "drop-d", "drop", &["shared.rs"], "");
        let replayed = p.subgraph(&["shared.rs".to_string()], 2).unwrap();
        assert!(
            !replayed.nodes.iter().any(|n| n.id == "drop-d"),
            "a pruned node is not resurrected by a replay of its event"
        );
    }

    #[test]
    fn subgraph_finds_the_governing_decision() {
        let p = Projector::open(":memory:", "test").unwrap();
        apply_decision(&p, 1, "d1", "uses the generic pipeline", &["mod.rs"], "");
        let g = p.subgraph(&["mod.rs".to_string()], 2).unwrap();
        let d = g
            .nodes
            .iter()
            .find(|n| n.id == "d1")
            .expect("d1 reachable from mod.rs");
        assert_eq!(
            d.attrs.get("summary").map(String::as_str),
            Some("uses the generic pipeline")
        );
    }

    /// THE COMPACTION REPORTS ONLY BYTES THE DISK LOST: the byte count `compact` reports is the
    /// drop in the file's size on disk, and it reports none while a reader holds a snapshot of
    /// the log, which its truncating checkpoint then cannot fold back. Each row: whether a reader
    /// holds the log across the compaction.
    #[test]
    fn a_compaction_reports_only_the_bytes_the_file_lost_on_disk() {
        for held in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph.db").to_str().unwrap().to_string();
            let p = Projector::open(&path, "test").unwrap();
            {
                let conn = p.conn.lock().unwrap();
                conn.busy_timeout(std::time::Duration::ZERO).unwrap();
                conn.execute_batch(
                    "CREATE TABLE filler(x BLOB);
                     WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 64)
                     INSERT INTO filler SELECT zeroblob(4096) FROM n;
                     DROP TABLE filler;",
                )
                .unwrap();
                assert!(truncate_log(&conn).unwrap(), "no reader holds the log yet");
            }
            let reader = connection_to(&path);
            if held {
                reader.execute_batch("BEGIN").unwrap();
                let _: i64 = reader
                    .query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
                    .unwrap();
            }
            let size = || std::fs::metadata(&path).unwrap().len();
            let before = size();
            let reported = p.compact().unwrap();
            let lost = before.saturating_sub(size());
            assert!(
                held || lost > 0,
                "the compaction frees the dropped table's pages"
            );
            assert_eq!(
                reported,
                (!held).then_some(lost),
                "held {held}: the reported bytes against the file's drop on disk"
            );
        }
    }

    /// Spec 122, THE IMMEDIATE OPEN: the transaction frame takes the write lock at its open, so a
    /// frame meeting a write lock another connection holds fails there once its busy timeout
    /// passes - its body never run, and nothing written - as CONTENTION ([`FrameError::Contended`],
    /// spec 124) carrying SQLite's own text.
    #[test]
    fn a_transaction_meeting_a_held_write_lock_fails_at_its_open_before_its_body_runs() {
        let (_dir, path) = crate::test_support::temp_graph_db();
        drop(Projector::open(&path, "test").unwrap());
        let mut conn = connection_to(&path);
        conn.busy_timeout(std::time::Duration::from_millis(100))
            .unwrap();
        let ran = std::cell::Cell::new(false);
        let opened = crate::test_support::with_graph_locked(Path::new(&path), || {
            in_transaction(&mut conn, |tx| {
                ran.set(true);
                record_applied(tx, 1).map(drop)
            })
        });
        let written: i64 = conn
            .query_row("SELECT count(*) FROM applied", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            (
                opened.map_err(|e| (matches!(e, FrameError::Contended(_)), e.unframed().0)),
                ran.get(),
                written
            ),
            (
                Err((true, crate::test_support::DATABASE_IS_LOCKED.to_string())),
                false,
                0
            ),
            "the frame fails at its open, its body never run and nothing written"
        );
    }

    /// A graph file owes its rebuild for the older fold rule it records and for nothing else it
    /// carries: the owed mark beside it is no cause, so a current file owes nothing with or without
    /// the mark, and one at an older rule owes that rule alone.
    #[test]
    fn a_graph_file_owes_its_rebuild_for_the_older_rule_it_records_and_never_for_its_mark() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let p = Projector::open(path, "test").unwrap();
        crate::test_support::apply_decision(&p, 1, "d1", "x", &["a.rs"], "");
        assert_eq!(p.owed_because().unwrap(), Vec::<&str>::new());
        crate::test_support::mark_owed_in(dir.path());
        assert_eq!(p.owed_because().unwrap(), Vec::<&str>::new());
        p.conn
            .lock()
            .unwrap()
            .pragma_update(None, "user_version", PROJECTION_VERSION - 1)
            .unwrap();
        assert_eq!(p.owed_because().unwrap(), vec![OWED_OLDER_RULE]);
    }

    /// The shared-node rule (spec 116) is fold rule 2, the path-addressed node (spec 119) rule 3,
    /// a record's reference read as the id it names rule 4, a lesson's or finding's `file` read as
    /// one more location rule 5 and a community membership held only by code rule 6: a file that
    /// folded under rule 1 took a shared node's kind and line from the last definition folded, one
    /// that folded under rule 2 holds a nested definition at its flat id, one that folded under
    /// rule 3 holds a record citing lines of a file ABOUT an artifact at the citation rather than
    /// the file, one that folded under rule 4 holds a record naming its file by `file` with no
    /// ABOUT edge to it and one that folded under rule 5 keeps a membership on a path only a record
    /// still names, so each owes its rebuild, and one at the current rule owes none.
    #[test]
    fn a_graph_file_folded_at_an_older_projection_version_owes_its_rebuild_and_one_at_the_current_owes_none(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let p = Projector::open(path.to_str().unwrap(), "test").unwrap();
        crate::test_support::apply_decision(&p, 1, "d1", "x", &["a.rs"], "");
        let owed_at = |version: i64| {
            p.conn
                .lock()
                .unwrap()
                .pragma_update(None, "user_version", version)
                .unwrap();
            p.owed_because().unwrap()
        };
        for version in 1..PROJECTION_VERSION {
            assert_eq!(owed_at(version), vec![OWED_OLDER_RULE], "rule {version}");
        }
        assert_eq!(owed_at(PROJECTION_VERSION), Vec::<&str>::new());
    }

    /// The owed mark an older binary's lost fold left belongs to the graph file beside it: once
    /// that file is gone the mark is dropped, and a file made in its place owes nothing - and while
    /// the file stands its mark is kept, no cause of the file's rebuild.
    #[test]
    fn the_owed_mark_of_a_graph_file_that_is_gone_is_dropped_and_one_that_stands_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let mark = crate::test_support::mark_owed_in(dir.path());
        Projector::forget_orphaned_mark(path).unwrap();
        assert!(
            !mark.exists(),
            "the mark of a graph file that is gone is dropped"
        );
        assert_eq!(
            Projector::open(path, "test")
                .unwrap()
                .owed_because()
                .unwrap(),
            Vec::<&str>::new(),
            "a file made in its place owes nothing"
        );
        crate::test_support::mark_owed_in(dir.path());
        Projector::forget_orphaned_mark(path).unwrap();
        assert_eq!(
            (
                mark.exists(),
                Projector::open(path, "test")
                    .unwrap()
                    .owed_because()
                    .unwrap()
            ),
            (true, Vec::<&str>::new()),
            "the mark of a graph file that stands is kept, and is no cause"
        );
        Projector::forget_orphaned_mark(":memory:").unwrap();
    }

    /// An owed mark beside the graph file at a path that cannot be removed - a directory stands at
    /// its path ([`unremovable_mark_beside`](crate::test_support::unremovable_mark_beside)) - fails
    /// its forgetting by `forget` naming the mark, and stands.
    fn a_mark_that_cannot_be_removed_fails_naming_it(forget: fn(&str) -> Result<(), Error>) {
        let (_dir, path) = crate::test_support::temp_graph_db();
        let mark = crate::test_support::unremovable_mark_beside(Path::new(&path));
        assert_eq!(
            (forget(&path).map_err(|e| e.to_string()), mark.is_dir()),
            (
                Err(crate::test_support::directory_refusal(mark.display())),
                true
            ),
            "the mark that cannot be removed is named, and stands"
        );
    }

    crate::test_cases! {
        /// The graph file is gone: its orphaned mark is forgotten
        /// ([`Projector::forget_orphaned_mark`]).
        an_orphaned_mark_that_cannot_be_removed_fails_naming_it:
            a_mark_that_cannot_be_removed_fails_naming_it(Projector::forget_orphaned_mark);
        /// The graph file carries its `caught_up` cursor ([`seeded_at`]): its mark is forgotten as
        /// a cursored file's ([`Projector::forget_cursored_mark`]).
        a_cursored_graph_files_mark_that_cannot_be_removed_fails_naming_it:
            a_mark_that_cannot_be_removed_fails_naming_it(|path| {
                seeded_at(path).forget_cursored_mark()
            });
    }

    /// `nodes_of_kind` lists exactly the nodes of the kind it is asked for, ordered by id and
    /// scoped to the projector's own project: the decisions a fold projects, the artifacts they
    /// govern and none for a kind nothing folded.
    #[test]
    fn nodes_of_kind_lists_one_kind_ordered_by_id_within_the_project() {
        let backend = tempfile::tempdir().unwrap();
        let db = backend.path().join("graph.db");
        let p = Projector::open(db.to_str().unwrap(), "alpha").unwrap();
        let other = Projector::open(db.to_str().unwrap(), "beta").unwrap();
        apply_decision(&p, 1, "d2", "keep the reads narrow", &["b.rs"], "");
        apply_decision_by(&p, 2, "d1", "keep the walk scoped", &["a.rs"], "planner");
        apply_decision(&other, 1, "dz", "another project's", &["c.rs"], "");
        let cases: [(&str, &[&str]); 3] = [
            (KIND_ARTIFACT, &["a.rs", "b.rs"]),
            (KIND_DECISION, &["d1", "d2"]),
            (KIND_LESSON, &[]),
        ];
        for (kind, ids) in cases {
            let listed: Vec<String> = p
                .nodes_of_kind(kind)
                .unwrap()
                .into_iter()
                .map(|n| n.id)
                .collect();
            assert_eq!(listed, ids, "{kind}");
        }
    }

    #[test]
    fn whole_reads_the_full_projection_excludes_invalidated_edges_and_scopes_by_project() {
        // Spec 45, criterion 2: `whole()` is the DIRECT read the `/api/graph` provider consults -
        // the entire live projection, NO seed and NO reachability walk. It must (a) return every
        // node and every currently-valid edge, (b) EXCLUDE an edge invalidated by a supersede
        // (`valid_to` set), (c) be scoped to its own project on a shared backend, and (d) sort
        // deterministically.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();

        // Project p1: d1 governs a.rs, then d2 supersedes d1 and ALSO governs a.rs (so d1's GOVERNS
        // edge is invalidated while d2's stays live), plus a decision d3 governing b.rs.
        let p1 = Projector::open(path, "p1").unwrap();
        apply_decision(&p1, 1, "d1", "old", &["a.rs"], "");
        apply_decision(&p1, 2, "d2", "new", &["a.rs"], "d1");
        apply_decision(&p1, 3, "d3", "run", &["b.rs"], "");

        // Project p2 on the SAME backend file: its nodes must never leak into p1's whole read.
        let p2 = Projector::open(path, "p2").unwrap();
        apply_decision(&p2, 1, "pz", "other-project", &["z.rs"], "");

        let g = p1.whole().unwrap();

        // (a) every p1 node is present - the decisions and the files they govern - WITHOUT any
        // seed.
        for id in ["d1", "d2", "d3", "a.rs", "b.rs"] {
            assert!(
                g.nodes.iter().any(|n| n.id == id),
                "whole() returns node {id}, got {:?}",
                g.nodes
            );
        }
        // (c) p2's nodes are NOT visible through p1's scoped whole read.
        assert!(
            !g.nodes.iter().any(|n| n.id == "pz" || n.id == "z.rs"),
            "whole() is project-scoped: p2 nodes never leak into p1, got {:?}",
            g.nodes
        );

        // (a) the live GOVERNS edges (from d2 and d3) are returned.
        for (from, to) in [("d2", "a.rs"), ("d3", "b.rs")] {
            assert!(
                g.edges
                    .iter()
                    .any(|e| e.from == from && e.to == to && e.rel == REL_GOVERNS),
                "the live GOVERNS edge {from} -> {to} is returned, got {:?}",
                g.edges
            );
        }
        // (b) the supersede-invalidated GOVERNS edge (from d1) is EXCLUDED by the valid_to filter.
        assert!(
            !g.edges
                .iter()
                .any(|e| e.from == "d1" && e.rel == REL_GOVERNS),
            "the supersede-invalidated GOVERNS edge is excluded, got {:?}",
            g.edges
        );

        // (d) deterministic: nodes come back sorted by id.
        let ids: Vec<String> = g.nodes.iter().map(|n| n.id.clone()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(
            ids, sorted,
            "whole() returns nodes sorted by id, got {ids:?}"
        );
    }

    /// The OLD schema a graph.db had before spec 28, with no `project` column and no recorded
    /// fold rule, seeded with a decision, the file it governs and the edge between them, the way
    /// pre-spec-28 code folded them.
    const PRE_PROJECT_GRAPH: &str = "
        CREATE TABLE nodes (id TEXT PRIMARY KEY, kind TEXT NOT NULL, attrs TEXT);
        CREATE TABLE edges (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          from_id TEXT NOT NULL, to_id TEXT NOT NULL, rel TEXT NOT NULL,
          valid_from INTEGER NOT NULL, valid_to INTEGER, source INTEGER NOT NULL
        );
        CREATE TABLE aliases (alias TEXT PRIMARY KEY, canonical_id TEXT NOT NULL);
        CREATE TABLE applied (position INTEGER PRIMARY KEY);
        INSERT INTO nodes (id, kind, attrs)
          VALUES ('old-d', 'decision', '{\"summary\":\"legacy\"}');
        INSERT INTO nodes (id, kind, attrs) VALUES ('old.rs', 'artifact', NULL);
        INSERT INTO edges (from_id, to_id, rel, valid_from, valid_to, source)
          VALUES ('old-d', 'old.rs', 'GOVERNS', 100, NULL, 1);";

    #[test]
    fn a_pre_project_graph_db_migrates_additively_backfilling_the_openers_identity() {
        // Spec 28 backward-compat (a GLOBAL CONSTRAINT criterion 1 owns as an ADDITIVE
        // migration): a graph.db written before the project scope existed has the OLD shape -
        // nodes(id PRIMARY KEY, kind, attrs) and edges(... source) with no `project` column.
        // Opening it with the scoped constructor migrates it in place WITHOUT wiping it:
        // existing rows survive, backfilled with the OPENER's identity (so a single-project
        // deployment reads identically once the criterion-2 filter lands), and the recreated
        // nodes table now carries the composite (id, project) key so a second project's
        // same-id fold coexists rather than overwriting.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();

        Connection::open(path)
            .unwrap()
            .execute_batch(PRE_PROJECT_GRAPH)
            .unwrap();

        // Open through the scoped constructor: the migration runs, backfilling the opener's id.
        let p = Projector::open(path, "legacy-proj").unwrap();

        // Existing rows survived AND are now tagged with the opener's identity.
        let nodes = node_projects(&p);
        assert!(
            nodes.contains(&("old-d".to_string(), "legacy-proj".to_string())),
            "the legacy decision node survived and is backfilled with the opener's identity, \
             got {nodes:?}"
        );
        assert!(
            nodes.contains(&("old.rs".to_string(), "legacy-proj".to_string())),
            "the legacy artifact node survived and is backfilled, got {nodes:?}"
        );
        assert_eq!(
            edge_projects(&p),
            vec!["legacy-proj".to_string()],
            "the legacy edge survived and is backfilled with the opener's identity"
        );
        // The migrated node's attrs are intact (the data was copied, not just the id).
        let g = p.subgraph(&["old.rs".to_string()], 2).unwrap();
        let d = g
            .nodes
            .iter()
            .find(|n| n.id == "old-d")
            .expect("the migrated decision is still reachable from the file it governs");
        assert_eq!(d.attrs.get("summary").map(String::as_str), Some("legacy"));

        // The recreated composite (id, project) key lets a DIFFERENT project fold the same id as
        // a distinct row - proving the migration produced the isolating schema, not just a
        // column. Reopening the same file re-runs the migration as a no-op (the column exists).
        let other = Projector::open(path, "other-proj").unwrap();
        let payload = serde_json::json!({"id": "old-d", "summary": "fresh", "governs": ["old.rs"]});
        let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
        e.position = 2;
        crate::test_support::folds(&other, std::slice::from_ref(&e));
        let after = node_projects(&other);
        let old_d: Vec<&str> = after
            .iter()
            .filter(|(id, _)| id == "old-d")
            .map(|(_, proj)| proj.as_str())
            .collect();
        assert_eq!(
            old_d,
            vec!["legacy-proj", "other-proj"],
            "the same id old-d coexists across the migrated project and a new one (composite PK)"
        );
    }

    /// The `(from_id, to_id, project)` of every edge touching node `id`, in `id` (insertion)
    /// order. Spec 28 criterion 3 reads the raw `edges` table directly - `subgraph`'s read
    /// filter is criterion 2, not yet relied on here - so on a shared backend it observes
    /// EVERY project's edges that reference `id`, exactly what a cross-project prune leak
    /// would show.
    fn edges_touching(p: &Projector, id: &str) -> Vec<(String, String, String)> {
        raw_rows(
            p,
            "SELECT from_id, to_id, project FROM edges
             WHERE from_id = ?1 OR to_id = ?1 ORDER BY id",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
    }

    #[test]
    fn prune_is_project_scoped_leaving_another_projects_same_id_node_intact() {
        // Spec 28, criterion 3 (the PRUNE scope): `Projector::prune` is the single graph-mutation
        // authority `rigger reset --runs` uses to shed a dead run's nodes. On a SHARED backend it
        // must delete ONLY the pruning project's nodes and edges - pruning project P's dead-run
        // node must leave project Q's node with the SAME seed id fully intact. Without the scope
        // the id-keyed DELETE reaches across projects and wipes Q's row (and Q's edges) too, since
        // the composite (id, project) key (criterion 1) lets both projects hold that id at once.
        //
        // Fixture: ONE shared graph.db file, two projects (alpha, beta), each folding the SAME
        // decision "drop-d" (governing shared.rs, decided by agent-7) so the SAME seed id exists
        // as one row per project, WITH edges in both directions touching it (agent-7 -DECIDED->
        // drop-d and drop-d -GOVERNS-> shared.rs). Prune "drop-d" through ALPHA only.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        let alpha = Projector::open(shared, "alpha").unwrap();
        apply_decision_by(&alpha, 1, "drop-d", "x", &["shared.rs"], "agent-7");
        // beta folds the SAME event at a later global position (the Namespaced decorator scopes
        // streams over one global log), so beta's drop-d is a distinct row on the one backend.
        let beta = Projector::open(shared, "beta").unwrap();
        apply_decision_by(&beta, 2, "drop-d", "x", &["shared.rs"], "agent-7");

        // Before: the SAME seed id drop-d exists as one row per project, and BOTH projects have
        // edges touching it - so the survival assertions below are non-vacuous.
        let before = node_projects(&alpha);
        let drop_before: Vec<&str> = before
            .iter()
            .filter(|(id, _)| id == "drop-d")
            .map(|(_, proj)| proj.as_str())
            .collect();
        assert_eq!(
            drop_before,
            vec!["alpha", "beta"],
            "drop-d coexists under both projects on the shared backend before prune, got {before:?}"
        );
        let edges_before = edges_touching(&alpha, "drop-d");
        assert!(
            edges_before.iter().any(|(_, _, proj)| proj == "alpha"),
            "alpha has edges touching drop-d before prune, got {edges_before:?}"
        );
        assert!(
            edges_before.iter().any(|(_, _, proj)| proj == "beta"),
            "beta has edges touching drop-d before prune, got {edges_before:?}"
        );

        // Prune drop-d through ALPHA's projector.
        let removed = alpha.prune(&["drop-d".to_string()], None).unwrap();
        assert_eq!(
            removed.nodes, 1,
            "prune removes EXACTLY alpha's one drop-d node, never reaching beta's same-id row"
        );

        // After: alpha's drop-d node is gone; beta's drop-d node (same id) is left fully intact.
        let after = node_projects(&alpha);
        assert!(
            !after
                .iter()
                .any(|(id, proj)| id == "drop-d" && proj == "alpha"),
            "alpha's drop-d node is pruned, got {after:?}"
        );
        assert!(
            after
                .iter()
                .any(|(id, proj)| id == "drop-d" && proj == "beta"),
            "beta's drop-d node with the SAME seed id is left fully intact, got {after:?}"
        );

        // Edges are project-scoped too: every alpha edge touching drop-d is swept, and every
        // beta edge touching drop-d survives - the prune never dangles or over-reaches across
        // projects.
        let edges_after = edges_touching(&alpha, "drop-d");
        assert!(
            !edges_after.iter().any(|(_, _, proj)| proj == "alpha"),
            "alpha's edges touching drop-d are all pruned, got {edges_after:?}"
        );
        assert!(
            !edges_after.is_empty() && edges_after.iter().all(|(_, _, proj)| proj == "beta"),
            "every surviving edge touching drop-d is beta's - beta's edges are untouched, \
             got {edges_after:?}"
        );
    }

    #[test]
    fn subgraph_isolates_reads_to_the_current_project_on_a_shared_backend() {
        // Spec 28, criterion 2 (the READ filter): one graph store holding TWO projects' folds
        // returns, via subgraph, ONLY the current project's nodes - even when both projects
        // contain a node with the SAME seed id. This mirrors, for the graph, what
        // `Namespaced::scope_filter` does for streams. The write tag (criterion 1) already puts
        // every row on a `(id, project)` key; this proves the read side never crosses the scope.
        //
        // One shared graph.db, two Projectors ("alpha", "beta"). BOTH fold a decision "d1" (and
        // an artifact "shared.rs") - the SAME seed ids under both projects - plus a
        // project-UNIQUE neighbor decision ("only-alpha" / "only-beta") governing the same file.
        // Each decision carries an actor, but the de-noise (spec 43) drops it: no agent node is
        // projected, so scoping is proven over the surviving decision/file nodes. On a shared
        // backend the two projects occupy
        // DISTINCT global positions (the `Namespaced` decorator scopes streams over one global
        // log), so distinct positions keep the shared `applied` ledger from mistaking beta's
        // fold for an already-applied one.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        let alpha = Projector::open(shared, "alpha").unwrap();
        apply_decision_by(&alpha, 1, "d1", "alpha-d1", &["shared.rs"], "agent-alpha");
        apply_decision_by(&alpha, 2, "only-alpha", "x", &["shared.rs"], "agent-alpha");

        let beta = Projector::open(shared, "beta").unwrap();
        apply_decision_by(&beta, 3, "d1", "beta-d1", &["shared.rs"], "agent-beta");
        apply_decision_by(&beta, 4, "only-beta", "y", &["shared.rs"], "agent-beta");

        // alpha's read: seeded on the file BOTH projects share.
        let ag = alpha.subgraph(&["shared.rs".to_string()], 2).unwrap();
        // (1) same seed id d1 in two projects -> ONLY alpha's d1, exactly once.
        let d1s: Vec<&str> = ag
            .nodes
            .iter()
            .filter(|n| n.id == "d1")
            .map(|n| n.attrs.get("summary").map(String::as_str).unwrap_or(""))
            .collect();
        assert_eq!(
            d1s,
            vec!["alpha-d1"],
            "alpha's read returns ONLY alpha's d1 (never beta's), exactly one row, got {ag:?}"
        );
        // (2) exactly one shared.rs node (not beta's duplicate).
        assert_eq!(
            ag.nodes.iter().filter(|n| n.id == "shared.rs").count(),
            1,
            "the shared seed node appears once, scoped to alpha, got {ag:?}"
        );
        // (3) the traversal never crosses into beta's neighborhood.
        for leaked in ["only-beta", "agent-beta", "beta-d1"] {
            assert!(
                !ag.nodes.iter().any(|n| n.id == leaked),
                "alpha's read must not surface beta-only node {leaked}, got {ag:?}"
            );
            assert!(
                !ag.edges.iter().any(|e| e.from == leaked || e.to == leaked),
                "alpha's read must not surface any edge touching beta-only {leaked}, got {ag:?}"
            );
        }
        // alpha's own neighborhood is intact (the filter isolates, it does not empty the graph).
        assert!(
            ag.nodes.iter().any(|n| n.id == "only-alpha"),
            "alpha's own node only-alpha stays reachable under scope, got {ag:?}"
        );
        // De-noise (spec 43): the DECIDING agent is never a node, in either project's read.
        assert!(
            !ag.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no KIND_AGENT node is projected (the actor is dropped), got {ag:?}"
        );

        // beta's read is the mirror image over the SAME shared backend.
        let bg = beta.subgraph(&["shared.rs".to_string()], 2).unwrap();
        let bd1s: Vec<&str> = bg
            .nodes
            .iter()
            .filter(|n| n.id == "d1")
            .map(|n| n.attrs.get("summary").map(String::as_str).unwrap_or(""))
            .collect();
        assert_eq!(
            bd1s,
            vec!["beta-d1"],
            "beta's read returns ONLY beta's d1, exactly one row, got {bg:?}"
        );
        for leaked in ["only-alpha", "agent-alpha", "alpha-d1"] {
            assert!(
                !bg.nodes.iter().any(|n| n.id == leaked),
                "beta's read must not surface alpha-only node {leaked}, got {bg:?}"
            );
        }
        assert!(
            bg.nodes.iter().any(|n| n.id == "only-beta"),
            "beta's own node only-beta stays reachable under scope, got {bg:?}"
        );
        assert!(
            !bg.nodes.iter().any(|n| n.kind == KIND_AGENT),
            "no KIND_AGENT node is projected in beta's read either, got {bg:?}"
        );
    }

    #[test]
    fn resolve_is_project_scoped_on_a_shared_backend() {
        // Spec 28, criterion 2 (read isolation, the resolve read): `ContextGraph::resolve`'s
        // node-existence fallback is a read of the nodes table, so on a shared backend it must
        // answer for the CURRENT project only - a node id that exists solely under project beta
        // must resolve to None for project alpha, never a cross-project false-positive. The
        // alias path is unaffected (the `aliases` table carries no project column and stays
        // shared); only the node-existence fallback is scoped.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        let alpha = Projector::open(shared, "alpha").unwrap();
        apply_decision(&alpha, 1, "a-only", "x", &["shared.rs"], "");
        let beta = Projector::open(shared, "beta").unwrap();
        apply_decision(&beta, 2, "b-only", "y", &["shared.rs"], "");

        // Each project resolves its OWN node id...
        assert_eq!(
            alpha.resolve("a-only").unwrap().as_deref(),
            Some("a-only"),
            "alpha resolves its own node"
        );
        assert_eq!(
            beta.resolve("b-only").unwrap().as_deref(),
            Some("b-only"),
            "beta resolves its own node"
        );
        // ...but NOT the other project's node, even though it exists on the shared backend.
        assert_eq!(
            alpha.resolve("b-only").unwrap(),
            None,
            "alpha must not resolve beta-only node (cross-project existence leak)"
        );
        assert_eq!(
            beta.resolve("a-only").unwrap(),
            None,
            "beta must not resolve alpha-only node (cross-project existence leak)"
        );
    }

    #[test]
    fn migrate_project_rekeys_rows_so_read_isolation_survives_identity_mint() {
        // Spec 28 GC5 (backward-compat): `Projector::migrate_project` is the graph analog of
        // `rename_stream_prefix` for the spec-09 identity mint. A single-project deployment folds
        // rows under its basename identity "oldname"; the mint renames its streams to a durable
        // identity, but the graph folds incrementally so the renamed streams are never re-folded
        // and the pre-mint rows keep the legacy scope. Once the read filter (criterion 2) scopes
        // reads to the minted identity, those rows orphan unless re-keyed. Re-keying moves ONLY
        // the named scope's rows, leaving another project's SAME-id rows on the shared backend
        // fully intact.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        // Pre-mint history under the legacy basename "oldname" (decision + its governed file).
        let legacy = Projector::open(shared, "oldname").unwrap();
        apply_decision(&legacy, 1, "pre-d", "s", &["pre.rs"], "");
        // An unrelated project "sibling" holds the SAME node id "pre-d" on the one shared backend.
        let sibling = Projector::open(shared, "sibling").unwrap();
        apply_decision(&sibling, 2, "pre-d", "sib", &["pre.rs"], "");

        // The minted projector re-keys ONLY the legacy scope's rows to the minted identity.
        let minted = Projector::open(shared, "mint123").unwrap();
        let moved = minted.migrate_project("oldname", "mint123").unwrap();
        assert_eq!(
            moved, 2,
            "both the pre-mint decision and its governed file re-key (2 nodes moved)"
        );

        // The minted read now returns the pre-mint history - it did NOT orphan.
        let g = minted.subgraph(&["pre.rs".to_string()], 2).unwrap();
        assert!(
            g.nodes.iter().any(|n| n.id == "pre-d"),
            "the re-keyed pre-mint decision is reachable under the minted identity, got {g:?}"
        );
        assert_eq!(
            minted.resolve("pre-d").unwrap().as_deref(),
            Some("pre-d"),
            "the pre-mint node resolves under the minted identity after migration"
        );

        // The legacy scope is now empty, and the sibling project's SAME-id rows are untouched.
        let projs = node_projects(&minted);
        assert!(
            !projs.iter().any(|(_, p)| p == "oldname"),
            "no row keeps the legacy scope after migration, got {projs:?}"
        );
        assert!(
            projs.iter().any(|(id, p)| id == "pre-d" && p == "sibling"),
            "another project's same-id row is left fully intact, got {projs:?}"
        );
        assert_eq!(
            projs
                .iter()
                .filter(|(id, p)| id == "pre-d" && p == "mint123")
                .count(),
            1,
            "exactly one minted pre-d row exists (the re-key never duplicated), got {projs:?}"
        );

        // Idempotent: a re-open after the migration re-keys nothing (the legacy scope is empty).
        assert_eq!(
            minted.migrate_project("oldname", "mint123").unwrap(),
            0,
            "re-keying again moves nothing"
        );
    }

    /// Spec 117, A MIGRATED PROJECT STAYS LIVE: [`Projector::migrate_project`] re-keys every
    /// project-keyed table the file holds, in one transaction, and skips each it does not hold.
    mod migrate_project {
        use super::leaf_keys_resolution::write_directly;
        use super::*;

        /// Every table of the projection that carries a `project` column.
        const PROJECT_KEYED: [&str; 3] = ["nodes", "edges", "node_assertions"];

        /// How many rows of each of `tables` in `p`'s file carry the scope `project`.
        fn rows_under(p: &Projector, tables: &[&str], project: &str) -> Vec<(String, i64)> {
            tables
                .iter()
                .map(|table| {
                    let sql = format!("SELECT count(*) FROM {table} WHERE project = ?1");
                    let n: Vec<i64> = raw_rows(p, &sql, [project], |r| r.get(0));
                    (table.to_string(), n[0])
                })
                .collect()
        }

        /// `tables` each paired with its row count from `counts`, in order.
        fn counted(tables: &[&str], counts: &[i64]) -> Vec<(String, i64)> {
            tables
                .iter()
                .zip(counts)
                .map(|(table, n)| (table.to_string(), *n))
                .collect()
        }

        /// `p`'s migration of its own project to `minted`: the nodes it moved, or its error's
        /// text.
        fn migrate_to_minted(p: &Projector) -> Result<usize, String> {
            p.migrate_project(&p.project, "minted").map_err(|e| e.0)
        }

        /// A fresh projector holding the decision `d1` governing `src/f.rs`: two nodes, one edge
        /// and the two node assertions behind them ([`HELD`]).
        fn holding_a_decision() -> Projector {
            let p = crate::test_support::fold_events([]);
            crate::test_support::apply_decision(&p, 1, "d1", "governs f", &["src/f.rs"], "");
            p
        }

        /// The rows of each [`PROJECT_KEYED`] table [`holding_a_decision`] leaves.
        const HELD: [i64; 3] = [2, 1, 2];

        /// A file that owes its rebuild is opened as it stands, so it may hold `nodes` and `edges`
        /// and none of the ledgers; the migration moves both and skips every table the file does
        /// not hold.
        #[test]
        fn an_owed_store_holding_only_nodes_and_edges_migrates_both() {
            let owed = holding_a_decision();
            let from = owed.project.clone();
            write_directly(&owed, |tx, _| {
                tx.execute_batch(&format!("{DROP_LEDGERS} PRAGMA user_version = 0;"))
                    .unwrap();
            });
            assert!(owed.rebuild_owed().unwrap());
            let tables = ["nodes", "edges"];
            assert_eq!(migrate_to_minted(&owed), Ok(2));
            assert_eq!(
                rows_under(&owed, &tables, "minted"),
                counted(&tables, &HELD[..2])
            );
            assert_eq!(rows_under(&owed, &tables, &from), counted(&tables, &[0, 0]));
        }

        /// Every row of `p`'s file but its `applied` ledger, its fold rule, and whether its
        /// `nodes` and `edges` carry a `project` column.
        fn as_it_stands(p: &Projector) -> (Vec<String>, i64, [bool; 2]) {
            let conn = p.conn.lock().unwrap();
            let keyed =
                ["nodes", "edges"].map(|table| column_exists(&conn, table, "project").unwrap());
            let rule = fold_rule(&conn).unwrap();
            drop(conn);
            (projection_but_ledger(p), rule, keyed)
        }

        /// A graph.db folded before spec 28 owes its rebuild and is opened as it stands, its
        /// `nodes` and `edges` with no `project` column; the migration moves nothing and leaves
        /// the file as planted.
        #[test]
        fn a_pre_project_owed_store_migrates_nothing_and_stands_as_planted() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph.db");
            let path = path.to_str().unwrap();
            Connection::open(path)
                .unwrap()
                .execute_batch(&format!(
                    "{PRE_PROJECT_GRAPH} INSERT INTO applied VALUES (1);"
                ))
                .unwrap();
            let owed = Projector::open(path, "legacy").unwrap();
            assert!(owed.rebuild_owed().unwrap());
            let planted = as_it_stands(&owed);
            assert_eq!(
                (planted.0.len(), planted.1, planted.2),
                (3, 0, [false, false]),
                "the open leaves the two nodes and the edge as planted, at no fold rule"
            );
            assert_eq!(
                owed.migrate_project("legacy", "minted").map_err(|e| e.0),
                Ok(0)
            );
            assert_eq!(as_it_stands(&owed), planted);
        }

        /// The error a trigger planted by [`refusing_the_rekey_of`] raises.
        const REFUSED: &str = "re-key refused";

        /// A re-key that fails in `table` fails the whole migration with its error and moves
        /// nothing, in that table or any other: a trigger refuses every update of `table`.
        fn refusing_the_rekey_of(table: &str) {
            let p = holding_a_decision();
            let from = p.project.clone();
            write_directly(&p, |tx, _| {
                tx.execute_batch(&format!(
                    "CREATE TRIGGER refuse BEFORE UPDATE ON {table}
                     BEGIN SELECT RAISE(ABORT, '{REFUSED}'); END;"
                ))
                .unwrap();
            });
            assert_eq!(
                migrate_to_minted(&p),
                Err(REFUSED.to_string()),
                "the refused re-key of {table} fails the migration"
            );
            assert_eq!(
                (
                    rows_under(&p, &PROJECT_KEYED, &from),
                    rows_under(&p, &PROJECT_KEYED, "minted")
                ),
                (
                    counted(&PROJECT_KEYED, &HELD),
                    counted(&PROJECT_KEYED, &[0; 3])
                ),
                "a refused re-key of {table} leaves every row under the old scope"
            );
        }

        /// The edges, the nodes and a ledger: each re-keyed by its own update.
        #[test]
        fn a_refused_rekey_of_the_edges_the_nodes_or_a_ledger_moves_nothing() {
            for table in ["edges", "nodes", "node_assertions"] {
                refusing_the_rekey_of(table);
            }
        }

        /// A column check that fails fails the whole migration with its error and moves nothing:
        /// `node_assertions` stands as a view over a table the file lacks, so reading its columns
        /// fails.
        #[test]
        fn a_failed_column_check_fails_the_migration_and_moves_nothing() {
            let p = holding_a_decision();
            let from = p.project.clone();
            write_directly(&p, |tx, _| {
                tx.execute_batch(
                    "DROP VIEW IF EXISTS live_node_assertions; DROP TABLE node_assertions;
                     CREATE VIEW node_assertions AS SELECT * FROM gone;",
                )
                .unwrap();
            });
            assert_eq!(
                migrate_to_minted(&p),
                Err("no such table: main.gone".to_string())
            );
            let tables = ["nodes", "edges"];
            assert_eq!(rows_under(&p, &tables, &from), counted(&tables, &HELD[..2]));
        }

        /// [`PROJECT_KEYED`] is every table of a fresh graph file that carries a `project` column,
        /// read from the file's schema, and the migration re-keys each: `nodes`, `edges` and
        /// every [`PROJECT_KEYED_LEDGERS`] table.
        #[test]
        fn the_project_keyed_tables_are_every_table_carrying_a_project_column() {
            let p = crate::test_support::fold_events([]);
            let keyed: Vec<String> = raw_rows(
                &p,
                "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c
                  WHERE m.type = 'table' AND c.name = 'project'
                  ORDER BY m.name",
                [],
                |r| r.get(0),
            );
            let mut oracle = PROJECT_KEYED.map(String::from).to_vec();
            oracle.sort();
            assert_eq!(keyed, oracle);
            assert_eq!(PROJECT_KEYED[2..], PROJECT_KEYED_LEDGERS);
        }

        /// A store holding every table migrates each, moving every row to the minted scope.
        #[test]
        fn a_store_holding_every_keyed_table_migrates_each() {
            let p = holding_a_decision();
            let from = p.project.clone();
            assert_eq!(migrate_to_minted(&p), Ok(2));
            assert_eq!(
                rows_under(&p, &PROJECT_KEYED, "minted"),
                counted(&PROJECT_KEYED, &HELD)
            );
            assert_eq!(
                rows_under(&p, &PROJECT_KEYED, &from),
                counted(&PROJECT_KEYED, &[0; 3])
            );
        }
    }

    #[test]
    fn subgraph_traversal_and_edge_scope_are_pinned_independently_of_the_node_fetch() {
        // Spec 28 criterion 2, hardening. The base isolation test distinguishes projects by node
        // id, so the node-fetch scope alone could mask a traversal that wrongly crossed into
        // another project OR an edge fetched from another project. This fixture makes the
        // TRAVERSAL scope (`e.project` in the recursive CTE) and the EDGE-FETCH scope (`project`
        // on the edge read) each INDEPENDENTLY necessary, keyed on rows whose ids ALSO exist
        // under the reading project so the node-fetch scope cannot hide either leak.
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("graph.db");
        let shared = shared.to_str().unwrap();

        // In alpha, shared.rs connects to a-seed, and `bridge` exists but connects ONLY to
        // alpha-side.rs - there is NO alpha edge between shared.rs and bridge.
        let alpha = Projector::open(shared, "alpha").unwrap();
        apply_decision(&alpha, 1, "a-seed", "x", &["shared.rs"], "");
        apply_decision(&alpha, 2, "bridge", "x", &["alpha-side.rs"], "");

        // In beta the SAME ids exist, PLUS a beta edge between shared.rs and bridge (bridge
        // governs shared.rs) and a second beta edge between a-seed and shared.rs. Every endpoint
        // id also exists under alpha, so either edge would leak into alpha's read if a scope
        // clause were dropped - the node-fetch scope alone cannot hide it.
        let beta = Projector::open(shared, "beta").unwrap();
        apply_decision(&beta, 3, "a-seed", "y", &["shared.rs"], "");
        apply_decision(&beta, 4, "bridge", "y", &["shared.rs"], "");

        // Non-vacuous fixture: bridge exists under BOTH projects; beta has a shared.rs<->bridge
        // edge and alpha does not.
        let projs = node_projects(&alpha);
        assert!(
            projs.iter().any(|(id, p)| id == "bridge" && p == "alpha"),
            "bridge exists under alpha (so a leaked traversal would surface it), got {projs:?}"
        );
        assert!(
            projs.iter().any(|(id, p)| id == "bridge" && p == "beta"),
            "bridge exists under beta, got {projs:?}"
        );
        let bridge_edges = edges_touching(&alpha, "bridge");
        assert!(
            bridge_edges
                .iter()
                .any(|(f, t, p)| p == "beta" && (f == "shared.rs" || t == "shared.rs")),
            "beta has an edge between shared.rs and bridge (the traversal bait), got {bridge_edges:?}"
        );
        assert!(
            !bridge_edges
                .iter()
                .any(|(f, t, p)| p == "alpha" && (f == "shared.rs" || t == "shared.rs")),
            "alpha has NO edge between shared.rs and bridge, got {bridge_edges:?}"
        );

        let ag = alpha.subgraph(&["shared.rs".to_string()], 2).unwrap();
        // (1) TRAVERSAL scope: bridge is reachable from shared.rs ONLY via beta's edge, and its
        // id exists under alpha, so a dropped CTE `e.project` clause would surface alpha's bridge.
        assert!(
            !ag.nodes.iter().any(|n| n.id == "bridge"),
            "alpha's traversal must not cross beta's edge into `bridge`, got {ag:?}"
        );
        // (2) EDGE-FETCH scope: only alpha's own edge among the reached ids is returned. a-seed
        // and shared.rs both exist under beta with a beta edge between them, so a dropped edge
        // `project` clause would also return that beta edge. Exactly one alpha edge spans the set.
        assert_eq!(
            ag.edges.len(),
            1,
            "exactly alpha's one edge among the reached nodes is returned (never beta's), got {ag:?}"
        );
        assert!(
            ag.edges
                .iter()
                .all(|e| (e.from == "a-seed" && e.to == "shared.rs")
                    || (e.from == "shared.rs" && e.to == "a-seed")),
            "the returned edge is alpha's a-seed<->shared.rs edge, got {ag:?}"
        );
    }

    #[test]
    fn a_pre_tier_graph_db_migrates_additively_backfilling_the_extracted_tier() {
        // Additive backward-compat (spec 29a, addendum 6.2, "migrate in place like
        // migrate_project_scope"): a graph.db written before the tier existed has an `edges` table
        // with no `tier` column. Opening it must migrate in place WITHOUT wiping it, backfilling
        // every existing edge to EXTRACTED - the correct tier for a dev-loop edge - so the edge
        // survives and reads back tiered.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();

        // Hand-build a project-scoped-but-tier-less edges table and seed a GOVERNS edge.
        {
            let conn = Connection::open(path).unwrap();
            conn.execute_batch(
                "CREATE TABLE nodes (
                   id TEXT NOT NULL, kind TEXT NOT NULL, attrs TEXT,
                   project TEXT NOT NULL DEFAULT '', PRIMARY KEY (id, project)
                 );
                 CREATE TABLE edges (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   from_id TEXT NOT NULL, to_id TEXT NOT NULL, rel TEXT NOT NULL,
                   valid_from INTEGER NOT NULL, valid_to INTEGER, source INTEGER NOT NULL,
                   project TEXT NOT NULL DEFAULT ''
                 );
                 CREATE TABLE aliases (alias TEXT PRIMARY KEY, canonical_id TEXT NOT NULL);
                 CREATE TABLE applied (position INTEGER PRIMARY KEY);
                 INSERT INTO nodes (id, kind, attrs, project)
                   VALUES ('old-d', 'decision', '{\"summary\":\"legacy\"}', 'p');
                 INSERT INTO nodes (id, kind, attrs, project) VALUES ('old.rs', 'artifact', NULL, 'p');
                 INSERT INTO edges (from_id, to_id, rel, valid_from, valid_to, source, project)
                   VALUES ('old-d', 'old.rs', 'GOVERNS', 100, NULL, 1, 'p');",
            )
            .unwrap();
        }

        // Opening through the scoped constructor runs both migrations (project already present,
        // tier newly added) without error, and the legacy edge survives, backfilled to EXTRACTED.
        let p = Projector::open(path, "p").unwrap();
        let g = p.subgraph(&["old.rs".to_string()], 2).unwrap();
        assert_eq!(
            edge_tier(&g, REL_GOVERNS, "old.rs"),
            TIER_EXTRACTED,
            "the migrated legacy edge survives and backfills to the EXTRACTED tier"
        );
    }

    #[test]
    fn tier_default_matches_the_extracted_const() {
        // The `SCHEMA` / migration SQL hard-codes the tier column default as the literal 'extracted'
        // (a const cannot be spliced into the SQL literal), and every persisted tier is read back as
        // its literal. Pin all three in lockstep with their consts, so a rename of a const can never
        // silently diverge from the stored value.
        assert_eq!(TIER_EXTRACTED, "extracted");
        assert_eq!(TIER_INFERRED, "inferred");
        assert_eq!(TIER_AMBIGUOUS, "ambiguous");
    }

    // ---- spec 29a criterion 4: the code graph is REBUILDABLE from the log ----

    /// Every user-defined index name on the graph tables, read from `sqlite_master` (the
    /// implicit `sqlite_autoindex_*` primary-key indexes are excluded), so a test can assert an
    /// additive migration created a named index.
    fn index_names(p: &Projector) -> BTreeSet<String> {
        raw_rows(
            p,
            "SELECT name FROM sqlite_master
              WHERE type = 'index' AND name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )
    }

    /// The `EXPLAIN QUERY PLAN` `detail` lines for `sql`, so a test can assert the planner chose a
    /// named index rather than a full table scan.
    fn query_plan(p: &Projector, sql: &str, params: impl rusqlite::Params) -> Vec<String> {
        let conn = p.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        stmt.query_map(params, |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Assert some step of `plan`, a [`query_plan`] answer, spells `step`.
    fn assert_plan_uses(plan: &[String], step: &str) {
        assert!(plan.iter().any(|d| d.contains(step)), "{plan:?}");
    }

    #[test]
    fn additive_indexes_exist_and_the_leaf_bound_edge_and_node_seeks_use_them() {
        // Spec 45 criterion 4, re-expressed by spec 119 criterion 2: the additive indexes that
        // keep whole-graph and directed reads sub-linear are present after migration and are
        // actually USED, and the node name-suffix index is gone. This test names NO feature-gated
        // symbol, so it compiles and runs identically on the default and `--no-default-features`
        // lanes. `open` runs the migration, so a fresh db already carries every index.
        let p = Projector::open(":memory:", "test").unwrap();
        let names = index_names(&p);
        for present in [
            "idx_edges_live_rel_from",
            "idx_nodes_leaf",
            "idx_edges_live_to_name_suffix",
        ] {
            assert!(
                names.contains(present),
                "{present} is present; got {names:?}"
            );
        }
        assert!(
            !names.contains("idx_nodes_name_suffix"),
            "the node name-suffix index is retired; got {names:?}"
        );

        // ARE USED (edge expression index): the edge side's two-value binding of a leaf seeks the
        // live-edge target-text index, the expression it embeds being the indexed one.
        let bound = format!(
            "SELECT from_id FROM edges WHERE valid_to IS NULL AND {}",
            edge_binds_leaf_sql("to_id", "?1")
        );
        let plan = query_plan(&p, &bound, ["new"]);
        assert!(
            plan.iter()
                .any(|d| d.contains("USING INDEX idx_edges_live_to_name_suffix")),
            "the two-value edge seek uses idx_edges_live_to_name_suffix; plan was {plan:?}"
        );

        // ARE USED (partial index): the relationship-scoped forward scan
        // (`rel = ? AND valid_to IS NULL`, the shape a directed CALLS traversal walks) is served by
        // the partial live-edge index. The query carries the exact `valid_to IS NULL` term, so
        // SQLite is allowed to pick the partial index over the plain `from_id`/`to_id` indexes.
        let plan = query_plan(
            &p,
            "SELECT to_id FROM edges WHERE rel = 'CALLS' AND valid_to IS NULL",
            [],
        );
        assert!(
            plan.iter().any(|d| d.contains("idx_edges_live_rel_from")),
            "the relationship-scoped forward scan uses the partial idx_edges_live_rel_from; plan was {plan:?}"
        );
    }

    /// The record half's rows read together answer its per-id reads: GIVEN this project's nodes
    /// and live edges, a superseded edge and another project's rows, WHEN the rows of ids (nodes
    /// with edges both ways, an edge end with no node, an id twice, an id nothing holds) are read
    /// together, THEN each id's rows are its node, edges out and edges in read alone, and each
    /// of the three reads seeks its table by the id rather than scanning it.
    #[test]
    fn rows_read_together_answer_the_per_id_reads_and_seek_their_tables() {
        let p = Projector::open(":memory:", "test").unwrap();
        leaf_keys_resolution::write_directly(&p, |tx, project| {
            let nodes = [
                ("d1", KIND_DECISION),
                ("src/f.rs", KIND_FILE),
                ("f1", KIND_FINDING),
            ];
            for (id, kind) in nodes {
                ensure_node(tx, id, kind, &[("title", id)], project).unwrap();
            }
            let edges = [
                ("d1", "src/f.rs", REL_GOVERNS),
                ("f1", "src/f.rs", REL_ABOUT),
                ("f1", "d1", REL_ABOUT),
                ("d1", "src/gone.rs", REL_GOVERNS),
            ];
            for (from, to, rel) in edges {
                add_edge(tx, from, to, rel, 7, 3, project, TIER_EXTRACTED).unwrap();
            }
            let old = add_edge(
                tx,
                "f1",
                "src/old.rs",
                REL_ABOUT,
                7,
                3,
                project,
                TIER_EXTRACTED,
            );
            let superseded = "UPDATE edges SET valid_to = 9 WHERE id = ?1";
            tx.execute(superseded, [old.unwrap()]).unwrap();
            ensure_node(tx, "nothing", KIND_DECISION, &[], "other").unwrap();
            add_edge(
                tx,
                "d1",
                "nothing",
                REL_ABOUT,
                7,
                3,
                "other",
                TIER_EXTRACTED,
            )
            .unwrap();
        });
        let ids = [
            "d1",
            "src/f.rs",
            "src/gone.rs",
            "f1",
            "d1",
            "nothing",
            "src/old.rs",
        ];
        let together = p.rows(&ids).unwrap();
        assert_eq!(together.len(), ids.len());
        let mut held = 0;
        for (id, rows) in ids.iter().zip(&together) {
            let alone = (
                p.node(id).unwrap(),
                p.out(id).unwrap(),
                p.incoming(id).unwrap(),
            );
            let rows = (rows.node.clone(), rows.out.clone(), rows.incoming.clone());
            held += rows.1.len() + rows.2.len() + usize::from(rows.0.is_some());
            assert_eq!(format!("{rows:?}"), format!("{alone:?}"), "{id}");
        }
        // d1 twice (a node, two edges out, one in), src/f.rs, src/gone.rs, f1.
        assert_eq!(
            held,
            2 * 4 + 3 + 1 + 3,
            "the rows read hold what the fixture wrote"
        );
        let list = r#"["d1","f1"]"#;
        let reads = [
            ("nodes", NODES_ONE_OF_LIST.to_string()),
            ("edges", live_edges_sql("from_id", ONE_OF_LIST)),
            ("edges", live_edges_sql("to_id", ONE_OF_LIST)),
        ];
        for (table, sql) in reads {
            let plan = query_plan(&p, &sql, params!["test", list]);
            assert_plan_uses(&plan, &format!("SEARCH {table} USING"));
            assert!(
                !plan.iter().any(|d| d.starts_with(&format!("SCAN {table}"))),
                "{sql}: {plan:?}"
            );
        }
    }

    /// Spec 119 criterion 1 (THE LEAF KEYS RESOLUTION): every node-side reader keys a definition
    /// by its leaf, so a nested definition written directly in `a.rs` (`a.rs::T::new`, named
    /// `new`) answers the references `b.rs` folds after it, one assertion per node-side row.
    mod leaf_keys_resolution {
        use super::*;
        use rigger_domain::contextgraph::query::node_leaf;

        /// Run `write` in one committed transaction on `p`'s own connection: the direct writes a
        /// test makes beneath the fold - a nested id planted before any payload carries its path,
        /// a row no fold leaves behind, or a file brought back to an older schema.
        pub(super) fn write_directly(p: &Projector, write: impl FnOnce(&Transaction, &str)) {
            let mut conn = p.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            write(&tx, &p.project);
            tx.commit().unwrap();
        }

        /// Write code entity `id` carrying `attrs`.
        pub(super) fn entity(tx: &Transaction, project: &str, id: &str, attrs: &[(&str, &str)]) {
            ensure_node(tx, id, KIND_CODE_ENTITY, attrs, project).unwrap();
        }

        /// Write the function definitions `(id, name)`.
        pub(super) fn define(p: &Projector, defs: &[(&str, &str)]) {
            let defs: Vec<_> = defs
                .iter()
                .map(|(id, name)| (*id, *name, "function"))
                .collect();
            define_kinds(p, &defs);
        }

        /// Write the definitions `(id, name, kind)`.
        pub(super) fn define_kinds(p: &Projector, defs: &[(&str, &str, &str)]) {
            write_directly(p, |tx, project| {
                for (id, name, kind) in defs {
                    let attrs = [("name", *name), ("kind", *kind), ("line", "1")];
                    entity(tx, project, id, &attrs);
                }
            });
        }

        /// Write the live `rel` edge `from -> to` at `tier`, first planting each endpoint
        /// no node holds yet as a nameless node: a file for an id holding no `::`, else a code
        /// entity. The edge is spelled whatever `to` spells, before any fold spells it.
        pub(super) fn edge_directly(p: &Projector, from: &str, to: &str, rel: &str, tier: &str) {
            write_directly(p, |tx, project| {
                for id in [from, to] {
                    if node_row(tx, id, project).unwrap().is_none() {
                        let kind = if id.contains("::") {
                            KIND_CODE_ENTITY
                        } else {
                            KIND_FILE
                        };
                        ensure_node(tx, id, kind, &[], project).unwrap();
                    }
                }
                add_edge(tx, from, to, rel, 0, 4, project, tier).unwrap();
            });
        }

        /// The value the SQL expression `expr` gives node `id`'s row, paired with the value the
        /// in-memory rule `read` it spells gives the same stored node.
        pub(super) fn stored_beside(
            p: &Projector,
            expr: &str,
            id: &str,
            read: fn(&Node) -> Option<&str>,
        ) -> (Option<String>, Option<String>) {
            let sql = format!("SELECT {expr} FROM nodes WHERE id = ?1");
            let stored = raw_rows::<_, Vec<_>>(p, &sql, [id], |r| r.get(0)).remove(0);
            let conn = p.conn.lock().unwrap();
            let node = node_row(&conn, id, &p.project).unwrap().unwrap();
            (stored, read(&node).map(str::to_string))
        }

        /// The id `p.locate(query)` resolves to, insisting it resolves to exactly one.
        pub(super) fn located(p: &Projector, query: &str) -> String {
            match p.locate(query).unwrap() {
                Located::One(site) => site.id,
                other => panic!("{query} resolves to one node; got {other:?}"),
            }
        }

        #[test]
        fn locate_answers_a_bare_query_by_the_leaf_of_a_nested_definition() {
            let p = Projector::open(":memory:", "test").unwrap();
            write_directly(&p, |tx, project| {
                let new = [("name", "new"), ("kind", "function"), ("line", "3")];
                entity(tx, project, "a.rs::T::new", &new);
                let field = [("name", "field"), ("kind", "field"), ("line", "5")];
                entity(tx, project, "a.rs::S.field", &field);
                let op = [("name", "%"), ("kind", "method"), ("line", "7")];
                entity(tx, project, "a.rs::T::%", &op);
            });
            assert_eq!(located(&p, "new"), "a.rs::T::new");
            assert_eq!(located(&p, "field"), "a.rs::S.field");
            assert_eq!(located(&p, "%"), "a.rs::T::%");
        }

        #[test]
        fn the_pinned_leaf_expression_answers_as_node_leaf() {
            let p = Projector::open(":memory:", "test").unwrap();
            let named = [
                ("a.rs::T::new", "new"),
                ("f.ts::A.B", "A.B"),
                ("f.ts::a::b", "a::b"),
                ("x", ""),
            ];
            define(&p, &named);
            let leaves: Vec<(Option<String>, Option<String>)> = named
                .iter()
                .map(|(id, _)| stored_beside(&p, node_leaf_sql(), id, node_leaf))
                .collect();
            let expected = [Some("new"), Some("A.B"), Some("a::b"), None]
                .map(|leaf| leaf.map(str::to_string))
                .map(|leaf| (leaf.clone(), leaf));
            assert_eq!(leaves, expected);
        }

        #[test]
        fn the_leaf_index_serves_the_pinned_leaf_query() {
            let p = Projector::open(":memory:", "test").unwrap();
            assert!(index_names(&p).contains("idx_nodes_leaf"));
            define(&p, &[("a.rs::T::new", "new"), ("b.rs::new", "new")]);
            let pinned = format!(
                "SELECT id FROM nodes WHERE project = 'test' AND {} = 'new'",
                node_leaf_sql()
            );
            assert_plan_uses(
                &query_plan(&p, &pinned, []),
                "USING COVERING INDEX idx_nodes_leaf",
            );
        }
    }

    /// Spec 119 criterion 14 (THE MEMBER RULE): a file's members are its named code entities by
    /// `query::member_file`, spelled in the store by `member_sql()`, which `members` embeds, so
    /// `subgraph`'s member hops load a file's members one hop on and a member its file, with no
    /// file `CONTAINS` written.
    mod member_rule {
        use super::leaf_keys_resolution::{
            define, edge_directly, entity, stored_beside, write_directly,
        };
        use super::*;
        use crate::test_support::{
            file_half, fold_events, hold, BARE_PARENT, FILE_MATE, FLAT_LEAF_ID, LEAF_PLACEHOLDER,
            MAKE_TARGET, NESTED_METHOD, RANGE_ARTIFACT,
        };
        use rigger_domain::contextgraph::query::{member_file, path_leaf};

        /// Plant, by direct writes with no edge: [`NESTED_METHOD`]'s file node, that method and
        /// [`FILE_MATE`] named by their leaves (only an unkeyed assertion holds each), a named
        /// definition whose id holds no `::` (that leaf alone), [`LEAF_PLACEHOLDER`] and
        /// [`BARE_PARENT`] nameless, [`RANGE_ARTIFACT`] an `artifact` carrying its leaf, and
        /// [`FLAT_LEAF_ID`] held by a decision.
        fn plant() -> Projector {
            let p = fold_events([]);
            let named = [NESTED_METHOD, FILE_MATE, RANGE_ARTIFACT].map(|id| (id, path_leaf(id)));
            define(&p, &named);
            let fileless = path_leaf(FILE_MATE);
            define(&p, &[(fileless, fileless)]);
            write_directly(&p, |tx, project| {
                let file = file_half(NESTED_METHOD);
                ensure_node(tx, file, KIND_FILE, &[], project).unwrap();
                for bare in [LEAF_PLACEHOLDER, BARE_PARENT] {
                    entity(tx, project, bare, &[]);
                }
                tx.execute(
                    "UPDATE nodes SET kind = ?1 WHERE id = ?2 AND project = ?3",
                    params![KIND_ARTIFACT, RANGE_ARTIFACT, project],
                )
                .unwrap();
            });
            hold(&p, 1, &[FLAT_LEAF_ID]);
            p
        }

        /// The ids of the nodes `p.subgraph` loads from `seed` within `depth` hops, sorted.
        fn reach(p: &Projector, seed: &str, depth: i64) -> Vec<String> {
            let g = p.subgraph(&[seed.to_string()], depth).unwrap();
            let mut ids: Vec<String> = g.nodes.into_iter().map(|n| n.id).collect();
            ids.sort();
            ids
        }

        #[test]
        fn a_file_seed_loads_its_members_one_hop_on_and_no_nameless_node() {
            let p = plant();
            let file = file_half(NESTED_METHOD);
            assert_eq!(reach(&p, file, 0), [file]);
            assert_eq!(reach(&p, file, 1), [file, NESTED_METHOD, FILE_MATE]);
        }

        #[test]
        fn a_member_seed_loads_its_file_one_hop_on_and_its_file_mates_the_next() {
            let p = plant();
            let file = file_half(NESTED_METHOD);
            assert_eq!(reach(&p, NESTED_METHOD, 0), [NESTED_METHOD]);
            assert_eq!(reach(&p, NESTED_METHOD, 1), [file, NESTED_METHOD]);
            assert_eq!(
                reach(&p, NESTED_METHOD, 2),
                [file, NESTED_METHOD, FILE_MATE]
            );
        }

        #[test]
        fn a_members_neighbour_sits_one_hop_past_the_member() {
            let p = plant();
            let (file, outside) = (file_half(NESTED_METHOD), file_half(MAKE_TARGET));
            edge_directly(&p, FILE_MATE, outside, REL_CALLS, TIER_INFERRED);
            assert_eq!(reach(&p, file, 1), [file, NESTED_METHOD, FILE_MATE]);
            assert_eq!(
                reach(&p, file, 2),
                [outside, file, NESTED_METHOD, FILE_MATE]
            );
        }

        #[test]
        fn another_projects_members_stay_out_of_the_reach() {
            let p = plant();
            let other = format!("{}-other", p.project);
            for id in [NESTED_METHOD, FILE_MATE] {
                write_directly(&p, |tx, _| {
                    tx.execute(
                        "UPDATE nodes SET project = ?1 WHERE id = ?2",
                        params![other, id],
                    )
                    .unwrap();
                });
            }
            write_directly(&p, |tx, project| {
                entity(tx, project, NESTED_METHOD, &[]);
            });
            let file = file_half(NESTED_METHOD);
            assert_eq!(reach(&p, file, 1), [file]);
            assert_eq!(reach(&p, NESTED_METHOD, 1), [NESTED_METHOD]);
        }

        #[test]
        fn a_bare_parent_seed_loads_no_file() {
            let p = plant();
            assert_eq!(reach(&p, BARE_PARENT, 2), [BARE_PARENT]);
        }

        #[test]
        fn the_member_expression_answers_as_member_file() {
            let p = plant();
            let ids = [
                NESTED_METHOD,
                LEAF_PLACEHOLDER,
                BARE_PARENT,
                FLAT_LEAF_ID,
                RANGE_ARTIFACT,
                path_leaf(FILE_MATE),
            ];
            let files: Vec<(Option<String>, Option<String>)> = ids
                .into_iter()
                .map(|id| stored_beside(&p, &member_sql(), id, member_file))
                .collect();
            let file = Some(file_half(NESTED_METHOD).to_string());
            let expected = [file, None, None, None, None, None].map(|f| (f.clone(), f));
            assert_eq!(files, expected);
        }

        #[test]
        fn the_id_range_holds_exactly_the_ids_whose_file_half_is_the_file() {
            let p = plant();
            let file = file_half(NESTED_METHOD);
            let sql = format!("SELECT {} FROM nodes LIMIT 1", id_range_sql("?1", "?2"));
            let below = format!("{file}:");
            let empty_rest = format!("{file}::");
            let above = format!("{file}:;");
            let held: Vec<bool> = [below.as_str(), empty_rest.as_str(), NESTED_METHOD, &above]
                .into_iter()
                .map(|id| raw_rows::<_, Vec<_>>(&p, &sql, [id, file], |r| r.get(0)).remove(0))
                .collect();
            assert_eq!(held, [false, true, true, false]);
        }
    }

    /// Spec 119 criterion 7 (A BARE SHOW FINDS A LEAF OR PATH) over the record graph: a record
    /// whose id holds `::` answers its own id where no definition does, over hand-built events.
    mod a_bare_show_finds_a_leaf_or_path {
        use super::leaf_keys_resolution::located;
        use super::*;
        use crate::test_support::hold;

        /// Once `then` folds at position 1, each `(query, id)` of `shown` shows the one node `id`.
        fn shows(then: impl FnOnce(&Projector, u64), shown: &[(&str, &str)]) {
            let p = Projector::open(":memory:", "test").unwrap();
            then(&p, 1);
            for (query, id) in shown {
                assert_eq!(located(&p, query), *id, "{query}");
            }
        }

        crate::test_cases! {
            a_flat_id_a_decision_is_named_by_answers_that_decision: shows(
                |p, pos| apply_decision(p, pos, "a.rs::new", "flat", &[], ""),
                &[("a.rs::new", "a.rs::new")],
            );
            an_artifact_spelling_a_path_answers_where_no_definition_does: shows(
                |p, pos| hold(p, pos, &["T::new"]),
                &[("T::new", "T::new")],
            );
        }
    }

    /// Spec 119 criterion 2 (THE EDGE SIDE BINDS THE LEAF): every edge-side reader binds its
    /// seed's leaf and matches an edge's target text against the leaf and the sigil-prefixed
    /// leaf, over a nested definition `a.rs::T::new` written directly and `b.rs`'s references to
    /// `new`, each spelled `b.rs::new` and `b.rs::%new`.
    mod edge_side_binds_the_leaf {
        use super::leaf_keys_resolution::{define, edge_directly, entity, write_directly};
        use super::*;
        use crate::test_support::{
            call_frontiers, call_node_ids, call_walk, referenced_not_called_ids,
        };

        /// The callers walk from `seed`, a definition of leaf `leaf` written directly, reaches the
        /// caller `caller` whose call targets the nameless `target`, as an unambiguous caller.
        fn the_callers_walk_reaches(seed: (&str, &str), caller: &str, target: &str) {
            let p = Projector::open(":memory:", "test").unwrap();
            define(&p, &[seed]);
            edge_directly(&p, caller, target, REL_CALLS, TIER_INFERRED);
            let up = call_walk(&records_graph(&p), seed.0, Direction::Up);
            assert_eq!(call_node_ids(&up), vec![seed.0, caller]);
            assert_eq!(call_frontiers(&up), Vec::new());
        }

        crate::test_cases! {
            the_callers_walk_from_a_nested_definition_reaches_a_caller_through_its_bare_leaf:
                the_callers_walk_reaches(("a.rs::T::new", "new"), "b.rs::run", "b.rs::new");
            the_callers_walk_from_a_nested_definition_reaches_a_caller_through_its_sigiled_leaf:
                the_callers_walk_reaches(("a.rs::T::new", "new"), "b.rs::run", "b.rs::%new");
            a_csharp_operator_percent_seed_reaches_its_double_percent_caller:
                the_callers_walk_reaches(("a.cs::T::%", "%"), "b.cs::run", "b.cs::%%");
        }

        #[test]
        fn referenced_not_called_counts_a_reference_through_the_leaf_its_sigil_and_a_nested_landing(
        ) {
            let p = Projector::open(":memory:", "test").unwrap();
            let nested = [("z.rs::T::new", "new"), ("w.rs::T::new", "new")];
            define(&p, &[("a.rs::T::new", "new")]);
            define(&p, &nested);
            for (file, target) in [
                ("x.rs", "x.rs::new"),
                ("y.rs", "y.rs::%new"),
                ("z.rs", "z.rs::T::new"),
                ("u.rs", "u.rs::new"),
                ("v.rs", "v.rs::%new"),
                ("w.rs", "w.rs::T::new"),
                ("o.rs", "o.rs::other"),
            ] {
                edge_directly(&p, file, target, REL_REFERENCES, TIER_INFERRED);
            }
            // `u.rs`, `v.rs` and `w.rs` also call `new` from within, through each spelling.
            for (caller, target) in [
                ("u.rs::run", "u.rs::new"),
                ("v.rs::run", "v.rs::%new"),
                ("w.rs::run", "w.rs::T::new"),
            ] {
                edge_directly(&p, caller, target, REL_CALLS, TIER_INFERRED);
            }
            assert_eq!(
                referenced_not_called_ids(&records_graph(&p), "a.rs::T::new"),
                vec!["x.rs", "y.rs", "z.rs"]
            );
        }

        /// A leg of the referenced-but-not-called read whose edge's source cannot be read fails
        /// the UP walk with that read's error, at a depth that walks no caller: `rel`'s edge from
        /// `b.rs` onto `b.rs::new`, beside the definition `a.rs::T::new`, its source made a blob.
        fn an_unreadable_leg_fails_the_up_walk(rel: &str) {
            let p = Projector::open(":memory:", "test").unwrap();
            define(&p, &[("a.rs::T::new", "new")]);
            edge_directly(&p, "b.rs", "b.rs::new", rel, TIER_INFERRED);
            write_directly(&p, |tx, _| {
                tx.execute(
                    "UPDATE edges SET from_id = x'00' WHERE to_id = 'b.rs::new'",
                    [],
                )
                .unwrap();
            });
            assert_eq!(
                p.calls(
                    &["a.rs::T::new".to_string()],
                    Direction::Up,
                    0,
                    TIER_INFERRED
                )
                .map(drop)
                .map_err(|e| e.0),
                Err("Invalid column type Blob at index: 0, name: from_id".to_string())
            );
        }

        crate::test_cases! {
            an_unreadable_referencing_leg_fails_the_up_walk:
                an_unreadable_leg_fails_the_up_walk(REL_REFERENCES);
            an_unreadable_calling_leg_fails_the_up_walk:
                an_unreadable_leg_fails_the_up_walk(REL_CALLS);
        }

        #[test]
        fn a_seed_with_no_leaf_names_nothing_referenced() {
            let p = Projector::open(":memory:", "test").unwrap();
            write_directly(&p, |tx, project| entity(tx, project, "x", &[]));
            edge_directly(&p, "f.rs", "f.rs::x", REL_REFERENCES, TIER_AMBIGUOUS);
            assert_eq!(
                referenced_not_called_ids(&records_graph(&p), "x"),
                Vec::<String>::new()
            );
        }
    }
}
