//! Fixtures that read this repository's own checked-in files: sources, docs and manifests (as
//! text, or with the lock through cargo's resolver), and its gate scripts, run by path.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub use super::fixtures::table_lines;
use super::fixtures::{exec_hook, recorded_argv, recorded_task};
use rigger::spawn::RUN_BRANCH_ENV;

/// The repository root (the package's manifest directory).
pub fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The `sh` command [`run_sh_exit`] runs with `args` from `repo`, with each `(name, value)` of
/// `envs` set and the run's branch ([`RUN_BRANCH_ENV`]) removed from what it inherits unless a row
/// sets it, so a gate's own `cargo test` cannot hand its run's branch to a fixture repository.
pub fn sh_command(repo: &Path, args: &[&OsStr], envs: &[(&str, &OsStr)]) -> Command {
    let mut sh = Command::new("sh");
    sh.args(args)
        .env_remove(RUN_BRANCH_ENV)
        .envs(envs.iter().copied())
        .current_dir(repo);
    sh
}

/// [`sh_command`] run to its end. Returns (exit code, output).
pub fn run_sh_exit(repo: &Path, args: &[&OsStr], envs: &[(&str, &OsStr)]) -> (Option<i32>, String) {
    super::shell_exit(&sh_command(repo, args, envs).output().unwrap())
}

/// [`run_sh_exit`] read through [`super::passed`]. Returns (passed, output).
pub fn run_sh(repo: &Path, args: &[&OsStr], envs: &[(&str, &OsStr)]) -> (bool, String) {
    super::passed(run_sh_exit(repo, args, envs))
}

/// This repository's gate script `name` (under `.rigger/gates/`) run by path with `args` from
/// `repo`, the working directory a gate runs in, with each `(name, value)` of `envs` set
/// ([`run_sh_exit`]). Returns (exit code, output).
pub fn run_gate_script_exit(
    repo: &Path,
    name: &str,
    args: &[&str],
    envs: &[(&str, &OsStr)],
) -> (Option<i32>, String) {
    let script = repo_root().join(".rigger/gates").join(name);
    let argv: Vec<&OsStr> = std::iter::once(script.as_os_str())
        .chain(args.iter().map(OsStr::new))
        .collect();
    run_sh_exit(repo, &argv, envs)
}

/// [`run_gate_script_exit`] read through [`super::passed`]. Returns (passed, output).
pub fn run_gate_script(
    repo: &Path,
    name: &str,
    args: &[&str],
    envs: &[(&str, &OsStr)],
) -> (bool, String) {
    super::passed(run_gate_script_exit(repo, name, args, envs))
}

/// `cargo tree --prefix none` with `args`, run from [`repo_root`] so the resolver reads this
/// repository's committed manifests and lock whatever the process CWD. The cargo binary is the
/// one that built this suite - `env!("CARGO")` is set by cargo at build time and always points
/// at a real cargo - so the suite needs nothing on `PATH`. `--prefix none` prints bare
/// `name vX.Y.Z` lines instead of tree glyphs, the one rendering that is stable across cargo
/// versions: PR #27's CI ran a newer stable whose glyph rendering broke a glyph-stripping parse.
pub fn cargo_tree(args: &[&str]) -> Output {
    let cargo_bin = env!("CARGO");
    Command::new(cargo_bin)
        .current_dir(repo_root())
        .args(["tree", "--prefix", "none"])
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn `{cargo_bin} tree {args:?}`: {e}"))
}

/// The text of the checked-in file at `rel` (relative to [`repo_root`]).
pub fn repo_text(rel: &str) -> String {
    super::fixtures::read_text(&repo_root().join(rel))
}

/// A PATH that finds `tool` in a directory under `work`, as the checked-in `tests/fixtures`
/// script `stub` when one is given, ahead of the ambient PATH; with no stub the directory is
/// empty and the whole PATH.
pub fn stub_path(work: &Path, tool: &str, stub: Option<&str>) -> String {
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let Some(stub) = stub else {
        return bin.display().to_string();
    };
    let script = repo_root().join("tests/fixtures").join(stub);
    #[cfg(unix)]
    std::os::unix::fs::symlink(script, bin.join(tool)).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(script, bin.join(tool)).unwrap();
    let ambient = std::env::var_os("PATH").unwrap_or_default();
    let path = std::iter::once(bin).chain(std::env::split_paths(&ambient));
    std::env::join_paths(path)
        .expect("no PATH entry holds the separator")
        .into_string()
        .expect("the PATH is UTF-8")
}

