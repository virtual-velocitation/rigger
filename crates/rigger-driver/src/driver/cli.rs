//! The blocking AgentDriver `rigger canary` probes with: spawn agents by shelling out to the
//! `claude` CLI, so Rigger depends on no particular editor or runtime. A subprocess agent cannot
//! call the in-process emit callback WHILE it runs (it has no live MCP channel),
//! so this driver bridges emission AFTER the run: it parses the agent's stdout for
//! the emit-protocol lines (DecisionMade / ReviewFinding / UnitProposed JSON, the
//! same shape the EMIT_PROTOCOL / review_protocol have the agent pass to `rigger_emit`) and
//! replays each through `emit`. So the cli path also records decisions, extends the
//! living DAG (UnitProposed), and feeds the side-car - post-hoc, not live mid-run.

use std::io::Write;
use std::process::{Output, Stdio};

use serde_json::Value;

use crate::agent::{AgentDriver, AgentResult, Error, SpawnOpts, TYPE_UNIT_PROPOSED};
use crate::claude_auth::SessionHost;
use crate::config::AgentDef;
use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_REVIEW_FINDING};
use crate::driver::replay::{blocking_spawn_scratch_dir, reclaim_finished_spawn_scratch};
use crate::driver::{
    allowed_tools_args, bin_or_path_default, effort_args, harness_env, model_args, progress_framed,
    spawn_config_args, system_prompt_file, LaunchSession, SystemPromptFile, MISSING_SESSION,
};
use crate::prompt_surface::CLI_PROGRESS_VERB;
use rigger_domain::prompt_surface::fill;

/// Driver spawns agents via the `claude` CLI.
pub struct Driver {
    /// The session host this driver starts every session from ([`SessionHost`]).
    pub host: SessionHost,
    /// The `rigger` binary each spawn runs as its MCP server (`<rigger_bin> mcp`). Empty
    /// resolves to `"rigger"` on `$PATH`, the same rule the headless host's own
    /// `rigger_bin` follows.
    pub rigger_bin: String,
    /// How each agent's process tree is held ([`crate::child_tree::Containment`]): the agent is
    /// spawned through [`crate::child_tree::TreeCommand`] contained so. Its composition root hands
    /// the containment the running binary gives; the default chooses none and watches.
    pub containment: crate::child_tree::Containment,
}

impl Default for Driver {
    fn default() -> Self {
        Driver {
            host: SessionHost::default(),
            rigger_bin: "rigger".to_string(),
            containment: crate::child_tree::Containment::Watch(crate::child_tree::Why::NotChosen),
        }
    }
}

impl Driver {
    /// Launch `agent` on the task `framed` and wait for it to exit, returning its captured
    /// output whatever its exit status. Its exit finishes its process tree for the spawn
    /// ([`crate::child_tree::ReapedChild::wait_with_output`]): what it left running is ended once a
    /// hook still writing the spawn's record has finished, and the end's lines are said on stderr.
    ///
    /// Neither prompt travels as an argv string, because Linux caps one argument at
    /// `MAX_ARG_STRLEN` (131072 bytes) and a plan-critique task or a full persona crosses it:
    /// the persona goes through the file `--system-prompt-file` names
    /// ([`system_prompt_file`], in the spawn's scratch, held until the agent exits) and the
    /// task through the child's stdin (`-p` with no positional prompt reads it there). The
    /// task is written on its own thread, which owns the stdin handle and drops it once
    /// written, closing the child's input, so a child that fills its stdout pipe before it
    /// has drained stdin never deadlocks against this host. A child that exits without
    /// reading all of it breaks the pipe: the child's fault, reported through its exit
    /// status, never a host failure.
    ///
    /// The launch runs as `session` ([`LaunchSession`]): it continues the session it resumes,
    /// sending only `framed` (the resume task), or starts a fresh one under the minted id.
    fn run_to_exit(
        &self,
        agent: &AgentDef,
        framed: String,
        opts: &SpawnOpts,
        session: &LaunchSession,
    ) -> Result<Output, Error> {
        let persona = system_prompt_file(&opts.system_prompt, blocking_spawn_scratch_dir(opts))?;
        let spawn_error = |e| Error(format!("cli driver: spawn agent {:?}: {e}", agent.id));
        let mut tree = self
            .host
            .tree_in(opts.working_dir(), &self.containment)
            .map_err(spawn_error)?;
        let cmd = tree.command_mut();
        cmd.args(build_args(
            agent,
            &persona,
            opts,
            session,
            bin_or_path_default(&self.rigger_bin, "rigger"),
        )?);
        // The harness environment every headless worker gets ([`harness_env`]), applied
        // first so the build environment below overrides it under the same key.
        for (k, v) in harness_env(&opts.id) {
            cmd.env(k, v);
        }
        // The ONE build-environment authority's second injection site: every variable the
        // workflow's `build.env` exports at this spawn's site (empty when it declares none,
        // applying nothing), so this agent's OWN `cargo test`/`cargo build` invocations see
        // what a gate build sees.
        for (k, v) in &opts.env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::piped());
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
        let mut child = tree.spawn().map_err(spawn_error)?;
        let writer = child.take_stdin().map(|mut stdin| {
            std::thread::spawn(move || {
                let _ = stdin.write_all(framed.as_bytes());
            })
        });
        // This host installs no hook and binds no tool server to its spawn, so the end waits for
        // no writer.
        let waited = child.wait_with_output();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        let (out, report) =
            waited.map_err(|e| Error(format!("cli driver: wait for agent {:?}: {e}", agent.id)))?;
        // This host keeps no progress record, so what the end of the session was sent to or left
        // is said on this process's error output, the log of the run that spawned it.
        for line in report.lines("cli driver") {
            rigger_process::whole_line::say(format_args!("{line}"));
        }
        Ok(out)
    }

    /// Launch `agent` as the session `opts` asks for and return the exited process with the
    /// session it ran as. A RESUME sends only what [`LaunchSession::task`] sends one; when Claude
    /// Code refuses it because the session's transcript is gone ([`MISSING_SESSION`] on stderr,
    /// before any turn ran), the spawn falls back to a fresh session with the full `prompt` -
    /// the path every spawn took before sessions were continued - and the returned session
    /// says so ([`LaunchSession::resumed`] false).
    fn launch(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
    ) -> Result<(Output, LaunchSession), Error> {
        let session = LaunchSession::of(opts);
        let out = self.run_to_exit(
            agent,
            framed(&session.task(prompt, opts), opts),
            opts,
            &session,
        )?;
        if !(session.resumed() && session_missing(&out)) {
            return Ok((out, session));
        }
        let fresh = LaunchSession::fresh();
        let out = self.run_to_exit(agent, framed(prompt, opts), opts, &fresh)?;
        Ok((out, fresh))
    }
}

