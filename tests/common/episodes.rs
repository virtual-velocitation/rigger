//! The project spec 143's episode move is proved over: one seeding call ([`seed_episodes`]) that
//! leaves a temp project, with no `.rigger/project.id`, whose run stream holds a prelude, two
//! earlier runs and the current run, each with episodic and kept rows; whose registry is empty;
//! whose earlier episodic payloads each exceed a sqlite page, so moving them frees overflow pages
//! a reclamation can measure; and whose `.rigger/progress.db` holds the current run's
//! `progress/<run id>` stream. Beside it, the lines a reset prints ([`moved`], [`LIVE`], [`PRUNE`]),
//! which every suite reading its report compares against, and the two ways an archive that is not the
//! log's comes to stand beside it (spec 315): [`seed_a_new_log_beside_an_old_archive`] and
//! [`seed_a_log_put_back_after_a_move`]; what an archive holds, sealed or not ([`archived`]), and the
//! shape one had before it was sealed (spec 237, [`unseal`]). [`EpisodeArchive`] stands one of the
//! archives a read must not join beside the log of any project, with the words that say so.

use super::cli::{
    another_project_records, real_result_body, rigger_db, rigger_file, run_rigger_envs,
    scoped_run_stream, seed_a_supervisor_beat, seed_run_events, temp_project,
};
use super::fixtures::{
    archive_not_the_logs, seed_another_history, unreadable_archive, NOT_A_DATABASE,
    NOT_A_DATABASE_BYTES,
};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::eventstore::sqlite::{open_archive, Store};
use rigger::eventstore::{to_nanos, Direction, Event, Filter};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::{TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use std::path::{Path, PathBuf};

/// The ids of the two runs before the current one, in the order they started.
pub const EARLIER_RUNS: [&str; 2] = ["r1", "r2"];
/// The id of the current run, the last started.
pub const CURRENT_RUN: &str = "r3";

/// What [`seed_episodes`] seeded, and where.
pub struct Episodes {
    project: tempfile::TempDir,
    /// The `XDG_STATE_HOME` the commands run under: its instance registry holds no entry.
    pub state: tempfile::TempDir,
    /// `.rigger/events.db`, the log.
    pub events_db: PathBuf,
    /// `.rigger/progress.db`, the progress log holding the current run's beat.
    pub progress_db: PathBuf,
    /// The run stream's whole name in the log's file, its project prefix included.
    pub run_stream: String,
    /// [`EARLIER_RUNS`], as the log records them.
    pub earlier_runs: [String; 2],
    /// [`CURRENT_RUN`], as the log records it.
    pub current_run: String,
}

impl Episodes {
    /// The project's root, its git top-level.
    pub fn root(&self) -> &Path {
        self.project.path()
    }

    /// The environment a command runs under to read [`Episodes::state`]'s empty registry.
    pub fn envs(&self) -> [(&str, &str); 1] {
        [(
            "XDG_STATE_HOME",
            self.state.path().to_str().expect("a utf-8 state path"),
        )]
    }

    /// Put the log file `log` at [`Episodes::events_db`] in place of the one there, its write-ahead
    /// log and shared memory with it; `None` puts a new log there, which has handed out no position.
    fn replace_the_log(&self, log: Option<&Path>) {
        for side in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{side}", self.events_db.display()));
        }
        match log {
            Some(log) => drop(std::fs::copy(log, &self.events_db).expect("put the log back")),
            None => drop(Store::open(self.events_db.to_str().unwrap()).expect("a new log")),
        }
    }

    /// Record rows of another project's stream in the log, one at a time, until its newest position
    /// is past `position`.
    pub fn another_stream_grows_past(&self, position: u64) {
        let head = || {
            rigger_db(self.root(), "events.db").query_row(
                "SELECT COALESCE(MAX(position), 0) FROM events",
                [],
                |r| r.get::<_, i64>(0),
            )
        };
        while head().unwrap() as u64 <= position {
            another_project_records(self.root(), &[(TYPE_DECISION_MADE, decision("d-another"))]);
        }
    }

    /// The archive's newest position.
    pub fn archive_newest(&self) -> u64 {
        let archived = archived(self.root());
        archived
            .last()
            .expect("the archive holds a record")
            .position
    }

    /// [`Episodes::reset`], which moves the ended runs' episodes and succeeds.
    fn reset_moves(&self) {
        let (out, err, ok) = self.reset();
        assert!(
            ok && rigger_file(self.root(), EPISODE_ARCHIVE).is_file(),
            "the reset moves the episodes; stderr: {err}\n{out}"
        );
    }

    /// `rigger reset --runs` over the project under [`Episodes::envs`]: (stdout, stderr, success).
    pub fn reset(&self) -> (String, String, bool) {
        run_rigger_envs(self.root(), &["reset", "--runs"], &self.envs())
    }
}