/// The checked-in session silent 7 s, past the host's unbounded wake-up interval, then ending in a
/// result.
pub const SILENT_PAST_THE_POLL: &str = "claude-code-silent-past-the-poll-then-result-agent.sh";

/// The checked-in session whose processes start where a stop or an end can miss them, at the
/// moment its `RIGGER_FORK_AT` names, each read through the FIFO witness (`common::witness`).
pub const FORKS_AT_STOP_AGENT: &str = "claude-code-forks-at-stop-agent.sh";

/// The checked-in stand-in for the `claude` of a spec's meeting, which [`write_critique_stub`] puts first on
/// PATH.
const CRITIQUE_STUB: &str = "claude-code-critique-agent.sh";

/// The files the critique stub reads and writes beside its PATH symlink (`<work>/bin`): the
/// directory of the transcripts its seats' turns replay ([`CRITIQUE_SAYS`]), its count of the
/// sessions started, its first session's first stdin line, argv, the system prompt its
/// `--system-prompt-file` named and the `KURRENTDB_CONN` it was started with, the record of every
/// session's launch, the tree its first session copies into its working directory, and the mark
/// that has every session end by itself after each turn.
const CRITIQUE_SAYS: &str = "says";
const CRITIQUE_SPAWNS: &str = "critique-spawns";
const CRITIQUE_TASK: &str = "critique-task.jsonl";
const CRITIQUE_ARGV: &str = "critique-argv";
const CRITIQUE_LAUNCHES: &str = "critique-launches";
const CRITIQUE_WRITES: &str = "critique-writes";
const CRITIQUE_ENDS_AFTER_A_TURN: &str = "critique-ends-after-a-turn";
/// The critique stub's record of the system prompt it was started with: the content of the file
/// its `--system-prompt-file` named, copied at spawn time (the host removes that file once the
/// spawn ends). Read with [`critique_stub_record`].
pub const CRITIQUE_SYSTEM_PROMPT: &str = "critique-system-prompt";
/// The critique stub's record of the `KURRENTDB_CONN` it was started with, `unset` when its
/// environment carried none. Read with [`critique_stub_record`].
pub const CRITIQUE_CONN: &str = "critique-conn";

/// The seat directory of [`CRITIQUE_SAYS`] the critique stub reads for a seat with none of its own.
const ANY_SEAT: &str = "any";

/// A PATH that runs the checked-in critique stub as `claude`, ahead of the ambient PATH, set on
/// the one `rigger critique` command that should reach it. Its sessions stay open, and each seat's
/// n-th turn, counted over every session of that seat, replays a stream-json turn whose `result`
/// is `says[n]`: an init that reports the spawn's `rigger` server connected, then the result line,
/// the words JSON-encoded so their line breaks survive. Every turn of a seat past the last of
/// `says` says that one again; [`critique_stub_seat`] gives one seat words of its own. Only data
/// is written here, beside the stub's symlink in `<work>/bin`; the executable is the checked-in
/// fixture. Each call takes a fresh `work` directory.
pub fn write_critique_stub(work: &Path, says: &[&str]) -> String {
    write_critique_stub_reporting(work, says, "connected")
}

/// [`write_critique_stub`] whose replayed init reports the spawn's `rigger` server with
/// `rigger_server` as its status, so a test can stand in for a launch whose server did not
/// connect (any status but `connected`).
pub fn write_critique_stub_reporting(work: &Path, says: &[&str], rigger_server: &str) -> String {
    let path = stub_path(work, "claude", Some(CRITIQUE_STUB));
    write_critique_turns(work, ANY_SEAT, says, rigger_server);
    path
}

/// Give `seat` words of its own under the critique stub in `work` ([`write_critique_stub`]): its
/// n-th turn says `says[n]`, and each past the last that one again, whatever the other seats say.
pub fn critique_stub_seat(work: &Path, seat: &str, says: &[&str]) {
    write_critique_turns(work, seat, says, "connected");
}

