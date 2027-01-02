//! A run's own moves of the run branch re-pin its definition, so the next launch reads none of
//! them as definition drift. `rigger run`'s launch hashes the checkout's definition and halts when
//! the hash differs from the run's pin ([`rigger::run_store::ensure_started_pinned`]); the
//! conductor re-pins after every move of the run branch that changes that definition. A unit's
//! merge is driven through the CLI in `tests/cli.rs`
//! (`a_run_that_lands_its_own_definition_edit_relaunches_without_drift`); the other three moves
//! (a red post-merge gate's rollback, a compensating revert and a producer's plan commits) need a
//! two-unit merge, a review verdict naming an integrated unit, or a producer's own commits, which
//! this file drives through `conductor::run` with real git and real gate commands.

use crate::common;

use common::fixtures::run_isolated as run;
use common::fixtures::{
    agent, git_commit_all, mk_stage, plan_stage, review_or_adjudicate, run_git,
    temp_git_project_with_commit, test_spawn_host, write_files, MergeBreakDriver, MERGE_BREAK_BASE,
};
use rigger::conductor::STREAM;
use rigger::conductor::{AgentDriver, AgentResult, Deps, Error, SpawnOpts};
use rigger::config::{AgentDef, Config, Gate, Stage, Workflow};
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, EventStore};
use rigger::gate::ExecRunner;
use rigger::run::workflow::workflows_of;
use rigger::run::{Definition, RunStart};
use rigger::wave::recorded_workflow;
use rigger_domain::agent::{HelperCopy, RunDefinition, SpawnHost};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The agent file a unit's implementer adds to the project's definition, as a unit whose change
/// edits an agent prompt does.
fn definition_edit(project: &str, unit: &str) -> String {
    let at = if project.is_empty() {
        String::new()
    } else {
        format!("{project}/")
    };
    format!("{at}.rigger/agents/{unit}-note.md")
}

/// What a unit's implementer writes into the definition: one fixed text, so a re-attempt writes
/// the same bytes.
const EDITED: &str = "---\nid: note\n---\nAdded by the unit.\n";

/// Two batch-mates that each add a MARK to `m.rs` ([`MergeBreakDriver`]) and each add its own
/// agent file, so whichever merges second lands a definition change the post-merge gate then
/// rolls back.
struct RolledBackDriver {
    marks: MergeBreakDriver,
}

impl AgentDriver for RolledBackDriver {
    fn spawn(
        &self,
        a: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let answer = self.marks.spawn(a, prompt, opts, emit)?;
        if opts.id.contains("/implementer#") && !opts.dir.is_empty() {
            let unit = opts.id.split('/').next().unwrap_or_default();
            write_files(
                Path::new(&opts.dir),
                &[(&definition_edit("", unit), EDITED)],
            );
        }
        Ok(answer)
    }
}

/// unit-a lands its own file and, on its first attempt only, an agent file; unit-b's adjudicator
/// approves unit-b and names unit-a as the defect source, so unit-a's landing is reverted and
/// unit-a re-lands without the definition change.
#[derive(Default)]
struct CompensatedDriver {
    edited: AtomicBool,
}

impl AgentDriver for CompensatedDriver {
    fn spawn(
        &self,
        _a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let unit = opts.id.split('/').next().unwrap_or_default();
        if opts.id.contains("/implementer#") {
            if !opts.dir.is_empty() {
                let dir = Path::new(&opts.dir);
                write_files(dir, &[(&format!("{unit}.rs"), "fn work() {}\n")]);
                if unit == "unit-a" && !self.edited.swap(true, Ordering::SeqCst) {
                    write_files(dir, &[(&definition_edit("", unit), EDITED)]);
                }
            }
            return Ok(AgentResult::default());
        }
        if unit == "unit-b" && opts.id.contains("/adjudicator#") {
            return Ok(AgentResult {
                output: r#"{"verdict":"approve","compensate":"unit-a"}"#.into(),
                ..Default::default()
            });
        }
        Ok(review_or_adjudicate(opts))
    }
}

