//! Conductor-interface fixtures.

use std::path::Path;

use rigger::conductor::{AgentDriver, AgentResult, Deps, Error, SpawnOpts, META_WORKTREE_SHA};
use rigger::config::{AgentDef, Config, ReviewPanel, Stage};
use rigger::eventstore::{Event, EventStore};
use rigger::gate;
use rigger::ledger::{RunState, TYPE_UNIT_STATUS};
use rigger_domain::agent::{Next, Room};

use super::{agent, gate_def, gate_def_inputs, git_out, test_spawn_host};

/// The one paragraph the lookup pointer every grounding slice carries renders, between its
/// leading and trailing newline: the knowledge graph's four verbs, the combined lookup first, each
/// with its one-line job, then one worked example each of "who calls" and "where is it defined".
pub const LOOKUP_POINTER: &str = "The knowledge graph answers lookups through four verbs: \
     `rigger graph --lookup <term>...` (each term at once from the graph, a live scan of your \
     working tree and the project's ranked prose), `rigger graph --around <file|entity>` \
     (structure: callers, callees, neighbors), `rigger \
     graph --show <entity>` (text: definition site and body), `rigger peers <file>...` (memory: \
     decisions, findings, lessons). Who calls <name>: `rigger graph --around <name>`. Where is \
     <name> defined: `rigger graph --show <name>`.";

/// A no-op emit sink for an `AgentDriver::spawn` whose emits the test does not observe.
pub fn no_emit(_: &str, _: serde_json::Value) -> Result<(), Error> {
    Ok(())
}

/// A room that gives a session it keeps open one later turn, once it is idle, and then ends it.
pub struct OneMoreTurn(std::sync::Mutex<Option<Next>>);

impl OneMoreTurn {
    /// The room whose later turn is the spawn `id`'s and begins with `message`.
    pub fn new(id: &str, message: &str) -> Self {
        let (id, message) = (id.to_string(), message.to_string());
        OneMoreTurn(std::sync::Mutex::new(Some(Next::Turn { id, message })))
    }
}

impl Room for OneMoreTurn {
    fn next(&self, working: bool) -> Next {
        if working {
            return Next::Wait;
        }
        self.0.lock().unwrap().take().unwrap_or(Next::End)
    }
}

/// A hold by `by` of `cause` carrying `action`, the fields a held step's line names.
pub fn hold_naming(cause: &str, action: &str, by: &str) -> rigger::run::RunHeld {
    rigger::run::RunHeld {
        cause: cause.to_string(),
        action: action.to_string(),
        by: by.to_string(),
        ..Default::default()
    }
}

/// A hold of `cause` the host appended for a launch on `model`, with the `detail`, the `action`
/// and the need for a person its sighting carried.
pub fn host_hold(
    cause: &str,
    detail: &str,
    action: &str,
    needs_person: bool,
    model: &str,
) -> rigger::run::RunHeld {
    rigger::run::RunHeld {
        detail: detail.to_string(),
        needs_person,
        model: model.to_string(),
        ..hold_naming(cause, action, rigger::run::HOLD_BY_HOST)
    }
}

/// A `RunHeld` event of `cause` by `by`, every other field at its default.
pub fn held_event(cause: &str, by: &str) -> Event {
    run_held_event(&hold_naming(cause, "", by))
}

/// A `RunHeld` event carrying `body`.
pub fn run_held_event(body: &rigger::run::RunHeld) -> Event {
    body.to_event().unwrap()
}

/// The hold the conductor writes on a fault of its own that ended the run's drive, held for the
/// orchestrator: `error`, the fault's text, as its detail
/// ([`fault_detail`](rigger_domain::run::fault_detail)), under the conductor-fault row's action.
pub fn conductor_fault_hold(error: &str) -> rigger::run::RunHeld {
    use rigger_domain::agent::{cause_row, CONDUCTOR_FAULT};
    let row = cause_row(CONDUCTOR_FAULT);
    rigger::run::RunHeld {
        detail: rigger_domain::run::fault_detail(error),
        needs_person: row.needs_person,
        ..hold_naming(CONDUCTOR_FAULT, row.action, "conductor")
    }
}

