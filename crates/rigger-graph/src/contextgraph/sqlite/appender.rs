//! The appender: how the events a writer has just appended are folded into the graph file, by the
//! catch-up's calls or directly, how long it waits for them, and the texts it answers when they are
//! not folded.

use std::time::{Duration, SystemTime};

use rusqlite::{Connection, Transaction};

use super::catch_up::{older_than, on_the_run_stream, CatchUp};
use super::log_position::{carries_caught_up, fold_new, own_standing};
use super::{be, in_transaction, FrameError, Inert, Projector};
use crate::contextgraph::{
    Error, FoldAccess, RecordFold, REBUILD_OWED, REBUILD_OWED_FOR_LOST_FOLD,
};
use crate::eventstore::{Event, Position};

/// The ceiling `held` as a cause text spells it (spec 124, CAUSE TEXTS): in whole minutes at or
/// above one minute, else in whole seconds, each rounded down.
fn held_for(held: Duration) -> String {
    match held.as_secs() {
        secs if secs >= 60 => format!("{} min", secs / 60),
        secs => format!("{secs} s"),
    }
}

/// The suffix a call-run fold's not-folded text ends with (spec 124, CAUSE TEXTS): an appender
/// whose positions its calls ([`Projector::catch_up`]) had not folded leaves them to the next.
const CALL_PAYS: &str = " - the next fold through the folding store catches it up";

/// The suffix a direct fold's not-folded text ends with (spec 124, CAUSE TEXTS), for own events all
/// of the project's run stream ([`on_the_run_stream`]): `rigger setup` reads that stream's
/// positions against the file's `applied` ledger and folds the one missing there.
const DIRECT_PAYS: &str =
    " - the next rigger setup finds the event missing from graph.db and folds it";

/// The not-folded text of an appender whose calls met the file's rebuild state (spec 124, CAUSE
/// TEXTS): past its ceiling, or at once when its own process holds the file's rebuild lock.
const UNFINISHED_REBUILD: &str = "graph.db holds an unfinished rebuild";

/// Why an appender's positions stood short of the `caught_up` cursor when its ceiling passed
/// (spec 124, CAUSE TEXTS): what its text says held them off ([`Projector::past_the_ceiling`]).
enum Short {
    /// Another writer's write lock held its fold's open off.
    Contended,
    /// Its calls had not reached its positions.
    CatchingUp,
}

impl Projector {
    /// THE APPENDER (spec 124): fold the appender's own `events` into this file, and answer what the
    /// direct fold's `fold` answered, or none when the calls folded them. It refuses before
    /// folding when the file owes its rebuild ([`REBUILD_OWED`]), and writes no mark for any
    /// failure: a position it leaves unfolded is missing from the `applied` ledger, which the next
    /// fold through the folding store or the next `rigger setup` reads.
    ///
    /// Each attempt first reads, with no transaction open, whether the calls fold the events
    /// ([`Projector::folds_by_calls`]): on a projector handed the log, for events all of the
    /// project's run stream, on a file carrying `caught_up`, it folds them by its calls
    /// ([`Projector::fold_by_calls`]), and a call meeting no cursor turns to the direct fold.
    /// Otherwise `fold` runs in ONE immediate transaction ([`in_transaction`]), which reads that
    /// again under the write lock and, finding the calls fold them - a seeding landed between the
    /// two reads - ends unwritten and turns to the calls. An open meeting another writer's write
    /// lock past the busy timeout ([`FrameError::Contended`]) is waited out: one busy interval of
    /// the connection with its lock released, then the attempt again, each open after the first
    /// made only while the lowest own position is no older than the ceiling ([`Projector::past_ceiling`]),
    /// else answered with the write-lock text ([`Projector::past_the_ceiling`]). A direct fold
    /// that answers its own position already recorded passed over ([`FrameError::Recorded`])
    /// commits what it wrote beside it and answers that cause alone; any other failure rolls the
    /// transaction back and answers its own text. Each text a direct fold
    /// answers but the recorded cause ends with [`DIRECT_PAYS`] when the events are of the run
    /// stream, and with nothing when they are not, since no later fold reads another stream.
    fn guarded<T>(
        &self,
        events: &[Event],
        mut fold: impl FnMut(&Transaction) -> Result<T, FrameError>,
    ) -> Result<Option<T>, Error> {
        if self.rebuild_owed()? {
            return Err(Error(REBUILD_OWED.to_string()));
        }
        let streamed = events.iter().all(on_the_run_stream);
        let pays = if streamed { DIRECT_PAYS } else { "" };
        let busy = self.busy_interval()?;
        let mut retry = false;
        loop {
            let by_calls = self.folds_by_calls(&self.conn.lock().unwrap(), streamed)?;
            if by_calls && self.fold_by_calls(events, busy)? {
                return Ok(None);
            }
            let mut conn = self.conn.lock().unwrap();
            if retry && self.past_ceiling(events) {
                return Err(self.past_the_ceiling(Short::Contended, pays));
            }
            let folded = in_transaction(&mut conn, |tx| {
                if self.folds_by_calls(tx, streamed)? {
                    return Ok(None);
                }
                match fold(tx) {
                    Ok(folded) => Ok(Some(Ok(folded))),
                    // A recorded cause commits what the fold wrote beside it.
                    Err(FrameError::Recorded(cause)) => Ok(Some(Err(cause))),
                    Err(failed) => Err(failed),
                }
            });
            drop(conn);
            match folded {
                Ok(Some(Ok(folded))) => return Ok(Some(folded)),
                Ok(Some(Err(cause))) => return Err(Error(cause)),
                Ok(None) => {}
                Err(FrameError::Contended(_)) => {
                    retry = true;
                    std::thread::sleep(busy);
                }
                Err(failed) => return Err(Error(format!("{}{pays}", failed.unframed().0))),
            }
        }
    }

    /// Whether an appender folds its events by its calls (spec 124, THE APPENDER): this projector
    /// was handed the log ([`Projector::with_log`]), the events are all of the project's run
    /// stream (`streamed`), and the file behind `conn` carries the `caught_up` cursor.
    fn folds_by_calls(&self, conn: &Connection, streamed: bool) -> Result<bool, Error> {
        Ok(self.log.is_some() && streamed && carries_caught_up(conn)?)
    }

