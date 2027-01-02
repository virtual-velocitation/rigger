//! Fixtures for suites that drive the compiled `rigger` binary against a throwaway project:
//! running it, seeding the stores and operator instruction files it reads, and reading back what
//! it wrote.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rigger::config::RIGGER_DIR;
use rigger::contextgraph::sqlite::Projector;
use rigger::contextgraph::{Edge, Error as GraphError, Graph, Node};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore, ExpectedRevision};
use rigger::lockfile::HeldLock;
use rigger::matters::{About, Due, Kind, Length, Matter, Who, MERGED_IN_ALTERED_FORM};
use rigger::run::{RunHeld, RunReleased, TYPE_RUN_HELD, TYPE_RUN_RELEASED};
use rigger_domain::prompt_surface::{
    fill, ANSWER_HANDED_LINE, ANSWER_LINE, ANSWER_REPLACED, ANSWER_TYPED_IN, ANSWER_UNKNOWN_LINE,
    CLAIM_LINE, QUESTION_CHOICE, QUESTION_LINE, QUESTION_THE_ORCHESTRATORS, QUESTION_THE_OWNERS,
};
use rigger_domain::questions::META_TO_THE_OWNER;

pub use super::fixtures::keyed;
use super::fixtures::{
    dated_ago, ev_value, git_answer, git_ok_with_identity, git_out, landed_run, run_held_event,
    temp_git_project_with_commit, write_file, OwnedChild, NOTHING, STAMPS,
};
use super::served::{
    body_of, http_answer, http_probe, served_ok_json, started_dash, started_dash_saying,
    EPHEMERAL_DASH,
};

/// A throwaway project directory that is its own (commit-less) git repo, so the project
/// identity the binary resolves for it is its basename, stable across every call a test makes.
pub fn temp_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create temp project");
    super::fixtures::git_init_quiet(dir.path());
    dir
}

/// A [`temp_project`] holding a root `Cargo.toml`: the marker the Rust gate template set detects.
pub fn cargo_project() -> tempfile::TempDir {
    let dir = temp_project();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
    )
    .expect("write the fixture Cargo.toml");
    dir
}

/// `root`'s workflow loaded through the production parser, which validates it.
pub fn loaded_config(root: &Path) -> rigger::config::Config {
    rigger::config_store::load(root.to_str().unwrap())
        .unwrap_or_else(|e| panic!("the scaffolded workflow must load: {e}"))
}

/// A [`temp_project`] the compiled binary accepts as a courier target: its own git repo (so the
/// store's project identity resolves normally) and an INITIALIZED event log - a courier refuses
/// to fabricate one from a cwd with no existing store (spec 05).
pub fn courier_project() -> tempfile::TempDir {
    let dir = temp_project();
    init_event_log(dir.path());
    dir
}

/// Open `root`'s `.rigger/events.db`, creating the directory, so the schema the binary appends
/// to exists.
pub fn init_event_log(root: &Path) {
    seed_rigger_dir(root);
    Store::open(
        rigger_file(root, "events.db")
            .to_str()
            .expect("a utf-8 store path"),
    )
    .expect("the event log initializes");
}

/// A [`temp_project`] with a commit identity configured and an empty `.rigger/` directory: its
/// own git repo keeps the project identity deterministic (the top-level is the fixture).
pub fn identified_git_project() -> tempfile::TempDir {
    let dir = temp_project();
    for args in [
        ["config", "user.email", "t@t"],
        ["config", "user.name", "t"],
    ] {
        super::fixtures::run_git(dir.path(), &args);
    }
    seed_rigger_dir(dir.path());
    dir
}

/// An [`identified_git_project`] whose workflow file is `workflow`, its store seeded and its
/// rigger state ignored, committed clean (a gate refuses an uncommitted tree), and the
/// [`short_scratch`] directory its gate runs under.
pub fn committed_project(workflow: &str) -> (tempfile::TempDir, tempfile::TempDir) {
    let root = identified_git_project();
    seed_store(root.path());
    write_workflow(root.path(), workflow);
    std::fs::write(root.path().join(".gitignore"), ".rigger/\n").unwrap();
    std::fs::write(root.path().join("README"), "fixture\n").unwrap();
    super::fixtures::git_ok(root.path(), &["add", "-A"]);
    super::fixtures::git_ok(root.path(), &["commit", "-q", "-m", "fixture"]);
    (root, short_scratch())
}

/// The workflow block declaring the one gate `g`, which runs `run`, under no build budget, so a
/// gate run takes no slot from a machine-wide pool.
pub fn one_gate_workflow(run: &str) -> String {
    format!("build:\n  max_concurrent: 0\ngates:\n  g:\n    run: \"{run}\"\n    kind: core\n")
}

/// `rigger <args>` in `root` with its scratch, and its runtime directory, under `scratch`:
/// (stdout, stderr, success).
pub fn rigger_in(root: &Path, scratch: &Path, args: &[&str]) -> (String, String, bool) {
    let scratch = scratch.to_str().unwrap();
    run_rigger_envs(
        root,
        args,
        &[("RIGGER_TMPDIR", scratch), ("XDG_RUNTIME_DIR", scratch)],
    )
}

/// A scratch directory whose path is short enough to hold a socket path under it: the gate socket
/// sits `rigger-<uid>/<16 hex>.sock` below the runtime directory, and the OS allows a socket path
/// only about a hundred bytes, which a long `TMPDIR` would exceed.
pub fn short_scratch() -> tempfile::TempDir {
    #[cfg(unix)]
    let base = Path::new("/tmp");
    #[cfg(not(unix))]
    let base = std::env::temp_dir();
    tempfile::Builder::new()
        .prefix("rg")
        .tempdir_in(base)
        .expect("a scratch dir")
}

/// A throwaway project directory that is deliberately NOT a git repo, so the conductor drives
/// a repo-less run (no worktrees, no run branch).
pub fn temp_repoless_project() -> tempfile::TempDir {
    tempfile::tempdir().expect("create temp project")
}

/// Where the file `name` (the `events.db` event log, the `graph.db` projection, ...) lives under
/// the state directory of a project rooted at `root`.
pub fn rigger_file(root: &Path, name: &str) -> PathBuf {
    root.join(RIGGER_DIR).join(name)
}

/// The files of the local record of `root`.
pub fn record_files(root: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(root.join(RIGGER_DIR)).unwrap();
    let files = files.map(|file| file.unwrap().path());
    let is_the_records = |file: &PathBuf| {
        let name = file.file_name().unwrap().to_string_lossy();
        name.starts_with("events.db")
    };
    files.filter(is_the_records).collect()
}

/// Copy the local record of `from` to `to`, in place of any that stands there.
pub fn copy_record(from: &Path, to: &Path) {
    for file in record_files(to) {
        std::fs::remove_file(file).unwrap();
    }
    for file in record_files(from) {
        let copy = to.join(RIGGER_DIR).join(file.file_name().unwrap());
        std::fs::copy(file, copy).unwrap();
    }
}

/// Write `<root>/.rigger/store.conn`, the per-machine file that names the project's record, holding
/// `conn` and nothing else: a server's connection string, or `sqlite:` and a local record's path.
/// Owner-only (`0o600`) on Unix, so the warning over an exposed secret stays out of every case but
/// its own test.
pub fn write_store_conn(root: &Path, conn: &str) {
    let path = rigger_file(root, "store.conn");
    std::fs::write(&path, conn).expect("write store.conn");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("lock store.conn to owner-only");
    }
}

/// Place a DIRECTORY where `<root>/.rigger/store.conn` should be a file, so reading it as the secret
/// file yields an IO error DISTINCT from NotFound - the present-but-unreadable class. This mirrors
/// the config rung's parity test exactly and is more portable than `chmod 000`, which a test running
/// as root would bypass (root reads any file), silently defeating the guard under test.
pub fn make_store_conn_unreadable(root: &Path) {
    std::fs::create_dir(root.join(".rigger").join("store.conn"))
        .expect("place a directory where store.conn goes");
}

/// A raw connection of its own to the store file `name` under `root`'s rigger dir, for reading or
/// planting what the store's API never writes.
pub fn rigger_db(root: &Path, name: &str) -> rusqlite::Connection {
    rusqlite::Connection::open(rigger_file(root, name)).unwrap()
}

/// Plant in `root`'s graph, whose schema exists, the row naming `alias` an alias of the id
/// `canonical`.
pub fn define_alias(root: &Path, alias: &str, canonical: &str) {
    rigger_db(root, "graph.db")
        .execute(
            "INSERT INTO aliases (alias, canonical_id) VALUES (?1, ?2)",
            rusqlite::params![alias, canonical],
        )
        .unwrap();
}

/// Run `rigger <args...>` in `cwd` and return (stdout, stderr, success).
pub fn run_rigger(cwd: &Path, args: &[&str]) -> (String, String, bool) {
    run_rigger_envs(cwd, args, &[])
}

/// [`run_rigger`] with the run's stdout and stderr written to files, not piped: the run is over
/// when the rigger process exits, never when the last child it left holding its output open does,
/// so a test reads what each such child had done by the time rigger itself exited.
pub fn run_rigger_to_files(cwd: &Path, args: &[&str]) -> (String, String, bool) {
    let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME for the rigger run");
    let output = tempfile::tempdir().expect("create a dir for the rigger run's output");
    let file = |name: &str| {
        std::fs::File::create(output.path().join(name)).expect("create the run's output file")
    };
    let status = rigger_command(cwd, args, &[], state.path())
        .stdin(Stdio::null())
        .stdout(file("stdout"))
        .stderr(file("stderr"))
        .status()
        .expect("failed to run the rigger binary");
    let read = |name: &str| {
        std::fs::read_to_string(output.path().join(name)).expect("read the run's output file")
    };
    (read("stdout"), read("stderr"), status.success())
}

/// Post one `UnitProposed` decision for the currently-parked spawn `spawn`, through the
/// real `rigger emit --spawn` CLI courier (`cmd_emit`, `src/main.rs`) - the established
/// native-courier idiom for a scripted (non-MCP) agent to record a decision, threading its
/// OWN spawn id into `META_SPAWN` exactly as a live MCP-tooled planner's stamped emit does.
pub fn propose_unit_via_rigger_emit(root: &Path, spawn: &str, body: &serde_json::Value) {
    let (_out, err, ok) = run_rigger(
        root,
        &["emit", "--spawn", spawn, "UnitProposed", &body.to_string()],
    );
    assert!(
        ok,
        "rigger emit --spawn {spawn} UnitProposed {body} must succeed; stderr:\n{err}"
    );
}

/// The planner's proposal of the one [`WIDGET_UNIT`](super::fixtures::WIDGET_UNIT), covering
/// [`WIDGET_CRITERION`](super::fixtures::WIDGET_CRITERION), handed to `agent`.
pub fn widget_unit(agent: &str) -> serde_json::Value {
    serde_json::json!({
        "id": super::fixtures::WIDGET_UNIT,
        "agent": agent,
        "criterion": super::fixtures::WIDGET_CRITERION,
        "needs": [],
    })
}

/// The shell an arm of [`install_fake_claude`] runs to record `unit` as the running spawn's
/// `UnitProposed`, as a planner's bound record tool records it: the built binary's `rigger emit
/// --spawn "$RIGGER_SPAWN"`, its output kept out of the session's answer, and a refused record
/// failing the launch.
pub fn emit_unit_proposed(unit: &serde_json::Value) -> String {
    format!(
        "    '{bin}' emit --spawn \"$RIGGER_SPAWN\" UnitProposed '{unit}' >&2 || exit 1\n",
        bin = super::rigger_bin().display()
    )
}

/// The shell an arm of [`install_fake_claude`] runs to record, as the running spawn, the account of the
/// piece `unit` with the answers `files`, each an entry of the account's `files`.
pub fn emit_answers(unit: &str, files: &serde_json::Value) -> String {
    emit_account(&account_answering(unit, files))
}

/// The same with what the account says the system is for, `words`.
pub fn emit_answers_and_system(unit: &str, files: &serde_json::Value, words: &str) -> String {
    let system = serde_json::json!([{"of": "system", "account": words}]);
    emit_answers_and_parts(unit, files, &system)
}

/// The same with what the account says of `parts` of the project.
pub fn emit_answers_and_parts(
    unit: &str,
    files: &serde_json::Value,
    parts: &serde_json::Value,
) -> String {
    let mut account = account_answering(unit, files);
    account["account"]["parts"] = parts.clone();
    emit_account(&account)
}

/// The account of the piece `unit` with the answers `files`.
fn account_answering(unit: &str, files: &serde_json::Value) -> serde_json::Value {
    let mut account = super::fixtures::piece_account(unit, "The system behaves as before.", "");
    account["account"]["files"] = files.clone();
    account
}

/// The shell that records `account` as the running spawn.
fn emit_account(account: &serde_json::Value) -> String {
    format!(r#""$RIGGER_TEST_BIN" emit DecisionMade '{account}' >&2"#)
}

/// The path of every output `rigger docs` reports rendering in its `stdout`, in its order.
pub fn rendered_outputs(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .map(|line| {
            line.strip_prefix("rendered ./")
                .unwrap_or_else(|| panic!("`rigger docs` prints `rendered ./<path>`; got {line:?}"))
                .to_string()
        })
        .collect()
}

/// Run `rigger <args...>` in `cwd`, asserting it exits 0 (naming its stderr when it does not),
/// and return its stdout.
pub fn run_rigger_ok(cwd: &Path, args: &[&str]) -> String {
    run_rigger_envs_ok(cwd, args, &[])
}

/// The ready-to-release handoff `rigger status` prints of `root`'s run, which closes what it says.
pub fn status_offers(root: &Path) -> Vec<String> {
    let status = run_rigger_ok(root, &["status"]);
    let offer = status
        .lines()
        .skip_while(|line| !line.starts_with("release-ready:"));
    offer.map(str::to_string).collect()
}

/// The agents `rigger status --json` prints for `root`, without what it says of the dash and of the
/// run's matters, which have no id.
pub fn status_agents(root: &Path) -> Vec<serde_json::Value> {
    let printed = run_rigger_ok(root, &["status", "--json"]);
    let printed: Vec<serde_json::Value> = serde_json::from_str(printed.trim()).unwrap();
    (printed.into_iter())
        .filter(|entry| entry.get("id").is_some())
        .collect()
}

/// What `rigger status --json` appends to the agents it lists for `root`.
pub fn beside_the_agents(root: &Path) -> Vec<serde_json::Value> {
    let printed = run_rigger_ok(root, &["status", "--json"]);
    let printed: Vec<serde_json::Value> = serde_json::from_str(printed.trim()).unwrap();
    let entries = printed.into_iter();
    entries
        .skip_while(|entry| entry.get("id").is_some())
        .collect()
}

/// The matter of the agent `agent`, at work in a run with no driver there, which has shown no sign of
/// life since `since`: nobody's yet, and the owner's at `at` by the short time its project sets, with
/// `way_on` to run.
pub fn a_silent_agent(
    agent: &str,
    since: SystemTime,
    at: SystemTime,
    is_owners: bool,
    way_on: String,
) -> Matter {
    Matter {
        kind: Kind::NoSignOfLife,
        about: About::Agents(vec![agent.to_string()]),
        since,
        who: Who::NobodyYet,
        due: Due {
            at,
            length: Length::Short,
            of_project: true,
            is_owners,
        },
        commands: vec![way_on],
        caution: None,
    }
}

/// The branch the work of [`seed_a_finished_run`]'s run is on.
pub const FINISHED_ITEM: &str = "rigger/item/x";

/// Record a finished run of the repository at `root`, its work one commit on [`ITEM`] past the `main`
/// that is checked out, and its base named `base`.
pub fn seed_a_finished_run(root: &Path, base: &str) {
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    seed_store(root);
    let start = git_out(root, &["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-b", FINISHED_ITEM]);
    write_file(&root.join("work"), b"work");
    git(&["add", "work"]);
    git(&["commit", "-q", "-m", "work"]);
    let work = git_out(root, &["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    for event in landed_run(base, &start, &work) {
        seed_on_the_run(root, event);
    }
}

/// The matter of the finished run of `events`, landed by `commands`, at rigger's own long time.
pub fn ready_to_merge(events: &[Event], is_owners: bool, commands: Vec<String>) -> Matter {
    let since = events.last().unwrap().recorded_at;
    Matter {
        kind: Kind::ReadyToMerge,
        about: About::Run,
        since,
        who: Who::NobodyYet,
        due: Due {
            at: since + rigger::watch::DEAD_DRIVER_QUIET_BOUND,
            length: Length::Long,
            of_project: false,
            is_owners,
        },
        commands,
        caution: Some(MERGED_IN_ALTERED_FORM),
    }
}

/// Run `rigger <args...>` in `cwd` with `envs` set ([`run_rigger_envs`]), asserting it exits 0
/// (naming its stderr when it does not), and return its stdout.
pub fn run_rigger_envs_ok(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
    let (out, err, ok) = run_rigger_envs(cwd, args, envs);
    assert!(ok, "rigger {} must exit 0; stderr:\n{err}", args.join(" "));
    out
}

/// Write each file of the operator layer `layer` into `root`'s `.rigger/instructions/` as
/// `<name>.md` holding its body.
pub fn write_operator_layer(root: &Path, layer: &[rigger::instructions::Instruction]) {
    let dir = super::fixtures::instructions_dir(root);
    for ins in layer {
        std::fs::write(dir.join(format!("{}.md", ins.name)), &ins.body).unwrap();
    }
}

/// Write `body` as the file `name` into `root`'s seat directory, `.rigger/seat/`, created.
pub fn write_seat_file(root: &Path, name: &str, body: &str) {
    let seat = super::fixtures::created_dir(super::fixtures::seat_dir(root));
    std::fs::write(seat.join(name), body).unwrap();
}

/// Run `rigger validate` in `root` and assert it succeeds and that the lines of its stderr warning
/// of a built-in instruction an operator file shadows are `advisories`, in order.
pub fn assert_validate_names_the_shadowed_built_ins(root: &Path, advisories: &[&str]) {
    let (_out, err, ok) = run_rigger(root, &["validate"]);
    assert!(
        ok,
        "validate succeeds beside its shadow advisories; stderr:\n{err}"
    );
    assert_eq!(
        lines_where(&err, |line| line.contains("built-in instruction")),
        advisories,
        "validate warns once per shadowed built-in and of no other; stderr:\n{err}"
    );
}

/// Assert that over `root`, whose operator layer replaces the communication built-in, switches the
/// working-discipline built-in off and adds one file that shadows nothing, `rigger instructions`
/// prints each built-in with its state, `rigger validate` warns once per shadowed built-in on a
/// success exit with the same lines on the repeat, and `rigger prime`, after its count line, names
/// the built-ins in force and the unshadowed file count.
pub fn assert_reporters_name_the_shadowing_layer_states(root: &Path) {
    use super::fixtures::SHADOWING_LAYER_ADVISORIES;
    assert_instructions_render_the_shadowing_layer(root, &[]);
    for _ in 0..2 {
        assert_validate_names_the_shadowed_built_ins(root, &SHADOWING_LAYER_ADVISORIES);
    }
    assert_prime_names_the_shadowing_layer_states(root, &[]);
}

/// The instructions-in-force line `rigger prime` prints run in `cwd` with `envs` set
/// ([`run_rigger_envs_ok`]), over a log holding no open obligation: its first line inside a run (a
/// [`RUN_MARKERS`](super::RUN_MARKERS) variable among `envs`), and outside one the line after
/// `nothing owed`, which it asserts prime opens with.
pub fn prime_in_force_line(cwd: &Path, envs: &[(&str, &str)]) -> Option<String> {
    let out = run_rigger_envs_ok(cwd, &["prime"], envs);
    let mut lines = out.lines();
    if !envs
        .iter()
        .any(|(name, _)| super::RUN_MARKERS.contains(name))
    {
        assert_eq!(
            lines.next(),
            Some("nothing owed"),
            "outside a run `rigger prime` opens with what is owed; stdout:\n{out}"
        );
    }
    lines.next().map(str::to_string)
}

/// The environment of a run's spawn: `rigger::driver::SPAWN_ENV` set.
pub const INSIDE_A_SPAWN: &[(&str, &str)] = &[(rigger::driver::SPAWN_ENV, "s-1")];

/// The environment beside a gate's channel: `rigger::gate_channel::GATE_SOCKET_ENV` set to a
/// socket nothing serves.
pub const BESIDE_A_GATE_CHANNEL: &[(&str, &str)] =
    &[(rigger::gate_channel::GATE_SOCKET_ENV, "/nowhere/gate.sock")];

/// What a dash says of a record that did not answer it in time.
pub const DID_NOT_ANSWER: &str = "the record did not answer within 500 ms";

/// A server's address that takes connections and never answers, and the connection string of a record
/// there: the client waits for the answer longer than a test runs, on one connection.
pub fn silent_server() -> (std::net::TcpListener, String) {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    silent.set_nonblocking(true).unwrap();
    let port = silent.local_addr().unwrap().port();
    let conn = format!("kurrentdb://127.0.0.1:{port}/?tls=false&gossipTimeout=600000");
    (silent, conn)
}

/// Overwrite `root`'s `.rigger/events.db` with bytes that are not a database.
pub fn corrupt_the_store(root: &Path) {
    std::fs::write(
        rigger_file(root, "events.db"),
        super::fixtures::NOT_A_DATABASE_BYTES,
    )
    .unwrap();
}

/// One step of a `rigger prime` table over one project: the case, the step taken before the
/// call, the environment prime runs in, its whole stdout and whether it exits 0.
pub type PrimeStep<'a> = (
    &'a str,
    Box<dyn Fn() + 'a>,
    &'a [(&'a str, &'a str)],
    String,
    bool,
);

/// Take each of `steps` in order over the project at `root`, running `rigger prime` there after
/// each, and assert its whole stdout and its exit: a call that exits 0 writes nothing to stderr,
/// and one that fails names SQLite's `file is not a database`
/// ([`NOT_A_DATABASE`](super::fixtures::NOT_A_DATABASE)).
pub fn assert_prime_steps<'a>(root: &Path, steps: impl IntoIterator<Item = PrimeStep<'a>>) {
    for (case, step, envs, stdout, exits_0) in steps {
        step();
        let (out, err, ok) = run_rigger_envs(root, &["prime"], envs);
        let stderr_as_expected = if ok {
            err.is_empty()
        } else {
            err.contains(super::fixtures::NOT_A_DATABASE)
        };
        assert_eq!(
            (out, ok, stderr_as_expected),
            (stdout, exits_0, true),
            "{case}; stderr:\n{err}"
        );
    }
}

/// A reporter assertion: it runs one instruction reporter (`rigger prime`, `rigger instructions`)
/// in a directory with the given environment set, and asserts what it printed.
pub type Reporter = fn(&Path, &[(&str, &str)]);

/// Both instruction reporters' assertions over the named-entry fixture: `rigger instructions`,
/// then `rigger prime`.
pub const INSTRUCTION_REPORTERS: [Reporter; 2] = [
    assert_instructions_render_the_shadowing_layer,
    assert_prime_names_the_shadowing_layer_states,
];

/// Run each of [`INSTRUCTION_REPORTERS`] in `cwd` with `envs` set.
pub fn assert_reporters_in(cwd: &Path, envs: &[(&str, &str)]) {
    for report in INSTRUCTION_REPORTERS {
        report(cwd, envs);
    }
}

/// Run the placement assertion `placed` - a reporter run from one place in the project - for each
/// of [`INSTRUCTION_REPORTERS`], in a committed git project with a store and in one before any
/// store exists.
pub fn assert_each_reporter_with_and_without_a_store(placed: fn(&Path, Reporter)) {
    for store in [true, false] {
        for report in INSTRUCTION_REPORTERS {
            let proj = super::fixtures::temp_git_project_with_commit();
            if store {
                seed_store(proj.path());
            }
            placed(proj.path(), report);
        }
    }
}

/// Write the named-entry fixture (`shadowing_operator_layer`) into the project at `root`, then run
/// the reporter assertion `report` at `root` and in its subdirectory: the reporter reads the
/// project's instruction layer from either, never the subdirectory's own.
pub fn assert_reported_from_below(root: &Path, report: Reporter) {
    write_operator_layer(root, &super::fixtures::shadowing_operator_layer());
    report(root, &[]);
    report(&super::fixtures::subdirectory_of(root), &[]);
}