/// The hold the conductor writes when `error` holds the run again after a release of the same
/// fault in the same run: [`conductor_fault_hold`] for a person, the orchestrator's fix not
/// having held ([`FAULT_RECURRED`](rigger_domain::agent::FAULT_RECURRED)).
pub fn recurred_fault_hold(error: &str) -> rigger::run::RunHeld {
    let row = rigger_domain::agent::FAULT_RECURRED;
    rigger::run::RunHeld {
        action: row.action.to_string(),
        needs_person: row.needs_person,
        ..conductor_fault_hold(error)
    }
}

/// The hold the conductor writes when git refused a unit's own work and the unit was charged
/// the attempt: [`conductor_fault_hold`] under the unit-work row's action, whose release retries
/// the unit ([`UNIT_WORK_REFUSED`](rigger_domain::agent::UNIT_WORK_REFUSED)).
pub fn unit_work_hold(error: &str) -> rigger::run::RunHeld {
    let row = rigger_domain::agent::UNIT_WORK_REFUSED;
    rigger::run::RunHeld {
        action: row.action.to_string(),
        needs_person: row.needs_person,
        ..conductor_fault_hold(error)
    }
}

/// Every `RunHeld` body among `events`, oldest first.
pub fn holds_in(events: &[Event]) -> Vec<rigger::run::RunHeld> {
    events
        .iter()
        .filter(|e| e.type_ == rigger::run::TYPE_RUN_HELD)
        .filter_map(Event::decode::<rigger::run::RunHeld>)
        .collect()
}

/// A `RunReleased` event by `by`, the hold having stood `held_for_s` seconds.
pub fn released_event(by: &str, held_for_s: u64) -> Event {
    rigger::run::RunReleased {
        by: by.to_string(),
        held_for_s,
    }
    .to_event()
    .unwrap()
}

/// The spawn options of an attempt-0 implementer spawn `id` carrying a fixed persona prompt.
pub fn implementer_opts(id: &str) -> SpawnOpts {
    SpawnOpts {
        id: id.to_string(),
        attempt: 0,
        system_prompt: "You implement findings.".to_string(),
        ..SpawnOpts::new(test_spawn_host())
    }
}

/// A reviewer double: the adjudicator approves, every other reviewer returns a plain note.
pub fn review_or_adjudicate(opts: &SpawnOpts) -> AgentResult {
    if opts.id.contains("/adjudicator#") {
        return AgentResult {
            output: r#"{"verdict":"approve"}"#.into(),
            resolved_model: String::new(),
            ..Default::default()
        };
    }
    AgentResult {
        output: "reviewed the diff".into(),
        resolved_model: String::new(),
        ..Default::default()
    }
}

/// A first round's reject requiring one correctness fix in `feature.rs`, the file the unit under
/// review wrote.
pub const REJECT_FEATURE: &str = r#"{"verdict":"reject","required":[{"finding":"close the unscoped read","path":"feature.rs","correctness":true}]}"#;

/// A first round's reject requiring four correctness fixes: two REQUIRED pattern items of
/// different shapes either side of one plain item, the second's shape padded with blanks, then an
/// item whose pattern is blanks alone, so it names no shape.
pub const PATTERN_REJECT: &str = r#"{"verdict":"reject","required":[{"finding":"scope the log read","path":"feature.rs","correctness":true,"pattern":"unscoped log reads"},{"finding":"bound the retry","path":"feature.rs","correctness":true},{"finding":"close the handle","path":"lib.rs","correctness":true,"pattern":"  leaked handles "},{"finding":"drop the dead flag","path":"lib.rs","correctness":true,"pattern":" "}]}"#;

