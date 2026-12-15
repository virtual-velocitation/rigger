//! The project spec 143's episode move is proved over: one seeding call ([`seed_episodes`]) that
//! leaves a temp project, with no `.rigger/project.id`, whose run stream holds a prelude, two
//! earlier runs and the current run, each with episodic and kept rows; whose registry is empty;
//! whose earlier episodic payloads each exceed a sqlite page, so moving them frees overflow pages
//! a reclamation can measure; and whose `.rigger/progress.db` holds the current run's
//! `progress/<run id>` stream. Beside it, the line the move prints ([`moved`]), which every suite
//! reading a move's report compares against.

use super::cli::{
    real_result_body, rigger_file, run_rigger_envs, scoped_run_stream, seed_a_supervisor_beat,
    seed_run_events, temp_project,
};
use rigger::contextgraph::TYPE_DECISION_MADE;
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

    /// `rigger reset --runs` over the project under [`Episodes::envs`]: (stdout, stderr, success).
    pub fn reset(&self) -> (String, String, bool) {
        run_rigger_envs(self.root(), &["reset", "--runs"], &self.envs())
    }
}

/// The line `rigger reset --runs` prints when it moved `moved` of `due` episode rows.
pub fn moved(moved: usize, due: usize) -> String {
    format!(
        "reset --runs: moved {moved} of {due} episode row(s) of earlier runs to .rigger/episodes.db"
    )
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