/// Write the transcripts the critique stub in `work` replays for the turns of `seat`, the n-th
/// saying `says[n]` and each past the last that one again, its init reporting `rigger_server`.
fn write_critique_turns(work: &Path, seat: &str, says: &[&str], rigger_server: &str) {
    let session = "77777777-7777-4777-8777-777777777777";
    let init = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": session,
        "tools": ["Read", "Glob"],
        "mcp_servers": [{"name": "rigger", "status": rigger_server}],
        "model": "claude-opus-stub",
        "permissionMode": "default",
        "apiKeySource": "none",
    });
    let result = |words: &str| {
        serde_json::json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "num_turns": 1,
            "result": words,
            "session_id": session,
            "total_cost_usd": 0.0,
            "usage": {"input_tokens": 1, "output_tokens": 1},
            "permission_denials": [],
        })
    };
    let dir = work.join("bin").join(CRITIQUE_SAYS).join(seat);
    std::fs::create_dir_all(&dir).unwrap();
    let last = says.last().expect("the stub says something");
    let nth = says.iter().enumerate();
    let transcripts = nth.map(|(turn, words)| (format!("{turn}.jsonl"), words));
    for (transcript, words) in transcripts.chain([("last.jsonl".to_string(), last)]) {
        std::fs::write(dir.join(transcript), format!("{init}\n{}\n", result(words))).unwrap();
    }
}

/// When a session of the critique stub that ends by itself does so.
#[derive(Clone, Copy)]
pub enum StubEnds {
    /// Once its answer is on its output.
    Answered,
    /// As it answers: its process is gone a moment before its answer can be read.
    Answering,
}

/// Have every session of the critique stub in `work` end by itself after each turn, as a host that
/// keeps no session open leaves one, at the moment `ends` names.
pub fn end_critique_stub_after_each_turn(work: &Path, ends: StubEnds) {
    let mark = match ends {
        StubEnds::Answered => "",
        StubEnds::Answering => "answering",
    };
    std::fs::write(work.join("bin").join(CRITIQUE_ENDS_AFTER_A_TURN), mark).unwrap();
}

/// Have a session of `seat` under the critique stub in `work` die in mid turn, in failure and with
/// nothing said, at each of `turns` in order: the seat's turns counted from 0 over every session, a turn
/// a session died in being asked again under the same number, so one named twice running is lost twice.
pub fn critique_stub_dies(work: &Path, seat: &str, turns: &[usize]) {
    write_ending_turns(work, &format!("dies-{seat}"), turns);
}

/// Have the API refuse a session of `seat` under the critique stub in `work` at each of `turns`, counted as
/// [`critique_stub_dies`] counts them: it prints an `is_error` result of the class `rate_limit`, and exits in
/// failure, unless [`hold_critique_refusal`] holds it there.
pub fn critique_stub_refused(work: &Path, seat: &str, turns: &[usize]) {
    write_ending_turns(work, &format!("refused-{seat}"), turns);
}

/// Write the `turns` at which a session of the critique stub in `work` ends as its file `name` says.
fn write_ending_turns(work: &Path, name: &str, turns: &[usize]) {
    let lines: String = turns.iter().map(|turn| format!("{turn}\n")).collect();
    std::fs::write(work.join("bin").join(name), lines).unwrap();
}

/// Have the turn `turn` of `seat` under the critique stub in `work`, counted from 0 over every session of
/// the seat, leave the file `path` holding `holds` in its session's working directory.
pub fn critique_stub_leaves(work: &Path, seat: &str, turn: usize, path: &str, holds: &str) {
    let leaves = work.join("bin").join("leaves").join(seat);
    let left = leaves.join(turn.to_string()).join(path);
    std::fs::create_dir_all(left.parent().unwrap()).unwrap();
    std::fs::write(left, holds).unwrap();
}

/// Have the turn `turn` of `seat` under the critique stub in `work`, counted as [`critique_stub_leaves`]
/// counts it, run the shell `records` before it answers: as the spawn of a piece's meeting its session was
/// started as, with what `launch-args.sh` defines.
pub fn critique_stub_records(work: &Path, seat: &str, turn: usize, records: &str) {
    let of_the_seat = work.join("bin").join("records").join(seat);
    std::fs::create_dir_all(&of_the_seat).unwrap();
    std::fs::write(of_the_seat.join(turn.to_string()), records).unwrap();
}

/// How many sessions of the critique stub under `work` were started.
pub fn critique_stub_spawns(work: &Path) -> usize {
    std::fs::read_to_string(work.join("bin").join(CRITIQUE_SPAWNS))
        .map_or(0, |count| count.lines().count())
}