/// The REQUIRED block [`PATTERN_REJECT`] hands the next attempt's implementer, through the blank
/// line closing it: each item, and under each item naming a shape that shape, trimmed, and the
/// DecisionMade `audit` it asks for.
pub fn implementer_pattern_block(audit: &str) -> String {
    format!(
        "REQUIRED - review holds the next round to each of these:\n\
         - feature.rs: scope the log read\n  \
         PATTERN: unscoped log reads. Record DecisionMade `{audit}` for it.\n\
         - feature.rs: bound the retry\n\
         - lib.rs: close the handle\n  \
         PATTERN: leaked handles. Record DecisionMade `{audit}` for it.\n\
         - lib.rs: drop the dead flag\n\n"
    )
}

/// The REQUIRED list [`PATTERN_REJECT`] hands every tier of the next review round, up to the
/// sentence after it: each item, and under each item naming a shape that shape, trimmed, and the
/// DecisionMade `audit` it names as the implementer's audit record.
pub fn review_pattern_list(audit: &str) -> String {
    format!(
        "The items that round REQUIRED:\n\
         - feature.rs: scope the log read\n  \
         PATTERN: unscoped log reads. The implementer's audit record is DecisionMade `{audit}`.\n\
         - feature.rs: bound the retry\n\
         - lib.rs: close the handle\n  \
         PATTERN: leaked handles. The implementer's audit record is DecisionMade `{audit}`.\n\
         - lib.rs: drop the dead flag\n\
         A finding outside that delta"
    )
}

/// The `UnitStatus` markers in `events` carrying the `status` token, in log order.
pub fn status_markers<'a>(events: &'a [Event], status: &str) -> impl Iterator<Item = &'a Event> {
    let marker = format!("\"status\":\"{status}\"");
    events.iter().filter(move |e| {
        e.type_ == TYPE_UNIT_STATUS && String::from_utf8_lossy(&e.data).contains(&marker)
    })
}

/// What each hand-back that the `status` marks of `events` are of lacked, in log order: its hand-over
/// line, the account it owes and the files it left with no answer that fits.
pub fn lacked(events: &[Event], status: &str) -> Vec<serde_json::Value> {
    let marks = status_markers(events, status);
    let mark = |mark: &Event| mark.decode::<serde_json::Value>().unwrap();
    marks.map(|of| mark(of)["missing"].clone()).collect()
}

/// How many `UnitStatus` markers in `events` carry the `status` token.
pub fn count_status_marker(events: &[Event], status: &str) -> usize {
    status_markers(events, status).count()
}

/// Whether `events` carries a `UnitStatus` marker whose `status` is `status`.
pub fn has_status_marker(events: &[Event], status: &str) -> bool {
    count_status_marker(events, status) > 0
}

/// A driver whose implementer writes `body` to `file` in its worktree and whose reviewers answer
/// through [`review_or_adjudicate`] - the adjudicator approves, every other reviewer returns a
/// plain note. Uniform across lanes (no lane-index branching), so under speculation candidate 0
/// wins deterministically against an identical candidate 1.
pub struct WriteAndApprove {
    pub file: &'static str,
    pub body: &'static str,
}

/// The ordinary, conflict-free unit driver: the implementer writes `a.rs`, the review approves.
pub const A_WORK_DRIVER: WriteAndApprove = WriteAndApprove {
    file: "a.rs",
    body: "A_WORK\n",
};

impl AgentDriver for WriteAndApprove {
    fn spawn(
        &self,
        _a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        if opts.id.contains("/implementer#") {
            std::fs::write(Path::new(&opts.dir).join(self.file), self.body).unwrap();
            return Ok(AgentResult::default());
        }
        Ok(review_or_adjudicate(opts))
    }
}

