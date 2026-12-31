//! `rigger reset --runs` moves earlier runs' episodes out of the log (spec 143, RESET --RUNS
//! MOVES WHEN NO DRIVER IS ALIVE).
//!
//! The problem: a run's mechanics (its spawn requests, gate verdicts and the like) are read by no
//! fold once the run is over, yet they stay in `.rigger/events.db` for ever and grow it run on run.
//! With no driver alive, `reset --runs` moves every episodic row of the runs that ended to
//! `.rigger/episodes.db` and reclaims the space they held, keeping every other row of the log. On
//! the records from before the stamps that these seed, those are the rows below the newest run's
//! start (spec 215; two clones' runs are `tests/reset_two_clones_periphery.rs`'s). With a run live, or a server-backed log, it moves nothing and says why, and the prune
//! goes on either way. A move that stops says what state it left and ends the reset. Beside its own
//! archive rigger says none of the words about one it keeps out (spec 315): a move stopped between its
//! two commits is joined and completed, and a deleted archive is made new.
//!
//! These drive the COMPILED binary over the project [`common::episodes::seed_episodes`] seeds,
//! since the contract is the log and the files the operator is left with.

use crate::common;

use common::cli::{
    hold_step_lock, read_run_events, refusal_line, rigger_db, rigger_file, run_rigger_envs,
    seed_run_events,
};
use common::episodes::{
    masked, move_the_archive_aside, moved, seed_episodes, Episodes, LIVE, PRUNE,
};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::TYPE_RUN_STARTED;

/// The moved line, masked ([`moved`] gives it whole).
const MOVED: &str =
    "reset --runs: moved # of # episode row(s) of ended runs to .rigger/episodes.db";

/// The reclamation of a log file a move freed pages in, masked.
const RECLAIMED: &str = "reset --runs: compacted the log file and reclaimed # byte(s) on disk";

/// The reclamation of a log file holding no free page.
const NOTHING_TO_RECLAIM: &str = "reset --runs: the log file holds no reclaimable free page, so \
                                  it was left as it stands rather than rewritten to reclaim \
                                  nothing";

/// The line a move that could not open the archive at `archive` ends stderr with: the store's own
/// error for that path between the stopped line's words.
fn stopped_line(archive: &std::path::Path) -> String {
    let fault = rigger::eventstore::sqlite::Store::open(archive.to_str().unwrap())
        .err()
        .expect("the archive path opens no store");
    refusal_line(&format!(
        "reset --runs: the episode move stopped: {fault}. Each due row is in the log, in \
         .rigger/episodes.db or in both, and rerunning the reset once the fault named above is \
         cleared completes the move"
    ))
}

/// One row of the run stream as the comparison reads it.
type Row = (u64, String, String);

/// `root`'s run stream, in position order, as (position, id, type).
fn log_rows(root: &std::path::Path) -> Vec<Row> {
    let mut rows: Vec<Row> = read_run_events(root)
        .into_iter()
        .map(|e| (e.position, e.id, e.type_))
        .collect();
    rows.sort();
    rows
}

/// The log's rows a move keeps: every row but the episodic ones below the current run's one start,
/// that of `current_run`, which on this record from before the stamps are the ended runs' rows.
fn kept_rows(root: &std::path::Path, current_run: &str) -> Vec<Row> {
    let cut = read_run_events(root)
        .into_iter()
        .find(|e| {
            e.type_ == TYPE_RUN_STARTED
                && e.decode::<rigger::run::RunStarted>()
                    .map(|r| r.run)
                    .as_deref()
                    == Some(current_run)
        })
        .expect("the current run started")
        .position;
    log_rows(root)
        .into_iter()
        .filter(|(position, _, ty)| {
            *position >= cut || !rigger::retention::EPISODIC_TYPES.contains(&ty.as_str())
        })
        .collect()
}

/// What stands around the reset a row runs.
#[derive(Clone, Copy)]
enum Around {
    /// Nothing: no driver is alive.
    Quiet,
    /// A first reset already moved the episodes.
    Rerun,
    /// A `rigger run` holds the step lock.
    StepLock,
    /// `.rigger/episodes.db` is a directory, so the move cannot open it.
    ArchiveIsADirectory,
    /// The log holds no `RunStarted`, so no run has ended and nothing is judged.
    NoRun,
}

/// What the log is left holding.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Log {
    /// The rows the move keeps ([`kept_rows`]).
    Kept,
    /// Every row it held before the reset.
    Unchanged,
}