/// The spawn each session of the critique stub under `work` was started as, sorted.
pub fn critique_stub_sessions(work: &Path) -> Vec<String> {
    let launches = work.join("bin").join(CRITIQUE_LAUNCHES);
    let launches = super::fixtures::stand_in_launches(&launches);
    let mut spawns: Vec<String> = launches.into_iter().map(|launch| launch.spawn).collect();
    spawns.sort();
    spawns
}

/// The message the critique stub under `work` was given for the turn `turn` of `seat`, counted from
/// 0 over every session of the seat: the content of the stream-json user message.
pub fn critique_stub_given(work: &Path, seat: &str, turn: usize) -> String {
    let given = work.join("bin").join("given").join(seat);
    let line = std::fs::read_to_string(given.join(turn.to_string()))
        .unwrap_or_else(|e| panic!("{seat} was given a message for its turn {turn}: {e}"));
    let message: serde_json::Value = serde_json::from_str(&line).unwrap();
    message["message"]["content"].as_str().unwrap().to_string()
}

/// Which of the `known` words `said` holds, in the order it holds them.
pub fn words_in<'a>(said: &str, known: &[&'a str]) -> Vec<&'a str> {
    let held = known
        .iter()
        .filter_map(|words| Some((said.find(words)?, *words)));
    let mut held: Vec<(usize, &str)> = held.collect();
    held.sort_unstable();
    held.into_iter().map(|(_, words)| words).collect()
}

/// The critique stub's hold, which stops each turn before it replays while it stands, and the
/// record a session writes once it is held.
const CRITIQUE_HOLD: &str = "critique-hold";
const CRITIQUE_HELD: &str = "critique-held";

/// A hold on turns of the critique stub: a turn it stops leaves its session's pid as its mark and waits until
/// the hold is released.
pub struct StubHold {
    hold: PathBuf,
    held: PathBuf,
}

impl StubHold {
    /// Wait until a turn is held.
    pub fn await_held(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while self.pid().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "no critique turn was held"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The process the hold stops, once one is.
    pub fn pid(&self) -> Option<u32> {
        std::fs::read_to_string(&self.held)
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Release the hold: a turn it holds goes on, and no later one is stopped.
    pub fn release(&self) {
        std::fs::remove_file(&self.hold).unwrap();
    }
}

/// Hold the turns of the critique stub under `work`: those of `seat` alone, every other seat's
/// going on, or every seat's when `seat` is `None`.
pub fn hold_critique_turns(work: &Path, seat: Option<&str>) -> StubHold {
    let bin = work.join("bin");
    let (hold, held) = match seat {
        Some(seat) => (format!("hold-{seat}"), format!("held-{seat}")),
        None => (CRITIQUE_HOLD.to_string(), CRITIQUE_HELD.to_string()),
    };
    let hold = StubHold {
        hold: bin.join(hold),
        held: bin.join(held),
    };
    std::fs::write(&hold.hold, "").unwrap();
    hold
}

/// [`hold_critique_turns`] for the turn `turn` of `seat` alone, counted from 0 over every session of the
/// seat: the turns before it and after it go on.
pub fn hold_critique_turn(work: &Path, seat: &str, turn: usize) -> StubHold {
    let hold = hold_critique_turns(work, Some(seat));
    std::fs::write(&hold.hold, turn.to_string()).unwrap();
    hold
}

/// Hold a session of `seat` under the critique stub in `work` that the API refused ([`critique_stub_refused`])
/// past its error result, so that it does not exit by itself.
pub fn hold_critique_refusal(work: &Path, seat: &str) -> StubHold {
    hold_critique_turns(work, Some(&format!("refused-{seat}")))
}

/// Hold the critique stub under `work`, then on a thread run `act` once a turn is held and
/// release it: `act` runs while that turn is under way. Join the handle after the command ends.
pub fn hold_critique_stub(
    work: &Path,
    act: impl FnOnce() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    hold_then(hold_critique_turns(work, None), act)
}

/// [`hold_critique_stub`] for the turns of `seat` alone: every other seat's turns go on.
pub fn hold_critique_seat(
    work: &Path,
    seat: &str,
    act: impl FnOnce() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    hold_then(hold_critique_turns(work, Some(seat)), act)
}

/// On a thread, run `act` once a turn is held by `hold`, then release it.
fn hold_then(hold: StubHold, act: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        hold.await_held();
        act();
        hold.release();
    })
}

