//! The rebuild of a graph file from the log: its lock, the source it reads, the shadow file it
//! folds into, the check that no record is lost, and the swap that puts the result in place.

use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::{params, Connection};

use super::log_position::{
    caught_up_beside, create_cursor, decide_step, log_switched, rebuild_cursor, rebuild_tail_owed,
    set_cursor, RebuildCursor, CAUGHT_UP, FOLD_BATCH,
};
use super::{
    be, failed_at, fold_rule, in_transaction, owed_by_file, prune_in, remove_if_present, schema,
    FrameError, Projector, PruneStats, PROJECTION_VERSION,
};
use crate::contextgraph::{Error, KIND_DECISION, KIND_FINDING, KIND_LESSON};
use crate::eventstore::{from_nanos, Event, EventStore, Position, Revision};
use crate::lockfile::HeldLock;
use crate::sqlite::{open_connection, truncate_log};

/// The state a rebuild ([`Projector::rebuild`]) keeps in the shadow file it folds and, from the
/// swap until the tail it owes is folded, in the live one, born together in one transaction
/// ([`in_transaction`]) and dropped together in one ([`DROP_REBUILD_STATE`]) once the tail is
/// folded - never apart:
/// - `rebuild_cursor`: the last position the rebuild folded, and what its run-closure prune removed
///   ([`prune_run_closure`]) - zero in the shadow, which is never pruned, and the one prune's counts
///   in the pruned copy the swap puts in place of the live file, so a rebuild interrupted in its
///   tail still reports what that prune removed ([`Rebuilt::pruned`]).
/// - `rebuild_run_closure`: the run attribution it gathers as it folds (spec 101) - every folded
///   event of the [`rigger_domain::run::RUN_CLOSURE_TYPES`], with the metadata that says whose it is
///   (spec 215), committed with the transaction that folded it - so every pass that reaches the swap, a resumed one included, derives the
///   run-closure prune from the whole of it ([`prune_run_closure`]).
/// - `rebuild_receipts`: the id of each receipt of what an orchestrator's reader was given that the
///   fold passed and left out (spec 245), by the log's own word of which records are receipts
///   ([`rigger_domain::telling::receipt_of`]), so a migration does not take the decision an older
///   rule folded of one for a record the refold lost ([`record_facts_lost`]).
pub(super) const REBUILD_STATE: &str = "
CREATE TABLE IF NOT EXISTS rebuild_cursor (
    position INTEGER NOT NULL,
    pruned_nodes INTEGER NOT NULL DEFAULT 0,
    reclaimed_edges INTEGER NOT NULL DEFAULT 0
);
INSERT INTO rebuild_cursor (position) SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM rebuild_cursor);
CREATE TABLE IF NOT EXISTS rebuild_run_closure (
    position INTEGER PRIMARY KEY,
    type TEXT NOT NULL,
    data BLOB NOT NULL,
    meta TEXT NOT NULL,
    valid_from INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS rebuild_receipts (id TEXT PRIMARY KEY);
";

/// Drop the [`REBUILD_STATE`] a rebuild kept, its tables in one transaction ([`in_transaction`]).
const DROP_REBUILD_STATE: &str = "
DROP TABLE rebuild_cursor;
DROP TABLE rebuild_run_closure;
DROP TABLE rebuild_receipts;
";

/// Where a [`RebuildSource`] hands each batch it streams, with the log's last position.
pub type RebuildSink<'s> = dyn FnMut(&[Event], Position) -> Result<(), Error> + 's;

/// Streams the log's live selection after a position into a [`RebuildSink`], in batches, each
/// handed with the log's last position so a caller can say how far along it is (spec 101): what a
/// [`Projector::rebuild`] folds. The sqlite event store's `read_live_selection` is the one in
/// production.
pub type RebuildSource<'s> = dyn FnMut(Position, &mut RebuildSink) -> Result<(), Error> + 's;

/// Hand `sink` the events of `log` - in position order - past position `after`, in batches of at
/// most `batch`, each with the log's last position: the [`RebuildSource`] body for a log already
/// read into memory.
pub fn stream_past(
    log: &[Event],
    after: Position,
    batch: usize,
    sink: &mut RebuildSink,
) -> Result<(), Error> {
    let head = log.last().map_or(after, |e| e.position);
    let from = log.partition_point(|e| e.position <= after);
    log[from..].chunks(batch).try_for_each(|b| sink(b, head))
}

/// The [`RebuildSource`] over `stream` of `store`, for a store with no live selection: each call
/// reads only what the stream gained since the call before it - the first from its start - through
/// the store's batched read ([`EventStore::read_stream_batched`]), holding at most one batch of
/// `batch` events at a time, and hands on the events of each batch past `after`, so a rebuild's
/// fold and its tail read each event of the stream once between them and never hold the stream.
pub fn stream_source<'s>(
    store: &'s dyn EventStore,
    stream: &'s str,
    batch: usize,
) -> impl FnMut(Position, &mut RebuildSink) -> Result<(), Error> + 's {
    let mut next: Revision = 0;
    move |after, sink| {
        store
            .read_stream_batched(stream, next, batch, &mut |events, head| {
                next = events.last().map_or(next, |e| e.revision + 1);
                // The batch's events past `after`, handed with the stream's head.
                stream_past(events, after, batch, &mut |past, _| sink(past, head))
                    .map_err(|e| crate::eventstore::Error::Backend(e.0))
            })
            .map_err(be)
    }
}

/// How far a [`Projector::rebuild`] has folded: `folded` events so far, the last through position
/// `through`, of the log from `start` (exclusive) to `head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebuildProgress {
    pub start: Position,
    pub through: Position,
    pub head: Position,
    pub folded: usize,
}

/// Why a command that needs the rebuild lock ([`Projector::lock_rebuild`]) is refused at once:
/// another holds it - a `rigger setup` rebuilding `graph.db`, a `rigger reset --runs` removing a
/// stale pruned copy, or a `rigger reset --derived` compacting the log. The one spelling of that
/// refusal, true of every holder, which `rigger setup` and `rigger reset --derived` exit on and
/// `rigger reset --runs` reports.
pub const REBUILD_IN_PROGRESS: &str =
    "graph.db.lock is held by another `rigger setup` or `rigger reset`";

/// The exclusion a [`Projector::rebuild`] of one graph file holds, from before it opens or creates
/// its shadow until its tail is folded and its cursor dropped (spec 101), and that a `rigger reset`
/// holds while it removes a stale pruned copy or compacts the log: the OS advisory lock on the
/// zero-byte `<path>.lock` beside the graph file - a file no holder removes, and one SQLite never
/// opens, so no connection's own locks ride on it. Only a rebuild holding it ever has a shadow
/// open, so a shadow is removed only when no other connection holds it. The lock is released when
/// this is dropped - explicitly, never by closing its descriptor alone ([`HeldLock`]) - and by the
/// OS when its process ends however it ends, so an interrupted holder leaves no stale lock.
#[derive(Debug)]
pub struct RebuildLock {
    /// The graph file the rebuild is of.
    path: String,
    /// The held lock on `<path>.lock`, released when this drops.
    _locked: HeldLock,
}

impl RebuildLock {
    /// The graph file this lock excludes other rebuilds of.
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// What [`Projector::forget_stale_copy`] found beside a graph file, and what it did with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleCopy {
    /// No pruned copy stood there.
    Absent,
    /// A stale copy stood there, and it is removed.
    Removed,
    /// A copy stood there while another held the rebuild lock - a rebuild, whose own copy it may
    /// be, or a `rigger reset`: kept.
    InUse,
}

/// What a [`Projector::rebuild`] that ran did (spec 101): what its run-closure prune removed from
/// the rebuilt graph - the counts `rigger reset --runs` reports for its own prune. What it passed
/// over is the file's own record, read by [`Projector::passed_over`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rebuilt {
    /// What the run-closure prune removed, however many passes it took to get there.
    pub pruned: PruneStats,
    /// Whether a reader still held the file's write-ahead log when the rebuild ended, so its
    /// truncation declined and the log keeps the frames the swap wrote until the last connection
    /// to the file closes.
    pub log_held: bool,
}

impl Projector {
    /// Take the rebuild lock of the graph file at `path` (spec 101), never waiting: the OS advisory
    /// lock on the zero-byte `<path>.lock` beside it, created if absent and never removed. Refused at
    /// once with the one text ([`REBUILD_IN_PROGRESS`]) while another holds it - a rebuild, whatever
    /// it is doing and whether or not it has written yet, or a `rigger reset` - touching nothing but
    /// the lock file the holder made; any other failure names the lock file.
    pub fn lock_rebuild(path: &str) -> Result<RebuildLock, Error> {
        take_rebuild_lock(path)?.ok_or_else(|| Error(REBUILD_IN_PROGRESS.to_string()))
    }

    /// Pay the rebuild this projector's graph file - the file it was opened on - owes (spec 101),
    /// and report whether there was one to pay - `None` when there was not, else what it did
    /// ([`Rebuilt`]): what its run-closure prune removed - owed because its caller found it so
    /// (`owed`: a cause the file records ([`Projector::owed_because`]), or the lost fold the
    /// seeding of the file's `caught_up` cursor found ([`super::catch_up::Seeding::Ran`])), or because the file
    /// itself records an older fold rule, read again here. A rebuild's own unfinished work is paid
    /// too, with no owed cause: the shadow a stopped rebuild left standing, whose swap it finishes
    /// before any tail, and the tail past the cursor a swap put in place. What the pay does with
    /// its shadow is one classification ([`shadow_pay`], which [`Projector::rebuild_starts_fresh`]
    /// answers): a standing shadow is resumed when it is resumable ([`shadow_resumable`]) and
    /// replaced by a fresh one otherwise, and with none standing a cause owed starts a fresh one, a
    /// swapped-in tail standing or not, while no cause starts none. The [`super::owed_mark`] an older
    /// binary's lost fold left, no cause, is dropped once the rebuilt file is in place. The live
    /// file is this projector's own: its connection, held under its mutex for the whole rebuild, is
    /// the one the swap copies into and the tail folds through, under this projector's project.
    ///
    /// The rebuild folds `source` - the log's live selection, whose cost is bounded by the live
    /// projection rather than the log's age. It folds into a fresh SHADOW file beside the graph file, in the batches `source` hands it,
    /// each folded in the bounded transactions `fold_source` cuts it into, each transaction
    /// committed with the last position it folded and the run attribution it gathered
    /// ([`REBUILD_STATE`]), and each batch reported to `progress`; the live file is only ever read
    /// meanwhile. The transaction that opens the shadow's rebuild state also creates its
    /// `caught_up` cursor at the shadow's rebuild cursor ([`create_cursor`], spec 124): zero in a
    /// fresh shadow, and where a resumed one stands when a binary from before the cursor left it
    /// without one. Once `source` is exhausted, a private copy of the shadow, pruned as `rigger
    /// reset --runs` prunes the live graph and stamped with the current [`PROJECTION_VERSION`]
    /// ([`prune_a_copy`]), is put in place of the live file's content in ONE step - one write
    /// transaction that copies it page for page, so a racing open sees the old file, which still
    /// owes the rebuild, or the rebuilt one, never half of either - and then removed; what that
    /// prune removed is reported, read from the rebuild state, where it was stamped on the copy
    /// with the prune. The copy is SQLite's online backup rather than a rename of the file: a
    /// process holding the live file open (an agent's MCP session, the dashboard) keeps a valid
    /// connection and reads the rebuilt file from its next query, where a file renamed over one it
    /// holds would leave it reading the old file through a write-ahead log the new one shares. The
    /// shadow itself stays unpruned, and stamped with the fold rule it is folded under
    /// ([`open_shadow`]), until the swap ends by removing it ([`remove_shadow`]).
    ///
    /// The shadow is never pruned, because the drop set is not monotone in the log: an id a closed
    /// run recorded moves from drop to keep when the active run records it again, and a prune
    /// cannot be undone. So the shadow stays a pure fold of the live selection. The rebuild runs
    /// only under `_held`, the graph file's rebuild lock ([`Projector::lock_rebuild`]), whose path
    /// it never reads - the shadow and the pruned copy sit beside the file this projector was
    /// opened on - and which its caller took before this opened or created anything and holds
    /// through the fold, the swap and the tail until the cursor is dropped: a second rebuild is refused at its lock, never
    /// interleaved, whatever phase this one is in, and only this one ever has the shadow open
    /// ([`open_shadow`]), so it ends it by closing and then removing it ([`remove_shadow`]). An
    /// interrupted rebuild leaves the live file untouched, or swapped whole, and no lock - the OS
    /// releases it with the process - and the next one resumes from the shadow's last committed
    /// transaction without refolding it and prunes a fresh copy from the whole run attribution the
    /// shadow gathered - the same graph and the same counts a cold rebuild reaches, however far the
    /// pass before it got. A shadow that is not resumable - folded under another fold rule, so it
    /// holds what that rule gave, or without the run attribution it gathered - is discarded and the
    /// log folded from its start ([`shadow_resumable`], [`open_shadow`]).
    ///
    /// An emit that found the old file owing appended without folding, and did so before the
    /// copy: so after it `source` is read once more from the cursor alone, into the live file and
    /// reported to `progress`, and only then is the cursor dropped - the per-position guard makes
    /// that tail meet an emit that folded its own event exactly once. A rebuild interrupted in that
    /// tail finishes exactly the tail on the next call, with no owed cause - the swapped-in file
    /// carries the `caught_up` cursor its shadow opened with, so its seeding reads nothing, and the
    /// seeding of one swapped in without that cursor reads no position past the swapped-in
    /// rebuild cursor, the tail's own debt rather than a lost fold ([`Projector::seed_cursor`]) -
    /// and reports the counts stamped with the swap. Only then is the rebuild state dropped, the
    /// cursor and the attribution together, in the one transaction that sets the `caught_up`
    /// cursor at the last position the rebuild folded, creating it on a file swapped in without
    /// one.
    pub fn rebuild(
        &self,
        _held: &RebuildLock,
        owed: bool,
        source: &mut RebuildSource,
        progress: &mut dyn FnMut(RebuildProgress),
    ) -> Result<Option<Rebuilt>, Error> {
        let (path, project, store) = (
            self.path.as_str(),
            self.project.as_str(),
            self.store.as_str(),
        );
        let mut live = self.conn.lock().unwrap();
        let live = &mut *live;
        let shadow_path = shadow_of(path);
        match shadow_pay(path, live, owed, store)? {
            ShadowPay::Skip => {
                if !rebuild_tail_owed(live)? {
                    return Ok(None);
                }
            }
            pay => {
                let mut shadow = open_shadow(&shadow_path, pay.starts_fresh())?;
                schema(&shadow, project)?;
                in_transaction(&mut shadow, |tx| {
                    tx.execute_batch(REBUILD_STATE).map_err(be)?;
                    create_cursor(tx, rebuild_cursor(tx)?, store)
                })
                .map_err(FrameError::unframed)?;
                fold_source(&mut shadow, project, source, progress, true)?;
                refuse_a_lossy_refold(&shadow, path, project, fold_rule(live)?)?;
                // The graph the live one would hold, never a larger one: the prune `rigger reset
                // --runs` applies, derived from what the fold gathered, on a copy of the shadow.
                let copy = pruned_copy(path);
                let pruned = prune_a_copy(&shadow, &copy, project)?;
                // Every page in one step: one write transaction on the live file.
                rusqlite::backup::Backup::new(&pruned, live)
                    .map_err(be)?
                    .run_to_completion(i32::MAX, std::time::Duration::from_millis(50), None)
                    .map_err(be)?;
                drop(pruned);
                remove_if_present(&copy)?;
                // Paid: the swapped-in file holds every event the source held, so the mark an older
                // binary's lost fold left is dropped. Dropped before the tail, so one an older
                // binary writes while the tail runs stands, for setup to remove.
                if let Some(mark) = &self.owed_mark {
                    remove_if_present(mark)?;
                }
                // The swap ends with its shadow: until it is gone a rerun resumes it, and from then
                // on only the tail is owed.
                remove_shadow(shadow, &shadow_path)?;
            }
        }
        fold_source(live, project, source, progress, false)?;
        let pruned = live
            .query_row(
                "SELECT pruned_nodes, reclaimed_edges FROM rebuild_cursor",
                [],
                |r| {
                    Ok(PruneStats {
                        nodes: r.get::<_, i64>(0)? as usize,
                        superseded_edges: r.get::<_, i64>(1)? as usize,
                    })
                },
            )
            .map_err(be)?;
        in_transaction(live, |tx| {
            let through = rebuild_cursor(tx)?;
            create_cursor(tx, through, store)?;
            set_cursor(tx, CAUGHT_UP, through)?;
            tx.execute_batch(DROP_REBUILD_STATE).map_err(be)
        })
        .map_err(FrameError::unframed)?;
        // The swap wrote every page through the write-ahead log, which a connection another
        // process holds keeps standing at that size: the rebuild ends by truncating it.
        let log_held = !truncate_log(live).map_err(be)?;
        Ok(Some(Rebuilt { pruned, log_held }))
    }

