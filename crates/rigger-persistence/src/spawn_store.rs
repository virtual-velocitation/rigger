//! The tests of [`rigger_domain::spawn_store`] over a real store.

pub use rigger_domain::spawn_store::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::{Direction, Error, Event, EventStore, ExpectedRevision, Position};
    use crate::run::STREAM;
    use crate::spawn::{
        is_recorded, recorded, result_of, step_result, SpawnEvent, SpawnRequest, SpawnResult,
        ROLE_IMPLEMENTER, TYPE_SPAWN_RESULT,
    };

    #[test]
    fn parking_persists_the_request_and_it_folds_back_from_the_log() {
        let store = Store::open(":memory:").unwrap();
        let req = SpawnRequest {
            model: "sonnet".into(),
            blast_radius: vec!["a.rs".into()],
            ..crate::spawn::test_request("u", "implement", ROLE_IMPLEMENTER, 0, "do it")
        };

        park_in_run(&store, &req, "", "").unwrap();

        // The parked request is a durable fact on the run stream and reads back
        // identically - the persistence the replay driver relies on.
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let recorded = recorded(&events).unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[&req.id], req);
        assert!(is_recorded(&events, &req.id));
        assert!(!is_recorded(&events, "u/implementer#1"));
    }

    /// A park records the scratch root it stamps the spawn's marker under beside the run
    /// id, and the root reads back by spawn id; an empty root records none (spec 101).
    #[test]
    fn parking_records_the_marker_root_beside_the_run_id_and_an_empty_one_records_none() {
        let store = Store::open(":memory:").unwrap();
        let rooted = crate::spawn::test_request("a", "implement", ROLE_IMPLEMENTER, 0, "a");
        let rootless = crate::spawn::test_request("b", "implement", ROLE_IMPLEMENTER, 0, "b");
        park_in_run(&store, &rooted, "r1", "/scratch/root").unwrap();
        park_in_run(&store, &rootless, "r1", "").unwrap();

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let meta = |i: usize, key: &str| events[i].meta.get(key).cloned();
        assert_eq!(meta(0, crate::run::META_RUN_ID).as_deref(), Some("r1"));
        assert_eq!(
            meta(0, crate::spawn::META_MARKER_ROOT).as_deref(),
            Some("/scratch/root")
        );
        assert_eq!(meta(1, crate::spawn::META_MARKER_ROOT), None);
        assert_eq!(
            crate::spawn::marker_roots(&events).unwrap(),
            std::collections::BTreeMap::from([(rooted.id, "/scratch/root".to_string())])
        );
    }

    #[test]
    fn recording_a_result_persists_it_and_result_of_reads_it_back() {
        let store = Store::open(":memory:").unwrap();
        // No result yet -> the spawn is still parked at the frontier.
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert!(result_of(&events, "u/implementer#0").unwrap().is_none());

        record_result(&store, &SpawnResult::ok("u/implementer#0", "done")).unwrap();

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let got = result_of(&events, "u/implementer#0").unwrap().unwrap();
        assert_eq!(got.output, "done");
        // A different id has no result of its own.
        assert!(result_of(&events, "u/implementer#1").unwrap().is_none());
    }

    #[test]
    fn record_result_if_absent_records_only_when_no_result_exists() {
        // The absent-only write: with no result yet it records, returning the new position,
        // and `result_of` reads it back.
        let store = Store::open(":memory:").unwrap();
        let pos =
            record_result_if_absent(&store, &SpawnResult::ok("u/implementer#0", "done")).unwrap();
        assert!(pos.is_some(), "an absent result must be recorded");

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let got = result_of(&events, "u/implementer#0").unwrap().unwrap();
        assert_eq!(got.output, "done");
    }

    #[test]
    fn record_result_if_absent_is_a_noop_that_never_clobbers_an_existing_result() {
        // The anti-clobber invariant an absent-only writer relies on: once a worker has
        // self-reported, a later absent-only write (here a died-worker failure) records
        // NOTHING and leaves the self-report standing, in ONE atomic step so no self-report
        // can land in the check-then-record gap.
        let store = Store::open(":memory:").unwrap();
        record_result(&store, &SpawnResult::ok("u/implementer#0", "self-reported")).unwrap();

        assert_the_courier_error_never_clobbers_the_self_report(
            &store,
            "died without reporting",
            [
                "an already-recorded result must not be re-recorded (return None)",
                "the absent-only no-op must append no second result event",
                "the self-reported success must stand un-clobbered",
            ],
        );
    }

    /// Fires an absent-only died-worker failure (`courier_error`) for `u/implementer#0` over
    /// a `store` where that spawn's own `self-reported` success has landed, and asserts the
    /// write is a no-op: it records nothing (`why[0]`), the stream
    /// carries exactly one result (`why[1]`), and the self-report stands (`why[2]`).
    fn assert_the_courier_error_never_clobbers_the_self_report(
        store: &dyn EventStore,
        courier_error: &str,
        why: [&str; 3],
    ) {
        let skipped = record_result_if_absent(
            store,
            &SpawnResult::failed("u/implementer#0", courier_error),
        )
        .unwrap();
        assert!(skipped.is_none(), "{}", why[0]);

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let results = events
            .iter()
            .filter(|e| e.type_ == TYPE_SPAWN_RESULT)
            .count();
        assert_eq!(results, 1, "{}", why[1]);
        let got = result_of(&events, "u/implementer#0").unwrap().unwrap();
        assert!(!got.is_error(), "{}", why[2]);
        assert_eq!(got.output, "self-reported");
    }

    /// A store wrapper that simulates a CONCURRENT writer committing in the window
    /// between a result write's read of the run and its compare-and-append:
    /// on the FIRST append it slips `racing` onto the stream (under `Any`, so it always
    /// lands and advances the head), which makes the caller's revision-pinned append
    /// CONFLICT. This drives the `Err(Error::Conflict) => continue` retry arm
    /// DETERMINISTICALLY every run - the arm that IS the "records atomically" guarantee,
    /// which a purely sequential test never reaches. Every other method delegates
    /// straight through to the real store.
    struct RaceOnFirstAppend {
        inner: Store,
        racing: std::sync::Mutex<Option<Event>>,
    }

    impl RaceOnFirstAppend {
        fn new(inner: Store, racing: Event) -> Self {
            Self {
                inner,
                racing: std::sync::Mutex::new(Some(racing)),
            }
        }
    }

    impl EventStore for RaceOnFirstAppend {
        fn append(
            &self,
            stream: &str,
            expected: ExpectedRevision,
            events: &[Event],
        ) -> Result<crate::eventstore::Appended, Error> {
            // The concurrent writer: land it once, just before the caller's first
            // append, so the stream head moves under the caller's pinned expectation
            // and the real store returns a genuine Conflict.
            if let Some(ev) = self.racing.lock().unwrap().take() {
                self.inner
                    .append(stream, ExpectedRevision::Any, std::slice::from_ref(&ev))?;
            }
            self.inner.append(stream, expected, events)
        }

        crate::delegate_event_store_reads!();
    }

    #[test]
    fn record_result_if_absent_retries_when_a_racing_append_conflicts() {
        // A DIFFERENT writer commits between our read and our compare-and-append, so the
        // revision-pinned append CONFLICTS. The retry loop must re-read, re-decide, and -
        // since THIS id still has no result - land it exactly once. Recording the absent
        // result over a moving stream is the whole point of the loop; if the
        // `Err(Conflict) => continue` arm is dropped (e.g. replaced by a panic or an
        // early return) this test fails.
        let inner = Store::open(":memory:").unwrap();
        // The racing writer records some OTHER unit's result (an unrelated concurrent
        // courier), so after the conflict our id is still absent and must be recorded.
        let racing = SpawnResult::ok("other/implementer#0", "unrelated")
            .to_event()
            .unwrap();
        let store = RaceOnFirstAppend::new(inner, racing);

        let pos =
            record_result_if_absent(&store, &SpawnResult::ok("u/implementer#0", "done")).unwrap();
        assert!(
            pos.is_some(),
            "the racing append forced a conflict; the retry must still record the absent result"
        );

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        // Exactly one result for OUR id - recorded once, not duplicated by the retry.
        let ours = events
            .iter()
            .filter(|e| e.type_ == TYPE_SPAWN_RESULT)
            .filter_map(|e| SpawnResult::from_event(e).ok())
            .filter(|r| r.id == "u/implementer#0")
            .count();
        assert_eq!(ours, 1, "the retry must record our result exactly once");
        assert_eq!(
            result_of(&events, "u/implementer#0")
                .unwrap()
                .unwrap()
                .output,
            "done"
        );
        // The concurrent writer's unrelated record survives alongside it (nothing lost).
        assert!(
            result_of(&events, "other/implementer#0").unwrap().is_some(),
            "the concurrent writer's record must survive the retry"
        );
    }

    /// A DERIVED EVENT AT THE HEAD (spec 101): the run read never materializes a derived event,
    /// so on a stream whose newest events are derived the append is first pinned below the head;
    /// the conflict names the head, the results recorded since the pin are re-read by type, and
    /// the result lands exactly once - costing the run read plus one typed read of the results,
    /// never a read of the whole stream.
    #[test]
    fn record_result_if_absent_records_past_a_derived_head_reading_only_the_run_and_the_results() {
        use crate::test_support::{ev, insert_pre_ledger_rows, CountedRead, ReadCountingStore};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let inner = Store::open(db.to_str().unwrap()).unwrap();
        insert_pre_ledger_rows(
            &db,
            STREAM,
            &[
                ev("UnitStarted", r#"{"id":"u"}"#),
                ev("EdgeInferred", "{}"),
                ev("EdgeInferred", "{}"),
            ],
        );
        let store = ReadCountingStore::new(&inner);
        let pos =
            record_result_if_absent(&store, &SpawnResult::ok("u/implementer#0", "done")).unwrap();
        assert_eq!(pos, Some(4), "recorded once, after the derived head");
        let names = |types: &[&str]| types.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        assert_eq!(
            store.reads(),
            [
                CountedRead::LastPosition {
                    stream: STREAM.to_string(),
                    event_type: "RunStarted".to_string(),
                },
                CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 0,
                    only: false,
                    types: names(&rigger_domain::retention::PERCEPTION_TYPES),
                    materialized: 1,
                },
                CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 0,
                    only: true,
                    types: names(&[TYPE_SPAWN_RESULT]),
                    materialized: 0,
                },
            ]
        );
        let events = inner.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            result_of(&events, "u/implementer#0")
                .unwrap()
                .unwrap()
                .output,
            "done"
        );
    }

    #[test]
    fn record_result_if_absent_honors_a_self_report_that_won_the_race() {
        // The TOCTOU window the atomic CAS closes: the worker's own self-report lands in
        // the gap between the absent-only writer's read (which saw nothing) and its append.
        // The pinned append CONFLICTS; on retry the re-check now SEES the self-report and
        // returns None, so the died-worker failure never clobbers the success. Dropping
        // either the retry arm or the in-loop re-check fails this.
        let inner = Store::open(":memory:").unwrap();
        // The racing writer is the worker itself, self-reporting SUCCESS for OUR id.
        let racing = SpawnResult::ok("u/implementer#0", "self-reported")
            .to_event()
            .unwrap();
        let store = RaceOnFirstAppend::new(inner, racing);

        // The absent-only writer, believing the worker died, records a failure.
        assert_the_courier_error_never_clobbers_the_self_report(
            &store,
            "died",
            [
                "the self-report won the race; the re-check on retry must make this a no-op",
                "the losing courier must append no second result (no clobber, no duplicate)",
                "the self-reported success must stand, not be force-failed by the courier",
            ],
        );
    }

    /// A RESULT IS ITS RUN'S OWN (spec 215): given two runs live on one record, each with an agent of
    /// one name, when one run's agent has reported before the other run's result is written, or
    /// reports between that write's read and its append, then the write lands beside it, and each
    /// run reads back its own agent's result.
    #[test]
    fn a_result_of_another_runs_agent_of_the_same_name_keeps_none_of_this_runs() {
        use crate::eventstore::namespace::Namespaced;
        use crate::run::read::read_current_run;
        use crate::test_support::{run_started, stamped};
        use rigger_domain::run::stamp::Stamp;
        const AGENT: &str = "u1/implementer#0";
        let whose = |run: &str, clone: &str| Stamp::of_clone(clone, "host", None).of_run(run, &[]);
        let (ours, theirs) = (whose("run-a", "/work/a"), whose("run-b", "/work/b"));
        let their_result = || {
            let result = SpawnResult::ok(AGENT, "theirs").to_event().unwrap();
            stamped(result, ["run-b", "/work/b", "host", "b"])
        };
        type Write = fn(&dyn EventStore, &SpawnResult) -> Result<Option<Position>, Error>;
        let writes: [Write; 2] = [record_result_if_absent, record_result_unless_ended];
        for (write, races) in writes.into_iter().flat_map(|w| [(w, false), (w, true)]) {
            let backend = Store::open(":memory:").unwrap();
            for (whose, run) in [(&ours, "run-a"), (&theirs, "run-b")] {
                let store = Namespaced::new(&backend, "p").stamped(Some(whose.clone()));
                let start = [run_started(run, &[])];
                store.append(STREAM, ExpectedRevision::Any, &start).unwrap();
            }
            let racing = races.then(their_result);
            if !races {
                Namespaced::new(&backend, "p")
                    .append(STREAM, ExpectedRevision::Any, &[their_result()])
                    .unwrap();
            }
            let backend = RaceOnFirstAppend {
                inner: backend,
                racing: std::sync::Mutex::new(racing),
            };
            let store = Namespaced::new(&backend, "p").stamped(Some(ours.clone()));
            let landed = write(&store, &SpawnResult::ok(AGENT, "ours")).unwrap();
            assert_eq!(landed, Some(4), "races: {races}");
            for (whose, output) in [(&ours, "ours"), (&theirs, "theirs")] {
                let store = Namespaced::new(&backend, "p").stamped(Some(whose.clone()));
                let (run, _) = read_current_run(&store, STREAM).unwrap();
                let read = result_of(&run, AGENT).unwrap().map(|result| result.output);
                assert_eq!(read.as_deref(), Some(output), "races: {races}");
            }
        }
    }

    #[test]
    fn record_result_if_absent_is_atomic_across_two_connections() {
        // The criterion on the REAL topology: the absent-only writer runs in a SEPARATE
        // PROCESS from the worker, so two sqlite connections (two `Store` handles on one
        // on-disk db, NO shared in-process mutex) genuinely overlap. This is the case an
        // in-process single-`Store` test cannot reach - one `Mutex<Connection>` serializes
        // its appends so they never contend - which is exactly why the sequential tests
        // above give false confidence. Here the worker self-reports SUCCESS via the plain
        // path while the courier thread records an absent-only failure, round-synchronized so they
        // collide on the same id every round.
        //
        // Invariants (records atomically: no lost, no orphan, no hard-fail):
        //   - the courier's absent-only write never hard-fails (no cross-connection lock error);
        //   - the worker's self-report is never dropped;
        //   - every id ends with the worker's SUCCESS, never force-failed by the courier -
        //     because whenever the courier's failure could land, the worker's later
        //     success supersedes it, and whenever the success landed first the courier
        //     re-checks and no-ops.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.db");
        let path = path.to_str().unwrap().to_string();

        // Two connections on one file, opened up front so we race only the appends.
        let worker_store = std::sync::Arc::new(Store::open(&path).unwrap());
        let courier_store = std::sync::Arc::new(Store::open(&path).unwrap());

        const ROUNDS: usize = 40;
        let ids: Vec<String> = (0..ROUNDS).map(|i| format!("u/implementer#{i}")).collect();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));

        let w_ids = ids.clone();
        let w_barrier = barrier.clone();
        let w_store = worker_store.clone();
        let worker = std::thread::spawn(move || {
            let mut errs = 0usize;
            for id in &w_ids {
                w_barrier.wait();
                if record_result(w_store.as_ref(), &SpawnResult::ok(id, "self-reported")).is_err() {
                    errs += 1;
                }
            }
            errs
        });

        let c_ids = ids.clone();
        let c_barrier = barrier.clone();
        let c_store = courier_store.clone();
        let courier = std::thread::spawn(move || {
            let mut errs = 0usize;
            for id in &c_ids {
                c_barrier.wait();
                if record_result_if_absent(c_store.as_ref(), &SpawnResult::failed(id, "died"))
                    .is_err()
                {
                    errs += 1;
                }
            }
            errs
        });

        let worker_errs = worker.join().unwrap();
        let courier_errs = courier.join().unwrap();
        assert_eq!(
            courier_errs, 0,
            "the courier's absent-only record must never hard-fail on a cross-connection race"
        );
        assert_eq!(
            worker_errs, 0,
            "the worker's self-report must never be dropped on a cross-connection race"
        );

        let events = worker_store
            .read_stream(STREAM, 0, Direction::Forward)
            .unwrap();
        for id in &ids {
            let got = result_of(&events, id)
                .unwrap()
                .unwrap_or_else(|| panic!("{id} must have a recorded result (no orphan, no lost)"));
            assert!(
                !got.is_error(),
                "{id} must end with the worker's success, never force-failed by the courier"
            );
            assert_eq!(
                got.output, "self-reported",
                "the self-report must stand for {id}"
            );
        }
    }

    /// What a result write finds and leaves for spawn `u/implementer#0`, by writer.
    /// `record_result_unless_ended` records over no result and over a liveness fault alone,
    /// which its result supersedes. It lands nothing beside a real result: one standing before
    /// it, the same result again, or one a racing writer landed between its read and its
    /// append. `record_result_if_absent`, every liveness-fault write's call, keeps any standing
    /// result, a fault included. A result a prior run recorded stands against neither.
    #[test]
    fn a_result_write_lands_once_and_only_a_real_result_of_the_run_stands_against_it() {
        type Write = fn(&dyn EventStore, &SpawnResult) -> Result<Option<Position>, Error>;
        const ID: &str = "u/implementer#0";
        let fault = || SpawnResult::liveness_fault(ID, "silent past its bound", "stalled");
        let relaunched = || SpawnResult::ok(ID, "relaunched");
        let first = || SpawnResult::ok(ID, "first");
        let stopped = || SpawnResult::failed(ID, "the session stopped");
        struct Row {
            name: &'static str,
            write: Write,
            written: SpawnResult,
            /// Recorded under a run the write's run superseded.
            prior_run: Vec<SpawnResult>,
            /// Recorded in the write's own run before the write reads it.
            standing: Vec<SpawnResult>,
            /// Landed between the write's read and its append.
            racing: Option<SpawnResult>,
            position: Option<Position>,
            /// Every result of the id on the stream, in order, after the write.
            results: Vec<SpawnResult>,
        }
        let unless_ended: Write = record_result_unless_ended;
        let if_absent: Write = record_result_if_absent;
        let rows = [
            Row {
                name: "unless ended, over no result",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![],
                racing: None,
                position: Some(3),
                results: vec![relaunched()],
            },
            Row {
                name: "unless ended, over a liveness fault",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![fault()],
                racing: None,
                position: Some(4),
                results: vec![fault(), relaunched()],
            },
            Row {
                name: "unless ended, beside a real result",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![first()],
                racing: None,
                position: None,
                results: vec![first()],
            },
            Row {
                name: "unless ended, beside a recorded error",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![stopped()],
                racing: None,
                position: None,
                results: vec![stopped()],
            },
            Row {
                name: "unless ended, the same result again",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![relaunched()],
                racing: None,
                position: None,
                results: vec![relaunched()],
            },
            Row {
                name: "unless ended, over a result of a prior run",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![first()],
                standing: vec![],
                racing: None,
                position: Some(4),
                results: vec![first(), relaunched()],
            },
            Row {
                name: "unless ended, over a racing liveness fault",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![],
                racing: Some(fault()),
                position: Some(4),
                results: vec![fault(), relaunched()],
            },
            Row {
                name: "unless ended, beside a racing real result",
                write: unless_ended,
                written: relaunched(),
                prior_run: vec![],
                standing: vec![],
                racing: Some(first()),
                position: None,
                results: vec![first()],
            },
            Row {
                name: "if absent, beside a liveness fault",
                write: if_absent,
                written: stopped(),
                prior_run: vec![],
                standing: vec![fault()],
                racing: None,
                position: None,
                results: vec![fault()],
            },
            Row {
                name: "if absent, beside a racing liveness fault",
                write: if_absent,
                written: stopped(),
                prior_run: vec![],
                standing: vec![],
                racing: Some(fault()),
                position: None,
                results: vec![fault()],
            },
        ];
        for row in rows {
            let inner = Store::open(":memory:").unwrap();
            crate::run_store::ensure_started(&inner, &["prior".to_string()]).unwrap();
            for res in &row.prior_run {
                record_result(&inner, res).unwrap();
            }
            crate::run_store::ensure_started(&inner, &["current".to_string()]).unwrap();
            for res in &row.standing {
                record_result(&inner, res).unwrap();
            }
            let store = RaceOnFirstAppend {
                inner,
                racing: std::sync::Mutex::new(row.racing.map(|res| res.to_event().unwrap())),
            };
            let position = (row.write)(&store, &row.written).unwrap();
            assert_eq!(position, row.position, "{}: the position written", row.name);
            let results: Vec<SpawnResult> = store
                .read_stream(STREAM, 0, Direction::Forward)
                .unwrap()
                .iter()
                .filter(|e| e.type_ == TYPE_SPAWN_RESULT)
                .map(|e| SpawnResult::from_event(e).unwrap())
                .collect();
            assert_eq!(results, row.results, "{}: the results after it", row.name);
        }
    }

    #[test]
    fn step_wave_reads_back_through_park_and_record_result_end_to_end() {
        // Integration smoke test: `park_in_run`/`record_result` (this module) compose correctly
        // with `crate::spawn::step_result` (the pure fold) through a real store - the
        // seam every replay pass reads.
        let store = Store::open(":memory:").unwrap();
        let old = crate::spawn::test_request("plan", "plan", ROLE_IMPLEMENTER, 0, "plan it");
        park_in_run(&store, &old, "", "").unwrap();
        record_result(&store, &SpawnResult::ok(&old.id, "planned")).unwrap();
        park_in_run(
            &store,
            &crate::spawn::test_request("b", "implement", ROLE_IMPLEMENTER, 0, "b"),
            "",
            "",
        )
        .unwrap();
        park_in_run(
            &store,
            &crate::spawn::test_request("a", "implement", ROLE_IMPLEMENTER, 0, "a"),
            "",
            "",
        )
        .unwrap();

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let step = step_result(&events).unwrap();
        let ids: Vec<&str> = step.wave.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            ["a/implementer#0", "b/implementer#0"],
            "the wave is every unanswered spawn, id-ordered, never the answered `plan`"
        );
        assert!(!step.done);
    }
}