/// Write the named-entry fixture (`shadowing_operator_layer`) into the committed git project at
/// `root`, uncommitted, add the linked worktree `worktree` places - nested under the project
/// ([`super::git::nested_worktree`]) or relocated outside it ([`super::git::relocated_worktree`]) -
/// which therefore checks none of that layer out, write another layer
/// (`house_and_team_operator_layer`) into the worktree's own `.rigger/instructions/`, then run the
/// reporter assertion `report` in the worktree: the reporter reads the main checkout's layer, never
/// the worktree's own.
pub fn assert_reported_from_a_worktree(
    root: &Path,
    report: Reporter,
    worktree: fn(&Path, &str) -> PathBuf,
) {
    write_operator_layer(root, &super::fixtures::shadowing_operator_layer());
    let wt = worktree(root, "rigger-wt-reporter-layer");
    write_operator_layer(&wt, &super::fixtures::house_and_team_operator_layer());
    report(&wt, &[]);
}

/// Write the named-entry fixture (`shadowing_operator_layer`) into the project at `root`, then run
/// the reporter assertion `report` there with the gate store fence
/// (`rigger::gate::STORE_FENCE_ENV`) pinned to a scratch store outside the project, as a gate's
/// own process runs a reporter: it reports the project's layer, the same lines as an unfenced run,
/// since the fence isolates the store and never names the project's root.
pub fn assert_reported_under_the_store_fence(root: &Path, report: Reporter) {
    write_operator_layer(root, &super::fixtures::shadowing_operator_layer());
    let (_scratch, fence) = scratch_store_fence();
    report(root, &[(rigger::gate::STORE_FENCE_ENV, fence.as_str())]);
}

/// A scratch directory, and the path inside it a test pins the gate store fence
/// (`rigger::gate::STORE_FENCE_ENV`) to: a store outside every project, which the binary creates.
/// The directory must outlive the process it fences.
pub fn scratch_store_fence() -> (tempfile::TempDir, String) {
    let scratch = tempfile::tempdir().expect("create the fence's scratch dir");
    let fence = scratch.path().join("store-fence");
    let fence = fence.to_str().unwrap().to_string();
    (scratch, fence)
}

/// `rigger instructions` run in `cwd` prints the layers of the named-entry fixture
/// (`shadowing_operator_layer`) its project holds: each built-in with its state, then the
/// unshadowed file.
pub fn assert_instructions_render_the_shadowing_layer(cwd: &Path, envs: &[(&str, &str)]) {
    assert_eq!(
        run_rigger_envs_ok(cwd, &["instructions"], envs),
        super::fixtures::rendered_shadowing_layer(),
        "`rigger instructions` prints each built-in with its state, then the unshadowed file"
    );
}

/// `rigger prime` run in `cwd` prints the in-force line of the named-entry fixture
/// (`shadowing_operator_layer`) its project holds ([`prime_in_force_line`]).
pub fn assert_prime_names_the_shadowing_layer_states(cwd: &Path, envs: &[(&str, &str)]) {
    assert_eq!(
        prime_in_force_line(cwd, envs).as_deref(),
        Some(super::fixtures::SHADOWING_LAYER_IN_FORCE_LINE),
        "`rigger prime` names the built-ins in force and the unshadowed file count"
    );
}

/// Run `rigger graph --around <seed> --depth <depth>` in `cwd` ([`run_rigger`]) and return
/// (stdout past the honesty label, stderr, success).
pub fn run_around(cwd: &Path, seed: &str, depth: i64) -> (String, String, bool) {
    let (out, err, ok) = run_rigger(
        cwd,
        &["graph", "--around", seed, "--depth", &depth.to_string()],
    );
    (if ok { past_label(&out) } else { out }, err, ok)
}

/// `rigger <args>` at `root`, a graph read asserted to succeed, as its answer past the honesty
/// label that heads it.
pub fn graph_ok(root: &Path, args: &[&str]) -> String {
    past_label(&run_rigger_ok(root, args))
}

/// A graph answer's stdout split at the end of its first line: the honesty label (6.1), asserted
/// to open with `describes `, and everything under it.
pub fn label_and_answer(out: &str) -> (&str, &str) {
    let (label, answer) = out.split_once('\n').unwrap_or((out, ""));
    assert!(
        label.starts_with("describes "),
        "a graph answer opens with its honesty label; stdout:\n{out}"
    );
    (label, answer)
}

/// A graph answer's stdout past the honesty label block that heads it (6.1): the label, which
/// `around_prints_the_label_first` pins, and the hidden-test line placed under it when the tests
/// filter hid tests proving the answer, which `around_and_show_count_the_hidden_tests_proving_what_they_show`
/// pins.
pub fn past_label(out: &str) -> String {
    let answer = label_and_answer(out).1;
    let (first, rest) = answer.split_once('\n').unwrap_or((answer, ""));
    let counted = first
        .split_once(' ')
        .and_then(|(n, _)| n.parse().ok())
        .and_then(rigger::code_view::tests_hidden_line);
    if counted.as_deref() == Some(first) {
        rest.to_string()
    } else {
        answer.to_string()
    }
}

/// The lines of a lookup reply from the `### <term>` heading that opens `term`'s block on; none
/// when no line is that heading.
pub fn from_lookup_heading<'a>(reply: &'a str, term: &str) -> impl Iterator<Item = &'a str> {
    let heading = format!("### {term}");
    reply.lines().skip_while(move |l| *l != heading)
}

/// Every printed `node <id> <kind>` line of a `rigger graph --around` transcript, parsed into its
/// id, so an assertion is exact (never a substring match against an edge line).
pub fn graph_node_ids(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            l.trim_start()
                .strip_prefix("node ")
                .and_then(|rest| rest.split_whitespace().next())
                .map(str::to_string)
        })
        .collect()
}

/// Every printed `edge <from> -<rel>-> <to>` line of a `rigger graph --around` transcript, parsed
/// into its (from, rel, to) triple - never substring-matched, so an assertion about which edges
/// printed is a claim about the parsed fields, not a text search a coincidental substring could
/// satisfy.
pub fn edge_lines(out: &str) -> Vec<(String, String, String)> {
    out.lines()
        .filter_map(|l| {
            let rest = l.trim_start().strip_prefix("edge ")?;
            let (from, rest) = rest.split_once(" -")?;
            let (rel, to) = rest.split_once("-> ")?;
            Some((
                from.trim().to_string(),
                rel.trim().to_string(),
                to.trim().to_string(),
            ))
        })
        .collect()
}

/// Run `rigger <args...>` in `cwd` with extra environment `envs` and return
/// (stdout, stderr, success).
pub fn run_rigger_envs(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> (String, String, bool) {
    // Bound to `_state` so the dir lives until after the command runs.
    let (_state, child) = spawn_rigger(cwd, args, envs, &[]);
    rigger_outcome(child)
}

/// Run `rigger <args...>` in `cwd` with each variable named in `unset` removed from the
/// environment it inherits, and return (stdout, stderr, success).
pub fn run_rigger_without(cwd: &Path, args: &[&str], unset: &[&str]) -> (String, String, bool) {
    let (_state, child) = spawn_rigger(cwd, args, &[], unset);
    rigger_outcome(child)
}

/// The first executable named `tool` on the ambient `PATH`, which the test needs there.
pub fn ambient_tool(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join(tool))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("`{tool}` must be on PATH for this test"))
}

/// `dir` made a `PATH` directory holding each of `tools` as a symlink to its [`ambient_tool`], so a
/// `PATH` of `dir` finds exactly those tools whatever else the machine has installed, and no test
/// writes a file it then executes.
#[cfg(unix)]
pub fn ambient_tools_bin(dir: &Path, tools: &[&str]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    for tool in tools {
        std::os::unix::fs::symlink(ambient_tool(tool), dir.join(tool)).unwrap();
    }
    dir.to_path_buf()
}

/// The directory holding the stand-in agent binary [`rigger_command`] puts on every `PATH`: a
/// `claude` linked to the ambient `false`, so whatever it is asked it prints nothing and fails. It
/// lives in the test target's scratch directory, made by whichever test process reaches it first
/// and shared by the rest.
#[cfg(unix)]
fn no_report_agent_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-login-report");
    std::fs::create_dir_all(&dir).unwrap();
    match std::os::unix::fs::symlink(ambient_tool("false"), dir.join("claude")) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            panic!(
                "the stand-in agent binary links into {}: {e}",
                dir.display()
            )
        }
        _ => dir,
    }
}

/// `path` with [`no_report_agent_dir`] ahead of its first entry the ambient `PATH` holds, so the
/// rigger a test runs finds the stand-in agent binary before the machine's own, and a stand-in the
/// test put ahead of those entries before both; a `path` holding no ambient entry, one a test built
/// to hold only the tools it names, comes back whole.
#[cfg(unix)]
fn behind_the_no_report_agent(path: &str) -> std::ffi::OsString {
    let ambient: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut entries: Vec<PathBuf> = std::env::split_paths(path).collect();
    let first_ambient = entries
        .iter()
        .position(|entry| !entry.as_os_str().is_empty() && ambient.contains(entry));
    if let Some(first_ambient) = first_ambient {
        entries.insert(first_ambient, no_report_agent_dir());
    }
    std::env::join_paths(entries).expect("a PATH's own entries join back into one")
}

/// The ambient `PATH` with every directory holding a `tool` removed, so a lookup of `tool` fails
/// whatever the machine running the test has installed; `git` and the coreutils stay found only
/// where no directory holding them also holds `tool`.
pub fn path_without(tool: &str) -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|dir| !dir.is_empty() && !Path::new(dir).join(tool).exists())
        .collect::<Vec<_>>()
        .join(":")
}

/// [`run_rigger_envs`] bounded in time: `rigger <args...>` in `cwd` with extra environment `envs`,
/// spawned and polled up to `tries` times 25 ms apart ([`super::fixtures::wait_until_for`]),
/// `meanwhile` handed its pid at each poll while it runs. Its (stdout, stderr, success) once it
/// ends within them, or `None` once they are spent. The process is owned ([`OwnedChild`]) until it
/// ends, so once the tries are spent, or a panic in `meanwhile` unwinds out of this, it is ended
/// and reaped through its handle. Its output is read once it has ended, so it suits a command
/// whose output fits a pipe.
pub fn run_rigger_within(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    tries: u32,
    mut meanwhile: impl FnMut(u32),
) -> Option<(String, String, bool)> {
    let (_state, child) = spawn_rigger(cwd, args, envs, &[]);
    let pid = child.id();
    let mut child = OwnedChild::new(child);
    let ended = super::fixtures::wait_until_for(tries, || {
        meanwhile(pid);
        !matches!(child.child().try_wait(), Ok(None))
    });
    if !ended {
        return None;
    }
    Some(rigger_outcome(child.into_child()))
}

/// A call of `rigger <args...>` under way, its stdout and stderr written to files, so a test reads
/// what it has printed while it runs. The process is owned ([`OwnedChild`]): a call dropped before it
/// ends is ended and reaped through its handle, as a call ended from outside is.
pub struct LiveCall {
    child: OwnedChild,
    /// Holds the call's state home and what it prints.
    dir: tempfile::TempDir,
}

impl LiveCall {
    /// How many polls, 25 ms apart ([`super::fixtures::wait_until_for`]), a call is given to print
    /// what a test waits for, or to end: a minute.
    const TRIES: u32 = 2400;

    /// Start `rigger <args...>` in `cwd` with extra environment `envs` ([`rigger_command`]), its
    /// stdin closed.
    pub fn start(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("a directory for the call's state and output");
        let state = dir.path().join("state");
        std::fs::create_dir(&state).expect("the call's state home");
        let printed = |name: &str| {
            std::fs::File::create(dir.path().join(name)).expect("a file the call prints to")
        };
        let child = rigger_command(cwd, args, envs, &state)
            .stdin(Stdio::null())
            .stdout(printed("out"))
            .stderr(printed("err"))
            .spawn()
            .expect("the rigger binary starts");
        let child = OwnedChild::new(child);
        LiveCall { child, dir }
    }

    /// What the call has printed so far on `stream`, `out` or `err`.
    fn said(&self, stream: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(stream)).expect("what the call printed")
    }

    /// Whether the call still runs.
    fn runs(&mut self) -> bool {
        matches!(self.child.child().try_wait(), Ok(None))
    }

    /// What the call has printed on stdout once `seen` holds of it, the call still under way. Panics
    /// with what it printed when the call ends first, or a minute passes.
    pub fn printed(&mut self, seen: impl Fn(&str) -> bool) -> String {
        let mut out = String::new();
        let waited = super::fixtures::wait_until_for(Self::TRIES, || {
            out = self.said("out");
            seen(&out) || !self.runs()
        });
        assert!(
            waited && seen(&out) && self.runs(),
            "the call prints what is waited for and goes on; stdout:\n{out}\nstderr:\n{}",
            self.said("err")
        );
        out
    }

    /// What a call of `rigger critique` has printed so far once it waits for its author, which it says
    /// past `since`, what it had printed when a test last read it: it then gives the command that closes
    /// the text.
    pub fn waiting(&mut self, since: &str) -> String {
        self.printed(|out| {
            let further = out.strip_prefix(since).unwrap_or_default();
            further.contains(": rigger emit ") && further.ends_with('\n')
        })
    }

    /// The call's (stdout, stderr, success) once it has ended by itself. Panics with what it
    /// printed when a minute passes first.
    pub fn ended(mut self) -> (String, String, bool) {
        let ended = super::fixtures::wait_until_for(Self::TRIES, || !self.runs());
        let (out, err) = (self.said("out"), self.said("err"));
        assert!(ended, "the call ends; stdout:\n{out}\nstderr:\n{err}");
        let status = self.child.child().wait().expect("the ended call is reaped");
        (out, err, status.success())
    }
}

/// `rigger <args...>` in `cwd` with extra environment `envs` ([`rigger_command`]) and each variable
/// named in `unset` removed, spawned under a fresh `XDG_STATE_HOME`, its stdin closed and its
/// stdout and stderr piped as `Command::output` runs a command; the state dir is returned beside
/// the child, which it must outlive.
fn spawn_rigger(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    unset: &[&str],
) -> (tempfile::TempDir, Child) {
    let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME for the rigger run");
    let mut command = rigger_command(cwd, args, envs, state.path());
    for name in unset {
        command.env_remove(name);
    }
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn the rigger binary");
    (state, child)
}

/// The (stdout, stderr, success) of the rigger run `child` ([`spawn_rigger`]), read once it ends.
fn rigger_outcome(child: Child) -> (String, String, bool) {
    let out = child
        .wait_with_output()
        .expect("wait for the rigger run to end");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.success(),
    )
}

/// Run `rigger <args>` in `cwd` with the checked-in prompt-capture agent first on PATH as
/// `claude`, assert the command succeeds, and return the system prompt the last agent it spawned
/// was handed: the text of the file its `--system-prompt-file` named.
pub fn run_capturing_system_prompt(cwd: &Path, args: &[&str]) -> String {
    run_capturing_system_prompt_and_stdin(cwd, args).0
}

/// [`run_capturing_system_prompt`], returning beside that system prompt the stdin the same agent
/// was handed: the headless host's first stream-json line, or everything the cli host wrote.
pub fn run_capturing_system_prompt_and_stdin(cwd: &Path, args: &[&str]) -> (String, String) {
    let work = tempfile::tempdir().unwrap();
    let path = super::repo::stub_path(work.path(), "claude", Some("prompt-capture-agent.sh"));
    let (out, err, ok) = run_rigger_envs(
        cwd,
        args,
        &[
            ("PATH", &path),
            (
                super::fixtures::PROMPT_CAPTURE_DIR,
                work.path().to_str().unwrap(),
            ),
        ],
    );
    assert!(
        ok,
        "rigger {args:?} must succeed; stderr: {err}\nstdout: {out}"
    );
    (
        super::fixtures::captured(work.path(), "system-prompt"),
        super::fixtures::captured(work.path(), "stdin"),
    )
}

/// `rigger setup` in `cwd` with extra environment `envs`, which must succeed: its stdout.
pub fn setup_ok(cwd: &Path, envs: &[(&str, &str)]) -> String {
    let (out, err, ok) = run_rigger_envs(cwd, &["setup"], envs);
    assert!(ok, "setup must succeed; stdout: {out} stderr: {err}");
    out
}

/// `rigger <args...>` in `cwd` with extra environment `envs`, as [`run_rigger_envs`] runs it, for
/// a caller that spawns it and acts while it runs; `state` must outlive the process. Its `PATH`
/// finds the stand-in agent binary that gives no report ahead of the machine's own
/// ([`behind_the_no_report_agent`]).
pub fn rigger_command(cwd: &Path, args: &[&str], envs: &[(&str, &str)], state: &Path) -> Command {
    let mut cmd = super::rigger_courier();
    cmd.args(args).current_dir(cwd);
    // The step path auto-starts a persistent, detached run dashboard (spec 39, criterion 1);
    // opt out so these short-lived integration invocations never spawn a real dashboard
    // process that would outlive the test. Set before the caller's envs so a test could still
    // override it.
    cmd.env("RIGGER_NO_DASH", "1");
    // The step/run/serve paths register this instance in the machine-global registry under
    // XDG_STATE_HOME (spec 50, criterion 2). Default it to a per-invocation temp dir so the
    // many tests that drive those paths never seed a phantom into the operator's real
    // ~/.local/state/rigger/instances - a live discovery entry, rooted at a since-deleted test
    // tempdir, that a running dash would otherwise pick up. Set before the caller's envs so the
    // registry tests that pass an explicit XDG_STATE_HOME (to read the registry back) still
    // override it.
    cmd.env("XDG_STATE_HOME", state);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    // No rigger a test runs reaches the machine's own agent binary: the caller's `PATH`, else the
    // ambient one, goes behind the stand-in that gives no report.
    #[cfg(unix)]
    {
        let path = envs.iter().rev().find(|(k, _)| *k == "PATH").map_or_else(
            || std::env::var("PATH").unwrap_or_default(),
            |(_, path)| path.to_string(),
        );
        cmd.env("PATH", behind_the_no_report_agent(&path));
    }
    cmd
}

/// A [`temp_project`] that already carries an empty `.rigger/` dir.
pub fn temp_rigger_project() -> tempfile::TempDir {
    let dir = temp_project();
    seed_rigger_dir(dir.path());
    dir
}

/// A [`temp_project`] carrying an empty `.rigger/events.db` ([`seed_store`]) - the store a prior
/// run would have created, which every store-opening courier requires before it appends.
pub fn temp_store_project() -> tempfile::TempDir {
    let dir = temp_project();
    seed_store(dir.path());
    dir
}

/// What is at a project's `.rigger/keeper.out`, the file a session's keeper appends what its end
/// left running to when it could not tell its driver.
#[derive(Debug, PartialEq, Eq)]
pub enum KeeperOutput {
    /// Nothing is at the path.
    Nothing,
    /// A file holding this text that its owner can write.
    File(String),
    /// A file holding this text that its owner cannot write, which a take, opening it to read and
    /// to write, cannot open.
    ReadOnly(String),
    /// A directory, which no take can read.
    Directory,
}

/// Where `root`'s `.rigger/keeper.out` lives.
pub fn keeper_output_path(root: &Path) -> PathBuf {
    rigger_file(root, "keeper.out")
}

/// Places `at` at `root`'s `.rigger/keeper.out`, as keepers that could not tell their driver
/// would have left it, a [`KeeperOutput::ReadOnly`] then made read-only.
pub fn seed_keeper_output(root: &Path, at: &KeeperOutput) {
    let path = keeper_output_path(root);
    match at {
        KeeperOutput::Nothing => {}
        KeeperOutput::File(text) => std::fs::write(&path, text).expect("seed keeper.out"),
        KeeperOutput::ReadOnly(text) => {
            std::fs::write(&path, text).expect("seed keeper.out");
            let mut permissions = std::fs::metadata(&path)
                .expect("stat keeper.out")
                .permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(&path, permissions).expect("make keeper.out read-only");
        }
        KeeperOutput::Directory => std::fs::create_dir(&path).expect("seed a keeper.out directory"),
    }
}

/// What is at `root`'s `.rigger/keeper.out`.
pub fn keeper_output(root: &Path) -> KeeperOutput {
    let path = keeper_output_path(root);
    if path.is_dir() {
        return KeeperOutput::Directory;
    }
    match std::fs::read_to_string(&path) {
        Ok(text)
            if std::fs::metadata(&path)
                .expect("stat keeper.out")
                .permissions()
                .readonly() =>
        {
            KeeperOutput::ReadOnly(text)
        }
        Ok(text) => KeeperOutput::File(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => KeeperOutput::Nothing,
        Err(error) => panic!("{} could not be read: {error}", path.display()),
    }
}

/// Two lines session keepers left running, as `.rigger/keeper.out` holds them in a take table's
/// rows ([`assert_the_take`]): two, so a row pins their order.
pub const KEEPER_LINES: &str = "a keeper's first line\na keeper's second line\n";

/// One `rigger` call: its arguments and the environment it runs in.
pub type RiggerCall<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);

/// One row of a take table ([`assert_the_take`]): the case; what readies the project before any
/// call, answering the lock it holds through the calls and the [`failure_line`] the last call
/// fails on with nothing at `.rigger/keeper.out`, `None` where it succeeds; what is at the path
/// before the calls; the calls in order; the lines the last call prints, `{path}` standing for the
/// path; how many lines of what it prints with nothing at the path come before them; and what is
/// at the path after.
pub type TakeRow<'a> = (
    &'a str,
    fn(&Path) -> (Option<HeldLock>, Option<String>),
    KeeperOutput,
    Vec<RiggerCall<'a>>,
    &'a [&'a str],
    usize,
    KeeperOutput,
);

/// Asserts what a taker of what session keepers left running does over one [`TakeRow`]: in a
/// [`temp_store_project`] readied by the row, the last call run with nothing at
/// `.rigger/keeper.out` fails on the row's line or succeeds, and once the path holds the row's
/// seed, the calls in order end in the last printing on stdout the row's lines where it says,
/// among what it printed with nothing at the path, and the same on stderr, exiting as it did then,
/// with the row's after at the path.
pub fn assert_the_take((case, ready, seeded, calls, printed, before, after): TakeRow) {
    let dir = temp_store_project();
    let root = dir.path();
    let (lock, refusal) = ready(root);
    let (args, envs) = *calls.last().expect("a row makes a call");
    let (baseline, baseline_err, baseline_ok) = run_rigger_envs(root, args, envs);
    seed_keeper_output(root, &seeded);
    let mut last = None;
    for (args, envs) in &calls {
        last = Some(run_rigger_envs(root, args, envs));
    }
    let (out, err, ok) = last.expect("a row makes a call");
    drop(lock);
    let path = keeper_output_path(root).display().to_string();
    let mut expected = steady(&baseline);
    expected.splice(
        before..before,
        printed.iter().map(|line| line.replace("{path}", &path)),
    );
    assert_eq!(
        (
            failure_line(baseline_ok, &baseline_err),
            steady(&out),
            err,
            ok,
            keeper_output(root)
        ),
        (refusal, expected, baseline_err, baseline_ok, after),
        "{case}"
    );
}

/// The lines of `out`, what a rigger command printed, a `rigger status` HELD line's duration
/// aside ([`held_line_parts`]): the wall clock decides it.
fn steady(out: &str) -> Vec<String> {
    out.lines()
        .map(|line| match held_line_parts(line) {
            Some((_, rest)) => format!("HELD - {rest}"),
            None => line.to_string(),
        })
        .collect()
}

/// Run `rigger <args...>` in `cwd` with the machine-global instance registry redirected into
/// the CALLER-OWNED `state_home`, so a sequence of calls reads back and re-writes the same
/// registry directory.
pub fn run_rigger_in_state_home(cwd: &Path, state_home: &Path, args: &[&str]) -> Output {
    rigger_command(cwd, args, &[], state_home)
        .output()
        .expect("the rigger binary runs")
}