/// The words the shell a hook runs under reads out of the hook `command`: the argv the command
/// starts, whatever quoting spells it.
pub fn shell_words(command: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let recorded = dir.path().join("words");
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("printf '%s\\0' {command} > \"$0\""))
        .arg(&recorded)
        .output()
        .unwrap();
    assert!(out.status.success(), "the shell reads {command:?}: {out:?}");
    recorded_argv(&recorded)
}

/// The argv the command `hook` runs starts, whichever form the host reads it in: an exec-form
/// hook's `command` and then each of its `args`, which the host spawns with no shell; a shell-form
/// hook's [`shell_words`].
fn run_words(hook: &serde_json::Value) -> Vec<String> {
    let command = hook["command"].as_str().unwrap();
    match hook["args"].as_array() {
        Some(args) => std::iter::once(command)
            .chain(args.iter().map(|arg| arg.as_str().unwrap()))
            .map(str::to_string)
            .collect(),
        None => shell_words(command),
    }
}

/// Each hook `settings` carries under `event`, in order: its matcher and the words of its one
/// command ([`run_words`]).
pub fn hook_words(settings: &serde_json::Value, event: &str) -> Vec<(String, Vec<String>)> {
    settings["hooks"][event]
        .as_array()
        .unwrap_or_else(|| panic!("no {event} hooks in {settings}"))
        .iter()
        .map(|entry| {
            (
                entry["matcher"].as_str().unwrap().to_string(),
                run_words(&entry["hooks"][0]),
            )
        })
        .collect()
}

/// The session's grep guard as [`hook_words`] reads it: the tools it matches and the words of the
/// command it runs.
pub fn grep_guard_hook() -> (String, Vec<String>) {
    let words = ["rigger", "grep-guard"].map(str::to_string);
    ("Grep|Bash".to_string(), words.to_vec())
}

/// The inner hook running `argv` in exec form ([`exec_hook`]), given `timeout` seconds where one is
/// named.
fn timed_exec_hook(argv: &[String], timeout: Option<u32>) -> serde_json::Value {
    let mut hook = exec_hook(&argv.iter().map(String::as_str).collect::<Vec<_>>());
    if let Some(timeout) = timeout {
        hook["timeout"] = timeout.into();
    }
    hook
}

