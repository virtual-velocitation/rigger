//! `rigger reset --runs` beside an episode archive its log did not write, or one that cannot be
//! opened (spec 315).
//!
//! The problem: the archive is valid only beside the log that wrote it, and a new log, or one put
//! back from an older copy, beside an archive that has moved on got rows moved into another
//! history's. Where the two files show the archive is not the log's, the reset moves nothing, says
//! so, runs its prune and every other mode given, and then ends as a failure naming the archive,
//! whether or not a row is due or a run is live. It answers the same way, in the words a read says
//! of it, beside an archive that cannot be opened.
//!
//! These drive the COMPILED binary over the pairs [`common::episodes`] seeds.

use crate::common;

use common::cli::{
    failure_line, hold_step_lock, log_left_as_it_stands_line, refusal_line, rigger_db, rigger_file,
    run_rigger_envs, seed_run_events, NOTHING_TO_DELETE_LINE,
};
use common::episodes::{
    masked, move_the_archive_aside, seed_a_log_put_back_after_a_move,
    seed_a_new_log_beside_an_old_archive, seed_episodes, unseal, Episodes, LIVE, PRUNE,
};
use common::fixtures::{
    archive_not_the_logs, unreadable_archive, NOT_A_DATABASE, NOT_A_DATABASE_BYTES, NO_STORE,
    NO_STORE_SQL,
};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::TYPE_SPAWN_REQUESTED;
use std::path::Path;

