//! The catch-up, which folds a graph file forward from its `caught_up` cursor, and the seeding of
//! that cursor against the log.

use std::time::{Duration, SystemTime};

use rusqlite::{Connection, Transaction};

use super::log_position::{
    applied_between, carries_caught_up, caught_up_beside, create_cursor, decide_step, has_applied,
    highest_applied, log_switched, rebuild_tail_from, rebuild_tail_owed, set_cursor, FoldCursor,
    CAUGHT_UP, FOLD_BATCH,
};
use super::{be, rebuild_owed, remove_if_present, FrameError, Inert, Projector, FOLD_LOCK_CEILING};
use crate::contextgraph::{Error, OWED_LOST_FOLD};
use crate::eventstore::{Event, EventStore, Filter, Position};

/// How old a position missing from the `applied` ledger must be before a seeding of the
/// `caught_up` cursor ([`Projector::seed_cursor`]) counts it lost (spec 124, THE CLOCKS): the
/// [`FOLD_LOCK_CEILING`] plus a margin of 60 s. The ceiling is the longest an appender
/// ([`Projector::guarded`]) waits for its positions to fold, and its direct fold opens no later
/// than its stamp plus the ceiling plus one busy timeout of its connection, which the margin
/// covers, so a younger missing position may still be folded by its appender.
pub const CATCH_UP_HORIZON: Duration = Duration::from_secs(FOLD_LOCK_CEILING.as_secs() + 60);

/// Whether `stamp` is older than `bound` at `now` (spec 124, THE CLOCKS), the one age rule a
/// seeding's horizon ([`Projector::seed_cursor`]) and an appender's ceiling
/// ([`Projector::past_ceiling`]) read: an absent stamp counts old, one more than `bound` before
/// `now` old, and any other - one after `now` included - young.
pub(super) fn older_than(stamp: Option<SystemTime>, bound: Duration, now: SystemTime) -> bool {
    stamp.is_none_or(|stamp| now.duration_since(stamp).is_ok_and(|age| age > bound))
}

/// Where a [`PositionSource`] hands each batch of positions it streams.
pub type PositionSink<'s> = dyn FnMut(&[Position]) -> Result<(), Error> + 's;

/// Streams the positions of the log's live selection into a [`PositionSink`], in position order,
/// in batches - positions alone, never the events: what [`Projector::seed_cursor`] reads a
/// graph's ledger against (spec 101, spec 124). The sqlite event store's `read_live_positions` is
/// the one in production.
pub type PositionSource<'s> = dyn FnMut(&mut PositionSink) -> Result<(), Error> + 's;

/// The store stamp of the event the log holds at a position, read by one point lookup: what
/// [`Projector::seed_cursor`] reads a missing position's age through (spec 124, THE CLOCKS). None
/// is no event at that position, or no stamp on the folding host's clock. The sqlite event store's
/// `recorded_at` is the one in production on the embedded log, whose stamp and the folding host's
/// clock are one clock; the server-backed log's stamp is taken on another host's clock, so
/// `rigger setup` hands the seeding one answering none there: the server's skew moves nothing, and
/// every position the file misses counts old.
pub type StampLookup<'s> = dyn FnMut(Position) -> Result<Option<SystemTime>, Error> + 's;

/// The [`PositionSource`] over `stream` of `store`, for a store with no live selection (a
/// server-backed log, whose live selection is its stream as it stands): the positions the store
/// interface reads in one ordered pass, positions alone ([`EventStore::read_stream_positions`]), in
/// batches of at most `batch`.
pub fn stream_positions<'s>(
    store: &'s dyn EventStore,
    stream: &'s str,
    batch: usize,
) -> impl FnMut(&mut PositionSink) -> Result<(), Error> + 's {
    move |sink| {
        store
            .read_stream_positions(stream, batch, &mut |positions| {
                sink(positions).map_err(|e| crate::eventstore::Error::Backend(e.0))
            })
            .map_err(be)
    }
}

/// What a seeding of a graph file's `caught_up` cursor answered ([`Projector::seed_cursor`], spec
/// 124, THE CURSOR AND ITS SEEDING).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seeding {
    /// Its transaction met another writer's write lock past the busy timeout: it read nothing,
    /// wrote nothing and issued no verdict, leaving the file to the next `rigger setup`'s seeding.
    Skipped,
    /// It ran under the write lock. `lost` is its prefix-violation verdict, a verdict of this
    /// seeding alone and no record of the file: the file misses an event of the log, or records
    /// one past the log's end, that only a rebuild repairs in order, so `rigger setup` names the
    /// lost fold ([`OWED_LOST_FOLD`]) as a cause after the ones the file records
    /// ([`Projector::owed_because`]), the two composed by [`causes_once_seeded`], and pays it with
    /// a rebuild.
    Ran { lost: bool },
}

/// The causes `rigger setup` names for the rebuild of a graph file that records the causes
/// `recorded` ([`Projector::owed_because`]) and whose seeding answered `seeding`: those, then the
/// lost fold ([`OWED_LOST_FOLD`]) when the seeding ran and found the prefix it folded violated
/// (spec 124, THE MARK). Setup owes the file its rebuild whenever it names a cause.
pub fn causes_once_seeded(mut recorded: Vec<&'static str>, seeding: &Seeding) -> Vec<&'static str> {
    if *seeding == (Seeding::Ran { lost: true }) {
        recorded.push(OWED_LOST_FOLD);
    }
    recorded
}

/// What one [`Projector::catch_up`] call answered (spec 124, ONE PROCEDURE).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatchUp {
    /// The file folds no catch-up of its own, for the cause named, and the call wrote nothing; a
    /// cause standing when the call starts answers before the log is opened.
    Inert(Inert),
    /// The call's page read past the cursor met no event - the file is caught up with the log - or
    /// the projector was handed no log to read one from ([`Projector::with_log`]).
    AtHead,
    /// The call folded one cut of the log past the cursor and advanced the cursor to its end;
    /// `recorded` counts the positions the cut's transaction itself wrote to the `applied` ledger.
    Advanced { recorded: usize },
    /// The call's cut met another writer - its write lock past the busy timeout, or, on both of its
    /// page reads, a cursor at or past the cut's last position or below where the page read from -
    /// and wrote nothing; `at` is the position its last page read from.
    Skipped { at: Position },
    /// The call failed - the log's open, its page read or the cut's fold - and wrote nothing; `at`
    /// is the position the call reads, or would read, its last page from, `error` the failure's
    /// text.
    Failed { at: Position, error: String },
}