/// A launch's `settings` carry its per-spawn hooks, each in exec form ([`exec_hook`]), as is the
/// session's grep guard: under `PreToolUse` the write guard running
/// `bin` with `roots` in order, then, for every tool, the hook telling the agent at work what the
/// operator records, with its timeout, then the session's grep guard exactly when `grep_guard` (the
/// workflow's `defaults.grep_guard`) declares it; under `StopFailure` one entry per category
/// running `bin` for `spawn`, in category order; and under `Stop` the one `hook stop` asking of
/// the tree at the `dir` of `stop` for `spawn` by the duty words `stop` names after it
/// (`--branch <branch>` or `--own-commits <output>`), with its timeout, exactly when the conductor
/// takes something from the launch's tree (`stop` names one), and no `Stop` entry otherwise.
pub fn assert_carries_spawn_hooks(
    settings: &serde_json::Value,
    bin: &str,
    spawn: &str,
    roots: &[String],
    grep_guard: bool,
    stop: Option<(&str, &[&str])>,
) {
    let words = |text: &[&str]| -> Vec<String> { text.iter().map(|w| w.to_string()).collect() };
    let mut guard = words(&[bin, "guard-write"]);
    for root in roots {
        guard.extend(words(&["--root", root]));
    }
    let mut pre_tool_use = vec![
        ("Edit|MultiEdit|Write|NotebookEdit".to_string(), guard),
        (String::new(), words(&[bin, "hook", "tell"])),
    ];
    if grep_guard {
        pre_tool_use.push(grep_guard_hook());
    }
    assert_eq!(
        hook_words(settings, "PreToolUse"),
        pre_tool_use,
        "the write guard, the telling, then the session's grep guard when declared \
         ({grep_guard}): {settings}"
    );
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["hooks"][0],
        timed_exec_hook(&pre_tool_use[0].1, None),
        "the write guard in exec form: {settings}"
    );
    assert_eq!(
        settings["hooks"]["PreToolUse"][1]["hooks"][0],
        timed_exec_hook(&pre_tool_use[1].1, Some(60)),
        "the telling in exec form, with its timeout: {settings}"
    );
    if grep_guard {
        assert_eq!(
            settings["hooks"]["PreToolUse"][2]["hooks"][0],
            exec_hook(&["rigger", "grep-guard"]),
            "the session's grep guard in exec form: {settings}"
        );
    }
    let stop_failures: Vec<(String, Vec<String>)> = rigger::conductor::AgentFailure::CATEGORIES
        .iter()
        .map(|category| {
            let class = category.as_str();
            let command = [
                bin,
                "hook",
                "stop-failure",
                "--spawn",
                spawn,
                "--class",
                class,
            ];
            (class.to_string(), words(&command))
        })
        .collect();
    assert_eq!(
        hook_words(settings, "StopFailure"),
        stop_failures,
        "one entry per category: {settings}"
    );
    let inner: Vec<&serde_json::Value> = settings["hooks"]["StopFailure"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| &entry["hooks"][0])
        .collect();
    let exec: Vec<serde_json::Value> = stop_failures
        .iter()
        .map(|(_, argv)| timed_exec_hook(argv, None))
        .collect();
    assert_eq!(
        inner,
        exec.iter().collect::<Vec<_>>(),
        "each stop-failure hook in exec form: {settings}"
    );
    match stop {
        Some((dir, duty)) => {
            let mut command = words(&[bin, "hook", "stop", "--spawn", spawn, "--dir", dir]);
            command.extend(words(duty));
            let exec = timed_exec_hook(&command, Some(rigger::hooks::STOP_HOOK_TIMEOUT_SECS));
            assert_eq!(
                hook_words(settings, "Stop"),
                [(String::new(), command)],
                "{spawn}: the stop check on its tree: {settings}"
            );
            assert_eq!(
                settings["hooks"]["Stop"][0]["hooks"][0], exec,
                "{spawn}: the stop check in exec form, with its timeout: {settings}"
            );
        }
        None => assert!(
            settings["hooks"]["Stop"].is_null(),
            "{spawn}: a launch whose tree the conductor takes nothing from has no stop check: \
             {settings}"
        ),
    }
}

/// The rigger tools the embedded helpers declare, once each in helper then declaration order,
/// comma-joined as a launch's pre-approval lists them.
pub const EMBEDDED_HELPER_TOOLS: &str =
    "mcp__rigger__rigger_graph,mcp__rigger__rigger_ground,mcp__rigger__rigger_peers";

/// The record, progress, scratch and message tools a `rigger run` launch's bound server serves,
/// comma-joined as the launch's pre-approval closes on them.
pub const BOUND_TOOLS: &str =
    "mcp__rigger__rigger_emit,mcp__rigger__rigger_progress,mcp__rigger__rigger_scratch,\
     mcp__rigger__rigger_say,mcp__rigger__rigger_messages";

/// What a headless launch's pre-approval closes on for `spawn` of `run`: [`BOUND_TOOLS`], then the
/// one path rule for the spawn's own scratch under `scratch`, a root reached through no link.
pub fn bound_grant(scratch: &Path, run: &str, spawn: &str) -> String {
    let own = rigger::driver::replay::spawn_scratch_path(scratch.to_str().unwrap(), run, spawn);
    format!("{BOUND_TOOLS},{}", scratch_rule(&own.unwrap()))
}

/// The path rule that lets a session's file tools write under the absolute folder `own`.
pub fn scratch_rule(own: &Path) -> String {
    format!("Edit(/{}/**)", own.display())
}

/// The `--agents` value a launch carries over a checkout whose `.claude/agents/` holds exactly
/// `copies`, each one of the [`super::fixtures::OPERATOR_HELPER_COPIES`]: a copied helper is
/// defined by its [`super::fixtures::operator_helpers_agents_json`] entry, every other one by its
/// embedded text, this repository's own committed `.claude/agents/` helper.
pub fn handed_helpers_agents_json(copies: &[super::fixtures::HelperFile]) -> serde_json::Value {
    let operator = super::fixtures::operator_helpers_agents_json();
    let mut agents = serde_json::Map::new();
    for (file, embedded) in rigger::hooks::HELPER_AGENTS {
        let name = file.trim_end_matches(".md");
        let def = if copies.iter().any(|(copied, _)| copied == file) {
            operator[name].clone()
        } else {
            let copy = rigger_domain::agent::HelperCopy {
                name: file.to_string(),
                text: embedded.to_string(),
                present: false,
            };
            rigger::hooks::helper_agents_json(&[copy]).unwrap()[name].clone()
        };
        agents.insert(name.to_string(), def);
    }
    serde_json::Value::Object(agents)
}