    /// Whether a rebuild of the graph file `held` names was left unfinished (spec 107): the file
    /// stands and has beside it a shadow a stopped rebuild left ([`shadow_stands`]), which the next
    /// [`Projector::rebuild`] resumes or, when it is not resumable, starts afresh, or holds the
    /// cursor whose tail it finishes. False when no graph file stands, whatever stands beside where
    /// it would be, and answered then, as over a standing shadow, without opening anything - so
    /// asking never makes a graph file. It takes the held rebuild lock, so no caller asks while a
    /// rebuild could be moving either sign. It writes no row, table or projection; a standing graph
    /// file with no shadow beside it is opened through the one opener [`Projector::rebuild`] opens
    /// it through, which checkpoints a write-ahead log a dead process left, as any open does.
    pub fn rebuild_unfinished(held: &RebuildLock) -> Result<bool, Error> {
        let path = held.path();
        if !Path::new(path).exists() {
            return Ok(false);
        }
        if shadow_stands(path) {
            return Ok(true);
        }
        rebuild_tail_owed(&open_connection(path).map_err(be)?)
    }

    /// Whether paying this file's rebuild ([`Projector::rebuild`], handed the same `owed`) starts
    /// a fresh shadow and folds the log from its start (spec 124): when no shadow stands, a cause
    /// is owed - `owed`, or one the file itself records ([`owed_by_file`]) - whether or not a
    /// swapped-in tail stands; when one stands, it is not resumable ([`shadow_resumable`]). False
    /// when the pay resumes a standing shadow, cause or not, finishes a tail no cause is owed
    /// beside, or owes nothing. The one answer the pay picks its shadow by ([`shadow_pay`]). It
    /// takes the held rebuild lock, so between this answer and the pay nothing moves the shadow,
    /// its fold rule or the tail, and no cause is added: the [`super::owed_mark`] an older binary's lost
    /// fold writes is none. It makes no shadow and folds nothing: a standing one is opened
    /// without being created and only read, which rolls back a journal a killed rebuild left hot,
    /// as any read of it does.
    pub fn rebuild_starts_fresh(&self, _held: &RebuildLock, owed: bool) -> Result<bool, Error> {
        let live = self.conn.lock().unwrap();
        Ok(shadow_pay(&self.path, &live, owed, &self.store)?.starts_fresh())
    }

    /// This projector, knowing its process holds `held`, the rebuild lock [`Projector::lock_rebuild`]
    /// answered, when that lock is of this projector's own file (spec 124, THE APPENDER) - the two
    /// paths naming one file once each is made absolute against the working directory, so a
    /// relative and an absolute spelling of it match; none, another file's, or a path that cannot
    /// be made absolute records nothing. An appender of a projector told so whose call meets the
    /// file's rebuild state answers the unfinished-rebuild text at once
    /// ([`Projector::fold_by_calls`]), since only that process's tail folds its event.
    pub fn with_rebuild_lock(mut self, held: Option<&RebuildLock>) -> Self {
        let absolute = |path: &str| std::path::absolute(path).ok();
        self.holds_rebuild_lock = held.is_some_and(|lock| {
            absolute(&lock.path).is_some_and(|locked| absolute(&self.path) == Some(locked))
        });
        self
    }

    /// Remove the stale pruned copy ([`pruned_copy`]) of the graph file at `path` that a rebuild's
    /// stopped swap left, and answer what it found ([`StaleCopy`]) - unless another holds the
    /// rebuild lock, a rebuild or a `rigger reset`, in which case the copy may be the one a live
    /// swap is using, so it is kept and that is answered. The lock ([`Projector::lock_rebuild`])
    /// is taken first, never waiting, and held while the copy is removed, so no copy a swap is
    /// using is ever removed under it; with no copy nothing is taken and nothing is made. The
    /// shadow is never read or removed here, since a rebuild resumes from it.
    pub fn forget_stale_copy(path: &str) -> Result<StaleCopy, Error> {
        let copy = pruned_copy(path);
        if !Path::new(&copy).exists() {
            return Ok(StaleCopy::Absent);
        }
        match take_rebuild_lock(path)? {
            Some(_held) => remove_if_present(&copy).map(|()| StaleCopy::Removed),
            None => Ok(StaleCopy::InUse),
        }
    }
}

/// Apply to the pruned copy behind `conn` the run-closure prune `rigger reset --runs` applies
/// (spec 21, spec 101): the drop set and the superseded-edge boundary derived, through the one
/// rule ([`rigger_domain::run::superseded_graph_nodes`], [`rigger_domain::run::superseded_edge_boundary`]),
/// from the WHOLE run attribution the shadow fold gathered ([`REBUILD_STATE`]), pruned through the
/// one prune body ([`prune_in`]) - so the rebuilt graph never resurrects a node a prune dropped.
/// The copy is always of an unpruned shadow, so this is the one prune of the whole live selection
/// however many passes the rebuild took, and what it removed is stamped, in its transaction, as
/// the counts the rebuild state records - the cold rebuild's counts, never a sum.
fn prune_run_closure(conn: &mut Connection, project: &str) -> Result<(), Error> {
    in_transaction(conn, |tx| -> Result<(), Error> {
        let gathered = tx
            .prepare(
                "SELECT position, type, data, meta, valid_from FROM rebuild_run_closure \
                 ORDER BY position",
            )
            .map_err(be)?
            .query_map([], |r| {
                let mut e = Event::new(&r.get::<_, String>(1)?, r.get(2)?);
                e.position = r.get::<_, i64>(0)? as Position;
                e.valid_from = from_nanos(r.get(4)?);
                Ok((e, r.get::<_, String>(3)?))
            })
            .map_err(be)?
            .map(|row| {
                let (mut e, meta) = row.map_err(be)?;
                e.meta = serde_json::from_str(&meta).map_err(be)?;
                Ok(e)
            })
            .collect::<Result<Vec<Event>, Error>>()?;
        let pruned = prune_in(
            tx,
            project,
            &rigger_domain::run::superseded_graph_nodes(&gathered),
            rigger_domain::run::superseded_edge_boundary(&gathered),
        )?;
        tx.execute(
            "UPDATE rebuild_cursor SET pruned_nodes = ?1, reclaimed_edges = ?2",
            params![pruned.nodes as i64, pruned.superseded_edges as i64],
        )
        .map_err(be)?;
        Ok(())
    })
    .map_err(FrameError::unframed)
}

/// The private copy a [`Projector::rebuild`] of the graph file at `path` prunes and swaps in: it
/// exists only between the start and the end of one swap, and one an interrupted swap left is
/// stale - removed by the next rebuild ([`prune_a_copy`]) and by `rigger reset`
/// ([`Projector::forget_stale_copy`]), never resumed or read.
pub fn pruned_copy(path: &str) -> String {
    format!("{path}.pruned")
}

/// The rebuild lock of the graph file at `path` ([`Projector::lock_rebuild`]), taken without
/// waiting: `None` while another holds it. The lock file `<path>.lock` is created if absent, never
/// truncated, and any failure to open or lock it is reported naming it ([`failed_at`]).
fn take_rebuild_lock(path: &str) -> Result<Option<RebuildLock>, Error> {
    let lock = format!("{path}.lock");
    let held = HeldLock::try_take(Path::new(&lock)).map_err(|e| Error(failed_at(&lock, e)))?;
    Ok(held.map(|locked| RebuildLock {
        path: path.to_string(),
        _locked: locked,
    }))
}

/// The shadow file a [`Projector::rebuild`] of the graph file at `path` folds into and resumes.
fn shadow_of(path: &str) -> String {
    format!("{path}.rebuild")
}

/// Whether the shadow of a rebuild of the graph file at `path` stands beside it ([`shadow_of`]):
/// read without opening it.
fn shadow_stands(path: &str) -> bool {
    Path::new(&shadow_of(path)).exists()
}

/// Whether the standing shadow behind `shadow` can be resumed by a rebuild folding the log whose
/// identity is `store`: it holds the run attribution the rebuild gathered, from which the prune is
/// derived whole, records the current fold rule ([`PROJECTION_VERSION`]), under which it was
/// folded, and was folded from that log - its `caught_up` cursor recorded beside it, or carrying
/// none, as a binary before the cursor left it, which the shadow open creates ([`create_cursor`]).
/// A shadow without that attribution - one whose rebuild state was never opened, or was torn, or
/// whose attribution an older binary gathered without saying whose each record is (spec 215) -
/// folded under another rule (a rule-1 binary recorded none), or whose cursor was recorded beside
/// another log or beside none ([`log_switched`], spec 124, A LOG SWITCHED UNDER A STANDING GRAPH)
/// is not.
fn shadow_resumable(shadow: &Connection, store: &str) -> Result<bool, Error> {
    Ok(has_column(shadow, "rebuild_run_closure", "meta")?
        && fold_rule(shadow)? == PROJECTION_VERSION
        && caught_up_beside(shadow)?
            .is_none_or(|(_, recorded)| !log_switched(recorded.as_deref(), store)))
}

/// What a [`Projector::rebuild`] of a graph file pays with its shadow (spec 124).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShadowPay {
    /// A fresh shadow, the log folded into it from its start.
    Fresh,
    /// The standing shadow, resumed from its last committed transaction.
    Resume,
    /// No shadow: the pay finishes a standing tail, or owes nothing.
    Skip,
}

impl ShadowPay {
    /// Whether this pay starts a fresh shadow and folds the log into it from its start.
    fn starts_fresh(self) -> bool {
        self == ShadowPay::Fresh
    }
}