/// Run `rigger <args>` with extra environment `envs` from the empty directory `dir` with `dir`
/// deleted: a spawn cannot enter a directory already gone, so a shell enters it, removes it and
/// execs the binary, with the environment [`rigger_command`] sets, and the process starts with no
/// working directory to read.
pub fn run_rigger_from_deleted(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME for the rigger run");
    let rigger = rigger_command(dir, args, envs, state.path());
    let mut shell = Command::new("sh");
    shell
        .args(["-c", r#"cd "$1" && rmdir "$1" && shift && exec "$@""#, "sh"])
        .arg(dir)
        .arg(rigger.get_program())
        .args(rigger.get_args());
    for (name, value) in rigger.get_envs() {
        match value {
            Some(value) => shell.env(name, value),
            None => shell.env_remove(name),
        };
    }
    shell.output().expect("the shell runs the rigger binary")
}

/// `rigger emit <typ> <json>` in `root`, asserting it succeeds.
pub fn emit(root: &Path, typ: &str, json: &str) {
    let (_o, err, ok) = run_rigger(root, &["emit", typ, json]);
    assert!(ok, "emit {typ} must succeed; stderr: {err}");
}

/// [`emit`] of the `DecisionMade` `payload`.
pub fn emit_decision(root: &Path, payload: &serde_json::Value) {
    emit(root, "DecisionMade", &payload.to_string());
}

/// What the emit surface answers the type `typ`, which no agent may emit: the sentence of its
/// refusal that names the type and the types an agent may emit.
pub fn emit_refused(typ: &str) -> String {
    format!(
        "refusing to emit {typ:?}: only agent context events (DecisionMade, ReviewFinding, \
         LessonLearned, UnitProposed) may be emitted this way."
    )
}

/// The error the headless host hands back for spawn `id` when its session ended with no result
/// under `class`, `tail` the stderr tail it kept, the class marked as the conductor reads it.
pub fn no_result_failure(id: &str, class: &str, tail: &str) -> String {
    format!(
        "\u{2}{class}\u{2}claude_code driver: {id:?}: the agent stream ended with no result \
         (class {class}; stderr tail: {tail})"
    )
}

/// Hold the meeting of `spec`'s current text in the project at `root` (specs 229 and 232): one call
/// of `rigger critique <spec>` with the checked-in critique stub, in which each seat's n-th turn says
/// `says[n]`, and each past the last that one again, but for a seat `seats` gives words of its own.
/// The stub is first on `PATH` for that one call only, so a fixture's own fake agent keeps its `PATH`
/// slot for the run it drives. Asserts the verb succeeded and returns its stdout. The call ends once
/// the text is settled: one whose seats leave words open waits for its author.
pub fn hold_meeting(root: &Path, spec: &str, says: &[&str], seats: &[(&str, &[&str])]) -> String {
    let work = tempfile::tempdir().expect("a work directory for the critique stub");
    let path = super::repo::write_critique_stub(work.path(), says);
    for (seat, says) in seats {
        super::repo::critique_stub_seat(work.path(), seat, says);
    }
    let (out, err, ok) = run_rigger_envs(root, &["critique", spec], &[("PATH", path.as_str())]);
    assert!(
        ok,
        "rigger critique {spec} must hold the meeting; stderr:\n{err}"
    );
    out
}

/// Settle `spec`'s current text in the project at `root`: its meeting ([`hold_meeting`]) with every
/// seat saying [`NOTHING`], so a new run on it under a workflow naming a critic is not refused.
pub fn settle_spec(root: &Path, spec: &str) {
    let out = hold_meeting(root, spec, &[NOTHING], &[]);
    let (_turns, stands) = Standing::read(&out, "rigger critique: ", &[]);
    assert_eq!(stands, Standing::settled(), "{spec} is settled:\n{out}");
}

/// What `rigger critique` and the refusal of a new run say of where a spec's meeting stands: the
/// facts a person acts on, never the words around them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// The seats each line that ends in a list of them names, in line order: those that owe a turn,
    /// then those that had not spoken when a close was recorded.
    pub named: Vec<Vec<String>>,
    /// The commands it gives, in line order, a decision's data read as what it governs and what it
    /// resolves.
    pub commands: Vec<String>,
}

impl Standing {
    /// No seat owes a turn, and nothing is left to do.
    pub fn settled() -> Self {
        Self::default()
    }

    /// The author closed the text while the seats `owed` owed a turn, and nothing is left to do.
    pub fn closed(owed: &[&str]) -> Self {
        Standing {
            named: vec![owed.iter().map(|seat| seat.to_string()).collect()],
            commands: Vec::new(),
        }
    }

    /// The seats `owed` owe a turn on `spec`, which `rigger critique` asks them for.
    pub fn owing(spec: &str, owed: &[&str]) -> Self {
        Standing {
            commands: vec![format!("rigger critique {spec}")],
            ..Self::closed(owed)
        }
    }

    /// [`Self::owing`], once every seat has spoken: it gives the command that closes `spec`'s `text`
    /// too.
    pub fn owing_closable(spec: &str, text: &str, owed: &[&str]) -> Self {
        let mut owing = Self::owing(spec, owed);
        let critique = rigger::review::critique_unit(&rigger::review::critique_hash(text));
        let closes = serde_json::json!({"governs": [spec], "resolves": [critique]});
        let closing = format!("rigger emit DecisionMade {closes}");
        owing.commands.push(closing);
        owing
    }

    /// The words of the seats `owed`, each of which has spoken on `spec`'s `text`, wait for the
    /// author in a call that holds the meeting: it gives the command that closes the text, and no
    /// other.
    pub fn waiting(spec: &str, text: &str, owed: &[&str]) -> Self {
        let mut waiting = Self::owing_closable(spec, text, owed);
        waiting.commands.remove(0);
        waiting
    }

    /// This, with a close that does not count, recorded before the seats `unheard` had spoken.
    pub fn after_an_early_close(mut self, unheard: &[&str]) -> Self {
        self.named.extend(Self::closed(unheard).named);
        self
    }

    /// What `said` tells of a meeting of `seats` from the line that opens with `from` on, and what
    /// stands before that line.
    pub fn read(said: &str, from: &str, seats: &[&str]) -> (String, Self) {
        let mut before = String::new();
        let mut lines = said.lines();
        let first = loop {
            match lines.next() {
                Some(line) if line.starts_with(from) => break line,
                Some(line) => before += &format!("{line}\n"),
                None => panic!("a line opens with {from:?}:\n{said}"),
            }
        };
        let mut told = Self::default();
        for line in std::iter::once(first).chain(lines) {
            if let Some((_, command)) = line.trim_start().split_once(": rigger ") {
                if line.starts_with(' ') {
                    told.commands.push(command_said(command));
                    continue;
                }
            }
            let listed = line.rsplit(": ").next().unwrap_or_default().split(", ");
            let listed: Vec<String> = listed.map(str::to_string).collect();
            if listed.iter().all(|seat| seats.contains(&seat.as_str())) {
                told.named.push(listed);
            }
        }
        (before, told)
    }
}

/// The printed command `rigger <command>`, a decision's data, as a shell hands it on, read as what
/// it governs and what it resolves.
fn command_said(command: &str) -> String {
    let command = format!("rigger {command}");
    if !command.starts_with("rigger emit ") {
        return command;
    }
    let mut words = super::repo::shell_words(&command);
    let data: serde_json::Value = serde_json::from_str(&words[3]).unwrap();
    words[3] =
        serde_json::json!({"governs": data["governs"], "resolves": data["resolves"]}).to_string();
    words.join(" ")
}

/// Run the command `said` gives that closes a text, as it is printed, in `root`.
pub fn close_as_printed(root: &Path, said: &str) {
    let lines = said.lines();
    let printed = lines.filter_map(|line| line.split_once(": rigger emit "));
    let printed: Vec<&str> = printed.map(|(_, command)| command).collect();
    let [command] = printed[..] else {
        panic!("one line gives the command that closes the text:\n{said}");
    };
    let words = super::repo::shell_words(&format!("emit {command}"));
    run_rigger_ok(root, &words.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Append `(type, payload)` events to the critique's own stream of the project at `root`, in the
/// wire form `rigger critique` records them in - standing in for a critique an earlier call
/// recorded.
pub fn seed_critique(root: &Path, events: &[(&str, serde_json::Value)]) {
    std::fs::create_dir_all(root.join(".rigger")).unwrap();
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    let store = Namespaced::new(&backend, &format!("{}-critique", run_stream_identity(root)));
    for (type_, payload) in events {
        store
            .append(
                rigger::conductor::STREAM,
                ExpectedRevision::Any,
                &[Event::new(*type_, serde_json::to_vec(payload).unwrap())],
            )
            .unwrap();
    }
}

/// One seat's turn on one text: the spec's path, the text's hash, the seats the meeting is held
/// with, the seat and the turn's attempt.
#[derive(Clone, Copy)]
pub struct SeatTurn<'a> {
    pub spec: &'a str,
    pub hash: &'a str,
    pub seats: &'a [&'a str],
    pub seat: &'a str,
    pub attempt: u32,
}

impl SeatTurn<'_> {
    /// The id of its spawn.
    pub fn id(&self) -> String {
        rigger::review::turn_spawn_id(self.hash, self.seat, self.attempt)
    }
}

/// Append the request of `turn` to the critique's own stream of the project at `root`
/// ([`seed_critique`]), with no result: a turn under way, or one an ended call left.
pub fn seed_turn_start(root: &Path, turn: SeatTurn) {
    let request = serde_json::json!({
        "id": turn.id(),
        "unit": rigger::review::critique_unit(turn.hash),
        "stage": "critique",
        "prompt": "p",
        "title": turn.spec,
        "reviews": turn.seats,
    });
    seed_critique(root, &[(rigger::spawn::TYPE_SPAWN_REQUESTED, request)]);
}

/// Append the result of `turn`'s spawn, which said `words`, to the critique's own stream of the
/// project at `root` ([`seed_critique`]).
pub fn seed_turn_words(root: &Path, turn: SeatTurn, words: &str) {
    let result = serde_json::json!({"id": turn.id(), "output": words});
    seed_critique(root, &[(rigger::spawn::TYPE_SPAWN_RESULT, result)]);
}

/// A whole turn of an earlier call: [`seed_turn_start`], then [`seed_turn_words`].
pub fn seed_turn(root: &Path, turn: SeatTurn, words: &str) {
    seed_turn_start(root, turn);
    seed_turn_words(root, turn, words);
}

/// Append one critic pass of a critique held before turns were, over the spec at `spec` whose text's
/// hash is `hash`, to the critique's own stream of the project at `root` ([`seed_critique`]).
pub fn seed_old_pass(root: &Path, spec: &str, hash: &str) {
    let unit = rigger::review::critique_unit(hash);
    let id = format!("{unit}/adversary#0");
    let request = serde_json::json!({"id": id, "unit": unit, "stage": "critique", "prompt": "p",
        "title": spec});
    let approve = serde_json::json!({"id": id, "output": "{\"verdict\":\"approve\"}"});
    seed_critique(
        root,
        &[
            (rigger::spawn::TYPE_SPAWN_REQUESTED, request),
            (rigger::spawn::TYPE_SPAWN_RESULT, approve),
        ],
    );
}

/// The error the attempt count of a turn fails on when the critique's own stream holds a spawn
/// request it cannot read, ahead of the decode error that ends it.
pub const UNREADABLE_CRITIQUE_REQUEST: &str =
    "event store: a spawn request recorded on the critique stream is unreadable: ";

/// A `DecisionMade` resolving `ids` and governing `governs`, through `rigger emit`.
pub fn resolve(root: &Path, id: &str, governs: &str, ids: &[String]) {
    emit(
        root,
        "DecisionMade",
        &serde_json::json!({"id": id, "summary": "closed", "governs": [governs], "resolves": ids})
            .to_string(),
    );
}

/// What the refusal that ends `err` says of the meeting of `seats` on the spec it names `named`, on
/// which `command` began no new run.
pub fn refused_new_run(err: &str, (command, named): (&str, &str), seats: &[&str]) -> Standing {
    let opening = refusal_line(&rigger::operator_lines::new_run_refusal(command, named, ""));
    Standing::read(err, &opening, seats).1
}

/// Create an empty `.rigger/` under `root`.
pub fn seed_rigger_dir(root: &Path) {
    std::fs::create_dir_all(root.join(".rigger")).unwrap();
}

/// Seed an initialized `.rigger/events.db` under `root`, standing in for the store a
/// prior `rigger run`/`step` would have created. The store-opening couriers
/// (`emit`/`result`/`peers`) REFUSE to fabricate a fresh store from the wrong cwd
/// (spec 05), so a round-trip test must first establish one, exactly as a real run does
/// before any courier appends to it. An empty file is a valid empty SQLite database;
/// `Store::open` adds the schema on first open - so this models "the run created the
/// store" without needing a full workflow.
pub fn seed_store(root: &Path) {
    let rigger = root.join(".rigger");
    std::fs::create_dir_all(&rigger).unwrap();
    std::fs::File::create(rigger.join("events.db")).unwrap();
}

/// A store seeded under an owning root that has no UTF-8 path ([`seed_store`]), and that root,
/// beside the temporary directory it was made in, which removes both when dropped.
#[cfg(unix)]
pub fn store_at_a_non_utf8_root() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::ffi::OsStrExt;
    let parent = tempfile::tempdir().expect("create the parent of the non-UTF-8 root");
    let root = parent
        .path()
        .join(std::ffi::OsStr::from_bytes(b"owning-\xff-root"));
    seed_store(&root);
    (parent, root)
}

/// The project identity the binary resolves for `root`, mirrored here for seeding: the
/// tracked `.rigger/project.id` at the git top-level when present, else the git top-level
/// basename, else `root`'s own basename (never empty) - the precedence
/// `project_identity_at` uses. A seed appended under this identity lands in the exact
/// `proj-<id>-run` stream the compiled binary reads back.
pub fn run_stream_identity(root: &Path) -> String {
    let toplevel = super::fixtures::git_answer(root, &["rev-parse", "--show-toplevel"]);
    let base = toplevel.as_deref().map(Path::new).unwrap_or(root);
    if let Ok(raw) = std::fs::read_to_string(base.join(".rigger").join("project.id")) {
        let id = raw.trim();
        if !id.is_empty() {
            return id.to_string();
        }
    }
    base.file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| "rigger".to_string())
}

/// Pins the identity of the project rooted at `root` to `identity`: its `project.id` under the
/// state directory written as `identity` and a newline, which [`run_stream_identity`] reads back.
pub fn pin_identity(root: &Path, identity: &str) {
    std::fs::write(rigger_file(root, "project.id"), format!("{identity}\n")).unwrap();
}

/// The decision, finding and lesson node ids the `graph.db` of `root` holds, sorted.
pub fn provenance_nodes(root: &Path) -> Vec<String> {
    let graph = Projector::open(
        rigger_file(root, "graph.db").to_str().unwrap(),
        &run_stream_identity(root),
    )
    .unwrap();
    let mut ids: Vec<String> = graph
        .whole()
        .unwrap()
        .nodes
        .into_iter()
        .filter(|n| ["decision", "finding", "lesson"].contains(&n.kind.as_str()))
        .map(|n| n.id)
        .collect();
    ids.sort();
    ids
}

/// Replace the `graph.db` of `root` with an empty one, which owes its rebuild from the log.
pub fn lose_graph(root: &Path) {
    let graph_db = rigger_file(root, "graph.db");
    std::fs::remove_file(&graph_db).unwrap();
    drop(Projector::open(graph_db.to_str().unwrap(), &run_stream_identity(root)).unwrap());
}

/// The reset menu's `--runs` line counting `nodes` dead-run nodes and `edges` superseded edges.
pub fn runs_prunable(nodes: usize, edges: usize) -> String {
    format!(
        "--runs: {nodes} dead-run node(s) and {edges} superseded edge(s) prunable from the context \
         graph; rerun `rigger reset --runs` to reclaim them"
    )
}

/// The `--runs` line of the `rigger reset` menu of `root`: what the context graph holds to prune.
pub fn menus_runs_prune(root: &Path) -> String {
    let (out, err, ok) = run_rigger(root, &["reset"]);
    assert!(ok, "the reset menu answers; stdout: {out} stderr: {err}");
    out.lines()
        .find(|l| l.starts_with("--runs:"))
        .unwrap_or_else(|| panic!("the menu names --runs; stdout: {out}"))
        .to_string()
}

/// The fold rule a `graph.db` records (its `user_version`).
pub fn user_version(db: &Path) -> i64 {
    super::fixtures::pragma_i64(db, "user_version")
}

/// Whether an open of the `graph.db` at `db` for `project` owes a rebuild.
pub fn rebuild_owed(db: &Path, project: &str) -> bool {
    use rigger::contextgraph::RecordFold;
    Projector::open(db.to_str().unwrap(), project)
        .unwrap()
        .rebuild_owed()
        .unwrap()
}

/// The fold rule a `graph.db` records after an open of it for `project`, and whether that open
/// owes a rebuild.
pub fn version_and_owed(db: &Path, project: &str) -> (i64, bool) {
    let owed = rebuild_owed(db, project);
    (user_version(db), owed)
}

/// Seed `(type, json body)` run events directly into `root`'s namespaced run stream, standing
/// in for the conductor minting them - the `rigger emit` surface refuses conductor-owned
/// boundary types (spec 22), so a test that must seed them appends through the store.
pub fn seed_run_events(root: &Path, events: &[(&str, &str)]) {
    let rigger_dir = root.join(".rigger");
    std::fs::create_dir_all(&rigger_dir).unwrap();
    with_run_store(root, |store| append_run_events(store, events));
}

/// Start run `run` on `root`'s log from the spec at `spec`, from none for an empty one.
pub fn start_run(root: &Path, run: &str, spec: &str) {
    let started = serde_json::json!({"run": run, "spec": spec}).to_string();
    seed_run_events(root, &[(rigger::run::TYPE_RUN_STARTED, &started)]);
}

/// The start of the run `run`, driven by `workflow`, none on record for an empty one, as this build
/// records one.
pub fn started_run(run: &str, workflow: &str) -> Event {
    let start = rigger::run::RunStarted {
        run: run.to_string(),
        workflow: workflow.to_string(),
        ..Default::default()
    };
    start.to_event().unwrap()
}

/// A project on the branch `main`, its store made, and the commit it is at.
pub fn project_on_main() -> (tempfile::TempDir, String) {
    let dir = temp_git_project_with_commit();
    git_ok_with_identity(dir.path(), &["branch", "-M", "main"]);
    seed_store(dir.path());
    let start = git_out(dir.path(), &["rev-parse", "HEAD"]);
    (dir, start)
}

/// A project, the commit it is at, and a directory holding a clone of it, `ran`, on the same record.
pub fn two_clones() -> (tempfile::TempDir, String, tempfile::TempDir) {
    let (dir, start) = project_on_main();
    pin_identity(dir.path(), "one-project");
    let beside = clone_beside(dir.path());
    (dir, start, beside)
}

/// A directory holding a clone, `ran`, of the project at `root`, on the same record.
pub fn clone_beside(root: &Path) -> tempfile::TempDir {
    let beside = tempfile::tempdir().unwrap();
    let from = root.to_str().unwrap();
    git_ok_with_identity(beside.path(), &["clone", "-q", from, "ran"]);
    let ran = beside.path().join("ran");
    std::fs::create_dir_all(ran.join(".rigger")).unwrap();
    pin_identity(&ran, &run_stream_identity(root));
    let record = rigger_file(root, "events.db");
    write_store_conn(&ran, &format!("sqlite:{}", record.display()));
    beside
}

/// Commit the file `name` to the branch `on` of `root`, made from `main` where there is none, and
/// answer that commit, `main` checked out again.
pub fn work_on(root: &Path, on: &str, name: &str) -> String {
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    if git_answer(root, &["rev-parse", "--verify", "-q", on]).is_none() {
        git(&["branch", on, "main"]);
    }
    git(&["checkout", "-q", on]);
    write_file(&root.join(name), name.as_bytes());
    git(&["add", name]);
    git(&["commit", "-q", "-m", name]);
    git(&["checkout", "-q", "main"]);
    git_out(root, &["rev-parse", on])
}