    /// THE APPENDER's calls (spec 124): call [`Projector::catch_up`] until the appender's
    /// success test passes, and answer true then, or false when a call or the test meets no
    /// `caught_up` cursor, the direct fold folding the events instead.
    ///
    /// A call meeting a cursor recorded beside another log or none ([`Inert::LogSwitched`])
    /// answers the lost fold's refusal ([`REBUILD_OWED_FOR_LOST_FOLD`]) at once, before the
    /// success test, which would read that log's prefix as this one's. After every other call but
    /// one meeting no cursor, the success test reads the cursor and the first own position
    /// recorded passed over in one statement outside any transaction ([`own_standing`]): such a
    /// row answers its cause at once, with no suffix, since no later fold folds it; the last own
    /// position at or below the cursor is folded. Still short, the call's answer decides. An older
    /// fold rule answers [`REBUILD_OWED`] at once, the file's
    /// rebuild state the unfinished-rebuild text at once when this projector's process holds its
    /// rebuild lock ([`Projector::with_rebuild_lock`]), and a failed call its error at once;
    /// otherwise, past the ceiling ([`Projector::past_ceiling`]), it answers what the call met -
    /// the catch-up text after a call that advanced or met the log's head, the write-lock text
    /// after a skipped one, or the unfinished-rebuild text - each but `REBUILD_OWED` ending with
    /// [`CALL_PAYS`]. Inside the ceiling a call that
    /// advanced is followed by the next at once, and any other by one busy interval `busy` with the
    /// connection's lock released.
    fn fold_by_calls(&self, events: &[Event], busy: Duration) -> Result<bool, Error> {
        let positions: Vec<Position> = events.iter().map(|e| e.position).collect();
        let last = positions.iter().copied().max();
        let positions = serde_json::to_string(&positions).map_err(be)?;
        loop {
            let call = self.catch_up()?;
            match call {
                CatchUp::Inert(Inert::NoCursor) => return Ok(false),
                CatchUp::Inert(Inert::LogSwitched) => {
                    return Err(Error(REBUILD_OWED_FOR_LOST_FOLD.to_string()))
                }
                _ => {}
            }
            let standing = own_standing(&self.conn.lock().unwrap(), &positions)?;
            match standing {
                None => return Ok(false),
                Some((_, Some(cause))) => return Err(Error(cause)),
                Some((cursor, None)) if last.is_none_or(|last| last <= cursor) => return Ok(true),
                Some(_) => {}
            }
            let (short, waits) = match call {
                CatchUp::Advanced { .. } => {
                    (self.past_the_ceiling(Short::CatchingUp, CALL_PAYS), false)
                }
                CatchUp::AtHead => (self.past_the_ceiling(Short::CatchingUp, CALL_PAYS), true),
                CatchUp::Skipped { .. } => {
                    (self.past_the_ceiling(Short::Contended, CALL_PAYS), true)
                }
                CatchUp::Inert(Inert::RebuildState) => {
                    let unfinished = Error(format!("{UNFINISHED_REBUILD}{CALL_PAYS}"));
                    if self.holds_rebuild_lock {
                        return Err(unfinished);
                    }
                    (unfinished, true)
                }
                // An older fold rule; a call meeting no cursor turned direct above, and one
                // meeting a cursor of another log answered there.
                CatchUp::Inert(_) => return Err(Error(REBUILD_OWED.to_string())),
                CatchUp::Failed { error, .. } => return Err(Error(format!("{error}{CALL_PAYS}"))),
            };
            if self.past_ceiling(events) {
                return Err(short);
            }
            if waits {
                std::thread::sleep(busy);
            }
        }
    }

    /// Whether an appender of `events` has waited past its ceiling (spec 124, THE APPENDER): the
    /// stamp of its lowest own position is older now than [`Projector::with_lock_ceiling`]'s
    /// ceiling, [`super::FOLD_LOCK_CEILING`] unless a test injects another ([`older_than`]) - or it has no
    /// position to wait for.
    fn past_ceiling(&self, events: &[Event]) -> bool {
        let lowest = events.iter().min_by_key(|e| e.position);
        older_than(
            lowest.map(|e| e.recorded_at),
            self.lock_ceiling,
            SystemTime::now(),
        )
    }

    /// The not-folded error of an appender past its ceiling (spec 124, CAUSE TEXTS), what held it
    /// `short` spelled with the ceiling it held ([`held_for`]) and ending with its path's suffix
    /// `pays`.
    fn past_the_ceiling(&self, short: Short, pays: &str) -> Error {
        let held = held_for(self.lock_ceiling);
        Error(match short {
            Short::Contended => format!("graph.db's write lock stayed held past {held}{pays}"),
            Short::CatchingUp => {
                format!("graph.db's catch-up had not reached this event after {held}{pays}")
            }
        })
    }

    /// The interval an appender waits between two attempts (spec 124, THE APPENDER): one busy
    /// timeout of this file's connection, as the connection reads it.
    fn busy_interval(&self) -> Result<Duration, Error> {
        self.conn
            .lock()
            .unwrap()
            .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, u64>(0))
            .map(Duration::from_millis)
            .map_err(be)
    }
}

impl RecordFold for Projector {
    fn apply(&self, e: &Event, access: FoldAccess) -> Result<(), Error> {
        self.apply_batch(std::slice::from_ref(e), access)
    }

    /// Whether [`Projector::owed_because`] names any cause.
    fn rebuild_owed(&self) -> Result<bool, Error> {
        Ok(!self.owed_because()?.is_empty())
    }

