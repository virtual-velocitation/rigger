//! `rigger reset --runs` moves earlier runs' episodes out of the log (spec 143, RESET --RUNS
//! MOVES WHEN NO DRIVER IS ALIVE).
//!
//! The problem: a run's mechanics (its spawn requests, gate verdicts, progress) are read by no
//! fold once the run is over, yet they stay in `.rigger/events.db` for ever and grow it run on run.
//! With no driver alive, `reset --runs` moves every episodic row below the current run's first
//! start to `.rigger/episodes.db` and reclaims the space they held, keeping every other row of
//! the log; with a run live, or a server-backed log, it moves nothing and says why, and the prune
//! goes on either way. A move that stops says what state it left and ends the reset.
//!
//! These drive the COMPILED binary over the project [`common::episodes::seed_episodes`] seeds,
//! since the contract is the log and the files the operator is left with. The operator is told
//! where the episodes went in the usage text and the two committed skills
//! ([`the_docs_name_the_episode_archive`], spec 143, THE OPERATOR IS TOLD).

use crate::common;

use common::cli::{hold_step_lock, read_run_events, rigger_file, run_rigger_envs};
use common::episodes::{seed_episodes, Episodes};

/// The prune's own line with every digit run masked as `#` ([`masked`]).
const PRUNE: &str = "reset --runs: pruned # dead-run node(s) and reclaimed # superseded edge(s) \
                     from the context graph, then compacted the graph file (reclaimed # byte(s) \
                     on disk) - every lesson, the active run, and every live edge are preserved. \
                     Besides the episode move, which prints its own lines, this prune deletes no \
                     event from the log. The one other thing `rigger reset` writes there is the \
                     one-time identity migration it runs first: on a store still under the \
                     legacy basename namespace that renames its streams and records one \
                     DecisionMade, and it prints its own line when it does";

/// The moved line, masked ([`moved`] gives it whole).
const MOVED: &str =
    "reset --runs: moved # of # episode row(s) of earlier runs to .rigger/episodes.db";

/// The reclamation of a log file a move freed pages in, masked.
const RECLAIMED: &str = "reset --runs: compacted the log file and reclaimed # byte(s) on disk";

/// The reclamation of a log file holding no free page.
const NOTHING_TO_RECLAIM: &str = "reset --runs: the log file holds no reclaimable free page, so \
                                  it was left as it stands rather than rewritten to reclaim \
                                  nothing";

/// The live line, naming the held step lock.
const LIVE: &str = "reset --runs: moved no episode row, since a run is live: a `rigger run` is \
                    running right now (it holds .rigger/step.lock)";

/// The stopped line's words either side of the store's own error.
const STOPPED: (&str, &str) = (
    "rigger: reset --runs: the episode move stopped: ",
    ". Each due row is in the log, in .rigger/episodes.db or in both, and rerunning the reset \
     once the fault named above is cleared completes the move",
);