impl Projector {
    /// Seed this file's `caught_up` cursor against the log (spec 124, THE CURSOR AND ITS
    /// SEEDING), in ONE immediate transaction ([`Projector::transact`]) that takes the write lock
    /// before it reads anything, and answer its verdict ([`Seeding`]). A transaction that meets
    /// another writer's lock past the busy timeout is [`Seeding::Skipped`], having read and written
    /// nothing; any other failure is the error. A file already carrying `caught_up` keeps its
    /// cursor and its ledger is read no further: nothing at or below the cursor is missing from
    /// it. Its verdict is lost when the cursor was recorded beside another log than the one this
    /// projector folds ([`Projector::with_store_identity`]), or beside none - a cursor whose table
    /// predates that identity - as when the event store is switched under the file (spec 124, A
    /// LOG SWITCHED UNDER A STANDING GRAPH), and otherwise only against `log_head`, the log's head
    /// its caller read once ([`EventStore::log_head`]): a head below the cursor, or no head beside
    /// a cursor above 0 - a log shorter than the prefix the cursor claims, as when the log is
    /// replaced under the file; beside a head at or above the cursor, or no head beside a cursor
    /// at 0, it loses nothing. Neither reads a log row.
    ///
    /// On a file without it the ledger is read against the positions `live` streams - the log's
    /// live selection, whose last position is the log's head - at or below the highest position
    /// the ledger records and, on a file a rebuild swapped in whose tail is still owed, at or below
    /// that rebuild's cursor, the tail's own debt lying past it. Each missing position's store
    /// stamp is read through `stamp_of` once the stream is read: the missing position is old when
    /// the stamp is more than [`CATCH_UP_HORIZON`] before `now`, or when `stamp_of` answers none,
    /// and young otherwise, a stamp after `now` included. A file that owes its rebuild for an older
    /// fold rule, or still owes a rebuild's tail, gets no cursor - the rebuild seeds it - and an
    /// old missing position is its verdict. Any other file is seeded at the highest position its
    /// ledger records, or just below the lowest young missing position, or at 0 for an empty
    /// ledger beside an empty log; an old missing position, an empty ledger beside a non-empty
    /// log, or a non-empty one beside an empty log or above its head violates the prefix, which
    /// only a rebuild repairs in order, so no cursor is created and the verdict is lost.
    pub fn seed_cursor(
        &self,
        live: &mut PositionSource,
        stamp_of: &mut StampLookup,
        log_head: Option<Position>,
        now: SystemTime,
    ) -> Result<Seeding, Error> {
        let seeded = self.transact(|tx| -> Result<Seeding, Error> {
            if let Some((cursor, recorded)) = caught_up_beside(tx)? {
                return Ok(Seeding::Ran {
                    lost: log_switched(recorded.as_deref(), &self.store)
                        || log_head.map_or(cursor > 0, |head| head < cursor),
                });
            }
            let highest = highest_applied(tx)?;
            let tail = rebuild_tail_from(tx)?;
            let through = match tail {
                Some(cursor) => highest.map(|h| h.min(cursor)),
                None => highest,
            };
            let mut head = None;
            let mut missing = Vec::new();
            live(&mut |positions| {
                for &position in positions
                    .iter()
                    .filter(|&&p| through.is_some_and(|t| p <= t))
                {
                    if !has_applied(tx, position)? {
                        missing.push(position);
                    }
                }
                head = positions.last().copied().or(head);
                Ok(())
            })?;
            let mut old_miss = false;
            for &position in &missing {
                if older_than(stamp_of(position)?, CATCH_UP_HORIZON, now) {
                    old_miss = true;
                    break;
                }
            }
            if rebuild_owed(tx)? || tail.is_some() {
                return Ok(Seeding::Ran { lost: old_miss });
            }
            let cursor = match (highest, head) {
                (None, None) => Some(0),
                (Some(h), Some(head)) if h <= head && !old_miss => {
                    Some(missing.first().map_or(h, |&young| young - 1))
                }
                _ => None,
            };
            if let Some(at) = cursor {
                create_cursor(tx, at, &self.store)?;
            }
            Ok(Seeding::Ran {
                lost: cursor.is_none(),
            })
        });
        match seeded {
            Err(FrameError::Contended(_)) => Ok(Seeding::Skipped),
            seeded => seeded.map_err(FrameError::unframed),
        }
    }

    /// FOLD FORWARD FROM THE CURSOR (spec 124, ONE PROCEDURE): fold this file forward from its
    /// `caught_up` cursor by one cut of the log ([`Projector::with_log`]), in ONE immediate
    /// transaction, and answer what the call did ([`CatchUp`]); a caller that needs the file at the
    /// log's head loops calls until one answers [`CatchUp::AtHead`] or stops.
    ///
    /// The call first reads, with no transaction open, whether the file folds no catch-up of its
    /// own, each cause in order: it holds a rebuild's state, records an older fold rule over what
    /// it folded, carries no cursor, or carries one recorded beside another log than the one this
    /// projector folds, or beside none ([`Inert`]); the first standing is the answer, read without
    /// opening the log, and the [`super::owed_mark`] an older binary's lost fold left beside it is none. A
    /// projector handed no log answers [`CatchUp::AtHead`]. Otherwise the call reads one page of
    /// the log past the cursor - the first [`FOLD_BATCH`] events of the project's own log as it is
    /// handed, or every one there is when fewer are ([`EventStore::read_all_page`]) - with no lock
    /// of the file held: a page without an event is [`CatchUp::AtHead`]. The page's events of the
    /// project's run stream are its positions to decide, and they are the one cut THE DECIDE STEP
    /// ([`decide_step`]), the step a rebuild's fold pass shares, decides and folds. The cut's
    /// transaction reads the cursor again under the write lock and ends by moving it to the page's
    /// last position - a page of other streams' events alone moves it there folding nothing - and
    /// the call answers [`CatchUp::Advanced`], counting the positions that transaction itself
    /// recorded in the `applied` ledger.
    ///
    /// Under the write lock the cut answers a rebuild's state, an older fold rule, a dropped
    /// cursor or one recorded beside another log or none that another writer brought about after
    /// the first read as [`CatchUp::Inert`],
    /// folding nothing. A cursor that another writer moved to or past the position the cut would
    /// move it to, or that a swap lowered below where the page was read from, rolls the cut back
    /// and the call reads one page again from that cursor; the second such page answers
    /// [`CatchUp::Skipped`] at the position it was read from. A cursor moved inside the cut is no
    /// outrun: the positions it passed are in the ledger, and the cut passes them. A cut that
    /// meets another writer's write lock past the busy timeout answers [`CatchUp::Skipped`] at the
    /// position its page was read from; a log that fails to open, a page read that fails, and a
    /// cut whose fold fails answer [`CatchUp::Failed`] at
    /// the position the call reads, or would read, its last page from, with the failure's text. Each
    /// of those writes nothing. The connection's lock is held for the cut's transaction and
    /// released for the page read. Only a failure to read the file's own standing is an error.
    pub fn catch_up(&self) -> Result<CatchUp, Error> {
        let mut from = match standing_cursor(&self.conn.lock().unwrap(), &self.store)? {
            Ok(at) => at,
            Err(inert) => return Ok(CatchUp::Inert(inert)),
        };
        let Some(log) = &self.log else {
            return Ok(CatchUp::AtHead);
        };
        let log = match log.opened() {
            Ok(log) => log,
            Err(e) => {
                return Ok(CatchUp::Failed {
                    at: from,
                    error: e.0,
                })
            }
        };
        let mut outrun = false;
        loop {
            let page = match log.read_all_page(from, &Filter::default(), FOLD_BATCH) {
                Ok(page) => page,
                Err(e) => {
                    return Ok(CatchUp::Failed {
                        at: from,
                        error: e.to_string(),
                    })
                }
            };
            let Some(last) = page.last().map(|e| e.position) else {
                return Ok(CatchUp::AtHead);
            };
            let run: Vec<Event> = page.into_iter().filter(on_the_run_stream).collect();
            let mut cut = CatchUpCut {
                store: &self.store,
                from,
                lock_at: from,
                before: 0,
                recorded: 0,
            };
            let decided = decide_step(&mut &self.conn, &self.project, &run, last, &mut cut, false);
            match decided {
                Ok(()) => {
                    return Ok(CatchUp::Advanced {
                        recorded: cut.recorded,
                    })
                }
                Err(FrameError::Reread(at)) if !outrun => {
                    outrun = true;
                    from = at;
                }
                Err(FrameError::Reread(_) | FrameError::Contended(_)) => {
                    return Ok(CatchUp::Skipped { at: from })
                }
                Err(FrameError::Inert(inert)) => return Ok(CatchUp::Inert(inert)),
                Err(failed) => {
                    return Ok(CatchUp::Failed {
                        at: from,
                        error: failed.unframed().0,
                    })
                }
            }
        }
    }