/// Every row of `root`'s log, every stream's, as (position, stream, id).
fn log_rows(root: &Path) -> Vec<(i64, String, String)> {
    rigger_db(root, "events.db")
        .prepare("SELECT position, stream, id FROM events ORDER BY position")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Record on `seeded`'s log a run with one episodic row and the start of the run that ends it, so
/// that row is due.
fn a_run_ends(seeded: &Episodes) {
    seed_run_events(
        seeded.root(),
        &[
            (TYPE_RUN_STARTED, r#"{"run":"n1","criteria":["c"]}"#),
            (TYPE_SPAWN_REQUESTED, r#"{"id":"n1/a#0","unit":"u"}"#),
            (TYPE_RUN_STARTED, r#"{"run":"n2","criteria":["c"]}"#),
        ],
    );
}

/// `seeded` with its archive a file that is no database.
fn with_no_database_for_an_archive(seeded: Episodes) -> Episodes {
    std::fs::write(
        rigger_file(seeded.root(), EPISODE_ARCHIVE),
        NOT_A_DATABASE_BYTES,
    )
    .unwrap();
    seeded
}

/// `seeded` with its archive, where any stands, a database that can be looked at and opens as no
/// store, already in the journal mode the refused open sets.
fn with_an_archive_no_store_opens(seeded: Episodes) -> Episodes {
    drop(move_the_archive_aside(seeded.root()));
    rigger_db(seeded.root(), EPISODE_ARCHIVE)
        .execute_batch(&format!("PRAGMA journal_mode = WAL; {NO_STORE_SQL}"))
        .unwrap();
    seeded
}

/// [`seed_episodes`]'s project after a reset moved its ended runs' episodes, so none is due.
fn with_none_due() -> Episodes {
    let seeded = seed_episodes();
    let (out, err, ok) = seeded.reset();
    assert!(ok, "the first reset succeeds; stderr: {err}\n{out}");
    seeded
}

/// What the reset says of the archive at a path.
type Words = fn(&Path) -> String;

/// The words for an archive that is not the log's.
const NOT_THE_LOGS: Words = |archive| archive_not_the_logs(archive.display());

/// The words a read says of an archive that is no database.
const CANNOT_BE_OPENED: Words = |archive| unreadable_archive(archive.display(), NOT_A_DATABASE);

/// The words a read says of an archive that can be looked at and opens as no store.
const OPENS_AS_NO_STORE: Words = |archive| unreadable_archive(archive.display(), NO_STORE);

/// One row: (case, the pair, what the reset says of the archive).
type Case = (&'static str, fn() -> Episodes, Words);

/// The line the reset prints for `words`, and ends stderr with as its failure.
fn moves_nothing(words: &str) -> String {
    format!("reset --runs: moves no episode row: {words}")
}

/// Beside each archive the reset moves no row into it and removes none from the log, says why on
/// stdout, prunes, and ends as a failure with the same line; and with a run live it says that too.
#[test]
fn reset_runs_beside_an_archive_it_must_not_touch_says_so_prunes_and_fails() {
    let cases: [Case; 14] = [
        (
            "a new log before its first row",
            seed_a_new_log_beside_an_old_archive,
            NOT_THE_LOGS,
        ),
        (
            "a new log after its first row",
            || {
                let seeded = seed_a_new_log_beside_an_old_archive();
                seeded.another_stream_grows_past(0);
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a new log with a row due",
            || {
                let seeded = seed_a_new_log_beside_an_old_archive();
                a_run_ends(&seeded);
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a new log grown past the archive, none due",
            || {
                let seeded = seed_a_new_log_beside_an_old_archive();
                seeded.another_stream_grows_past(seeded.archive_newest());
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a new log grown past the archive, a row due",
            || {
                let seeded = seed_a_new_log_beside_an_old_archive();
                seeded.another_stream_grows_past(seeded.archive_newest());
                a_run_ends(&seeded);
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a log put back, nothing recorded since",
            seed_a_log_put_back_after_a_move,
            NOT_THE_LOGS,
        ),
        (
            "a log put back, one row on",
            || {
                let seeded = seed_a_log_put_back_after_a_move();
                let head = log_rows(seeded.root()).last().unwrap().0 as u64;
                seeded.another_stream_grows_past(head);
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a log put back and grown past the archive",
            || {
                let seeded = seed_a_log_put_back_after_a_move();
                seeded.another_stream_grows_past(seeded.archive_newest());
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a new log before its first row, the archive with a row for each record",
            || {
                let seeded = seed_a_new_log_beside_an_old_archive();
                unseal(seeded.root());
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "a log put back and grown past the archive, which has a row for each record",
            || {
                let seeded = seed_a_log_put_back_after_a_move();
                seeded.another_stream_grows_past(seeded.archive_newest());
                unseal(seeded.root());
                seeded
            },
            NOT_THE_LOGS,
        ),
        (
            "an archive that is no database, rows due",
            || with_no_database_for_an_archive(seed_episodes()),
            CANNOT_BE_OPENED,
        ),
        (
            "an archive that is no database, none due",
            || with_no_database_for_an_archive(with_none_due()),
            CANNOT_BE_OPENED,
        ),
        (
            "an archive that opens as no store, rows due",
            || with_an_archive_no_store_opens(seed_episodes()),
            OPENS_AS_NO_STORE,
        ),
        (
            "an archive that opens as no store, none due",
            || with_an_archive_no_store_opens(with_none_due()),
            OPENS_AS_NO_STORE,
        ),
    ];
    for (case, pair, words) in cases {
        for live in [false, true] {
            let case = format!("{case}, a run live: {live}");
            let seeded = pair();
            let root = seeded.root();
            let archive = rigger_file(root, EPISODE_ARCHIVE);
            let before = (log_rows(root), std::fs::read(&archive).unwrap());
            let _lock = live.then(|| hold_step_lock(root));

            let (out, err, ok) = seeded.reset();

            let said = moves_nothing(&words(&archive));
            let mut lines = vec![masked(&said)];
            lines.extend(live.then(|| LIVE.to_string()));
            lines.push(PRUNE.to_string());
            assert_eq!(
                out.lines().map(masked).collect::<Vec<_>>(),
                lines,
                "{case}: stdout, line by line, digits masked; stderr: {err}"
            );
            assert_eq!(
                failure_line(ok, &err),
                Some(refusal_line(&said)),
                "{case}: a failure naming the archive; stderr: {err}"
            );
            assert_eq!(
                (log_rows(root), std::fs::read(&archive).unwrap()),
                before,
                "{case}: the log's rows and the archive's bytes"
            );
        }
    }
}

/// Every other mode given runs beside an archive the reset must not touch, in its own order, before the
/// command ends as a failure naming the archive, a run live or not; and where one of them refuses, the
/// command ends with that refusal, the archive's words said before it.
#[test]
fn every_other_mode_given_runs_before_the_reset_fails_on_its_archive() {
    /// One row: (the pair, what the reset says of the archive, whether a run is live, the flags of
    /// `--derived` given beside the other modes).
    type Modes = (fn() -> Episodes, Words, bool, &'static [&'static str]);
    let new_log: fn() -> Episodes = seed_a_new_log_beside_an_old_archive;
    let no_database: fn() -> Episodes = || with_no_database_for_an_archive(seed_episodes());
    let cases: [Modes; 6] = [
        (new_log, NOT_THE_LOGS, false, &["--derived"]),
        (new_log, NOT_THE_LOGS, true, &["--derived"]),
        (new_log, NOT_THE_LOGS, true, &["--derived", "--force-live"]),
        (new_log, NOT_THE_LOGS, true, &[]),
        (no_database, CANNOT_BE_OPENED, false, &["--derived"]),
        (
            no_database,
            CANNOT_BE_OPENED,
            true,
            &["--derived", "--force-live"],
        ),
    ];
    for (pair, words, live, derived) in cases {
        let seeded = pair();
        let root = seeded.root();
        let archive = rigger_file(root, EPISODE_ARCHIVE);
        let said = moves_nothing(&words(&archive));
        let case = format!("{said}, a run live: {live}, {derived:?}");
        let before = (log_rows(root), std::fs::read(&archive).unwrap());
        let _lock = live.then(|| hold_step_lock(root));
        let cache = tempfile::tempdir().unwrap();
        let orphan = cache.path().join("rigger").join(
            rigger::liveness::marker_filename(&format!("{}/deleted-checkout", root.display()))
                .unwrap(),
        );
        std::fs::create_dir_all(&orphan).unwrap();
        let envs = [
            seeded.envs()[0],
            ("XDG_CACHE_HOME", cache.path().to_str().unwrap()),
        ];
        let modes = [
            &["reset", "--runs"],
            derived,
            &["--build-cache", "--scratch-orphans"],
        ]
        .concat();
        let refused = live && derived == ["--derived"];

        let (out, err, ok) = run_rigger_envs(root, &modes, &envs);

        let mut lines = vec![masked(&said)];
        lines.extend(live.then(|| LIVE.to_string()));
        lines.extend(
            [
                PRUNE,
                "--build-cache: reclaimed #B (# byte(s)) from the shared gate build cache",
            ]
            .map(String::from),
        );
        lines.push(masked(&format!(
            "--scratch-orphans: reclaimed 1 scratch root(s) whose repo no longer exists under {}",
            cache.path().join("rigger").display()
        )));
        if !derived.is_empty() && !refused {
            lines.extend(
                [NOTHING_TO_DELETE_LINE, &log_left_as_it_stands_line()]
                    .map(|line| line.trim_end().to_string()),
            );
        }
        assert_eq!(
            out.lines().map(masked).collect::<Vec<_>>(),
            lines,
            "{case}; stderr: {err}"
        );
        assert!(!orphan.exists(), "{case}: the orphan is swept");
        assert_eq!(
            (log_rows(root), std::fs::read(&archive).unwrap()),
            before,
            "{case}: the log's rows and the archive's bytes"
        );
        let ended = failure_line(ok, &err).expect("the reset fails");
        if refused {
            let refusal = "rigger: reset --derived: refusing to delete the event log's derived \
                           events while the run is live - ";
            assert!(
                ended.starts_with(refusal),
                "{case}: --derived refuses beside a live run; stderr: {err}"
            );
        } else {
            assert_eq!(ended, refusal_line(&said), "{case}; stderr: {err}");
        }
    }
}