/// The value `argv` carries right after `flag`.
pub fn flag_value<'a>(argv: &'a [String], flag: &str) -> &'a str {
    let at = argv
        .iter()
        .position(|a| a == flag)
        .unwrap_or_else(|| panic!("the argv carries {flag}: {argv:?}"));
    &argv[at + 1]
}

/// The helpers a launch's `argv` defines in its `--agents` and the tools its `--allowed-tools`
/// pre-approves.
pub fn handed_helpers(argv: &[String]) -> (serde_json::Value, String) {
    let agents = serde_json::from_str(flag_value(argv, "--agents")).expect("the helpers are JSON");
    (agents, flag_value(argv, "--allowed-tools").to_string())
}

/// Each launch the stand-in recorded under `launches`, in spawn order: its spawn and the
/// [`handed_helpers`] its argv carries.
pub fn launch_helpers(launches: &Path) -> Vec<(String, serde_json::Value, String)> {
    super::fixtures::stand_in_launches(launches)
        .into_iter()
        .map(|launch| {
            let (agents, tools) = handed_helpers(&launch.argv);
            (launch.spawn, agents, tools)
        })
        .collect()
}

/// The task the critique stub under `work` was handed on its first spawn: the `content` of the
/// host's first stream-json user message. A later spawn's task is its `SpawnRequested` `prompt`
/// on the critique stream.
pub fn critique_stub_task(work: &Path) -> String {
    recorded_task(&work.join("bin").join(CRITIQUE_TASK))
}

/// What the critique stub under `work` recorded of its first start under `record`
/// ([`CRITIQUE_CONN`] or [`CRITIQUE_SYSTEM_PROMPT`]).
pub fn critique_stub_record(work: &Path, record: &str) -> String {
    std::fs::read_to_string(work.join("bin").join(record)).unwrap()
}

/// The argv the critique stub under `work` was started with on its first spawn.
pub fn critique_stub_argv(work: &Path) -> Vec<String> {
    recorded_argv(&work.join("bin").join(CRITIQUE_ARGV))
}

/// Each launch of the critique stub under `work`, in spawn order: its spawn and the
/// [`handed_helpers`] its argv carries ([`launch_helpers`]).
pub fn critique_stub_launch_helpers(work: &Path) -> Vec<(String, serde_json::Value, String)> {
    launch_helpers(&work.join("bin").join(CRITIQUE_LAUNCHES))
}

/// The directory whose tree the critique stub under `work` copies into its working directory on
/// its first spawn, so a file a test writes under it lands in the checkout as the first turn runs.
pub fn critique_stub_writes(work: &Path) -> PathBuf {
    work.join("bin").join(CRITIQUE_WRITES)
}

/// Whether the TOML table `[header]` in `manifest` declares `key` (as `key = ..`, `key=..` or a
/// dotted `key.sub = ..`).
pub fn table_declares_key(manifest: &str, header: &str, key: &str) -> bool {
    table_lines(manifest, header).iter().any(|line| {
        let t = line.trim();
        t == key
            || t.starts_with(&format!("{key} "))
            || t.starts_with(&format!("{key}="))
            || t.starts_with(&format!("{key}."))
    })
}

/// Every production `.rs` file under `root`'s `src/` and each `crates/*/src/`, as
/// `(repo-relative path, text)`, [`without_test_files`].
pub fn production_sources(root: &Path) -> Vec<(String, String)> {
    without_test_files(with_text(
        root,
        rs_files_under(root, &["src", "crates"])
            .into_iter()
            .filter(|rel| rel.starts_with("src/") || rel.split('/').nth(2) == Some("src")),
    ))
}

/// `sources` without their test-only files ([`super::fixtures::test_only_files`]): a file its
/// parent declares as `#[cfg(test)] mod <name>;` is test code, as an inline test module is.
pub fn without_test_files(sources: Vec<(String, String)>) -> Vec<(String, String)> {
    let test_only = super::fixtures::test_only_files(&sources);
    sources
        .into_iter()
        .filter(|(rel, _)| !test_only.contains(rel))
        .collect()
}