/// Take the branch `from` into `main` of `root` by a squash, and answer the commit `main` is then at.
pub fn squash(root: &Path, from: &str) -> String {
    git_ok_with_identity(root, &["merge", "-q", "--squash", from]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
    git_out(root, &["rev-parse", "main"])
}

/// What the driver records as the piece `unit` lands on its run's branch as `commit`, which stood at
/// `made_on` before it.
pub fn landed_as(unit: &str, commit: &str, made_on: &str) -> [Event; 2] {
    let evidence = serde_json::json!({"sha": commit, "pre_merge": made_on});
    let merge = serde_json::json!({"id": unit, "status": rigger::ledger::STATUS_INTEGRATE_LANDED, "attempt": 0, "evidence": evidence});
    let landed = serde_json::json!({"id": unit, "commit": commit});
    [
        ev_value(rigger::ledger::TYPE_UNIT_STATUS, merge),
        ev_value(rigger::ledger::TYPE_UNIT_INTEGRATED, landed),
    ]
}

/// Append `events` to `root`'s run stream, in one append.
pub fn append_whole_events(root: &Path, events: &[Event]) {
    with_run_store(root, |store| {
        store.append(rigger::conductor::STREAM, ExpectedRevision::Any, events)
    })
    .expect("the events land");
}

/// Append `(type, json body)` run events to `store`'s run stream, in order, one append each.
pub fn append_run_events<B: AsRef<str>>(store: &dyn EventStore, events: &[(&str, B)]) {
    for (ty, body) in events {
        store
            .append(
                rigger::conductor::STREAM,
                ExpectedRevision::Any,
                &[Event::new(*ty, body.as_ref().as_bytes().to_vec())],
            )
            .unwrap();
    }
}

/// Append `(type, json body)` run events to the run stream of the project "another", in `root`'s log.
pub fn another_project_records<B: AsRef<str>>(root: &Path, events: &[(&str, B)]) {
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    append_run_events(&Namespaced::new(&backend, "another"), events);
}

/// Rewrite every event on `root`'s run stream that `condition` (an SQL predicate over the
/// `events` row) selects with `set` (an SQL assignment), around the store's own write guards - a
/// log state no seeding helper appends. Returns how many rows it rewrote.
pub fn rewrite_run_stream(root: &Path, set: &str, condition: &str) -> usize {
    let conn = rigger_db(root, "events.db");
    conn.execute(
        &format!("UPDATE events SET {set} WHERE stream = ?1 AND ({condition})"),
        [scoped_run_stream(root)],
    )
    .unwrap()
}

/// Make every event on `root`'s run stream that `condition` (an SQL predicate over the `events`
/// row) selects undecodable: its `meta` becomes a blob no read can turn back into an event, so any
/// command that materializes one fails. Returns how many it poisoned.
pub fn poison(root: &Path, condition: &str) -> usize {
    rewrite_run_stream(root, "meta = X'ff'", condition)
}

/// Seed one released hold into `root`'s namespaced run stream, raised `held_ago` seconds ago and
/// released `released_ago` seconds ago, dated by `valid_from` as a run's hold intervals read it.
pub fn seed_released_hold(root: &Path, held_ago: u64, released_ago: u64) {
    let released = Event::new(
        TYPE_RUN_RELEASED,
        serde_json::to_vec(&RunReleased::default()).unwrap(),
    );
    with_run_store(root, |store| {
        store
            .append(
                rigger::conductor::STREAM,
                ExpectedRevision::Any,
                &[
                    dated_ago(run_held_event(&RunHeld::default()), held_ago),
                    dated_ago(released, released_ago),
                ],
            )
            .unwrap();
    });
}

/// The spawn [`one_unanswered_spawn`] requests and never answers.
pub const SPAWN: &str = "a/implementer#0";

/// Run `run`, whose one unit `a` is mid-spawn: [`SPAWN`] requested with the wall-clock bound
/// `bound` (`None`: unbounded) and never answered - what a driver that died mid-spawn leaves
/// behind.
pub fn one_unanswered_spawn(run: &str, bound: Option<u64>) -> Vec<(&'static str, String)> {
    let bound = bound.map_or(String::new(), |secs| format!(r#","max_wall_clock":{secs}"#));
    vec![
        (
            "RunStarted",
            format!(r#"{{"run":"{run}","criteria":["crit"]}}"#),
        ),
        (
            "UnitStarted",
            r#"{"id":"a","branch":"rigger/u/a"}"#.to_string(),
        ),
        (
            "SpawnRequested",
            format!(r#"{{"id":"{SPAWN}","unit":"a","stage":"implement","prompt":"go"{bound}}}"#),
        ),
    ]
}

/// Seeds `events` into `root`'s run stream, in order.
pub fn seed_owned(root: &Path, events: &[(&str, String)]) {
    let borrowed: Vec<(&str, &str)> = events.iter().map(|(t, b)| (*t, b.as_str())).collect();
    seed_run_events(root, &borrowed);
}

/// The traces a run's driver leaves where a liveness reader looks for them: [`SPAWN`]'s liveness
/// marker for each `(run id, secs ago)` planted under a fresh `RIGGER_TMPDIR` scratch root, and,
/// given a heartbeat age, the driver registration of the store at a root last heard from that many
/// ms back, in a fresh `XDG_STATE_HOME`'s registry.
pub struct DriverTraces {
    scratch: tempfile::TempDir,
    state_home: Option<tempfile::TempDir>,
}

impl DriverTraces {
    /// The traces `markers` and `heartbeat_ms_ago` (`None`: no registration) leave for the store
    /// at `root`.
    pub fn left(root: &Path, markers: &[(&str, u64)], heartbeat_ms_ago: Option<u64>) -> Self {
        let scratch = tempfile::tempdir().expect("create the scratch root the markers live under");
        let scratch_root = scratch.path().to_str().unwrap();
        for (run, secs_ago) in markers {
            plant_marker(
                &rigger::liveness::marker_path(scratch_root, run, SPAWN).unwrap(),
                *secs_ago,
            );
        }
        let toplevel = super::git::git_out(root, &["rev-parse", "--show-toplevel"]);
        let state_home = heartbeat_ms_ago.map(|ago| {
            super::fixtures::seed_registry(
                "proj",
                &toplevel,
                rigger::registry::now_ms() - ago,
                rigger::registry::Writer::Driver,
            )
            .0
        });
        Self {
            scratch,
            state_home,
        }
    }

    /// The env a `rigger` run reads these traces through, followed by `extra`.
    pub fn envs<'a>(&'a self, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut envs = vec![("RIGGER_TMPDIR", self.scratch.path().to_str().unwrap())];
        // With no entry to seed, the binary's own fresh state home holds no registration at all.
        if let Some(home) = &self.state_home {
            envs.push(("XDG_STATE_HOME", home.path().to_str().unwrap()));
        }
        envs.extend_from_slice(extra);
        envs
    }
}

/// The age, in whole seconds, a refusal names for [`SPAWN`]'s liveness marker: the digits that
/// follow `<SPAWN> (marker touched `.
pub fn named_marker_age(err: &str) -> u64 {
    let lead = format!("{SPAWN} (marker touched ");
    let at = err
        .find(&lead)
        .unwrap_or_else(|| panic!("the refusal must name {SPAWN}'s marker age; stderr: {err:?}"))
        + lead.len();
    let digits: String = err[at..].chars().take_while(char::is_ascii_digit).collect();
    digits
        .parse()
        .unwrap_or_else(|e| panic!("{SPAWN}'s marker age {digits:?} must be whole seconds: {e}"))
}

/// The idle window, in whole seconds, as the refusal states it.
pub fn idle_window_secs() -> u64 {
    rigger::registry::DEFAULT_IDLE_MS / 1000
}

/// The reason a live-writer refusal names one driver registration by, heartbeating inside the idle
/// window.
pub fn one_registration_reason() -> String {
    format!(
        "1 driver registration(s) for this project's store in the machine-global instance \
         registry (spec 50) heartbeat within the last {}s - a `rigger run` may be \
         advancing this run elsewhere on this machine",
        idle_window_secs()
    )
}

/// The line `rigger setup` ends its stderr with when it refuses a new rebuild beside a run live
/// for `reasons`.
pub fn live_run_refusal_line(reasons: &str) -> String {
    refusal_line(&format!(
        "rigger setup: refusing to rebuild graph.db while the run is live - {reasons}; \
         stop the run's driver, run rigger setup, then relaunch the run by adoption"
    ))
}

/// `f` over `root`'s own project namespace of its on-disk `.rigger/events.db` - the store the
/// binary writes, opened through the same composition the binary opens it through.
pub fn with_run_store<R>(root: &Path, f: impl FnOnce(&dyn EventStore) -> R) -> R {
    with_store_file(root, "events.db", f)
}

/// `f` over `root`'s own project namespace of its on-disk `.rigger/<file>` (`progress.db` the
/// progress log), opened as [`with_run_store`] opens the event log.
pub fn with_store_file<R>(root: &Path, file: &str, f: impl FnOnce(&dyn EventStore) -> R) -> R {
    let backend = Store::open(rigger_file(root, file).to_str().unwrap()).unwrap();
    let store = Namespaced::new(&backend, &run_stream_identity(root));
    f(&store)
}

/// Land one supervisor beat, now, on the progress stream of `root`'s current run: the beat
/// `rigger status` reads to tell whether a supervisor still watches a held run.
pub fn seed_a_supervisor_beat(root: &Path) {
    let run_id = current_run_id_of(root).expect("a started run to beat on");
    with_store_file(root, "progress.db", |store| {
        rigger::progress_store::append_stamped(
            store,
            &run_id,
            &rigger::progress::SupervisorBeat::default(),
            "a supervisor beat",
        )
        .unwrap();
    });
}

/// The duration text and the rest of `line` when it is `rigger status`'s HELD line, `HELD
/// <duration>s - <reason>; <what ends it>`, else `None`: how a binary test reads the one part of
/// the line the wall clock decides apart from the part it pins.
pub fn held_line_parts(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix("HELD ")?.split_once("s - ")
}

/// Every `SpawnLaunched` record among `events`, each with the run it is stamped with ("" for
/// none), in their order.
pub fn spawn_launches(events: &[Event]) -> Vec<(String, rigger::progress::SpawnLaunched)> {
    events
        .iter()
        .filter(|e| e.type_ == rigger::progress::TYPE_SPAWN_LAUNCHED)
        .map(|e| {
            let run = e.meta.get(rigger::run::META_RUN_ID).cloned();
            (
                run.unwrap_or_default(),
                serde_json::from_slice(&e.data).unwrap(),
            )
        })
        .collect()
}

/// Append `event` to `root`'s run stream through a bare store, a hand beside the run.
pub fn seed_on_the_run(root: &Path, event: Event) {
    with_run_store(root, |store| {
        store
            .append(
                rigger::conductor::STREAM,
                rigger::eventstore::ExpectedRevision::Any,
                &[event],
            )
            .unwrap();
    });
}

/// Drive `rigger run` in `root` under `envs` while its log, which exists, refuses each event `refused`
/// holds of, a condition over the row `NEW`: the refusal holds the run and ends its driver. The log then
/// takes every event and an operator has released the run, so the next driver goes on from the record.
pub fn run_until_refused(root: &Path, refused: &str, envs: &[(&str, &str)]) {
    let log = rigger_db(root, "events.db");
    log.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE INSERT ON events WHEN {refused}
         BEGIN SELECT RAISE(ABORT, 'the log refuses it'); END;"
    ))
    .unwrap();
    let (out, err, ok) = run_rigger_envs(root, &["run"], envs);
    assert!(!ok, "the refusal ends the driver: {out}\n{err}");
    assert_eq!(run_payloads(root, TYPE_RUN_HELD).len(), 1, "{err}");
    log.execute_batch("DROP TRIGGER refuse").unwrap();
    let released = super::fixtures::released_event(rigger::run::HOLD_BY_OPERATOR, 0);
    seed_on_the_run(root, released);
}

/// Append a `RunHeld` to `root`'s run that no fold applies, so no read proves the run unheld.
pub fn seed_a_hold_no_fold_applies(root: &Path) {
    seed_on_the_run(root, Event::new(TYPE_RUN_HELD, b"not a hold".to_vec()));
}

/// `f` over `root`'s own project namespace of its `.rigger/events.db` as a binary before the
/// ledger wrote it: every append `f` makes lands as pre-ledger rows
/// ([`super::fixtures::PreLedgerStore`]), so `f` seeds the derived events a store now refuses.
pub fn with_pre_ledger_run_store<R>(root: &Path, f: impl FnOnce(&dyn EventStore) -> R) -> R {
    let db = rigger_file(root, "events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let pre_ledger = super::fixtures::PreLedgerStore {
        db: &db,
        inner: &backend,
    };
    let store = Namespaced::new(&pre_ledger, &run_stream_identity(root));
    f(&store)
}

/// Append `events` to `root`'s own run stream as a binary before the ledger recorded them
/// ([`with_pre_ledger_run_store`]), so a test seeds the derived events a store now refuses.
pub fn seed_pre_ledger_events(root: &Path, events: &[Event]) {
    with_pre_ledger_run_store(root, |store| {
        store
            .append(rigger::conductor::STREAM, ExpectedRevision::Any, events)
            .unwrap();
    });
}

/// Every event in `root`'s namespaced run stream, oldest first.
pub fn read_run_events(root: &Path) -> Vec<Event> {
    with_run_store(root, |store| {
        store
            .read_stream(rigger::conductor::STREAM, 0, Direction::Forward)
            .unwrap()
    })
}

/// Every event of `root`'s on-disk progress store, oldest first.
pub fn progress_events(root: &Path) -> Vec<Event> {
    with_store_file(root, "progress.db", |store| {
        store.read_all(
            0,
            Direction::Forward,
            &rigger::eventstore::Filter::default(),
        )
    })
    .unwrap()
}

/// A streaming `rigger watch --interval 1` in `root`, its stdout and stderr piped.
pub fn spawn_streaming_watch(root: &Path) -> Child {
    super::rigger_courier()
        .args(["watch", "--interval", "1"])
        .current_dir(root)
        .env("RIGGER_NO_DASH", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn `rigger watch`")
}

/// The lines `printed` holds, each as it comes.
pub fn lines_of(printed: impl std::io::Read + Send + 'static) -> std::sync::mpsc::Receiver<String> {
    use std::io::BufRead;
    let (tx, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let printed = std::io::BufReader::new(printed).lines();
        // Read to its end whether or not anyone listens, so the process is never blocked on it.
        printed.map_while(Result::ok).for_each(|line| {
            let _ = tx.send(line);
        })
    });
    lines
}

/// The variable an orchestrator names itself with.
pub const ORCHESTRATOR: &str = "RIGGER_ORCHESTRATOR";

/// What `event` says under each of [`STAMPS`], `None` where it says nothing.
pub fn stamps(event: &Event) -> [Option<&str>; 4] {
    STAMPS.map(|key| event.meta.get(key).map(String::as_str))
}

/// This machine's name, as its own tool gives it.
pub fn this_host() -> String {
    let out = Command::new("uname").arg("-n").output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Say of every record in `root`'s log and progress store that it was made on `host`, as each stands
/// once a machine that had that name has another.
pub fn recorded_on(root: &Path, host: &str) {
    let (was, is) = (
        format!(r#""host":"{}""#, this_host()),
        format!(r#""host":"{host}""#),
    );
    for file in ["events.db", "progress.db"] {
        let db = rigger_db(root, file);
        let rename = "UPDATE events SET meta = replace(meta, ?1, ?2) WHERE instr(meta, ?1)";
        assert_ne!(db.execute(rename, [&was, &is]).unwrap(), 0, "{file}");
    }
}

/// The clone that began each run `root`'s record holds and the spec it is a run of, in the order they
/// began.
pub fn run_starts(root: &Path) -> Vec<(String, String)> {
    let events = read_run_events(root).into_iter();
    let starts = events.filter(|event| event.type_ == rigger::run::TYPE_RUN_STARTED);
    let of = |event: Event| {
        let body: serde_json::Value = serde_json::from_slice(&event.data).unwrap();
        let clone = event.meta["clone"].clone();
        (clone, body["spec"].as_str().unwrap().to_string())
    };
    starts.map(of).collect()
}

/// What `start` answers for each of two starters, 0 and 1, let go at the same moment.
pub fn two_at_once<T: Send>(start: impl Fn(usize) -> T + Sync) -> [T; 2] {
    let together = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let at_once = [0, 1].map(|at| {
            let (start, together) = (&start, &together);
            scope.spawn(move || {
                together.wait();
                start(at)
            })
        });
        at_once.map(|started| started.join().unwrap())
    })
}

/// The refusal of `command` in the clone at `here` over the scratch root `scratch`, which the clone at
/// `there` works under.
pub fn scratch_of_another_clone(command: &str, here: &Path, there: &str, scratch: &Path) -> String {
    let (host, root) = (this_host(), scratch.display());
    refusal_line(&format!(
        "{command}: refusing - the scratch root {root} is the one the clone {there} on {host} works \
         under, and this is the clone {} on {host}: each would sweep the work of the other. Give \
         this one a scratch root of its own, with RIGGER_TMPDIR or `defaults.workdir`, or remove \
         {} once that clone uses another",
        clone_at(here).0,
        scratch.join("clone.lock").display()
    ))
}

/// `rigger say <flags> <text>` in `root`, `envs` in its environment, `--about` each of `labels`: the id of the
/// message.
pub fn say_with(
    root: &Path,
    envs: &[(&str, &str)],
    flags: &[&str],
    labels: &[&str],
    text: &str,
) -> String {
    let about = labels.iter().flat_map(|label| ["--about", label]);
    let flags = ["say"].iter().chain(flags).copied();
    let args: Vec<&str> = flags.chain(about).chain([text]).collect();
    let said = run_rigger_envs_ok(root, &args, envs);
    let id = said
        .strip_prefix("said ")
        .and_then(|id| id.strip_suffix('\n'));
    id.unwrap_or_else(|| panic!("the message's id: {said:?}"))
        .to_string()
}

/// What a host that records who began each turn keeps of its sessions, as Claude Code lays it out, in a
/// directory of its own.
pub struct HostsRecord(pub tempfile::TempDir);

impl HostsRecord {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// Have the host write `rows` at the end of its log of `session`.
    pub fn writes(&self, session: &str, rows: &[serde_json::Value]) {
        let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
        self.writes_text(session, &rows);
    }

    /// [`HostsRecord::writes`], of `text` as it stands.
    pub fn writes_text(&self, session: &str, text: &str) {
        let project = self.0.path().join("projects/-work-a");
        std::fs::create_dir_all(&project).unwrap();
        let log = project.join(format!("{session}.jsonl"));
        let mut log = std::fs::File::options()
            .create(true)
            .append(true)
            .open(log)
            .unwrap();
        std::io::Write::write_all(&mut log, text.as_bytes()).unwrap();
    }

    /// Have the host say that this process, which starts the servers of a test, is in `session` now.
    pub fn is_in(&self, session: &str) {
        let sessions = self.0.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let of_this_process = sessions.join(format!("{}.json", std::process::id()));
        let says = serde_json::json!({"pid": std::process::id(), "sessionId": session});
        std::fs::write(of_this_process, says.to_string()).unwrap();
    }

    /// What the host hands a command of the orchestrator `engine`'s in `session`, on a machine whose clock
    /// stands five and a half hours ahead of UTC.
    pub fn hands<'a>(&'a self, session: &'a str) -> [(&'a str, &'a str); 4] {
        [
            (ORCHESTRATOR, "engine"),
            ("CLAUDE_CONFIG_DIR", self.0.path().to_str().unwrap()),
            ("CLAUDE_CODE_SESSION_ID", session),
            ("TZ", "IST-5:30"),
        ]
    }
}

/// The row by which the host records that a person typed `content` as `id` at `at`, beginning a turn.
pub fn typed(id: &str, at: &str, content: impl Into<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "type": "user", "uuid": id, "timestamp": at, "origin": {"kind": "human"},
        "turnOrigin": "human", "message": {"role": "user", "content": content.into()},
    })
}

/// [`typed`], at this moment, to the millisecond.
pub fn typed_now(id: &str, content: impl Into<serde_json::Value>) -> serde_json::Value {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let mut row = typed(id, &rigger::eventstore::utc(UNIX_EPOCH + now), content);
    row["sentAtMs"] = serde_json::json!(now.as_millis() as u64);
    row
}

/// How the message `id`, sent `at` by `who` from `clone` on `host`, is told, `text` being what is told of its
/// words.
pub fn message_line(
    id: &str,
    who: &str,
    (clone, host): (&str, &str),
    at: &str,
    text: &str,
) -> String {
    format!("message {id} | from {who} ({clone} on {host}), {at} | {text}")
}

/// What an agent at work reads ahead of the messages and the decisions it is told.
pub const SAID_AT_WORK: &str = rigger_domain::prompt_surface::TELLING_MESSAGES;

/// The environment a run hands its session of `spawn`, `whose` the run is: its id, its clone's path and host,
/// and the orchestrator that started it.
pub fn handed<'a>(whose: [&'a str; 4], spawn: &'a str) -> Vec<(&'static str, &'a str)> {
    let vars = ["RIGGER_RUN", "RIGGER_CLONE", "RIGGER_HOST", ORCHESTRATOR];
    let whose = vars.into_iter().zip(whose);
    whose.chain([(rigger::driver::SPAWN_ENV, spawn)]).collect()
}

/// The latest record under `id` in `events`.
pub fn recorded<'a>(events: &'a [Event], id: &str) -> &'a Event {
    let holds = |e: &&Event| {
        e.decode::<serde_json::Value>()
            .is_some_and(|data| data["id"] == id)
    };
    events.iter().rfind(holds).expect("a recorded id")
}

/// How an agent at work is told the latest decision `id`, which the agent `spawn` of the run of `whose`
/// recorded: its record as the log holds it.
pub fn decided_row(root: &Path, id: &str, [run, clone, host, _]: [&str; 4], spawn: &str) -> String {
    let events = read_run_events(root);
    let event = recorded(&events, id);
    let (at, record) = (
        rigger::eventstore::utc(event.recorded_at),
        String::from_utf8_lossy(&event.data),
    );
    format!("\n- decision {id} | by {spawn} of run {run} ({clone} on {host}), {at} | {record}")
}

/// Record `launch` of the run `run` in the clone at `root` as a host does.
pub fn record_launch(root: &Path, run: &str, launch: &rigger::progress::SpawnLaunched) {
    with_store_file(root, "progress.db", |store| {
        rigger::progress_store::record_launch(store, run, launch)
    })
    .expect("the launch lands");
}

/// The revision a launch starting now is told the log of `root` up to: its newest decision's.
pub fn launch_mark(root: &Path) -> i64 {
    let events = read_run_events(root);
    let newest = events
        .iter()
        .rfind(|e| e.type_ == rigger::contextgraph::TYPE_DECISION_MADE);
    newest.map_or(rigger::eventstore::NO_STREAM, |e| e.revision)
}

/// Start the session `session` of `spawn` in the run `run` now, in the clone at `root`, which records in the
/// log of `record`, continuing the session `from`.
pub fn session_starts(
    root: &Path,
    record: &Path,
    run: &str,
    spawn: &str,
    session: &str,
    from: Option<&str>,
) {
    let launch = rigger::progress::SpawnLaunched {
        spawn: spawn.to_string(),
        session_id: session.to_string(),
        resumed_from: from.map(str::to_string),
        revision: Some(launch_mark(record)),
        ..Default::default()
    };
    record_launch(root, run, &launch);
}

/// The id of the session a host has open in `root`, one of its own for each directory.
pub fn session_in(root: &Path) -> String {
    format!("a session in {}", root.display())
}