/// One row of [`reset_runs_moves_earlier_runs_episodes`]: (case, around, stdout masked line by
/// line, whether the moved line counts every due row or none when one is printed, exit success,
/// the log after, whether .rigger/episodes.db is a file after).
type Case = (
    &'static str,
    Around,
    Vec<&'static str>,
    Option<bool>,
    bool,
    Log,
    bool,
);

#[test]
fn reset_runs_moves_earlier_runs_episodes() {
    let cases: [Case; 5] = [
        (
            "first reset",
            Around::Quiet,
            vec![MOVED, RECLAIMED, PRUNE],
            Some(true),
            true,
            Log::Kept,
            true,
        ),
        (
            "second reset",
            Around::Rerun,
            vec![MOVED, NOTHING_TO_RECLAIM, PRUNE],
            Some(false),
            true,
            Log::Unchanged,
            true,
        ),
        (
            "a held step lock",
            Around::StepLock,
            vec![LIVE, PRUNE],
            None,
            true,
            Log::Unchanged,
            false,
        ),
        (
            "an archive that is a directory",
            Around::ArchiveIsADirectory,
            vec![],
            None,
            false,
            Log::Unchanged,
            false,
        ),
        (
            "a log with no run started",
            Around::NoRun,
            vec![PRUNE],
            None,
            true,
            Log::Unchanged,
            false,
        ),
    ];
    for (case, around, stdout, moved_all, ok, log, archive_file) in cases {
        let seeded = seed_episodes();
        let root = seeded.root();
        let archive = rigger_file(root, EPISODE_ARCHIVE);
        let due = kept_rows(root, &seeded.current_run)
            .len()
            .abs_diff(log_rows(root).len());
        assert_eq!(
            due, 6,
            "{case}: the episodic rows seeded below the cut, two spawn requests in each of the \
             prelude and the two earlier runs"
        );
        let _lock = match around {
            Around::StepLock => Some(hold_step_lock(root)),
            Around::Rerun => {
                let (out, err, ok) = seeded.reset();
                assert!(ok, "{case}: the first reset succeeds; stderr: {err}\n{out}");
                None
            }
            Around::ArchiveIsADirectory => {
                std::fs::create_dir(&archive).unwrap();
                None
            }
            Around::NoRun => {
                rigger_db(root, "events.db")
                    .execute("DELETE FROM events WHERE type = ?1", [TYPE_RUN_STARTED])
                    .unwrap();
                None
            }
            Around::Quiet => None,
        };
        let before = log_rows(root);
        let expected_log = match log {
            Log::Kept => kept_rows(root, &seeded.current_run),
            Log::Unchanged => before.clone(),
        };

        let (out, err, exited_ok) = seeded.reset();

        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.iter().map(|l| masked(l)).collect::<Vec<_>>(),
            stdout,
            "{case}: stdout, line by line, digits masked; stderr: {err}"
        );
        if let Some(all) = moved_all {
            let n = if all { due } else { 0 };
            assert_eq!(lines[0], moved(n, n), "{case}: the moved line");
        }
        if let Some(reclaimed) = lines.iter().find_map(|l| {
            l.strip_prefix("reset --runs: compacted the log file and reclaimed ")
                .and_then(|rest| rest.strip_suffix(" byte(s) on disk"))
        }) {
            let bytes: u64 = reclaimed.parse().expect("a byte count");
            assert!(
                bytes > 0,
                "{case}: the move freed pages to reclaim: {bytes}"
            );
        }
        assert_eq!(exited_ok, ok, "{case}: exit status; stderr: {err}");
        if !ok {
            assert_eq!(
                err.lines().last(),
                Some(stopped_line(&archive).as_str()),
                "{case}: the stopped line ends stderr; stderr: {err}"
            );
        }
        assert_eq!(log_rows(root), expected_log, "{case}: the log, by position");
        assert_eq!(archive.is_file(), archive_file, "{case}: the archive file");
    }
}

/// A server-backed log keeps its episodes: the reset says so, prunes and exits 0, and creates no
/// `.rigger/episodes.db`. Skipped when no container runtime is reachable.
#[test]
fn reset_runs_keeps_a_server_logs_episodes() {
    common::fixtures::with_kurrentdb(|conn| {
        let seeded = seed_episodes();
        let root = seeded.root();
        let (out, err, ok) = run_rigger_envs(
            root,
            &["reset", "--runs"],
            &[seeded.envs()[0], ("KURRENTDB_CONN", conn)],
        );
        assert_eq!(
            (
                out.lines().map(masked).collect::<Vec<_>>(),
                ok,
                rigger_file(root, EPISODE_ARCHIVE).exists()
            ),
            (
                vec![
                    "reset --runs: the episode move removes rows of the event log, a mechanic of \
                     the embedded .rigger/events.db store, so this server-backed log keeps its \
                     episodes"
                        .to_string(),
                    PRUNE.to_string()
                ],
                true,
                false
            ),
            "the server-backed line, the prune, exit 0 and no archive; stderr: {err}"
        );
    });
}