/// A `plan` producer that writes `text` to `file` and commits it with its own git access on its
/// first spawn, the commit the conductor cherry-picks onto the run branch.
struct PlanCommitDriver {
    file: String,
    text: &'static str,
    committed: AtomicBool,
}

impl AgentDriver for PlanCommitDriver {
    fn spawn(
        &self,
        a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        if a.id == "planner" && !opts.dir.is_empty() && !self.committed.swap(true, Ordering::SeqCst)
        {
            let dir = Path::new(&opts.dir);
            write_files(dir, &[(&self.file, self.text)]);
            for args in [
                &["add", "-A"][..],
                &["commit", "-q", "-m", "amend the plan"],
            ] {
                run_git(dir, args);
            }
        }
        Ok(AgentResult {
            output: format!("{} ok", a.id),
            ..Default::default()
        })
    }
}

/// A host of the test's own, its one helper in a directory no shipped host keeps them in: none where
/// the copy there does not read.
fn helpers_of_the_double(root: &Path) -> Option<Vec<HelperCopy>> {
    let text = std::fs::read_to_string(root.join("doubles-own/helper.md")).ok()?;
    let copy = HelperCopy {
        name: "helper.md".into(),
        text,
        present: true,
    };
    (copy.text != UNREADABLE).then_some(vec![copy])
}

/// The helper copy [`helpers_of_the_double`] cannot read.
const UNREADABLE: &str = "no helper\n";

/// Each unit's implementer writes `text` to `file` in its tree; every review approves.
struct LandingDriver {
    file: &'static str,
    text: &'static str,
}

impl AgentDriver for LandingDriver {
    fn spawn(
        &self,
        _a: &AgentDef,
        _prompt: &str,
        opts: &SpawnOpts,
        _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        if opts.id.contains("/implementer#") {
            write_files(Path::new(&opts.dir), &[(self.file, self.text)]);
            return Ok(AgentResult::default());
        }
        Ok(review_or_adjudicate(opts))
    }
}

/// A `worker` stage gated by `g` and reviewed, needing `needs`.
fn unit(name: &str, needs: &[&str]) -> Stage {
    Stage {
        needs: needs.iter().map(|n| (*n).to_string()).collect(),
        ..mk_stage(name, "g")
    }
}

/// A config over `repo` declaring `agents`, the gate `g` running `gate` (re-run on the merged
/// tree) and `stages`, loaded from the project at `project`.
fn config(repo: &Path, project: &Path, agents: &[&str], gate: &str, stages: Vec<Stage>) -> Config {
    let mut cfg = Config {
        dir: project.to_str().unwrap().to_string(),
        ..Config::default()
    };
    cfg.workflow.defaults.workdir = common::isolated_workdir(repo);
    cfg.workflow.defaults.max_retries = 1;
    for id in agents {
        cfg.agents.insert((*id).into(), agent(id));
    }
    cfg.workflow.gates.insert(
        "g".into(),
        Gate {
            run: gate.into(),
            kind: "core".into(),
            inputs: Vec::new(),
            requires: Vec::new(),
            post_merge: true,
        },
    );
    for stage in stages {
        cfg.workflow.stages.insert(stage.name.clone(), stage);
    }
    cfg
}

/// The `(from, to)` hashes of each re-pin line the run logged, in order.
fn re_pins(said: Vec<String>) -> Vec<(String, String)> {
    said.iter()
        .filter_map(|line| line.split_once(" re-pinned run ")?.1.split_once(" from "))
        .filter_map(|(_, hashes)| hashes.split_once(" to "))
        .map(|(from, to)| (from.to_string(), to.to_string()))
        .collect()
}