/// One `speculation_width: 2` stage `s` run by `worker`, reviewed by an adjudicator-only panel
/// (`judge`), passing to `on_pass`. Besides the always-passing `ok` gate it carries a `door`
/// gate scoped to `inputs` that never match the (always-empty, no grounder) blast radius, so it
/// is SKIPPED at the narrowed pass and fires for the FIRST time at the EXHAUSTIVE pass - strictly
/// AFTER the review captured its round-start sha - committing a real `regen.txt` onto the
/// candidate's worktree. The command is idempotent, like a real `regenerate:` command: the
/// post-merge re-gate re-runs every exhaustive-tier gate against the merged tree.
pub fn speculation_regen_door_cfg(on_pass: &str) -> Config {
    let mut cfg = Config::default();
    cfg.agents.insert("worker".into(), agent("worker"));
    cfg.agents.insert("judge".into(), agent("judge"));
    cfg.workflow.gates.insert("ok".into(), gate_def("true"));
    cfg.workflow.gates.insert(
        "door".into(),
        gate_def_inputs(
            "[ -f regen.txt ] || (echo regenerated > regen.txt && git add regen.txt \
             && git commit -q -m regen-commit)",
            &["never-matches/**"],
        ),
    );
    cfg.workflow.stages.insert(
        "s".into(),
        Stage {
            name: "s".into(),
            agent: "worker".into(),
            gates: vec!["ok".into(), "door".into()],
            on_pass: on_pass.into(),
            speculation_width: 2,
            review: ReviewPanel {
                adjudicator: "judge".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    cfg
}

/// The worktree sha stamped on the first `UnitStatus` event whose data carries `needle`,
/// panicking with `missing` when none does.
pub fn status_sha(events: &[Event], needle: &str, missing: &str) -> String {
    events
        .iter()
        .find(|e| e.type_ == TYPE_UNIT_STATUS && String::from_utf8_lossy(&e.data).contains(needle))
        .expect(missing)
        .meta
        .get(META_WORKTREE_SHA)
        .cloned()
        .unwrap_or_default()
}

/// Assert a speculation winner's deferred `reviewed#{lane}` stamp carries the sha the review
/// round ACTUALLY judged (its durable round-start sha), never a live re-read of the worktree
/// taken after the exhaustive gate's post-review regen commit (and, on the merge arm,
/// `integrate_and_emit`) - while `verified#{lane}` legitimately keeps the post-gate sha.
pub fn assert_winner_reviewed_sha_is_round_start(events: &[Event]) {
    // The ground truth: the sha `review_unit` ACTUALLY judged, captured durably BEFORE any
    // tier ran and before the door gate's own regen commit ever landed.
    let round_start_sha = status_sha(
        events,
        "\"status\":\"review-round-start\"",
        "review_unit must have durably stamped its round-start sha",
    );
    assert_eq!(
        round_start_sha.len(),
        40,
        "premise: the durable round-start sha must be a real 40-hex sha: {round_start_sha:?}"
    );
    let verified_sha = status_sha(
        events,
        r#""status":"verified"#,
        "the speculation winner's deferred verified status must have been recorded",
    );
    // Non-vacuity: the regen commit genuinely moved the tip past what the round reviewed, or
    // the check cannot distinguish the fixed behavior from the live-re-read bug.
    assert_ne!(
        round_start_sha, verified_sha,
        "premise: the door gate's post-review regen commit must have moved the candidate's \
         tip strictly past round_start_sha, or this test proves nothing about the live-re-read \
         bug: round_start={round_start_sha:?} verified={verified_sha:?}"
    );
    let reviewed_sha = status_sha(
        events,
        r#""status":"reviewed"#,
        "the speculation winner's deferred reviewed status must have been recorded",
    );
    assert_eq!(
        reviewed_sha, round_start_sha,
        "the speculation winner's deferred `reviewed#{{lane}}` stamp must carry THE sha \
         review_unit's round actually judged (round_start_sha), not a live re-read of `dir` \
         taken after the exhaustive gate's own post-review regen commit: \
         reviewed={reviewed_sha:?} round_start={round_start_sha:?} verified={verified_sha:?}"
    );
    assert_eq!(
        verified_sha.len(),
        40,
        "the verified sha must be a real 40-hex sha: {verified_sha:?}"
    );
}

/// A driver that does nothing and reports nothing: for a test about what a run RECORDS rather
/// than about agent behaviour - an empty result and a passing gate are enough to reach
/// integration.
#[derive(Default)]
pub struct NoopDriver;

impl AgentDriver for NoopDriver {
    fn spawn(
        &self,
        _agent: &AgentDef,
        _prompt: &str,
        _opts: &SpawnOpts,
        _emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        Ok(AgentResult {
            output: String::new(),
            resolved_model: String::new(),
            ..Default::default()
        })
    }
}

/// A planner's `UnitProposed` payload: `worker` builds unit `id` for `criterion`, naming `gates` -
/// omitted from the wire entirely when empty, like a real planner that never learned about gates
/// (`#[serde(default)] gates` on the conductor's decode side, so an absent key and an empty
/// array decode identically).
pub fn unit_proposal(id: &str, criterion: &str, gates: &[&str]) -> serde_json::Value {
    let mut body = serde_json::json!({ "id": id, "agent": "worker", "criterion": criterion });
    if !gates.is_empty() {
        body["gates"] = serde_json::json!(gates);
    }
    body
}

/// A driver whose `planner` emits each of `proposals` as a `UnitProposed` (all landing in the
/// store before the run's next harvest reads them) and reports `output`, while every other
/// (`worker`) spawn writes one real, unit-named file into its worktree, when it has one, so its
/// stage's merge lands a genuine commit rather than a no-op.
pub struct ProposingPlannerDriver {
    pub proposals: Vec<serde_json::Value>,
    pub output: &'static str,
}

impl AgentDriver for ProposingPlannerDriver {
    fn spawn(
        &self,
        agent: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        if agent.id == "planner" {
            for proposal in &self.proposals {
                emit(rigger::conductor::TYPE_UNIT_PROPOSED, proposal.clone())?;
            }
            return Ok(AgentResult {
                output: self.output.into(),
                resolved_model: String::new(),
                ..Default::default()
            });
        }
        if !opts.dir.is_empty() {
            let file = format!(
                "{}/{}.rs",
                opts.dir,
                opts.unit.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            );
            std::fs::write(file, "pub fn done() {}\n").unwrap();
        }
        Ok(AgentResult {
            output: "ok".into(),
            resolved_model: String::new(),
            ..Default::default()
        })
    }
}

/// A driver whose implementer writes `file` (`A_WORK`) in its own worktree - committing
/// normally - but plants a FIFO at that SAME path directly in `repo`'s working tree, so landing
/// the unit (which must check `file` out there) is refused NON-content; reviewers answer through
/// [`review_or_adjudicate`].
pub struct FifoAtLandingDriver {
    pub repo: String,
    pub file: &'static str,
}

impl AgentDriver for FifoAtLandingDriver {
    fn spawn(
        &self,
        _a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        if opts.id.contains("/implementer#") {
            std::fs::write(Path::new(&opts.dir).join(self.file), "A_WORK\n").unwrap();
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(Path::new(&self.repo).join(self.file))
                    .status()
                    .unwrap()
                    .success(),
                "test setup: mkfifo must succeed"
            );
            return Ok(AgentResult::default());
        }
        Ok(review_or_adjudicate(opts))
    }
}

/// `inner` under a persona that records the account it is asked for (spec 218): once `inner` hands
/// back the work of a spawn whose task asks its writer for one, the account of its piece, or the
/// closing account of its run, is recorded as that spawn, in the same words each time, unless the
/// spawn is `withheld` from; where the task asks for them, with an answer about each file of its tree
/// ([`answers_for`]). A conversation is `inner`'s own: no turn of one is asked for an account.
/// [`isolated`] runs every driver so, withholding none.
pub struct Accounting<'a> {
    pub inner: &'a dyn AgentDriver,
    pub withheld: Vec<String>,
}

impl<'a> Accounting<'a> {
    /// `inner`, each account it is asked for recorded.
    pub fn of(inner: &'a dyn AgentDriver) -> Self {
        Accounting {
            inner,
            withheld: Vec::new(),
        }
    }
}

impl AgentDriver for Accounting<'_> {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let result = self.inner.spawn(agent, prompt, opts, emit)?;
        let asks = |of: &str| {
            let shape = format!(r#""account":{{"of":"{of}""#);
            let asks = |task: &str| task.contains(&shape);
            asks(prompt) && (opts.resume_task.is_empty() || asks(&opts.resume_task))
        };
        let of_the_piece = || piece_account(&opts.unit, SAME_AS_BEFORE, "");
        let of_the_run = || closing_account(&opts.run_id, SAME_AS_BEFORE);
        let account = (asks("piece").then(of_the_piece)).or_else(|| asks("run").then(of_the_run));
        if let Some(mut account) = account.filter(|_| !self.withheld.contains(&opts.id)) {
            if prompt.contains(r#""files":[{"path":"#) {
                account["account"]["files"] = answers_for(&opts.dir);
            }
            emit(rigger::contextgraph::TYPE_DECISION_MADE, account)?;
        }
        Ok(result)
    }

    fn converse(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        room: &dyn Room,
    ) -> Result<AgentResult, Error> {
        self.inner.converse(agent, prompt, opts, room)
    }

    fn await_release(&self, id: &str) -> Result<(), Error> {
        self.inner.await_release(id)
    }
}