/// Whether a launch exited because the session it was told to resume does not exist: a
/// non-zero exit whose stderr carries [`MISSING_SESSION`].
fn session_missing(out: &Output) -> bool {
    !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(MISSING_SESSION)
}

/// `task` framed with the progress verb ([`progress_framed`]), the `rigger progress` command run
/// through Bash since this host's spawn runs no bound server. (This synchronous, non-parking path has no
/// parked frontier entry, so the current consolidator does not surface it - the emit is recorded
/// and future-proof.)
fn framed(task: &str, opts: &SpawnOpts) -> String {
    progress_framed(task, &fill(CLI_PROGRESS_VERB, &[("id", &opts.id)]))
}

impl AgentDriver for Driver {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let launched = self.launch(agent, prompt, opts);
        // The spawn's terminus: its process exited (or never started), whatever its outcome,
        // and this host hands the result straight back in-process, never through `rigger
        // result` (which reclaims the scratch of a spawn it records) - so reclaim the spawn's
        // own scratch here, before anything below can return early.
        reclaim_finished_spawn_scratch(opts);
        let (out, session) = launched?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        // Bridge emission: a subprocess agent has no live MCP channel, so its
        // decisions/findings reach this driver only as lines it prints to stdout, in the
        // shape the EMIT_PROTOCOL / review_protocol give `rigger_emit`. Replay each
        // through `emit` so the cli path also records
        // decisions, extends the living DAG (UnitProposed), and feeds the side-car.
        // Done BEFORE the exit-status
        // check so a partially-failed run still records what the agent decided.
        bridge_emits(&stdout, emit)?;
        // A blocking subprocess driver does not learn the resolved model id (spec 05 line
        // 52; the headless host reads it off the session's stream), so it leaves it empty and
        // the metadata is then omitted. The session it ran as rides back for the conductor to
        // record, so a later attempt can continue it.
        let result = AgentResult {
            output: stdout,
            resolved_model: String::new(),
            resumed_from: session.resumed_from(),
            session_id: session.id,
        };
        if !out.status.success() {
            return Err(Error(format!(
                "cli driver: agent {:?} exited unsuccessfully ({})",
                agent.id, out.status
            )));
        }
        Ok(result)
    }
}

/// The emit-protocol event types the cli driver bridges from agent stdout. Only
/// these self-describing types are replayed; any other JSON line (the agent's
/// final result JSON, a verdict line, ad-hoc logging) is ignored.
fn is_emit_type(type_: &str) -> bool {
    matches!(
        type_,
        TYPE_DECISION_MADE | TYPE_REVIEW_FINDING | TYPE_UNIT_PROPOSED
    )
}

/// Parse an agent's stdout for emit-protocol lines and replay each through `emit`.
///
/// An emit line is a single-line JSON object carrying its own `type` (one of
/// `DecisionMade` / `ReviewFinding` / `UnitProposed`) and a `data` object - the
/// same `{type, data}` shape the rigger_emit MCP tool takes, so the cli path and
/// the MCP tool record byte-identical events. Lines that are not JSON, not
/// objects, or not one of the emit types are skipped (an agent prints plenty of
/// other text). A flat object from an agent printing the fields beside `type`, with
/// no `data` wrapper, is tolerated: the object minus `type` becomes the data.
///
/// The first `emit` error is propagated (the event store is down, the emit guard refused the
/// record, etc.); it is not swallowed, since a lost decision silently corrupts the cross-agent
/// memory.
fn bridge_emits(
    stdout: &str,
    emit: &dyn Fn(&str, Value) -> Result<(), Error>,
) -> Result<(), Error> {
    for line in stdout.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(type_) = obj.get("type").and_then(Value::as_str) else {
            continue;
        };
        if !is_emit_type(type_) {
            continue;
        }
        // Prefer an explicit `data` object (the rigger_emit shape). Absent it, treat
        // the rest of the object (everything but `type`) as the data, so a flat object
        // from an agent printing the fields beside `type` still records.
        let data = match obj.get("data") {
            Some(d) => d.clone(),
            None => {
                let mut rest = obj.clone();
                rest.remove("type");
                Value::Object(rest)
            }
        };
        emit(type_, data)?;
    }
    Ok(())
}