/// Each row drives a run pinned to the definition its base commit holds through one move of the
/// run branch that changes that definition, then asks the launch's own decision whether the next
/// `rigger run` adopts the run or halts on drift. A rollback and a revert move the definition
/// back to one a landing moved it from, so each re-pins back to it; a plan commit lands a new one.
#[test]
fn a_run_branch_move_that_changes_the_definition_re_pins_the_run_so_its_next_launch_adopts_it() {
    struct Row {
        name: &'static str,
        project: &'static str,
        config: fn(&Path, &Path) -> Config,
        driver: fn(&Path) -> Box<dyn AgentDriver>,
        rolls_back: bool,
    }
    let rows = [
        Row {
            name: "a red post-merge gate's rollback",
            project: "",
            config: |repo, project| {
                config(
                    repo,
                    project,
                    &["worker", "lens", "judge"],
                    "c=$(grep -c MARK m.rs 2>/dev/null); c=${c:-0}; [ \"$c\" -le 1 ]",
                    vec![unit("unit-a", &[]), unit("unit-b", &[])],
                )
            },
            driver: |repo| {
                Box::new(RolledBackDriver {
                    marks: MergeBreakDriver {
                        repo: repo.to_str().unwrap().to_string(),
                    },
                })
            },
            rolls_back: true,
        },
        Row {
            name: "a compensating revert",
            project: "",
            config: |repo, project| {
                config(
                    repo,
                    project,
                    &["worker", "lens", "judge"],
                    "exit 0",
                    vec![unit("unit-a", &[]), unit("unit-b", &["unit-a"])],
                )
            },
            driver: |_| Box::new(CompensatedDriver::default()),
            rolls_back: true,
        },
        Row {
            name: "a producer's plan commit",
            project: "specs",
            config: |repo, project| {
                config(repo, project, &["planner"], "exit 0", vec![plan_stage()])
            },
            driver: |_| {
                Box::new(PlanCommitDriver {
                    file: definition_edit("specs", "plan"),
                    text: EDITED,
                    committed: AtomicBool::new(false),
                })
            },
            rolls_back: false,
        },
    ];
    for row in rows {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        let project = repo.join(row.project);
        let at = |rel: &str| {
            if row.project.is_empty() {
                rel.to_string()
            } else {
                format!("{}/{rel}", row.project)
            }
        };
        write_files(
            repo,
            &[
                ("m.rs", MERGE_BREAK_BASE),
                (
                    &at(".rigger/workflow.yml"),
                    "# the definition the run pins\n",
                ),
                (
                    &at(".rigger/agents/worker.md"),
                    "---\nid: worker\n---\nDo the unit.\n",
                ),
            ],
        );
        git_commit_all(repo, "the definition");
        let start = common::cli::definition_of(repo, &project);
        let store = Store::open(":memory:").unwrap();
        let RunStart::Ready(pinned) = rigger::run_store::ensure_started_pinned(
            &store,
            &[],
            start.as_str(),
            false,
            "",
            "",
            "",
        )
        .unwrap() else {
            panic!("{}: a first launch mints a run", row.name);
        };

        let said = Mutex::new(Vec::<String>::new());
        let log = |line: &str| said.lock().unwrap().push(line.to_string());
        let driver = (row.driver)(repo);
        let deps = Deps {
            store: &store,
            driver: driver.as_ref(),
            gates: &ExecRunner,
            run_branch: common::fixtures::branch_of(repo.to_str().unwrap()),
            repo: repo.to_str().unwrap().to_string(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &log,
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger_config::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: test_spawn_host(),
            code_store: None,
            context: None,
        };
        run(&(row.config)(repo, &project), &deps).unwrap();

        let repins = re_pins(said.into_inner().unwrap());
        let moved = if row.rolls_back {
            repins
                .iter()
                .enumerate()
                .any(|(i, (from, _))| repins[i + 1..].iter().any(|(_, to)| to == from))
        } else {
            repins.iter().any(|(from, _)| *from == start)
        };
        assert!(
            moved,
            "{}: the run's move re-pinned its definition; re-pins: {repins:?}",
            row.name
        );
        let now = common::cli::definition_of(repo, &project);
        assert_eq!(
            rigger::run_store::ensure_started_pinned(&store, &[], now.as_str(), false, "", "", "")
                .unwrap(),
            RunStart::Ready(pinned),
            "{}: the next launch adopts the run with no definition drift; re-pins: {repins:?}",
            row.name
        );
    }
}

/// A LANDING THAT CHANGES THE WORKFLOW IS ON THE RECORD (spec 220): given a run started under a
/// workflow, when the run itself lands a change of its definition, then the run reads the workflow
/// the checkout holds after it as the next one, and none where that workflow does not load, the
/// landing standing and the run re-pinned either way; a landing that leaves the stages as they were
/// adds none.
#[test]
fn a_run_that_lands_a_changed_workflow_reads_it_after_the_one_it_started_with() {
    const WORKFLOW: &str = "specs/.rigger/workflow.yml";
    const STARTED: &str = "stages:\n  plan: { agent: planner, produces: dag }\n";
    const LANDED: &str = "stages:\n  plan: { agent: planner, produces: dag }\n  \
                          build: { agent: worker, needs: [plan], gates: [g] }\n";
    let names = |names: &[&str]| Some(names.iter().map(ToString::to_string).collect::<Vec<_>>());
    // (what is landed, where, its text, the stages of each workflow read)
    let rows = [
        (
            "a workflow with one more stage",
            WORKFLOW.to_string(),
            LANDED,
            vec![names(&["plan"]), names(&["plan", "build"])],
        ),
        (
            "a workflow that does not load",
            WORKFLOW.to_string(),
            "stages: [\n",
            vec![names(&["plan"]), None],
        ),
        (
            "a prompt alone",
            definition_edit("specs", "plan"),
            EDITED,
            vec![names(&["plan"])],
        ),
    ];
    for (case, file, text, read) in rows {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        let project = repo.join("specs");
        let worker = "---\nid: worker\n---\nDo the unit.\n";
        write_files(
            repo,
            &[
                (WORKFLOW, STARTED),
                ("specs/.rigger/agents/worker.md", worker),
            ],
        );
        git_commit_all(repo, "the definition");
        let store = Store::open(":memory:").unwrap();
        let hash = common::cli::definition_of(repo, &project);
        let workflow = rigger::config_store::parse_workflow(STARTED).unwrap();
        let started = Definition {
            hash: &hash,
            workflow: &recorded_workflow(&workflow),
        };
        rigger::run_store::start_fresh(&store, &[], started, "", "", "").unwrap();
        let driver = PlanCommitDriver {
            file,
            text,
            committed: AtomicBool::new(false),
        };
        let deps = Deps {
            store: &store,
            driver: &driver,
            gates: &ExecRunner,
            run_branch: common::fixtures::branch_of(repo.to_str().unwrap()),
            repo: repo.to_str().unwrap().to_string(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &|_| {},
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger_config::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: test_spawn_host(),
            code_store: None,
            context: None,
        };
        let cfg = config(repo, &project, &["planner"], "exit 0", vec![plan_stage()]);
        run(&cfg, &deps).unwrap();

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let shown: Vec<Option<Vec<String>>> = workflows_of(&events)
            .into_iter()
            .map(|stages| Some(stages?.into_iter().map(|stage| stage.name).collect()))
            .collect();
        assert_eq!(shown, read, "{case}");
        let landed = common::cli::definition_of(repo, &project);
        assert_ne!(landed, hash, "{case}: the definition moved");
        let pin = rigger::run::effective_definition(&events);
        assert_eq!(pin, landed, "{case}: the pin");
    }
}

/// GIVEN a run whose host keeps its helpers in a directory of its own, WHEN a landing changes a file,
/// THEN a change of the host's own helper re-pins the run, one of another host's directory does not,
/// and a helper the host can no longer read leaves the pin and the run goes on.
#[test]
fn a_landing_re_pins_the_run_to_the_helpers_its_own_host_reads() {
    for (case, file, text, re_pins) in [
        (
            "the host's own helper",
            "doubles-own/helper.md",
            "changed\n",
            true,
        ),
        (
            "another host's helper",
            ".claude/agents/lookup.md",
            "changed\n",
            false,
        ),
        (
            "a helper that no longer reads",
            "doubles-own/helper.md",
            UNREADABLE,
            false,
        ),
    ] {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        write_files(
            repo,
            &[
                (".rigger/workflow.yml", "# the definition the run pins\n"),
                (
                    ".rigger/agents/worker.md",
                    "---\nid: worker\n---\nDo the unit.\n",
                ),
                ("doubles-own/helper.md", "as it was\n"),
            ],
        );
        git_commit_all(repo, "the definition");
        let held = || {
            let helpers = helpers_of_the_double(repo).unwrap();
            rigger::config_store::definition_hash(repo.to_str().unwrap(), &helpers).unwrap()
        };
        let started = held();
        let store = Store::open(":memory:").unwrap();
        rigger::run_store::ensure_started_pinned(&store, &[], started.as_str(), false, "", "", "")
            .unwrap();
        let driver = LandingDriver { file, text };
        let deps = Deps {
            store: &store,
            driver: &driver,
            gates: &ExecRunner,
            run_branch: common::fixtures::branch_of(repo.to_str().unwrap()),
            repo: repo.to_str().unwrap().to_string(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &|_| {},
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger_config::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: SpawnHost {
                read_helpers: helpers_of_the_double,
                ..test_spawn_host()
            },
            code_store: None,
            context: None,
        };
        let agents = ["worker", "lens", "judge"];
        let cfg = config(repo, repo, &agents, "exit 0", vec![unit("unit-a", &[])]);
        run(&cfg, &deps).unwrap();

        let landed = std::fs::read_to_string(repo.join(file)).unwrap();
        assert_eq!(landed, text, "{case}: the unit landed");
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let pin = rigger::run::effective_definition(&events);
        let expected = if re_pins { held() } else { started.clone() };
        assert_eq!(pin, expected, "{case}");
        assert_eq!(pin != started, re_pins, "{case}");
    }
}

/// A definition answering a next hash at each read, and recording what it is asked.
struct AskedDefinition {
    hashes: Mutex<Vec<Option<&'static str>>>,
    asked: Mutex<Vec<&'static str>>,
}

impl RunDefinition for AskedDefinition {
    fn hash(&self, _dir: &str, _helpers: &[HelperCopy]) -> Option<String> {
        self.asked.lock().unwrap().push("hash");
        self.hashes.lock().unwrap().remove(0).map(str::to_string)
    }

    fn workflow(&self, _dir: &str) -> Option<Workflow> {
        self.asked.lock().unwrap().push("workflow");
        None
    }
}

/// GIVEN a run pinned to a definition, WHEN it lands a unit, THEN the hash is read before the move
/// and after it, and the workflow only where both hashes were read.
#[test]
fn a_move_reads_the_workflow_only_where_the_hash_was_read_on_both_sides_of_it() {
    for (before, after, asked) in [
        (
            Some("pin"),
            Some("moved"),
            &["hash", "hash", "workflow"][..],
        ),
        (Some("pin"), None, &["hash", "hash"]),
        (None, Some("moved"), &["hash", "hash"]),
    ] {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        let store = Store::open(":memory:").unwrap();
        rigger::run_store::ensure_started_pinned(&store, &[], "pin", false, "", "", "").unwrap();
        let driver = LandingDriver {
            file: "unit-a.rs",
            text: "fn work() {}\n",
        };
        let definition = AskedDefinition {
            hashes: Mutex::new(vec![before, after]),
            asked: Mutex::default(),
        };
        let deps = Deps {
            definition: &definition,
            ..common::fixtures::bare_deps(&store, &driver, &ExecRunner, repo.to_str().unwrap())
        };
        let agents = ["worker", "lens", "judge"];
        let cfg = config(repo, repo, &agents, "exit 0", vec![unit("unit-a", &[])]);
        run(&cfg, &deps).unwrap();
        assert_eq!(
            *definition.asked.lock().unwrap(),
            asked,
            "{before:?} then {after:?}"
        );
    }
}