/// The words of every account [`Accounting`] records.
pub const SAME_AS_BEFORE: &str = "The system behaves as before.";

/// An answer about each file git holds or does not ignore in the tree at `dir` ([`answers_about`]).
pub fn answers_for(dir: &str) -> serde_json::Value {
    let listed = [
        "--cached",
        "--others",
        "--exclude-standard",
        "--deduplicate",
    ];
    let files = git_out(dir, &[&["ls-files"], &listed[..]].concat());
    answers_about(files.lines())
}

/// An answer about each of `paths`, in the same words each: one that says what the file is for, which fits
/// whatever is on record of it.
pub fn answers_about<'p>(paths: impl IntoIterator<Item = &'p str>) -> serde_json::Value {
    let answer = |path| serde_json::json!({"path": path, "account": WHAT_IT_IS_FOR});
    paths.into_iter().map(answer).collect()
}

/// What [`answers_about`] says each file is for.
pub const WHAT_IT_IS_FOR: &str = "It holds a part of the work.";

/// The body of an `account` ([`piece_account`], [`closing_account`]) with an answer about each of `paths`
/// ([`answers_about`]).
pub fn with_answers(mut account: serde_json::Value, paths: &[&str]) -> serde_json::Value {
    account["account"]["files"] = answers_about(paths.iter().copied());
    account
}