/// The moved line for `moved` of `due` rows.
fn moved(moved: usize, due: usize) -> String {
    format!(
        "reset --runs: moved {moved} of {due} episode row(s) of earlier runs to .rigger/episodes.db"
    )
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

/// The log's rows a move keeps: every row but the episodic ones below the current run's first
/// start, the one `RunStarted` the seed records for it.
fn kept_rows(root: &std::path::Path, seeded: &Episodes) -> Vec<Row> {
    let cut = read_run_events(root)
        .into_iter()
        .find(|e| {
            e.type_ == "RunStarted"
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
    let cases: [Case; 4] = [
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
    ];
    for (case, around, stdout, moved_all, ok, log, archive_file) in cases {
        let seeded = seed_episodes();
        let root = seeded.root();
        let archive = rigger_file(root, "episodes.db");
        let due = kept_rows(root, &seeded)
            .len()
            .abs_diff(log_rows(root).len());
        assert_eq!(
            due, 6,
            "{case}: the episodic rows seeded below the cut, two spawn requests in each of the \
             prelude and the two earlier runs"
        );
        let reset = || run_rigger_envs(root, &["reset", "--runs"], &seeded.envs());
        let _lock = match around {
            Around::StepLock => Some(hold_step_lock(root)),
            Around::Rerun => {
                let (out, err, ok) = reset();
                assert!(ok, "{case}: the first reset succeeds; stderr: {err}\n{out}");
                None
            }
            Around::ArchiveIsADirectory => {
                std::fs::create_dir(&archive).unwrap();
                None
            }
            Around::Quiet => None,
        };
        let before = log_rows(root);
        let expected_log = match log {
            Log::Kept => kept_rows(root, &seeded),
            Log::Unchanged => before.clone(),
        };

        let (out, err, exited_ok) = reset();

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
            let stopped = err.lines().last().unwrap_or_default();
            assert!(
                stopped.starts_with(STOPPED.0) && stopped.ends_with(STOPPED.1),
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
                rigger_file(root, "episodes.db").exists()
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

/// The sentence `rigger --help`'s `reset --runs` entry says of the move, its lines joined.
const HELP_MOVE: &str = "With no driver alive, on the embedded store, it moves the log's episodic \
                         rows of every run before the current one to .rigger/episodes.db and \
                         reclaims the space they held; rigger never deletes that file, so delete \
                         it, with its -wal and -shm, once you no longer want those runs' \
                         mechanics.";

/// The sentence the reset-store skill's `rigger reset --runs` bullet says of the move.
const RESET_STORE_MOVE: &str = "With no driver alive, on the embedded sqlite store, it also moves \
                                the event log's episodic rows of every run before the current one \
                                (spawn requests, gate verdicts, progress and the rest of a run's \
                                mechanics) from `events.db` to `.rigger/episodes.db` and reclaims \
                                the space they held; a server-backed log keeps its episodes, and \
                                with a run live the reset moves none and says why.";

/// The reset-store skill's store-list bullet for the archive, whole.
const ARCHIVE_BULLET: &str = "- `episodes.db` - the episode archive: the mechanics of the runs \
                              before the current one, which `rigger reset --runs` moved there out \
                              of `events.db`. Nothing in rigger deletes it: once you no longer \
                              want those runs' mechanics, delete it whole, `episodes.db` with its \
                              `episodes.db-wal` and `episodes.db-shm`. It is valid only beside \
                              the log that wrote it: whoever deletes `events.db` deletes it too, \
                              and whoever restores `events.db` from a backup first moves \
                              `episodes.db`, `episodes.db-wal` and `episodes.db-shm` aside.";

/// The sentence the using-rigger skill's graph-hygiene section says of the move.
const USING_MOVE: &str = "With no driver alive, on the embedded store, `rigger reset --runs` also \
                          moves the event log's episodic rows of every run before the current one \
                          (its spawn requests, gate verdicts, progress and the rest of a run's \
                          mechanics) to `.rigger/episodes.db` and reclaims the space they held in \
                          events.db; rigger never deletes that archive, so delete it, with its \
                          -wal and -shm, once you no longer want those runs' mechanics.";

/// The operator is told where the episodes went: `rigger --help`'s `reset --runs` entry, the
/// committed `rigger-reset-store` skill and the committed `using-rigger` skill each name
/// `.rigger/episodes.db` in the sentence saying the move, and the reset-store skill's store list
/// carries the archive's bullet, saying to delete it whole and to move it aside when restoring
/// `events.db`. The skills are read from the bytes an operator opens, with no render in the loop.
#[test]
fn the_docs_name_the_episode_archive() {
    let dir = common::cli::temp_project();
    let (help_ok, entry) =
        common::cli::usage_entry_lines(dir.path(), "rigger reset --runs", "rigger reset --derived");
    let reset_store = common::repo::repo_text("skills/rigger-reset-store/SKILL.md");
    let using = common::repo::repo_text("skills/using-rigger/SKILL.md");
    let surfaces: [(&str, String, &str); 3] = [
        (
            "rigger --help's reset --runs entry",
            entry.join(" "),
            HELP_MOVE,
        ),
        (
            "the reset-store skill",
            reset_store.clone(),
            RESET_STORE_MOVE,
        ),
        ("the using-rigger skill", using, USING_MOVE),
    ];
    for (surface, text, sentence) in surfaces {
        assert!(
            text.contains(sentence),
            "{surface} says the move to .rigger/episodes.db ({sentence:?}); got {text:?}"
        );
    }
    assert_eq!(
        (
            help_ok,
            reset_store
                .lines()
                .filter(|line| line.contains("`episodes.db`"))
                .collect::<Vec<_>>()
        ),
        (true, vec![ARCHIVE_BULLET]),
        "rigger --help succeeds, and the reset-store skill's one line naming the archive's file is \
         its store-list bullet, saying to delete it whole and to move it aside when restoring \
         events.db"
    );
}