/// What a rebuild of the graph file at `path`, live on `live`, owed by its caller when `owed` and
/// folding the log whose identity is `store`, pays with its shadow: a standing shadow
/// ([`shadow_stands`]) is resumed when it is resumable from that log ([`shadow_resumable`]) and
/// replaced by a fresh one otherwise; with none standing, a fresh one is started when a cause is
/// owed - `owed`, or the older fold rule the file records ([`owed_by_file`]) - whether or not a
/// swapped-in tail stands, and none otherwise. A standing shadow is opened without being created
/// and only read. The one classification [`Projector::rebuild`] pays by and
/// [`Projector::rebuild_starts_fresh`] answers.
fn shadow_pay(path: &str, live: &Connection, owed: bool, store: &str) -> Result<ShadowPay, Error> {
    if shadow_stands(path) {
        let shadow = Connection::open_with_flags(
            shadow_of(path),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map_err(be)?;
        return Ok(if shadow_resumable(&shadow, store)? {
            ShadowPay::Resume
        } else {
            ShadowPay::Fresh
        });
    }
    Ok(if owed || !owed_by_file(live)?.is_empty() {
        ShadowPay::Fresh
    } else {
        ShadowPay::Skip
    })
}

/// Derive the graph a rebuild swaps in from the shadow behind `shadow`, which stays unpruned: a
/// stale copy at `copy` is removed, the shadow is written to a fresh one there (`VACUUM INTO`),
/// that copy is pruned from the whole gathered attribution ([`prune_run_closure`]) and stamped
/// with the current [`PROJECTION_VERSION`], and the open copy is handed back for the swap. The
/// caller holds the rebuild lock throughout ([`RebuildLock`]), so no other rebuild, and no `rigger
/// reset`, meets the copy; the copy is opened without being created, so one removed under it is an
/// error, never an empty graph.
fn prune_a_copy(shadow: &Connection, copy: &str, project: &str) -> Result<Connection, Error> {
    remove_if_present(copy)?;
    shadow.execute("VACUUM INTO ?1", [copy]).map_err(be)?;
    let mut pruned = Connection::open_with_flags(copy, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(be)?;
    prune_run_closure(&mut pruned, project)?;
    pruned
        .pragma_update(None, "user_version", PROJECTION_VERSION)
        .map_err(be)?;
    Ok(pruned)
}

/// The fold rule that folds the records alone ([`PROJECTION_VERSION`] 7).
const RECORDS_ONLY_RULE: i64 = 7;

/// The older fold rules whose record fold is the records-only rule's: rule 5 is the last that
/// changed how a record folds (a lesson's or finding's `file` read as one more location), rule 6
/// changed only community memberships, which are not record facts, and rule 7 only the derived
/// types. A file one of them folded holds no record fact its migration's refold does not give, but
/// for the decision it folded of each receipt (rule 8), which the refold leaves out and the
/// comparison does not count ([`record_facts_lost`]), so any other
/// record fact it holds and the refold lacks is lost ([`refuse_a_lossy_refold`]); a file an
/// older rule folded holds record facts the records no longer fold to, and is not compared. Nor is
/// a file the records-only rule folded: its rebuild is the recovery that refolds the log it is
/// handed, a removed, shorter or other log among them, and the graph then holds what that log
/// holds.
const RECORD_FOLD_RULES: std::ops::Range<i64> = 5..RECORDS_ONLY_RULE;

/// The node kinds a record event folds, whose nodes, edges and assertions a migration to the
/// records-only rule keeps ([`refuse_a_lossy_refold`]).
const RECORD_KINDS: [&str; 3] = [KIND_DECISION, KIND_FINDING, KIND_LESSON];

/// Refuse the swap of the records-only refold the shadow behind `shadow` holds for `project` over
/// the graph file at `live_path`, which fold rule `old_rule` folded (addendum section 11, steps 3
/// and 4). No record of the refold may name a grouping id, which no fold holds any longer
/// ([`grouping_id_sql`]), whatever the old rule. When the old rule is one of
/// [`RECORD_FOLD_RULES`], which fold the records as this one does but for a receipt, every record
/// fact the old file holds that is none of a receipt the refold left out - each record node with its attrs, each live or retired edge from or onto one
/// (its endpoints, relation, validity and tier, endpoints compared by id, so a governed file the
/// old file held as a file is kept as the refold's bare artifact), each assertion the record
/// identity holds, and each alias - must be in the refold too. A grouping's memberships, and the
/// record identity's assertion of a grouping, are the grouping passes' rows rather than record
/// facts and are not compared. Anything missing, or any record naming a grouping, is an error printing each one,
/// returned before the swap, so the old file stands untouched and the shadow stays standing for a
/// rerun to compare and refuse again. Only the old file's columns are compared: a file an older
/// shape left may lack one.
fn refuse_a_lossy_refold(
    shadow: &Connection,
    live_path: &str,
    project: &str,
    old_rule: i64,
) -> Result<(), Error> {
    let lost = if RECORD_FOLD_RULES.contains(&old_rule) {
        shadow
            .execute("ATTACH DATABASE ?1 AS old", [live_path])
            .map_err(be)?;
        let lost = record_facts_lost(shadow, project);
        shadow.execute_batch("DETACH DATABASE old").map_err(be)?;
        lost?
    } else {
        Vec::new()
    };
    let groupings = labels(
        shadow,
        &format!(
            "SELECT 'edge ' || from_id || ' -' || rel || '-> ' || to_id FROM edges
              WHERE project = {p} AND from_id IN (SELECT id FROM nodes WHERE project = {p}
                                                   AND kind IN ({kinds}))
                AND {grouping}",
            p = sql_text(project),
            kinds = record_kinds_sql(),
            grouping = grouping_id_sql("to_id"),
        ),
    )?;
    if lost.is_empty() && groupings.is_empty() {
        return Ok(());
    }
    let mut refusal = vec![format!(
        "{live_path} was not swapped for its records-only refold and is kept as it stands:"
    )];
    for (heading, lines) in [
        (
            "record facts it holds that the records refold to without:",
            lost,
        ),
        (
            "records naming a grouping id, which no fold holds:",
            groupings,
        ),
    ] {
        if !lines.is_empty() {
            refusal.push(heading.to_string());
            refusal.extend(lines.into_iter().map(|line| format!("  {line}")));
        }
    }
    Err(Error(refusal.join("\n")))
}

/// One table [`record_facts_lost`] compares: its name, the columns that name a fact, the columns
/// compared beside them where the old file has them, the condition a record fact meets, and the
/// SQL that labels a fact.
type RecordTable<'a> = (&'a str, &'a [&'a str], &'a [&'a str], String, String);

/// Every record fact the file attached as `old` holds for `project` that the main file lacks
/// ([`refuse_a_lossy_refold`]), one line each: its record nodes, the edges from or onto them, the
/// record identity's assertions and the aliases, each compared on the columns the old file has
/// of those it names, and scoped to `project` in each file whose table carries one. The node and
/// the assertion of a receipt the main file's fold left out ([`REBUILD_STATE`]) are none.
fn record_facts_lost(conn: &Connection, project: &str) -> Result<Vec<String>, Error> {
    let p = sql_text(project);
    let kinds = record_kinds_sql();
    let no_receipt = |id: &str| format!("{id} NOT IN (SELECT id FROM main.rebuild_receipts)");
    let old_records = format!("SELECT id FROM old.nodes WHERE kind IN ({kinds})");
    let tables: [RecordTable; 4] = [
        (
            "nodes",
            &["id", "kind"],
            &["attrs"],
            format!("kind IN ({kinds}) AND {}", no_receipt("id")),
            "'node ' || id || ' (' || kind || ')'".to_string(),
        ),
        (
            "edges",
            &["from_id", "to_id", "rel"],
            &["valid_from", "valid_to", "tier"],
            format!(
                "(from_id IN ({old_records}) OR to_id IN ({old_records})) AND NOT {} AND NOT {}",
                grouping_id_sql("from_id"),
                grouping_id_sql("to_id")
            ),
            "'edge ' || from_id || ' -' || rel || '-> ' || to_id".to_string(),
        ),
        (
            "node_assertions",
            &["node_id", "kind"],
            &["attrs", "generation"],
            format!(
                "identity = '' AND NOT {} AND {}",
                grouping_id_sql("node_id"),
                no_receipt("node_id")
            ),
            "'assertion of ' || node_id || ' (' || kind || ')'".to_string(),
        ),
        (
            "aliases",
            &["alias", "canonical_id"],
            &[],
            "1".to_string(),
            "'alias ' || alias || ' -> ' || canonical_id".to_string(),
        ),
    ];
    let mut lost = Vec::new();
    for (table, named, compared, filter, label) in tables {
        let columns = columns_of(conn, "old", table)?;
        if !named.iter().all(|c| columns.contains(*c)) {
            continue;
        }
        let scoped = |schema: &str, keyed: bool| {
            let scope = if keyed {
                format!("project = {p} AND ")
            } else {
                String::new()
            };
            format!("SELECT {{compared}} FROM {schema}.{table} WHERE {scope}{filter}")
        };
        let (old, new) = (
            scoped("old", columns.contains("project")),
            scoped("main", columns_of(conn, "main", table)?.contains("project")),
        );
        let compared: Vec<&str> = named
            .iter()
            .chain(compared)
            .copied()
            .filter(|c| columns.contains(*c))
            .collect();
        let compared = compared.join(", ");
        lost.extend(labels(
            conn,
            &format!("SELECT {label} FROM ({old} EXCEPT {new})").replace("{compared}", &compared),
        )?);
    }
    Ok(lost)
}

/// The columns the file `conn` holds as `schema` gives `table`: none when it holds no such table.
fn columns_of(conn: &Connection, schema: &str, table: &str) -> Result<BTreeSet<String>, Error> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2)")
        .map_err(be)?;
    let names = stmt
        .query_map([table, schema], |r| r.get(0))
        .map_err(be)?
        .collect::<Result<_, _>>()
        .map_err(be);
    names
}

/// The distinct one-column text rows `sql` selects, sorted.
fn labels(conn: &Connection, sql: &str) -> Result<Vec<String>, Error> {
    let mut stmt = conn
        .prepare(&format!("SELECT DISTINCT * FROM ({sql}) ORDER BY 1"))
        .map_err(be)?;
    let rows = stmt
        .query_map([], |r| r.get(0))
        .map_err(be)?
        .collect::<Result<_, _>>()
        .map_err(be);
    rows
}

/// [`RECORD_KINDS`] as a SQL list of text literals.
fn record_kinds_sql() -> String {
    RECORD_KINDS.map(sql_text).join(", ")
}

/// The SQL term the id `column` holds passes when it names a grouping: a community or a concept,
/// each id beginning with its pass's prefix.
fn grouping_id_sql(column: &str) -> String {
    let prefixed = |prefix: &str| {
        format!(
            "substr({column}, 1, {}) = {}",
            prefix.len(),
            sql_text(prefix)
        )
    };
    format!(
        "({} OR {})",
        prefixed(rigger_domain::community::COMMUNITY_ID_PREFIX),
        prefixed(rigger_domain::concepts::CONCEPT_ID_PREFIX)
    )
}