/// The body of the account of the piece `unit` its writer records: `summary` in its words, and what
/// was asked and `not_done`.
pub fn piece_account(unit: &str, summary: &str, not_done: &str) -> serde_json::Value {
    serde_json::json!({
        "id": format!("account-{unit}"),
        "summary": summary,
        "account": {"of": "piece", "unit": unit, "not_done": not_done},
    })
}

/// The body of the closing account of the run `run` its check-in records: `summary` in its words, what
/// was planned, delivered and changed the same words each time.
pub fn closing_account(run: &str, summary: &str) -> serde_json::Value {
    serde_json::json!({
        "id": format!("closing-account-{run}"),
        "summary": summary,
        "account": {
            "of": "run",
            "run": run,
            "planned": "What was asked.",
            "delivered": "All of it.",
            "changed": "Nothing.",
        },
    })
}

/// [`rigger::conductor::run`] with a repo-less run's scratch root pinned under a temporary
/// directory that lives for the call. Without a repo the scratch root (and the shared gate
/// build-cache lock inside it) resolves relative to the current directory, and the test runner
/// runs a package's tests from that package's source directory, so an unpinned run writes
/// `.rigger/tmp` into the source tree. A run over a repo already resolves its scratch root from
/// the repo. Each writer records the account it owes ([`Accounting`]).
pub fn run_isolated(cfg: &Config, deps: &Deps) -> Result<RunState, Error> {
    isolated(cfg, deps, rigger::conductor::run)
}