/// Every `.rs` file strictly under each of `root`'s `dirs` ([`rs_files_under`]), as
/// `(repo-relative path, text)`.
pub fn rs_sources_under(root: &Path, dirs: &[&str]) -> Vec<(String, String)> {
    with_text(root, rs_files_under(root, dirs))
}

/// Each repo-relative path in `rels` with the text of its file under `root`. A file that cannot
/// be read as text fails the caller, naming it: an audit never vouches for a source it could not
/// read.
fn with_text(root: &Path, rels: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
    rels.into_iter()
        .map(|rel| {
            let text = super::fixtures::read_text(&root.join(&rel));
            (rel, text)
        })
        .collect()
}

/// Every `.rs` file strictly under each of `root`'s `dirs`, in `dirs` order and sorted within
/// each, as a repo-relative `/`-separated path ([`files_under`]).
pub fn rs_files_under(root: &Path, dirs: &[&str]) -> Vec<String> {
    files_under(root, dirs)
        .into_iter()
        .filter(|rel| Path::new(rel).extension().is_some_and(|ext| ext == "rs"))
        .collect()
}

/// Every file strictly under each of `root`'s `dirs`, of any extension, in `dirs` order and
/// sorted within each, as a repo-relative `/`-separated path.
pub fn files_under(root: &Path, dirs: &[&str]) -> Vec<String> {
    let mut files = Vec::new();
    for dir in dirs {
        collect_files(&root.join(dir), &mut files);
    }
    files
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect()
}

/// Every `.rs` file strictly under `dir`, recursively, appended to `out` in sorted (deterministic)
/// order regardless of readdir order; an unreadable `dir` contributes nothing.
pub fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    collect_files_with_extension(dir, "rs", out);
}

/// Every file with extension `ext` strictly under `dir`, recursively, appended to `out` in
/// sorted (deterministic) order regardless of readdir order; an unreadable `dir` contributes
/// nothing.
pub fn collect_files_with_extension(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let mut files = Vec::new();
    collect_files(dir, &mut files);
    out.extend(
        files
            .into_iter()
            .filter(|path| path.extension().and_then(|e| e.to_str()) == Some(ext)),
    );
}

/// Every file strictly under `dir`, of any extension, recursively, appended to `out` in sorted
/// (deterministic) order regardless of readdir order; an unreadable `dir` contributes nothing.
pub fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Call `visit` with the path and text of every `.rs` file under `dir`, recursively.
pub fn for_each_rs_file(dir: &Path, visit: &mut dyn FnMut(&Path, &str)) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => panic!("cannot read dir {}: {e}", dir.display()),
    };
    for entry in entries {
        let path = entry.expect("dir entry must be readable").path();
        if path.is_dir() {
            for_each_rs_file(&path, visit);
        } else if path.extension().is_some_and(|x| x == "rs") {
            let text = super::fixtures::read_text(&path);
            visit(&path, &text);
        }
    }
}

/// The production source of the CLI composition root (`src/main.rs` and its `src/cli/` command
/// modules), each file with its trailing `#[cfg(test)] mod tests { ... }` unit-test module
/// stripped: a rule that governs SHIPPING code
/// must not count the test code that legitimately opens throwaway stores and projections
/// directly. Falls back to the whole source when the marker is absent, so a future reshaping
/// never makes a scan pass by silently scanning nothing.
pub fn production_main_rs() -> String {
    [
        "src/main.rs",
        "src/cli/mod.rs",
        "src/cli/dashboard.rs",
        "src/cli/eval.rs",
        "src/cli/graph.rs",
        "src/cli/guard.rs",
        "src/cli/hygiene.rs",
        "src/cli/observe.rs",
        "src/cli/onto.rs",
        "src/cli/run.rs",
        "src/cli/setup.rs",
        "src/cli/validate.rs",
    ]
    .iter()
    .map(|rel| production_part(&repo_text(rel)).to_string())
    .collect::<Vec<_>>()
    .join("\n")
}

/// `src` up to its trailing `#[cfg(test)]\nmod tests {` unit-test module (this tree keeps the
/// module last in every file), or the whole of `src` when it has none.
pub fn production_part(src: &str) -> &str {
    src.find("#[cfg(test)]\nmod tests {")
        .map_or(src, |cut| &src[..cut])
}