/// `text` as a SQL text literal, each quote doubled.
fn sql_text(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Open the rebuild's shadow file at `path`, creating it when there is none, and start it afresh
/// when `fresh` says the pay starts a fresh shadow ([`shadow_pay`]). Only the holder of the rebuild
/// lock ([`RebuildLock`]) calls this, so the shadow it opens is its own: no other rebuild has it
/// open, waits on it or removes it, and none can take its name while this one holds it. A shadow is
/// resumed only together with the run attribution it gathered, and only under the fold rule it was
/// folded under ([`shadow_resumable`]): one without that attribution could derive the prune from
/// part of it alone, and one of another [`PROJECTION_VERSION`] holds what that rule folded, so a
/// fresh pay removes a standing one ([`remove_if_present`]) before it opens the shadow empty, to be
/// folded from the start - under the lock, like every other end of a shadow. Its caller's
/// classification read the standing shadow first, which rolls back a journal a killed rebuild left
/// hot, so the discarded one leaves none for the next shadow of its name to pair with. The shadow
/// handed back records the current rule.
fn open_shadow(path: &str, fresh: bool) -> Result<Connection, Error> {
    if fresh {
        remove_if_present(path)?;
    }
    let shadow = Connection::open(path).map_err(be)?;
    shadow
        .pragma_update(None, "user_version", PROJECTION_VERSION)
        .map_err(be)?;
    Ok(shadow)
}

/// End the shadow at `path` that `shadow` holds: the connection is closed first, its journal with
/// it, and only then is the file removed. The rebuild lock's holder is the shadow's sole owner, so
/// no other connection holds the file it removes, no foreign journal pairs with its name, and no
/// connection to a removed shadow is left while a newer shadow could take that name.
fn remove_shadow(shadow: Connection, path: &str) -> Result<(), Error> {
    drop(shadow);
    remove_if_present(path)
}

/// Fold what `source` hands after the cursor of `conn`'s [`REBUILD_STATE`], each batch in the
/// transactions [`fold_transactions`] cuts it into (spec 122, ONE BATCHING RULE) - each committed
/// with its last position as the cursor, so a writer meeting the pass waits at most one of them and
/// none spans two batches - reporting each batch to `progress` once its last transaction commits.
/// Each transaction is decided and folded by THE DECIDE STEP ([`decide_step`], spec 124), so a
/// position it passes over is recorded with its cause in the file's `passed_over` table; any
/// other failure propagates with its transaction rolled back, so nothing records the event folded
/// and the next rebuild resumes from the cursor - the last position the transaction before it
/// committed - and folds it. A rebuild pass meeting another writer's lock past the busy timeout
/// fails the same way, with the error's own text ([`FrameError::unframed`]).
///
/// A shadow fold (`gather_rebuild_state`) also keeps, in the same transaction, every event of the
/// [`rigger_domain::run::RUN_CLOSURE_TYPES`] it passes ([`REBUILD_STATE`]), whatever became
/// of its fold, so the run-closure prune is re-derived from the same ordered pass, and the id of
/// every receipt it passes.
fn fold_source(
    conn: &mut Connection,
    project: &str,
    source: &mut RebuildSource,
    progress: &mut dyn FnMut(RebuildProgress),
    gather_rebuild_state: bool,
) -> Result<(), Error> {
    let start = rebuild_cursor(conn)?;
    let mut folded = 0;
    source(start, &mut |events, head| {
        let mut through = start;
        for part in fold_transactions(events) {
            through = part.last().map_or(start, |e| e.position);
            decide_step(
                conn,
                project,
                part,
                through,
                &mut RebuildCursor,
                gather_rebuild_state,
            )
            .map_err(FrameError::unframed)?;
        }
        folded += events.len();
        progress(RebuildProgress {
            start,
            through,
            head,
            folded,
        });
        Ok(())
    })
}

/// The transactions a fold pass ([`fold_source`]) folds `events` in, in order: slices of at most
/// [`FOLD_BATCH`], each a slice of `events`, never empty.
fn fold_transactions(events: &[Event]) -> impl Iterator<Item = &[Event]> {
    events.chunks(FOLD_BATCH)
}

/// Whether the file behind `conn` holds a table named `table` with a column named `column`.
fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, Error> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        [table, column],
        |r| r.get(0),
    )
    .map_err(be)
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{
        a_standing_tail, applied, applied_through, carrying_an_owed_mark, connection_to,
        decision_at, decisions_through, event_at, folded_under_an_older_rule, live_governs, locked,
        owed_once_seeded_against, rejected_lesson_at, Stand,
    };
    use super::super::{has_table, owed_mark};
    use super::*;
    use crate::contextgraph::{
        KIND_ARTIFACT, META_ACTOR, REL_ABOUT, REL_GOVERNS, TIER_EXTRACTED, TYPE_DECISION_MADE,
        TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING, TYPE_UNIT_INTEGRATED,
    };
    use crate::eventstore::to_nanos;
    use crate::test_support::{apply_governs_at, dir_snapshot, RecordsRead};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    /// The `RunStarted` of run `run` at `position`.
    fn run_started_at(run: &str, position: u64) -> Event {
        event_at(
            rigger_domain::run::TYPE_RUN_STARTED,
            format!(r#"{{"run":"{run}","spec":"s.md"}}"#).as_bytes(),
            position,
        )
    }

    /// What the rebuild source of the tests that stop a rebuild in its tail answers there.
    const TAIL_INTERRUPTED: &str = "interrupted in its tail";

    /// What the rebuild source of the tests that stop a rebuild past its first batch answers there.
    const FIRST_BATCH_INTERRUPTED: &str = "interrupted after the first batch";

    /// A rebuild of the graph file at `path` from `log` in batches of `batch`, owed by its caller,
    /// once it takes the rebuild lock, recording where each read of the log started.
    fn rebuild_in_batches(
        path: &str,
        log: &[Event],
        batch: usize,
        reads_from: &mut Vec<u64>,
    ) -> Result<Option<Rebuilt>, Error> {
        Projector::open(path, "test")?.rebuild(
            &Projector::lock_rebuild(path)?,
            true,
            &mut |after, sink| {
                reads_from.push(after);
                stream_past(log, after, batch, sink)
            },
            &mut |_| {},
        )
    }

    /// THE REBUILD REPORTS A HELD LOG: a rebuild ends by truncating the write-ahead log its swap
    /// wrote, and reports the log held when a reader's snapshot declines that truncation, the
    /// swap's frames then standing in the log. Each row: whether a reader holds a snapshot of the
    /// file across the rebuild.
    #[test]
    fn a_rebuild_reports_its_log_held_while_a_reader_holds_a_snapshot() {
        let log = decisions_through(6);
        for held in [false, true] {
            let (_dir, path) = crate::test_support::temp_graph_db();
            let p = Projector::open(&path, "test").unwrap();
            p.conn.lock().unwrap().busy_timeout(Duration::ZERO).unwrap();
            let reader = connection_to(&path);
            if held {
                reader.execute_batch("BEGIN").unwrap();
                let _: i64 = reader
                    .query_row("SELECT count(*) FROM nodes", [], |r| r.get(0))
                    .unwrap();
            }
            let rebuilt = p
                .rebuild(
                    &Projector::lock_rebuild(&path).unwrap(),
                    true,
                    &mut |after, sink| stream_past(&log, after, 10, sink),
                    &mut |_| {},
                )
                .unwrap()
                .expect("an owed rebuild runs");
            let log_bytes = std::fs::metadata(format!("{path}-wal")).map_or(0, |m| m.len());
            assert_eq!(
                (rebuilt.log_held, log_bytes > 0),
                (held, held),
                "held {held}: the rebuild's report, and whether its log keeps the swap's frames"
            );
        }
    }

    /// A rebuild of the graph file at `path` from `log` in batches of two, owed by its caller,
    /// that fails at the second batch it is handed: its shadow is left holding the first.
    fn rebuild_interrupted_after_its_first_batch(
        path: &str,
        log: &[Event],
    ) -> Result<Option<Rebuilt>, Error> {
        let mut batches = 0;
        Projector::open(path, "test").unwrap().rebuild(
            &locked(path),
            true,
            &mut |after, sink| {
                stream_past(log, after, 2, &mut |events, head| {
                    batches += 1;
                    if batches > 1 {
                        return Err(Error(FIRST_BATCH_INTERRUPTED.to_string()));
                    }
                    sink(events, head)
                })
            },
            &mut |_| {},
        )
    }

    /// Of the events a rebuild folds from their own bytes, it passes over exactly those whose
    /// payload the fold rejects - of any type the fold reads a payload for - recording each in the
    /// `applied` ledger so the rebuilt file owes nothing for them, and its cause, the judge's text,
    /// in `passed_over`; every other such event folds.
    #[test]
    fn a_rebuild_passes_over_only_a_payload_the_fold_rejects_recording_its_cause() {
        let malformed = crate::test_support::POISON;
        let mistyped: &[u8] = br#"{"unit": 5}"#;
        let trailing: &[u8] = br#"{"id":"d-trailing","governs":["t.rs"]} x"#;
        let log = [
            decision_at("d1", "a.rs", 1),
            event_at(TYPE_DECISION_MADE, malformed, 2),
            event_at(TYPE_UNIT_INTEGRATED, mistyped, 3),
            event_at(TYPE_DECISION_MADE, trailing, 4),
            decision_at("d5", "b.rs", 5),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());

        let rebuilt = rebuild_in_batches(path, &log, 10, &mut Vec::new()).unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                rebuilt.map(|r| r.pruned),
                applied_through(&p, 5),
                crate::test_support::passed_over_rows(path),
                live_governs(&p)
                    .into_iter()
                    .map(|g| g.1)
                    .collect::<Vec<_>>(),
            ),
            (
                Some(PruneStats::default()),
                vec![true; 5],
                vec![
                    crate::test_support::rejected_row(&log[1]),
                    crate::test_support::rejected_row(&log[2]),
                    crate::test_support::rejected_row(&log[3]),
                ],
                vec!["a.rs".to_string(), "b.rs".to_string()]
            ),
            "the three rejected payloads (malformed, mistyped, trailing bytes) are passed over \
             with their causes, recorded as folded, and the rest fold"
        );
        drop(p);
        assert_eq!(
            (
                rebuild_in_batches(path, &[decision_at("d6", "c.rs", 6)], 10, &mut Vec::new())
                    .unwrap()
                    .map(|r| r.pruned),
                crate::test_support::passed_over_rows(path).len(),
            ),
            (Some(PruneStats::default()), 0),
            "a rebuild that rejects nothing passes nothing over"
        );
    }

    /// A rebuild leaves the graph file's write-ahead log empty: its swap writes every page through
    /// the log, and a connection another process holds open keeps the log file standing, so the
    /// rebuild ends by truncating it rather than leaving it at the size of the whole file.
    #[test]
    fn a_rebuild_leaves_the_graph_file_s_write_ahead_log_empty() {
        let log: Vec<Event> = (1..=200)
            .map(|at| {
                let data = format!(r#"{{"id":"f-{at}","summary":"s","file":"src/a{at}.rs"}}"#);
                event_at(TYPE_REVIEW_FINDING, data.as_bytes(), at)
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let held_open = connection_to(path);

        let rebuilt = rebuild_in_batches(path, &log, 50, &mut Vec::new()).unwrap();
        let wal = std::fs::metadata(format!("{path}-wal")).map_or(0, |m| m.len());
        assert_eq!(
            (rebuilt.is_some(), wal),
            (true, 0),
            "the rebuild ran and left its log empty while another connection holds the file open"
        );
        drop(held_open);
    }

    /// A rebuild folds every lesson and finding the log holds as a node, one naming no location
    /// among them - the emit guard refuses such a record at emit only - and a finding naming its
    /// file is reached from that file (op-105-every-finding-reaches-the-graph).
    #[test]
    fn a_rebuild_folds_a_location_free_record_as_a_node() {
        let log = [
            event_at(
                TYPE_REVIEW_FINDING,
                br#"{"id":"f-nowhere","summary":"s"}"#,
                1,
            ),
            event_at(
                TYPE_LESSON_LEARNED,
                br#"{"id":"l-nowhere","summary":"s","about":[]}"#,
                2,
            ),
            event_at(
                TYPE_REVIEW_FINDING,
                br#"{"id":"f-file","summary":"s","file":"src/a.rs","line":3}"#,
                3,
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());

        let rebuilt = rebuild_in_batches(path, &log, 10, &mut Vec::new()).unwrap();
        let p = Projector::open(path, "test").unwrap();
        let g = p.whole().unwrap();
        let mut nodes: Vec<(&str, &str)> = g
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.kind.as_str()))
            .collect();
        nodes.sort_unstable();
        let about: Vec<(&str, &str)> = g
            .edges
            .iter()
            .filter(|x| x.rel == REL_ABOUT)
            .map(|x| (x.from.as_str(), x.to.as_str()))
            .collect();
        assert_eq!(
            (
                rebuilt.map(|r| r.pruned),
                applied_through(&p, 3),
                crate::test_support::passed_over_rows(path),
                nodes,
                about,
            ),
            (
                Some(PruneStats::default()),
                vec![true; 3],
                vec![],
                vec![
                    ("f-file", KIND_FINDING),
                    ("f-nowhere", KIND_FINDING),
                    ("l-nowhere", KIND_LESSON),
                    ("src/a.rs", KIND_ARTIFACT),
                ],
                vec![("f-file", "src/a.rs")],
            ),
            "every record folds as a node, none passed over, and the file a finding names is ABOUT it"
        );
    }

    /// What a rebuild passed over is recorded by its fold of the shadow and by its tail into the
    /// live file alike: two rejected payloads the log held when it started, carried by the swap,
    /// and one it gained meanwhile, each with its cause.
    #[test]
    fn a_rebuild_records_what_its_fold_and_its_tail_each_passed_over() {
        let before = [
            event_at(TYPE_DECISION_MADE, crate::test_support::POISON, 1),
            decision_at("d2", "a.rs", 2),
            rejected_lesson_at(3),
        ];
        let gained = [event_at(TYPE_REVIEW_FINDING, b"7", 4)];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let mut reads = 0;
        let rebuilt = Projector::open(path, "test")
            .unwrap()
            .rebuild(
                &locked(path),
                true,
                &mut |after, sink| {
                    reads += 1;
                    let log: &[Event] = if reads == 1 { &before } else { &gained };
                    stream_past(log, after, 10, sink)
                },
                &mut |_| {},
            )
            .unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                rebuilt.map(|r| r.pruned),
                applied_through(&p, 4),
                crate::test_support::passed_over_rows(path),
            ),
            (
                Some(PruneStats::default()),
                vec![true; 4],
                vec![
                    crate::test_support::rejected_row(&before[0]),
                    crate::test_support::rejected_row(&before[2]),
                    crate::test_support::rejected_row(&gained[0])
                ],
            ),
            "two passed over by the fold and one by the tail, each recorded as folded"
        );
    }

    /// A rebuild that meets a storage error folding an event whose payload the fold reads is not a
    /// rejection: the error propagates, nothing marks the event folded, the live file is untouched,
    /// and the next rebuild resumes from the last committed batch and folds it.
    #[test]
    fn a_storage_error_in_a_rebuild_propagates_and_the_next_rebuild_resumes_and_folds_it() {
        let log = [
            decision_at("d1", "a.rs", 1),
            decision_at(crate::test_support::D_BOOM, "b.rs", 2),
            decision_at("d3", "c.rs", 3),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let shadow = shadow_of(path);
        drop(Projector::open(&shadow, "test").unwrap());
        // The shadow a rebuild opened its rebuild state in and folded nothing into yet, which the
        // next rebuild resumes, with a storage error waiting at d-boom's node.
        Connection::open(&shadow)
            .unwrap()
            .execute_batch(REBUILD_STATE)
            .unwrap();
        crate::test_support::the_disk_gives_out_at_d_boom(Path::new(&shadow));

        let mut reads_from = Vec::new();
        let failed = rebuild_in_batches(path, &log, 1, &mut reads_from);
        assert_eq!(
            (
                failed.map_err(|e| e.to_string()),
                applied(&Projector::open(path, "test").unwrap(), 1),
            ),
            (
                Err(crate::test_support::graph_error(
                    crate::test_support::DISK_GAVE_OUT
                )),
                false
            ),
            "the storage error propagates and the live file is untouched"
        );
        crate::test_support::the_disk_recovers(Path::new(&shadow));
        let rebuilt = rebuild_in_batches(path, &log, 1, &mut reads_from).unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                rebuilt,
                reads_from,
                live_governs(&p)
                    .into_iter()
                    .map(|g| g.1)
                    .collect::<Vec<_>>(),
            ),
            (
                Some(Rebuilt::default()),
                vec![0, 1, 3],
                vec!["b.rs".to_string(), "a.rs".to_string(), "c.rs".to_string()]
            ),
            "the next rebuild resumes past the committed batch and folds the event the error lost \
             (the governing edges listed by decision id: d-boom, d1, d3)"
        );
    }

    /// THE REBUILD (spec 124): the rebuild's shadow open creates `caught_up` at the shadow's
    /// rebuild cursor - zero in a fresh shadow, the cursor a resumed one stands at when an older
    /// binary left it without one - and the drop that finishes the rebuild sets it to the final
    /// rebuild cursor.
    #[test]
    fn the_rebuild_seeds_caught_up_at_its_shadow_open_and_sets_it_at_its_drop() {
        let log = decisions_through(6);
        let (_dir, path) = crate::test_support::temp_graph_db();
        let shadow = shadow_of(&path);
        drop(Projector::open(&path, "test").unwrap());
        let first = rebuild_interrupted_after_its_first_batch(&path, &log).map_err(|e| e.0);
        let fresh = crate::test_support::caught_up_at(Path::new(&shadow));
        crate::test_support::drop_the_cursor(Path::new(&shadow));
        let resumed = rebuild_interrupted_after_its_first_batch(&path, &log).map_err(|e| e.0);
        let older = crate::test_support::caught_up_at(Path::new(&shadow));
        let finished = rebuild_in_batches(&path, &log, 2, &mut Vec::new()).unwrap();
        assert_eq!(
            (
                first,
                fresh,
                resumed,
                older,
                finished.is_some(),
                Path::new(&shadow).exists(),
                crate::test_support::caught_up_at(Path::new(&path)),
                rebuild_state(&path),
            ),
            (
                Err(FIRST_BATCH_INTERRUPTED.to_string()),
                Some(0),
                Err(FIRST_BATCH_INTERRUPTED.to_string()),
                Some(2),
                true,
                false,
                Some(6),
                (false, false),
            ),
            "the shadow open seeds caught_up at its rebuild cursor, the drop at the final one"
        );
    }

    /// A cold rebuild yields the graph `rigger reset --runs` leaves, never a larger one: at its swap
    /// it applies the run-closure prune to a copy of the shadow, deriving the drop set and the edge
    /// boundary from the run attribution it gathered in the same ordered pass - a closed run's and
    /// a pre-boundary decision or finding is dropped, a lesson and an id the active run reuses are
    /// kept, and of two clones' runs interleaved on one log (spec 215) each clone's newest keeps
    /// what it recorded - and a rebuild interrupted after its first batch resumes to the very same
    /// graph.
    #[test]
    fn a_rebuild_applies_the_run_closure_prune_before_its_swap_even_when_resumed() {
        use crate::test_support::of_run;
        use rigger_domain::run::{superseded_edge_boundary, superseded_graph_nodes};
        let one_after_another = vec![
            decision_at("d-pre", "p.rs", 1),
            run_started_at("r1", 2),
            decision_at("d-dead", "a.rs", 3),
            event_at(
                TYPE_REVIEW_FINDING,
                br#"{"id":"f-dead","about":["a.rs"]}"#,
                4,
            ),
            decision_at("shared", "s.rs", 5),
            event_at(TYPE_LESSON_LEARNED, br#"{"id":"l1","about":["a.rs"]}"#, 6),
            run_started_at("r2", 7),
            decision_at("d-live", "b.rs", 8),
            decision_at("shared", "s.rs", 9),
        ];
        let interleaved = vec![
            of_run(run_started_at("a-1", 1), "a-1", "/a"),
            of_run(run_started_at("b-1", 2), "b-1", "/b"),
            of_run(decision_at("d-a1", "a.rs", 3), "a-1", "/a"),
            of_run(decision_at("d-b1", "b.rs", 4), "b-1", "/b"),
            of_run(run_started_at("a-2", 5), "a-2", "/a"),
            of_run(decision_at("d-b1-later", "b.rs", 6), "b-1", "/b"),
            of_run(decision_at("d-a1-later", "a.rs", 7), "a-1", "/a"),
            of_run(decision_at("d-a2", "a.rs", 8), "a-2", "/a"),
        ];
        for (log, left) in [
            (one_after_another, ["d-live", "l1", "shared"]),
            (interleaved, ["d-a2", "d-b1", "d-b1-later"]),
        ] {
            let live = Projector::open(":memory:", "test").unwrap();
            crate::test_support::folds(&live, &log);
            live.prune(
                &superseded_graph_nodes(&log),
                superseded_edge_boundary(&log),
            )
            .unwrap();
            let expected = crate::test_support::owned_ids(&left);
            assert_eq!(provenance(&live), expected, "what reset --runs leaves");

            let dir = tempfile::tempdir().unwrap();
            let whole = dir.path().join("whole.db");
            let whole = whole.to_str().unwrap();
            drop(Projector::open(whole, "test").unwrap());
            rebuild_in_batches(whole, &log, 2, &mut Vec::new()).unwrap();

            let resumed = dir.path().join("resumed.db");
            let resumed = resumed.to_str().unwrap();
            drop(Projector::open(resumed, "test").unwrap());
            let interrupted = Projector::open(resumed, "test").unwrap().rebuild(
                &locked(resumed),
                true,
                &mut |after, sink| {
                    let first = stream_past(&log, after, 2, sink);
                    first.and(Err(Error(FIRST_BATCH_INTERRUPTED.to_string())))
                },
                &mut |_| {},
            );
            assert!(interrupted.is_err(), "the first rebuild is interrupted");
            rebuild_in_batches(resumed, &log, 2, &mut Vec::new()).unwrap();

            assert_eq!(
                (
                    provenance(&Projector::open(whole, "test").unwrap()),
                    provenance(&Projector::open(resumed, "test").unwrap()),
                    crate::test_support::whole_json(&Projector::open(whole, "test").unwrap()),
                ),
                (
                    expected.clone(),
                    expected,
                    crate::test_support::whole_json(&live),
                ),
                "the rebuilt graph, whole or resumed, holds what reset --runs leaves, node and edge"
            );
        }
    }

    /// The decision, finding and lesson node ids `p` holds, sorted.
    fn provenance(p: &Projector) -> Vec<String> {
        let mut ids: Vec<String> = p
            .whole()
            .unwrap()
            .nodes
            .into_iter()
            .filter(|n| [KIND_DECISION, KIND_FINDING, KIND_LESSON].contains(&n.kind.as_str()))
            .map(|n| n.id)
            .collect();
        ids.sort();
        ids
    }

    /// The graph `rigger reset --runs` leaves over `log`, every node and edge as JSON: the whole
    /// log folded, then pruned by the drop set and the edge boundary the one rule derives from it.
    fn reset_runs_leaves(log: &[Event]) -> String {
        use rigger_domain::run::{superseded_edge_boundary, superseded_graph_nodes};
        let live = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds(&live, log);
        live.prune(&superseded_graph_nodes(log), superseded_edge_boundary(log))
            .unwrap();
        crate::test_support::whole_json(&live)
    }

    /// Tear the rebuild state of the shadow file at `shadow`: drop the run attribution its rebuild
    /// gathered, leaving its cursor.
    fn drop_the_gathered_attribution(shadow: &str) {
        Connection::open(shadow)
            .unwrap()
            .execute_batch("DROP TABLE rebuild_run_closure;")
            .unwrap();
    }

    /// Whether the graph file at `path` holds the rebuild's cursor and the run attribution the
    /// rebuild gathered.
    fn rebuild_state(path: &str) -> (bool, bool) {
        let conn = Connection::open(path).unwrap();
        (
            has_table(&conn, "rebuild_cursor").unwrap(),
            has_table(&conn, "rebuild_run_closure").unwrap(),
        )
    }

    /// A rebuild whose swap stops after it put the pruned copy in place - the owed mark it must
    /// drop is a directory it cannot remove - leaves its shadow unpruned, holding its cursor and the
    /// run attribution it gathered, and no copy behind. When the log gains a window meanwhile, the
    /// rebuild that reruns as `rigger setup` reruns it - whose seeding reads nothing and owes no
    /// lost fold, the copy the swap put in place carrying `caught_up` beside its rebuild state -
    /// still resumes that shadow, because its swap never
    /// finished, without refolding a committed batch - it reads only the window's positions - and
    /// prunes a fresh copy of it from the whole gathered attribution: a closed run's decision the
    /// active run records again governs both files, as its two recordings say; a decision the
    /// active run records is kept; a run started meanwhile closes the run that was active. Each is the graph a cold rebuild of the whole log yields and the
    /// graph `rigger reset --runs` leaves over it, reporting the cold rebuild's counts, and the
    /// finished rebuild drops its state with its cursor.
    #[test]
    fn a_rebuild_interrupted_in_its_swap_resumes_its_unpruned_shadow_to_the_cold_graph() {
        use rigger_domain::run::{superseded_edge_boundary, superseded_graph_nodes};
        let log = [
            run_started_at("r1", 1),
            decision_at("d-dead", "a.rs", 2),
            run_started_at("r2", 3),
            decision_at("d-live", "b.rs", 4),
        ];
        let windows = [
            (
                vec![decision_at("d-dead", "c.rs", 5)],
                vec!["d-dead", "d-live"],
                vec![4, 5],
            ),
            (
                vec![decision_at("d-window", "c.rs", 5)],
                vec!["d-live", "d-window"],
                vec![4, 5],
            ),
            (
                vec![run_started_at("r3", 5), decision_at("d-r3", "c.rs", 6)],
                vec!["d-r3"],
                vec![4, 6],
            ),
        ];
        for (window, kept, reads) in windows {
            let dir = tempfile::tempdir().unwrap();
            let fresh = |name: &str| {
                let path = dir.path().join(name).to_str().unwrap().to_string();
                drop(Projector::open(&path, "test").unwrap());
                path
            };
            let path = fresh("graph.db");
            let stopped = rebuild_stopped_in_its_swap(&path, &log);
            let through_the_swap = (
                rebuild_state(&shadow_of(&path)),
                rebuild_state(&path),
                Path::new(&pruned_copy(&path)).exists(),
            );

            let whole: Vec<Event> = log.iter().cloned().chain(window.iter().cloned()).collect();
            let mut reads_from = Vec::new();
            let mut read = Vec::new();
            let owed = owed_once_seeded_against(&Projector::open(&path, "test").unwrap(), &whole);
            let resumed = Projector::open(&path, "test")
                .unwrap()
                .rebuild(
                    &locked(&path),
                    crate::test_support::setup_owes(&owed),
                    &mut |after, sink| {
                        reads_from.push(after);
                        stream_past(&whole, after, 10, &mut |events, head| {
                            read.extend(crate::test_support::positions_of(events));
                            sink(events, head)
                        })
                    },
                    &mut |_| {},
                )
                .unwrap();
            let p = Projector::open(&path, "test").unwrap();
            let cold = fresh("cold.db");
            let cold_report = rebuild_in_batches(&cold, &whole, 10, &mut Vec::new()).unwrap();
            let reset_runs = {
                let folded = Projector::open(":memory:", "test").unwrap();
                crate::test_support::folds(&folded, &whole);
                folded
                    .prune(
                        &superseded_graph_nodes(&whole),
                        superseded_edge_boundary(&whole),
                    )
                    .unwrap()
            };
            assert_eq!(
                (
                    stopped,
                    through_the_swap,
                    owed,
                    reads_from,
                    read,
                    provenance(&p),
                    rebuild_state(&path),
                    crate::test_support::whole_json(&p),
                    crate::test_support::whole_json(&p),
                    resumed,
                    resumed.map(|r| r.pruned),
                ),
                (
                    refused_at_its_owed_mark(&path),
                    ((true, true), (true, true), false),
                    crate::test_support::NOTHING_OWED_ONCE_SEEDED,
                    reads,
                    crate::test_support::positions_of(&window),
                    crate::test_support::owned_ids(&kept),
                    (false, false),
                    serde_json::to_string(
                        &Projector::open(&cold, "test").unwrap().whole().unwrap()
                    )
                    .unwrap(),
                    reset_runs_leaves(&whole),
                    cold_report,
                    Some(reset_runs),
                ),
                "the rerun resumes the unpruned shadow, reads only the window, and prunes a copy \
                 to the cold rebuild's graph and counts, the graph reset --runs leaves"
            );
        }
        let d_dead_governs = |log: &[Event]| -> Vec<String> {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph.db");
            let path = path.to_str().unwrap();
            drop(Projector::open(path, "test").unwrap());
            rebuild_in_batches(path, log, 10, &mut Vec::new()).unwrap();
            live_governs(&Projector::open(path, "test").unwrap())
                .into_iter()
                .filter(|g| g.0 == "d-dead")
                .map(|g| g.1)
                .collect()
        };
        let reused: Vec<Event> = log
            .iter()
            .cloned()
            .chain([decision_at("d-dead", "c.rs", 5)])
            .collect();
        assert_eq!(
            d_dead_governs(&reused),
            vec!["a.rs".to_string(), "c.rs".to_string()],
            "the id the active run records again governs what both of its recordings govern"
        );
    }

    /// A rebuild of the graph file at `path` from `log` whose swap stops once its pruned copy is in
    /// place - the owed mark it must then drop is a directory it cannot remove - and what it
    /// answered.
    fn rebuild_stopped_in_its_swap(path: &str, log: &[Event]) -> Result<Option<Rebuilt>, String> {
        let mark = owed_mark(path).unwrap();
        std::fs::create_dir(&mark).unwrap();
        let stopped = rebuild_in_batches(path, log, 10, &mut Vec::new()).map_err(|e| e.to_string());
        std::fs::remove_dir(&mark).unwrap();
        stopped
    }

    /// What [`rebuild_stopped_in_its_swap`] answers for the graph file at `path`: the refusal to
    /// remove the owed mark that stands as a directory.
    fn refused_at_its_owed_mark(path: &str) -> Result<Option<Rebuilt>, String> {
        Err(crate::test_support::directory_refusal(
            owed_mark(path).unwrap().display(),
        ))
    }

    /// A stale copy an interrupted swap left - a file that is not even a graph - is never read: the
    /// next rebuild removes it before it derives its own, reaches the graph a rebuild without it
    /// reaches, and leaves no copy behind.
    #[test]
    fn a_stale_pruned_copy_is_removed_by_the_next_rebuild_and_never_read() {
        let log = [
            run_started_at("r1", 1),
            decision_at("d-dead", "a.rs", 2),
            run_started_at("r2", 3),
            decision_at("d-live", "b.rs", 4),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let copy = pruned_copy(path);
        std::fs::write(&copy, b"left by a swap that stopped").unwrap();

        let rebuilt = rebuild_in_batches(path, &log, 10, &mut Vec::new());
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                rebuilt.map_err(|e| e.to_string()),
                Path::new(&copy).exists(),
                crate::test_support::whole_json(&p),
            ),
            (
                Ok(Some(Rebuilt {
                    pruned: PruneStats {
                        nodes: 1,
                        superseded_edges: 0
                    },
                    log_held: false,
                })),
                false,
                reset_runs_leaves(&log),
            ),
            "the stale copy is removed, never read, and the rebuild reaches the graph reset --runs \
             leaves"
        );
    }

    /// A rebuild interrupted in its tail leaves the live file owing only that tail: the file it
    /// swapped in carries the `caught_up` its shadow opened with beside its rebuild state, so the
    /// seeding `rigger setup` runs reads nothing and a position past the swapped-in cursor is the
    /// tail's debt, never a lost fold - setup finishes exactly the tail, reading only its
    /// positions, reports the counts stamped with the swap and sets the cursor at the tail's last
    /// position. On a file an older binary swapped in, carrying no `caught_up`, a tail position
    /// older than the catch-up horizon the ledger misses below one an emit folded past the tail is
    /// still the tail's debt, and the swapped-in cursor's own position missing from the ledger,
    /// older than the horizon, is a lost fold.
    #[test]
    fn a_rebuild_interrupted_in_its_tail_is_finished_by_setup_reading_only_the_tail() {
        let log = [
            run_started_at("r1", 1),
            decision_at("d-dead", "a.rs", 2),
            run_started_at("r2", 3),
            decision_at("d-live", "b.rs", 4),
        ];
        let tail = [
            decision_at("d-tail", "c.rs", 5),
            decision_at("d-more", "d.rs", 6),
        ];
        let whole: Vec<Event> = log.iter().cloned().chain(tail.iter().cloned()).collect();
        // A rebuild of a fresh graph file whose swap takes `log` and whose tail is interrupted:
        // the file it leaves.
        let stopped_in_its_tail = |dir: &tempfile::TempDir| {
            let path = dir.path().join("graph.db").to_str().unwrap().to_string();
            drop(Projector::open(&path, "test").unwrap());
            let mut reads = 0;
            let stopped = Projector::open(&path, "test")
                .unwrap()
                .rebuild(
                    &locked(&path),
                    true,
                    &mut |after, sink| {
                        reads += 1;
                        match reads {
                            1 => stream_past(&log, after, 10, sink),
                            _ => Err(Error(TAIL_INTERRUPTED.to_string())),
                        }
                    },
                    &mut |_| {},
                )
                .map_err(|e| e.to_string());
            (path, stopped)
        };
        let dir = tempfile::tempdir().unwrap();
        let (path, stopped) = stopped_in_its_tail(&dir);
        let path = path.as_str();
        let swapped_in = crate::test_support::caught_up_at(Path::new(path));
        let owed_tail_only =
            owed_once_seeded_against(&Projector::open(path, "test").unwrap(), &whole);

        let mut read = Vec::new();
        let owed = crate::test_support::setup_owes(&owed_tail_only);
        let finished = Projector::open(path, "test")
            .unwrap()
            .rebuild(
                &locked(path),
                owed,
                &mut |after, sink| {
                    stream_past(&whole, after, 10, &mut |events, head| {
                        read.extend(crate::test_support::positions_of(events));
                        sink(events, head)
                    })
                },
                &mut |_| {},
            )
            .unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                stopped,
                swapped_in,
                owed_tail_only,
                read,
                finished,
                owed_once_seeded_against(&p, &whole),
                crate::test_support::caught_up_at(Path::new(path)),
                rebuild_state(path),
            ),
            (
                Err(crate::test_support::graph_error(TAIL_INTERRUPTED)),
                Some(0),
                crate::test_support::NOTHING_OWED_ONCE_SEEDED,
                vec![5, 6],
                Some(Rebuilt {
                    pruned: PruneStats {
                        nodes: 1,
                        superseded_edges: 0
                    },
                    log_held: false,
                }),
                crate::test_support::NOTHING_OWED_ONCE_SEEDED,
                Some(6),
                (false, false),
            ),
            "the tail is the swap's debt, setup folds exactly it, reports the swap's prune and \
             sets the cursor at the tail's last position"
        );

        let dir = tempfile::tempdir().unwrap();
        let (path, _) = stopped_in_its_tail(&dir);
        crate::test_support::drop_the_cursor(Path::new(&path));
        let p = Projector::open(&path, "test").unwrap();
        crate::test_support::folds(&p, &whole[5..]);
        let backdated = crate::test_support::backdated(&whole);
        let owed_below_a_later_fold = owed_once_seeded_against(&p, &backdated);
        p.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM applied WHERE position = 4", [])
            .unwrap();
        assert_eq!(
            (
                owed_below_a_later_fold,
                owed_once_seeded_against(&p, &backdated)
            ),
            (
                crate::test_support::NOTHING_OWED_ONCE_SEEDED,
                crate::test_support::LOST_FOLD_ONCE_SEEDED
            ),
            "an old tail position missing below a later fold is the tail's debt, and the swapped-in \
             cursor's own position missing from the ledger is a lost fold"
        );
    }

    /// A shadow holding a rebuild's cursor without the run attribution it gathered cannot
    /// re-derive the prune from the whole of it, so it is never resumed: the rebuild discards it
    /// and folds the log again from its start, to the graph `rigger reset --runs` leaves.
    #[test]
    fn a_shadow_holding_its_cursor_without_its_gathered_attribution_is_rebuilt_from_the_start() {
        let log = [
            run_started_at("r1", 1),
            decision_at("d-dead", "a.rs", 2),
            run_started_at("r2", 3),
            decision_at("d-live", "b.rs", 4),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let interrupted = rebuild_interrupted_after_its_first_batch(path, &log);
        let shadow = shadow_of(path);
        drop_the_gathered_attribution(&shadow);
        // While another holds the rebuild, the torn shadow is refused to a rebuild, which reads no
        // log and leaves it byte for byte; its holder discards it.
        let torn = std::fs::read(&shadow).unwrap();
        let holder = locked(path);
        let mut refused_reads = Vec::new();
        let refused =
            rebuild_in_batches(path, &log, 2, &mut refused_reads).map_err(|e| e.to_string());
        let untouched = std::fs::read(&shadow).unwrap() == torn;
        drop(holder);

        let mut reads_from = Vec::new();
        rebuild_in_batches(path, &log, 2, &mut reads_from).unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (refused, refused_reads, untouched),
            (
                Err(crate::test_support::graph_error(REBUILD_IN_PROGRESS)),
                Vec::<u64>::new(),
                true
            ),
            "a torn shadow another holds the rebuild for is refused and left as it stands"
        );
        assert_eq!(
            (
                interrupted.map_err(|e| e.to_string()),
                reads_from,
                provenance(&p),
                crate::test_support::whole_json(&p),
            ),
            (
                Err(crate::test_support::graph_error(FIRST_BATCH_INTERRUPTED)),
                vec![0, 4],
                vec!["d-live".to_string()],
                reset_runs_leaves(&log),
            ),
            "the shadow without its attribution is folded again from the start and pruned by the \
             whole log's attribution"
        );
    }

    /// A rebuild reports the prune it made - the dead-run nodes and superseded edges the one prune
    /// body removed from its pruned copy, the counts `rigger reset --runs` reports over the whole
    /// log's graph - and a rebuild resumed past that prune reports the very same counts, never
    /// zero: one whose swap stopped, and one interrupted in its tail. One resumed over a window the
    /// log gained reports the one prune of the whole log, the cold rebuild's counts.
    #[test]
    fn a_rebuild_reports_its_prune_and_a_rebuild_resumed_past_it_reports_the_same_counts() {
        use rigger_domain::run::{superseded_edge_boundary, superseded_graph_nodes};
        let at = |mut e: Event, secs: u64| {
            e.valid_from = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            e
        };
        let decision = |id: &str, file: &str, supersedes: &str, position: u64| {
            let payload = serde_json::json!({
                "id": id, "summary": "x", "governs": [file], "supersedes": supersedes
            });
            at(
                event_at(
                    TYPE_DECISION_MADE,
                    &serde_json::to_vec(&payload).unwrap(),
                    position,
                ),
                position,
            )
        };
        let log = [
            at(run_started_at("r1", 1), 1),
            decision("shared", "f.rs", "", 2),
            decision("d-sup", "f.rs", "shared", 3),
            at(
                event_at(
                    TYPE_REVIEW_FINDING,
                    br#"{"id":"f-dead","about":["f.rs"]}"#,
                    4,
                ),
                4,
            ),
            at(run_started_at("r2", 5), 5),
            decision("shared", "g.rs", "", 6),
        ];
        let reset_runs = {
            let live = Projector::open(":memory:", "test").unwrap();
            crate::test_support::folds(&live, &log);
            live.prune(
                &superseded_graph_nodes(&log),
                superseded_edge_boundary(&log),
            )
            .unwrap()
        };
        let pruned = PruneStats {
            nodes: 2,
            superseded_edges: 1,
        };
        let report = Some(Rebuilt {
            pruned,
            log_held: false,
        });
        let dir = tempfile::tempdir().unwrap();
        let fresh = |name: &str| {
            let path = dir.path().join(name).to_str().unwrap().to_string();
            drop(Projector::open(&path, "test").unwrap());
            path
        };

        let whole = fresh("whole.db");
        let rebuilt = rebuild_in_batches(&whole, &log, 10, &mut Vec::new()).unwrap();

        let stopped = fresh("stopped.db");
        let swap_stopped = rebuild_stopped_in_its_swap(&stopped, &log);
        let resumed_past_the_swap =
            rebuild_in_batches(&stopped, &log, 10, &mut Vec::new()).unwrap();

        // A run started while the swap stood stopped closes the run that was active: the rerun
        // reports its one prune of the whole log, the cold rebuild's counts - `shared` dropped with
        // the retired edge it owns, which no prune reclaimed first - never the sum of two prunes.
        let window: Vec<Event> = log
            .iter()
            .cloned()
            .chain([at(run_started_at("r3", 7), 7)])
            .collect();
        let windowed = fresh("windowed.db");
        let window_stopped = rebuild_stopped_in_its_swap(&windowed, &log);
        let resumed_over_the_window =
            rebuild_in_batches(&windowed, &window, 10, &mut Vec::new()).unwrap();
        let cold_over_the_window =
            rebuild_in_batches(&fresh("cold.db"), &window, 10, &mut Vec::new()).unwrap();

        let tail = fresh("tail.db");
        let mut reads = 0;
        let tail_stopped = Projector::open(&tail, "test")
            .unwrap()
            .rebuild(
                &locked(&tail),
                true,
                &mut |after, sink| {
                    reads += 1;
                    if reads == 2 {
                        return Err(Error(TAIL_INTERRUPTED.to_string()));
                    }
                    stream_past(&log, after, 10, sink)
                },
                &mut |_| {},
            )
            .map_err(|e| e.to_string());
        let resumed_in_the_tail = Projector::open(&tail, "test")
            .unwrap()
            .rebuild(
                &locked(&tail),
                false,
                &mut |after, sink| stream_past(&log, after, 10, sink),
                &mut |_| {},
            )
            .unwrap();

        assert_eq!(
            (
                reset_runs,
                rebuilt,
                swap_stopped,
                resumed_past_the_swap,
                tail_stopped,
                resumed_in_the_tail,
                window_stopped,
                resumed_over_the_window,
                cold_over_the_window,
            ),
            (
                pruned,
                report,
                refused_at_its_owed_mark(&stopped),
                report,
                Err(crate::test_support::graph_error(TAIL_INTERRUPTED)),
                report,
                refused_at_its_owed_mark(&windowed),
                Some(Rebuilt {
                    pruned: PruneStats {
                        nodes: 3,
                        superseded_edges: 0
                    },
                    log_held: false,
                }),
                Some(Rebuilt {
                    pruned: PruneStats {
                        nodes: 3,
                        superseded_edges: 0
                    },
                    log_held: false,
                }),
            ),
            "the rebuild reports what reset --runs prunes, a rebuild resumed past its swap or in its \
             tail reports the same, and one resumed over a window reports the cold rebuild's one \
             prune"
        );
    }

    /// A log that never started a run has no closed run, so nothing in it is dead: its rebuild
    /// prunes nothing and says so, keeping every decision, finding and lesson node and every edge
    /// its fold holds.
    #[test]
    fn a_rebuild_of_a_log_without_a_run_boundary_prunes_nothing() {
        let log = [
            decision_at("d1", "a.rs", 1),
            event_at(TYPE_REVIEW_FINDING, br#"{"id":"f1","about":["a.rs"]}"#, 2),
            event_at(TYPE_LESSON_LEARNED, br#"{"id":"l1","about":["a.rs"]}"#, 3),
            decision_at("d4", "b.rs", 4),
        ];
        let folded = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds(&folded, &log);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());

        let rebuilt = rebuild_in_batches(path, &log, 10, &mut Vec::new()).unwrap();
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                rebuilt,
                provenance(&p),
                crate::test_support::whole_json(&p),
            ),
            (
                Some(Rebuilt::default()),
                vec![
                    "d1".to_string(),
                    "d4".to_string(),
                    "f1".to_string(),
                    "l1".to_string()
                ],
                crate::test_support::whole_json(&folded),
            ),
            "nothing is dead before a run starts: the rebuild prunes nothing and keeps the fold whole"
        );
    }

    /// Addendum section 11, steps 3 and 4, by the fold rule the old file records: a migration to
    /// the records-only rule refuses a record fact it would lose only from a rule whose record
    /// fold is that rule's, while a rebuild at that rule refolds whatever log it is handed, and
    /// every refold refuses a record naming a grouping id. Each row: the old file's rule and
    /// whether a record fact the log lacks refuses the swap.
    #[test]
    fn a_migration_to_the_records_only_rule_compares_records_from_the_rules_folding_them_alike() {
        let cases: [(i64, bool); 8] = [
            (0, false),
            (1, false),
            (2, false),
            (3, false),
            (4, false),
            (5, true),
            (6, true),
            (7, false),
        ];
        // Whether a rebuild from `log` of a file holding `folded`, recorded at `rule`, is refused
        // naming `named`.
        let refused = |rule: i64, folded: &[Event], log: &[Event], named: &str| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph.db");
            let path = path.to_str().unwrap();
            crate::test_support::folds(&Projector::open(path, "test").unwrap(), folded);
            crate::test_support::stamp_user_version(Path::new(path), rule);
            match rebuild_in_batches(path, log, 2, &mut Vec::new()) {
                Ok(_) => false,
                Err(e) if e.0.contains(named) => true,
                Err(e) => panic!(
                    "rule {rule}: a refusal naming {named} or none, not: {}",
                    e.0
                ),
            }
        };
        let kept = decision_at("d-keep", "a.rs", 1);
        let got: Vec<(i64, bool, bool)> = cases
            .iter()
            .map(|&(rule, _)| {
                let lost = refused(
                    rule,
                    &[decision_at("d-gone", "a.rs", 1)],
                    std::slice::from_ref(&kept),
                    "node d-gone (decision)",
                );
                let grouping = refused(
                    rule,
                    std::slice::from_ref(&kept),
                    &[kept.clone(), decision_at("d-group", "community/1/0", 2)],
                    "edge d-group -GOVERNS-> community/1/0",
                );
                (rule, lost, grouping)
            })
            .collect();
        assert_eq!(
            got,
            cases
                .map(|(rule, compared)| (rule, compared, true))
                .to_vec(),
            "(the old file's rule, a lost record fact refused, a record naming a grouping refused)"
        );
    }

    /// A stale pruned copy is forgotten - removed, answering that it was - whenever no one holds
    /// the rebuild lock, whatever stands beside it; while another holds the lock the copy may be
    /// a rebuild's own and is kept, answering so; with no copy nothing is removed and no lock file
    /// is made. The shadow beside it is never removed or rewritten here.
    #[test]
    fn a_stale_pruned_copy_is_forgotten_unless_a_rebuild_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let copy = dir.path().join("graph.db.pruned");
        let shadow = dir.path().join("graph.db.rebuild");
        let stale = || std::fs::write(&copy, b"left by a swap that stopped").unwrap();
        let forgotten = || (Projector::forget_stale_copy(path).unwrap(), copy.exists());

        let nothing = (forgotten(), dir.path().join("graph.db.lock").exists());
        stale();
        let alone = forgotten();
        stale();
        let rebuilding = locked(path);
        let held = forgotten();
        std::fs::write(&shadow, b"the shadow the rebuild folds").unwrap();
        let held_through_its_fold = forgotten();
        drop(rebuilding);
        let released = forgotten();
        assert_eq!(
            (
                nothing,
                alone,
                held,
                held_through_its_fold,
                released,
                std::fs::read(&shadow).unwrap()
            ),
            (
                ((StaleCopy::Absent, false), false),
                (StaleCopy::Removed, false),
                (StaleCopy::InUse, true),
                (StaleCopy::InUse, true),
                (StaleCopy::Removed, false),
                b"the shadow the rebuild folds".to_vec()
            ),
            "a copy stood beside a free lock is removed, one beside a held lock is kept, \
             and the shadow stays as it was"
        );
    }

    /// A rebuild is left unfinished over a graph file that stands with the shadow a rebuild resumes
    /// beside it, or that holds the cursor whose tail a rebuild finishes - and over no other: not
    /// one that stands with neither, nor once the cursor is dropped, and never where no graph file
    /// stands, shadow or not, which is answered without making one. The shadow is never opened: it
    /// is not a database here, and stands byte for byte.
    #[test]
    fn a_rebuild_is_unfinished_over_a_standing_shadow_or_a_held_cursor_and_never_without_a_graph_file(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let shadow = dir.path().join("graph.db.rebuild");
        let left = b"left by a rebuild that stopped";
        let held = locked(path);
        let lock_only = dir_snapshot(dir.path(), "");
        // What is answered, and what stands beside the lock once it is.
        let unfinished = || {
            (
                Projector::rebuild_unfinished(&held).map_err(|e| e.to_string()),
                dir_snapshot(dir.path(), ""),
            )
        };

        let no_graph_file = unfinished();
        std::fs::write(&shadow, left).unwrap();
        let a_shadow_beside_no_graph_file = unfinished();
        std::fs::remove_file(&shadow).unwrap();
        drop(Projector::open(path, "test").unwrap());
        let neither = unfinished().0;
        std::fs::write(&shadow, left).unwrap();
        let a_standing_shadow = (unfinished().0, std::fs::read(&shadow).unwrap());
        std::fs::remove_file(&shadow).unwrap();
        let graph = Connection::open(path).unwrap();
        graph.execute_batch(REBUILD_STATE).unwrap();
        let the_cursor = unfinished().0;
        graph.execute_batch(DROP_REBUILD_STATE).unwrap();
        let the_cursor_dropped = unfinished().0;
        assert_eq!(
            (
                no_graph_file,
                a_shadow_beside_no_graph_file,
                neither,
                a_standing_shadow,
                the_cursor,
                the_cursor_dropped
            ),
            (
                (Ok(false), lock_only.clone()),
                (
                    Ok(false),
                    vec![
                        ("graph.db.lock".to_string(), Some(vec![])),
                        ("graph.db.rebuild".to_string(), Some(left.to_vec())),
                    ]
                ),
                Ok(false),
                (Ok(true), left.to_vec()),
                Ok(true),
                Ok(false)
            ),
            "only a graph file that stands beside a shadow, or holds the cursor, has a rebuild \
             left unfinished, and asking makes no graph file; beside the lock alone stood \
             {lock_only:?}"
        );
    }

    /// Whether paying a graph file's rebuild starts a fresh shadow (spec 124) is answered by what
    /// stands. With no shadow, a cause owed - the caller's, or the file's own older fold rule over
    /// what it folded - starts one, a swapped-in tail standing or not, and no cause starts none:
    /// the owed mark an older binary's lost fold left beside the file is none. A standing shadow is
    /// resumed, cause or not, when it holds the run attribution it gathered under the current fold
    /// rule from the log the rebuild folds - its cursor recorded beside that log, or carrying no
    /// cursor, as a binary before the cursor left it - and replaced otherwise: one folded under an
    /// older or a newer rule, one without that attribution or whose attribution does not say whose
    /// each record is, one whose rebuild state was never opened, or one whose cursor was recorded beside another log or beside none (spec 124, A LOG
    /// SWITCHED UNDER A STANDING GRAPH). Asking makes no shadow and leaves a standing one byte for
    /// byte.
    #[test]
    fn a_rebuild_starts_a_fresh_shadow_for_a_cause_beside_none_or_a_shadow_it_cannot_resume() {
        // A rebuild of the graph file at `path` stopped past its first batch: the resumable
        // shadow it leaves.
        fn a_resumable_shadow(path: &str) {
            rebuild_interrupted_after_its_first_batch(path, &decisions_through(4)).unwrap_err();
        }
        // That shadow as a binary folding under the fold rule `rule` leaves it.
        fn a_shadow_folded_under(path: &str, rule: i64) {
            a_resumable_shadow(path);
            crate::test_support::stamp_user_version(Path::new(&shadow_of(path)), rule)
        }
        // The graph file at `path` with nothing standing beside it.
        fn nothing_stands(_: &str) {}
        // Each case: what stands, the `owed` it is asked with, and whether the pay starts fresh.
        let cases: [(&str, Stand, bool, bool); 16] = [
            ("nothing owed", nothing_stands, false, false),
            ("a cause the caller owes", nothing_stands, true, true),
            (
                "an older fold rule the file records",
                folded_under_an_older_rule,
                false,
                true,
            ),
            (
                "an owed mark the file carries, which is no cause",
                carrying_an_owed_mark,
                false,
                false,
            ),
            (
                "a tail no cause is owed beside",
                a_standing_tail,
                false,
                false,
            ),
            (
                "a tail beside a cause the caller owes",
                a_standing_tail,
                true,
                true,
            ),
            ("a resumable shadow", a_resumable_shadow, false, false),
            (
                "a resumable shadow beside a cause the caller owes",
                a_resumable_shadow,
                true,
                false,
            ),
            (
                "a shadow an older-rule binary left",
                |path| a_shadow_folded_under(path, PROJECTION_VERSION - 1),
                false,
                true,
            ),
            (
                "a shadow a newer-rule binary left",
                |path| a_shadow_folded_under(path, PROJECTION_VERSION + 1),
                false,
                true,
            ),
            (
                "a shadow carrying no cursor, as a binary before the cursor left it",
                |path| {
                    a_resumable_shadow(path);
                    crate::test_support::drop_the_cursor(Path::new(&shadow_of(path)))
                },
                false,
                false,
            ),
            (
                "a shadow whose cursor was recorded beside another log",
                |path| {
                    a_resumable_shadow(path);
                    crate::test_support::record_the_cursor_beside(
                        Path::new(&shadow_of(path)),
                        "local:/elsewhere/.rigger/events.db",
                    )
                },
                false,
                true,
            ),
            (
                "a shadow whose cursor was recorded beside no log",
                |path| {
                    a_resumable_shadow(path);
                    crate::test_support::drop_the_cursor_s_log(Path::new(&shadow_of(path)))
                },
                false,
                true,
            ),
            (
                "a shadow without the run attribution it gathered",
                |path| {
                    a_resumable_shadow(path);
                    drop_the_gathered_attribution(&shadow_of(path))
                },
                false,
                true,
            ),
            (
                "a shadow whose run attribution an older binary gathered, saying whose no record is",
                |path| {
                    a_resumable_shadow(path);
                    connection_to(&shadow_of(path))
                        .execute_batch("ALTER TABLE rebuild_run_closure DROP COLUMN meta")
                        .unwrap()
                },
                false,
                true,
            ),
            (
                "a shadow whose rebuild state was never opened",
                |path| schema(&Connection::open(shadow_of(path)).unwrap(), "test").unwrap(),
                false,
                true,
            ),
        ];
        for (case, stand, owed, fresh) in cases {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("graph.db");
            let path = path.to_str().unwrap();
            drop(Projector::open(path, "test").unwrap());
            stand(path);
            let shadow = || dir_snapshot(dir.path(), &shadow_of("graph.db"));
            let standing = shadow();
            let starts_fresh = Projector::open(path, "test")
                .unwrap()
                .rebuild_starts_fresh(&locked(path), owed)
                .map_err(|e| e.to_string());
            assert_eq!(
                (starts_fresh, shadow()),
                (Ok(fresh), standing),
                "{case}: the pay's fresh-shadow answer, and the shadow left as it stood"
            );
        }
    }

    /// The rebuild lock of a graph file is the OS lock on the zero-byte `<path>.lock` beside it,
    /// made by the first lock that needs it: while one holder has it a second is refused at once
    /// with the one text, finding and leaving only that lock file; once the holder drops it the
    /// next takes it, and the lock file stands - no holder removes it.
    #[test]
    fn the_rebuild_lock_is_refused_to_a_second_holder_with_the_one_text_and_free_once_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let beside = || dir_snapshot(dir.path(), "");
        let found = beside();
        let held = Projector::lock_rebuild(path).unwrap();
        let taken = beside();
        let second = Projector::lock_rebuild(path)
            .map(drop)
            .map_err(|e| e.to_string());
        let refused = beside();
        drop(held);
        let next = Projector::lock_rebuild(path)
            .map(drop)
            .map_err(|e| e.to_string());
        let lock_file = vec![("graph.db.lock".to_string(), Some(vec![]))];
        assert_eq!(
            (found, taken, second, refused, next, beside()),
            (
                vec![],
                lock_file.clone(),
                Err(crate::test_support::graph_error(REBUILD_IN_PROGRESS)),
                lock_file.clone(),
                Ok(()),
                lock_file,
            ),
            "the second holder is refused with the one text and leaves only the lock file, which \
             is free once dropped and stands"
        );
    }

    /// A dropped rebuild lock is free even while another descriptor still shares its lock file's
    /// open description - the copy a child process forked by any thread of this process holds
    /// until it execs, modelled here by a dup of the holder's descriptor: the next lock is taken,
    /// never refused as if a rebuild were still in progress.
    #[test]
    fn a_dropped_rebuild_lock_is_free_while_a_dup_of_its_descriptor_stays_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let held = Projector::lock_rebuild(path).unwrap();
        let forked_copy = held._locked.file().try_clone().unwrap();
        drop(held);
        let next = Projector::lock_rebuild(path)
            .map(drop)
            .map_err(|e| e.to_string());
        drop(forked_copy);
        assert_eq!(
            next,
            Ok(()),
            "the dropped lock is released, whatever other descriptor shares its description"
        );
    }

    /// A rebuild lock file that cannot be opened - a directory stands at its path - fails the lock
    /// naming it, and fails forgetting a stale copy the same way, which then keeps the copy.
    #[test]
    fn a_rebuild_lock_file_that_cannot_be_opened_fails_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let lock = dir.path().join("graph.db.lock");
        let copy = dir.path().join("graph.db.pruned");
        std::fs::create_dir(&lock).unwrap();
        std::fs::write(&copy, b"left by a swap that stopped").unwrap();
        let named = crate::test_support::directory_refusal(lock.display());
        assert_eq!(
            (
                Projector::lock_rebuild(path)
                    .map(drop)
                    .map_err(|e| e.to_string()),
                Projector::forget_stale_copy(path).map_err(|e| e.to_string()),
                copy.exists()
            ),
            (Err(named.clone()), Err(named), true),
            "the lock file that cannot be opened is named, and the copy is kept"
        );
    }

    /// A rebuild lock another process holds refuses this one with the one text while that process
    /// lives - it holds the lock file open - and is free the moment the process is gone, however it
    /// ended: the OS releases it, so no stale lock outlives a rebuild's process.
    #[test]
    fn a_rebuild_lock_whose_holder_process_is_gone_is_free() {
        use crate::test_support::{cleanup, files_open_by, lock_holder};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("graph.db");
        let path = path.to_str().unwrap();
        let lock = PathBuf::from(format!("{path}.lock"));
        let mut holder = lock_holder(&lock);
        let pid = holder.id();
        let taken = || {
            Projector::lock_rebuild(path)
                .map(drop)
                .map_err(|e| e.to_string())
        };
        let while_it_lives = (files_open_by(pid, &lock), taken());
        cleanup(&mut holder);
        let once_it_is_gone = (files_open_by(pid, &lock), taken());
        assert_eq!(
            (while_it_lives, once_it_is_gone),
            (
                (
                    1,
                    Err(crate::test_support::graph_error(REBUILD_IN_PROGRESS))
                ),
                (0, Ok(()))
            ),
            "the lock is refused while its holder process lives and free once it is gone"
        );
    }

    /// A rebuild started while another holds the rebuild is refused at once with the one text,
    /// whatever the holder is doing - it has taken the lock and written nothing, it folds its
    /// shadow, or its swap has ended and it folds its tail: the refused rebuild reads no log and
    /// leaves every file beside `graph.db`, and `graph.db` itself, exactly as it found them - no
    /// shadow where there was none, no copy, no mark. The holder goes on to the end: `graph.db` is
    /// its graph, the one `rigger reset --runs` leaves, with no rebuild state, shadow or copy.
    #[test]
    fn a_rebuild_started_while_another_holds_the_rebuild_is_refused_and_touches_nothing() {
        let log = [
            run_started_at("r1", 1),
            decision_at("d-dead", "a.rs", 2),
            run_started_at("r2", 3),
            decision_at("d-live", "b.rs", 4),
        ];
        let log = &log;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let shadow = shadow_of(path);
        let files = || dir_snapshot(dir.path(), "");
        // A second rebuild, started now: what it answered, what it read of the log, whether the
        // holder's shadow stood, and whether every file stands exactly as it did.
        let second = || {
            let found = files();
            let mut reads = Vec::new();
            let refused = rebuild_in_batches(path, log, 10, &mut reads).map_err(|e| e.to_string());
            (
                refused,
                reads,
                Path::new(&shadow).exists(),
                files() == found,
            )
        };
        let refused = |shadow_stands| {
            (
                Err(crate::test_support::graph_error(REBUILD_IN_PROGRESS)),
                Vec::<u64>::new(),
                shadow_stands,
                true,
            )
        };

        let held = locked(path);
        let before_its_first_write = second();
        let mut while_it_rebuilds = Vec::new();
        let first = Projector::open(held.path(), "test")
            .unwrap()
            .rebuild(
                &held,
                true,
                &mut |after, sink| {
                    stream_past(log, after, 10, sink)?;
                    while_it_rebuilds.push(second());
                    Ok(())
                },
                &mut |_| {},
            )
            .map_err(|e| e.to_string());
        drop(held);
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (
                before_its_first_write,
                while_it_rebuilds,
                first,
                crate::test_support::whole_json(&p),
                rebuild_state(path),
                Path::new(&shadow).exists(),
                Path::new(&pruned_copy(path)).exists(),
            ),
            (
                refused(false),
                vec![refused(true), refused(false)],
                Ok(Some(Rebuilt {
                    pruned: PruneStats {
                        nodes: 1,
                        superseded_edges: 0
                    },
                    log_held: false,
                })),
                reset_runs_leaves(log),
                (false, false),
                false,
                false,
            ),
            "a second rebuild is refused with the one text in every phase and touches nothing, and \
             graph.db is the first's, with no rebuild state, shadow or copy"
        );
    }

    /// A pruned copy that cannot be removed - a directory stands at its path - is never taken for
    /// gone: with no shadow beside it, forgetting it fails with the directory's own error and the
    /// copy stands, and a rebuild over it fails with that same error rather than deriving its
    /// graph through it.
    #[test]
    fn a_pruned_copy_that_cannot_be_removed_fails_its_forgetting_and_a_rebuild_over_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        drop(Projector::open(path, "test").unwrap());
        let copy = dir.path().join("graph.db.pruned");
        std::fs::create_dir(&copy).unwrap();

        let forgotten = Projector::forget_stale_copy(path).map_err(|e| e.to_string());
        let stands = copy.is_dir();
        let rebuilt =
            rebuild_in_batches(path, &[decision_at("d1", "a.rs", 1)], 10, &mut Vec::new())
                .map_err(|e| e.to_string());
        assert_eq!(
            (forgotten, stands, rebuilt, copy.is_dir()),
            (
                Err(crate::test_support::directory_refusal(copy.display())),
                true,
                Err(crate::test_support::directory_refusal(copy.display())),
                true
            ),
            "forgetting the copy and a rebuild over it both fail naming the directory, which stands"
        );
    }

    /// Forgetting a stale copy never reads the shadow beside it: beside a shadow that is not a
    /// database, the copy beside a free lock is removed, and the shadow stands byte for
    /// byte.
    #[test]
    fn forgetting_a_stale_copy_never_reads_the_shadow_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let copy = dir.path().join("graph.db.pruned");
        let shadow = dir.path().join("graph.db.rebuild");
        std::fs::write(&copy, b"left by a swap that stopped").unwrap();
        std::fs::write(&shadow, b"a shadow that is not a database").unwrap();

        assert_eq!(
            (
                Projector::forget_stale_copy(path).map_err(|e| e.to_string()),
                copy.exists(),
                std::fs::read(&shadow).unwrap()
            ),
            (
                Ok(StaleCopy::Removed),
                false,
                b"a shadow that is not a database".to_vec()
            ),
            "the copy is removed and the shadow is never read"
        );
    }

    #[test]
    fn a_rebuild_collapses_existing_duplicate_live_edges_to_one_per_relationship() {
        // Spec 40 criterion 3 (rebuild-dedup / projection idempotency). The graph is a rebuildable
        // projection of the log (spec 29a), so the operational cleanup for the measured 39,340
        // duplicate live edges is a fresh graph REBUILD. This proves it: a log that under the OLD
        // bare `INSERT ... valid_to = NULL` accreted K identical live edges per relationship, folded
        // from scratch into a FRESH projection with the upsert-live `add_edge`, yields exactly ONE
        // live edge per `(from, rel, to, tier)` - with distinct relationships each surviving as
        // their own single live edge. This owns the rebuild-dedup; it leans on (but does not own)
        // the upsert-live fold arm (criterion 1) or the live-only scoping (criterion 2).

        // The canonical log the rebuild re-folds: decision d1 --GOVERNS--> src/f.rs re-asserted 45
        // times (the measured worst case - one fold per re-assertion), interleaved with two
        // DISTINCT relationships (a different decision, a different file) that must each survive the
        // rebuild as their own single live edge. GOVERNS is the surviving content edge the dedup is
        // demonstrated over after the spec 43 de-noise dropped the old TOUCHES machinery vehicle.
        let fold_log = |p: &Projector| {
            for pos in 1..=45u64 {
                apply_governs_at(p, pos, "d1", "src/f.rs", 100 * pos);
            }
            apply_governs_at(p, 46, "d2", "src/f.rs", 5000);
            apply_governs_at(p, 47, "d1", "src/g.rs", 6000);
        };

        // PREMISE - reproduce the dirty on-disk graph the OLD bare-insert left behind. Each of the
        // 45 folds ran exactly this `INSERT ... valid_to = NULL`, so the pre-rebuild graph.db
        // carried 45 live rows for the ONE relationship (identical from/rel/to/tier; only
        // source/valid_from differ). Seed that state directly so the rebuild has a real duplicate
        // pile to collapse, not a hypothetical one.
        let dirty = Projector::open(":memory:", "test").unwrap();
        {
            let conn = dirty.conn.lock().unwrap();
            for pos in 1..=45i64 {
                conn.execute(
                    "INSERT INTO edges (from_id, to_id, rel, valid_from, valid_to, source, project, tier)
                     VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7)",
                    params![
                        "d1",
                        "src/f.rs",
                        REL_GOVERNS,
                        to_nanos(UNIX_EPOCH + std::time::Duration::from_secs((100 * pos) as u64)),
                        pos,
                        "test",
                        TIER_EXTRACTED
                    ],
                )
                .unwrap();
            }
        }
        assert_eq!(
            live_governs(&dirty).len(),
            45,
            "premise: the old bare-insert fold left K=45 identical live rows for one relationship - the duplicates a rebuild must collapse"
        );

        // REBUILD - discard the dirty graph and fold the SAME log from scratch into a FRESH, EMPTY
        // projection. Every relationship collapses to exactly ONE live edge: the 45-fold d1
        // ->src/f.rs to a single row (source = latest position 45, valid_from = earliest), and the
        // two DISTINCT relationships each to their own single live edge.
        let rebuilt = Projector::open(":memory:", "test").unwrap();
        fold_log(&rebuilt);

        let f = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(100));
        let g = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(6000));
        let b = to_nanos(UNIX_EPOCH + std::time::Duration::from_secs(5000));
        let want = vec![
            // d1->src/f.rs: 45 duplicate live edges collapsed to ONE (source=45, valid_from=earliest).
            ("d1".to_string(), "src/f.rs".to_string(), 45, f),
            // a different FILE is a distinct relationship, its own single live edge.
            ("d1".to_string(), "src/g.rs".to_string(), 47, g),
            // a different DECISION is a distinct relationship, its own single live edge.
            ("d2".to_string(), "src/f.rs".to_string(), 46, b),
        ];
        assert_eq!(
            live_governs(&rebuilt),
            want,
            "a rebuild collapses the 45 duplicate live edges to exactly ONE per (from, rel, to, tier); distinct relationships each survive as their own single live edge"
        );

        // REBUILDABLE - a rebuild is a pure, reproducible function of the log: folding the SAME log
        // into ANOTHER fresh, empty projection re-derives the identical single-edge-per-key set.
        let rebuilt_again = Projector::open(":memory:", "test").unwrap();
        fold_log(&rebuilt_again);
        assert_eq!(
            live_governs(&rebuilt_again),
            want,
            "rebuilding the same log from scratch re-derives the identical deduped live edges"
        );
    }

    #[test]
    fn rebuilding_from_a_two_project_log_re_derives_two_correctly_scoped_subgraphs() {
        // Spec 28, criterion 4 (rebuild-under-scope). The graph is a REBUILDABLE projection of
        // the event log (addendum section 2.1), never hand-maintained state. Rebuilding it FROM
        // SCRATCH out of a single log that carries TWO projects' events re-derives two correctly-
        // scoped subgraphs - each project sees ONLY its own nodes - with NO MANUAL BACKFILL. The
        // project tag is re-DERIVED on every fold from the SAME injected identity that scopes the
        // streams, never stored as a mutable side fact a rebuild would drop. This owns rebuild-
        // under-scope; it leans on (but does not own) the write tag (criterion 1) and the read
        // filter (criterion 2).
        //
        // The shared global log interleaves both projects at DISTINCT positions (the `Namespaced`
        // decorator scopes each project's streams over one global log). A from-scratch rebuild
        // replays that whole log, routing each event to a Projector scoped to its OWNING project
        // against the SAME graph.db - exactly what re-deriving a shared-backend graph from
        // position 0 does after the graph.db is discarded. No prune / migrate / UPDATE is ever
        // called: the scope is a pure product of folding, which is what "no manual backfill"
        // means for a rebuild.

        // One canonical two-project log. Each entry is (owning project, event): the shape a
        // shared-backend replay sees - one global stream, every event attributable to its project
        // by its `Namespaced` prefix, at a DISTINCT global position. The seed ids "d1" and
        // "shared.rs" live in BOTH projects, so a rebuild that lost scope would MERGE them; a
        // correct rebuild keeps them apart.
        let two_project_log = || -> Vec<(&'static str, Event)> {
            let ev = |pos: u64, id: &str, summary: &str, actor: &str| -> Event {
                let payload = serde_json::json!({
                    "id": id, "summary": summary, "governs": ["shared.rs"], "supersedes": "",
                });
                let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
                e.position = pos;
                e.meta.insert(META_ACTOR.to_string(), actor.to_string());
                e
            };
            vec![
                ("alpha", ev(1, "d1", "alpha-d1", "agent-alpha")),
                ("beta", ev(2, "d1", "beta-d1", "agent-beta")),
                ("alpha", ev(3, "only-alpha", "x", "agent-alpha")),
                ("beta", ev(4, "only-beta", "y", "agent-beta")),
            ]
        };

        // Rebuild the WHOLE log into a fresh, EMPTY graph.db at `path`: replay every event,
        // folding each into a Projector scoped to its owning project (one scoped view per project
        // over the shared backend, kept in a `BTreeMap` so the rebuild is deterministic per the
        // Global constraint). A fresh db has no pre-existing rows, so nothing is ever backfilled -
        // the scope each row carries comes SOLELY from the fold. Returns, per project, the set of
        // node ids that project's scoped `subgraph` reaches from the file both share: the rebuilt,
        // scoped projection.
        let rebuild = |path: &str| -> BTreeMap<String, BTreeSet<String>> {
            let mut projectors: BTreeMap<String, Projector> = BTreeMap::new();
            for (proj, e) in two_project_log() {
                let p = projectors
                    .entry(proj.to_string())
                    .or_insert_with(|| Projector::open(path, proj).unwrap());
                crate::test_support::folds(&*p, std::slice::from_ref(&e));
            }
            projectors
                .iter()
                .map(|(proj, p)| {
                    let g = p.subgraph(&["shared.rs".to_string()], 2).unwrap();
                    let ids = g
                        .nodes
                        .iter()
                        .map(|n| n.id.clone())
                        .collect::<BTreeSet<_>>();
                    (proj.clone(), ids)
                })
                .collect()
        };

        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("graph.db");
        let scoped = rebuild(first.to_str().unwrap());

        // Each project's rebuilt subgraph reaches EXACTLY its own nodes - never the other's, even
        // though both share the seed ids d1 and shared.rs. Exact-set equality pins BOTH failure
        // directions at once: no beta node leaks into alpha's rebuild (over-reach), and none of
        // alpha's own nodes go missing (under-derivation). Each decision carries an actor, but the
        // de-noise (spec 43) drops it - no agent node is re-derived - so the scoped set is the
        // shared file, the shared decision id, and the project-unique decision, exercising node,
        // edge, and traversal re-derivation together.
        let want = |own_decision: &str| -> BTreeSet<String> {
            ["shared.rs", "d1", own_decision]
                .iter()
                .map(|s| s.to_string())
                .collect()
        };
        assert_eq!(
            scoped.get("alpha"),
            Some(&want("only-alpha")),
            "the rebuilt alpha subgraph reaches EXACTLY alpha's own nodes (no beta leak, none \
             missing), got {scoped:?}"
        );
        assert_eq!(
            scoped.get("beta"),
            Some(&want("only-beta")),
            "the rebuilt beta subgraph reaches EXACTLY beta's own nodes (no alpha leak, none \
             missing), got {scoped:?}"
        );
        // The shared seed d1 is re-derived under BOTH scopes as its OWN row (one per project),
        // never merged into one and never crossed over - the composite (id, project) key that
        // makes the projection isolating survives a from-scratch rebuild.
        assert!(
            scoped["alpha"].contains("d1") && scoped["beta"].contains("d1"),
            "the shared seed id d1 is re-derived under both project scopes, got {scoped:?}"
        );

        // REBUILDABLE: discard the graph.db and rebuild the SAME log from scratch into a DIFFERENT
        // fresh, empty db. The re-derived scoped projection is IDENTICAL - the scope is a pure,
        // reproducible function of the log, re-derived on every fold, not a mutable side fact a
        // rebuild would lose. (The first db is untouched by this second rebuild.)
        let dir2 = tempfile::tempdir().unwrap();
        let second = dir2.path().join("graph.db");
        let rebuilt_again = rebuild(second.to_str().unwrap());
        assert_eq!(
            rebuilt_again, scoped,
            "rebuilding the two-project log from scratch re-derives the identical scoped subgraphs"
        );
    }
}