/// Build the `claude` headless invocation: `-p` with NO positional prompt, so the session
/// reads the grounded task from its stdin, the `session` it runs as (`--session-id` for a
/// fresh one, `--resume` to continue a recorded one; see [`LaunchSession`]), and the agent's
/// PERSONA (its role) as the SYSTEM
/// prompt through the file `persona` holds (`--system-prompt-file`), with the model, effort and
/// allowed tools the agent declares. Neither prompt is ever an argv string: Linux caps one
/// argument at `MAX_ARG_STRLEN` (131072 bytes), which a plan-critique task or a full persona
/// crosses. The host writes the persona file from `opts.system_prompt` - the conductor's
/// single persona source (`SpawnOpts::system_prompt`, set from `AgentDef::prompt`) - NOT from
/// `agent.prompt`, so the cli and headless hosts thread the SAME persona and cannot diverge.
/// An empty persona omits the flag (the agent runs with the default system prompt).
/// `opts.attempt` selects the cascade rung ([`AgentDef::model_for_attempt`], spec 10 unit 4): a `model_ladder`
/// agent runs on the rung it escalated to for this remediation attempt.
///
/// The spawn configuration follows (see [`spawn_config_args`]: permissions, then the
/// operator's read-only `<rigger_bin> mcp` server, the session settings and the helpers
/// `opts.host` carries). This host keeps the operator's server rather than a spawn-bound one
/// because its emits travel on stdout ([`bridge_emits`]), not through the server. Unlike the
/// headless host it passes no `--fallback-model`: it serves only the canary and does not read
/// the stream, so a fall here would score a tier at a model nobody recorded. Fails when
/// `opts.settings_json` is not a JSON object the session settings can merge into, or a helper
/// `opts.host` carries does not parse.
pub fn build_args(
    agent: &AgentDef,
    persona: &SystemPromptFile,
    opts: &SpawnOpts,
    session: &LaunchSession,
    rigger_bin: &str,
) -> Result<Vec<String>, Error> {
    let mut args = vec!["-p".to_string()];
    args.extend(session.args());
    args.extend(persona.args());
    args.extend(model_args(&agent.model_for_attempt(opts.attempt)));
    args.extend(effort_args(&agent.effort));
    args.extend(allowed_tools_args(agent, &opts.host, &[])?);
    args.extend(spawn_config_args(
        agent,
        rigger_bin,
        &["mcp"],
        &opts.settings_json,
        &opts.host,
    )?);
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{operator_helpers_agents_json, test_spawn_host};

    /// This host's frame closes the task with its progress verb and that verb's arguments only:
    /// the Bash command naming the spawn, since its spawn runs no bound server. When to report
    /// is the communication built-in's.
    #[test]
    fn framed_closes_the_task_with_the_bash_progress_line() {
        let opts = SpawnOpts {
            id: "u/implementer#0".to_string(),
            ..SpawnOpts::new(test_spawn_host())
        };
        assert_eq!(
            framed("the task", &opts),
            format!("the task{}", cli_progress_frame("u/implementer#0"))
        );
    }

    /// This host's `framed` over the placeholder fixture is the progress frame's groups with
    /// `CLI_PROGRESS_VERB` filled into their `{report}` slot.
    #[test]
    fn framed_is_the_progress_groups_with_the_bash_verb_in_their_report_slot() {
        use crate::driver::tests::framed_groups;
        use crate::prompt_surface::prompt_groups;
        use crate::prompt_surface_fixtures::{assert_renders, GroupPicks};
        let opts = SpawnOpts {
            id: "{id}".to_string(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let verb = GroupPicks::new(prompt_groups())
            .rendered("driver::cli::framed", &["CLI_PROGRESS_VERB"]);
        assert_renders(
            "the cli host's frame",
            &framed("{task}", &opts),
            &framed_groups(&verb),
        );
    }
    use crate::test_support::cli_progress_frame;
    #[cfg(unix)]
    use crate::test_support::{captured, PROMPT_CAPTURE_DIR};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Mutex;

    /// The (type, data) pairs `emit` was called with, captured by the test recorder.
    type Recorded = Rc<RefCell<Vec<(String, Value)>>>;

    /// A test emit sink: records every (type, data) pair `emit` was called with.
    fn recorder() -> (impl Fn(&str, Value) -> Result<(), Error>, Recorded) {
        let calls: Recorded = Rc::new(RefCell::new(Vec::new()));
        let sink = calls.clone();
        let emit = move |t: &str, v: Value| {
            sink.borrow_mut().push((t.to_string(), v));
            Ok(())
        };
        (emit, calls)
    }

    #[test]
    fn bridge_emits_replays_each_emit_protocol_line() {
        // A fake agent stdout with a DecisionMade and a UnitProposed line (plus
        // chatter and the agent's final result JSON, which must NOT be emitted).
        let stdout = "\
thinking out loud, not json\n\
{\"type\":\"DecisionMade\",\"data\":{\"id\":\"d1\",\"summary\":\"split the pipeline\",\"governs\":[\"a.rs\"]}}\n\
{\"some\":\"unrelated json object\"}\n\
{\"type\":\"UnitProposed\",\"data\":{\"id\":\"u1\",\"agent\":\"implementer\",\"coverage\":\"c1\"}}\n\
{\"id\":\"final\",\"pass\":true,\"evidence\":\"done\"}\n";

        let (emit, calls) = recorder();
        bridge_emits(stdout, &emit).unwrap();

        let calls = calls.borrow();
        assert_eq!(
            calls.len(),
            2,
            "exactly the two emit-protocol lines are bridged: {calls:?}"
        );

        let (t0, d0) = &calls[0];
        assert_eq!(t0, TYPE_DECISION_MADE);
        assert_eq!(d0["id"], "d1");
        assert_eq!(d0["summary"], "split the pipeline");
        assert_eq!(d0["governs"][0], "a.rs");

        let (t1, d1) = &calls[1];
        assert_eq!(t1, TYPE_UNIT_PROPOSED);
        assert_eq!(d1["id"], "u1");
        assert_eq!(d1["agent"], "implementer");
        assert_eq!(d1["coverage"], "c1");
    }

    #[test]
    fn bridge_emits_bridges_a_review_finding_and_tolerates_a_flat_object() {
        // A ReviewFinding with an explicit data wrapper, and a flat DecisionMade
        // (an agent printing the fields beside `type`) - the flat form's non-type
        // fields become the data.
        let stdout = "\
{\"type\":\"ReviewFinding\",\"data\":{\"id\":\"f1\",\"summary\":\"skips the buffer\",\"about\":[\"combat.rs\"]}}\n\
{\"type\":\"DecisionMade\",\"id\":\"d2\",\"summary\":\"flat form\",\"governs\":[\"b.rs\"]}\n";

        let (emit, calls) = recorder();
        bridge_emits(stdout, &emit).unwrap();

        let calls = calls.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, TYPE_REVIEW_FINDING);
        assert_eq!(calls[0].1["id"], "f1");
        assert_eq!(calls[0].1["about"][0], "combat.rs");
        // The flat object's data is everything but `type`.
        assert_eq!(calls[1].0, TYPE_DECISION_MADE);
        assert_eq!(calls[1].1["id"], "d2");
        assert_eq!(calls[1].1["summary"], "flat form");
        assert!(
            calls[1].1.get("type").is_none(),
            "the type field is not duplicated into the data"
        );
    }

    #[test]
    fn bridge_emits_propagates_the_first_emit_error() {
        // A failing emit (e.g. the event store is down) must not be swallowed: a lost
        // decision silently corrupts the cross-agent memory.
        let stdout = "{\"type\":\"DecisionMade\",\"data\":{\"id\":\"d1\"}}\n";
        let emit = |_: &str, _: Value| Err(Error("store down".into()));
        let err = bridge_emits(stdout, &emit).unwrap_err();
        assert_eq!(err.0, "store down");
    }

    #[cfg(unix)]
    #[test]
    fn spawn_shells_out_and_bridges_the_agents_emits() {
        // End-to-end through the real spawn path: a tiny executable shell script
        // acts as the "agent" binary. It ignores its args, reads its stdin (the task) only for
        // the handover contract an author's task carries, and prints two emit-protocol lines
        // plus chatter. The driver
        // must shell out, capture stdout, and bridge BOTH emits through the
        // callback - proving the cli path records decisions and extends the DAG.
        //
        // The agent binary is a checked-in executable fixture (never written at
        // test time), so no concurrent test's fork+exec can inherit a write fd to
        // it - which is what used to cause an intermittent ETXTBSY here under
        // parallel test execution.
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/fake-agent.sh")
            .to_string_lossy()
            .into_owned();

        let driver = Driver {
            host: bin.into(),
            ..Driver::default()
        };
        let calls = Mutex::new(Vec::new());
        let emit = |t: &str, v: Value| {
            calls.lock().unwrap().push((t.to_string(), v));
            Ok(())
        };
        let result = driver
            .spawn(
                &AgentDef {
                    id: "echoer".into(),
                    ..Default::default()
                },
                "the task",
                &SpawnOpts {
                    system_prompt: String::new(),
                    dir: String::new(),
                    isolation: false,
                    parallel: false,
                    blast_radius: Vec::new(),
                    ..SpawnOpts::new(test_spawn_host())
                },
                &emit,
            )
            .unwrap();

        // The full stdout is returned as the agent result.
        assert!(result.output.contains("from a real subprocess"));
        // Both emit-protocol lines were bridged; the chatter and the final result
        // JSON were not.
        let calls = calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            2,
            "the subprocess agent's two emits were bridged: {calls:?}"
        );
        assert_eq!(calls[0].0, TYPE_DECISION_MADE);
        assert_eq!(calls[0].1["id"], "sd1");
        assert_eq!(calls[1].0, TYPE_UNIT_PROPOSED);
        assert_eq!(calls[1].1["id"], "su1");
    }

    #[cfg(unix)]
    #[test]
    fn spawn_applies_opts_env_to_the_subprocess() {
        // The ONE build-environment authority's second injection site (spec 125): the
        // conductor resolves the workflow's declared build environment into
        // `SpawnOpts.env`, and this driver must apply EVERY pair to the spawned agent
        // process - the same as `gate::ExecRunner::run` does for a gate build - so an
        // agent's own `cargo test` invocation builds under the same settings. A fixture
        // "agent" echoes what it actually sees; an empty `env` (nothing declared) must not
        // inject anything either.
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/env-echo-agent.sh")
            .to_string_lossy()
            .into_owned();
        let driver = Driver {
            host: bin.into(),
            ..Driver::default()
        };
        let emit = |_: &str, _: Value| Ok(());

        let with = driver
            .spawn(
                &AgentDef {
                    id: "e".into(),
                    ..Default::default()
                },
                "task",
                &SpawnOpts {
                    env: vec![
                        ("RUSTC_WRAPPER".to_string(), "sccache".to_string()),
                        ("SCCACHE_DIR".to_string(), "/shared/build-cache".to_string()),
                        ("CARGO_INCREMENTAL".to_string(), "0".to_string()),
                    ],
                    ..SpawnOpts::new(test_spawn_host())
                },
                &emit,
            )
            .unwrap();
        assert!(
            with.output.contains("RUSTC_WRAPPER=sccache"),
            "output: {:?}",
            with.output
        );
        assert!(with.output.contains("SCCACHE_DIR=/shared/build-cache"));
        assert!(with.output.contains("CARGO_INCREMENTAL=0"));

        let without = driver
            .spawn(
                &AgentDef {
                    id: "e".into(),
                    ..Default::default()
                },
                "task",
                &SpawnOpts::new(test_spawn_host()),
                &emit,
            )
            .unwrap();
        assert!(
            without.output.contains("RUSTC_WRAPPER=\n"),
            "an empty SpawnOpts.env must inject nothing: {:?}",
            without.output
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(claude_code_ambient_env)]
    fn spawn_hands_the_rigger_named_token_to_the_agent_only() {
        let rows = [
            ("rigger-named alone", None, Some("marker-a"), "marker-a"),
            (
                "both set: the rigger-named wins",
                Some("ambient"),
                Some("marker-b"),
                "marker-b",
            ),
            (
                "unset: the ambient rides through",
                Some("ambient"),
                None,
                "ambient",
            ),
            (
                "empty: the ambient rides through",
                Some("ambient"),
                Some(""),
                "ambient",
            ),
            ("neither", None, None, ""),
        ];
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/env-echo-agent.sh")
            .to_string_lossy()
            .into_owned();
        let driver = Driver {
            host: bin.into(),
            ..Driver::default()
        };
        let emit = |_: &str, _: Value| Ok(());
        let agent = AgentDef {
            id: "e".into(),
            ..Default::default()
        };
        for (name, ambient, rigger, seen) in rows {
            let _env = crate::claude_auth::TokenEnv::set(ambient, rigger);
            let out = driver
                .spawn(&agent, "task", &SpawnOpts::new(test_spawn_host()), &emit)
                .unwrap()
                .output;
            assert!(
                out.contains(&format!("\nCLAUDE_CODE_OAUTH_TOKEN={seen}\n")),
                "{name}: {out:?}"
            );
            assert!(
                out.contains("\nRIGGER_CLAUDE_CODE_OAUTH_TOKEN=\n"),
                "{name}: the rigger-named variable is not passed on: {out:?}"
            );
        }
    }

    /// THE SESSION WORKS IN THE CHECKOUT WHEN IT HAS NO UNIT TREE (spec 160): a spawn whose
    /// `dir` is empty runs its agent in the run's `checkout`; the fake agent prints its
    /// directory first.
    #[cfg(unix)]
    #[test]
    fn a_spawn_with_no_unit_tree_runs_in_the_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = std::fs::canonicalize(tmp.path()).unwrap();
        let driver = Driver {
            host: crate::test_support::fixture_script("claude-code-echo-agent.sh").into(),
            ..Driver::default()
        };
        let opts = SpawnOpts {
            dir: String::new(),
            checkout: checkout.to_string_lossy().into_owned(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let agent = AgentDef {
            id: "e".into(),
            ..Default::default()
        };
        let emit = |_: &str, _: Value| Ok(());
        let result = driver.spawn(&agent, "task", &opts, &emit).unwrap();
        let printed = result.output.lines().next().unwrap_or_default();
        assert_eq!(
            std::fs::canonicalize(printed).ok(),
            Some(checkout),
            "the agent ran in the checkout: {:?}",
            result.output
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial_test::serial(claude_code_ambient_env)]
    fn the_token_value_is_in_nothing_a_spawn_emits_or_returns() {
        const MARKER: &str = "marker-secret-7f3a";
        let _env = crate::claude_auth::TokenEnv::set(None, Some(MARKER));
        let driver = Driver {
            host: crate::test_support::fixture_script("claude-code-token-presence-agent.sh").into(),
            ..Driver::default()
        };
        let emitted = std::cell::RefCell::new(String::new());
        let emit = |kind: &str, data: Value| {
            emitted.borrow_mut().push_str(&format!("{kind} {data}"));
            Ok(())
        };
        let agent = AgentDef {
            id: "e".into(),
            ..Default::default()
        };
        let opts = SpawnOpts::new(test_spawn_host());
        let result = driver.spawn(&agent, "task", &opts, &emit).unwrap();
        assert!(
            result
                .output
                .lines()
                .any(|l| l == "CLAUDE_CODE_OAUTH_TOKEN_SET=yes"),
            "the spawn got the token: {:?}",
            result.output
        );
        let seen = format!("{result:?}{}", emitted.borrow());
        assert!(!seen.contains(MARKER), "the token value leaked: {seen}");
    }

    #[cfg(unix)]
    #[test]
    fn spawn_applies_the_harness_env_and_lets_opts_env_override_it() {
        // Every headless worker gets the harness environment (`harness_env`): the print-mode
        // idle ceiling off, so a worker that ended its turn waiting on a background helper
        // stays open for the helper's result. The build environment is applied after it, so
        // an operator's own value under the same key wins.
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/env-echo-agent.sh")
            .to_string_lossy()
            .into_owned();
        let driver = Driver {
            host: bin.into(),
            ..Driver::default()
        };
        let emit = |_: &str, _: Value| Ok(());
        let agent = AgentDef {
            id: "e".into(),
            ..Default::default()
        };

        let default = driver
            .spawn(&agent, "task", &SpawnOpts::new(test_spawn_host()), &emit)
            .unwrap();
        assert!(
            default
                .output
                .contains("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS=0\n"),
            "output: {:?}",
            default.output
        );

        let overridden = driver
            .spawn(
                &agent,
                "task",
                &SpawnOpts {
                    env: vec![(
                        "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS".to_string(),
                        "900000".to_string(),
                    )],
                    ..SpawnOpts::new(test_spawn_host())
                },
                &emit,
            )
            .unwrap();
        assert!(
            overridden
                .output
                .contains("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS=900000\n"),
            "an opts.env value under the same key wins: {:?}",
            overridden.output
        );
    }

    /// The worker is told the spawn it runs as (`RIGGER_SPAWN`), so its own `rigger emit` is
    /// stamped with its author on this host as on the headless one.
    #[cfg(unix)]
    #[test]
    fn spawn_exports_the_spawn_id_to_the_worker() {
        let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/env-echo-agent.sh")
            .to_string_lossy()
            .into_owned();
        let driver = Driver {
            host: bin.into(),
            ..Driver::default()
        };
        let emit = |_: &str, _: Value| Ok(());
        let agent = AgentDef {
            id: "e".into(),
            ..Default::default()
        };
        let opts = SpawnOpts {
            id: "u/implementer#2".into(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let result = driver.spawn(&agent, "task", &opts, &emit).unwrap();
        assert!(
            result.output.contains("RIGGER_SPAWN=u/implementer#2\n"),
            "the worker sees its spawn id: {:?}",
            result.output
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_finished_spawn_reclaims_its_own_scratch_and_spares_an_unfinished_siblings() {
        // The per-spawn scratch lifecycle on the blocking host (spec 34 criterion 1's two
        // halves): this host records no result through `rigger result`, so its own terminus
        // reclaims the `agent-scratch` leaf rigger names for the spawn, under the scratch root
        // its worktree sits in - while a sibling spawn of the same run that has not finished
        // keeps its own.
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_string_lossy().into_owned();
        let dir = scratch.path().join("rigger-wt-u");
        std::fs::create_dir_all(&dir).unwrap();
        let opts = SpawnOpts {
            id: "u/adversary#0".into(),
            run_id: "r1".into(),
            dir: dir.to_string_lossy().into_owned(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let leaf = crate::driver::replay::spawn_scratch_path(&root, "r1", &opts.id).unwrap();
        let sibling =
            crate::driver::replay::spawn_scratch_path(&root, "r1", "u/adjudicator#0").unwrap();
        for d in [&leaf, &sibling] {
            std::fs::create_dir_all(d.join("target")).unwrap();
            std::fs::write(d.join("target/build.log"), "built").unwrap();
        }
        let driver = Driver {
            host: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/fake-agent.sh")
                .to_string_lossy()
                .into_owned()
                .into(),
            ..Driver::default()
        };

        driver
            .spawn(&AgentDef::default(), "task", &opts, &|_: &str, _: Value| {
                Ok(())
            })
            .unwrap();

        assert!(!leaf.exists(), "the finished spawn's scratch is reclaimed");
        assert!(
            sibling.join("target/build.log").exists(),
            "an unfinished sibling spawn keeps its scratch"
        );
        assert!(dir.exists(), "the unit worktree itself is never touched");
    }

    /// Linux's per-argument limit (`MAX_ARG_STRLEN`, 32 pages of 4096 bytes): one argv string
    /// longer than this fails `execve` with `E2BIG` whatever the total argv size.
    #[cfg(unix)]
    const MAX_ARG_STRLEN: usize = 131_072;

    /// The checked-in fixture agent that copies its stdin and its `--system-prompt-file` into
    /// the directory `PROMPT_CAPTURE_DIR` names, relative to this crate's manifest.
    #[cfg(unix)]
    const PROMPT_CAPTURE_AGENT: &str = "../../tests/fixtures/prompt-capture-agent.sh";

    #[cfg(unix)]
    #[test]
    fn a_task_and_a_persona_each_past_the_per_argument_limit_reach_the_agent_intact() {
        // A plan-critique prompt (plan + spec + code neighbourhood) and a full persona each
        // cross the kernel's per-argument limit, so neither can travel as one argv string: the
        // task arrives on stdin and the persona through the file `--system-prompt-file` names,
        // under the spawn's own scratch, which the spawn's terminus reclaims.
        let scratch = tempfile::tempdir().unwrap();
        let capture = tempfile::tempdir().unwrap();
        let dir = scratch.path().join("rigger-wt-u");
        std::fs::create_dir_all(&dir).unwrap();
        let task = "t".repeat(MAX_ARG_STRLEN + 1);
        let persona = "p".repeat(MAX_ARG_STRLEN + 1);
        let opts = SpawnOpts {
            id: "u/adversary#0".into(),
            run_id: "r1".into(),
            dir: dir.to_string_lossy().into_owned(),
            system_prompt: persona.clone(),
            env: vec![(
                PROMPT_CAPTURE_DIR.to_string(),
                capture.path().to_string_lossy().into_owned(),
            )],
            ..SpawnOpts::new(test_spawn_host())
        };
        let driver = Driver {
            host: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(PROMPT_CAPTURE_AGENT)
                .to_string_lossy()
                .into_owned()
                .into(),
            ..Driver::default()
        };

        driver
            .spawn(&AgentDef::default(), &task, &opts, &|_: &str, _: Value| {
                Ok(())
            })
            .unwrap();

        let stdin = captured(capture.path(), "stdin");
        assert!(
            stdin.starts_with(&task),
            "the whole task arrived on stdin ({} bytes read)",
            stdin.len()
        );
        assert_eq!(
            captured(capture.path(), "system-prompt"),
            persona,
            "the whole persona arrived through the system-prompt file"
        );
        let leaf = crate::driver::replay::spawn_scratch_path(
            &scratch.path().to_string_lossy(),
            "r1",
            &opts.id,
        )
        .unwrap();
        assert!(
            !leaf.exists(),
            "the spawn's scratch, system-prompt file included, is reclaimed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_worktree_less_spawn_delivers_its_persona_and_leaves_no_file_behind() {
        // A spawn with no worktree (an `isolation: none` planner, or any spawn of a repo-less
        // run) has no spawn scratch; its persona still travels as a file, which the host
        // removes once the spawn ends.
        let capture = tempfile::tempdir().unwrap();
        let opts = SpawnOpts {
            id: "plan/planner#0".into(),
            system_prompt: "You plan.".into(),
            env: vec![(
                PROMPT_CAPTURE_DIR.to_string(),
                capture.path().to_string_lossy().into_owned(),
            )],
            ..SpawnOpts::new(test_spawn_host())
        };
        let driver = Driver {
            host: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(PROMPT_CAPTURE_AGENT)
                .to_string_lossy()
                .into_owned()
                .into(),
            ..Driver::default()
        };

        driver
            .spawn(
                &AgentDef::default(),
                "plan it",
                &opts,
                &|_: &str, _: Value| Ok(()),
            )
            .unwrap();

        assert_eq!(captured(capture.path(), "system-prompt"), "You plan.");
        assert!(captured(capture.path(), "stdin").starts_with("plan it"));
        let path = std::fs::read_to_string(capture.path().join("system-prompt-path")).unwrap();
        assert!(
            std::path::Path::new(&path).is_absolute(),
            "the agent's cwd is not the host's, so the path is absolute: {path}"
        );
        assert!(
            !std::path::Path::new(&path).exists(),
            "the system-prompt file is removed once the spawn ends: {path}"
        );
    }

    /// The index of `flag` in the built `args`, panicking when it is absent.
    fn arg_index(args: &[String], flag: &str) -> usize {
        args.iter()
            .position(|x| x == flag)
            .unwrap_or_else(|| panic!("{flag} must be in the args: {args:?}"))
    }

    /// `persona_tools` followed by the MCP tools the test spawn host's helpers declare, the
    /// `--allowed-tools` value a persona declaring `persona_tools` runs with.
    fn with_helper_tools(persona_tools: &str) -> String {
        format!(
            "{persona_tools},{}",
            crate::hooks::helper_mcp_tools(&test_spawn_host().helpers)
                .unwrap()
                .join(",")
        )
    }

    /// The spawn options carrying `system_prompt` as the persona and `attempt` as the
    /// remediation attempt, everything else at its default.
    fn persona_opts(system_prompt: &str, attempt: u32) -> SpawnOpts {
        SpawnOpts {
            system_prompt: system_prompt.to_string(),
            attempt,
            ..SpawnOpts::new(test_spawn_host())
        }
    }

    /// `build_args` for `agent` with the persona `system_prompt` (written to a file under
    /// `scratch`, held by the returned guard) and remediation `attempt`, naming the `rigger`
    /// binary on `$PATH` for the MCP server.
    fn args_with_persona(
        agent: &AgentDef,
        scratch: &std::path::Path,
        system_prompt: &str,
        attempt: u32,
    ) -> (Vec<String>, SystemPromptFile) {
        let opts = persona_opts(system_prompt, attempt);
        let persona = system_prompt_file(&opts.system_prompt, Some(scratch.to_path_buf())).unwrap();
        let args = build_args(agent, &persona, &opts, &fresh_session(), "rigger").unwrap();
        (args, persona)
    }

    /// `build_args` for `agent` with no persona at remediation `attempt`, naming the `rigger`
    /// binary on `$PATH` for the MCP server.
    fn args_for(agent: &AgentDef, attempt: u32) -> Vec<String> {
        build_args(
            agent,
            &SystemPromptFile::default(),
            &persona_opts("", attempt),
            &fresh_session(),
            "rigger",
        )
        .unwrap()
    }

    /// The fresh session the argv tests launch under, its id fixed so an exact argv compares.
    fn fresh_session() -> LaunchSession {
        LaunchSession::new("sess-fresh".to_string(), None, false)
    }

    /// The prompt `-p` carries in `args`: none, since the task travels on stdin.
    fn assert_no_positional_prompt(args: &[String]) {
        let pi = arg_index(args, "-p");
        assert!(
            args.get(pi + 1).is_none_or(|next| next.starts_with("--")),
            "-p takes no positional prompt; the task travels on stdin: {args:?}"
        );
    }

    #[test]
    fn persona_is_the_system_prompt_file_and_no_prompt_is_in_argv() {
        // The persona (the agent's role) is threaded in as the `system_prompt` arg - the
        // conductor's single persona source - and reaches the session through the file
        // `--system-prompt-file` names; the grounded task travels on stdin, so `-p` carries
        // no positional prompt. The persona is NOT read from agent.prompt here, so the cli
        // path uses the same persona source the headless host does.
        let a = AgentDef {
            id: "impl".into(),
            model: "sonnet".into(),
            tools: vec!["Read".into(), "Bash".into()],
            // agent.prompt is deliberately set but must NOT leak into the args: the
            // persona arrives via the system_prompt parameter, not from this field.
            prompt: "stale body that must not be used".into(),
            ..Default::default()
        };
        let scratch = tempfile::tempdir().unwrap();
        let (args, _persona) = args_with_persona(&a, scratch.path(), "You implement findings.", 0);
        assert_no_positional_prompt(&args);
        assert!(
            !args
                .iter()
                .any(|x| x.contains("You implement findings.") || x.contains("stale body")),
            "no prompt text is in argv: {args:?}"
        );
        // The persona is the system prompt, read from its file.
        let si = arg_index(&args, "--system-prompt-file");
        assert_eq!(
            std::fs::read_to_string(&args[si + 1]).unwrap(),
            "You implement findings."
        );
        assert!(!args.iter().any(|x| x == "--system-prompt"));
        let mi = arg_index(&args, "--model");
        assert_eq!(args[mi + 1], "sonnet");
        let ti = arg_index(&args, "--allowed-tools");
        assert_eq!(args[ti + 1], with_helper_tools("Read,Bash"));
    }

    #[test]
    fn recurse_false_drops_the_agent_tool_from_allowed_tools() {
        let a = AgentDef {
            id: "impl".into(),
            tools: vec!["Read".into(), "Agent".into()],
            recurse: false,
            ..Default::default()
        };
        let args = args_for(&a, 0);
        let ti = arg_index(&args, "--allowed-tools");
        assert_eq!(args[ti + 1], with_helper_tools("Read"));
        assert!(!args[ti + 1].contains("Agent"));
    }

    #[test]
    fn recurse_true_keeps_the_agent_tool() {
        let a = AgentDef {
            id: "lead".into(),
            tools: vec!["Read".into(), "Agent".into()],
            recurse: true,
            ..Default::default()
        };
        let args = args_for(&a, 0);
        let ti = arg_index(&args, "--allowed-tools");
        assert_eq!(args[ti + 1], with_helper_tools("Read,Agent"));
    }

    #[test]
    fn a_model_ladder_agent_runs_the_attempts_rung() {
        // The cli invocation's `--model` is the cascade rung this attempt resolves (spec 10
        // unit 4): attempt 0 runs the cheap first rung, a later remediation attempt the next.
        let a = AgentDef {
            id: "impl".into(),
            model_ladder: vec!["haiku".into(), "sonnet".into(), "opus".into()],
            ..Default::default()
        };
        let model_at = |attempt: u32| {
            let args = args_for(&a, attempt);
            let mi = arg_index(&args, "--model");
            args[mi + 1].clone()
        };
        assert_eq!(model_at(0), "haiku", "attempt 0 runs the first rung");
        assert_eq!(
            model_at(1),
            "sonnet",
            "the first remediation advances one rung"
        );
        assert_eq!(
            model_at(5),
            "opus",
            "past the top clamps at the strongest rung"
        );
    }

    #[test]
    fn minimal_agent_with_no_persona_yields_print_mode_the_helper_tools_and_the_configuration() {
        // No persona (empty system_prompt) omits --system-prompt-file entirely, so a bare
        // agent's args are exactly print mode (no positional prompt: the task travels on
        // stdin), the helpers' pre-approved MCP tools and the spawn configuration every spawn
        // carries.
        let args = args_for(
            &AgentDef {
                id: "bare".into(),
                ..Default::default()
            },
            0,
        );
        let mut expected = vec![
            "-p".to_string(),
            "--session-id".to_string(),
            "sess-fresh".to_string(),
            "--allowed-tools".to_string(),
            crate::hooks::helper_mcp_tools(&test_spawn_host().helpers)
                .unwrap()
                .join(","),
        ];
        expected.extend(
            spawn_config_args(
                &AgentDef::default(),
                "rigger",
                &["mcp"],
                "",
                &test_spawn_host(),
            )
            .unwrap(),
        );
        assert_eq!(args, expected);
    }

    /// The JSON value that follows `flag` in `args`, panicking when it is absent or not JSON.
    fn flag_json(args: &[String], flag: &str) -> Value {
        serde_json::from_str(&args[arg_index(args, flag) + 1])
            .unwrap_or_else(|e| panic!("{flag} is not JSON ({e}): {args:?}"))
    }

    #[test]
    fn build_args_hands_the_spawn_the_operators_mcp_server_settings_and_helpers() {
        // A unit worktree carries no `.mcp.json` or `.claude/settings.json`, so the worker
        // gets them on its command line: the operator's read-only `rigger mcp` server alone,
        // the three session settings and the two fan-out helpers its host carries.
        let a = AgentDef {
            id: "impl".into(),
            tools: vec!["Read".into(), "Agent".into()],
            recurse: true,
            ..Default::default()
        };
        let args = build_args(
            &a,
            &SystemPromptFile::default(),
            &persona_opts("", 0),
            &fresh_session(),
            "/custom/bin/rigger",
        )
        .unwrap();
        let mcp = flag_json(&args, "--mcp-config");
        let servers = mcp["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 1, "exactly one server: {mcp}");
        assert_eq!(servers["rigger"]["command"], "/custom/bin/rigger");
        assert_eq!(servers["rigger"]["args"], serde_json::json!(["mcp"]));
        assert!(args.iter().any(|x| x == "--strict-mcp-config"));
        let settings = &args[arg_index(&args, "--settings") + 1];
        assert!(
            crate::hooks::carries_session_settings(settings.as_bytes(), false),
            "the spawn's settings carry the prime hook and the status line: {settings}"
        );
        assert_eq!(flag_json(&args, "--agents"), operator_helpers_agents_json());
        assert_eq!(args[arg_index(&args, "--permission-mode") + 1], "default");
        assert_eq!(args[arg_index(&args, "--permission-prompts") + 1], "none");
    }

    #[test]
    fn build_args_pre_approves_the_helpers_mcp_tools_once() {
        // Under `--permission-prompts none` a tool nobody pre-approved is denied, so the rigger
        // tools the host's `lookup` copy declares must be on the allow list; a persona that
        // already declares one does not get it twice.
        let a = AgentDef {
            id: "impl".into(),
            tools: vec!["Read".into(), "mcp__rigger__rigger_graph".into()],
            ..Default::default()
        };
        let args = args_for(&a, 0);
        assert_eq!(
            args[arg_index(&args, "--allowed-tools") + 1],
            "Read,mcp__rigger__rigger_graph,mcp__rigger__rigger_peers"
        );
    }

    #[test]
    fn build_args_orders_print_mode_persona_model_tools_permissions_then_configuration() {
        let a = AgentDef {
            id: "impl".into(),
            model: "opus".into(),
            tools: vec!["Read".into()],
            ..Default::default()
        };
        let scratch = tempfile::tempdir().unwrap();
        let (args, _persona) = args_with_persona(&a, scratch.path(), "persona", 0);
        let order: Vec<usize> = [
            "-p",
            "--session-id",
            "--system-prompt-file",
            "--model",
            "--allowed-tools",
            "--permission-mode",
            "--permission-prompts",
            "--mcp-config",
            "--strict-mcp-config",
            "--settings",
            "--agents",
        ]
        .iter()
        .map(|flag| arg_index(&args, flag))
        .collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "the flags follow the documented order: {args:?}"
        );
    }

    #[test]
    fn build_args_carries_the_spawns_own_settings_under_the_session_settings() {
        // The grep-guard rides the spawn's settings exactly when its host carries it.
        for grep_guard in [false, true] {
            let opts = SpawnOpts {
                settings_json: "{\"model\":\"opus\"}".to_string(),
                ..SpawnOpts::new(crate::agent::SpawnHost {
                    grep_guard,
                    ..test_spawn_host()
                })
            };
            let args = build_args(
                &AgentDef::default(),
                &SystemPromptFile::default(),
                &opts,
                &fresh_session(),
                "rigger",
            )
            .unwrap();
            let settings = flag_json(&args, "--settings");
            assert_eq!(
                settings["model"], "opus",
                "the spawn's own settings survive (grep_guard {grep_guard})"
            );
            let settings = settings.to_string();
            assert_eq!(
                (
                    crate::hooks::carries_session_settings(settings.as_bytes(), grep_guard),
                    crate::hooks::carries_grep_guard(settings.as_bytes()),
                ),
                (true, grep_guard),
                "the session settings, the grep-guard only when the host carries it: {settings}"
            );
        }
    }

    #[test]
    fn build_args_fails_when_the_spawns_settings_are_not_a_json_object() {
        let opts = SpawnOpts {
            settings_json: "[1]".to_string(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let err = build_args(
            &AgentDef::default(),
            &SystemPromptFile::default(),
            &opts,
            &fresh_session(),
            "rigger",
        )
        .unwrap_err();
        assert!(err.0.contains("settings"), "{}", err.0);
    }

    #[test]
    fn a_fresh_launch_names_its_session_and_a_resume_continues_the_recorded_one() {
        // A fresh launch starts the session under the id the host minted, so the host knows
        // it without reading the session's output; a later attempt continues the recorded
        // session instead - exactly one of the two flags, since Claude Code refuses
        // `--session-id` beside `--resume` - and the rest of the argv is unchanged, because
        // tools, permissions and MCP servers are per launch, never part of the session.
        let a = AgentDef {
            id: "impl".into(),
            tools: vec!["Read".into()],
            ..Default::default()
        };
        let fresh = args_for(&a, 0);
        assert_eq!(fresh[arg_index(&fresh, "--session-id") + 1], "sess-fresh");
        assert!(!fresh.iter().any(|x| x == "--resume"), "{fresh:?}");

        let opts = SpawnOpts {
            resumed_from: "sess-prior".into(),
            ..persona_opts("", 0)
        };
        let resumed = build_args(
            &a,
            &SystemPromptFile::default(),
            &opts,
            &LaunchSession::of(&opts),
            "rigger",
        )
        .unwrap();
        assert_eq!(resumed[arg_index(&resumed, "--resume") + 1], "sess-prior");
        assert!(!resumed.iter().any(|x| x == "--session-id"), "{resumed:?}");
        let rest = |args: &[String]| args[3..].to_vec();
        assert_eq!(
            rest(&resumed),
            rest(&fresh),
            "a resume passes the same configuration a fresh launch does"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_session_is_read_from_claude_codes_own_refusal() {
        // The literal stderr Claude Code 2.1.290 printed (exit 1, empty stdout) when asked to
        // resume a session whose transcript does not exist, captured by the 2026-10-07 probe.
        use std::os::unix::process::ExitStatusExt;
        let output = |code: i32, stderr: &str| Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        };
        let refusal =
            "No conversation found with session ID: dd8cc1e0-39de-4ce7-bbf0-73d89a831162\n";
        assert!(session_missing(&output(1, refusal)));
        assert!(
            !session_missing(&output(0, refusal)),
            "a session that ran to a clean exit was found, whatever it printed"
        );
        assert!(
            !session_missing(&output(1, "Error: Session ID x is already in use.\n")),
            "any other failure is the agent's, never a missing session"
        );
    }

    /// The checked-in fixture agent that stands in for a session host's `claude`: it refuses a
    /// `--resume` of any session but `$SESSION_AGENT_KNOWN` exactly as Claude Code does, and
    /// otherwise echoes its argv and its task.
    #[cfg(unix)]
    const SESSION_AGENT: &str = "../../tests/fixtures/session-agent.sh";

    /// Spawn the session fixture agent with `opts` on the full task `prompt`, the session
    /// `known` the only one it can resume.
    #[cfg(unix)]
    fn spawn_session_agent(prompt: &str, opts: SpawnOpts, known: &str) -> AgentResult {
        let driver = Driver {
            host: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(SESSION_AGENT)
                .to_string_lossy()
                .into_owned()
                .into(),
            ..Driver::default()
        };
        let opts = SpawnOpts {
            env: vec![("SESSION_AGENT_KNOWN".to_string(), known.to_string())],
            ..opts
        };
        driver
            .spawn(&AgentDef::default(), prompt, &opts, &|_: &str, _: Value| {
                Ok(())
            })
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_spawn_reports_the_session_it_started() {
        let result = spawn_session_agent("the full task", SpawnOpts::new(test_spawn_host()), "");
        assert!(
            uuid::Uuid::parse_str(&result.session_id).is_ok(),
            "a fresh spawn reports the session id it minted: {result:?}"
        );
        assert!(
            result
                .output
                .contains(&format!("--session-id {}", result.session_id)),
            "the reported id is the one the session was started under: {}",
            result.output
        );
        assert_eq!(result.resumed_from, "", "a fresh spawn continued nothing");
        assert!(
            result.output.contains("task: the full task"),
            "{}",
            result.output
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_resumed_spawn_continues_its_session_with_the_resume_task_alone() {
        let opts = SpawnOpts {
            resumed_from: "sess-prior".into(),
            resume_task: "fix exactly these".into(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let result = spawn_session_agent("the full task", opts, "sess-prior");
        assert!(
            result.output.contains("--resume sess-prior"),
            "{}",
            result.output
        );
        assert!(
            result.output.contains("task: fix exactly these")
                && !result.output.contains("the full task"),
            "the resumed session is sent only what changed: {}",
            result.output
        );
        assert_eq!(result.session_id, "sess-prior");
        assert_eq!(result.resumed_from, "sess-prior");
    }

    #[cfg(unix)]
    #[test]
    fn a_resume_whose_session_is_gone_falls_back_to_a_fresh_spawn_and_says_so() {
        // The transcript of the session to resume is gone (Claude Code refuses the resume
        // before any turn): the host relaunches fresh with the FULL task, and the result's
        // empty `resumed_from` beside a new session id records that it fell back.
        let opts = SpawnOpts {
            resumed_from: "sess-gone".into(),
            resume_task: "fix exactly these".into(),
            ..SpawnOpts::new(test_spawn_host())
        };
        let result = spawn_session_agent("the full task", opts, "sess-other");
        assert!(
            result.output.contains("task: the full task"),
            "the fallback sends the full task: {}",
            result.output
        );
        assert_eq!(result.resumed_from, "", "the fallback continued nothing");
        assert!(
            uuid::Uuid::parse_str(&result.session_id).is_ok() && result.session_id != "sess-gone",
            "the fallback reports the fresh session it started: {result:?}"
        );
    }
}
