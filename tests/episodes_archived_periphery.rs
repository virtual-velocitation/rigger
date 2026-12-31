//! `rigger reset --runs` moves earlier runs' episodes out of the log (spec 143, RESET --RUNS
//! MOVES WHEN NO DRIVER IS ALIVE).
//!
//! The problem: a run's mechanics (its spawn requests, gate verdicts and the like) are read by no
//! fold once the run is over, yet they stay in `.rigger/events.db` for ever and grow it run on run.
//! With no driver alive, `reset --runs` moves every episodic row of the runs that ended to
//! `.rigger/episodes.db` and reclaims the space they held, keeping every other row of the log. On
//! the records from before the stamps that these seed, those are the rows below the newest run's
//! start (spec 215; two clones' runs are `tests/reset_two_clones_periphery.rs`'s). With a run live, or a server-backed log, it moves nothing and says why, and the prune
//! goes on either way. A move that stops says what state it left and ends the reset.
//!
//! These drive the COMPILED binary over the project [`common::episodes::seed_episodes`] seeds,
//! since the contract is the log and the files the operator is left with.

use crate::common;

use common::cli::{
    hold_step_lock, read_run_events, refusal_line, rigger_db, rigger_file, run_rigger_envs,
};
use common::episodes::{moved, seed_episodes, Episodes};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::TYPE_RUN_STARTED;

/// The prune's own line with every digit run masked as `#` ([`masked`]).
const PRUNE: &str = "reset --runs: pruned # dead-run node(s) and reclaimed # superseded edge(s) \
                     from the context graph, then compacted the graph file (reclaimed # byte(s) \
                     on disk) - every lesson, each clone's newest run, and every live edge are \
                     preserved. Besides the episode move, which prints its own lines, this prune deletes no \
                     event from the log. The one other thing `rigger reset` writes there is the \
                     one-time identity migration it runs first: on a store still under the \
                     legacy basename namespace that renames its streams and records one \
                     DecisionMade, and it prints its own line when it does";

/// The moved line, masked ([`moved`] gives it whole).
const MOVED: &str =
    "reset --runs: moved # of # episode row(s) of ended runs to .rigger/episodes.db";

/// The reclamation of a log file a move freed pages in, masked.
const RECLAIMED: &str = "reset --runs: compacted the log file and reclaimed # byte(s) on disk";

/// The reclamation of a log file holding no free page.
const NOTHING_TO_RECLAIM: &str = "reset --runs: the log file holds no reclaimable free page, so \
                                  it was left as it stands rather than rewritten to reclaim \
                                  nothing";

/// The live line, naming the held step lock.
const LIVE: &str = "reset --runs: moved no episode row, since a run is live: a `rigger run` is \
                    running right now (it holds .rigger/step.lock)";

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

/// `line` with every run of ASCII digits replaced by one `#`.
fn masked(line: &str) -> String {
    let mut out = String::new();
    for c in line.chars() {
        if !c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('#') {
            out.push('#');
        }
    }
    out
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
/// which on this record from before the stamps are the ended runs' rows.
fn kept_rows(root: &std::path::Path, seeded: &Episodes) -> Vec<Row> {
    let cut = read_run_events(root)
        .into_iter()
        .find(|e| {
            e.type_ == TYPE_RUN_STARTED
                && e.decode::<rigger::run::RunStarted>().map(|r| r.run)
                    == Some(seeded.current_run.clone())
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
        let due = kept_rows(root, &seeded)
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
            Log::Kept => kept_rows(root, &seeded),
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