    /// Drop the [`super::owed_mark`] an older binary's lost fold left beside this file once the file
    /// carries its `caught_up` cursor (spec 124, THE MARK): what the file lost is the seeding's to
    /// find ([`Seeding::Ran`]) and what lies past the cursor its catch-up's to fold, so the mark is
    /// no cause. A mark beside a file without the cursor is kept; an in-memory graph has none.
    pub fn forget_cursored_mark(&self) -> Result<(), Error> {
        match &self.owed_mark {
            Some(mark) if carries_caught_up(&self.conn.lock().unwrap())? => remove_if_present(mark),
            _ => Ok(()),
        }
    }
}

/// Whether `e` is an event of the project's run stream (spec 124, ONE PROCEDURE): the stream a
/// catch-up folds from the log ([`Projector::catch_up`]), and so the stream an appender's events
/// must all be of for its calls to fold them ([`Projector::folds_by_calls`]).
pub(super) fn on_the_run_stream(e: &Event) -> bool {
    e.stream == rigger_domain::run::STREAM
}

/// The cut of one [`Projector::catch_up`] call, its page read from `from` by a projector folding
/// the log `store` names (spec 124, ONE PROCEDURE). It opens by reading the file's standing again
/// under the write lock ([`standing_cursor`]): a rebuild's state, an older fold rule, no
/// `caught_up` cursor or one recorded beside another log or none declines it as
/// [`FrameError::Inert`], and a cursor at or past the cut's last position, or below `from`, as
/// [`FrameError::Reread`] at that cursor; otherwise `lock_at` is that cursor and `before` the
/// positions the `applied` ledger records past it through the cut's last ([`applied_between`]).
/// It closes by setting `caught_up` at the cut's last position ([`set_cursor`]) and counting in
/// `recorded` the positions that ledger gained there in the cut's own transaction.
struct CatchUpCut<'s> {
    store: &'s str,
    from: Position,
    lock_at: Position,
    before: usize,
    recorded: usize,
}

impl FoldCursor for CatchUpCut<'_> {
    fn open(&mut self, tx: &Transaction, through: Position) -> Result<(), FrameError> {
        let at = standing_cursor(tx, self.store)?.map_err(FrameError::Inert)?;
        if !(self.from <= at && at < through) {
            return Err(FrameError::Reread(at));
        }
        self.lock_at = at;
        self.before = applied_between(tx, at, through)?;
        Ok(())
    }

    fn close(&mut self, tx: &Transaction, through: Position) -> Result<(), FrameError> {
        set_cursor(tx, CAUGHT_UP, through)?;
        self.recorded = applied_between(tx, self.lock_at, through)? - self.before;
        Ok(())
    }
}

/// Where the `caught_up` cursor of the file behind `conn` stands for a catch-up of its own
/// ([`Projector::catch_up`]) by a projector folding the log `store` names, or the first cause, in
/// this order, that it folds none ([`Inert`]): it holds a rebuild's state ([`rebuild_tail_owed`]),
/// it owes its rebuild for an older fold rule over what it folded ([`rebuild_owed`]), it carries no
/// cursor, or its cursor was recorded beside another log than `store`, or beside none
/// ([`log_switched`]).
fn standing_cursor(conn: &Connection, store: &str) -> Result<Result<Position, Inert>, Error> {
    if rebuild_tail_owed(conn)? {
        return Ok(Err(Inert::RebuildState));
    }
    if rebuild_owed(conn)? {
        return Ok(Err(Inert::OlderRule));
    }
    Ok(match caught_up_beside(conn)? {
        None => Err(Inert::NoCursor),
        Some((_, recorded)) if log_switched(recorded.as_deref(), store) => Err(Inert::LogSwitched),
        Some((at, _)) => Ok(at),
    })
}

#[cfg(test)]
mod tests {
    use super::super::rebuild::stream_past;
    use super::super::test_support::{
        a_standing_tail, appended_to, applied, applied_through, beside_another_log,
        carrying_an_owed_mark, catching_up, decision_at, decisions_at, decisions_through,
        events_beside, folded_under_an_older_rule, impatient, live_governs, logged,
        owed_once_seeded_against, positions_in, recorded, rejected_lesson_at, scoped_to_test,
        seeded_against, seeded_graph, the_ledger_owes_the_lost_fold_and_a_rebuild_pays_it,
        the_log_beside, the_unscoped_log_beside, without_a_cursor, CountedLog, Stand,
    };
    use super::super::PROJECTION_VERSION;
    use super::*;
    use crate::contextgraph::{OWED_OLDER_RULE, TYPE_DECISION_MADE};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::UNIX_EPOCH;

    /// The log [`catching_up_over_a_log_folds_what_a_rebuild_of_it_folds`] folds both ways: a
    /// decision at 1 that folds, a decision at 2 and a lesson at 3 whose own payloads the judge
    /// rejects, and a decision at 4 that folds.
    fn passing_over_log() -> [Event; 4] {
        [
            decision_at("d1", "a.rs", 1),
            crate::test_support::poisoned_decision_at(2),
            rejected_lesson_at(3),
            decision_at("d4", "d.rs", 4),
        ]
        .map(|event| event.with_valid_from(UNIX_EPOCH + Duration::from_secs(1)))
    }

    /// `log`, a [`passing_over_log`], rebuilt into a fresh graph file, as setup rebuilds it: the
    /// rebuild completes, and the file's directory and path are handed back.
    fn rebuilt_passing_over(log: &[Event]) -> (tempfile::TempDir, String) {
        let (dir, path) = crate::test_support::temp_graph_db();
        assert_eq!(
            crate::test_support::rebuild_answer(&path, true, &mut |after, sink| stream_past(
                log, after, 10, sink
            ),),
            crate::test_support::clean_rebuild(),
            "the rebuild completes, passing every position it cannot fold over"
        );
        (dir, path)
    }