/// `rigger hook tell`, started in `root` in a session whose environment is `handed`, with a
/// `PreToolUse` payload of any tool holding `extra` on its stdin. The session is the one its host has open
/// there ([`session_in`]), unless `extra` names it.
pub fn hook_handed(root: &Path, handed: &[(&str, &str)], extra: serde_json::Value) -> Child {
    let mut command = super::rigger_courier();
    command
        .args(["hook", "tell"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .envs(handed.iter().copied());
    let mut payload = serde_json::json!({
        "session_id": session_in(root),
        "hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {},
    });
    let fields = payload.as_object_mut().unwrap();
    fields.extend(extra.as_object().unwrap().clone());
    let mut child = command.spawn().expect("the rigger binary runs");
    let mut stdin = child.stdin.take().unwrap();
    std::io::Write::write_all(&mut stdin, payload.to_string().as_bytes()).unwrap();
    child
}

/// What an ended hook printed: exit 0 and one JSON object, whatever it had to say.
pub fn hook_printed(case: &str, out: &Output) -> serde_json::Value {
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{case}: the hook exits 0: {stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{case}: {e}: {stdout:?} {stderr}"))
}

/// The answer of a hook that adds `words` to the call and leaves whether it runs to the host.
pub fn hook_adding(words: &str) -> serde_json::Value {
    serde_json::json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": words}})
}

/// The clone at `root`: its full path, and its directory's name.
pub fn clone_at(root: &Path) -> (String, String) {
    let path = std::fs::canonicalize(root).unwrap();
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    (path.to_str().unwrap().to_string(), name)
}

/// When `root`'s on-disk run stream recorded the first event whose id is
/// [`OBLIGATION_ID`](super::fixtures::OBLIGATION_ID).
pub fn obligation_recorded_at(root: &Path) -> SystemTime {
    read_run_events(root)
        .into_iter()
        .find(|e| e.decode::<serde_json::Value>().unwrap()["id"] == super::fixtures::OBLIGATION_ID)
        .unwrap()
        .recorded_at
}

/// The open obligations [`rigger::obligations::open`] folds at `now` over the run read of
/// `root`'s on-disk log.
pub fn open_obligations_at(root: &Path, now: SystemTime) -> Vec<rigger::obligations::Obligation> {
    with_run_store(root, |store| {
        rigger::obligations::open(
            &rigger::run::read::read_run(store, rigger::conductor::STREAM).unwrap(),
            now,
        )
    })
}

/// `first` rendered by [`rigger::obligations::line`] under `bound` at the whole-second age that
/// `printed`, the text of a printed line from its age on, opens with (`first`'s own age when
/// `printed` is absent or names none), once that age lies between `first`'s, folded just before
/// the call that printed it, and `last`'s, the same obligation folded just after.
pub fn obligation_line_at_printed_age(
    case: &str,
    first: &rigger::obligations::Obligation,
    last: &rigger::obligations::Obligation,
    printed: Option<&str>,
    bound: Option<Duration>,
) -> String {
    let age = printed
        .and_then(|printed| printed.split_once("s "))
        .and_then(|(secs, _)| secs.parse().ok())
        .unwrap_or(first.age.as_secs());
    assert!(
        first.age.as_secs() <= age && age <= last.age.as_secs(),
        "{case}: the printed age {age}s of {} lies outside [{}s, {}s]",
        first.id,
        first.age.as_secs(),
        last.age.as_secs()
    );
    let aged = rigger::obligations::Obligation {
        age: Duration::from_secs(age),
        ..first.clone()
    };
    rigger::obligations::line(&aged, bound)
}

/// `root`'s run stream as the compiled binary names it inside `events.db`.
pub fn scoped_run_stream(root: &Path) -> String {
    Namespaced::scoped_name(&run_stream_identity(root), rigger::conductor::STREAM)
}

/// Date the `DecisionMade` `payload` `age` before now on `root`'s run stream, at the revision after
/// its newest (revision 1 on an empty stream), through
/// [`insert_aged_rows`](super::fixtures::insert_aged_rows): the one way a test ages a record that a
/// built binary, reading the real clock, folds.
pub fn seed_aged_decision(root: &Path, payload: &serde_json::Value, age: Duration) {
    let revision = read_run_events(root).last().map_or(1, |e| e.revision + 1);
    super::fixtures::insert_aged_rows(
        &rigger_file(root, "events.db"),
        &scoped_run_stream(root),
        &[(
            revision,
            rigger::contextgraph::TYPE_DECISION_MADE,
            payload.to_string(),
            now_nanos() - age.as_nanos() as i64,
        )],
    );
}

/// [`seed_aged_decision`] of the well-shaped obligation
/// [`obligation`](super::fixtures::obligation) `id` of `summary`.
pub fn seed_aged_obligation(root: &Path, id: &str, summary: &str, age: Duration) {
    seed_aged_decision(root, &super::fixtures::obligation(id, summary), age);
}

/// The line the question `id` on `root`'s log reads as, asked by `who`:
/// [`a_question`](super::fixtures::a_question) about the spec its record names, summarized `wait?`
/// and quoting `quote`, at the time that record was written.
pub fn question_line(root: &Path, id: &str, who: &str, quote: &str) -> String {
    let event = read_run_events(root)
        .into_iter()
        .find(|e| rigger::run::graph_node_id(e).as_deref() == Some(id))
        .expect("the question is on the log");
    let spec = event.decode::<serde_json::Value>().unwrap()["question"]["spec"].take();
    let choice = |n: &str, choice: &str, leads_to: &str| {
        let slots = [("n", n), ("choice", choice), ("leads_to", leads_to)];
        fill(QUESTION_CHOICE, &slots)
    };
    let choices =
        choice("1", "wait", "the piece stops") + "; " + &choice("2", "go on", "the piece lands");
    fill(
        QUESTION_LINE,
        &[
            ("id", id),
            ("by", who),
            ("piece", ""),
            ("at", &rigger::eventstore::utc(event.recorded_at)),
            ("spec", spec.as_str().unwrap()),
            ("summary", "wait?"),
            ("quote", quote),
            ("choices", &choices),
            ("recommends", "go on"),
            ("whose", &whose(root, id)),
            ("answers", ""),
            ("claims", ""),
            ("does", ""),
        ],
    )
}

/// Whose the question `id` on `root`'s log is, as its line says: nobody's once an answer says something;
/// else the owner's, since it was raised where rigger marked that record, or since it was first handed
/// over; else the orchestrator's.
fn whose(root: &Path, id: &str) -> String {
    let log = read_run_events(root);
    let answers = log.iter().filter_map(|e| {
        let answer = e.decode::<serde_json::Value>()?["answer"].take();
        (answer["question"] == id).then_some((answer, e))
    });
    let answers: Vec<_> = answers.collect();
    if answers.iter().any(|(answer, _)| answer["says"].is_string()) {
        return String::new();
    }
    let raised = (log.iter())
        .find(|e| rigger::run::graph_node_id(e).as_deref() == Some(id))
        .filter(|e| e.meta.contains_key(META_TO_THE_OWNER));
    let handed = answers.iter().find(|(a, _)| a["for_the_owner"].is_string());
    match raised.or(handed.map(|(_, e)| *e)) {
        Some(e) => the_owners_since(&rigger::eventstore::utc(e.recorded_at)),
        None => QUESTION_THE_ORCHESTRATORS.to_string(),
    }
}

/// What the line of an open question says where it is the owner's since `since`.
pub fn the_owners_since(since: &str) -> String {
    fill(QUESTION_THE_OWNERS, &[("since", since)])
}

/// How a list of questions names each of `ids`, raised at the terminal under no name by
/// [`asking_about`](super::fixtures::asking_about): its [`question_line`] and what was said to it
/// ([`answers_said`]), on one line.
pub fn question_lines(root: &Path, ids: &[&str]) -> Vec<String> {
    let line = |id: &&str| {
        question_line(root, id, "no name given", "holds no work") + &answers_said(root, id)
    };
    ids.iter().map(line).collect()
}

/// What the line of the question `question` says of each answer `root`'s log holds to it, each
/// given at the terminal under no name: the last that says something as given, on one line, any
/// before it as replaced, each "I don't know" as settling nothing, and each handing over with its reason.
fn answers_said(root: &Path, question: &str) -> String {
    let answers: Vec<serde_json::Value> = (read_run_events(root).iter())
        .filter_map(|e| e.decode::<serde_json::Value>())
        .filter(|payload| payload["answer"]["question"] == question)
        .collect();
    let stands = (answers.iter()).rposition(|payload| payload["answer"]["says"].is_string());
    let said = answers.iter().enumerate().map(|(n, payload)| {
        let id = payload["id"].as_str().unwrap();
        if let Some(why) = payload["answer"]["for_the_owner"].as_str() {
            return handed_text(root, id, "no name given", why);
        }
        let Some(says) = payload["answer"]["says"].as_str() else {
            return unsure_text(root, id, "no name given");
        };
        let says = says.replace(|c| super::fixtures::BREAKS_AND_CONTROLS.contains(c), " ");
        let replaced = if stands == Some(n) {
            ""
        } else {
            ANSWER_REPLACED
        };
        answered_text(root, id, "no name given", &says) + replaced
    });
    said.collect()
}

/// What a question's line says of the answer `id` on `root`'s log, given by `who` in the words
/// `says`.
pub fn answered_text(root: &Path, id: &str, who: &str, says: &str) -> String {
    let at = &recorded_at(root, id);
    let slots = [("id", id), ("by", who), ("at", at), ("says", says)];
    fill(ANSWER_LINE, &[&slots[..], &[("replaced", "")]].concat())
}

/// The time `hours` ago, as the host writes when a line was typed.
pub fn hours_ago(hours: u64) -> String {
    rigger::eventstore::utc(SystemTime::now() - Duration::from_secs(hours * 3600))
}

/// What a question's line says, through `template`, of the answer `id` the owner typed at `at` in a session of
/// the clone `seat`, `says` its words.
pub fn typed_answer(template: &str, seat: &Path, id: &str, at: &str, says: &str) -> String {
    let (clone, host) = (clone_at(seat).0, this_host());
    let at = [("at", at), ("clone", &*clone), ("host", &*host)];
    let at = fill(ANSWER_TYPED_IN, &at);
    let slots = [
        ("id", id),
        ("by", "the owner"),
        ("at", &*at),
        ("says", says),
        ("replaced", ""),
    ];
    fill(template, &slots)
}

/// The owner types the row `line` ([`typed`]) in a session of its own of the clone `seat`, and the seat passes
/// it on for the question `question`: what `rigger say --json` answers.
pub fn answers_by_his_line(
    seat: &Path,
    host: &HostsRecord,
    line: serde_json::Value,
    question: &str,
) -> serde_json::Value {
    let session = format!("s-{}", line["uuid"].as_str().unwrap());
    host.writes(&session, &[line]);
    let args = ["say", "--json", "--owner", "--answers", question];
    let printed = run_rigger_envs_ok(seat, &args, &host.hands(&session));
    serde_json::from_str(&printed).unwrap()
}

/// What a question's line says of the "I don't know" `id` on `root`'s log, said by `who`.
pub fn unsure_text(root: &Path, id: &str, who: &str) -> String {
    let at = &recorded_at(root, id);
    fill(ANSWER_UNKNOWN_LINE, &[("id", id), ("by", who), ("at", at)])
}

/// What a question's line says of its handing over `id` to the owner on `root`'s log, by `who` because
/// `why`.
pub fn handed_text(root: &Path, id: &str, who: &str, why: &str) -> String {
    let at = &recorded_at(root, id);
    fill(
        ANSWER_HANDED_LINE,
        &[("id", id), ("by", who), ("at", at), ("why", why)],
    )
}

/// What a question's line says of the claim `id` on `root`'s log, made by `who`, who a claim for a
/// piece names it after, in the words `says`: what it holds and its ground.
pub fn claimed_text(root: &Path, id: &str, who: &str, says: &str) -> String {
    let at = &recorded_at(root, id);
    let who = format!(" {who}");
    let (piece, by) = who.split_once(" by ").expect("who made it follows `by`");
    fill(
        CLAIM_LINE,
        &[
            ("id", id),
            ("piece", piece),
            ("by", by),
            ("at", at),
            ("state", says),
            ("ground", ""),
        ],
    )
}

/// When the first record of the id `id` on `root`'s log was written, in UTC.
pub fn recorded_at(root: &Path, id: &str) -> String {
    let event = (read_run_events(root).into_iter())
        .find(|e| rigger::run::graph_node_id(e).as_deref() == Some(id))
        .expect("the record is on the log");
    rigger::eventstore::utc(event.recorded_at)
}

/// What an agent is told of `questions`, each an id with the words of the answer that stands for
/// it, on one line, as `root`'s log holds them now: each of [`question_lines`] through
/// [`told_line`](super::fixtures::told_line).
pub fn told_lines(root: &Path, questions: &[(&str, Option<&str>)]) -> Vec<String> {
    let line = |(id, stands): &(&str, Option<&str>)| {
        super::fixtures::told_line(&question_lines(root, &[id])[0], *stands)
    };
    questions.iter().map(line).collect()
}

/// The line the end of `rigger run` prints for the piece `unit`, which reads as `reads`.
pub fn run_state_line(unit: &str, reads: &str) -> String {
    format!("  {unit:<20} {reads}")
}

/// What a place that says a run's work is ready to merge says of questions: `None` when it does not
/// say ready, `Some(None)` when it says ready and nothing of questions, else the questions it
/// names, none of them for the `none` it prints.
pub type SaidOfQuestions = Option<Option<Vec<String>>>;

/// What `printed`, the stdout of a command that hands a ready run over, says of questions: what
/// follows the commands that land the run, the hand-over's last lines.
pub fn printed_of_questions(printed: &str) -> SaidOfQuestions {
    let (_, after) = printed.split_once("release-ready: ")?;
    let command = |line: &&str| line.starts_with("  git ") || line.starts_with("  gh ");
    let mut lines = after.lines().skip(1).skip_while(command);
    Some(match lines.next() {
        None => None,
        Some("  open questions about its spec: none") => {
            assert_eq!(lines.next(), None, "nothing follows none: {printed}");
            Some(Vec::new())
        }
        Some(header) => {
            assert_eq!(header, "  open questions about its spec:", "{printed}");
            let named = lines.map(|line| line.strip_prefix("    ").expect("an indented question"));
            Some(named.map(str::to_string).collect())
        }
    })
}

/// What the run snapshot `state` says of questions.
pub fn state_of_questions(state: &serde_json::Value) -> SaidOfQuestions {
    let ready = state.get("release_ready")?;
    let named = ready.get("open_questions");
    Some(named.map(|named| serde_json::from_value(named.clone()).expect("a list of lines")))
}

/// The built binary's dash over `root`, with the `host:port` it serves at.
pub fn dash_over(root: &Path, state: &Path) -> (rigger::dash::ReapedChild, String) {
    dash_with(root, state, &[])
}

/// [`dash_over`] with `envs` set.
pub fn dash_with(
    root: &Path,
    state: &Path,
    envs: &[(&str, &str)],
) -> (rigger::dash::ReapedChild, String) {
    let mut dash = rigger_command(root, &EPHEMERAL_DASH, envs, state);
    dash.env_remove("RIGGER_NO_DASH");
    started_dash(dash)
}

/// The JSON the dash at `served` answers the request `target` with.
pub fn json_at(served: &str, target: &str) -> serde_json::Value {
    let answer = http_probe(served, target).expect("the dash answers");
    serde_json::from_str(body_of(&answer)).unwrap_or_else(|e| panic!("{e}: {answer}"))
}

/// The run snapshot a `rigger dash` started in `dir` serves of its own project.
pub fn served_state(dir: &Path) -> serde_json::Value {
    let ([state], err, ok) = dash_answers(dir, ["/api/state"]);
    assert!(ok, "rigger dash ends well; stderr:\n{err}");
    state
}

/// The JSON a `rigger dash` started in `dir` answers each of `views` with, then, once its stdin is
/// closed and it has ended, what it said on its error output and whether it ended well.
pub fn dash_answers<const N: usize>(
    dir: &Path,
    views: [&str; N],
) -> ([serde_json::Value; N], String, bool) {
    let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME for the dash");
    let said = tempfile::NamedTempFile::new().expect("create the dash's error output");
    let dash = rigger_command(dir, &EPHEMERAL_DASH, &[], state.path());
    let (mut dash, served) = started_dash_saying(dash, said.reopen().unwrap().into());
    let answers = views.map(|view| served_ok_json(view, http_answer(&served, view)));
    let ended = dash.wait().expect("the dash ends once its stdin closes");
    let said = std::fs::read_to_string(said.path()).unwrap();
    (answers, said, ended.success())
}

/// [`run_rigger`], for a list of commands that read: `rigger dash`, which serves until it is ended,
/// is asked for its run's state, the output it answers with here ([`dash_answers`]).
pub fn run_reading(cwd: &Path, args: &[&str]) -> (String, String, bool) {
    if args != ["dash"] {
        return run_rigger(cwd, args);
    }
    let ([state], err, ok) = dash_answers(cwd, ["/api/state"]);
    (state.to_string(), err, ok)
}

/// The position of the newest event in `root`'s namespaced run stream ([`read_run_events`]).
pub fn run_log_head(root: &Path) -> u64 {
    read_run_events(root).last().unwrap().position
}

/// The id of the run [`rigger::run::current_run_id`] resolves over `root`'s own run stream
/// ([`read_run_events`]), `None` before any run started.
pub fn current_run_id_of(root: &Path) -> Option<String> {
    rigger::run::current_run_id(&read_run_events(root))
}

/// Seeds a REAL run in `root`'s own `.rigger/events.db`, through the SAME production
/// authority `RunCtx` itself calls before threading the result onto every spawn's
/// `opts.run_id` (`conductor.rs`'s `crate::run_store::ensure_started`) - returns the id it
/// mints. Namespaced identically to [`current_run_progress_events`]'s own
/// [`run_stream_identity`], so this writes into the exact stream `rigger hook stop-failure`'s own
/// cold `runscope::current_run_id` read (`cli/guard.rs::cmd_hook_stop_failure`) will independently
/// see.
pub fn seed_a_run(root: &Path) -> String {
    let backend = Store::open(
        root.join(".rigger/events.db")
            .to_str()
            .expect("a utf-8 store path"),
    )
    .expect("the event log opens");
    let store = Namespaced::new(&backend, &run_stream_identity(root));
    rigger::run_store::ensure_started(&store, &["a criterion".to_string()])
        .expect("a fresh run mints")
}

/// Every event of `type_` of the current run in `root`'s own `.rigger/progress.db`, read directly
/// (never through a command under test) so an assertion is independent of it: the run's id
/// cold-read from `events.db` (empty before any run), then that run's progress stream, under the
/// same [`Namespaced`] scoping the binary writes through ([`with_store_file`]).
pub fn current_run_progress_events(root: &Path, type_: &str) -> Vec<Event> {
    let run_id = current_run_id_of(root).unwrap_or_default();
    with_store_file(root, "progress.db", |store| {
        rigger::progress::read_run(store, &run_id)
    })
    .expect("the progress stream reads")
    .into_iter()
    .filter(|e| e.type_ == type_)
    .collect()
}

/// Every record of type `T` of the current run in `root`'s own `.rigger/progress.db`
/// ([`current_run_progress_events`]), in append order.
pub fn recorded_progress<T>(root: &Path) -> Vec<T>
where
    T: rigger::progress::RunStamped + serde::de::DeserializeOwned,
{
    current_run_progress_events(root, T::EVENT_TYPE)
        .iter()
        .map(|e| serde_json::from_slice(&e.data).expect("a well-formed progress record"))
        .collect()
}

/// `root`'s run stream as `(position, revision, type)`, oldest first.
pub fn stream_shape(root: &Path) -> Vec<(u64, i64, String)> {
    read_run_events(root)
        .into_iter()
        .map(|event| (event.position, event.revision, event.type_))
        .collect()
}

/// `(position, type)` of every event on `root`'s run stream, oldest first.
pub fn run_log(root: &Path) -> Vec<(u64, String)> {
    read_run_events(root)
        .into_iter()
        .map(|e| (e.position, e.type_))
        .collect()
}

/// The decoded payloads of the events of type `type_` in `root`'s namespaced run stream, oldest
/// first.
pub fn run_payloads(root: &Path, type_: &str) -> Vec<serde_json::Value> {
    read_run_events(root)
        .iter()
        .filter(|e| e.type_ == type_)
        .map(|e| serde_json::from_slice(&e.data).unwrap())
        .collect()
}

/// The definition the checkout at `repo` holds for the project at `project`, hashed as a launch
/// of the run hashes it.
pub fn definition_of(repo: &Path, project: &Path) -> String {
    let helpers = rigger::hooks::resolved_helpers(repo).unwrap();
    rigger::config_store::definition_hash(project.to_str().unwrap(), &helpers).unwrap()
}

/// Write the `nodes` row `id` of graph kind `kind` under `project` straight into the graph store
/// `conn` holds open, its `attrs` the JSON object text given, else NULL: a row no fold writes
/// (a nameless node at a line, an older store's node).
pub fn insert_node(
    conn: &rusqlite::Connection,
    project: &str,
    id: &str,
    kind: &str,
    attrs: Option<&str>,
) {
    conn.execute(
        "INSERT INTO nodes (id, kind, attrs, project) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![id, kind, attrs, project],
    )
    .unwrap();
}

/// Seed `root` as a project whose own `.rigger/graph.db` holds `graph`'s nodes and edges alone,
/// each written straight into the store under `root`'s run-stream identity - a node by
/// [`insert_node`], its `attrs` the JSON object of the node's own, an edge as its `edges` row - and
/// hand back that projection: a graph no fold writes, read by the binary and the library alike.
pub fn planted_graph(root: &Path, graph: &rigger::contextgraph::Graph) -> Projector {
    seed_rigger_dir(root);
    let planted = open_graph(root);
    let conn = rigger_db(root, "graph.db");
    let project = run_stream_identity(root);
    for n in &graph.nodes {
        let attrs = serde_json::to_string(&n.attrs).unwrap();
        insert_node(&conn, &project, &n.id, &n.kind, Some(&attrs));
    }
    for e in &graph.edges {
        conn.execute(
            "INSERT INTO edges (from_id, to_id, rel, valid_from, valid_to, source, project, tier)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                e.from,
                e.to,
                e.rel.as_str(),
                e.valid_from,
                e.valid_to,
                e.source,
                project,
                e.tier.as_str()
            ],
        )
        .unwrap();
    }
    planted
}

/// The file the one decision a [`governed_project`] holds governs.
pub const GOVERNED_FILE: &str = "src/reader.rs";

/// An alias the CLI's around tests each write into a [`governed_project`]'s `aliases` table: one
/// naming [`GOVERNED_FILE`], walked on both surfaces, and one naming an id that cannot be read.
pub const GOVERNED_ALIAS: &str = "src/aka.rs";

/// A [`temp_project`] whose own graph holds one decision governing [`GOVERNED_FILE`].
pub fn governed_project() -> tempfile::TempDir {
    let dir = temp_project();
    seed_rigger_dir(dir.path());
    super::fixtures::apply_decision(
        &open_graph(dir.path()),
        1,
        "d-reader",
        "governs the reader",
        &[GOVERNED_FILE],
        "",
    );
    dir
}

/// The error `rigger graph --around <seed> --depth 1` fails with over a [`governed_project`]
/// once `sql` ran on its graph, the command printing nothing on stdout and its stderr that error
/// alone, behind the opening of a graph error's [`refusal_line`] ([`super::fixtures::graph_error`]).
pub fn around_fails_after(sql: &str, seed: &str) -> String {
    let dir = governed_project();
    rigger_db(dir.path(), "graph.db")
        .execute_batch(sql)
        .unwrap();
    let (out, err, ok) = run_around(dir.path(), seed, 1);
    assert!(
        out.is_empty() && !ok,
        "the around fails printing nothing; stderr:\n{err}"
    );
    err.strip_prefix(&refusal_line(&super::fixtures::graph_error("")))
        .map(str::trim_end)
        .unwrap_or_else(|| panic!("a graph error; stderr:\n{err}"))
        .to_string()
}

/// The stdout `rigger graph --show <query>` prints when several definitions answer `query`: the
/// candidate count, then each `(id, file)` of `cands` on its own line, in their order, and no body
/// ([`ambiguous_answer`] for `show`).
pub fn ambiguous_show(query: &str, cands: &[(&str, &str)]) -> String {
    ambiguous_answer("show", query, cands)
}

/// The stdout `rigger graph --<verb> <query>` prints past its label when several definitions
/// answer `query`: the candidate count, then each `(id, file)` of `cands` on its own line, in their
/// order, and nothing else.
pub fn ambiguous_answer(verb: &str, query: &str, cands: &[(&str, &str)]) -> String {
    let mut out = format!(
        "{verb} \"{query}\": {} candidates - the name is ambiguous, re-run --{verb} on one id:\n",
        cands.len()
    );
    for (id, file) in cands {
        out.push_str(&format!("  {id}   ({file})\n"));
    }
    out
}

/// Every line `rigger graph --show <query>` prints over `root` past the honesty label, in order.
pub fn show_lines(root: &Path, query: &str) -> Vec<String> {
    past_label(&run_rigger_ok(root, &["graph", "--show", query]))
        .lines()
        .map(str::to_string)
        .collect()
}

/// The first two lines `rigger graph --show <query>` prints over `root` ([`show_lines`]): the
/// header naming the id it shows and that definition's site line.
pub fn show_head(root: &Path, query: &str) -> Vec<String> {
    let mut lines = show_lines(root, query);
    lines.truncate(2);
    lines
}

/// `rigger graph --show <file>::<path>`'s stdout past the honesty label over `root` seeded as a project whose working
/// tree holds `source` at `file` and whose graph records the definition at the id path `path`
/// (spec 119, IDS FOLLOW THE LANGUAGE'S PATH), named by the text after the path's last `::`, of
/// kind `kind` at `line` in `lang`.
pub fn show_recorded(
    root: &Path,
    file: &str,
    source: &str,
    path: &str,
    kind: &str,
    line: u64,
    lang: &str,
) -> String {
    seed_rigger_dir(root);
    super::fixtures::write_text(root, file, source);
    super::fixtures::commit_tree(root);
    show_planted(root, file, path, kind, line, lang)
}

/// `rigger graph --show <file>::<path>`'s stdout past the honesty label once the graph records
/// the definition at the id path `path` of `file`, named by the text after the path's last `::`,
/// of kind `kind` at `line` in `lang`.
fn show_planted(root: &Path, file: &str, path: &str, kind: &str, line: u64, lang: &str) -> String {
    let name = super::last_path_segment(path);
    super::fixtures::apply_json(
        &open_graph(root),
        1,
        rigger::contextgraph::TYPE_CODE_ENTITY_EXTRACTED,
        super::fixtures::path_entity_json(file, name, path, kind, line, lang),
    );
    past_label(&run_rigger_ok(
        root,
        &[
            "graph",
            "--show",
            &rigger::contextgraph::query::entity_id(file, path),
        ],
    ))
}

/// The fold state of the graph at `graph_db` that decides how FUTURE events fold (spec 101, "the
/// identity"): the node assertions each record holds. Everything else in the file is history a
/// compacted log no longer replays.
pub fn fold_state(graph_db: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(graph_db).unwrap();
    [
        "SELECT project, identity, generation, node_id, kind, attrs FROM node_assertions
       ORDER BY project, identity, node_id",
    ]
    .into_iter()
    .flat_map(|sql| {
        let mut stmt = conn.prepare(sql).unwrap();
        let width = stmt.column_count();
        stmt.query_map([], |r| {
            Ok((0..width)
                .map(|i| match r.get_ref(i).unwrap() {
                    rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(" | "))
        })
        .unwrap()
        .map(Result::unwrap)
        .map(|row| format!("{sql}: {row}"))
        .collect::<Vec<_>>()
    })
    .collect()
}

/// The whole live projection of the graph at `graph_db`, read under `project`, and its
/// [`fold_state`], as one comparable value: spec 101's comparison surface.
pub fn graph_identity(graph_db: &Path, project: &str) -> (String, Vec<String>) {
    let graph = Projector::open(graph_db.to_str().unwrap(), project).unwrap();
    (super::fixtures::whole_json(&graph), fold_state(graph_db))
}

/// Whether `db`'s applied ledger records `position`.
pub fn applied(db: &Path, position: u64) -> bool {
    exists(
        db,
        "SELECT EXISTS (SELECT 1 FROM applied WHERE position = ?1)",
        position,
    )
}

/// Whether the graph file at `db` records each of `positions` applied ([`applied`]), in order.
pub fn applied_each(db: &Path, positions: &[u64]) -> Vec<bool> {
    positions.iter().map(|&at| applied(db, at)).collect()
}

/// The position and type of each event of `root`'s run log ([`run_log`]) that its `graph.db`'s
/// applied ledger does not record ([`applied`]), in log order: empty once every event is folded.
pub fn unfolded_run_events(root: &Path) -> Vec<(u64, String)> {
    let graph_db = rigger_file(root, "graph.db");
    run_log(root)
        .into_iter()
        .filter(|(position, _)| !applied(&graph_db, *position))
        .collect()
}

/// What `rigger setup` prints before it rebuilds a `graph.db` that owes its rebuild only because
/// it misses an event the log holds.
pub fn lost_fold_rebuild_line() -> String {
    rigger::operator_lines::rebuild_line(&[rigger::contextgraph::OWED_LOST_FOLD])
}

/// What `rigger setup` prints before it rebuilds a `graph.db` that owes its rebuild only because
/// it was folded under an older fold rule.
pub fn older_rule_rebuild_line() -> String {
    rigger::operator_lines::rebuild_line(&[rigger::contextgraph::OWED_OLDER_RULE])
}

/// What `rigger setup` prints before it rebuilds a `graph.db` that owes its rebuild for both
/// causes: it was folded under an older fold rule, and it misses an event the log holds.
pub fn both_causes_rebuild_line() -> String {
    rigger::operator_lines::rebuild_line(&[
        rigger::contextgraph::OWED_OLDER_RULE,
        rigger::contextgraph::OWED_LOST_FOLD,
    ])
}

/// What a command or tool whose answer depends on the fold answers after its name when it refuses
/// because `graph.db` owes its rebuild
/// ([`rebuild_owed_refusal`](rigger::contextgraph::rebuild_owed_refusal)): spec 124's MARK LINES
/// text, its one cause the older fold rule the file records - the lost fold is the seeding's
/// verdict, never named here.
pub const REBUILD_OWED_TEXT: &str = rigger::contextgraph::REBUILD_OWED;

/// What `rigger setup` prints once its rebuild is in place.
pub const REBUILT_LINE: &str = rigger::operator_lines::REBUILT_LINE;

/// The progress line `rigger setup` prints when its rebuild has folded `events` events and reached
/// the log's head at position `head`.
pub fn rebuilt_through_the_head(events: usize, head: u64) -> String {
    rigger::operator_lines::rebuild_progress(events, head, head, 100)
}

/// What `rigger setup` prints once it has pruned `nodes` dead-run nodes and reclaimed `edges`
/// superseded edges from the graph it rebuilt.
pub fn pruned_from_the_rebuilt_graph(nodes: usize, edges: usize) -> String {
    rigger::operator_lines::pruned_from_the_rebuilt_graph(nodes, edges)
}

/// How the stdout of a `rigger emit` that appended its event and folded it into `graph.db` ends.
pub fn emit_folded_ending() -> String {
    rigger::contextgraph::fold_clause(&rigger::contextgraph::Fold::Folded) + "\n"
}

/// The stdout of a `rigger emit` that appended its `typ` record at `position` and folded it into
/// `graph.db` ([`emit_folded_ending`]).
pub fn emit_folded_line(typ: &str, position: u64) -> String {
    rigger::operator_lines::emitted_line(typ, position, &emit_folded_ending())
}

/// What `rigger setup` prints, exiting zero, when the transaction that seeds the `graph.db` cursor
/// meets another writer's lock past the busy timeout (spec 124, CATCH-UP LINES).
pub const SEEDING_SKIPPED_LINE: &str = rigger::operator_lines::SEEDING_SKIPPED_LINE;

/// Backdate every event `root`'s `.rigger/events.db` holds past the catch-up horizon
/// ([`super::fixtures::past_the_horizon`]), through [`backdate_the_log_by`] (spec 124, HORIZON IN
/// TESTS): what a binary test whose `rigger setup` must rebuild over a hole below an applied
/// position calls before that setup.
pub fn backdate_the_log(root: &Path) {
    backdate_the_log_by(root, super::fixtures::past_the_horizon());
}

/// Record every event `root`'s `.rigger/events.db` holds `age` earlier than it was, through a
/// connection of its own (spec 124, HORIZON IN TESTS): how a binary test ages the events whose
/// store stamps `rigger setup`'s seeding reads.
pub fn backdate_the_log_by(root: &Path, age: Duration) {
    backdate_store_file_by(root, "events.db", age);
}

/// Record every event `root`'s `.rigger/<file>` holds `age` earlier than it was, through a
/// connection of its own: how a binary test ages the store stamps a command reads, the event log's
/// ([`backdate_the_log_by`]) or the progress log's supervisor beats.
pub fn backdate_store_file_by(root: &Path, file: &str, age: Duration) {
    rigger_db(root, file)
        .execute(
            "UPDATE events SET recorded_at = recorded_at - ?1",
            [age.as_nanos() as i64],
        )
        .unwrap();
}

/// Remove the store file `name` under `root`'s `.rigger` and the `-wal` and `-shm` files sqlite
/// keeps beside it, each where it exists: a store file an operator deletes before the next `rigger
/// setup`.
pub fn remove_the_store_file(root: &Path, name: &str) {
    for file in [
        name.to_string(),
        format!("{name}-wal"),
        format!("{name}-shm"),
    ] {
        let path = rigger_file(root, &file);
        if path.exists() {
            std::fs::remove_file(path).unwrap();
        }
    }
}

/// The lines of `rigger setup`'s stdout `out` that report how it brought `graph.db` up to the log:
/// the cause it rebuilds for, that it rebuilt, how its catch-up ended or that it was not started,
/// and what the file passed over, in the order printed.
pub fn rebuild_lines(out: &str) -> Vec<String> {
    out.lines()
        .filter(|l| {
            l.starts_with("rebuilding graph.db")
                || l.starts_with("rebuilt graph.db")
                || l.starts_with("caught graph.db up")
                || l.starts_with("graph.db catch-up")
                || l.starts_with("passed over ")
        })
        .map(str::to_string)
        .collect()
}

/// The [`rebuild_lines`] of a `rigger setup` that printed `cause` before it rebuilt a `graph.db`
/// and passed nothing over: that line, then that it rebuilt.
pub fn rebuilt_for(cause: &str) -> Vec<String> {
    vec![cause.to_string(), REBUILT_LINE.to_string()]
}

/// The [`rebuilt_for`] lines of a `rigger setup` that rebuilt a `graph.db` missing an event the
/// log holds: the lost-fold cause, then that it rebuilt.
pub fn rebuilt_for_a_lost_fold() -> Vec<String> {
    rebuilt_for(&lost_fold_rebuild_line())
}

/// The [`rebuild_lines`] of a `rigger setup` that rebuilt a `graph.db` missing an event the log
/// holds ([`rebuilt_for_a_lost_fold`]) and that then counts `rejected` rejected payloads passed
/// over ([`passed_over_line`]).
pub fn rebuilt_passing_over(rejected: usize) -> Vec<String> {
    let mut lines = rebuilt_for_a_lost_fold();
    lines.push(passed_over_line(rejected));
    lines
}

/// The line `rigger setup` prints once its graph step ends while `graph.db` counts events passed
/// over, by cause (spec 124, CATCH-UP LINES): `rejected` rejected payloads, counted by cause and in
/// total ([`super::fixtures::passed_over_counts`]).
pub fn passed_over_line(rejected: usize) -> String {
    let (n, by_cause) = super::fixtures::passed_over_counts(rejected);
    format!(
        "passed over {n} event(s) the fold could not fold {by_cause}, recorded as folded - {}",
        super::fixtures::RETRIED_BY_A_LATER_RULE
    )
}

/// Every position `db`'s applied ledger records, ascending.
pub fn applied_positions(db: &Path) -> Vec<u64> {
    let conn = rusqlite::Connection::open(db).unwrap();
    let mut rows = conn
        .prepare("SELECT position FROM applied ORDER BY position")
        .unwrap();
    let positions = rows.query_map([], |r| r.get(0)).unwrap();
    positions.map(Result::unwrap).collect()
}

/// What the `SELECT EXISTS` query `sql` answers over `db` with `param` bound to `?1`.
pub fn exists(db: &Path, sql: &str, param: impl rusqlite::ToSql) -> bool {
    rusqlite::Connection::open(db)
        .unwrap()
        .query_row(sql, [param], |r| r.get(0))
        .unwrap()
}

/// What a rebuild that reports nothing hands its progress callback.
pub fn no_progress(_: rigger::contextgraph::sqlite::rebuild::RebuildProgress) {}

/// The graph projection of `root`'s own `.rigger/graph.db`, under its run-stream identity, folding
/// the log the binary's open of it folds there ([`local_log_identity`]).
pub fn open_graph(root: &Path) -> Projector {
    let id = run_stream_identity(root);
    Projector::open(rigger_file(root, "graph.db").to_str().unwrap(), &id)
        .unwrap()
        .with_store_identity(local_log_identity(root))
}

/// The identity of `root`'s own `.rigger/events.db` as a binary run in `root` records it beside a
/// graph's cursor: the path under the directory the binary's working directory resolves `root` to.
pub fn local_log_identity(root: &Path) -> String {
    let resolved = root.canonicalize().unwrap();
    rigger::registry::StoreIdentity::Local {
        path: rigger_file(&resolved, "events.db")
            .to_string_lossy()
            .into_owned(),
    }
    .log_identity()
}

/// [`open_graph`] folding forward from `root`'s own project namespace of its `.rigger/events.db`
/// ([`Projector::with_log`]), as every open of the binary that folds is wired.
pub fn open_graph_with_its_log(root: &Path) -> Projector {
    let (events_db, id) = (rigger_file(root, "events.db"), run_stream_identity(root));
    open_graph(root).with_log(move || {
        let backend = Store::open(events_db.to_str().unwrap())
            .map_err(|e| rigger::contextgraph::Error(e.to_string()))?;
        Ok(std::sync::Arc::new(Namespaced::owning(
            std::sync::Arc::new(backend),
            &id,
        )))
    })
}

/// The source file every [`source_repository`] starts with.
pub const SOURCE: (&str, &str) = ("src/lib.rs", "pub fn product() {}\n");

/// A repository holding [`SOURCE`] in a commit, its root canonical.
pub fn source_repository() -> (tempfile::TempDir, PathBuf) {
    use super::fixtures::{git_commit_all, init_repo, write_files};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    init_repo(&root);
    write_files(&root, &[(SOURCE.0, SOURCE.1)]);
    git_commit_all(&root, "source");
    (dir, root)
}

/// The commit the checkout at `root` has checked out.
pub fn head_of(root: &Path) -> String {
    super::fixtures::git_out(root, &["rev-parse", "HEAD"])
}

/// The code store of the repository `root` lies in, discovered there.
pub fn repository_code_store(root: &Path) -> rigger::code_store::CodeStore {
    let checkout = rigger_worktree::discover::discover(root).expect("discovery reads");
    rigger::code_store::CodeStore::in_repository(checkout.expect("a repository"))
}

/// What `rigger graph build` leaves a project, read as the binary's readers read it: the record
/// half its `.rigger/graph.db` holds, composed with the view of the head the build advanced the
/// code store to.
pub struct BuiltGraph {
    pub records: Projector,
    pub view: rigger_code_store::code::Snapshot,
}

impl BuiltGraph {
    /// The project at `root` as its last `graph build` left it: the code store is read, never
    /// advanced, so a build that left it behind the head fails here.
    pub fn of(root: &Path) -> Self {
        let opened = repository_code_store(root)
            .open(rigger_code_store::code::Mode::Read)
            .expect("the code store opens");
        assert!(
            opened.behind.is_none(),
            "graph build advanced the code store to the head: {:?}",
            opened.behind.map(|b| b.to_string())
        );
        Self {
            records: open_graph(root),
            view: opened.view,
        }
    }

    /// The mentions the code store holds for `file`, in its order; none when it holds no facts for
    /// `file`.
    pub fn mentions(&self, file: &str) -> Option<Vec<rigger_domain::code_facts::Mention>> {
        use rigger_domain::code_view::CodeView;

        (self.view.file(file)).map(|facts| facts.into_owned().mentions)
    }

    /// Every node and edge the composed graph serves ([`Self::composed`]).
    pub fn whole(&self) -> Result<Graph, GraphError> {
        rigger::contextgraph::Neighbors::whole(&self.composed())
    }

    /// The record half composed with the code store's view.
    pub fn composed(&self) -> rigger::composed::Composed<'_> {
        super::fixtures::view_graph(&self.records, &self.view)
    }
}

impl rigger::contextgraph::Neighbors for BuiltGraph {
    fn node(&self, id: &str) -> Result<Option<Node>, GraphError> {
        self.composed().node(id)
    }
    fn out(&self, id: &str) -> Result<Vec<Edge>, GraphError> {
        self.composed().out(id)
    }
    fn incoming(&self, id: &str) -> Result<Vec<Edge>, GraphError> {
        self.composed().incoming(id)
    }
    fn members(&self, file: &str) -> Result<Vec<Node>, GraphError> {
        self.composed().members(file)
    }
    fn leaf_nodes(&self, leaf: &str) -> Result<Vec<Node>, GraphError> {
        self.composed().leaf_nodes(leaf)
    }
    fn of_kind(&self, kind: &str) -> Result<Vec<Node>, GraphError> {
        self.composed().of_kind(kind)
    }
    fn unresolved(&self, node: &Node) -> Result<Vec<String>, GraphError> {
        self.composed().unresolved(node)
    }
    fn aliases(&self) -> Result<Vec<(String, String)>, GraphError> {
        self.composed().aliases()
    }
    fn whole(&self) -> Result<Graph, GraphError> {
        rigger::contextgraph::Neighbors::whole(&self.composed())
    }
}

/// The graph `rigger graph build` leaves a fresh [`temp_project`] holding each of `files`, a
/// `(root-relative path, source text)` pair ([`BuiltGraph`]); the project lives as long as the
/// returned directory.
pub fn built_graph(files: &[(&str, &str)]) -> (tempfile::TempDir, BuiltGraph) {
    let dir = temp_project();
    let graph = rebuilt_graph(dir.path(), files);
    (dir, graph)
}

/// The graph `rigger graph build` leaves the project at `root` once each of `files`, a
/// `(root-relative path, source text)` pair, is written and committed there ([`BuiltGraph`]): a
/// first build, or a rebuild over the files' next generation.
pub fn rebuilt_graph(root: &Path, files: &[(&str, &str)]) -> BuiltGraph {
    super::fixtures::write_files(root, files);
    build_head(root);
    BuiltGraph::of(root)
}

/// `rigger graph build` over the project at `root` once its worktree is committed, so the code
/// store's head holds the source the build reads.
pub fn build_head(root: &Path) -> String {
    super::fixtures::commit_tree(root);
    run_rigger_ok(root, &["graph", "build"])
}

/// GIVEN a project whose one file `path`, in the language `lang`, holds `source`, WHEN the
/// operator runs `rigger graph build`, THEN the built graph's definitions and placeholders are
/// exactly one node `<path>::<id path>` per `definitions` row, an (id path, leaf, kind, line)
/// quadruple (spec 119, IDS FOLLOW THE LANGUAGE'S PATH), each carrying exactly that leaf as its
/// name, kind and line, and one placeholder `<path>::%<leaf>` ([`placeholder_id`]) per
/// `placeholders` leaf, a name a call reaches that no one same-file call target gives
/// (`entities_why` says what makes no node), and its `CALLS` edges are exactly `calls`. Any other
/// code entity is the nameless node a call folds from, named in `calls`.
///
/// [`placeholder_id`]: rigger::contextgraph::query::placeholder_id
pub fn assert_built_graph_holds(
    (path, lang, source): (&str, &str, &str),
    definitions: &[(&str, &str, &str, u64)],
    placeholders: &[&str],
    calls: &[(&str, &str)],
    entities_why: &str,
) {
    use super::fixtures::{
        assert_live_calls, attrs_of, definition_ids, definition_in, live_node_ids,
    };
    use rigger::contextgraph::query::{entity_id, leaf_of, placeholder_id};
    use rigger::contextgraph::KIND_CODE_ENTITY;

    let (_project, graph) = built_graph(&[(path, source)]);
    let held: std::collections::BTreeSet<String> = definition_ids(&graph)
        .into_iter()
        .chain(
            live_node_ids(&graph.whole().unwrap(), KIND_CODE_ENTITY)
                .into_iter()
                .filter(|node| leaf_of(node).is_some()),
        )
        .collect();
    let ids: Vec<String> = definitions
        .iter()
        .map(|(id_path, _, _, _)| entity_id(path, id_path))
        .collect();
    let entities: std::collections::BTreeSet<String> = ids
        .iter()
        .cloned()
        .chain(placeholders.iter().map(|leaf| placeholder_id(path, leaf)))
        .collect();
    assert_eq!(held, entities, "{entities_why}");
    let carried: Vec<_> = ids.iter().map(|id| attrs_of(&graph, id)).collect();
    let expected: Vec<_> = definitions
        .iter()
        .map(|(_, name, kind, line)| definition_in(lang, name, kind, *line))
        .collect();
    assert_eq!(
        carried, expected,
        "each definition node carries its kind and line, and nothing else"
    );
    assert_live_calls(
        &graph,
        calls,
        "every CALLS edge of the built graph, each from the caller the fixture gives it",
    );
}

/// Every `graph.db*` entry under `.rigger/` of `root` ([`super::fixtures::dir_snapshot`]).
pub fn graph_files(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    super::fixtures::dir_snapshot(&rigger_file(root, ""), "graph.db")
}

/// The event log's files and every `graph.db*` file under `.rigger/` of `root`, byte for byte: what
/// a refused `rigger reset --derived` must leave as it found.
pub type LogAndGraphFiles = (
    Vec<(String, Option<Vec<u8>>)>,
    Vec<(String, Option<Vec<u8>>)>,
);

/// The [`LogAndGraphFiles`] of `root` as they stand now.
pub fn log_and_graph_files(root: &Path) -> LogAndGraphFiles {
    (
        super::fixtures::dir_snapshot(&rigger_file(root, ""), "events.db"),
        graph_files(root),
    )
}

/// `rigger reset --derived` run in `root`, as a test that expects it refused reads it: whether it
/// succeeded, its stdout, its stderr, and whether the log and the graph files stand as `found`.
pub fn refused_derived_reset(
    root: &Path,
    found: &LogAndGraphFiles,
) -> (bool, String, String, bool) {
    let (out, err, ok) = run_rigger(root, &["reset", "--derived"]);
    (ok, out, err, log_and_graph_files(root) == *found)
}

/// Seeds the code store's facts memo of the project at `root` with two entries, of 10 and 20
/// bytes, and answers its directory: the memo [`SEEDED_MEMO_REMOVED_LINE`] names.
pub fn seed_code_facts_memo(root: &Path) -> PathBuf {
    let memo = rigger_code_store::code::Store::new(root).memo_dir();
    std::fs::create_dir_all(&memo).unwrap();
    std::fs::write(memo.join("a.facts"), [0u8; 10]).unwrap();
    std::fs::write(memo.join("b.facts"), [0u8; 20]).unwrap();
    memo
}

/// The bytes the facts memo's entries in the project at `root` hold, or `None` with no memo.
pub fn code_facts_memo_bytes(root: &Path) -> Option<u64> {
    let entries = std::fs::read_dir(rigger_code_store::code::Store::new(root).memo_dir()).ok()?;
    Some(entries.map(|e| e.unwrap().metadata().unwrap().len()).sum())
}

/// The line `rigger reset --derived` prints, ended, once it removed the memo
/// [`seed_code_facts_memo`] seeds.
pub const SEEDED_MEMO_REMOVED_LINE: &str = "reset --derived: removed the code facts memo (30B)\n";

/// The line `rigger reset --derived` prints, ended, for a delete of `deleted` derived events.
pub fn deleted_line(deleted: usize) -> String {
    format!("reset --derived: deleted {deleted} derived event(s) from the event log\n")
}

/// The line `rigger reset --derived` prints, ended, over a store holding no derived event.
pub const NOTHING_TO_DELETE_LINE: &str = "reset --derived: no derived event to delete\n";

/// The `--derived` line bare `rigger reset` prints over a store holding `events` derived events.
pub fn derived_menu_line_naming(events: usize) -> String {
    format!(
        "--derived: {events} derived event(s) to delete from the event log; rerun `rigger reset \
         --derived` to delete them"
    )
}

/// The `--derived` line bare `rigger reset` prints over a store holding no derived event.
pub const NOTHING_TO_DELETE_MENU_LINE: &str = "--derived: no derived event to delete";

/// The `--derived` lines of what bare `rigger reset` printed, in order.
pub fn derived_menu_lines(stdout: &str) -> Vec<&str> {
    lines_where(stdout, |line| line.starts_with("--derived:"))
}

/// The decision rows of what `rigger peers` printed, in order.
pub fn decision_lines(stdout: &str) -> Vec<&str> {
    lines_where(stdout, |line| line.starts_with("decision "))
}

/// The line `rigger reset --derived` prints, ended, when the log's file held no free page.
pub fn log_left_as_it_stands_line() -> String {
    rigger::operator_lines::log_left_as_it_stands_line("reset --derived") + "\n"
}

/// The line `rigger reset --derived` prints, ended, for a rewrite that reclaimed `bytes`.
pub fn reclaimed_line(bytes: u64) -> String {
    format!("reset --derived: compacted the log file and reclaimed {bytes} byte(s) on disk\n")
}

/// The line the binary ends a failed command's stderr with: `rigger: ` before the `error` the
/// command failed on.
pub fn refusal_line(error: &str) -> String {
    let mut line = String::from("rigger: ");
    line.push_str(error);
    line
}

/// The line a rigger command that exited successfully when `ok` says so ended its stderr `err`
/// with, when it failed - a [`refusal_line`] for an error it refused on - and `None` when it
/// succeeded.
pub fn failure_line(ok: bool, err: &str) -> Option<String> {
    (!ok).then(|| err.lines().last().unwrap_or_default().to_owned())
}

/// What every command that meets the local file of a record that moved onto `conn` says of it.
pub fn moved_away(conn: &str) -> String {
    rigger::operator_lines::moved_away(&rigger::eventstore::endpoint_label(conn))
}

/// The item a start that names no spec drives.
pub const NO_SPEC_ITEM: &str = "rigger/item/-no-spec";

/// The line a command that resolves the fan-out helpers fails on when the operator's copy `file`
/// under the checkout `root`, as the command reaches that root, is the
/// [`NAMELESS_HELPER_COPY`](super::fixtures::NAMELESS_HELPER_COPY).
pub fn nameless_copy_refusal(root: &Path, file: &str) -> String {
    let copy = root.join(".claude/agents").join(file);
    format!("rigger: hooks: helper agent {}: no name", copy.display())
}

/// The [`refusal_line`] `rigger setup` ends its stderr with when its failure is the owed mark
/// beside `graph.db` it cannot remove - a directory stands at its path
/// ([`unremovable_mark_beside`](super::fixtures::unremovable_mark_beside)) - naming the mark as
/// setup reaches it, under the project root's rigger dir; never once its catch-up stopped at a
/// failure, whose stop line ends its stderr instead.
pub fn unremovable_mark_refusal() -> String {
    refusal_line(&super::fixtures::directory_refusal(
        super::fixtures::owed_mark_in(Path::new(RIGGER_DIR)).display(),
    ))
}

/// The [`refusal_line`] a command ends its stderr with when it refuses the store at `root` for
/// the scratch root it cannot resolve, the store's owning root having no UTF-8 path
/// ([`super::fixtures::unresolved_scratch_root_refusal`]).
pub fn unresolved_scratch_root_refusal_line(root: &Path) -> String {
    refusal_line(&super::fixtures::unresolved_scratch_root_refusal(
        &root.join(RIGGER_DIR),
    ))
}

/// The [`refusal_line`] a command refused at `graph.db.lock` ends its stderr with, whoever holds
/// the lock: the graph error [`rigger::contextgraph::sqlite::rebuild::REBUILD_IN_PROGRESS`].
pub fn rebuild_in_progress_line() -> String {
    let refused =
        super::fixtures::graph_error(rigger::contextgraph::sqlite::rebuild::REBUILD_IN_PROGRESS);
    refusal_line(&refused)
}

/// The whole stderr of `rigger reset --derived` on a project configured for the server-backed
/// store, where the migration does not run: one [`refusal_line`], ended.
pub fn server_backed_derived_refusal() -> String {
    refusal_line(
        "reset --derived: the delete removes rows of the event log and vacuums the file, which is \
         a mechanic of the embedded .rigger/events.db store; this project is configured for the \
         server-backed store, where the delete does not run. Re-run it against a project on the \
         sqlite backend. Refusing rather than reporting a delete that did not happen.",
    ) + "\n"
}

/// The [`refusal_line`] `rigger reset --derived` ends its stderr with over a rebuild left
/// unfinished.
pub fn unfinished_rebuild_refusal() -> String {
    refusal_line(
        "reset --derived: a rebuild of graph.db was left unfinished - run `rigger setup` to finish \
         it",
    )
}

/// The rebuild lock of the `graph.db` of `root`, held as a `rigger setup` or a `rigger reset`
/// holds `graph.db.lock`, until it is dropped.
pub fn hold_the_rebuild(root: &Path) -> rigger::contextgraph::sqlite::rebuild::RebuildLock {
    Projector::lock_rebuild(rigger_file(root, "graph.db").to_str().unwrap()).unwrap()
}

/// Whether `line` is a numbered source line (`<n> | <text>`) of a `rigger graph --show` body.
pub fn is_body_line(line: &str) -> bool {
    line.trim_start()
        .split_once(" | ")
        .map(|(pre, _)| pre.trim().parse::<u32>().is_ok())
        .unwrap_or(false)
}

/// The number of numbered source lines (`<n> | <text>`) in a `rigger graph --show` body.
pub fn body_line_count(out: &str) -> usize {
    out.lines().filter(|l| is_body_line(l)).count()
}

/// The `  <entry> <value>` lines a `rigger graph --show` output prints after its header line,
/// until the body or the note.
pub fn printed_entry_lines(out: &str) -> impl Iterator<Item = &str> {
    (out.lines().skip(2)).take_while(|line| !line.starts_with("  (") && !is_body_line(line))
}

/// An entry line's entry and value: a `referenced by <label>` entry whole, its label one of
/// [`REFERRER_LABELS`](rigger::contextgraph::REFERRER_LABELS) (spec 117, READERS), else the
/// line's first word.
fn entry_and_value(line: &str) -> (&str, &str) {
    let line = line.trim_start();
    let referrers = rigger::contextgraph::REFERRER_LABELS
        .iter()
        .find_map(|(_, label)| {
            let entry = format!("referenced by {label}");
            let value = line.strip_prefix(entry.as_str())?.strip_prefix(' ')?;
            Some((&line[..entry.len()], value))
        });
    referrers.unwrap_or_else(|| line.split_once(' ').expect("an entry line"))
}

/// The entry and value pairs a `rigger graph --show` output prints, in order (spec 119, SHOW IS
/// ONE RENDERER): the header's `file`, `line`, `kind` and `degree` (no `site:` part for a node with
/// no file), then each of its [`printed_entry_lines`] ([`entry_and_value`]).
pub fn printed_site_entries(out: &str) -> Vec<(String, String)> {
    let header = out.lines().nth(1).expect("a header line");
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    let rest = match header.strip_prefix("  site: ") {
        Some(site) => {
            let (at, rest) = site.split_once("   ").expect("a site part");
            let (file, line) = at.rsplit_once(':').expect("a file:line site");
            pairs.extend([("file", file), ("line", line)]);
            rest
        }
        None => header.trim_start(),
    };
    pairs.extend(
        rest.split("   ")
            .map(|part| part.split_once(' ').expect("an entry")),
    );
    pairs.extend(printed_entry_lines(out).map(entry_and_value));
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// The [`site_fields`](rigger::contextgraph::site_fields) entries of `site` after the CLI's
/// print transform (spec 119, SHOW IS ONE RENDERER), each string value's newlines spaces - the
/// pairs [`printed_site_entries`] reads back.
pub fn site_entries_as_printed(site: &rigger::contextgraph::EntitySite) -> Vec<(String, String)> {
    rigger::contextgraph::site_fields(site)
        .into_iter()
        .map(|(key, value)| {
            let text = match value {
                serde_json::Value::String(text) => text.replace('\n', " "),
                number => number.to_string(),
            };
            (key.to_string(), text)
        })
        .collect()
}

/// Write a heartbeat marker at `marker` last touched `secs_ago` seconds ago, so a liveness
/// reader judges a known age against its bound (0 is a marker touched right now).
pub fn plant_marker(marker: &Path, secs_ago: u64) {
    std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
    std::fs::write(marker, b"heartbeat").unwrap();
    let touched = SystemTime::now() - Duration::from_secs(secs_ago);
    std::fs::File::options()
        .write(true)
        .open(marker)
        .unwrap()
        .set_modified(touched)
        .unwrap();
}

/// The `SpawnResult` body the host records on `spawn_id` once its liveness marker went stale -
/// its liveness fault, built by the product's own constructor: a diagnosis of a silent worker,
/// not the spawn's end.
pub fn liveness_fault_body(spawn_id: &str) -> String {
    serde_json::to_string(&rigger::spawn::SpawnResult::liveness_fault(
        spawn_id, "hung", "infra",
    ))
    .unwrap()
}

/// A real `SpawnResult` body on `spawn_id` - its worker's (or the operator's) `rigger result` -
/// which ends the spawn.
pub fn real_result_body(spawn_id: &str) -> String {
    serde_json::to_string(&rigger::spawn::SpawnResult::ok(spawn_id, "done")).unwrap()
}

/// Take, without waiting, and return `.rigger/step.lock` under `root` - standing in for a
/// `rigger run` holding it for its whole duration. The lock lasts until the returned guard is
/// dropped.
pub fn hold_step_lock(root: &Path) -> HeldLock {
    take_step_lock(root).expect("the test must be able to take the lock first")
}

/// The step lock under `root`, taken without waiting through the guard `rigger run` holds it by,
/// or `None` while another holder has it. The guard unlocks when it drops instead of only closing
/// its descriptor, so a process another test thread forks, which holds a copy of that descriptor
/// until it execs, never keeps the lock past the drop.
fn take_step_lock(root: &Path) -> Option<HeldLock> {
    HeldLock::try_take(&rigger_file(root, "step.lock")).expect("the step lock opens and locks")
}

/// A second descriptor on the open file a [`hold_step_lock`] guard holds, as a process another
/// test thread forks holds one until it execs.
pub fn forked_copy(lock: &HeldLock) -> std::fs::File {
    lock.file()
        .try_clone()
        .expect("the lock's descriptor duplicates")
}

/// Configures `defaults.workdir` in the `workflow.yml` of the store under `root` - a fresh
/// directory, followed by `extra` (further `defaults` keys, two-space indented, or empty) - and
/// returns that directory with the scratch root a run of that store stamps its spawns' liveness
/// markers under once the workdir moves it off the default cache root.
pub fn configure_workdir(root: &Path, extra: &str) -> (tempfile::TempDir, String) {
    let relocated = tempfile::tempdir().expect("create the configured workdir");
    let workdir = relocated.path().to_str().unwrap().to_string();
    std::fs::write(
        rigger_file(root, "workflow.yml"),
        format!("defaults:\n  workdir: \"{workdir}\"\n{extra}"),
    )
    .expect("configure defaults.workdir");
    let scratch_root = rigger::worktree::scratch_root(root.to_str().unwrap(), &workdir, None);
    assert_ne!(
        Path::new(&scratch_root),
        super::default_scratch_root(root),
        "fixture bug: the configured workdir must move the scratch root off the default"
    );
    (relocated, scratch_root)
}

/// The current time as nanoseconds since the Unix epoch.
pub fn now_nanos() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as i64
}

/// The payload of one extracted code entity, `alpha` in `src/a.rs`.
pub fn code_entity() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "file": "src/a.rs", "name": "alpha", "kind": "function", "line": 1, "lang": "rust",
    }))
    .unwrap()
}