/// The line `rigger reset --runs` prints when it moved `moved` of `due` episode rows.
pub fn moved(moved: usize, due: usize) -> String {
    format!(
        "reset --runs: moved {moved} of {due} episode row(s) of ended runs to .rigger/episodes.db"
    )
}

/// The prune's own line with every digit run masked as `#` ([`masked`]).
pub const PRUNE: &str = "reset --runs: pruned # dead-run node(s) and reclaimed # superseded edge(s) \
                     from the context graph, then compacted the graph file (reclaimed # byte(s) \
                     on disk) - every lesson, each clone's newest run, and every live edge are \
                     preserved. Besides the episode move, which prints its own lines, this prune deletes no \
                     event from the log. The one other thing `rigger reset` writes there is the \
                     one-time identity migration it runs first: on a store still under the \
                     legacy basename namespace that renames its streams and records one \
                     DecisionMade, and it prints its own line when it does";

/// The live line, naming the held step lock.
pub const LIVE: &str =
    "reset --runs: moved no episode row, since a run is live: a `rigger run` is \
                    running right now (it holds .rigger/step.lock)";

/// `line` with every run of ASCII digits replaced by one `#`.
pub fn masked(line: &str) -> String {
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

/// A spawn's request whose prompt is `prompt_bytes` long.
fn spawn_requested(id: &str, prompt_bytes: usize) -> String {
    serde_json::json!({
        "id": id,
        "unit": "u",
        "stage": "implement",
        "prompt": "p".repeat(prompt_bytes),
        "max_wall_clock": 300,
    })
    .to_string()
}

/// A decision with id `id`.
fn decision(id: &str) -> String {
    format!(r#"{{"id":"{id}","summary":"s","governs":["src/a.rs"],"supersedes":""}}"#)
}

/// A run's start.
fn run_started(run: &str) -> String {
    format!(r#"{{"run":"{run}","criteria":["c"]}}"#)
}

/// Seed the project [`Episodes`] describes and answer where it is. Each part of the stream is a
/// kept decision between two episodic spawn requests; a part below the current run carries a
/// prompt larger than the 4096-byte page, the current run a small one, answered by its result so
/// no spawn of it is pending.
pub fn seed_episodes() -> Episodes {
    const OVER_A_PAGE: usize = 6_000;
    let project = temp_project();
    let root = project.path();
    let mut rows: Vec<(&str, String)> = Vec::new();
    let mut part = |start: Option<&str>, name: &str, prompt: usize| {
        if let Some(run) = start {
            rows.push((TYPE_RUN_STARTED, run_started(run)));
        }
        rows.push((
            TYPE_SPAWN_REQUESTED,
            spawn_requested(&format!("{name}/a#0"), prompt),
        ));
        rows.push((TYPE_DECISION_MADE, decision(&format!("d-{name}"))));
        rows.push((
            TYPE_SPAWN_REQUESTED,
            spawn_requested(&format!("{name}/b#0"), prompt),
        ));
    };
    part(None, "prelude", OVER_A_PAGE);
    for run in EARLIER_RUNS {
        part(Some(run), run, OVER_A_PAGE);
    }
    part(Some(CURRENT_RUN), CURRENT_RUN, 10);
    for spawn in ["a", "b"] {
        rows.push((
            TYPE_SPAWN_RESULT,
            real_result_body(&format!("{CURRENT_RUN}/{spawn}#0")),
        ));
    }
    let rows: Vec<(&str, &str)> = rows.iter().map(|(t, b)| (*t, b.as_str())).collect();
    seed_run_events(root, &rows);
    seed_a_supervisor_beat(root);
    Episodes {
        state: tempfile::tempdir().expect("create an empty state home"),
        events_db: rigger_file(root, "events.db"),
        progress_db: rigger_file(root, "progress.db"),
        run_stream: scoped_run_stream(root),
        earlier_runs: EARLIER_RUNS.map(String::from),
        current_run: CURRENT_RUN.to_string(),
        project,
    }
}

/// [`seed_episodes`]'s project after a reset moved its ended runs' episodes and its log was deleted
/// with the archive left behind: a new log, which has handed out no position, beside an archive whose
/// newest row is past it.
pub fn seed_a_new_log_beside_an_old_archive() -> Episodes {
    let seeded = seed_episodes();
    seeded.reset_moves();
    seeded.replace_the_log(None);
    seeded
}

/// Every record of the archive beside `root`'s log, whichever way it is held, in log order.
pub fn archived(root: &Path) -> Vec<Event> {
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    let archive = open_archive(archive.to_str().unwrap(), None).expect("the archive opens");
    let all = archive.read_all(0, Direction::Forward, &Filter::default());
    all.expect("the archive reads")
}

/// Hold the archive beside `root`'s log with a row for each record, as a rigger from before the blocks
/// (spec 237) left it.
pub fn unseal(root: &Path) {
    let records = archived(root);
    drop(move_the_archive_aside(root));
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    drop(Store::open(archive.to_str().unwrap()).expect("an archive with a row for each record"));
    let rows = rigger_db(root, EPISODE_ARCHIVE);
    for e in records {
        rows.execute(
            "INSERT INTO events (position, stream, type, id, data, meta, valid_from, recorded_at, \
             revision) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                e.position as i64,
                e.stream,
                e.type_,
                e.id,
                e.data,
                serde_json::to_string(&e.meta).unwrap(),
                to_nanos(e.valid_from),
                to_nanos(e.recorded_at),
                e.revision,
            ],
        )
        .expect("the record's row");
    }
}

/// An archive no read joins, and what rigger says of it.
#[derive(Clone, Copy, Debug)]
pub enum EpisodeArchive {
    /// A file that is no database.
    NotADatabase,
    /// The archive of another log, holding a whole run of it ([`seed_another_history`]).
    AnotherLogs,
}

impl EpisodeArchive {
    /// Both of them.
    pub const EACH: [EpisodeArchive; 2] = [Self::NotADatabase, Self::AnotherLogs];

    /// Put this archive beside `root`'s log, where none stands, and answer where it is.
    pub fn stands_beside(self, root: &Path) -> PathBuf {
        let archive = rigger_file(root, EPISODE_ARCHIVE);
        assert!(!archive.exists(), "no archive stands there yet");
        match self {
            Self::NotADatabase => std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap(),
            Self::AnotherLogs => {
                let store = Store::open(archive.to_str().unwrap()).unwrap();
                seed_another_history(&store, rigger::conductor::STREAM);
            }
        }
        archive
    }

    /// What rigger says of it at `archive`.
    pub fn words(self, archive: &Path) -> String {
        match self {
            Self::NotADatabase => unreadable_archive(archive.display(), NOT_A_DATABASE),
            Self::AnotherLogs => archive_not_the_logs(archive.display()),
        }
    }
}

/// Move the archive beside `root`'s log aside, with its write-ahead log and shared memory, as the words
/// about one that cannot be joined say to; answer the directory that holds it.
pub fn move_the_archive_aside(root: &Path) -> tempfile::TempDir {
    let aside = tempfile::tempdir().expect("a directory to move the archive to");
    for side in ["", "-wal", "-shm"] {
        let name = format!("{EPISODE_ARCHIVE}{side}");
        let file = rigger_file(root, &name);
        if file.exists() {
            std::fs::copy(&file, aside.path().join(&name)).expect("copy it aside");
            std::fs::remove_file(&file).expect("take it from beside the log");
        }
    }
    aside
}

/// The run [`seed_a_log_put_back_after_a_move`] records after its copy.
const RUN_AFTER_THE_COPY: &str = "r4";

/// [`seed_episodes`]'s project with its log copied, then a run recorded, ended by another's start and
/// moved to the archive with the runs before it, and the copy put back: the log holds the earlier
/// runs' episodes the archive holds too, and none of the later run's.
pub fn seed_a_log_put_back_after_a_move() -> Episodes {
    let seeded = seed_episodes();
    let copies = tempfile::tempdir().expect("a directory for the copy");
    let copy = copies.path().join("events.db");
    std::fs::copy(&seeded.events_db, &copy).expect("copy the log");
    let request = spawn_requested(&format!("{RUN_AFTER_THE_COPY}/a#0"), 10);
    let (started, ending) = (run_started(RUN_AFTER_THE_COPY), run_started("r5"));
    seed_run_events(
        seeded.root(),
        &[
            (TYPE_RUN_STARTED, &started),
            (TYPE_SPAWN_REQUESTED, &request),
            (TYPE_RUN_STARTED, &ending),
        ],
    );
    seeded.reset_moves();
    seeded.replace_the_log(Some(&copy));
    seeded
}