/// The episode archive's rows as [`log_rows`] reads the log's.
fn archive_rows(root: &std::path::Path) -> Vec<Row> {
    let archive = rigger_db(root, EPISODE_ARCHIVE);
    let mut rows = archive
        .prepare("SELECT position, id, type FROM events ORDER BY position")
        .unwrap();
    rows.query_map([], |r| {
        Ok((r.get::<_, i64>(0)? as u64, r.get(1)?, r.get(2)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// `rigger stats --all` over the project, which succeeds and says nothing on stderr: its report.
fn stats_of_all(seeded: &Episodes) -> String {
    let (out, err, ok) = run_rigger_envs(seeded.root(), &["stats", "--all"], &seeded.envs());
    assert_eq!((ok, err.as_str()), (true, ""), "stats --all: {out}");
    out
}

/// Stop a reset's move between its two commits, the archive's made and the log's refused, and leave
/// the log taking deletes again: the archive holds the due rows the log still holds, `rigger stats
/// --all` joins it, and reports what it reported before.
fn stop_a_move(seeded: &Episodes) {
    let root = seeded.root();
    let (before, report) = (log_rows(root), stats_of_all(seeded));
    let log = rigger_db(root, "events.db");
    log.execute_batch(
        "CREATE TRIGGER stop_the_move BEFORE DELETE ON events \
         BEGIN SELECT RAISE(ABORT, 'the move is stopped here'); END",
    )
    .unwrap();
    let (out, err, ok) = seeded.reset();
    assert!(
        !ok && err.contains("the episode move stopped: ") && err.contains("is stopped here"),
        "the move stops at the log's commit; stderr: {err}\n{out}"
    );
    log.execute_batch("DROP TRIGGER stop_the_move").unwrap();
    let kept = kept_rows(root, &seeded.current_run);
    let mut due = before.clone();
    due.retain(|row| !kept.contains(row));
    assert_eq!(
        (log_rows(root), archive_rows(root)),
        (before, due),
        "each due row is in both"
    );
    assert_eq!(stats_of_all(seeded), report, "the joined report");
}

/// Move the ended runs' episodes, delete the archive, and end the current run by starting another,
/// so a row is due.
fn delete_the_archive_after_a_move(seeded: &Episodes) {
    let (out, err, ok) = seeded.reset();
    assert!(ok, "the first reset succeeds; stderr: {err}\n{out}");
    drop(move_the_archive_aside(seeded.root()));
    seed_run_events(
        seeded.root(),
        &[(TYPE_RUN_STARTED, r#"{"run":"r4","criteria":["c"]}"#)],
    );
}

/// Beside its own archive `rigger reset --runs` says none of the words about an archive it keeps
/// out: it completes a move stopped between its two commits, and after the archive was deleted it
/// makes a new one. Each row is (case, what happened before, the run then current, the rows due,
/// the reclamation line).
#[test]
fn reset_runs_beside_its_own_archive_moves_the_due_rows_and_says_nothing_else() {
    type Own = (
        &'static str,
        fn(&Episodes),
        &'static str,
        usize,
        &'static str,
    );
    let cases: [Own; 2] = [
        (
            "a move stopped between its two commits",
            stop_a_move,
            "r3",
            6,
            RECLAIMED,
        ),
        (
            "an archive deleted after a move",
            delete_the_archive_after_a_move,
            "r4",
            2,
            NOTHING_TO_RECLAIM,
        ),
    ];
    for (case, happened, current_run, rows_due, reclamation) in cases {
        let seeded = seed_episodes();
        let root = seeded.root();
        happened(&seeded);
        let kept = kept_rows(root, current_run);
        let mut due = log_rows(root);
        due.retain(|row| !kept.contains(row));
        assert_eq!(due.len(), rows_due, "{case}: the rows due");

        let (out, err, ok) = seeded.reset();

        assert_eq!((ok, err.as_str()), (true, ""), "{case}: {out}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines.iter().map(|l| masked(l)).collect::<Vec<_>>(),
            [MOVED, reclamation, PRUNE],
            "{case}: stdout, line by line, digits masked"
        );
        assert_eq!(
            lines[0],
            moved(rows_due, rows_due),
            "{case}: the moved line"
        );
        assert_eq!(
            (log_rows(root), archive_rows(root)),
            (kept, due),
            "{case}: the log and the archive"
        );
    }
}