/// One pre-ledger batch of `src/a.rs` at the generation `h1`, valid from `secs`: the entity
/// `name` under `gc/src/a.rs@h1#0`, then an edge of that name under `gc/src/a.rs@h1#1`. The
/// derived reset rewrites the first row of the latest recording of this batch into its ledger
/// entry and deletes the rest.
pub fn pre_ledger_batch(name: &str, secs: u64) -> [Event; 2] {
    let entity = serde_json::json!({
        "file": "src/a.rs", "name": name, "kind": "function", "line": 1, "lang": "rust",
        "fresh": true,
    });
    let edge = serde_json::json!({ "file": "src/a.rs", "name": name, "lang": "rust" });
    [
        keyed(
            rigger::contextgraph::TYPE_CODE_ENTITY_EXTRACTED,
            serde_json::to_vec(&entity).unwrap(),
            "gc/src/a.rs@h1#0",
            secs,
        ),
        keyed(
            rigger::contextgraph::TYPE_EDGE_INFERRED,
            serde_json::to_vec(&edge).unwrap(),
            "gc/src/a.rs@h1#1",
            secs,
        ),
    ]
}

/// How many duplicate re-extractions [`seed_derived_duplicates`] appends.
pub const DUP_ROUNDS: usize = 3;
/// The one replay key every duplicate [`seed_derived_duplicates`] appends shares.
pub const DUP_KEY: &str = "gc/src/a.rs@h1#0";