    /// A fresh graph file whose ledger records each position of `folded`, seeded at `now` against
    /// `log` ([`seeded_against`]): what the seeding answered, and where the file's cursor stands
    /// after it.
    fn seeding_over(log: &[Event], folded: &[u64], now: SystemTime) -> (Seeding, Option<u64>) {
        let (_dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test").unwrap();
        crate::test_support::folds(&p, &decisions_at(folded.iter().copied()));
        let seeding = seeded_against(&p, log, now);
        (seeding, crate::test_support::caught_up_at(Path::new(&path)))
    }

    /// The clock at which the events of [`decisions_through`], recorded at [`recorded`], are `age`
    /// old.
    fn at_age(age: Duration) -> SystemTime {
        recorded() + age
    }

    /// THE CURSOR AND ITS SEEDING (spec 124): a file without `caught_up` whose ledger misses no
    /// position below its highest applied one is seeded there, and an empty ledger beside an empty
    /// log at 0; a position missing above it is no hole of the prefix, however old. Holes below it
    /// no older than the catch-up horizon - at the horizon exactly, or stamped after the seeding's
    /// clock - seed the cursor just below the lowest of them. One older than the horizon by a
    /// nanosecond, beside a young one too, or one the lookup answers no stamp for, as setup's
    /// lookup does on the server-backed log, whose stamps are taken on another host's clock,
    /// violates the prefix, as an empty ledger beside a non-empty log does, even one recorded at
    /// the seeding's own clock, a non-empty ledger beside an empty log, and a highest applied
    /// position above the log's head, as when the log is replaced under a standing graph file: no
    /// cursor is created and the seeding says the file is lost.
    #[test]
    fn a_file_without_caught_up_is_seeded_at_its_ledger_s_prefix_and_never_over_an_old_hole() {
        let log = decisions_through(4);
        let past = CATCH_UP_HORIZON + Duration::from_nanos(1);
        let mut mixed = log.clone();
        mixed[2].recorded_at = recorded() - past;
        let lost = (Seeding::Ran { lost: true }, None);
        assert_eq!(
            [
                seeding_over(&log, &[1, 2, 3, 4], at_age(past)),
                seeding_over(&log, &[1, 2], at_age(past)),
                seeding_over(&log, &[1, 3, 4], at_age(CATCH_UP_HORIZON)),
                seeding_over(&log, &[1, 4], at_age(CATCH_UP_HORIZON)),
                seeding_over(&log, &[1, 3, 4], recorded() - Duration::from_secs(1)),
                seeding_over(&[], &[], recorded()),
                seeding_over(&log[..3], &[1, 2, 3], recorded()),
                seeding_over(&log, &[1, 3, 4], at_age(past)),
                seeding_over(&mixed, &[1, 4], recorded()),
                seeding_over(&log, &[], recorded()),
                seeding_over(&[], &[1, 2], recorded()),
                seeding_over(&log[..3], &[1, 2, 3, 4], recorded()),
            ],
            [
                (Seeding::Ran { lost: false }, Some(4)),
                (Seeding::Ran { lost: false }, Some(2)),
                (Seeding::Ran { lost: false }, Some(1)),
                (Seeding::Ran { lost: false }, Some(1)),
                (Seeding::Ran { lost: false }, Some(1)),
                (Seeding::Ran { lost: false }, Some(0)),
                (Seeding::Ran { lost: false }, Some(3)),
                lost.clone(),
                lost.clone(),
                lost.clone(),
                lost.clone(),
                lost.clone(),
            ],
            "the cursor stands at the highest applied position, zero beside an empty log, or just \
             below the lowest young hole, and an old hole, beside a young one too, an empty ledger \
             beside a non-empty log, a ledger beside an empty log or a ledger past the log's head \
             creates none"
        );
        let (_dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test").unwrap();
        crate::test_support::folds(&p, &[log[0].clone(), log[2].clone()]);
        assert_eq!(
            (
                p.seed_cursor(
                    &mut |sink| positions_in(&log, 2, sink),
                    &mut |_| Ok(None),
                    crate::test_support::head_of(&log),
                    recorded(),
                )
                .unwrap(),
                crate::test_support::caught_up_at(Path::new(&path)),
            ),
            lost,
            "a hole the lookup answers no stamp for is old"
        );
    }

    /// The seeding of `p`'s cursor at a day past [`recorded`], handed `head` as the log's head, by a
    /// caller whose positions and stamps a seeded file never reads.
    fn seeded_unread(p: &Projector, head: Option<Position>) -> Seeding {
        p.seed_cursor(
            &mut |_| panic!("a seeded file reads no positions"),
            &mut |_| panic!("a seeded file reads no stamp"),
            head,
            at_age(Duration::from_secs(86_400)),
        )
        .unwrap()
    }

    /// The seeding runs once per file: a file already carrying `caught_up` is not read - neither
    /// its log's positions nor a stamp - and keeps its cursor at 2, the hole at position 3 above
    /// the cursor and below the highest position its ledger records included; its verdict finds
    /// nothing lost and the file records no cause.
    #[test]
    fn a_file_carrying_caught_up_is_never_read_again_and_keeps_its_cursor() {
        let log = decisions_through(4);
        let (_dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test").unwrap();
        crate::test_support::folds(&p, &log[..2]);
        assert_eq!(
            owed_once_seeded_against(&p, &log[..2]),
            crate::test_support::NOTHING_OWED_ONCE_SEEDED
        );
        crate::test_support::folds(&p, &log[3..]);
        let seeding = seeded_unread(&p, crate::test_support::head_of(&log));
        assert_eq!(
            (
                seeding,
                crate::test_support::caught_up_at(Path::new(&path)),
                p.owed_because().unwrap(),
            ),
            (Seeding::Ran { lost: false }, Some(2), Vec::<&str>::new()),
            "the seeded file is not read, keeps its cursor and owes nothing"
        );
    }

    /// THE TWO WRITES MEETING A LOCK (spec 124): a seeding whose transaction meets another
    /// writer's lock past the busy timeout is skipped - it reads nothing and creates no cursor -
    /// and what the file owes is what it records, read with no lock, the owed mark standing beside
    /// it no cause; the next seeding, the lock released, seeds it.
    #[test]
    fn a_seeding_that_meets_the_write_lock_is_skipped_reading_and_writing_nothing() {
        let log = decisions_through(4);
        let (dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test").unwrap();
        crate::test_support::folds(&p, &log);
        impatient(&p);
        let seeding = crate::test_support::with_graph_locked(Path::new(&path), || {
            p.seed_cursor(
                &mut |_| panic!("a skipped seeding reads no positions"),
                &mut |_| panic!("a skipped seeding reads no stamp"),
                crate::test_support::head_of(&log),
                recorded(),
            )
            .unwrap()
        });
        crate::test_support::mark_owed_in(dir.path());
        assert_eq!(
            (
                seeding,
                crate::test_support::caught_up_at(Path::new(&path)),
                p.owed_because().unwrap(),
            ),
            (Seeding::Skipped, None, Vec::<&str>::new()),
            "the contended seeding is skipped, and the file owes what it records: the mark is no \
             cause"
        );
        assert_eq!(
            (
                owed_once_seeded_against(&p, &log),
                crate::test_support::caught_up_at(Path::new(&path))
            ),
            (crate::test_support::NOTHING_OWED_ONCE_SEEDED, Some(4)),
            "the next seeding, the lock released, seeds the file"
        );
    }

    /// What `p` answers to [`Projector::catch_up`] called until an answer is not
    /// [`CatchUp::Advanced`], each error as its text: at most 16 calls, so a file that never stops
    /// advancing ends the test.
    fn answers(p: &Projector) -> Vec<Result<CatchUp, String>> {
        let mut answers = Vec::new();
        while answers.len() < 16 {
            let answer = p.catch_up().map_err(|e| e.0);
            let advanced = matches!(answer, Ok(CatchUp::Advanced { .. }));
            answers.push(answer);
            if !advanced {
                break;
            }
        }
        answers
    }

    /// What [`answers`] reads of a file whose catch-up folds the one position past its cursor and
    /// then meets the log's head.
    fn folds_one_then_meets_the_head() -> Vec<Result<CatchUp, String>> {
        vec![Ok(CatchUp::Advanced { recorded: 1 }), Ok(CatchUp::AtHead)]
    }

    /// The page read of the log a catch-up call makes from `from`, handed `materialized` events of
    /// its project's streams.
    fn page_read(from: Position, materialized: usize) -> crate::test_support::CountedRead {
        crate::test_support::CountedRead::AllPage {
            from,
            max: FOLD_BATCH,
            materialized,
        }
    }

    /// Each `(from, materialized)` of `reads` as the page read it names ([`page_read`]).
    fn page_reads(reads: &[(Position, usize)]) -> Vec<crate::test_support::CountedRead> {
        reads.iter().map(|&(from, n)| page_read(from, n)).collect()
    }

    /// Another writer of the graph file at `path`: a projector of its own under the project `test`,
    /// folding forward from a store of its own on the log beside the file, scoped to that project
    /// ([`the_log_beside`]).
    fn another_writer(path: &str) -> Projector {
        Projector::open(path, "test")
            .unwrap()
            .with_log(the_log_beside(path))
    }

    /// The graph file at `path` whose `caught_up` cursor records no log, as a cursor whose table
    /// predates that identity.
    fn beside_no_log(path: &str) {
        crate::test_support::drop_the_cursor_s_log(Path::new(path))
    }

    /// Spec 124, ONE PROCEDURE: a foreign non-entry folds in order. A decision past the cursor and
    /// one superseding it, another project's position between them, fold as log order folds them -
    /// the superseded decision's `GOVERNS` edge invalidated, the superseding one's live - in one
    /// cut through the page's last position; the other project's position is neither read nor
    /// folded, and the next call meets the head.
    #[test]
    fn a_foreign_decision_folds_in_log_order_past_another_project_s_position() {
        let (_dir, path, p, log) = catching_up();
        logged(&*log, &[decision_at("d1", "a.rs", 1)]);
        appended_to(
            &*log,
            "other",
            rigger_domain::run::STREAM,
            &[decision_at("o2", "o.rs", 2)],
        );
        let superseding = crate::test_support::decision_json("d3", "x", &["b.rs"], "d1");
        logged(
            &*log,
            &[Event::new(
                TYPE_DECISION_MADE,
                serde_json::to_vec(&superseding).unwrap(),
            )],
        );
        assert_eq!(
            (
                answers(&p),
                live_governs(&p)
                    .into_iter()
                    .map(|g| (g.0, g.1))
                    .collect::<Vec<_>>(),
                applied_through(&p, 3),
                crate::test_support::caught_up_at(Path::new(&path)),
                log.reads(),
            ),
            (
                vec![Ok(CatchUp::Advanced { recorded: 2 }), Ok(CatchUp::AtHead)],
                vec![("d3".to_string(), "b.rs".to_string())],
                vec![true, false, true],
                Some(3),
                page_reads(&[(0, 2), (3, 0)]),
            ),
            "the decisions fold in log order, the other project's position unread"
        );
    }

    /// Spec 124, ONE PROCEDURE: each call reads one page of the log past the cursor, of at most
    /// [`FOLD_BATCH`] events, narrowed to the project's run stream, and folds its first cut
    /// (`super::super::rebuild::fold_transactions`) - through the page's last position when the cut covers every
    /// narrowed event, else through the cut's last - until a call meets
    /// no event past the cursor ([`CatchUp::AtHead`]). An empty log is at its head; a page of
    /// another stream's events alone moves the cursor past them, folding nothing; a record whose
    /// payload the judge rejects is passed over `payload rejected`; a gap longer than a page is
    /// read one page per call.
    #[test]
    fn each_catch_up_call_folds_one_cut_of_one_page_past_the_cursor_until_the_head() {
        let canary = rigger_domain::canary::STREAM;
        let run = rigger_domain::run::STREAM;
        let advanced = |recorded| CatchUp::Advanced { recorded };
        // Each case: the batches the log is appended, each to a stream of the project `test`; what
        // the calls answer; their page reads, each as where it read from and how many events it
        // handed back; where the cursor stands after them; and what was passed over.
        type Case = (
            &'static str,
            Vec<(&'static str, Vec<Event>)>,
            Vec<CatchUp>,
            Vec<(Position, usize)>,
            Position,
            Vec<(u64, String)>,
        );
        let cases: [Case; 5] = [
            (
                "an empty log",
                vec![],
                vec![CatchUp::AtHead],
                vec![(0, 0)],
                0,
                vec![],
            ),
            (
                "a page of another stream's events alone",
                vec![(canary, decisions_at(1..=2))],
                vec![advanced(0), CatchUp::AtHead],
                vec![(0, 2), (2, 0)],
                2,
                vec![],
            ),
            (
                "a run event before another stream's",
                vec![(run, decisions_at([1])), (canary, decisions_at([2]))],
                vec![advanced(1), CatchUp::AtHead],
                vec![(0, 2), (2, 0)],
                2,
                vec![],
            ),
            (
                "a rejected payload between two decisions, another stream's event last",
                vec![
                    (
                        run,
                        vec![
                            decision_at("d1", "a.rs", 1),
                            crate::test_support::poisoned_decision_at(2),
                            decision_at("d3", "c.rs", 3),
                        ],
                    ),
                    (canary, decisions_at([4])),
                ],
                vec![advanced(3), CatchUp::AtHead],
                vec![(0, 4), (4, 0)],
                4,
                vec![crate::test_support::rejected_row(
                    &crate::test_support::poisoned_decision_at(2),
                )],
            ),
            (
                "a gap longer than a page",
                vec![(run, decisions_at(1..=258))],
                vec![advanced(256), advanced(2), CatchUp::AtHead],
                vec![(0, 256), (256, 2), (258, 0)],
                258,
                vec![],
            ),
        ];
        for (case, batches, calls, reads, cursor, passed) in cases {
            let (_dir, path, p, log) = catching_up();
            for (stream, events) in &batches {
                appended_to(&*log, "test", stream, events);
            }
            assert_eq!(
                (
                    answers(&p),
                    log.reads(),
                    crate::test_support::caught_up_at(Path::new(&path)),
                    crate::test_support::passed_over_rows(&path),
                ),
                (
                    calls.into_iter().map(Ok).collect::<Vec<_>>(),
                    page_reads(&reads),
                    Some(cursor),
                    passed,
                ),
                "{case}: the calls' answers, their page reads, the cursor and what was passed over"
            );
        }
    }

    /// Spec 124, ONE PROCEDURE: catching a file up over a log folds what a rebuild of that log
    /// folds - a decision and a lesson whose payloads the judge rejects each passed over with its
    /// cause, the decisions around them folded - in one call.
    #[test]
    fn catching_up_over_a_log_folds_what_a_rebuild_of_it_folds() {
        let events = passing_over_log();
        let (_rebuilt_dir, rebuilt) = rebuilt_passing_over(&events);
        let rebuilt_p = Projector::open(&rebuilt, "test").unwrap();
        let (_dir, path, p, log) = catching_up();
        logged(&*log, &events);
        assert_eq!(
            (answers(&p), log.reads()),
            (
                vec![Ok(CatchUp::Advanced { recorded: 4 }), Ok(CatchUp::AtHead)],
                page_reads(&[(0, 4), (4, 0)]),
            ),
            "the four positions fold in one call"
        );
        assert_eq!(
            (
                crate::test_support::passed_over_rows(&path),
                applied_through(&p, 4),
                crate::test_support::whole_json(&p),
            ),
            (
                crate::test_support::passed_over_rows(&rebuilt),
                applied_through(&rebuilt_p, 4),
                crate::test_support::whole_json(&rebuilt_p),
            ),
            "the caught-up file holds what the rebuilt one holds"
        );
    }

    /// Spec 124, ONE PROCEDURE: a file whose rebuild seeds or repairs its cursor folds no catch-up
    /// of its own ([`CatchUp::Inert`]), opening no log and writing nothing - one holding a
    /// rebuild's state, one recording an older fold rule over what it folded, one whose cursor
    /// was recorded beside another log or beside none, one without `caught_up` - and of two such
    /// causes standing together the first in that order is the answer; the owed mark standing
    /// beside the file changes no answer.
    #[test]
    fn catch_up_on_a_file_its_rebuild_seeds_or_repairs_opens_no_log_and_answers_inert() {
        let cases: [(&str, &[Stand], Inert, Option<Position>); 9] = [
            (
                "a rebuild's state",
                &[a_standing_tail],
                Inert::RebuildState,
                Some(0),
            ),
            (
                "an older fold rule",
                &[folded_under_an_older_rule],
                Inert::OlderRule,
                Some(0),
            ),
            (
                "a cursor recorded beside another log",
                &[beside_another_log],
                Inert::LogSwitched,
                Some(0),
            ),
            (
                "a cursor recorded beside no log",
                &[beside_no_log],
                Inert::LogSwitched,
                Some(0),
            ),
            ("no cursor", &[without_a_cursor], Inert::NoCursor, None),
            (
                "an older fold rule beside a cursor recorded beside another log",
                &[beside_another_log, folded_under_an_older_rule],
                Inert::OlderRule,
                Some(0),
            ),
            (
                "a rebuild's state beside an older fold rule",
                &[folded_under_an_older_rule, a_standing_tail],
                Inert::RebuildState,
                Some(0),
            ),
            (
                "an older fold rule beside the owed mark",
                &[folded_under_an_older_rule, carrying_an_owed_mark],
                Inert::OlderRule,
                Some(0),
            ),
            (
                "the owed mark beside no cursor",
                &[without_a_cursor, carrying_an_owed_mark],
                Inert::NoCursor,
                None,
            ),
        ];
        for (case, stands, inert, cursor) in cases {
            let (_dir, path, p) = seeded_graph();
            let p = p.with_log(|| panic!("a file that folds no catch-up opens no log"));
            for stand in stands {
                stand(&path);
            }
            assert_eq!(
                (
                    p.catch_up().map_err(|e| e.0),
                    crate::test_support::caught_up_at(Path::new(&path)),
                ),
                (Ok(CatchUp::Inert(inert)), cursor),
                "{case}: the answer, and the cursor as it stood"
            );
        }
    }

    /// Spec 124, THE MARK: the owed mark an older binary's lost fold left beside a file carrying
    /// `caught_up` is no cause - the file's catch-up opens the log and folds the decision past its
    /// cursor, then answers it is at the head, as it would with no mark.
    #[test]
    fn catch_up_beside_the_owed_mark_folds_past_the_cursor() {
        let (_dir, path, p, log) = catching_up();
        carrying_an_owed_mark(&path);
        logged(&*log, &decisions_at([1]));
        assert_eq!(
            (
                answers(&p),
                crate::test_support::caught_up_at(Path::new(&path))
            ),
            (folds_one_then_meets_the_head(), Some(1)),
            "the marked file catches up past its cursor"
        );
    }

    /// Spec 124, ONE PROCEDURE: a cause another writer brings about between a call's page read and
    /// its cut - a rebuild's state, an older fold rule, the cursor recorded beside another log or
    /// beside none, the cursor dropped - is read again under the cut's write lock: the call answers
    /// it ([`CatchUp::Inert`]), folding nothing, leaving the cursor as it stood and reading no
    /// second page.
    #[test]
    fn catch_up_meeting_a_cause_under_its_write_lock_answers_inert_folding_nothing() {
        let cases: [(&str, Stand, Inert, Option<Position>); 5] = [
            (
                "a rebuild's state",
                a_standing_tail,
                Inert::RebuildState,
                Some(0),
            ),
            (
                "an older fold rule",
                folded_under_an_older_rule,
                Inert::OlderRule,
                Some(0),
            ),
            (
                "a cursor recorded beside another log",
                beside_another_log,
                Inert::LogSwitched,
                Some(0),
            ),
            (
                "a cursor recorded beside no log",
                beside_no_log,
                Inert::LogSwitched,
                Some(0),
            ),
            ("no cursor", without_a_cursor, Inert::NoCursor, None),
        ];
        for (case, stand, inert, cursor) in cases {
            let (_dir, path, p, log) = catching_up();
            logged(&*log, &decisions_at(1..=2));
            let standing = path.clone();
            log.after_call(0, move |_| stand(&standing));
            assert_eq!(
                (
                    p.catch_up().map_err(|e| e.0),
                    crate::test_support::caught_up_at(Path::new(&path)),
                    applied(&p, 2),
                    log.reads(),
                ),
                (
                    Ok(CatchUp::Inert(inert)),
                    cursor,
                    false,
                    page_reads(&[(0, 2)])
                ),
                "{case}: the answer, the cursor as it stood, nothing folded and one page read"
            );
        }
    }

    /// Spec 124, ONE PROCEDURE: a projector handed no log has none to fold forward from - its call
    /// answers the head, writing nothing.
    #[test]
    fn catch_up_handed_no_log_answers_at_head() {
        let (_dir, path, p) = seeded_graph();
        assert_eq!(
            (
                p.catch_up().map_err(|e| e.0),
                crate::test_support::caught_up_at(Path::new(&path)),
            ),
            (Ok(CatchUp::AtHead), Some(0))
        );
    }

    /// Spec 124, WIRING: a call folds the run stream of the log it is handed as that log presents
    /// it, laying no scope of its own over it - the write open hands the log already scoped to its
    /// project - so a log handed unscoped presents its unprefixed run stream as the project's, and
    /// that stream's event is what folds.
    #[test]
    fn catch_up_folds_the_run_stream_of_the_log_it_is_handed_laying_no_scope_over_it() {
        let (_dir, path, p) = seeded_graph();
        let p = p.with_log(the_unscoped_log_beside(&path));
        the_unscoped_log_beside(&path)()
            .unwrap()
            .append(
                rigger_domain::run::STREAM,
                crate::eventstore::ExpectedRevision::Any,
                &decisions_at([1]),
            )
            .unwrap();
        assert_eq!(
            (
                answers(&p),
                crate::test_support::caught_up_at(Path::new(&path)),
            ),
            (folds_one_then_meets_the_head(), Some(1)),
            "the handed log's unprefixed run event folds, the cursor past it"
        );
    }

    /// Another writer of the graph file at `path` ([`another_writer`]) catching it up the moment
    /// call `at` of `log` returns, insisting it folds `recorded` positions.
    fn caught_up_by_another_writer(log: &CountedLog, path: &str, at: usize, recorded: usize) {
        let q = another_writer(path);
        log.after_call(at, move |_| {
            assert_eq!(
                q.catch_up().map_err(|e| e.0),
                Ok(CatchUp::Advanced { recorded }),
                "the other writer catches the file up"
            );
        });
    }

    /// Another writer catching the graph file at `path` up past the cut of `log`'s first page read
    /// ([`caught_up_by_another_writer`]), then the log gaining a decision at 4.
    fn outrun_once(log: &CountedLog, path: &str) {
        caught_up_by_another_writer(log, path, 0, 3);
        log.after_call(0, |inner| logged(inner, &decisions_at([4])));
    }

    /// Spec 124, ONE PROCEDURE: a call's cut reads the cursor again under its write lock. Another
    /// writer's catch-up past the cut, or a swap lowering the cursor below the call's page, sends
    /// the call to read one page again from where the cursor then stands, and when that page's cut
    /// is outrun too the call answers [`CatchUp::Skipped`] at the position it read that page from,
    /// writing nothing. Another writer's
    /// direct fold of a position of the cut, or a cursor moved inside the cut, is no outrun: the
    /// call folds the rest, counting only the positions its own transaction recorded.
    #[test]
    fn catch_up_reads_one_page_again_when_another_writer_passes_its_cut_and_skips_the_second() {
        // How a case places another writer's act among the calls, given the log and the file.
        type Act = fn(&CountedLog, &str);
        // Each case: another writer's act; what the calls answer; their page reads, each as where
        // it read from and how many events it handed back; and where the cursor stands after them.
        type Case = (
            &'static str,
            Act,
            Vec<CatchUp>,
            Vec<(Position, usize)>,
            Position,
        );
        let advanced = |recorded| CatchUp::Advanced { recorded };
        let cases: [Case; 5] = [
            (
                "a catch-up past the cut, the log gaining a position",
                outrun_once,
                vec![advanced(1), CatchUp::AtHead],
                vec![(0, 3), (3, 1), (4, 0)],
                4,
            ),
            (
                "a catch-up past the cut read again too",
                |log, path| {
                    outrun_once(log, path);
                    caught_up_by_another_writer(log, path, 1, 1);
                },
                vec![CatchUp::Skipped { at: 3 }],
                vec![(0, 3), (3, 1)],
                4,
            ),
            (
                "a direct fold of a position of the cut",
                |log, path| {
                    let q = Projector::open(path, "test").unwrap();
                    log.after_call(0, move |_| {
                        crate::test_support::folds(&q, &decisions_at([2]))
                    });
                },
                vec![advanced(2), CatchUp::AtHead],
                vec![(0, 3), (3, 0)],
                3,
            ),
            (
                "the cursor moved inside the cut",
                |log, path| {
                    let q = Projector::open(path, "test").unwrap();
                    let at = path.to_string();
                    log.after_call(0, move |_| {
                        crate::test_support::folds(&q, &decisions_at(1..=2));
                        crate::test_support::move_the_cursor(Path::new(&at), 2);
                    });
                },
                vec![advanced(1), CatchUp::AtHead],
                vec![(0, 3), (3, 0)],
                3,
            ),
            (
                "a swap lowering the cursor below the call's page",
                |log, path| {
                    crate::test_support::folds(
                        &Projector::open(path, "test").unwrap(),
                        &decisions_at(1..=2),
                    );
                    crate::test_support::move_the_cursor(Path::new(path), 2);
                    let at = path.to_string();
                    log.after_call(0, move |_| {
                        crate::test_support::move_the_cursor(Path::new(&at), 0)
                    });
                },
                vec![advanced(1), CatchUp::AtHead],
                vec![(2, 1), (0, 3), (3, 0)],
                3,
            ),
        ];
        for (case, act, calls, reads, cursor) in cases {
            let (_dir, path, p, log) = catching_up();
            logged(&*log, &decisions_at(1..=3));
            act(&log, &path);
            assert_eq!(
                (
                    answers(&p),
                    log.reads(),
                    crate::test_support::caught_up_at(Path::new(&path)),
                ),
                (
                    calls.into_iter().map(Ok).collect::<Vec<_>>(),
                    page_reads(&reads),
                    Some(cursor),
                ),
                "{case}: the calls' answers, their page reads and the cursor"
            );
        }
    }

    /// Spec 124, THE TWO WRITES MEETING A LOCK: a call whose cut meets another writer's write lock
    /// past the busy timeout answers [`CatchUp::Skipped`] at the cursor it read from, folding
    /// nothing and leaving the cursor where it stood; the next call, the lock released, folds.
    #[test]
    fn catch_up_meeting_the_write_lock_is_skipped_at_its_cursor_writing_nothing() {
        let (_dir, path, p, log) = catching_up();
        logged(&*log, &decisions_at([1]));
        impatient(&p);
        let skipped = crate::test_support::with_graph_locked(Path::new(&path), || {
            p.catch_up().map_err(|e| e.0)
        });
        assert_eq!(
            (
                skipped,
                crate::test_support::caught_up_at(Path::new(&path)),
                applied(&p, 1),
            ),
            (Ok(CatchUp::Skipped { at: 0 }), Some(0), false),
            "the contended call is skipped, writing nothing"
        );
        assert_eq!(
            answers(&p),
            folds_one_then_meets_the_head(),
            "the next call, the lock released, folds"
        );
    }

    /// What the opener of the log [`a_catch_up_that_fails_answers_failed_at_its_cursor_writing_nothing`]
    /// hands answers the first time it is called.
    const LOG_UNOPENED: &str = "the log could not be opened";

    /// Spec 124, ONE PROCEDURE: a call that fails - the log's open, its page read or its cut's
    /// fold - answers [`CatchUp::Failed`] at the position it reads, or would read, its page from,
    /// the cursor it read, with the failure's text, writing nothing, at a cursor of 0 and above it
    /// alike. A failed open is tried again by the next call, and a log once opened is never opened
    /// again.
    #[test]
    fn a_catch_up_that_fails_answers_failed_at_its_cursor_writing_nothing() {
        let (_dir, path, p) = seeded_graph();
        let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tried = Arc::clone(&tries);
        let open = the_log_beside(&path);
        let p = p.with_log(move || {
            if tried.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                return Err(Error(LOG_UNOPENED.to_string()));
            }
            open()
        });
        assert_eq!(
            (
                [p.catch_up(), p.catch_up(), p.catch_up()].map(|a| a.map_err(|e| e.0)),
                tries.load(std::sync::atomic::Ordering::SeqCst),
            ),
            (
                [
                    Ok(CatchUp::Failed {
                        at: 0,
                        error: LOG_UNOPENED.to_string()
                    }),
                    Ok(CatchUp::AtHead),
                    Ok(CatchUp::AtHead),
                ],
                2,
            ),
            "the failed open is tried again, and the opened log kept"
        );

        // What fails the call, given its projector, its graph file, its log and the cursor it
        // reads from: the projector the call is made on, and the failure's text.
        type Failing = fn(Projector, &str, &CountedLog, Position) -> (Projector, String);
        let arms: [(&str, Failing); 3] = [
            ("the log's open", |p, _, _, _| {
                let p = p.with_log(|| Err(Error(LOG_UNOPENED.to_string())));
                (p, LOG_UNOPENED.to_string())
            }),
            ("its page read", |p, path, log, at| {
                crate::test_support::drop_the_log(Path::new(&events_beside(path)));
                let unread = scoped_to_test(Arc::clone(log) as Arc<dyn EventStore>)
                    .read_all_page(at, &crate::eventstore::Filter::default(), FOLD_BATCH)
                    .unwrap_err()
                    .to_string();
                (p, unread)
            }),
            ("its cut's fold", |p, path, log, at| {
                logged(
                    &**log,
                    &[decision_at(crate::test_support::D_BOOM, "b.rs", at + 1)],
                );
                crate::test_support::the_disk_gives_out_at_d_boom(Path::new(path));
                (p, crate::test_support::DISK_GAVE_OUT.to_string())
            }),
        ];
        for (arm, failing) in arms {
            for cursor in [0, 3] {
                let (_dir, path, p, log) = catching_up();
                logged(&*log, &decisions_at(1..=cursor));
                crate::test_support::move_the_cursor(Path::new(&path), cursor);
                let (p, error) = failing(p, &path, &log, cursor);
                assert_eq!(
                    (
                        answers(&p),
                        crate::test_support::caught_up_at(Path::new(&path)),
                        crate::test_support::passed_over_rows(&path),
                        applied(&p, cursor + 1),
                    ),
                    (
                        vec![Ok(CatchUp::Failed { at: cursor, error })],
                        Some(cursor),
                        vec![],
                        false,
                    ),
                    "{arm} failing at the cursor {cursor}: the call answers it there with the \
                     failure's text, writing nothing"
                );
            }
        }
    }

    /// Spec 124, THE CURSOR AND ITS SEEDING: a file already carrying `caught_up` keeps its cursor,
    /// and its verdict is lost only beside a log shorter than the prefix the cursor claims - a head
    /// below the cursor, or no head beside a cursor above 0, as when the log is replaced under the
    /// file - and loses nothing beside a head at or above it.
    #[test]
    fn a_cursored_file_s_seeding_is_lost_only_beside_a_head_below_its_cursor() {
        let cases: [(Position, Option<Position>, bool); 6] = [
            (2, Some(3), false),
            (2, Some(2), false),
            (2, Some(1), true),
            (2, None, true),
            (0, None, false),
            (0, Some(5), false),
        ];
        for (cursor, head, lost) in cases {
            let (_dir, path, p) = seeded_graph();
            crate::test_support::move_the_cursor(Path::new(&path), cursor);
            assert_eq!(
                (
                    seeded_unread(&p, head),
                    crate::test_support::caught_up_at(Path::new(&path)),
                ),
                (Seeding::Ran { lost }, Some(cursor)),
                "a cursor at {cursor} beside a head at {head:?}"
            );
        }
    }

    /// Spec 124, A LOG SWITCHED UNDER A STANDING GRAPH: a cursored file's seeding reads the
    /// identity of the log its cursor was recorded beside, and no log row: beside the log this
    /// projector folds it loses nothing, and beside another one, or beside none - a cursor whose
    /// table predates the identity - it is lost, never an error, the cursor standing where it
    /// stood for the rebuild to seed anew.
    #[test]
    fn a_cursored_file_s_seeding_is_lost_beside_another_log_or_none() {
        const SELECTED: &str = "local:/p/.rigger/events.db";
        /// What a case records beside the cursor of the graph file at its path.
        type Recording = fn(&Path);
        let cases: [(&str, Recording, bool); 3] = [
            (
                "the log this projector folds",
                |db| crate::test_support::record_the_cursor_beside(db, SELECTED),
                false,
            ),
            (
                "a server's log",
                |db| crate::test_support::record_the_cursor_beside(db, "shared:5cfaa9387d2839e1"),
                true,
            ),
            ("no log", crate::test_support::drop_the_cursor_s_log, true),
        ];
        for (case, recorded, lost) in cases {
            let (_dir, path, seeded) = seeded_graph();
            drop(seeded);
            crate::test_support::move_the_cursor(Path::new(&path), 2);
            recorded(Path::new(&path));
            let p = Projector::open(&path, "test")
                .unwrap()
                .with_store_identity(SELECTED.to_string());
            assert_eq!(
                (
                    seeded_unread(&p, Some(3)),
                    crate::test_support::caught_up_at(Path::new(&path)),
                ),
                (Seeding::Ran { lost }, Some(2)),
                "a cursor recorded beside {case}"
            );
        }
    }

    /// An event the log holds that no fold ever reached - its process died between the append
    /// and the fold, so nothing ran to record anything, while a later event folded - is owed by
    /// the ledger all the same once it is older than the catch-up horizon, and the rebuild pays
    /// it.
    #[test]
    fn an_event_appended_but_never_folded_is_owed_by_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let log = decisions_through(3);
        let p = Projector::open(path, "test").unwrap();
        crate::test_support::folds(&p, &[log[0].clone(), log[2].clone()]);
        drop(p);
        the_ledger_owes_the_lost_fold_and_a_rebuild_pays_it(
            path,
            &crate::test_support::backdated(&log),
            2,
        );
    }

    /// A file beside the owed mark whose seeding finds an old hole below its highest applied
    /// position owes the lost fold by the seeding's verdict alone, the mark naming no cause, and
    /// seeds no cursor. One at an older fold rule is not seeded, whatever its ledger misses: its
    /// seeding finds the lost fold beside the older rule it records only for an old miss.
    #[test]
    fn the_lost_fold_is_the_seeding_s_verdict_and_the_owed_mark_names_no_cause() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let log = crate::test_support::backdated(&decisions_through(3));
        let p = Projector::open(path.to_str().unwrap(), "test").unwrap();
        crate::test_support::folds(&p, &[log[0].clone(), log[2].clone()]);
        crate::test_support::mark_owed_in(dir.path());
        assert_eq!(
            (
                owed_once_seeded_against(&p, &log),
                crate::test_support::caught_up_at(&path)
            ),
            (crate::test_support::LOST_FOLD_ONCE_SEEDED, None),
            "the seeding names the lost fold, and the mark is no cause"
        );
        let at_an_older_rule = |folded: &[Event]| {
            let (_dir, file) = crate::test_support::temp_graph_db();
            let p = Projector::open(&file, "test").unwrap();
            crate::test_support::folds(&p, folded);
            p.conn
                .lock()
                .unwrap()
                .pragma_update(None, "user_version", PROJECTION_VERSION - 1)
                .unwrap();
            (
                owed_once_seeded_against(&p, &log),
                crate::test_support::caught_up_at(Path::new(&file)),
            )
        };
        assert_eq!(
            [
                at_an_older_rule(&[log[0].clone(), log[2].clone()]),
                at_an_older_rule(&log),
            ],
            [
                ((vec![OWED_OLDER_RULE], Seeding::Ran { lost: true }), None),
                ((vec![OWED_OLDER_RULE], Seeding::Ran { lost: false }), None),
            ],
            "a file at an older rule is not seeded, and owes the lost fold beside it only for an \
             old miss"
        );
    }

    /// The causes `rigger setup` names for a graph file that records the causes `recorded` and
    /// whose seeding answered `seeding` ([`causes_once_seeded`]) are `named`: the recorded ones,
    /// then the lost fold when the seeding ran and found the prefix it folded violated.
    fn setup_names(recorded: Vec<&'static str>, seeding: Seeding, named: Vec<&'static str>) {
        assert_eq!(
            causes_once_seeded(recorded, &seeding),
            named,
            "setup names the recorded causes, then the seeding's lost fold"
        );
    }

    crate::test_cases! {
        /// A contended seeding issues no verdict: the recorded cause alone.
        a_skipped_seeding_adds_no_cause_to_the_recorded_ones:
            setup_names(vec![OWED_OLDER_RULE], Seeding::Skipped, vec![OWED_OLDER_RULE]);
        /// A seeding that found nothing lost, beside a recorded cause: that cause alone.
        a_seeding_that_found_nothing_lost_adds_no_cause_to_the_recorded_ones:
            setup_names(
                vec![OWED_OLDER_RULE],
                Seeding::Ran { lost: false },
                vec![OWED_OLDER_RULE],
            );
        /// A seeding that found nothing lost, beside no recorded cause: no cause.
        a_seeding_that_found_nothing_lost_beside_no_recorded_cause_names_none:
            setup_names(vec![], Seeding::Ran { lost: false }, vec![]);
        /// A seeding that found the prefix violated, beside no recorded cause: the lost fold alone.
        a_seeding_that_found_the_prefix_violated_names_the_lost_fold:
            setup_names(vec![], Seeding::Ran { lost: true }, vec![OWED_LOST_FOLD]);
        /// A seeding that found the prefix violated, beside a recorded cause: that cause first, then
        /// the lost fold.
        a_seeding_that_found_the_prefix_violated_names_the_lost_fold_after_the_recorded_cause:
            setup_names(
                vec![OWED_OLDER_RULE],
                Seeding::Ran { lost: true },
                vec![OWED_OLDER_RULE, OWED_LOST_FOLD],
            );
    }
}