    /// Fold a whole batch of events as THE APPENDER of them ([`Projector::guarded`], spec 124):
    /// refused on a file that owes its rebuild, and a batch that does not fold returns its cause
    /// and writes no mark. The result is IDENTICAL to folding each event with
    /// [`apply`](RecordFold::apply) in order - same per-position idempotency guard (`applied`),
    /// same fold - so batching alters CADENCE only, never the graph.
    ///
    /// Folded directly, the batch folds in ONE transaction (spec 49's batched-fold cadence): the
    /// store's transaction cost is paid ONCE for the whole file batch instead of once per event,
    /// which is the load-bearing fix for a cold `graph build` whose measured throughput was
    /// transaction-cadence bound. Atomic: a fold error rolls the whole batch back (the events are
    /// still durable in the log), never a half-applied batch - save that a batch one of whose
    /// positions the file already recorded passed over still commits its other positions, and
    /// then answers the first such position's cause ([`FrameError::Recorded`]).
    ///
    /// Folded by its calls ([`Projector::fold_by_calls`]), the batch folds in the calls'
    /// transactions, one per call, each a cut of a page that may hold other writers' positions:
    /// an event whose payload the judge rejects is passed over with [`super::log_position::PAYLOAD_REJECTED`] while the
    /// cut's other events commit. After the first of its calls after which one of the batch's own
    /// positions stands recorded passed over, by that call or an earlier fold, the batch answers
    /// the first such position's cause at once ([`own_standing`]): the cuts its calls folded by
    /// then are committed, and the batch's events past them are left for a later fold. Any other
    /// failure rolls back only its call's cut, the cuts before it committed.
    fn apply_batch(&self, events: &[Event], _access: FoldAccess) -> Result<(), Error> {
        self.guarded(events, |tx| match fold_new(tx, events, &self.project)? {
            Some(cause) => Err(FrameError::Recorded(cause)),
            None => Ok(()),
        })
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::super::log_position::FOLD_BATCH;
    use super::super::rebuild::stream_past;
    use super::super::test_support::{
        a_standing_tail, applied, applied_through, beside_another_log, catching_up, decision_at,
        decisions_at, decisions_through, folded_under_an_older_rule, impatient, live_governs,
        locked, logged, rebuild_as_setup_does, rejected_lesson_at, seeded_graph,
        the_ledger_owes_the_lost_fold_and_a_rebuild_pays_it, the_log_beside,
        the_unscoped_log_beside, without_a_cursor, CountedLog, Stand,
    };
    use super::super::FOLD_LOCK_CEILING;
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use std::path::Path;

    /// spec 49 criterion 2 (graph side): `apply_batch` folds a WHOLE batch in ONE call to the SAME
    /// graph that folding each event with `apply` would produce, and stays idempotent per position -
    /// so the batched-fold cadence changes only the transaction count, never the graph rows.
    #[test]
    fn apply_batch_folds_a_batch_equivalently_to_per_event_applies_and_is_idempotent() {
        let decision = |pos: u64, id: &str, path: &str| -> Event {
            let payload = serde_json::json!({ "id": id, "summary": "x", "governs": [path], "supersedes": "" });
            let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
            e.position = pos;
            e
        };
        let batch = vec![
            decision(1, "d1", "a.rs"),
            decision(2, "d2", "b.rs"),
            decision(3, "d3", "c.rs"),
        ];

        // Reference: fold each event one at a time.
        let per_event = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds_each(&per_event, &batch);

        // Batched: fold the whole slice in ONE call.
        let batched = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds(&batched, &batch);

        assert_eq!(
            live_governs(&batched).len(),
            3,
            "apply_batch folds all three decisions' GOVERNS edges in one call"
        );
        assert_eq!(
            live_governs(&batched),
            live_governs(&per_event),
            "apply_batch yields the SAME graph as folding each event with apply"
        );

        // Idempotent per position: re-applying the SAME batch at the same positions adds nothing.
        crate::test_support::folds(&batched, &batch);
        assert_eq!(
            live_governs(&batched).len(),
            3,
            "re-applying a batch at the same positions must not double any edge"
        );
    }

    /// spec 49 criterion 2 (graph side): `apply_batch` folding directly, on a projector handed no
    /// log, is ONE transaction - a fold error partway through rolls the WHOLE batch back, so it is
    /// never half-applied. This distinguishes the
    /// single-transaction override from a per-event loop (which would have committed the earlier
    /// events before the later one failed), pinning the batched cadence itself, not just its result.
    #[test]
    fn apply_batch_is_atomic_a_mid_batch_fold_error_rolls_the_whole_batch_back() {
        // A good decision, then a POISON event: a DecisionMade whose data is not valid JSON, so its
        // fold errors AFTER the good event has already folded WITHIN the same transaction.
        let good = {
            let payload = serde_json::json!({
                "id": "d1", "summary": "x", "governs": ["a.rs"], "supersedes": ""
            });
            let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
            e.position = 1;
            e
        };
        let poison = {
            let mut e = Event::new(TYPE_DECISION_MADE, crate::test_support::POISON.to_vec());
            e.position = 2;
            e
        };

        let p = Projector::open(":memory:", "test").unwrap();
        assert!(
            matches!(
                crate::test_support::fold_of(&p, &[good.clone(), poison]),
                crate::contextgraph::Fold::NotFolded(_)
            ),
            "a fold error must surface from apply_batch"
        );
        assert_eq!(
            live_governs(&p).len(),
            0,
            "the good event folded before the poison must be ROLLED BACK with the failed batch"
        );

        // The `applied` guard was rolled back too, so a retry re-folds the good event cleanly.
        crate::test_support::folds(&p, std::slice::from_ref(&good));
        assert_eq!(
            live_governs(&p).len(),
            1,
            "after the rollback the good event still folds on its own (its position was not consumed)"
        );
    }

    /// A batch that fails to fold into a current `graph.db` writes no mark (spec 124, THE
    /// APPENDER): the same projector and a fresh open owe nothing and the next fold is not
    /// refused, while the ledger misses the lost position below the one folded after it - so once
    /// the hole is older than the catch-up horizon, the seeding `rigger setup` runs finds the
    /// prefix violated and a rebuild from the log pays it, folding what was lost, and is then not
    /// owed again.
    #[test]
    fn a_failed_fold_into_a_current_file_writes_no_mark_and_a_rebuild_pays_its_old_hole() {
        use crate::contextgraph::Fold;
        let decision = |id: &str, file: &str, position: u64| {
            let payload = serde_json::json!({
                "id": id, "summary": "x", "governs": [file], "supersedes": ""
            });
            let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
            e.position = position;
            e
        };
        let mut poison = Event::new(TYPE_DECISION_MADE, crate::test_support::POISON.to_vec());
        poison.position = 2;
        let log = crate::test_support::backdated(&[
            decision("d1", "a.rs", 1),
            poison,
            decision("d3", "b.rs", 3),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let mark = crate::test_support::owed_mark_in(dir.path());

        let p = Projector::open(path, "test").unwrap();
        crate::test_support::folds(&p, &log[..1]);
        assert_eq!(
            (p.rebuild_owed().unwrap(), mark.exists()),
            (false, false),
            "a fold that succeeds owes nothing"
        );
        assert!(matches!(
            crate::test_support::fold_of(&p, &log[1..2]),
            Fold::NotFolded(_)
        ));
        assert_eq!(
            (
                p.rebuild_owed().unwrap(),
                mark.exists(),
                crate::test_support::fold_of(&p, &log[2..]),
                Projector::open(path, "test")
                    .unwrap()
                    .rebuild_owed()
                    .unwrap(),
            ),
            (false, false, Fold::Folded, false),
            "the failed fold writes no mark: neither the same projector nor a fresh open owes, and \
             the next fold is not refused"
        );
        drop(p);

        let rebuilt = rebuild_as_setup_does(path, &log);
        let p = Projector::open(path, "test").unwrap();
        assert_eq!(
            (rebuilt, mark.exists(), p.rebuild_owed().unwrap()),
            (true, false, false),
            "the rebuild pays the ledger's old hole, writing no mark"
        );
        let governed: Vec<String> = live_governs(&p).into_iter().map(|g| g.1).collect();
        assert_eq!(
            governed,
            vec!["a.rs".to_string(), "b.rs".to_string()],
            "the rebuilt file holds the event the refused fold lost"
        );
        assert_eq!(
            (applied_through(&p, 3), crate::test_support::caught_up_at(Path::new(path))),
            (vec![true; 3], Some(3)),
            "the rebuild records the event it passed over, so the ledger holds every position, and \
             seeds the cursor at its last"
        );
        drop(p);
        let again = Projector::open(path, "test")
            .unwrap()
            .rebuild(
                &locked(path),
                false,
                &mut |_, _| panic!("a paid rebuild reads nothing"),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(again, None, "a paid rebuild does not run again");
    }

    /// Spec 124, the direct fold's own-position answer when a batch holds two of its own positions
    /// already passed over, each with a different cause, beside one that folds: the batch commits
    /// the position that folds and answers the FIRST passed-over position's cause.
    #[test]
    fn a_direct_batch_meeting_two_passed_over_positions_answers_the_first_ones_cause() {
        use crate::contextgraph::Fold;
        let (_dir, path) = crate::test_support::temp_graph_db();
        let log = [
            crate::test_support::poisoned_decision_at(1),
            rejected_lesson_at(2),
            decision_at("d-folds", "g.rs", 3),
        ];
        assert_eq!(
            crate::test_support::rebuild_answer(&path, true, &mut |after, sink| stream_past(
                &log, after, 10, sink
            ),),
            crate::test_support::clean_rebuild()
        );
        let p = Projector::open(&path, "test").unwrap();
        let (first, second) = (
            crate::test_support::rejected_row(&log[0]),
            crate::test_support::rejected_row(&log[1]),
        );
        let batch = [
            log[0].clone(),
            log[1].clone(),
            decision_at("d-commits", "h.rs", 4),
        ];
        assert_eq!(
            (
                crate::test_support::passed_over_rows(&path),
                crate::test_support::fold_of(&p, &batch),
                applied(&p, 4),
            ),
            (
                vec![first.clone(), second],
                Fold::NotFolded(crate::test_support::graph_error(&first.1)),
                true,
            ),
            "the batch answers the first of its passed-over positions' causes and commits the rest"
        );
    }

    /// A batch another writer's write lock holds off a current `graph.db` past its ceiling writes
    /// no mark (spec 124, THE APPENDER): the fold answers the write-lock text, no process holds
    /// the debt, and the file itself carries it in its ledger, which misses the lost position
    /// below the next batch's - so it outlives the process, and once the hole is older than the
    /// catch-up horizon the seeding `rigger setup` runs finds the prefix violated and its rebuild
    /// pays it. Its events name no stream, so the text carries no suffix (CAUSE TEXTS).
    #[test]
    fn a_fold_lost_past_its_ceiling_writes_no_mark_and_is_owed_by_the_ledger_alone() {
        use crate::contextgraph::Fold;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let path = path.to_str().unwrap();
        let mark = crate::test_support::owed_mark_in(dir.path());
        let log = decisions_through(3);
        let p = Projector::open(path, "test")
            .unwrap()
            .with_lock_ceiling(Duration::ZERO);
        crate::test_support::folds(&p, &log[..1]);
        impatient(&p);
        let folded = crate::test_support::with_graph_locked(Path::new(path), || {
            crate::test_support::fold_of(&p, &log[1..])
        });
        assert_eq!(
            (folded, p.owed_because().unwrap(), mark.exists()),
            (
                Fold::NotFolded(crate::test_support::graph_error(&held_past_a_zero_ceiling())),
                Vec::<&str>::new(),
                false,
            ),
            "the fold answers the write-lock text past its ceiling, and nothing records the loss"
        );
        crate::test_support::folds(&p, &log[2..]);
        drop(p);
        the_ledger_owes_the_lost_fold_and_a_rebuild_pays_it(
            path,
            &crate::test_support::backdated(&log),
            2,
        );
    }

    /// `events` appended to the run stream of the project `test` in the log beside the graph file
    /// at `path` ([`logged`]), read back as the copies their appender folds: each with the position
    /// and the stream the log gave it.
    fn appended_copies(path: &str, events: &[Event]) -> Vec<Event> {
        logged(&*the_unscoped_log_beside(path)().unwrap(), events);
        let page = the_log_beside(path)()
            .unwrap()
            .read_all_page(0, &crate::eventstore::Filter::default(), 4096)
            .unwrap();
        page[page.len() - events.len()..].to_vec()
    }

    /// Whether the appender of `copies` answered past `ceiling`: the clock has run longer than it
    /// since the store stamped the lowest of them, the instant the appender's ceiling counts from
    /// (spec 124, THE APPENDER).
    fn answered_past(copies: &[Event], ceiling: Duration) -> bool {
        SystemTime::now()
            .duration_since(copies[0].recorded_at)
            .unwrap()
            > ceiling
    }

    /// The appender's copies a case builds beside the graph file at its path.
    type Copies = fn(&str) -> Vec<Event>;

    /// A decision at position 1 appended to the log beside the graph file at `path`, read back as
    /// its appender's copy ([`appended_copies`]).
    fn one_decision(path: &str) -> Vec<Event> {
        appended_copies(path, &decisions_at([1]))
    }

    /// The copy of the last of decisions at 1 through one past [`FOLD_BATCH`] appended to the log
    /// beside the graph file at `path` ([`appended_copies`]): a first call advances a whole batch
    /// and stops short of it.
    fn beyond_one_batch(path: &str) -> Vec<Event> {
        appended_copies(path, &decisions_at(1..=FOLD_BATCH as u64 + 1))[FOLD_BATCH..].to_vec()
    }

    /// A copy of the run stream at position 1 the log beside the graph file never received, so
    /// every call meets the log's head below it.
    fn beyond_the_log_s_head(_: &str) -> Vec<Event> {
        let mut copy = decision_at("d1", "a.rs", 1);
        copy.stream = rigger_domain::run::STREAM.to_string();
        copy.recorded_at = SystemTime::now();
        vec![copy]
    }

    /// The copy of a decision at position 1 ([`one_decision`]) of a graph file at `path` holding
    /// the cursor a swapped-in rebuild's tail is owed past ([`a_standing_tail`]).
    fn behind_a_standing_tail(path: &str) -> Vec<Event> {
        a_standing_tail(path);
        one_decision(path)
    }

    /// The appender's one copy: the event `at` builds at position 1 - a decision whose payload the
    /// judge rejects - appended to the log
    /// beside the graph file at `path` and read back ([`appended_copies`]).
    fn own_copy(path: &str, at: fn(u64) -> Event) -> Vec<Event> {
        appended_copies(path, &[at(1)])
    }

    /// How a case's appender folds its copies through its projector, given the graph file's path.
    type Folding = fn(&str, &Projector, &[Event]) -> crate::contextgraph::Fold;

    /// The appender's fold of its copies through its projector, nothing else acting on the file.
    fn alone(_: &str, p: &Projector, copies: &[Event]) -> crate::contextgraph::Fold {
        crate::test_support::fold_of(p, copies)
    }

    /// The cause a fold answers past a zero ceiling (`with_lock_ceiling(Duration::ZERO)`) while
    /// another writer holds the write lock ([`lock_held_past`](crate::test_support::lock_held_past)).
    fn held_past_a_zero_ceiling() -> String {
        crate::test_support::lock_held_past("0 s")
    }

    /// Spec 124, CAUSE TEXTS: a ceiling reads in whole minutes at or above one minute and in whole
    /// seconds below it, each rounded down.
    #[test]
    fn a_ceiling_reads_in_whole_minutes_from_one_minute_and_in_whole_seconds_below() {
        let reads = [
            0, 999, 1_000, 59_999, 60_000, 61_000, 119_999, 120_000, 600_000,
        ]
        .map(|millis| held_for(Duration::from_millis(millis)));
        assert_eq!(
            reads,
            ["0 s", "0 s", "1 s", "59 s", "1 min", "1 min", "1 min", "2 min", "10 min"],
            "whole seconds below a minute, whole minutes from one"
        );
    }

    /// Spec 124, THE APPENDER: the write-lock fixture holds another writer's lock past the busy
    /// timeout a projector's connection waits on it, the interval its appender waits between
    /// calls, and inside the appender's ceiling.
    #[test]
    fn the_write_lock_fixture_holds_past_the_busy_timeout_and_inside_the_ceiling() {
        let (_dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test").unwrap();
        let busy: u64 = p
            .conn
            .lock()
            .unwrap()
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        let held = crate::test_support::HELD_PAST_THE_BUSY_TIMEOUT;
        assert_eq!(
            (held > Duration::from_millis(busy), held < FOLD_LOCK_CEILING),
            (true, true),
            "the fixture holds the lock past the busy timeout and inside the ceiling"
        );
    }

    /// Spec 124, THE APPENDER and CAUSE TEXTS: an appender another writer's write lock holds off
    /// past its ceiling returns not-folded with the write-lock text, its own positions unfolded and
    /// no mark written, the text ending with its path's suffix: after its call, on a file carrying
    /// `caught_up` through a projector handed the log, the call-run suffix; in place of its direct
    /// fold's retried open, on a file without the cursor or through a projector handed no log, the
    /// direct suffix; and for copies not all of the run stream - one naming no stream beside one of
    /// it - folded directly whatever the file carries, none.
    #[test]
    fn an_appender_held_off_past_its_ceiling_answers_the_write_lock_text_and_marks_nothing() {
        use crate::contextgraph::Fold;
        use crate::test_support::{graph_error, lost_by_calls, lost_fold, SETUP_PAYS};
        let reason = held_past_a_zero_ceiling();
        let held = graph_error(&reason);
        // Each case: what stands in the file, whether the projector is handed the log, whether both
        // the appender's copies keep the stream the log gave them - else the first names none - and
        // what its fold answers.
        let cases: [(&str, &[Stand], bool, bool, String); 4] = [
            ("a call", &[], true, true, lost_by_calls(&reason)),
            (
                "a direct fold on a file without the cursor",
                &[without_a_cursor],
                true,
                true,
                lost_fold(&held, SETUP_PAYS),
            ),
            (
                "a direct fold through a projector handed no log",
                &[],
                false,
                true,
                lost_fold(&held, SETUP_PAYS),
            ),
            (
                "a direct fold of copies one of which names no stream",
                &[],
                true,
                false,
                held.clone(),
            ),
        ];
        for (case, stands, handed, streamed, text) in cases {
            let (_dir, path, p) = seeded_graph();
            for stand in stands {
                stand(&path);
            }
            let mut copies = appended_copies(&path, &decisions_at([1, 2]));
            if !streamed {
                copies[0].stream.clear();
            }
            let p = match handed {
                true => p.with_log(the_log_beside(&path)),
                false => p,
            }
            .with_lock_ceiling(Duration::ZERO);
            impatient(&p);
            let folded = crate::test_support::with_graph_locked(Path::new(&path), || {
                crate::test_support::fold_of(&p, &copies)
            });
            assert_eq!(
                (
                    folded,
                    applied_through(&p, 2),
                    crate::test_support::mark_stands_beside(Path::new(&path))
                ),
                (Fold::NotFolded(text), vec![false, false], false),
                "{case}: the write-lock text with its path's suffix, nothing folded and no mark"
            );
        }
    }

    /// Spec 124, THE APPENDER and CAUSE TEXTS: past its ceiling an appender still short of the
    /// cursor returns not-folded with the cause of its last call and the call-run suffix: after a
    /// call that advanced short of its position, or one that met the log's head below it, the
    /// catch-up text; after one the file's rebuild state held inert, the unfinished-rebuild text.
    /// None writes the mark.
    #[test]
    fn past_its_ceiling_an_appender_answers_the_cause_of_its_last_call() {
        use crate::contextgraph::Fold;
        use crate::test_support::lost_by_calls;
        let short = lost_by_calls(&crate::test_support::catch_up_short_after("0 s"));
        // Each case: the appender's copies, given the graph file's path, and what its fold answers.
        type Case = (&'static str, Copies, String);
        let cases: [Case; 3] = [
            (
                "a call that advanced short of it",
                beyond_one_batch,
                short.clone(),
            ),
            (
                "a call that met the log's head below it",
                beyond_the_log_s_head,
                short,
            ),
            (
                "a call the file's rebuild state held inert",
                behind_a_standing_tail,
                lost_by_calls(crate::test_support::UNFINISHED_REBUILD),
            ),
        ];
        for (case, copies, text) in cases {
            let (_dir, path, p) = seeded_graph();
            let copies = copies(&path);
            let p = p
                .with_log(the_log_beside(&path))
                .with_lock_ceiling(Duration::ZERO);
            assert_eq!(
                (
                    crate::test_support::fold_of(&p, &copies),
                    applied(&p, copies[0].position),
                    crate::test_support::mark_stands_beside(Path::new(&path)),
                ),
                (Fold::NotFolded(text), false, false),
                "{case}: the last call's cause with the call-run suffix, nothing folded, no mark"
            );
        }
    }

    /// Spec 124, THE APPENDER and CAUSE TEXTS: an appender returns at once, inside its ceiling,
    /// when a call fails at a position other than its own, with the call's error and
    /// the call-run suffix; when a call meets an older fold rule another writer stamped, with the
    /// refusal of a file that owes its rebuild; when a call meets a cursor recorded beside another
    /// log, with the refusal naming the lost fold, folding nothing, before the success test, which
    /// would read that log's prefix as its own; and when its own position is passed over by its
    /// call, or was
    /// recorded passed over before its direct fold on a file without the cursor, with the cause it
    /// was passed over for and no suffix. None writes the mark.
    #[test]
    fn an_appender_returns_at_once_on_a_foreign_failure_an_owed_rebuild_or_its_position_passed_over(
    ) {
        use crate::contextgraph::Fold;
        use crate::test_support::{graph_error, lost_by_calls};
        // Each case: the appender's copies and its projector, given the graph file's path, its
        // log and the projector handed that log; and what its fold answers, given the copies.
        type Handed = fn(&str, &CountedLog, Projector) -> (Vec<Event>, Projector);
        type Answer = fn(&[Event]) -> Fold;
        // The cause the judge passed the appender's one copy over for, with no suffix.
        let passed_over: Answer = |copies| {
            let (_, cause) = crate::test_support::rejected_row(&copies[0]);
            Fold::NotFolded(graph_error(&cause))
        };
        // The refusal of a file whose cursor records another log, naming the fold it lost.
        let lost_fold_refusal: Answer =
            |_| Fold::NotFolded(graph_error(crate::contextgraph::REBUILD_OWED_FOR_LOST_FOLD));
        let cases: [(&str, Handed, Answer); 6] = [
            (
                "a foreign record failing its call",
                |path, _, p| {
                    let copies = appended_copies(
                        path,
                        &[
                            decision_at(crate::test_support::D_BOOM, "b.rs", 1),
                            decision_at("d2", "a.rs", 2),
                        ],
                    );
                    crate::test_support::the_disk_gives_out_at_d_boom(Path::new(path));
                    (copies[1..].to_vec(), p)
                },
                |_| Fold::NotFolded(lost_by_calls(crate::test_support::DISK_GAVE_OUT)),
            ),
            (
                "an older fold rule stamped under the call",
                |path, log, p| {
                    let copies = one_decision(path);
                    let standing = path.to_string();
                    log.after_call(0, move |_| folded_under_an_older_rule(&standing));
                    (copies, p)
                },
                |_| crate::test_support::owed_refusal(),
            ),
            (
                "a cursor recorded beside another log below its own position",
                |path, _, p| {
                    let copies = one_decision(path);
                    beside_another_log(path);
                    (copies, p)
                },
                lost_fold_refusal,
            ),
            (
                "a cursor recorded beside another log at its own position",
                |path, _, p| {
                    let copies = one_decision(path);
                    crate::test_support::move_the_cursor(Path::new(path), 1);
                    beside_another_log(path);
                    (copies, p)
                },
                lost_fold_refusal,
            ),
            (
                "its own position passed over by its call",
                |path, _, p| (own_copy(path, crate::test_support::poisoned_decision_at), p),
                passed_over,
            ),
            (
                "its own position recorded passed over before its direct fold",
                |path, _, p| {
                    let copies = own_copy(path, crate::test_support::poisoned_decision_at);
                    p.catch_up().unwrap();
                    without_a_cursor(path);
                    (copies, p)
                },
                passed_over,
            ),
        ];
        let ceiling = Duration::from_secs(30);
        for (case, handed, answer) in cases {
            let (_dir, path, p, log) = catching_up();
            let (copies, p) = handed(&path, &log, p.with_lock_ceiling(ceiling));
            assert_eq!(
                (
                    crate::test_support::fold_of(&p, &copies),
                    answered_past(&copies, ceiling),
                    crate::test_support::mark_stands_beside(Path::new(&path)),
                ),
                (answer(&copies), false, false),
                "{case}: answered at once, inside the ceiling, writing no mark"
            );
        }
    }

    /// Spec 124, THE APPENDER: an appender meeting its file's rebuild state waits it out under its
    /// ceiling, unless its own process holds that file's rebuild lock - the tell
    /// [`Projector::with_rebuild_lock`] records - when it returns at once, since only that
    /// process's tail folds the event; either way it answers the unfinished-rebuild text and the
    /// call-run suffix, writing no mark. Another file's lock, or none, records nothing.
    #[test]
    fn an_appender_meeting_rebuild_state_returns_at_once_only_holding_its_file_s_rebuild_lock() {
        use crate::contextgraph::Fold;
        use crate::test_support::{lost_by_calls, UNFINISHED_REBUILD};
        // Each case: the graph file whose rebuild lock the projector is handed, given its own
        // file's path, or none; its ceiling; and whether it answers past that ceiling.
        type Locked = fn(&str) -> Option<String>;
        let cases: [(&str, Locked, Duration, bool); 3] = [
            (
                "its own file's lock",
                |path| Some(path.to_string()),
                Duration::from_secs(30),
                false,
            ),
            (
                "another file's lock",
                |path| Some(format!("{path}.other")),
                Duration::from_secs(1),
                true,
            ),
            ("no lock", |_| None, Duration::from_secs(1), true),
        ];
        for (case, locked, ceiling, past) in cases {
            let (_dir, path, p) = seeded_graph();
            let copies = behind_a_standing_tail(&path);
            let held = locked(&path).map(|file| Projector::lock_rebuild(&file).unwrap());
            let p = p
                .with_log(the_log_beside(&path))
                .with_lock_ceiling(ceiling)
                .with_rebuild_lock(held.as_ref());
            impatient(&p);
            assert_eq!(
                (
                    crate::test_support::fold_of(&p, &copies),
                    answered_past(&copies, ceiling),
                    crate::test_support::mark_stands_beside(Path::new(&path)),
                ),
                (
                    Fold::NotFolded(lost_by_calls(UNFINISHED_REBUILD)),
                    past,
                    false,
                ),
                "{case}: the unfinished-rebuild text, past the ceiling only when waited out"
            );
        }
    }

    /// Spec 124, THE APPENDER: an appender's own positions fold - on a file carrying `caught_up`
    /// through a projector handed the log, by its call, the cursor moved past them, even with its
    /// ceiling already passed, since the success test reads before the ceiling; on a file a
    /// seeding gives the cursor while the direct fold's first open waits on the seeding's write
    /// lock, by its call too, since that open reads the cursor again under the lock; on a file
    /// whose cursor another writer dropped under that call, and on one without it, by its direct
    /// fold - and no mark is written.
    #[test]
    fn an_appender_s_positions_fold_by_its_call_or_directly_where_the_file_has_no_cursor() {
        use crate::contextgraph::Fold;
        // Each case: what stands in the file before the fold, what stands in it the moment the
        // call reads the log, the appender's ceiling, how it folds, and where the cursor stands
        // after the fold.
        type Stands = &'static [Stand];
        type Case = (&'static str, Stands, Stands, Duration, Folding, Option<u64>);
        let cases: [Case; 5] = [
            ("its call", &[], &[], FOLD_LOCK_CEILING, alone, Some(1)),
            (
                "its call with its ceiling already passed",
                &[],
                &[],
                Duration::ZERO,
                alone,
                Some(1),
            ),
            (
                "its call once a seeding lands under its direct fold's first open",
                &[without_a_cursor],
                &[],
                FOLD_LOCK_CEILING,
                // The seeding takes the write lock before the fold starts and commits a fifth of
                // the busy timeout later, inside the wait of the direct fold's first open.
                |path, p, copies| {
                    crate::test_support::under_a_seedings_lock(
                        || Projector::open(path, "test").unwrap(),
                        &[],
                        p.busy_interval().unwrap() / 5,
                        || crate::test_support::fold_of(p, copies),
                    )
                },
                Some(1),
            ),
            (
                "its direct fold once the cursor is dropped under its call",
                &[],
                &[without_a_cursor],
                FOLD_LOCK_CEILING,
                alone,
                None,
            ),
            (
                "its direct fold on a file without the cursor",
                &[without_a_cursor],
                &[],
                FOLD_LOCK_CEILING,
                alone,
                None,
            ),
        ];
        for (case, before, under, ceiling, folding, cursor) in cases {
            let (_dir, path, p, log) = catching_up();
            let p = p.with_lock_ceiling(ceiling);
            for stand in before {
                stand(&path);
            }
            let standing = path.clone();
            log.after_call(0, move |_| {
                for stand in under {
                    stand(&standing);
                }
            });
            let copies = one_decision(&path);
            assert_eq!(
                (
                    folding(&path, &p, &copies),
                    applied(&p, 1),
                    crate::test_support::caught_up_at(Path::new(&path)),
                    crate::test_support::mark_stands_beside(Path::new(&path)),
                ),
                (Fold::Folded, true, cursor, false),
                "{case}: folded, the cursor where it stands, no mark"
            );
        }
    }

    /// Spec 124, THE APPENDER: an appender's ceiling counts from the stamp of its lowest own
    /// position, wherever among its events that position comes and whatever the others' stamps;
    /// an appender with no position to wait for is past it.
    #[test]
    fn an_appender_s_ceiling_counts_from_the_stamp_of_its_lowest_own_position() {
        let ceiling = Duration::from_secs(60);
        let (_dir, path) = crate::test_support::temp_graph_db();
        let p = Projector::open(&path, "test")
            .unwrap()
            .with_lock_ceiling(ceiling);
        let (now, young, old) = (SystemTime::now(), Duration::ZERO, ceiling * 2);
        // Each case: how long before now each own position was stamped, in the order the
        // appender's events come in, and whether the appender is past its ceiling.
        type Ages<'a> = &'a [(u64, Duration)];
        let cases: [(&str, Ages<'_>, bool); 4] = [
            (
                "its lowest position, between the others, older than the ceiling",
                &[(2, young), (1, old), (3, young)],
                true,
            ),
            (
                "only its first position older than it",
                &[(2, old), (1, young), (3, young)],
                false,
            ),
            (
                "only its last position older than it",
                &[(2, young), (1, young), (3, old)],
                false,
            ),
            ("no position to wait for", &[], true),
        ];
        for (case, ages, past) in cases {
            let events: Vec<Event> = ages
                .iter()
                .flat_map(|&(at, age)| {
                    crate::test_support::restamped(&decisions_at([at]), |_| now - age)
                })
                .collect();
            assert_eq!(
                p.past_ceiling(&events),
                past,
                "{case}: whether the appender is past its ceiling"
            );
        }
    }

    /// Spec 124, THE APPENDER: an appender with no own position to wait for ends its calls
    /// folded after the first, since nothing of its stands above the cursor.
    #[test]
    fn an_appender_with_no_own_position_ends_its_calls_folded_after_the_first() {
        let (_dir, _path, p, _log) = catching_up();
        assert_eq!(
            p.fold_by_calls(&[], Duration::ZERO).map_err(|e| e.0),
            Ok(true),
            "folded by its calls, with no position to wait for"
        );
    }

    /// Spec 124, THE APPENDER: an appender waits between two attempts only after one that did
    /// not advance, its connection's lock released through the wait. A call that advanced is
    /// followed by the next at once; one that met the log's head below the appender's position,
    /// one another writer's write lock skipped and one the file's rebuild state held inert are
    /// each followed by one busy interval of the connection, as is
    /// a direct fold's open that met that write lock past the busy timeout - and another user of
    /// the projector asking for the connection halfway through the appender's last wait takes it
    /// at once.
    #[test]
    fn an_appender_waits_a_busy_interval_with_its_connection_released_after_each_attempt_that_did_not_advance(
    ) {
        use crate::contextgraph::Fold;
        use crate::test_support::lost_by_calls;
        /// What an appender of the copies `copies` builds answers, folded by `folding` under the
        /// ceiling `ceiling`; the whole busy intervals of its connection its fold took; and
        /// whether another user of the projector, asking for the connection halfway through the
        /// last of the `intervals` the fold is to take - in each case a wait of the appender's -
        /// was kept waiting a quarter of one.
        fn waited(
            copies: Copies,
            folding: Folding,
            ceiling: Duration,
            intervals: u32,
        ) -> (Fold, u32, bool) {
            let (_dir, path, p, _log) = catching_up();
            let copies = copies(&path);
            let p = p.with_lock_ceiling(ceiling);
            let busy = p.busy_interval().unwrap();
            std::thread::scope(|scope| {
                let asker = scope.spawn(|| {
                    if intervals == 0 {
                        return false;
                    }
                    std::thread::sleep(busy * (2 * intervals - 1) / 2);
                    let asked = std::time::Instant::now();
                    drop(p.conn.lock().unwrap());
                    asked.elapsed() >= busy / 4
                });
                let started = std::time::Instant::now();
                let folded = folding(&path, &p, &copies);
                let took = started.elapsed().as_millis() / busy.as_millis();
                (folded, u32::try_from(took).unwrap(), asker.join().unwrap())
            })
        }
        let locked: Folding = |path, p, copies| {
            crate::test_support::with_graph_locked_for(Path::new(path), || {
                crate::test_support::fold_of(p, copies)
            })
        };
        let without_one: Copies = |path| {
            without_a_cursor(path);
            one_decision(path)
        };
        // Each case: the appender's copies, given the graph file's path; how it folds them; its
        // ceiling; what its fold answers; and the whole busy intervals its fold takes - one for
        // each wait, and one for each attempt that met the write lock, since such an attempt
        // waits the connection's busy timeout before it gives up.
        type Case = (&'static str, Copies, Folding, Duration, Fold, u32);
        let cases: [Case; 5] = [
            (
                "a call that advanced short of it",
                beyond_one_batch,
                alone,
                FOLD_LOCK_CEILING,
                Fold::Folded,
                0,
            ),
            (
                "a call that met the log's head below it",
                beyond_the_log_s_head,
                alone,
                Duration::from_secs(1),
                Fold::NotFolded(lost_by_calls(&crate::test_support::catch_up_short_after(
                    "1 s",
                ))),
                1,
            ),
            (
                "a call another writer's write lock skipped",
                one_decision,
                locked,
                FOLD_LOCK_CEILING,
                Fold::Folded,
                2,
            ),
            (
                "a call the file's rebuild state held inert",
                behind_a_standing_tail,
                alone,
                Duration::from_secs(1),
                Fold::NotFolded(lost_by_calls(crate::test_support::UNFINISHED_REBUILD)),
                1,
            ),
            (
                "a direct fold's open past another writer's write lock",
                without_one,
                locked,
                FOLD_LOCK_CEILING,
                Fold::Folded,
                2,
            ),
        ];
        // The cases run side by side, each on its own file, since each waits whole busy timeouts.
        let observed: Vec<_> = std::thread::scope(|scope| {
            let running = cases.map(|(case, copies, folding, ceiling, answer, intervals)| {
                let run = scope.spawn(move || waited(copies, folding, ceiling, intervals));
                (case, answer, intervals, run)
            });
            running
                .into_iter()
                .map(|(case, answer, intervals, run)| {
                    (case, answer, intervals, run.join().unwrap())
                })
                .collect()
        });
        for (case, answer, intervals, observed) in observed {
            assert_eq!(
                observed,
                (answer, intervals, false),
                "{case}: the answer, the whole busy intervals the fold took, and the connection's \
                 lock free inside the last wait"
            );
        }
    }
}