/// Append [`DUP_ROUNDS`] re-extractions of the same [`code_entity`] under [`DUP_KEY`] to
/// `root`'s run stream - derived duplicates a reset is expected to compact.
pub fn seed_derived_duplicates(root: &Path) {
    let mut events = Vec::with_capacity(DUP_ROUNDS);
    for r in 0..DUP_ROUNDS {
        events.push(
            Event::new(
                rigger::contextgraph::TYPE_CODE_ENTITY_EXTRACTED,
                code_entity(),
            )
            .with_meta(rigger::ingest::META_REPLAY_KEY, DUP_KEY)
            .with_valid_from(UNIX_EPOCH + Duration::from_secs(1_000 + r as u64)),
        );
    }
    seed_pre_ledger_events(root, &events);
}

/// The `worker` agent definition (sonnet, Read/Edit) that runs without a worktree
/// (`isolation: none`).
pub const UNISOLATED_WORKER: &str =
    "---\nid: worker\nmodel: sonnet\ntools: [Read, Edit]\nisolation: none\n---\nDo the unit.\n";

/// The `worker` agent definition on the default, git-backed isolation.
pub const ISOLATED_WORKER: &str =
    "---\nid: worker\nmodel: sonnet\ntools: [Read, Edit]\n---\nDo the unit.\n";

/// A one-agent workflow fixture: the `worker` agent's definition and the `workflow.yml` body
/// that drives it. Each test file names its fixtures as constants of this type and writes them
/// with [`write_workflow_fixture`].
pub struct WorkflowFixture {
    pub worker: &'static str,
    pub body: &'static str,
}

/// Scaffold `root/.rigger` from `fixture`: its worker as `agents/worker.md` and its body as
/// `workflow.yml`.
pub fn write_workflow_fixture(root: &Path, fixture: &WorkflowFixture) {
    write_scaffold(root, &[("worker", fixture.worker)], fixture.body);
}

/// The shared cache's guard lock file's entry name under a scratch root.
pub const CACHE_GUARD: &str = "cargo-target.lock";

/// A one-unit git workflow whose stage carries an inline core gate and a deferred gate. The
/// deferred gate runs in the run's checkout, its item's tree, and touches [`DEFERRED_GATE_RAN`]
/// there, so a test can tell whether it ran.
pub const DEFERRED_GATE_WORKFLOW: WorkflowFixture = WorkflowFixture {
    worker: ISOLATED_WORKER,
    body: r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
  late: { run: "touch late-ran", kind: deferred }
stages:
  solo:
    agent: worker
    gates: [ok, late]
    on_pass: merge
"#,
};

/// The file [`DEFERRED_GATE_WORKFLOW`]'s deferred gate touches in the run's checkout.
pub const DEFERRED_GATE_RAN: &str = "late-ran";

/// `rigger validate` over `root` once `rigger init` has scaffolded it and `seed` has planted what
/// the test examines; asserts both exit 0 (an advisory never fails validate) and returns
/// validate's (stdout, stderr).
pub fn validate_after_init(root: &Path, seed: impl FnOnce(&Path)) -> (String, String) {
    let (_out, err, ok) = run_rigger(root, &["init"]);
    assert!(ok, "rigger init must succeed; stderr:\n{err}");
    seed(root);
    let (out, err, ok) = run_rigger(root, &["validate"]);
    assert!(
        ok,
        "validate must exit 0 (an advisory never fails it); stderr:\n{err}"
    );
    (out, err)
}

/// Scaffold `root/.rigger`: each `(id, definition)` of `agents` as `agents/<id>.md`, and
/// `workflow` as its `workflow.yml`.
pub fn write_scaffold(root: &Path, agents: &[(&str, &str)], workflow: &str) {
    let rigger = root.join(".rigger");
    std::fs::create_dir_all(rigger.join("agents")).expect("create .rigger/agents");
    for (id, definition) in agents {
        std::fs::write(rigger.join("agents").join(format!("{id}.md")), definition)
            .expect("write an agent definition");
    }
    std::fs::write(rigger.join("workflow.yml"), workflow).expect("write workflow.yml");
}

/// A committed project that declares `workflow` and each `(id, persona)` of `agents`.
pub fn project_of_agents(agents: &[(&str, &str)], workflow: &str) -> tempfile::TempDir {
    let project = super::fixtures::temp_git_project_with_commit();
    let agent = |(id, says): &(&str, &str)| {
        format!("---\nid: {id}\nmodel: sonnet\ntools: [Read, Edit]\n---\n{says}\n")
    };
    let defined: Vec<String> = agents.iter().map(agent).collect();
    let named = agents.iter().zip(&defined);
    let agents: Vec<(&str, &str)> = named.map(|((id, _), of)| (*id, of.as_str())).collect();
    write_scaffold(project.path(), &agents, workflow);
    super::fixtures::commit_definitions(project.path());
    project
}

/// Declare `entry`, one `key: value` line, under the `defaults:` block of the workflow a scaffold
/// writer left under `root`, which opens on a line of its own.
pub fn declare_default(root: &Path, entry: &str) {
    let path = rigger_file(root, "workflow.yml");
    let workflow = std::fs::read_to_string(&path).expect("read workflow.yml");
    let declared = workflow.replacen("defaults:\n", &format!("defaults:\n  {entry}\n"), 1);
    assert_ne!(declared, workflow, "the workflow opens a `defaults:` block");
    std::fs::write(&path, declared).expect("write workflow.yml");
}

/// Declare `defaults.grep_guard: true` in the workflow a scaffold writer left under `root`: the
/// one test-side spelling of a project that declares the session's grep guard.
pub fn declare_grep_guard(root: &Path) {
    declare_default(root, "grep_guard: true");
}

/// Declare `defaults.test_author: sdet-author` in the workflow a scaffold writer left under `root`:
/// a project whose build seam spawns its `sdet-author` agent.
pub fn declare_sdet_author(root: &Path) {
    declare_default(root, "test_author: sdet-author");
}

/// A project at `root` holding `workflow` and its `agents` ([`write_scaffold`]) and `text` as
/// the spec at the root-relative path `spec`.
pub fn write_spec_project(
    root: &Path,
    agents: &[(&str, &str)],
    workflow: &str,
    spec: &str,
    text: &str,
) {
    write_scaffold(root, agents, workflow);
    let spec = root.join(spec);
    std::fs::create_dir_all(spec.parent().expect("a spec path under the root"))
        .expect("create the spec's directory");
    std::fs::write(spec, text).expect("write the spec");
}

/// A project at `root` whose spec at the root-relative path `spec` has one criterion, which names the
/// function `work_on`: `src/named.rs` defines it, `src/caller.rs` calls it and `src/apart.rs` holds
/// neither. Its workflow drives the one piece, `solo`, to a landing, grounded on the code. All of it is
/// committed.
pub fn write_a_spec_that_names_code(root: &Path, spec: &str) {
    let WorkflowFixture { worker, body } = REVIEWLESS_GIT_UNIT_WORKFLOW;
    let grounded = body.replacen("grounder: nop", "grounder: symbols", 1);
    assert_ne!(grounded, body, "the workflow names the nop grounder");
    let workflow = format!("{grounded}    coverage: work_on works\n");
    let text = format!("# {spec}\n\n## Done when\n\n- [ ] work_on works\n");
    write_spec_project(root, &[("worker", worker)], &workflow, spec, &text);
    super::fixtures::commit_definitions(root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    for (file, code) in [
        ("src/named.rs", "pub fn work_on() {}\n"),
        ("src/caller.rs", "pub fn caller() {\n    work_on();\n}\n"),
        ("src/apart.rs", "pub fn apart() {}\n"),
    ] {
        std::fs::write(root.join(file), code).unwrap();
    }
    super::fixtures::git_ok(root, &["add", "-f", "src", spec]);
    super::fixtures::git_ok_with_identity(root, &["commit", "-q", "-m", "the code"]);
}

/// The grounder name [`stopping_at_the_grounder`] plants and [`assert_stopped_at_the_grounder`]
/// recognizes: one the binary's grounder registry rejects.
const REJECTED_GROUNDER: &str = "no-such-grounder";

/// `workflow`, whose grounder is `nop`, with a grounder the binary rejects instead: a `rigger run`
/// that gets past its run start - its run minted or adopted - then
/// stops selecting the grounder, before it drives an agent, so a run start that should have refused fails its test instead of hanging it.
pub fn stopping_at_the_grounder(workflow: &str) -> String {
    let stopping = workflow.replace("grounder: nop", &format!("grounder: {REJECTED_GROUNDER}"));
    assert_ne!(
        stopping, workflow,
        "fixture bug: the workflow must name the nop grounder for the stop to replace"
    );
    stopping
}

/// The run entry whose `(stdout, stderr, success)` is `output` stopped at the grounder
/// [`stopping_at_the_grounder`] planted: it failed, its last stderr line opening with the
/// unknown-grounder clause that names the rejected grounder - never the registry's list of valid
/// names, which a new grounder extends. `what` names the entry in the failure.
pub fn assert_stopped_at_the_grounder(output: &(String, String, bool), what: &str) {
    let (out, err, ok) = output;
    let clause = refusal_line(&format!("unknown grounder \"{REJECTED_GROUNDER}\""));
    assert!(
        !ok && err
            .lines()
            .last()
            .is_some_and(|last| last.starts_with(&clause)),
        "{what} gets past its run start and stops at the grounder; stdout:\n{out}\nstderr:\n{err}"
    );
}

/// Write a one-stage `workflow.yml` (plus its `worker` agent) under `root`, with `block`
/// appended verbatim after the stage.
pub fn write_workflow(root: &Path, block: &str) {
    let workflow = format!(
        "defaults:\n  grounder: nop\n\
         stages:\n  a:\n    agent: worker\n    on_pass: none\n\
         {block}"
    );
    write_scaffold(root, &[("worker", UNISOLATED_WORKER)], &workflow);
}

/// `rigger progress` from the courier project at `root` (under a throwaway `XDG_STATE_HOME`)
/// while THIS test process carries a well-formed but UNREACHABLE `KURRENTDB_CONN`, restored
/// afterwards. The shared `rigger_courier()` strips it from every child, so the courier must
/// resolve the fixture's local sqlite store and succeed; returns its output.
pub fn progress_under_an_ambient_kurrentdb_conn(root: &Path) -> Output {
    let state = tempfile::tempdir().expect("a temp XDG_STATE_HOME");
    let _restore = super::RestoreEnvVars::capture(&["KURRENTDB_CONN"]);
    std::env::set_var("KURRENTDB_CONN", "kurrentdb://127.0.0.1:1/");
    let out = run_rigger_in_state_home(
        root,
        state.path(),
        &["progress", "u1/impl#0", "did a thing"],
    );
    assert!(
        out.status.success(),
        "a courier spawned through the shared rigger_courier() helper must resolve the \
         fixture's local sqlite store, not attempt a real gRPC connection to whatever \
         KURRENTDB_CONN this test process's own environment carries; stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// Assert the courier (or run) resolved the SERVER backend: it failed inside the kurrentdb
/// adapter (the eager connect to the unreachable address) and fabricated no local sqlite event
/// log. The ABSENCE of the sqlite walk-up's `no rigger store found` is what distinguishes a
/// genuine server selection from a silent drop to the local default.
pub fn assert_selected_server(out: &Output, root: &Path, why: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "{why}: an unreachable server must fail, never silently succeed against a local fallback; \
         stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("kurrentdb"),
        "{why}: the courier must fail INSIDE the server backend, proving it resolved the server; \
         stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("no rigger store found"),
        "{why}: a server selection must not fall back to the local sqlite walk-up; stderr:\n{stderr}"
    );
    assert!(
        !rigger_file(root, "events.db").exists(),
        "{why}: a server selection must NOT fabricate a local .rigger/events.db"
    );
}

/// Assert the courier resolved the SQLITE backend: it took the local walk-up, which on a
/// never-initialized project refuses without reaching for any server.
pub fn assert_selected_sqlite(out: &Output, root: &Path, why: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success(),
        "{why}: a courier with no initialized local store must fail, not fabricate one; \
         stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("no rigger store found") && !stderr.contains("kurrentdb"),
        "{why}: a sqlite selection must resolve the LOCAL log (surfacing as a local-store error), \
         never a server connect; stderr:\n{stderr}"
    );
    assert!(
        !rigger_file(root, "events.db").exists(),
        "{why}: the refuse-to-fabricate guard must leave no local events.db behind"
    );
}

/// Seed `root` with a reviewless single-stage workflow: one `worker` agent, one always-passing
/// core gate, and `on_pass: merge` - the smallest workflow whose unit reaches the git integration
/// path.
pub const REVIEWLESS_GIT_UNIT_WORKFLOW: WorkflowFixture = WorkflowFixture {
    worker: "---\nid: worker\nmodel: sonnet\ntools: [Read, Edit]\n---\nDo the unit.\n",
    body: r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  solo:
    agent: worker
    gates: [ok]
    on_pass: merge
"#,
};

/// Overwrite the worker agent's PROMPT body in the item's tree `tree` and commit it onto the
/// item there (spec 13, unit 1), drifting the definition the run reads from what a prior
/// `rigger run` pinned - the mid-campaign prompt edit that silently changes replay semantics,
/// which pinning exists to catch.
pub fn edit_worker_prompt(tree: &Path, new_body: &str) {
    std::fs::write(
        tree.join(".rigger").join("agents").join("worker.md"),
        format!("---\nid: worker\nmodel: sonnet\ntools: [Read, Edit]\nisolation: none\n---\n{new_body}\n"),
    )
    .unwrap();
    super::fixtures::commit_definitions(tree);
}

/// The escalating twin of [`REVIEWLESS_GIT_UNIT_WORKFLOW`]: the same shape, but its one gate
/// always fails and `defaults.max_retries: 1` means `safety::remediate(1, 1)` escalates on the
/// FIRST failed attempt (`bounded_then_escalates` in `crates/rigger-domain/src/safety.rs` pins that
/// arithmetic), so a single implementer attempt whose gate goes red - never a crash, which is
/// infrastructure and charges no attempt - is enough to drive the unit terminal without ever
/// integrating.
pub const REVIEWLESS_GIT_ESCALATING_UNIT_WORKFLOW: WorkflowFixture = WorkflowFixture {
    worker: ISOLATED_WORKER,
    body: r#"defaults:
  grounder: nop
  max_retries: 1
gates:
  red: { run: "false", kind: core }
stages:
  solo:
    agent: worker
    gates: [red]
    on_pass: merge
"#,
};

/// Spec 88, criterion 3 (ESCALATION RESUMES) shared setup: drive `solo` to a genuine terminal
/// escalation through `rigger run` on the default scratch root - its implementer writes a change
/// in the unit worktree and the red gate fails it - and assert the escalated end state from the
/// run's output and its log before returning. Every `resume-unit` test builds on this SAME real,
/// git-backed escalated unit.
/// It commits the project's definitions first (`commit_definitions`).
pub fn escalate_solo_unit(root: &Path) {
    write_workflow_fixture(root, &REVIEWLESS_GIT_ESCALATING_UNIT_WORKFLOW);
    super::fixtures::commit_definitions(root);
    let arm = "  *\"Do the unit.\"*)\n    echo \"pub fn work() {}\" >> work.rs\n    ;;\n";
    let (out, err, ok, _fake) =
        run_on_arms(root, &["run"], &super::default_scratch_root(root), arm);
    assert!(
        ok,
        "a run that ends in an escalation still exits 0; stderr: {err}"
    );
    let solo = out.lines().find(|l| l.trim_start().starts_with("solo "));
    assert!(
        solo.is_some_and(|l| l.contains("escalated"))
            && out.contains("incomplete: not every unit integrated"),
        "the red gate must exhaust remediation into an escalated end state; got: {out:?}"
    );
    assert!(
        read_run_events(root)
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_ESCALATED),
        "the escalation is on the log"
    );
}

/// Seed `<root>/.rigger/events.db` with rows in `project`'s run stream whose position order and
/// revision order DISAGREE (spec 71's corruption signature) by inserting directly - bypassing the
/// store's own always-increasing revision assignment, the only way to reach this shape. Three
/// rows land in this insertion (position) order: revision 5, then 1, then 2 - distinct values
/// (satisfying `UNIQUE(stream, revision)`, the on-disk shape a write into a compaction-opened
/// revision hole leaves) where positions 2 and 3 both carry a revision at or below the running
/// maximum (5). Each row is stamped `recorded_at` (and `valid_from`).
pub fn seed_order_signature(root: &Path, project: &str, recorded_at: i64) {
    let rigger_dir = root.join(".rigger");
    std::fs::create_dir_all(&rigger_dir).unwrap();
    let db = rigger_dir.join("events.db");
    // Open through the real store first, so the schema is laid down exactly as the binary
    // itself would lay it down.
    Store::open(db.to_str().unwrap()).unwrap();
    let stream = format!(
        "{}{}",
        Namespaced::prefix_for(project),
        rigger::conductor::STREAM
    );
    let conn = rusqlite::Connection::open(&db).unwrap();
    for revision in [5i64, 1, 2] {
        conn.execute(
            "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
             VALUES (?1, 'Seed', ?2, X'7b7d', '{}', ?3, ?3, ?4)",
            rusqlite::params![stream, format!("seed-{revision}"), recorded_at, revision],
        )
        .unwrap();
    }
}

/// The reclaimed byte count a `rigger reset` report states right after `marker` (`... <marker>N
/// byte(s) ...`), or `None` when the report carries no such clause.
pub fn reported_reclaimed_bytes(report: &str, marker: &str) -> Option<u64> {
    let start = report.find(marker)? + marker.len();
    let rest = &report[start..];
    let end = rest.find(" byte(s)")?;
    rest[..end].trim().parse().ok()
}

/// The line `rigger validate` warns of log bloat on, over a store still holding `events` derived
/// events.
pub fn bloat_advisory_naming(events: usize) -> String {
    format!(
        "warning: the event log still holds {events} derived event(s); run `rigger reset \
         --derived` to delete them."
    )
}