/// `run` over `cfg` and `deps` with a repo-less run's scratch root pinned and each account recorded as
/// [`run_isolated`] does, for a test driving the run through another entry point.
pub fn isolated(
    cfg: &Config,
    deps: &Deps,
    run: impl FnOnce(&Config, &Deps) -> Result<RunState, Error>,
) -> Result<RunState, Error> {
    let driver = Accounting::of(deps.driver);
    let deps = &Deps {
        driver: &driver,
        store: deps.store,
        gates: deps.gates,
        repo: deps.repo.clone(),
        run_branch: deps.run_branch.clone(),
        grounder: deps.grounder,
        graph: deps.graph,
        criteria: deps.criteria.clone(),
        log: deps.log,
        check_emit: deps.check_emit,
        definition: deps.definition,
        spawn_markers: deps.spawn_markers,
        spawn_host: deps.spawn_host.clone(),
        code_store: deps.code_store,
        context: deps.context,
    };
    if !deps.repo.is_empty() {
        return run(cfg, deps);
    }
    let scratch = tempfile::tempdir().unwrap();
    let mut cfg = cfg.clone();
    cfg.workflow.defaults.workdir = scratch.path().to_str().unwrap().to_string();
    run(&cfg, deps)
}

/// The run branch a test's run over `repo` names ([`Deps::run_branch`]): the branch the checkout
/// holds when the deps are built, as `rigger run` names the branch it checked out; None without a
/// repo or on a detached HEAD.
pub fn branch_of(repo: &str) -> Option<String> {
    if repo.is_empty() {
        return None;
    }
    rigger::worktree::current_branch(repo).unwrap()
}

/// The conductor's interfaces for one run over `repo`: no grounder, no graph and no criteria.
pub fn bare_deps<'a>(
    store: &'a dyn EventStore,
    driver: &'a dyn AgentDriver,
    gates: &'a dyn gate::Runner,
    repo: &str,
) -> Deps<'a> {
    Deps {
        store,
        driver,
        gates,
        repo: repo.to_string(),
        run_branch: branch_of(repo),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        definition: &rigger::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    }
}

/// The base `m.rs` content the merge-break fixture starts from: six MARK-free lines so
/// `unit-a`'s top insert and `unit-b`'s bottom append land in NON-overlapping hunks that git
/// auto-merges cleanly (no conflict) into a tree carrying BOTH marks.
pub const MERGE_BREAK_BASE: &str = "l1\nl2\nl3\nl4\nl5\nl6\n";

/// A driver for the post-merge re-gate fixture (spec 12, unit 5): `unit-a` and `unit-b` are two
/// batch-mates with NO dependency between them, each editing the SAME file `m.rs`. `unit-a`
/// PREPENDS one `MARK` line, `unit-b` APPENDS one - so each unit's OWN tree carries exactly one
/// MARK (its gate passes in isolation), but the textual auto-merge combines both into a two-MARK
/// tree the gate REJECTS. Both writes are recomputed from the fixed base each attempt
/// (idempotent), so a remediation re-attempt never doubles a unit's own mark. A barrier makes
/// both worktrees branch from the SAME base commit (neither integrates before the other's branch
/// exists), which is what creates the unpredicted overlap. Reviewers answer through
/// [`review_or_adjudicate`].
pub struct MergeBreakDriver {
    pub repo: String,
}