/// Every line naming `rigger reset --derived` among `stderr`, what `rigger validate` wrote there,
/// in order: the log-bloat advisory, and nothing else of validate's.
pub fn bloat_lines(stderr: &str) -> Vec<&str> {
    lines_where(stderr, |line| line.contains("rigger reset --derived"))
}

/// Every line naming gating roles among `stderr`, what `rigger validate` wrote there, in order:
/// the unbounded wall-clock advisory, and nothing else of validate's.
pub fn wall_clock_advisory_lines(stderr: &str) -> Vec<&str> {
    lines_where(stderr, |line| line.contains("gating role(s)"))
}

/// Every line of `stdout`, what `rigger validate` printed there, that reports the build
/// environment, in order: each `build env:` line, then the `build budget:` line.
pub fn build_report_lines(stdout: &str) -> Vec<&str> {
    lines_where(stdout, |line| line.starts_with("build "))
}

/// The [`build_report_lines`] of a workflow declaring no build variable and no build budget:
/// none declared, then the default budget of 4.
pub const UNDECLARED_BUILD_REPORT: &[&str] = &["build env: none declared", "build budget: 4"];

/// The `config valid:` lines of `stdout`, what `rigger validate` printed there, in order.
pub fn config_valid_lines(stdout: &str) -> Vec<&str> {
    lines_where(stdout, |line| line.starts_with("config valid:"))
}

/// The `config valid:` line `rigger validate` prints over a fresh scaffold whose workflow
/// declares `gates` gates: its seven agents, the six role seeds and the `sdet-author` test author,
/// and its four stages.
pub fn fresh_scaffold_valid_line(gates: usize) -> String {
    format!("config valid: 7 agents, 4 stages, {gates} gates")
}

/// What a `rigger init` with nothing left to scaffold prints, in full.
pub const ALREADY_INITIALIZED: &str = "rigger init: already initialized; nothing to scaffold\n";

/// The lines of `text` that `keep` admits, in order: the one picker of the lines a command
/// printed that a test compares.
pub fn lines_where(text: &str, keep: impl Fn(&str) -> bool) -> Vec<&str> {
    text.lines().filter(|line| keep(line)).collect()
}

/// Install a fake `claude` on a fresh directory: the checked-in stream-json stand-in
/// `claude-code-arms-agent.sh`, answering each spawn from the shell `case` `arms` over its system
/// prompt (the content of the file its `--system-prompt-file` names; each arm is
/// `*MARKER*) ... ;;`, and what it prints is the session's `result`), failing loudly on any
/// prompt no arm names. Only the arms are written here ([`super::fixtures::write_claude_arms`]),
/// beside the stand-in's symlink in the directory's `bin`. Returns the directory (keep it alive for the run) and a `PATH` value that
/// resolves the stand-in first.
pub fn install_fake_claude(arms: &str) -> (tempfile::TempDir, String) {
    let fakebin = tempfile::tempdir().unwrap();
    let path_env =
        super::repo::stub_path(fakebin.path(), "claude", Some("claude-code-arms-agent.sh"));
    super::fixtures::write_claude_arms(&fakebin.path().join("bin"), arms);
    (fakebin, path_env)
}

/// An arm of [`install_fake_claude`] for the `Do the unit.` workers: the launch records, in the
/// directory of the fake, its argv, its working directory, its first user message, the
/// `KURRENTDB_CONN` it was started with (`unset` when none) and the agent streams its scratch root
/// holds while it runs, then writes the change a merging stage lands.
pub const RECORDING_WORKER_ARM: &str = r#"  *"Do the unit."*)
    printf '%s\0' "$@" > "$here/argv"
    pwd -P > "$here/cwd"
    printf '%s\n' "$first" > "$here/first-message"
    printf '%s' "${KURRENTDB_CONN-unset}" > "$here/conn"
    ls "$RIGGER_TMPDIR"/agent-stream/* > "$here/streams" || true
    echo "pub fn work() {}" > work.rs
    ;;
"#;

/// `rigger <args>` in `cwd` under the scratch root `scratch`, with [`RECORDING_WORKER_ARM`]'s fake
/// `claude` first on PATH: [`run_on_arms`]'s four values, the directory holding what the arm
/// recorded last.
pub fn run_recording(
    cwd: &Path,
    args: &[&str],
    scratch: &Path,
) -> (String, String, bool, tempfile::TempDir) {
    run_on_arms(cwd, args, scratch, RECORDING_WORKER_ARM)
}

/// `rigger <args>` in `cwd` under the scratch root `scratch`, with a fake `claude` answering from
/// `arms` ([`install_fake_claude`]) first on PATH: its stdout, stderr and success, then the
/// directory holding the fake, which keeps it alive.
pub fn run_on_arms(
    cwd: &Path,
    args: &[&str],
    scratch: &Path,
    arms: &str,
) -> (String, String, bool, tempfile::TempDir) {
    let (fakebin, path_env) = install_fake_claude(arms);
    let (out, err, ok) = run_rigger_envs(cwd, args, &fake_claude_env(&path_env, scratch));
    (out, err, ok, fakebin)
}

/// What an author session answers once its work is done, as the stand-in `claude` prints it:
/// `answer`, then the handover line the author handover contract asks its final message to end
/// with.
pub fn handed_over(answer: &str) -> String {
    format!(
        "{answer}\n{}",
        rigger_conductor::prompt_surface::AUTHOR_HANDOVER_LINE
    )
}

/// The author handover contract the conductor appends to every author's task, its line filled.
pub fn handover_contract() -> String {
    use rigger_conductor::prompt_surface::{AUTHOR_HANDOVER, AUTHOR_HANDOVER_LINE};
    rigger_domain::prompt_surface::fill(AUTHOR_HANDOVER, &[("line", AUTHOR_HANDOVER_LINE)])
}

/// The ask for its account (spec 218) the conductor appends to the task of the writer of the piece
/// `unit`, which has a tree of its own: the account, with the answers it owes about the files its work
/// changes (spec 221).
pub fn writers_ask(unit: &str) -> String {
    use rigger_conductor::prompt_surface::{ACCOUNT_SHAPE, AUTHOR_ACCOUNT};
    asked_for(AUTHOR_ACCOUNT, [("shape", ACCOUNT_SHAPE), ("unit", unit)])
}

/// The ask for the closing account of the run `run` the conductor appends to its check-in's task, as
/// [`writers_ask`] is a piece's.
pub fn closers_ask(run: &str) -> String {
    use rigger_conductor::prompt_surface::{CLOSING_ACCOUNT, CLOSING_SHAPE};
    asked_for(CLOSING_ACCOUNT, [("shape", CLOSING_SHAPE), ("run", run)])
}

/// The ask for an `account`, its `slots` filled and its data showing the answers about files, then what
/// those are, and what the account may say of the parts of the project.
fn asked_for(account: &str, slots: [(&str, &str); 2]) -> String {
    use rigger_conductor::prompt_surface::{ACCOUNT_FILES, FILES_ASK, FILES_SHAPE, PARTS_ASK};
    use rigger_domain::prompt_surface::fill;
    let files = fill(ACCOUNT_FILES, &[("shape", FILES_SHAPE)]);
    fill(account, &[&slots[..], &[("files", &files)]].concat()) + FILES_ASK + PARTS_ASK
}

/// The files that `again`, the task of a session that goes on since its hand-back was refused, names as
/// left with no answer that fits: between `missed`, which it opens with, and the ask `asked`.
pub fn told_silent<'a>(again: &'a str, missed: &str, asked: &str) -> Vec<&'a str> {
    let after = again.strip_prefix(missed).expect(again);
    let (told, _) = after.split_once(asked).expect(again);
    let files = told.lines().filter_map(|line| line.strip_prefix("- "));
    files.collect()
}

/// One answer a reviewer is given of a change, about the file `path`: that it is for `words`, in the key
/// `account`.
pub fn answer_given(path: &str, words: &str) -> String {
    let words = format!(": {words}");
    let slots = [
        ("path", path),
        ("key", "account"),
        ("words", &words),
        ("account", ""),
    ];
    let answer = rigger_conductor::prompt_surface::REVIEW_ANSWER;
    rigger_domain::prompt_surface::fill(answer, &slots)
}

/// What a check-in and its reviewers are given of a run that set out to meet `criterion`, each of whose `pieces`
/// landed with the account [`emit_answers`] records: the piece, what that serves, and of each account it wrote over
/// the owner's correction the part, his words and its own.
pub fn plan_given(criterion: &str, pieces: &[(&str, &str, &[[&str; 3]])]) -> String {
    use rigger_conductor::prompt_surface::{
        REVIEW_ACCOUNT_ALL_DONE, RUN_PLAN, RUN_PLAN_ACCOUNT, RUN_PLAN_PIECE, RUN_PLAN_REVISED,
    };
    let as_before = ("summary", "The system behaves as before.");
    let account = fill(
        RUN_PLAN_ACCOUNT,
        &[as_before, ("not_done", REVIEW_ACCOUNT_ALL_DONE)],
    );
    let piece = |(unit, serves, revised): &(&str, &str, &[[&str; 3]])| {
        let slots = [
            ("unit", *unit),
            ("stands", "landed"),
            ("serves", serves),
            ("account", &*account),
        ];
        let over_his = |[part, owners, words]: &[&str; 3]| {
            let slots = [
                ("unit", *unit),
                ("part", part),
                ("owners", owners),
                ("words", words),
            ];
            fill(RUN_PLAN_REVISED, &slots)
        };
        fill(RUN_PLAN_PIECE, &slots) + &revised.iter().map(over_his).collect::<String>()
    };
    let criteria = format!("- {criterion}\n");
    let pieces: String = pieces.iter().map(piece).collect();
    fill(RUN_PLAN, &[("criteria", &criteria), ("pieces", &pieces)])
}

/// What the conductor appends to the task of the writer of the piece `unit`: the [`writers_ask`], then
/// the [`handover_contract`].
pub fn writers_contract(unit: &str) -> String {
    writers_ask(unit) + &handover_contract()
}

/// The environment a run of [`install_fake_claude`]'s fake takes: `path_env` and the scratch root
/// `scratch`.
pub fn fake_claude_env<'a>(path_env: &'a str, scratch: &'a Path) -> [(&'a str, &'a str); 2] {
    [
        ("PATH", path_env),
        ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
    ]
}

/// A committed git project whose workflow is one unit, `a`, that a worker builds and a judge rules on.
pub fn judged_project() -> tempfile::TempDir {
    let project = super::fixtures::temp_git_project_with_commit();
    let judge = "---\nid: judge\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nRule on it.\n";
    let workflow = r#"defaults:
  grounder: nop
  max_retries: 3
stages:
  a:
    agent: worker
    on_pass: merge
    review: { adjudicator: judge }
"#;
    let agents = [("worker", ISOLATED_WORKER), ("judge", judge)];
    write_scaffold(project.path(), &agents, workflow);
    super::fixtures::commit_definitions(project.path());
    project
}

/// The shell that ends the `Rule on it.` arm of a [`judged_project`]: the judge approves after three turns,
/// its result reporting each of its four token counts, 4321 in all, as Claude Code names them.
pub fn judge_reports() -> String {
    let init = serde_json::json!({
        "type": "system", "subtype": "init", "session_id": "judged",
        "mcp_servers": [{"name": "rigger", "status": "connected"}],
    });
    let result = serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "num_turns": 3,
        "session_id": "judged", "result": r#"{"verdict":"approve"}"#,
        "usage": {
            "input_tokens": 1, "output_tokens": 20,
            "cache_creation_input_tokens": 300, "cache_read_input_tokens": 4000,
        },
    });
    format!("    printf '%s\\n' '{init}' '{result}' >&3\n    exec true ;;\n")
}

/// How many 25 ms polls [`run_on_arms_beside`] gives a run: two minutes.
pub const POLLS_BESIDE_A_RUN: u32 = 4800;

/// [`run_on_arms`] with `beside` called over the fake's directory at each poll of the running
/// `rigger`, so a test acts on a live run from no thread of its own: a run still waiting past
/// [`POLLS_BESIDE_A_RUN`] is ended through its handle and panics here, never hanging the suite.
pub fn run_on_arms_beside(
    cwd: &Path,
    args: &[&str],
    scratch: &Path,
    arms: &str,
    beside: impl FnMut(&Path),
) -> (String, String, bool, tempfile::TempDir) {
    run_on_arms_beside_with(cwd, args, &[], scratch, arms, beside)
}

/// [`run_on_arms_beside`] with the extra environment `envs` set after the fake's own.
pub fn run_on_arms_beside_with(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    scratch: &Path,
    arms: &str,
    mut beside: impl FnMut(&Path),
) -> (String, String, bool, tempfile::TempDir) {
    let (fakebin, path_env) = install_fake_claude(arms);
    let mut all = fake_claude_env(&path_env, scratch).to_vec();
    all.extend_from_slice(envs);
    let (out, err, ok) = run_rigger_within(cwd, args, &all, POLLS_BESIDE_A_RUN, |_| {
        beside(fakebin.path())
    })
    .expect("the run ends once its holds are released");
    (out, err, ok, fakebin)
}

/// The `Do the unit.` implementer arm that keeps a run mid-unit: it records its working directory
/// in `cwd` beside the fake, marks `started` there, waits for a `release` there
/// ([`release_the_unit`]), then writes the change a merging stage lands.
pub const HOLDING_WORKER_ARM: &str = r#"  *"Do the unit."*)
    pwd -P > "$here/cwd"
    : > "$here/started"
    while [ ! -e "$here/release" ]; do sleep 0.05; done
    echo "pub fn work() {}" > work.rs
    ;;
"#;

/// Where a [`HOLDING_WORKER_ARM`] implementer of the fake installed at `fakebin` marks that it
/// started: the directory its arms run in.
pub fn unit_started(fakebin: &Path) -> PathBuf {
    fakebin.join("bin").join("started")
}

/// Let every [`HOLDING_WORKER_ARM`] implementer of the fake installed at `fakebin` go on.
pub fn release_the_unit(fakebin: &Path) {
    std::fs::write(fakebin.join("bin").join("release"), "").unwrap();
}

/// The shell of a session whose first launch marks `started` beside the fake and waits for a
/// `release` there ([`release_the_unit`]), then dies with no result: the launch a test ends its run
/// at with [`a_run_interrupted_at_its_waiting_launch`]. Each later launch goes on past it.
pub const FIRST_LAUNCH_WAITS_FOR_ITS_INTERRUPT: &str = r#"    if [ ! -e "$here/started" ]; then
        : > "$here/started"
        while [ ! -e "$here/release" ]; do sleep 0.05; done
        exit 1
    fi
"#;

/// `rigger run` in `cwd` under the scratch root `scratch` over the fake host answering from
/// `arms`, interrupted as an operator's Ctrl-C interrupts a driver once a launch
/// [`FIRST_LAUNCH_WAITS_FOR_ITS_INTERRUPT`] holds is live, its stranded session then released:
/// every spawn before that launch is answered in the run's log, and that one is not.
#[cfg(unix)]
pub fn a_run_interrupted_at_its_waiting_launch(cwd: &Path, scratch: &Path, arms: &str) -> EndedRun {
    let ended = a_run_ended_mid_units(cwd, &["run"], scratch, &[], arms, &["started"], |driver| {
        assert!(
            super::interrupt_pid(driver.id()),
            "the interrupt reaches the driver"
        );
        driver.wait().unwrap();
    });
    release_the_unit(ended.fake.path());
    ended
}

/// What `.rigger/step.lock` under `root` holds: the record a run's driver keeps of itself.
pub fn driver_record(root: &Path) -> String {
    std::fs::read_to_string(rigger_file(root, "step.lock")).unwrap_or_default()
}

/// Whether no process holds the step lock under `root` now: none when there is no lock file.
pub fn step_lock_free(root: &Path) -> bool {
    !rigger_file(root, "step.lock").exists() || take_step_lock(root).is_some()
}

/// `rigger run` in `cwd` under the scratch root `scratch`, with [`HOLDING_WORKER_ARM`]'s fake
/// first on PATH and the extra environment `envs`, driven until its implementer is mid-unit; then
/// `end` is handed the driver's handle and ends it. The caller releases the stranded implementer
/// ([`release_the_unit`]). A run that ends before it reaches its
/// implementer panics with its output.
pub fn a_run_ended_mid_unit(
    cwd: &Path,
    scratch: &Path,
    envs: &[(&str, &str)],
    end: impl FnOnce(&mut Child),
) -> EndedRun {
    a_run_ended_mid_units(
        cwd,
        &["run"],
        scratch,
        envs,
        HOLDING_WORKER_ARM,
        &["started"],
        end,
    )
}

/// [`a_run_ended_mid_unit`] started as `rigger <args>` over the fake host answering from `arms`,
/// driven until each of `started`, a file its arms mark beside the fake, exists.
/// It commits the project's definitions first (`commit_definitions`).
pub fn a_run_ended_mid_units(
    cwd: &Path,
    args: &[&str],
    scratch: &Path,
    envs: &[(&str, &str)],
    arms: &str,
    started: &[&str],
    end: impl FnOnce(&mut Child),
) -> EndedRun {
    super::fixtures::commit_definitions(cwd);
    let (fakebin, path_env) = install_fake_claude(arms);
    let mut all = fake_claude_env(&path_env, scratch).to_vec();
    all.extend_from_slice(envs);
    let (state, child) = spawn_rigger(cwd, args, &all, &[]);
    let mut owned = OwnedChild::new(child);
    let marks: Vec<PathBuf> = started
        .iter()
        .map(|name| fakebin.path().join("bin").join(name))
        .collect();
    let all_started = || marks.iter().all(|mark| mark.exists());
    let ended = super::fixtures::wait_until_for(POLLS_BESIDE_A_RUN, || {
        all_started() || !matches!(owned.child().try_wait(), Ok(None))
    });
    if !all_started() {
        let outcome = ended.then(|| rigger_outcome(owned.into_child()));
        panic!("the run must reach its implementer; it ended with {outcome:?}");
    }
    let record = driver_record(cwd);
    end(owned.child());
    EndedRun {
        record,
        fake: fakebin,
        path_env,
        _state: state,
    }
}

/// A run [`a_run_ended_mid_unit`] ended: the record its live driver kept, the directory of its
/// fake host, which keeps the fake alive, the `PATH` value that finds that fake first, and the
/// state home the driver was started with, kept for the driver a relaunch starts with it.
pub struct EndedRun {
    pub record: String,
    pub fake: tempfile::TempDir,
    pub path_env: String,
    _state: tempfile::TempDir,
}

/// Place an operator hold on the current run of the project at `root`, as `rigger hold` does.
pub fn hold_the_run(root: &Path) {
    let (out, err, ok) = run_rigger(root, &["hold", "--reason", "the operator stops the run"]);
    assert!(ok, "the operator hold lands; stdout: {out}\nstderr: {err}");
}

/// Plant a stale agent stream under `scratch`, for a run that must leave it: its path.
pub fn plant_stale_stream(scratch: &Path) -> std::path::PathBuf {
    let stale = scratch.join("agent-stream/old-run/old-spawn.0.jsonl");
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, "stale").unwrap();
    stale
}

/// A project whose spec's meeting `rigger critique` holds over the critique stub
/// ([`write_critique_stub`](super::repo::write_critique_stub)): its workflows, personas and spec, the
/// call, and what the author does meanwhile.
pub mod spec_meeting {
    use super::{run_rigger_envs, write_spec_project, LiveCall};
    use crate::common::fixtures::NOTHING;
    use crate::common::repo::{critique_stub_seat, write_critique_stub};
    use rigger::review::critique_hash;
    use serde_json::{json, Value};
    use std::path::Path;

    /// A workflow whose plan-critique gate names the `critic` persona as its adversary: a meeting of
    /// one seat.
    pub const CRITIC_WORKFLOW: &str = "defaults:\n  grounder: nop\nstages:\n  plan:\n    agent: planner\n    \
     produces: dag\n  plan-critique:\n    needs: [plan]\n    adversary: critic\n    adjudicator: judge\n";

    /// A workflow whose meeting has two seats: its critic and the agent of its fan-out stage.
    pub const PAIR_WORKFLOW: &str =
        "defaults:\n  grounder: nop\nstages:\n  plan:\n    agent: planner\n    \
     produces: dag\n  plan-critique:\n    needs: [plan]\n    adversary: critic\n    \
     adjudicator: judge\n  implement:\n    needs: [plan-critique]\n    agent: builder\n    \
     strategy: fan-out\n    on_pass: none\n";

    pub const PLANNER: &str =
    "---\nid: planner\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nDecompose the spec.\n";
    pub const CRITIC: &str =
        "---\nid: critic\nmodel_ladder: [sonnet, opus]\ntools: [Read, Bash, Grep, \
     Agent]\nisolation: none\n---\nYou are the CRITIC-PERSONA adversary.\n";
    pub const JUDGE: &str =
        "---\nid: judge\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nJudge. \
     End with {\"verdict\":\"approve\"}.\n";
    pub const BUILDER: &str =
        "---\nid: builder\nmodel: opus\ntools: [Read, Edit, Write, Bash]\nisolation: \
     worktree\n---\nYou are the BUILDER-PERSONA.\n";
    pub const TESTER: &str =
        "---\nid: tester\nmodel: haiku\ntools: [Read, Edit, Write, Bash]\nisolation: \
     worktree\n---\nYou are the TESTER-PERSONA.\n";
    pub const LENS: &str =
        "---\nid: lens\nmodel: sonnet\ntools: [Read, Bash]\nisolation: none\n---\nYou \
     are the LENS-PERSONA.\n";

    pub const SPEC_REL: &str = "specs/9-demo.md";
    pub const SPEC: &str =
        "# 9 - A demo spec\n\n## Design\n\nThe widget renders.\n\n## Done when\n\n\
     - [ ] a test proves the widget renders\n- [ ] a test proves the widget hides\n";

    /// [`SPEC`]'s content hash, spelled out: FNV-1a 64 over its raw bytes as 16 lowercase hex digits,
    /// the key every turn on it is persisted under.
    pub const SPEC_HASH: &str = "ff026c95e7c7af01";

    /// A project at `root` carrying `workflow` with its personas and the demo spec.
    pub fn scaffold(root: &Path, workflow: &str) {
        write_spec_project(
            root,
            &[
                ("planner", PLANNER),
                ("critic", CRITIC),
                ("judge", JUDGE),
                ("builder", BUILDER),
                ("tester", TESTER),
                ("lens", LENS),
            ],
            workflow,
            SPEC_REL,
            SPEC,
        );
    }

    /// `rigger critique <spec>` in `root` with `path` as its PATH and `scratch` as its scratch root.
    pub fn critique(root: &Path, spec: &str, path: &str, scratch: &Path) -> (String, String, bool) {
        run_rigger_envs(
            root,
            &["critique", spec],
            &[("PATH", path), ("RIGGER_TMPDIR", scratch.to_str().unwrap())],
        )
    }

    /// [`critique`] of [`SPEC_REL`] under way, so a test acts as its author while it runs.
    pub fn live_critique(root: &Path, path: &str, scratch: &Path) -> LiveCall {
        let envs = [("PATH", path), ("RIGGER_TMPDIR", scratch.to_str().unwrap())];
        LiveCall::start(root, &["critique", SPEC_REL], &envs)
    }

    /// A decision of the author's under `id` that governs [`SPEC_REL`] and says `summary`.
    pub fn deciding(id: &str, summary: &str) -> Value {
        json!({"id": id, "summary": summary, "governs": [SPEC_REL]})
    }

    /// Rewrite the text of [`SPEC_REL`] under `root` as its author, and return the new text's hash.
    pub fn edit_spec(root: &Path, text: &str) -> String {
        std::fs::write(root.join(SPEC_REL), text).unwrap();
        critique_hash(text)
    }

    /// A fresh critique stub in which each seat's n-th turn says `says[n]`, and each past the last that
    /// one again: its work directory, which keeps it alive, and the PATH that runs it.
    pub fn stub(says: &[&str]) -> (tempfile::TempDir, String) {
        let work = tempfile::tempdir().unwrap();
        let path = write_critique_stub(work.path(), says);
        (work, path)
    }

    /// [`stub`] in which every seat says [`NOTHING`] but each seat of `seats`, which says its own words
    /// turn by turn ([`critique_stub_seat`]).
    pub fn seats_stub(seats: &[(&str, &[&str])]) -> (tempfile::TempDir, String) {
        let (work, path) = stub(&[NOTHING]);
        for (seat, says) in seats {
            critique_stub_seat(work.path(), seat, says);
        }
        (work, path)
    }
}