impl AgentDriver for MergeBreakDriver {
    fn spawn(
        &self,
        _agent: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let unit = opts.id.split('/').next().unwrap_or_default();
        if !opts.id.contains("/implementer#") {
            return Ok(review_or_adjudicate(opts));
        }
        if !opts.dir.is_empty() {
            // Barrier: block until BOTH unit branches exist, so both worktrees were cut from the
            // SAME base commit (neither has integrated yet - an implementer runs strictly before
            // its unit's integrate).
            for _ in 0..400 {
                let n = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&self.repo)
                    .args(["branch", "--list", "rigger/u/*"])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).lines().count())
                    .unwrap_or(0);
                if n >= 2 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            // Idempotent per attempt: always the fixed base plus this unit's ONE mark.
            let content = if unit == "unit-a" {
                format!("MARK\n{MERGE_BREAK_BASE}")
            } else {
                format!("{MERGE_BREAK_BASE}MARK\n")
            };
            std::fs::write(Path::new(&opts.dir).join("m.rs"), content).unwrap();
        }
        Ok(AgentResult::default())
    }
}

/// Every event on `store`'s run stream, oldest first.
pub fn run_log(store: &dyn EventStore) -> Vec<Event> {
    store
        .read_stream(
            rigger::conductor::STREAM,
            0,
            rigger::eventstore::Direction::Forward,
        )
        .unwrap()
}

/// The replay key of lane 0's broken merge in a winning group of `s` entered at no boundary.
pub const LANE_0_BREAK_KEY: &str = "s/speculation-break#none#0";

/// The replay keys of `s`'s `UnitFailed` records, in log order, that two lost groups of `s` at
/// lane base 0 split by an operator's grant leave: each group's lost record, the second keyed by
/// the grant's position (`{entry}`).
pub const TWO_LOST_GROUPS_SPLIT_BY_A_GRANT: &[&str] =
    &["s/speculation-lost#none#0", "s/speculation-lost#{entry}#0"];

/// The replay keys of `s`'s `UnitFailed` records, in log order, that two winning groups of `s` at
/// lane base 0 split by a drained compensation leave: each group's broken lane 0, the second keyed
/// by the compensation's position (`{entry}`), around the unkeyed compensation (`""`).
pub const TWO_WINNING_GROUPS_SPLIT_BY_A_COMPENSATION: &[&str] =
    &[LANE_0_BREAK_KEY, "", "s/speculation-break#{entry}#0"];

/// An operator's grant, a re-entry boundary.
pub fn the_grant(e: &Event) -> bool {
    e.type_ == rigger::ledger::TYPE_UNIT_RESUMED
}

/// A drained compensation's `UnitFailed`, a re-entry boundary.
pub fn the_compensation(e: &Event) -> bool {
    e.type_ == rigger::ledger::TYPE_UNIT_FAILED
        && e.meta.contains_key(rigger::conductor::META_COMPENSATED)
}

/// The replay key of each `UnitFailed` record of `events`, in log order, `""` for an unkeyed one;
/// beside it `records` with `{entry}` filled by the position of the one event `boundary` picks
/// (`records` as written when `boundary` is `None`), and that position.
pub fn failed_keys_beside(
    events: &[Event],
    boundary: Option<fn(&Event) -> bool>,
    records: &[&str],
) -> (Vec<String>, Vec<String>, Option<String>) {
    let entry = boundary.map(|is_boundary| {
        let at: Vec<String> = events
            .iter()
            .filter(|e| is_boundary(e))
            .map(|e| e.position.to_string())
            .collect();
        assert_eq!(at.len(), 1, "premise: the log holds one re-entry boundary");
        at[0].clone()
    });
    let expected = records
        .iter()
        .map(|key| match &entry {
            Some(at) => key.replace("{entry}", at),
            None => key.to_string(),
        })
        .collect();
    let recorded = events
        .iter()
        .filter(|e| e.type_ == rigger::ledger::TYPE_UNIT_FAILED)
        .map(|e| {
            e.meta
                .get(rigger::conductor::META_REPLAY_KEY)
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    (recorded, expected, entry)
}
