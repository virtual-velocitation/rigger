use crate::*;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use rigger::blocker;
use rigger::budget::BuildBudget;
use rigger::canary;
use rigger::canary_store;
use rigger::community;
use rigger::conductor::{self, Deps};
use rigger::config;
use rigger::config_store::{self, definition_hash};
use rigger::console;
use rigger::contextgraph::{
    self, fold_clause, fold_loss_clause, not_folded,
    sqlite::{Projector, PruneStats, RebuildLock},
    ContextGraph, Located, OpenGraph, RecordFold,
};
use rigger::dash;
use rigger::driver::cli;
use rigger::driver::replay::{reclaim_spawn_registered_scratch, ReplayDriver};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::{
    sqlite::{is_the_logs_archive, PairFile, Store},
    Direction, Event, EventStore, ExpectedRevision, Filter, Position,
};
use rigger::gate::{
    BuildEnv, ExecRunner, Gate, GateRequirements, GateResult, ProbeFault, Runner, STORE_FENCE_ENV,
};
use rigger::grounder::Grounder;
use rigger::instructions;
use rigger::ledger::{self, HandOver, RunState};
use rigger::lockfile::HeldLock;
use rigger::metrics::{self, Metrics};
use rigger::playbooks::fnv1a_64;
use rigger::reap::reap_then_remove_dir;
use rigger::run as runscope;
use rigger::run::list::Archive;
use rigger::run::stamp::{owned, CloneId, Stamp, ORCHESTRATOR_ENV};
use rigger::run_store as runscope_store;
use rigger::sidecar::{PeerDecision, Sidecar};
use rigger::spawn::{SpawnEvent, CONN_ENV};
use rigger::worktree::{RunBranchSetup, Worktree};
use rigger::{hooks, mcpserver, playbooks, progress, spawn, spawn_store, spec, subprocess, watch};
use rigger_worktree_git::discover::{discover, rev_parse, Location, Repository};

use rigger::config::{INSTRUCTIONS_DIR, RIGGER_DIR, WORKFLOW_FILE};
use rigger::prompt_surface::GREP_GUARD_MESSAGE;

mod critique;
mod dashboard;
mod eval;
mod gate_verb;
mod graph;
mod guard;
mod hold;
mod hygiene;
mod listen;
mod merged;
mod observe;
mod onto;
mod prime;
mod relaunch;
mod run;
mod say;
mod setup;
mod talk;
mod validate;
pub(crate) use critique::*;
pub(crate) use dashboard::*;
pub(crate) use eval::*;
pub(crate) use gate_verb::*;
pub(crate) use graph::*;
pub(crate) use guard::*;
pub(crate) use hold::*;
pub(crate) use hygiene::*;
pub(crate) use listen::cmd_listen;
pub(crate) use merged::{on_record, Landings};
pub(crate) use observe::*;
use onto::{moved_from, IfMoved};
pub(crate) use prime::*;
pub(crate) use relaunch::{check_point, relaunch_a_dead_driver, CheckPoint};
use relaunch::{relaunch_at_login, relaunch_if_released, what_sets_going, KeptRecord};
pub(crate) use run::*;
pub(crate) use say::cmd_say;
use say::{untold_messages_in_time, Bell};
pub(crate) use setup::*;
pub(crate) use validate::*;

/// The breadcrumb file, under [`RIGGER_DIR`], where `rigger run` records the URL of the
/// dashboard it auto-started (spec 19b, unit 1), so `rigger status` - a separate process -
/// can surface it. Read-only discoverability: the file outlives a finished run, and the next
/// run that starts a dash overwrites it.
const DASH_URL_FILE: &str = "dash.url";

/// The per-project dash marker file, under [`RIGGER_DIR`] alongside [`DASH_URL_FILE`]: the
/// port + pid of a dashboard serving this project (a [`dash::DashMarker`]). `rigger status`
/// and `rigger watch` read it to probe a recorded dash. `rigger run` writes it when it starts
/// its dash and removes it when it reaps that dash, so an absent file is the ordinary state
/// between runs and under a dash opt-out.
const DASH_MARKER_FILE: &str = "dash.marker";

/// The per-project breadcrumb, under [`RIGGER_DIR`], naming the run id whose OWN drive most
/// recently attempted a dash start (spec 69, round-8 fix for
/// adv-u69c1r7-mint-order-bug-is-structural-not-a-coverage-gap). Written by
/// [`record_dash_attempt`] on EVERY [`start_run_dashboard`] call that is not itself suppressed
/// by the opt-out - regardless of whether that attempt started a dash or failed - because both
/// outcomes mean the same thing for this breadcrumb's purpose: THIS run's own drive just vouched
/// for the dash, so a probe that later finds it dead is this run's concern to report, not a
/// maybe-inherited artifact.
///
/// This exists because [`watch::WatchInputs::dash_breadcrumb_written_at`] /
/// [`watch::WatchInputs::run_started_at`]'s wall-clock `written < started` comparison, though
/// empirically correct against the real call order in `rigger run` (RunStarted mints via
/// [`enforce_definition_pin`] / [`fresh_run_if_requested`] BEFORE the dash-start call in the
/// very same function - never the other way around, verified against the compiled binary,
/// not merely read from source), is still reasoning about ORDER to infer OWNERSHIP - exactly the
/// kind of proxy round 3-7's own reject history shows is easy to get backwards (round 7's own
/// review asserted the opposite order from what the binary actually does). This breadcrumb
/// replaces that inference with the fact itself for the common case: an EXPLICIT run-id match,
/// immune to clock skew or a future refactor that reorders the mint relative to the dash-start
/// call. It only ever WIDENS reporting (see `detect`'s `breadcrumb_predates_this_run`): a match
/// forces reporting regardless of what the timestamps say; a miss (absent file, or one naming an
/// older/different run - including every existing seeded-event test, which never calls the real
/// dash-start path at all and so never writes this file) falls back to the pre-existing
/// timestamp comparison unchanged, so no established suppression regresses.
const DASH_ATTEMPT_FILE: &str = "dash.attempt";

/// The tracked file under `.rigger/` that carries the durable project identity (spec 09,
/// Gap 20): one trimmed line committed to git, so the identity survives directory renames
/// and machine moves instead of tracking the volatile directory basename.
const PROJECT_ID_FILE: &str = "project.id";

/// The per-machine file under `.rigger/` that names the project's record ([`store_conn_file`]).
const STORE_CONN: &str = "store.conn";

/// The file name of an embedded event log, wherever it lies.
pub(crate) const EVENT_LOG: &str = "events.db";

/// The shared branch every run drove in the operator's checkout before a run drove its spec's
/// own item ([`ledger::item_branch`]) in a tree of its own. No start drives it, and a start
/// refuses while it exists ([`refuse_while_the_shared_run_branch_exists`]). A reporting surface
/// that asks [`run_branch_at`] is answered it where the repository does not hold the current
/// run's item.
const RUN_BRANCH: &str = "rigger-run";

/// The branch a reporting surface names for the current run of `events`: that run's item
/// ([`conductor::current_run_item`]) where `repo` holds it, else [`RUN_BRANCH`] - with no path,
/// no repository there, a read git cannot answer, or no such branch.
fn run_branch_at(repo: Option<&str>, events: &[Event]) -> String {
    let item = conductor::current_run_item(events);
    match repo {
        Some(repo) if rigger::worktree::branch_exists(repo, &item) => item,
        _ => RUN_BRANCH.to_string(),
    }
}

/// The default ref a run's item is cut from when `rigger run` is not given `--base`, and ONLY
/// when the item does not exist yet - once the item exists it is reused as the run's anchor and
/// the base is not consulted (see [`Worktree::planned_run_branch_setup`]). If this default does
/// not resolve (a repo with no remote, a `master`-default repo, or a pre-fetch clone) the item is
/// cut from the current HEAD instead, so isolation is still established, and the run records the
/// branch checked out there as its base ([`recorded_run_base`]).
const DEFAULT_BASE_REF: &str = "origin/main";

/// Where `rigger docs` writes the rendered handbook discipline chapter, relative to the
/// project root. It lives beside the other handbook chapters and is drift-checked against
/// a fresh render (spec 20, unit 2). The single source of this path.
const HANDBOOK_DISCIPLINE_REL: &str = "docs/handbook/using-rigger.md";

/// Where `rigger docs` writes the rendered planning field guide handbook page, relative to
/// the project root (spec 66, criterion 2): the failure-catalog companion to
/// `authoring-loops.md`'s shape rules, cross-linked from there. Drift-checked the same way
/// as [`HANDBOOK_DISCIPLINE_REL`]. The single source of this path.
const PLANNING_FIELD_GUIDE_REL: &str = "docs/handbook/planning-field-guide.md";

/// One [`HANDBOOK_PAGES`] entry: the page's committed rel path and the body that renders its
/// fresh content. Named so [`rendered_docs`] reads as "a rel path and a body", not an inline
/// tuple type.
type HandbookPageEntry = (&'static str, rigger::docs::DocBody);

/// Every handbook page `rigger docs` renders and the docs-drift gate checks, OUTSIDE the
/// skill registry (these are handbook chapters, not installable skills - see
/// [`rigger::docs::skill_registry`] for those). [`rendered_docs`] walks this ONE list, in
/// this order, for both the write and the check, so adding a page here is the only step
/// needed to render and drift-check it (spec 66, criterion 2: generalizes the formerly-single-page
/// mechanism, mirroring the registry's "one enumeration every surface walks" shape).
const HANDBOOK_PAGES: &[HandbookPageEntry] = &[
    (
        HANDBOOK_DISCIPLINE_REL,
        rigger::docs::DocBody::Rendered(rigger::docs::render_handbook_discipline),
    ),
    (
        PLANNING_FIELD_GUIDE_REL,
        rigger::docs::DocBody::Static(rigger::docs::PLANNING_FIELD_GUIDE_BODY),
    ),
];

/// The default location this repo keeps its specs, surfaced in the rendered discipline as
/// a project specific a repo overlay (spec 20, unit 3) can override without editing the
/// shared discipline source.
const DEFAULT_SPECS_LOCATION: &str = "specs/";

type Res = Result<(), Box<dyn std::error::Error>>;

/// The build-provenance identifier (a git commit/describe id) that `build.rs` embeds at
/// compile time, so a running binary can report WHICH source it was built from. Always
/// non-empty (the build script falls back to a sentinel outside a git checkout). This is the
/// single authority for the value: the workflow-drift diagnostic reads the SAME const to name
/// which side is stale, rather than re-deriving provenance a second way.
const BUILD_PROVENANCE: &str = env!("RIGGER_BUILD_PROVENANCE");

/// The version `go-gitsemver` derives for the built commit under the committed
/// `go-gitsemver.yml` (spec 74): `FullSemVer` with `ShortSha` folded into its build
/// metadata, embedded by `build.rs` at COMPILE time (the binary never invokes the tool,
/// or git, again at runtime - see `build/gitsemver.rs`, the single derivation seam
/// shared with its test). Falls back to the bare crate semver plus an explicit
/// `+unversioned` marker whenever `go-gitsemver` could not run: never fabricated, never
/// a failed build.
const GITSEMVER_VERSION: &str = env!("RIGGER_GITSEMVER_VERSION");

/// The one-line version identity: the derived semver plus the embedded build provenance.
/// Sole source of the version string, so `rigger version` and `rigger --version` cannot
/// drift.
fn version_line() -> String {
    format!("rigger {} (build {})", GITSEMVER_VERSION, BUILD_PROVENANCE)
}

/// Which event-store backend a run uses (§10): `sqlite` is the embedded default;
/// `kurrentdb` is the server backend, compiled into every build (spec 47) and
/// selected at runtime by `--eventstore kurrentdb`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StoreKind {
    Sqlite,
    KurrentDb,
}

/// `rigger run`'s opt-in to a login entry that relaunches the run ([`RunArgs::relaunch_at_login`]).
const RELAUNCH_AT_LOGIN_FLAG: &str = "--relaunch-at-login";
/// What a login entry runs `rigger run` with, before the project root ([`RunArgs::at_login`]).
const AT_LOGIN_FLAG: &str = "--at-login";

/// The parsed flags of `run`: which event store, the connection string for the server backend, the
/// positional spec path, and whether to force a fresh run.
#[derive(Default)]
struct RunArgs {
    store: Option<StoreKind>,
    conn: Option<String>,
    spec: Option<String>,
    /// `--fresh`: begin a NEW run for the spec's criteria even when the latest run in the
    /// store already matches them (which `ensure_started` would otherwise adopt). The
    /// evented recovery from a run wedged in a terminal state - e.g. a plan-critique
    /// escalation - whose spec is unchanged; see [`rigger::run_store::begin`].
    fresh: bool,
    /// `--rebase-definition` (spec 13, unit 1): on a live run whose definition, read from its
    /// item's tree in a repository, drifted from the hash pinned at start, record the
    /// supersession (old hash, new hash) and continue on the new definition, instead of HALTING
    /// loudly. The operator's explicit "I meant to edit the definition mid-campaign" escape.
    rebase_definition: bool,
    /// `--base <ref>` (spec 18, criterion 6): the run-branch base the run anchors on. `None`
    /// when the flag is absent, so the effective base resolves (via [`resolve_run_base`]) to
    /// the `RIGGER_BASE` env override or the load-bearing [`DEFAULT_BASE_REF`] (`origin/main`)
    /// - the default stays unchanged; what the run records as its base is [`recorded_run_base`]'s.
    base: Option<String>,
    /// `--adopt <run>`: the run this start must adopt, and no other. The background relaunch of a
    /// run whose driver died ([`relaunch`]) passes it, so a relaunch whose run is gone, or would be
    /// minted anew, refuses before it appends anything instead of driving another run.
    adopt: Option<String>,
    /// `--relaunch-at-login`: the user's opt-in to a login entry ([`rigger::login_start`]) that
    /// relaunches this run when the machine went down while its driver held the step lock.
    relaunch_at_login: bool,
    /// `--at-login <root>`: what a login entry runs, alone: relaunch the run of the project at
    /// `<root>` whose driver died, or remove the entry when no such run is owed there.
    at_login: Option<String>,
}

/// The backend an `--eventstore` flag's `value` names, for `verb`'s flag parser: `rigger run`'s
/// and `rigger critique`'s, which select their store the same way.
fn eventstore_flag(
    value: Option<&String>,
    verb: &str,
) -> Result<StoreKind, Box<dyn std::error::Error>> {
    match value.map(String::as_str) {
        Some("sqlite") => Ok(StoreKind::Sqlite),
        Some("kurrentdb") => Ok(StoreKind::KurrentDb),
        other => {
            Err(format!("{verb}: --eventstore expects sqlite|kurrentdb, got {other:?}").into())
        }
    }
}

/// The connection url a `--conn` flag's `value` carries, for `verb`'s flag parser.
fn conn_flag(value: Option<&String>, verb: &str) -> Result<String, Box<dyn std::error::Error>> {
    value
        .cloned()
        .ok_or_else(|| format!("{verb}: --conn expects a connection url").into())
}

/// One argument of `verb`'s argv that none of its flag arms claimed, under the single-positional
/// spec rule every spec-taking verb's parser shares (`rigger run` and `rigger critique`): a `--` argument is an unknown flag, the first positional is the spec path, and a
/// second positional is refused.
fn spec_positional(
    arg: &str,
    spec: &mut Option<String>,
    verb: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if arg.starts_with("--") {
        return Err(format!("{verb}: unknown flag {arg:?}").into());
    }
    if spec.is_some() {
        return Err(format!("{verb}: unexpected second positional argument {arg:?}").into());
    }
    *spec = Some(arg.to_string());
    Ok(())
}

/// Parse `rigger run`'s flags: `--fresh`, `--rebase-definition`, `--eventstore
/// <sqlite|kurrentdb>`, `--conn <url>`, `--base <ref>` (the run-branch base, spec 18
/// criterion 6), `--adopt <run>`, `--relaunch-at-login`, and a single positional spec path; or
/// `--at-login <root>` alone. Unknown flags, a second positional, `--adopt` beside `--fresh`,
/// which mints rather than adopts, and `--at-login` beside any other argument are rejected (§10).
fn parse_run_args(args: &[String]) -> Result<RunArgs, Box<dyn std::error::Error>> {
    let mut store = None;
    let mut conn = None;
    let mut spec = None;
    let mut fresh = false;
    let mut rebase_definition = false;
    let mut base = None;
    let mut adopt = None;
    let mut relaunch_at_login = false;
    let mut at_login = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--fresh" => fresh = true,
            RELAUNCH_AT_LOGIN_FLAG => relaunch_at_login = true,
            AT_LOGIN_FLAG => {
                i += 1;
                at_login = match args.get(i) {
                    Some(root) => Some(root.clone()),
                    None => {
                        return Err(format!("run: {AT_LOGIN_FLAG} expects a project root").into())
                    }
                };
            }
            "--adopt" => {
                i += 1;
                adopt = match args.get(i) {
                    Some(run) => Some(run.clone()),
                    None => return Err("run: --adopt expects a run id".into()),
                };
            }
            "--rebase-definition" => rebase_definition = true,
            "--base" => {
                i += 1;
                base = match args.get(i) {
                    Some(r) => Some(r.clone()),
                    None => return Err("run: --base expects a ref".into()),
                };
            }
            "--eventstore" => {
                i += 1;
                store = Some(eventstore_flag(args.get(i), "run")?);
            }
            "--conn" => {
                i += 1;
                conn = Some(conn_flag(args.get(i), "run")?);
            }
            other => spec_positional(other, &mut spec, "run")?,
        }
        i += 1;
    }
    if fresh && adopt.is_some() {
        return Err(
            "run: --adopt names the run to adopt, --fresh begins a new one; pass one".into(),
        );
    }
    if at_login.is_some() && args.len() != 2 {
        return Err(format!(
            "run: {AT_LOGIN_FLAG} <root> is what a login entry runs, and takes no other argument"
        )
        .into());
    }
    Ok(RunArgs {
        store,
        conn,
        spec,
        fresh,
        rebase_definition,
        base,
        adopt,
        relaunch_at_login,
        at_login,
    })
}

/// Resolve the effective run-branch base for a run entry (spec 18, criterion 6), and
/// whether it was chosen explicitly. Precedence: an explicit `--base <ref>` on the argv
/// (`argv_base`), then the `RIGGER_BASE` environment override (`env_base`), then the
/// load-bearing [`DEFAULT_BASE_REF`]
/// (`origin/main`). An empty override is treated as unset so a run never anchors on "".
/// The bool is `true` when the base came from the flag or the env: an operator's chosen base is
/// recorded as it is ([`recorded_run_base`]), carried to a relaunch, and warned of when it is
/// ignored because the run branch already exists.
fn resolve_run_base(argv_base: Option<&str>, env_base: Option<&str>) -> (String, bool) {
    let chosen = argv_base
        .filter(|s| !s.is_empty())
        .or_else(|| env_base.filter(|s| !s.is_empty()));
    match chosen {
        Some(b) => (b.to_string(), true),
        None => (DEFAULT_BASE_REF.to_string(), false),
    }
}

/// The base a start records on the run it mints, which its hand-over names and its landing is judged
/// on: `base`, the ref [`resolve_run_base`] answered. Where that was not `chosen` and does not
/// resolve in `repo`, the main checkout, it is the branch checked out there, whose tip the run is then cut
/// from; a checkout on no branch, or on an item ([`ledger::names_an_item`]), records `base` still.
fn recorded_run_base(repo: &str, base: &str, chosen: bool) -> String {
    let stands = chosen || repo.is_empty() || rigger::worktree::ref_resolves(repo, base);
    let on = || rigger::worktree::current_branch(repo).ok().flatten();
    (!stands)
        .then(on)
        .flatten()
        .filter(|branch| !ledger::names_an_item(branch))
        .unwrap_or_else(|| base.to_string())
}

/// How a person lands the work of a done run whose recorded base is `base`, read off the repository
/// at `repo`: by a pull request where it has a remote, and where it has none by a merge, into `base`
/// when that is a local branch. A repository git cannot be asked about is offered the pull request.
fn hand_over(repo: &str, base: &str) -> HandOver {
    match rigger::worktree::has_remote(repo) {
        Ok(true) | Err(_) => HandOver::PullRequest,
        Ok(false) if rigger::worktree::branch_exists(repo, base) => HandOver::Merge,
        Ok(false) => HandOver::MergeAlone,
    }
}

/// Which event-log backend a command resolves to (§48, "one resolution authority"): the
/// embedded sqlite default, or the server backend addressed by a connection string. Produced
/// by [`store_selection`] (which owns the precedence among the configuration sources) and
/// consumed by [`resolve_store`] (which owns the construction) and the courier locator
/// [`require_store_dir`] (which needs to know whether a local `events.db` is even required).
#[derive(Clone, Debug, PartialEq, Eq)]
enum StoreSelection {
    /// The embedded sqlite event log. Its store is the file the caller resolves; the isolated
    /// replay store and the local identity migration are sqlite by construction and pass this.
    Sqlite,
    /// The server backend, addressed by this verbatim connection string.
    Server(String),
}

impl StoreSelection {
    /// Whether this selection is the embedded sqlite backend (whose store is a local file).
    fn is_sqlite(&self) -> bool {
        matches!(self, StoreSelection::Sqlite)
    }

    /// Whether this selection is the embedded sqlite backend and its log file at `path` does not
    /// exist yet: a project with no run recorded, whose file a store open would create. Asked
    /// before any open, so a read never makes the file. A path that cannot be looked at is not
    /// absent: the open that follows fails and says why.
    fn log_absent(&self, path: &str) -> bool {
        self.is_sqlite() && matches!(Path::new(path).try_exists(), Ok(false))
    }

    /// What a store open under this selection opens for the log file at `path`: `path` itself,
    /// unless that is an embedded log whose file does not exist yet ([`Self::log_absent`]), which
    /// is read as the empty in-memory log it is, so the open never makes the file.
    fn log_file<'p>(&self, path: &'p str) -> &'p str {
        if self.log_absent(path) {
            ":memory:"
        } else {
            path
        }
    }

    /// The environment that hands this selection to a child rigger process: a server's
    /// connection string as [`CONN_ENV`], the rung of [`store_selection`] that outranks the
    /// secret file and the configured store, so the child resolves the same server whichever
    /// rung selected it here; nothing for sqlite, whose child resolves through configuration.
    fn handed_env(&self) -> Vec<(String, String)> {
        match self {
            StoreSelection::Sqlite => Vec::new(),
            StoreSelection::Server(conn) => vec![(CONN_ENV.to_string(), conn.clone())],
        }
    }
}

/// The run's report sink ([`conductor::Deps::log`]) at this composition root: one line to stderr.
pub(crate) fn stderr_line(line: &str) {
    rigger::whole_line::say(format_args!("{line}"));
}

/// Open the embedded sqlite event log at `path`. This is the ONE sqlite event-log constructor
/// (§48, the single authority): [`resolve_store`] boxes it as the interface for every command, and
/// the local identity migration - which needs the concrete [`Store`] for its stream-rename
/// maintenance - constructs through here too, so the sqlite backend is built at exactly one
/// call site. The structural test in `tests/store_resolution.rs` pins that.
fn open_sqlite_store(path: &str) -> Result<Store, Box<dyn std::error::Error>> {
    Ok(Store::open(path)?)
}

/// Open the `graph.db` of `store` for write, under `project` (spec 124, WIRING): the one open
/// that may write to a graph file, making it where none stands ([`Projector::open`]), with the
/// catch-up wiring installed. Its log ([`Projector::with_log`]) is the store `selection` resolves
/// for this location's record ([`StoreLocation::record_in`], [`resolve_store`]), scoped to `project`
/// ([`Namespaced::owning`]), opened at the projector's first catch-up and held for its life; an
/// embedded log whose file does not exist yet is read as the empty one it is
/// ([`StoreSelection::log_file`]), so no open makes `events.db`; the identity it records of that
/// log ([`Projector::with_store_identity`]) is the store's own ([`store_identity`]), the embedded
/// log's path or a digest of the server's endpoint.
fn open_graph_for_write(
    store: &StoreLocation,
    project: &str,
    selection: &StoreSelection,
) -> Result<Projector, contextgraph::Error> {
    let graph_db = store.file("graph.db");
    let (selection, events_db) = (selection.clone(), store.record_in(&store.absolute_dir()));
    let store = store_identity(&selection, events_db.clone()).log_identity();
    let scope = project.to_string();
    let log = move || {
        resolve_store(&selection, selection.log_file(&events_db))
            .map(|store| {
                std::sync::Arc::new(Namespaced::owning(std::sync::Arc::from(store), &scope))
                    as std::sync::Arc<dyn EventStore>
            })
            .map_err(|e| contextgraph::Error(e.to_string()))
    };
    Ok(Projector::open(&graph_db, project)?
        .with_log(log)
        .with_store_identity(store))
}

/// Open the `graph.db` of `store` for write ([`open_graph_for_write`], under `selection`) for
/// `command`, whose answer depends on the fold (spec 101): a file that says it owes its rebuild -
/// folded under an older fold rule, never for the mark an older binary's lost fold left beside it
/// (spec 124, THE MARK) - is refused at once, naming `rigger setup` - the one command that
/// rebuilds it - never waited on, rebuilt or folded into here. The open itself writes nothing to
/// such a file.
fn open_graph(
    store: &StoreLocation,
    project: &str,
    selection: &StoreSelection,
    command: &str,
) -> Result<Projector, Box<dyn std::error::Error>> {
    let graph = open_graph_for_write(store, project, selection)?;
    if graph.rebuild_owed()? {
        return Err(contextgraph::rebuild_owed_refusal(command).into());
    }
    Ok(graph)
}

/// The project's `graph.db` as a read-only surface opens it: none when no file stands - checked
/// BEFORE opening anything, because `Projector::open` creates a missing file, and a read-only
/// surface must never have that side effect - and none when the file does not open. The open
/// writes nothing to a file that owes its rebuild.
fn standing_graph(graph_db: &str, project: &str) -> Option<Projector> {
    if !Path::new(graph_db).exists() {
        return None;
    }
    Projector::open(graph_db, project).ok()
}

/// What a read-only surface (graph inspection, `rigger validate`, the dashboard) says when this
/// project's `graph.db` owes its rebuild (spec 101): it answers from the projection as it stands,
/// and names the command that pays the rebuild. `None` when there is no file (never creating
/// one), when it owes nothing, or when it cannot be read.
fn graph_rebuild_owed_note(graph_db: &str, project: &str) -> Option<String> {
    rebuild_owed_note_of(&standing_graph(graph_db, project)?)
}

/// [`graph_rebuild_owed_note`] for a `graph.db` already open.
fn rebuild_owed_note_of(graph: &Projector) -> Option<String> {
    graph.rebuild_owed().ok()?.then(|| {
        format!(
            "note: {} - until then the context graph answers as it stands",
            contextgraph::REBUILD_OWED
        )
    })
}

/// What `rigger validate` says, after any owed note ([`graph_rebuild_owed_note`]), when this
/// project's `graph.db` records events passed over (spec 124, CATCH-UP LINES): how many, by cause
/// ([`Projector::passed_over`]), and that a rebuild under a later fold rule retries them. `None`
/// when there is no file (never creating one), when it passed nothing over - a file without the
/// `passed_over` table included - or when it cannot be read.
fn graph_passed_over_note(graph_db: &str, project: &str) -> Option<String> {
    let passed = standing_graph(graph_db, project)?.passed_over().ok()?;
    passed_over_by_cause(&passed).map(|by_cause| {
        format!(
            "note: graph.db passed over {} event(s) {by_cause}; {PASSED_OVER_RETRIED}",
            passed.total()
        )
    })
}

/// How many events a `graph.db` passed over, by cause (spec 124, CATCH-UP LINES), as `rigger
/// setup`'s passed-over line and `rigger validate`'s note ([`graph_passed_over_note`]) both spell
/// it; `None` when it passed none over, so neither line is printed.
fn passed_over_by_cause(passed: &contextgraph::sqlite::PassedOver) -> Option<String> {
    (passed.total() > 0).then(|| format!("({} rejected payload(s))", passed.rejected))
}

/// What `rigger setup`'s passed-over line and `rigger validate`'s note ([`graph_passed_over_note`])
/// both end by saying of the events a `graph.db` passed over (spec 124, CATCH-UP LINES).
const PASSED_OVER_RETRIED: &str = "a rebuild under a later fold rule retries them";

/// Open this project's `graph.db` for a read-only inspection: it answers from the projection as
/// it stands, saying on stderr first when that projection owes its rebuild
/// ([`graph_rebuild_owed_note`]), from the one open it answers with. The open writes nothing to
/// such a file.
fn open_graph_to_read(
    graph_db: &str,
    project: &str,
) -> Result<Projector, Box<dyn std::error::Error>> {
    let (graph, note) = graph_to_read(graph_db, project, Projector::open)?;
    if let Some(note) = note {
        rigger::whole_line::say(format_args!("{note}"));
    }
    Ok(graph)
}

/// The `graph.db` at `graph_db` a read answers from, opened once through `open`, and the
/// owed-rebuild note ([`rebuild_owed_note_of`]) that same open gives: none for a file the open
/// created.
fn graph_to_read<E>(
    graph_db: &str,
    project: &str,
    open: impl FnOnce(&str, &str) -> Result<Projector, E>,
) -> Result<(Projector, Option<String>), E> {
    let existed = Path::new(graph_db).exists();
    let graph = open(graph_db, project)?;
    let note = existed.then(|| rebuild_owed_note_of(&graph)).flatten();
    Ok((graph, note))
}

/// The [`CONN_ENV`] connection string from the environment, treating an empty value as unset so
/// a stray `KURRENTDB_CONN=` never selects the server with no address.
fn env_conn() -> Option<String> {
    std::env::var(CONN_ENV).ok().filter(|s| !s.is_empty())
}

/// The record the per-machine file `store.conn` names.
enum NamedRecord {
    /// A server, by its connection string, credentials included.
    Server(String),
    /// An embedded log on this machine, by the whole path of its file.
    Local(String),
}

/// What a `store.conn` line opens with where the rest of it is the path of an embedded log.
const LOCAL_RECORD: &str = "sqlite:";

/// The record the per-machine file `<rigger_dir>/store.conn` names (§48 rung 3), treating an ABSENT
/// file (or a blank one) as unset - `Ok(None)`, "no opinion", so the resolver falls through to the
/// next rung. One line: a server's full connection string, credentials included - the gitignored
/// developer-box fallback for a machine where exporting the env var every shell is friction - or
/// [`LOCAL_RECORD`] and the path of an embedded log, which several clones of the project on this
/// machine may name ([`refuse_unless_one_record`]). This is the READ that positions the secret file in the precedence chain (between the
/// environment and the committed config); the SECRETS criterion layers the `.gitignore` pattern, the
/// world-readable-permission warning, and connection-string redaction ONTO this one reader rather
/// than adding a second parallel one.
///
/// A PRESENT-but-unreadable file (a permission or IO fault, distinct from a genuinely absent one)
/// surfaces LOUDLY as an error, never collapsing into the same `None` an absent file returns - the
/// exact NotFound-vs-other split [`config_store::read_store_config`] makes one rung down
/// (d-u2-config-unreadable-loud / d-u2-conn-file-unreadable-loud). Swallowing it (the old
/// `read_to_string(...).ok()`) let an unreadable secret file fall silently through to the sqlite
/// default: a courier on a server-pinning box whose `store.conn` it cannot read - the different-user
/// / permission edge §48 explicitly contemplates - would self-report to LOCAL sqlite while the
/// conductor uses the server, fracturing the run's state across two stores.
fn store_conn_file(rigger_dir: &Path) -> Result<Option<NamedRecord>, Box<dyn std::error::Error>> {
    let path = rigger_dir.join(STORE_CONN);
    match std::fs::read_to_string(&path) {
        Ok(body) => {
            let conn = body.trim().to_string();
            if conn.is_empty() {
                return Ok(None);
            }
            if let Some(record) = conn.strip_prefix(LOCAL_RECORD) {
                refuse_unless_one_record(&path, record)?;
                return Ok(Some(NamedRecord::Local(record.to_string())));
            }
            // A real connection string was read: nudge the operator if the secret file is exposed
            // to other users (a hygiene warning only - resolution proceeds regardless).
            warn_if_conn_file_is_exposed(&path);
            Ok(Some(NamedRecord::Server(conn)))
        }
        // ABSENT is "no opinion" (fall through); any OTHER IO error is a present-but-unreadable
        // secret file and surfaces LOUDLY - never the silent wrong-store fallback of the old `.ok()`.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read store connection file: {e}").into()),
    }
}

/// How a message opens that is about the local record `record` the file `conn_file` names.
fn names_the_record(conn_file: &Path, record: &str) -> String {
    format!("{} names the local record {record:?}", conn_file.display())
}

/// Refuse the local record `record`, as the file `conn_file` names it, unless it is one file for
/// every command and every clone: a whole path, in a directory that is there (a disk that is not
/// mounted would read as a project with no run), under the one name its archive is found beside.
fn refuse_unless_one_record(conn_file: &Path, record: &str) -> Result<(), String> {
    let path = Path::new(record);
    let dir = path.parent().unwrap_or(path);
    let wrong = if !path.is_absolute() {
        "which is not a whole path: name it from the root of its disk, as every command reads this \
         line whatever directory it runs in"
            .to_string()
    } else if !dir.is_dir() {
        format!(
            "whose directory {} is not there: make it, or mount the disk it is on; no command \
             makes it",
            dir.display()
        )
    } else if path.file_name() != Some(std::ffi::OsStr::new(EVENT_LOG)) {
        format!(
            "whose file is not {EVENT_LOG}: a record's archive, {}, lies beside it, so one \
             directory holds one record, under that name",
            rigger::retention::EPISODE_ARCHIVE
        )
    } else {
        return Ok(());
    };
    Err(format!("{}, {wrong}", names_the_record(conn_file, record)))
}

/// Whether a secret file's Unix `mode` grants READ to group or other - i.e. someone besides the
/// owner can see the connection-string credential it holds. `0o044` masks the group-read and
/// other-read bits; a credential file should be owner-only (`0o600`), so any of those bits set
/// means the secret is exposed. Pure so the threshold is unit-testable without touching the fs.
#[cfg(unix)]
fn conn_file_is_group_or_other_readable(mode: u32) -> bool {
    mode & 0o044 != 0
}

/// Warn (NEVER fail) when the per-machine secret file is readable by users other than its owner:
/// it carries the connection string's credential, so a group- or world-readable file exposes that
/// secret (§48, secrets discipline). This is a hygiene nudge on the ONE secret-file reader
/// ([`store_conn_file`]) - store resolution proceeds regardless, and the connection string itself is
/// never printed (only the file path and its mode). Unix-only: the mode bits are a POSIX concept
/// with no cross-platform equivalent; elsewhere it is a no-op.
fn warn_if_conn_file_is_exposed(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mode = meta.permissions().mode();
            if conn_file_is_group_or_other_readable(mode) {
                rigger::whole_line::say(format_args!(
                    "warning: {} is readable by other users (mode {:o}); it holds the store \
                     connection credential - restrict it to your account (chmod 600 {}) so the \
                     secret is not exposed",
                    path.display(),
                    mode & 0o777,
                    path.display()
                ));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// The `.rigger` directory whose committed config (`workflow.yml`) and per-machine secret file
/// (`store.conn`) the store resolver reads for the lower-precedence rungs (§48 rungs 3-4). Anchored
/// at the OWNING repo root ([`Site::main_root`], whose common directory resolves the main checkout
/// even from a nested git worktree), so a courier's `rigger result` reads the SAME secret file and config
/// the conductor does - the gitignored `store.conn` lives only in the main checkout, never in a
/// linked worktree, so a cwd-anchored read would miss it and fracture the store selection. Falls
/// back to the cwd's `.rigger` outside any git context; git refusing inside a repository is an
/// error ([`Site::project_root`]).
fn config_rigger_dir(site: &Site) -> Result<PathBuf, String> {
    Ok(site.project_root()?.join(RIGGER_DIR))
}

/// Interpret the committed config's `store.backend` (§48 rung 4): an empty value is "no opinion"
/// (the resolver falls through to the next rung, the default), `sqlite` / `kurrentdb` select a
/// backend, and anything else is a clear configuration error naming the accepted values - never a
/// silent fallback that would hide a typo behind today's default.
fn store_backend_kind(
    cfg: &config::StoreConfig,
) -> Result<Option<StoreKind>, Box<dyn std::error::Error>> {
    match cfg.backend.trim() {
        "" => Ok(None),
        "sqlite" => Ok(Some(StoreKind::Sqlite)),
        "kurrentdb" => Ok(Some(StoreKind::KurrentDb)),
        other => Err(format!(
            "the project config's store.backend is {other:?}; only \"sqlite\" or \"kurrentdb\" \
             are valid"
        )
        .into()),
    }
}

/// Resolve the server connection string from the available credential sources, in precedence order:
/// the explicit `--conn` flag, then the `KURRENTDB_CONN` environment value, then the per-machine
/// `.rigger/store.conn` file, where it names a server. When the server backend is selected with
/// NONE of them, the
/// error names ALL THREE channels (§48 criterion 2) so the fix is unambiguous. `env_conn` is the
/// already-resolved environment value (empty is treated as unset).
fn resolve_conn(
    flag_conn: Option<&str>,
    env_conn: Option<&str>,
    rigger_dir: &Path,
) -> Result<String, Box<dyn std::error::Error>> {
    if let Some(conn) = flag_conn.filter(|s| !s.is_empty()) {
        return Ok(conn.to_string());
    }
    if let Some(conn) = env_conn.filter(|s| !s.is_empty()) {
        return Ok(conn.to_string());
    }
    // The secret file, distinguishing absent (fall through to the error below) from
    // present-but-unreadable (a LOUD read error, propagated with `?` - never swallowed into the
    // "no connection string" case, which would misdiagnose an unreadable file as a missing one).
    if let Some(NamedRecord::Server(conn)) = store_conn_file(rigger_dir)? {
        return Ok(conn);
    }
    Err(
        "the server event store is selected but no connection string is set - provide one via \
         --conn <url>, the KURRENTDB_CONN environment variable, or the .rigger/store.conn \
         secret file"
            .into(),
    )
}

/// Resolve WHICH event-log backend a command uses (§48, "one resolution authority") - the PURE
/// core of the single selection authority, over an explicit `.rigger` directory and an explicit
/// environment value so the full precedence is testable with temp dirs and no process-env
/// mutation. The public [`store_selection`] wraps this with the real environment and the owning
/// repo's `.rigger`. Precedence, highest first (§48 criterion 2, "resolution order"):
///
///   1. an explicit `--eventstore`/`--conn` flag (`flag_store` / `flag_conn`), kept on `run`. A
///      non-empty `--conn` alone SELECTS the server addressed by it (a bare `--conn` is never
///      dropped to a lower rung); `--eventstore sqlite` wins outright even against a `--conn`;
///   2. the `KURRENTDB_CONN` environment value (`env_conn`, the full connection string);
///   3. the per-machine file `<rigger_dir>/store.conn` (gitignored): a server by its connection
///      string, or an embedded log on this machine, whose file the store's location holds
///      ([`StoreLocation::on_its_record`]);
///   4. the committed project config's `store:` selection (the CHOICE pinned in the repo, with an
///      optional non-secret host/port URL - credentials never ride the committed file);
///   5. the embedded sqlite store as the default when nothing selects otherwise (so a project that
///      configures nothing behaves exactly as today - the backward-compatibility bar).
///
/// Selecting the server (by any rung) without a resolvable connection string is a clear error
/// naming all three credential channels ([`resolve_conn`]).
fn store_selection_at(
    flag_store: Option<StoreKind>,
    flag_conn: Option<&str>,
    env_conn: Option<String>,
    rigger_dir: &Path,
) -> Result<StoreSelection, Box<dyn std::error::Error>> {
    // The environment value, normalized (an empty `KURRENTDB_CONN=` is unset, never a server with
    // no address). Threaded on to `resolve_conn` so the flag rung's fallback order stays uniform.
    let env = env_conn.as_deref().filter(|s| !s.is_empty());
    // A non-empty `--conn` flag, normalized (a stray `--conn ''` is unset, never a server with no
    // address). It SELECTS the server on its own (below), so it is normalized once here.
    let flag = flag_conn.filter(|s| !s.is_empty());
    // 1. an explicit flag is the highest-precedence, unambiguous override.
    match flag_store {
        Some(StoreKind::KurrentDb) => {
            return Ok(StoreSelection::Server(resolve_conn(flag, env, rigger_dir)?))
        }
        // `--eventstore sqlite` wins OUTRIGHT: the named backend is the unambiguous override, so it
        // beats even a `--conn` present alongside it (contradictory flags resolve to the backend).
        Some(StoreKind::Sqlite) => return Ok(StoreSelection::Sqlite),
        // No `--eventstore`, but a bare `--conn <url>` SELECTS the server addressed verbatim by it
        // (§48 rung 1; d-u2-conn-flag-selects-server). A non-empty `--conn` is a first-class
        // highest-precedence source - dropping it to a lower rung was the store-fracture footgun
        // (`rigger run --conn kurrentdb://prod <spec>` silently resolving LOCAL sqlite).
        None => {
            if let Some(conn) = flag {
                return Ok(StoreSelection::Server(conn.to_string()));
            }
        }
    }
    // 2. the environment carries the full connection string, so a bare command (no flag) in a
    //    shell or CI configured for the server resolves it - the wiring that keeps a worker's
    //    `rigger result` on the same store the run uses, instead of a local sqlite fracture.
    if let Some(conn) = env {
        return Ok(StoreSelection::Server(conn.to_string()));
    }
    // 3. the per-machine gitignored secret file: a developer box that pins the shared server
    //    without exporting the env var every shell. An absent file is "no opinion" (fall through);
    //    a present-but-unreadable one surfaces LOUDLY here (`?`), never a silent drop to the sqlite
    //    default that would fracture a server-pinned run's store (d-u2-conn-file-unreadable-loud).
    match store_conn_file(rigger_dir)? {
        Some(NamedRecord::Server(conn)) => return Ok(StoreSelection::Server(conn)),
        Some(NamedRecord::Local(_)) => return Ok(StoreSelection::Sqlite),
        None => {}
    }
    // 4. the committed project config: the CHOICE the team pins in the repo. Its optional
    //    non-secret URL is the address; absent, the address must come from a credential source -
    //    all of which rungs 1-3 already found empty, so `resolve_conn` names all three.
    let cfg = config_store::read_store_config(rigger_dir)?;
    match store_backend_kind(&cfg)? {
        Some(StoreKind::KurrentDb) => {
            let conn = if cfg.url.trim().is_empty() {
                // No committed url: the address comes from a credential source. Thread the real
                // `--conn` flag in (not `None`) so the SELECTED store and the credential that OPENS
                // it can never drift - a non-empty flag already returned at rung 1, so this honours
                // it defensively for any future path that reaches rung 4 with a flag live.
                resolve_conn(flag, env, rigger_dir)?
            } else {
                cfg.url.trim().to_string()
            };
            return Ok(StoreSelection::Server(conn));
        }
        Some(StoreKind::Sqlite) => return Ok(StoreSelection::Sqlite),
        None => {}
    }
    // 5. the default: the embedded sqlite store (backward compatible - a project that configures
    //    nothing changes in nothing).
    Ok(StoreSelection::Sqlite)
}

/// Resolve WHICH event-log backend a command uses, from the real environment and the owning repo's
/// `.rigger` (§48, "one resolution authority"). This is the SINGLE place the selection is decided,
/// so every command - and every worker's bare `rigger result` - agrees on the store without a
/// per-command flag. The precedence and its error surface live in the pure [`store_selection_at`];
/// this wrapper supplies the two ambient inputs (the `KURRENTDB_CONN` environment value and the
/// resolved `.rigger` directory), resolved from the cwd.
fn store_selection(
    flag_store: Option<StoreKind>,
    flag_conn: Option<&str>,
) -> Result<StoreSelection, Box<dyn std::error::Error>> {
    store_selection_in(&Site::here(), flag_store, flag_conn)
}

/// [`store_selection`], with the `.rigger` directory resolved from `site`.
fn store_selection_in(
    site: &Site,
    flag_store: Option<StoreKind>,
    flag_conn: Option<&str>,
) -> Result<StoreSelection, Box<dyn std::error::Error>> {
    let rigger_dir = config_rigger_dir(site)?;
    store_selection_at(flag_store, flag_conn, env_conn(), &rigger_dir)
}

/// Construct the selected event-log backend as a boxed interface (§48, "one resolution authority").
/// This is the ONLY place a concrete event-log backend is handed to a command: every command
/// routes its backend through here (the isolated replay store and the local identity migration
/// pass an explicit [`StoreSelection::Sqlite`], being local by construction, and the move of a record
/// onto a server opens the server it is given), so store selection
/// is uniform. `sqlite_path` is where the embedded sqlite log lives when sqlite is selected; it
/// is ignored for the server backend, whose entire address is its connection string.
fn resolve_store(
    sel: &StoreSelection,
    sqlite_path: &str,
) -> Result<Box<dyn EventStore>, Box<dyn std::error::Error>> {
    match sel {
        StoreSelection::Sqlite => Ok(Box::new(open_sqlite_store(sqlite_path)?)),
        StoreSelection::Server(conn) => Ok(Box::new(open_server_store(conn)?)),
    }
}

/// Open the server's event log at `conn`: the one server constructor, which [`resolve_store`] boxes as
/// the interface for every command, and the move of a record onto a server ([`onto`]) takes as the
/// concrete store that keeps a copied record's time.
fn open_server_store(
    conn: &str,
) -> Result<rigger::eventstore::kurrentdb::Store, rigger::eventstore::Error> {
    rigger::eventstore::kurrentdb::Store::open(conn)
}

/// The CREDENTIAL-FREE store identity for the machine-global instance registry (spec 50),
/// derived from the run's resolved [`StoreSelection`]: the local sqlite path (local by
/// construction, no credential) or the shared server's `scheme://host:port` with any
/// `user:password@` userinfo and any `?query` stripped by the crate's SINGLE redaction authority
/// ([`rigger::eventstore::endpoint_label`], which shares `redact_conn`'s hardened authority parse -
/// not a second, weaker parser). The credential the shared store OPENS with never reaches the
/// registry - the dash re-resolves it through the store-resolution authority exactly as every
/// command does.
fn registry_store_identity(
    sel: &StoreSelection,
    loc: &StoreLocation,
    root: &Path,
) -> rigger::registry::StoreIdentity {
    let record = match &loc.named {
        Some(record) => resolved_record(record),
        None => loc.record_in(&root.join(RIGGER_DIR)),
    };
    store_identity(sel, record)
}

/// The path of the local record `record`, its directory as the filesystem resolves it, so that clones
/// that spell one record differently register one store.
fn resolved_record(record: &str) -> String {
    let dir = Path::new(record).parent().map(canonical_or_spelled);
    dir.map_or_else(|| record.to_string(), |dir| store_file(&dir, EVENT_LOG))
}

/// The CREDENTIAL-FREE identity of the store `sel` selects, its embedded log the file at
/// `events_db`: that path for sqlite, or the shared server's endpoint
/// ([`rigger::eventstore::endpoint_label`]) - what the instance registry records
/// ([`registry_store_identity`]) and what a graph file records of the log it folds
/// ([`open_graph_for_write`]).
fn store_identity(sel: &StoreSelection, events_db: String) -> rigger::registry::StoreIdentity {
    match sel {
        StoreSelection::Sqlite => rigger::registry::StoreIdentity::Local { path: events_db },
        StoreSelection::Server(conn) => rigger::registry::StoreIdentity::Shared {
            endpoint: rigger::eventstore::endpoint_label(conn),
        },
    }
}

/// The machine-global instance registry's entry (spec 50) of `project`, whose store `selection`
/// selects at `root`, its record the one `loc` names, written by `writer` and heard from now: the one home of how a store's entry
/// is keyed, which a run, a courier and the dash's mark of its own project share.
fn registry_entry(
    project: String,
    loc: &StoreLocation,
    root: &Path,
    selection: &StoreSelection,
    writer: rigger::registry::Writer,
) -> rigger::registry::Instance {
    rigger::registry::Instance {
        project,
        root: root.to_string_lossy().into_owned(),
        store: registry_store_identity(selection, loc, root),
        heartbeat_ms: rigger::registry::now_ms(),
        writer,
    }
}

/// Refresh THIS invocation's entry in the machine-global instance registry (spec 50) as a
/// ONE-SHOT re-stamp - the courier counterpart to [`register_run_instance`]'s heartbeat thread
/// (spec 62, "couriers count as activity"). A courier command (`progress`, `emit`, `result`)
/// advances a run but is short-lived: it has no long-lived scope to hold a [`RunRegistration`]
/// guard over, so it re-stamps the SAME entry a live driver's heartbeat thread would - same
/// file, by [`rigger::registry::Instance::id`], keyed off the resolved store's root and store
/// identity - once, right here, and returns. This is what keeps an instance whose only activity
/// for a stretch is courier traffic from aging out of discovery mid-run: every invocation that
/// starts OR advances a run now refreshes the heartbeat, not just the ones that hold a driver
/// scope.
///
/// The re-stamp is written as a [`rigger::registry::Writer::Courier`]: it refreshes DISCOVERY
/// only and drives nothing. The registry's write carries forward the driver heartbeat the entry
/// already holds, so a courier run by a live driver's own agent never erases that driver's
/// stamp.
///
/// `loc` and `selection` are the SAME resolved [`StoreLocation`] / [`StoreSelection`] the caller
/// already has in hand from [`require_store_dir`] - never re-resolved here, so a courier's
/// registry entry is always keyed to the exact store its real work just wrote to. `loc.identity()`
/// (bound to the RESOLVED root, not the process cwd) is used for the `project` label rather than
/// the ambient [`project_identity`], for the same reason [`StoreLocation::identity`]'s own doc
/// comment gives: a courier can run from a cwd that is not the store's owner (a nested worktree).
///
/// BEST-EFFORT and warn-only, mirroring [`register_run_instance`]'s degrade exactly: a homeless
/// environment (no resolvable state home) or a write error never fails, slows, or warns away the
/// courier's real work beyond a single stderr line - the registry's loss is harmless (spec 50).
///
/// FENCE-AWARE (spec 70 criterion 3): when [`STORE_FENCE_ENV`] is set - a unit-worktree gate's
/// spawned test process, the same condition [`require_store_dir`] itself checks first - this is a
/// complete no-op before [`rigger::registry::default_dir`] is even consulted. That resolver reads
/// `XDG_STATE_HOME` and the home directory directly and is NOT scoped by `loc`/`selection`, so
/// without this check a fenced courier's registry write would still land in the real,
/// machine-global registry even though its store write correctly landed in the fenced scratch
/// dir - reopening the exact ambient side channel the fence exists to close.
fn refresh_registry_entry(loc: &StoreLocation, selection: &StoreSelection) {
    // The gate store fence (spec 70 criterion 3), mirroring `require_store_dir`'s own check
    // (same env var, same "checked first, before touching any ambient state" placement): a
    // fenced courier's STORE already resolves to the pinned scratch dir via `require_store_dir`,
    // but `rigger::registry::default_dir()` below reads `XDG_STATE_HOME` and the home directory
    // directly and is entirely decoupled from `loc`/`selection` - so without this check, a
    // courier a fenced gate's own spawned test process runs (the exact call shape spec 70
    // criterion 3 names) would still write a real Instance into the machine-global registry,
    // reopening precisely the ambient side channel that fence exists to close. A fenced gate sees
    // strictly less ambient state, never more - the registry is ambient state, so a fenced
    // courier skips it entirely rather than trying to refresh a fenced/scratch registry no discovery consumer ever reads.
    if store_fence().is_some() {
        return;
    }
    let Some(dir) = rigger::registry::default_dir() else {
        return; // homeless environment: degrade to a no-op, exactly like register_run_instance
    };
    let skipped = |e: &dyn std::fmt::Display| {
        rigger::whole_line::say(format_args!(
            "rigger: instance registry refresh skipped ({e}); discovery is unaffected"
        ))
    };
    let project = match loc.identity() {
        Ok(project) => project,
        Err(e) => {
            skipped(&e);
            return;
        }
    };
    let writer = rigger::registry::Writer::Courier {
        driver_heartbeat_ms: None,
    };
    let inst = registry_entry(project, loc, &loc.owner(), selection, writer);
    if let Err(e) = rigger::registry::write(&dir, &inst) {
        skipped(&e);
    }
}

/// The project identity, anchored at an explicit `root` rather than the process cwd. In
/// precedence order (spec 09): the tracked `.rigger/project.id` file when present, else the
/// legacy basename identity ([`legacy_identity_at`]). Never empty; an error when git refuses inside
/// a repository ([`git_repo_at`]).
///
/// The tracked id file survives directory renames, machine moves, and shared backends - a
/// `mv` of the checkout no longer orphans the project's history, because the identity is a
/// committed line, not the volatile directory basename (Gap 20). A pre-spec-09 checkout with
/// no `project.id` behaves EXACTLY as before (the legacy basename), until `rigger init`/
/// `setup` mints the file, so backward compatibility is a hard bar.
///
/// The id file is resolved relative to the git top-level (where `.rigger` conventionally
/// lives, like `.git`), so it is found no matter which subdirectory the command ran from,
/// falling back to `root` itself outside any git context.
///
/// Anchoring at an explicit root is load-bearing for the store-opening couriers. When a
/// courier walks UP from a git-linked worktree nested inside the repo (the Gap-14 default
/// scratch root `<repo>/.rigger/tmp/...`) to the repo's real store, `git rev-parse
/// --show-toplevel` run from the cwd returns the LINKED-WORKTREE path, so the append would
/// misfile under `proj-<worktree>-run` while the spawn the conductor is waiting on stays
/// parked forever (spec 05's exact charter defect). Running git anchored at the resolved
/// store root instead returns the repo root, so it reads THAT root's `project.id` first and
/// the write lands in the `proj-<repo>-run` stream the conductor reads - identical to the
/// identity the conductor computed when it created that store from the same root.
fn project_identity_at(root: &Path) -> Result<String, String> {
    Ok(project_identity_from(&git_repo_at(root)?, root))
}

/// The directory whose `.rigger` holds the project id of `root`: the git `toplevel` containing it,
/// else `root` itself outside a repository.
fn identity_base<'p>(toplevel: &'p str, root: &'p Path) -> &'p Path {
    if toplevel.is_empty() {
        root
    } else {
        Path::new(toplevel)
    }
}

/// The project identity of `root` given the git `toplevel` containing it (empty outside a
/// repository): the tracked id file under the top-level, else under `root` outside a repository,
/// else the legacy basename identity ([`legacy_identity_from`]).
fn project_identity_from(toplevel: &str, root: &Path) -> String {
    read_project_id(identity_base(toplevel, root))
        .unwrap_or_else(|| legacy_identity_from(toplevel, root))
}

/// The LEGACY basename identity, anchored at an explicit `root`: the basename of the git
/// top-level containing `root`, falling back to `root`'s own basename, then to "rigger".
/// Never empty; an error when git refuses inside a repository ([`git_repo_at`]). This is the
/// pre-spec-09 behavior - it is what identity resolves to when no `.rigger/project.id` is present,
/// and the "before" namespace the spec-09 migration renames a project's history AWAY from once the
/// file is minted.
fn legacy_identity_at(root: &Path) -> Result<String, String> {
    Ok(legacy_identity_from(&git_repo_at(root)?, root))
}

/// The legacy basename identity given an already-resolved git `toplevel` (empty outside a
/// repo) and the `root` it was resolved from - so [`project_identity_at`] resolves the git
/// top-level exactly once and reuses it for the fallback.
fn legacy_identity_from(toplevel: &str, root: &Path) -> String {
    let from_repo = Path::new(toplevel)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty());
    if let Some(name) = from_repo {
        return name.to_string();
    }
    root.file_name()
        .and_then(|n| n.to_str())
        .map(String::from)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "rigger".to_string())
}

/// The trimmed contents of the tracked `<base>/.rigger/project.id`, or `None` when the file
/// is absent, unreadable, or blank. A present, non-empty line IS the project identity
/// (spec 09): clones and checkouts inherit it through git, so one logical project shares a
/// single namespace across machines and paths.
fn read_project_id(base: &Path) -> Option<String> {
    let path = base.join(RIGGER_DIR).join(PROJECT_ID_FILE);
    let raw = std::fs::read_to_string(path).ok()?;
    let id = raw.trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// What the spec-09 open-time identity migration should do, given whether each namespace
/// holds history. Pure over the two facts, so the decision is unit-testable without a store.
#[derive(Debug, PartialEq, Eq)]
enum MigrationOutcome {
    /// Nothing to migrate: no minted identity distinct from the basename, already migrated
    /// (minted populated), or a fresh project (both empty).
    NoOp,
    /// Legacy history with an empty minted namespace: rename the legacy streams once.
    Rename,
    /// BOTH namespaces hold history: ambiguous, refuse loudly (never guess).
    Ambiguous,
}

/// Decide the migration from the minted vs legacy identities and whether each namespace is
/// populated (spec 09). When the minted identity is not distinct from the legacy basename
/// (no `project.id`, or it equals the basename) there is nothing to migrate. Otherwise the
/// only case that renames is legacy-populated + minted-empty; a populated minted namespace
/// means it already migrated (or is a fresh mint), and both populated is ambiguous.
fn decide_migration(
    minted: &str,
    legacy: &str,
    minted_has: bool,
    legacy_has: bool,
) -> MigrationOutcome {
    if minted == legacy {
        return MigrationOutcome::NoOp;
    }
    match (legacy_has, minted_has) {
        (true, true) => MigrationOutcome::Ambiguous,
        (true, false) => MigrationOutcome::Rename,
        _ => MigrationOutcome::NoOp,
    }
}

/// Perform the one-time spec-09 identity migration on an already-opened sqlite `backend`,
/// renaming a project's legacy-namespace history to the `minted` identity and recording the
/// move as a `DecisionMade` (no new event types). Returns `Some((n, emitted))` with the stream
/// count and what became of that decision (its position and fold) when it migrated, `None` when there was nothing to do (idempotent on re-open), and an
/// `Err` naming BOTH identities when the store is ambiguous (history under both namespaces).
/// Takes the identities as arguments so it is unit-testable against an in-memory store. `clone` says
/// whose the decision is: the clone the move is made in, and the run live there.
fn migrate_project_identity(
    backend: &Store,
    minted: &str,
    legacy: &str,
    graph: Option<&Projector>,
    clone: Stamp,
) -> Result<Option<(usize, mcpserver::Emitted)>, Box<dyn std::error::Error>> {
    let legacy_ns = format!("proj-{legacy}-");
    let minted_ns = format!("proj-{minted}-");
    let legacy_has = backend.has_stream_prefix(&legacy_ns)?;
    let minted_has = backend.has_stream_prefix(&minted_ns)?;
    match decide_migration(minted, legacy, minted_has, legacy_has) {
        MigrationOutcome::NoOp => Ok(None),
        MigrationOutcome::Ambiguous => Err(format!(
            "ambiguous project identity: the event store holds history under BOTH the minted \
             identity {minted:?} and the legacy identity {legacy:?}. Refusing to guess which \
             is authoritative - resolve it manually (keep one namespace) before running again."
        )
        .into()),
        MigrationOutcome::Rename => {
            // Re-key the graph the SAME way the streams are renamed (spec 28 GC5 backward-compat):
            // the migration renames event streams, but the graph folds incrementally so the
            // renamed streams are never re-folded - its pre-mint rows keep the legacy scope and,
            // once the read filter scopes reads to the minted identity, that history would be
            // silently orphaned. Re-scope the graph rows legacy -> minted so a single-project
            // deployment reads EXACTLY as before across the mint. Skipped when no graph is wired
            // (a store-only unit test).
            //
            // ORDER MATTERS for crash-safety: the graph and the streams live in two separate
            // databases with no shared transaction, so re-key the graph FIRST and rename the
            // streams LAST. `decide_migration` returns `Rename` ONLY while the legacy namespace
            // still holds streams, and `rename_stream_prefix` is the SOLE step that clears it - so
            // the stream rename is the irreversible commit point. If the process dies (or the
            // re-key errors: a composite-key collision in any re-keyed table, or a locked shared
            // backend) after the re-key but before the rename, the legacy namespace is still
            // populated, a re-open decides `Rename` again, and the idempotent re-key (which moves
            // 0 rows once done) replays cleanly to completion. Renaming first would empty the
            // legacy namespace, so a failed re-key would NoOp forever and orphan the pre-mint graph
            // rows. Re-keying first also keeps the minted graph scope empty until the DecisionMade
            // fold below, so no re-keyed table's composite key collides.
            if let Some(g) = graph {
                g.migrate_project(legacy, minted)?;
            }
            let n = backend.rename_stream_prefix(&legacy_ns, &minted_ns)?;
            // Record the migration as a DecisionMade in the MINTED namespace (spec 09: the
            // migration is recorded with the existing DecisionMade, NO new event type) - old
            // identity, new identity, and stream count - so the audit trail carries it and a
            // re-open finds the legacy namespace already empty (a no-op).
            let store = Namespaced::new(backend, minted).at_a_terminal(clone);
            let data = serde_json::json!({
                "id": format!("identity-migration-{minted}"),
                "summary": format!(
                    "migrated project history to the durable identity: renamed {n} stream(s) \
                     from the legacy namespace {legacy:?} to the minted identity {minted:?} \
                     (.rigger/{PROJECT_ID_FILE})"
                ),
                "governs": [format!("{RIGGER_DIR}/{PROJECT_ID_FILE}")],
            });
            let args = serde_json::json!({
                "type": contextgraph::TYPE_DECISION_MADE,
                "data": data,
            });
            let emitted = mcpserver::emit_event(
                &store,
                conductor::STREAM,
                || contextgraph::wired(graph.map(|g| g as &dyn RecordFold)),
                &args,
            )
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
            Ok(Some((n, emitted)))
        }
    }
}

/// The spec-09 open-time identity migration against an ALREADY-RESOLVED store
/// ([`StoreLocation`]), run before a command opens its own backend on it. A no-op when the store
/// holds no log yet (a fresh project), or when the minted identity is not distinct from the legacy
/// basename (no `project.id` minted). Refuses loudly (Err) when both namespaces hold history.
/// Self-contained: it opens its own short-lived store + graph connections and drops them before
/// the caller opens the real ones, so it never touches the caller's backend.
///
/// It is anchored at the store's OWNING ROOT (the parent of the resolved `.rigger/`), the same
/// anchor [`StoreLocation::identity`] binds the namespace to, so the migration and the streams it
/// renames can never be computed from two different roots. A command that has already resolved
/// which store it is about to touch - a courier, or a maintenance prune walked up from a nested
/// worktree - calls THIS rather than re-deriving the store from the process cwd, which is how a
/// walked-up command would otherwise migrate one store and mutate another.
///
/// The projector it folds its decision through is told the rebuild lock `held` its caller holds
/// ([`Projector::with_rebuild_lock`], which states what its fold answers on meeting the file's
/// unfinished rebuild then): `rigger setup`, holding that lock across its pay, passes it, its own
/// tail the only one that folds the decision (spec 124, THE APPENDER); every other caller holds
/// none.
fn migrate_identity_at(loc: &StoreLocation, held: Option<&RebuildLock>) -> Res {
    let store_path = loc.record();
    if !Path::new(&store_path).is_file() {
        return Ok(()); // a fresh project: no history to migrate
    }
    // ONE root for both halves of the comparison, the one [`StoreLocation::identity`] binds to,
    // so the two can never disagree about which root they mean.
    let root = loc.owner();
    let minted = project_identity_at(&root)?;
    let legacy = legacy_identity_at(&root)?;
    if minted == legacy {
        return Ok(()); // no minted identity distinct from the basename
    }
    let backend = open_sqlite_store(&store_path)?;
    let graph = open_graph_for_write(loc, &minted, &StoreSelection::Sqlite)?;
    let graph = graph.with_rebuild_lock(held);
    if let Some((n, decision)) =
        migrate_project_identity(&backend, &minted, &legacy, Some(&graph), clone_stamp(loc))?
    {
        rigger::whole_line::say(format_args!(
            "rigger: migrated project identity - renamed {n} stream(s) from the legacy \
             namespace {legacy:?} to the minted identity {minted:?} (.rigger/{PROJECT_ID_FILE}); \
             recorded its decision (position {}){}",
            decision.position,
            fold_clause(&decision.fold)
        ));
    }
    Ok(())
}

/// The bounded store walk's outcome: the CHOSEN store (the OUTERMOST `.rigger/events.db`
/// within scope) and any NEARER shadow stores it bypassed (nearest first).
///
/// Outermost wins (spec 08 item 6): a courier deep in the tree - inside a unit worktree or
/// an agent-scratch dir that happens to carry its own `.rigger/events.db` - must bind the
/// repo root's REAL run stream, never a nearer shadow that would eclipse it. So the walk
/// does not stop at the first store it finds; it collects every store in scope and keeps
/// the OUTERMOST, recording the bypassed nearer ones so the caller can warn (naming both).
struct StoreWalk {
    /// The `.rigger` dir of the OUTERMOST store in scope, or `None` when scope holds none.
    dir: Option<PathBuf>,
    /// The `.rigger` dirs of NEARER stores bypassed in favor of `dir` (nearest first);
    /// empty unless a shadow was eclipsed.
    shadows: Vec<PathBuf>,
}

/// Walk up from `start` (inclusive) collecting every `.rigger/events.db` in scope, and
/// return the OUTERMOST as the chosen store together with any nearer shadows it bypassed
/// (see [`StoreWalk`]).
///
/// The walk is BOUNDED at the main-repo root governing `start` ([`Site::main_root`]): the
/// sanctioned walk-up case is a courier inside a nested git worktree
/// of THIS project, and an unbounded walk lets a courier in a storeless nested repo bind
/// to a PARENT project's store and write into a foreign run stream with exit-0 success
/// (adversary finding adv9-walkup-cross-project, empirically proven). Outside any git
/// context there is no sanctioned walk at all: only `start` itself counts. Git refusing inside a
/// repository is an error, never that absence ([`Site::main_root`]).
///
/// TWO shapes reach the boundary (spec 89, criterion 2 - SCRATCH IS OUTSIDE THE STORE
/// TREE): `start` is a filesystem DESCENDANT of the boundary (the pre-relocation nested
/// worktree, `<repo>/.rigger/tmp/rigger-wt-<slug>`, still reachable for a caller that
/// configures scratch back under the repo) - the ORIGINAL plain `.parent()` climb,
/// terminating the instant it reaches the boundary (inclusive), unchanged; or `start` is
/// NOT a descendant at all (the relocated cache-home worktree a real spawn now runs its
/// courier calls from) - climbing `start`'s own physical ancestors in that case would
/// walk into cache-home territory with NO governing relationship to this repo (reopening
/// the exact adv9-walkup-cross-project hazard the bound exists to close: an unrelated
/// project's - or a leftover fixture's - store sitting at some ancestor of the cache
/// home). The sanctioned set there is exactly `{start, boundary}` - no ancestors between
/// them are ever consulted, mirroring the "outside git context" case's own "only `start`
/// counts" discipline for the part of the path this repo does not govern.
fn walk_stores_in(site: &Site) -> Result<StoreWalk, String> {
    let start = site.dir.as_path();
    let boundary = site.main_root()?;
    let mut found: Vec<PathBuf> = Vec::new();
    // Both the nested-vs-relocated classification and the climb's stop compare directories
    // physically: `start` and the boundary may each be spelled through a symbolic link or `..`
    // segments (the relative common dir git names for a subdirectory, joined onto `start`), and
    // a lexical comparison would then never meet the boundary and climb past it to a store above
    // the repository. The stores found keep `start`'s own spelling. A `start` that cannot be
    // canonicalized (does not exist on disk) is classified nested, the plain ancestor climb, and
    // a directory that cannot be canonicalized meets the boundary only as spelled.
    let physical = |dir: &Path| dir.canonicalize().ok();
    let bound = boundary.as_deref().and_then(physical);
    let nested = match (physical(start), &bound) {
        (Some(s), Some(b)) => s.starts_with(b),
        _ => true,
    };
    let at_bound =
        |dir: &Path| boundary.as_deref() == Some(dir) || bound.is_some() && physical(dir) == bound;
    if boundary.is_none() || nested {
        let mut cur = Some(start);
        while let Some(dir) = cur {
            let rigger = dir.join(RIGGER_DIR);
            if rigger.join(EVENT_LOG).is_file() {
                found.push(rigger);
            }
            // No git context: only `start` counts. Otherwise the bound is inclusive.
            if boundary.is_none() || at_bound(dir) {
                break;
            }
            cur = dir.parent();
        }
    } else {
        // `start` lives outside the boundary entirely: check it (a local shadow, e.g. a
        // tracked-but-storeless `.rigger/`) and the boundary itself, nearest-first,
        // touching nothing in between.
        let start_rigger = start.join(RIGGER_DIR);
        if start_rigger.join(EVENT_LOG).is_file() {
            found.push(start_rigger);
        }
        if let Some(root) = &boundary {
            let root_rigger = root.join(RIGGER_DIR);
            if root_rigger.join(EVENT_LOG).is_file() {
                found.push(root_rigger);
            }
        }
    }
    // `found` is nearest-first, so the LAST entry is the outermost store in scope; the
    // earlier (nearer) ones are the bypassed shadows, kept nearest-first for the warning.
    let dir = found.pop();
    Ok(StoreWalk {
        dir,
        shadows: found,
    })
}

/// The store [`require_store_dir`] resolves, or `None` when no store exists yet
/// ([`NoStoreFound`], a project set up before any run); every other resolution failure
/// propagates. It is a reader's: a record that moved is said to have ([`IfMoved::Say`]).
fn store_if_any() -> Result<Option<(StoreLocation, StoreSelection)>, Box<dyn std::error::Error>> {
    if_any(require_store_dir(IfMoved::Say))
}

/// `found`, or `None` where it found no store ([`NoStoreFound`]); every other failure propagates.
fn if_any<T>(
    found: Result<T, Box<dyn std::error::Error>>,
) -> Result<Option<T>, Box<dyn std::error::Error>> {
    match found {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.downcast_ref::<NoStoreFound>().is_some() => Ok(None),
        Err(e) => Err(e),
    }
}

/// The project governing the cwd ([`instruction_layer_root`]) and the operator instruction layer
/// the instruction reporters (`rigger prime`, `rigger instructions`) report, read there; `rigger
/// prime` reads the seat (`.rigger/seat/`) under the same project. A cwd that cannot be read
/// ([`Site::of`]) holds no layer, so the reporters report the built-ins alone. The resolved store
/// is never consulted: under the gate store fence it is a scratch store whose parent is no
/// project.
fn project_instruction_layer(
) -> Result<(PathBuf, Vec<instructions::Instruction>), Box<dyn std::error::Error>> {
    let root = instruction_layer_root(&Site::here())?;
    let layer = config_store::load_instructions(&root)?;
    Ok((root, layer))
}

/// The directory whose instruction layer, and whose seat for `rigger prime`, govern `site`: its
/// project under the main checkout ([`project_under`] [`Site::project_root`]). So a project set up
/// below the repository root reports the layer `rigger validate` reports there, from that
/// directory and from below it; a
/// subdirectory holding no workflow definition reports the project's layer, never its own; and a
/// linked or nested worktree reports the main checkout's layer, since the walk never reads the
/// worktree's own files. Outside git it is the site's directory; git refusing inside a repository
/// is an error.
fn instruction_layer_root(site: &Site) -> Result<PathBuf, String> {
    project_under(site, site.project_root()?)
}

/// The project governing `site` in its own worktree ([`project_under`] [`Site::tree`]): from a
/// subdirectory the project above it, from a linked worktree the worktree's own, where an edit to
/// the project's committed files is made before it lands.
fn project_in_tree(site: &Site) -> Result<PathBuf, String> {
    project_under(site, site.tree()?)
}

/// The project governing `site` under `root`: the nearest directory holding a workflow definition
/// ([`WORKFLOW_FILE`]), walking from the site's position mapped under `root` ([`worktree_prefix`])
/// up to `root`, else `root`. The one rule a project is found by, whichever tree `root` tops.
fn project_under(site: &Site, root: PathBuf) -> Result<PathBuf, String> {
    Ok(worktree_prefix(&site.dir)?
        .ancestors()
        .map(|prefix| root.join(prefix))
        .find(|dir| dir.join(RIGGER_DIR).join(WORKFLOW_FILE).is_file())
        .unwrap_or(root))
}

/// `start`'s path relative to the top of its own worktree: empty at the top and outside git; an
/// error when git refuses inside a repository.
fn worktree_prefix(start: &Path) -> Result<PathBuf, String> {
    Ok(rev_parse(start, Location::Prefix)?
        .map(PathBuf::from)
        .unwrap_or_default())
}

/// Where a command stands: a directory, and the repository it lies in, discovered once, on the
/// first rule that needs it ([`discover`]: read from git's files, else asked of git in one
/// `rev-parse`). Every rule that names a root, a tree or an identity from a directory reads its
/// site's one discovery, so a read hands one site to each rule it applies and asks where the
/// repository lies once per open. Discovery is deferred to the first rule that needs it, so a
/// command that resolves no repository (a courier under the gate store fence) never walks above
/// its directory.
/// The discovery the relaunch check before a verb made at the cwd, lent to the verb's sites.
static LENT_DISCOVERY: std::sync::OnceLock<(PathBuf, Result<Option<Repository>, String>)> =
    std::sync::OnceLock::new();

pub(crate) struct Site {
    dir: PathBuf,
    /// Why the cwd could not be read, for a site at an unreadable cwd, whose `dir` is then `.`.
    unread: Option<String>,
    repository: std::sync::OnceLock<Result<Option<Repository>, String>>,
}

impl Site {
    /// The site at `dir`; an empty `dir` is the cwd, `.` when it cannot be read.
    pub(crate) fn of(dir: &Path) -> Self {
        let (dir, unread) = if dir.as_os_str().is_empty() {
            match std::env::current_dir() {
                Ok(here) => (here, None),
                Err(e) => (PathBuf::from("."), Some(e.to_string())),
            }
        } else {
            (dir.to_path_buf(), None)
        };
        Self {
            dir,
            unread,
            repository: std::sync::OnceLock::new(),
        }
    }

    /// The site at the cwd, starting from the discovery the relaunch check before the verb lent
    /// ([`Site::lend_discovery`]) when it stood at the same directory, so the check costs the verb
    /// no second ask of where the repository lies.
    pub(crate) fn here() -> Self {
        let site = Self::of(Path::new(""));
        if let Some((dir, found)) = LENT_DISCOVERY.get() {
            if *dir == site.dir && site.unread.is_none() {
                let _ = site.repository.set(found.clone());
            }
        }
        site
    }

    /// Lend this site's discovery, once it has made one, to every later site at its directory
    /// in this process ([`Site::here`]). Only the site of the relaunch check made before the verb
    /// runs (`prime`, a person's `status`) lends, so the verb starts from the discovery it would
    /// have made itself at the same moment; a check made after the verb lends nothing.
    pub(crate) fn lend_discovery(&self) {
        if let Some(found) = self.repository.get() {
            let _ = LENT_DISCOVERY.set((self.dir.clone(), found.clone()));
        }
    }

    /// A site at the same directory that has not yet asked where its repository lies.
    fn anew(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            unread: self.unread.clone(),
            repository: std::sync::OnceLock::new(),
        }
    }

    /// The site's directory, which a rule that finds a store from it needs read: an error naming
    /// why for a site at a cwd that cannot be read.
    fn located(&self) -> Result<&Path, String> {
        match &self.unread {
            Some(why) => Err(format!("the working directory cannot be read: {why}")),
            None => Ok(&self.dir),
        }
    }

    /// The repository the site lies in: None outside any; an error when git refuses inside one.
    fn repository(&self) -> Result<Option<&Repository>, String> {
        match self.repository.get_or_init(|| discover(&self.dir)) {
            Ok(found) => Ok(found.as_ref()),
            Err(why) => Err(why.clone()),
        }
    }

    /// The MAIN repo root governing the site ([`Repository::main_root`]): the main checkout git
    /// records for its repository, the root every worktree of it shares, and where git records
    /// none, the site's own worktree top - exactly the outermost directory the store walk-up is
    /// sanctioned to reach. `None` when the site lies in no repository; an error when git refuses
    /// inside one.
    fn main_root(&self) -> Result<Option<PathBuf>, String> {
        Ok(self.repository()?.map(Repository::main_root))
    }

    /// The project root governing the site: its main root ([`Site::main_root`]), else, outside
    /// any repository, the site's directory; an error when git refuses inside a repository.
    fn project_root(&self) -> Result<PathBuf, String> {
        Ok(self.main_root()?.unwrap_or_else(|| self.dir.clone()))
    }

    /// The git top-level of the worktree the site lies in, empty outside any repository; an error
    /// when git refuses inside one.
    fn toplevel(&self) -> Result<String, String> {
        Ok(self
            .repository()?
            .map(|repo| repo.toplevel.to_string_lossy().into_owned())
            .unwrap_or_default())
    }

    /// The working tree the site lies in, named by the one rule every reader names its worktree
    /// by: its git top-level, else, outside any repository, the site's directory. A git failure
    /// inside a repository is an error, never the directory. A reader at the cwd answers from the
    /// caller's own tree, and a spawn's host starts the spawn's server in the spawn's worktree, so a
    /// spawn's lookup answers from that worktree by the same rule.
    pub(crate) fn tree(&self) -> Result<PathBuf, String> {
        Ok(self
            .repository()?
            .map_or_else(|| self.dir.clone(), |repo| repo.toplevel.clone()))
    }

    /// The git top-level containing `dir`, a store root resolved from this site, read from the
    /// site's own discovery wherever it answers: the main root is its own top-level (the store
    /// every worktree of the repository shares lies at the main checkout's top), and a directory
    /// between the site and the top of its worktree lies in that worktree. Any other directory
    /// (a fenced scratch store's) is discovered where it lies.
    fn toplevel_of(&self, dir: &Path) -> Result<String, String> {
        let physical = |d: &Path| d.canonicalize().ok();
        if let Some(at) = physical(dir) {
            if self.main_root()?.as_ref() == Some(&at) {
                return Ok(at.to_string_lossy().into_owned());
            }
            let below_top = physical(&self.tree()?).is_some_and(|top| at.starts_with(top));
            let above_site = physical(&self.dir).is_some_and(|here| here.starts_with(&at));
            if below_top && above_site {
                return self.toplevel();
            }
        }
        Site::of(dir).toplevel()
    }
}

/// THE RUN RESOLVES THE MAIN WORKTREE (spec 89, criterion 4): `rigger run` and `rigger critique`
/// each call this at their own entry so a LINKED git worktree is refused up front, naming both
/// trees, instead of silently proceeding on the linked tree's own toplevel and later failing
/// deep inside branch setup with git's own opaque "'rigger-run' is already used by worktree
/// ..." (a linked worktree cannot itself hold the run branch checked out - git already holds it
/// there in the main tree). A command started with its cwd drifted into a unit worktree is the
/// shape this refuses.
///
/// Compares [`Site::main_root`] (the main checkout git records, correct even from inside a
/// linked worktree) against `cwd`'s own `git rev-parse --show-toplevel` (which returns
/// the LINKED tree when run from inside one): equal - `cwd` already IS the main tree, return it
/// unchanged; a real repo where they differ - refuse; no repo reachable at all -
/// `Ok(String::new())`, preserving the existing repo-less unit-test path every caller already
/// guards its own repo-only logic on; git refusing inside a repository - that refusal.
fn resolve_main_worktree_or_refuse(site: &Site, command: &str) -> Result<String, String> {
    main_worktree_or_refuse(site, command)
}

/// A RUN NEEDS A MAIN CHECKOUT: `rigger run` resolves its main worktree as
/// [`resolve_main_worktree_or_refuse`] does, after first refusing in a repository git records no
/// main checkout for ([`Repository::main_checkout`]). A run's unit worktrees are linked worktrees
/// of the checkout it starts in, each finding the run's store at the main checkout, so there each
/// would be its own root and hold a store of its own. The refusal names what is missing and the
/// clone to run from instead; reads, setup, graph build and status work in that checkout as they
/// are.
fn resolve_run_checkout_or_refuse(site: &Site, command: &str) -> Result<String, String> {
    if let Some(repo) = site.repository()? {
        if repo.main_checkout().is_none() {
            return Err(format!(
                "{command}: refusing to run in {top}: git records no main checkout for its \
                 repository (its git directory is {common}), and a run's unit worktrees find the \
                 run's store at the main checkout; run from a clone with its own `.git` directory \
                 (`git clone {common} <dir>`) - reads, setup, graph build and status work here as \
                 they are.",
                top = repo.toplevel.display(),
                common = repo.common_dir.display(),
            ));
        }
    }
    main_worktree_or_refuse(site, command)
}

/// [`resolve_main_worktree_or_refuse`] over the site of the command's working directory.
fn main_worktree_or_refuse(site: &Site, command: &str) -> Result<String, String> {
    let toplevel = site.toplevel()?;
    if toplevel.is_empty() {
        return Ok(String::new());
    }
    let Some(main_root) = site.main_root()? else {
        return Ok(toplevel);
    };
    let main_canon = canonical_or_spelled(&main_root);
    let top_canon = canonical_or_spelled(Path::new(&toplevel));
    if main_canon == top_canon {
        return Ok(toplevel);
    }
    Err(format!(
        "{command}: refusing to run from inside a linked worktree ({linked}) - the main \
         worktree is {main}. A linked worktree cannot itself hold the run branch checked out \
         (git already holds it there in the main tree), so continuing here would fail deep \
         inside branch setup with a raw git error instead of this one; re-run `{command}` from \
         the main worktree ({main}).",
        linked = top_canon.display(),
        main = main_canon.display(),
    ))
}

/// The whole name the run stream of the project `identity` scopes has in the store's file - the
/// name a read below the namespacing interface names it by: [`Namespaced::scoped_name`] of
/// [`conductor::STREAM`].
fn run_stream_of(identity: &str) -> String {
    Namespaced::scoped_name(identity, conductor::STREAM)
}

/// A resolved rigger store, as a store-opening COURIER (`emit`/`result`/`peers`) must see
/// it: the `.rigger` directory that actually holds the store (found
/// by walking UP from the cwd, never fabricated), the record its clone names in place of that
/// directory's own event log ([`record`](Self::record)), and the identity that scopes
/// its namespaced streams - bound to the store's OWNING ROOT, not the process cwd.
///
/// Binding identity to the owning root is the whole point of this type. Walking up already
/// finds the real store file when a courier runs from a nested git worktree; but the
/// STREAM the write lands in is chosen by the identity, and an identity read from the cwd's git
/// top-level would be, inside a git-linked worktree, the WORKTREE path (basename
/// `rigger-wt-...`), not the repo. So a walked-up write would silently misfile under
/// `proj-<worktree>-run` while the conductor keeps reading `proj-<repo>-run` - the spawn
/// stays parked (spec 05's charter defect). [`identity`](Self::identity) anchors identity
/// at the resolved root instead, so the write lands in the stream the conductor reads.
#[derive(Clone)]
struct StoreLocation {
    /// The `.rigger` store directory (`<root>/.rigger`) as the resolver found it, or `.rigger`
    /// relative to the working directory where a writer at the project root resolved it
    /// ([`store_to_write_in`]), so the files of a root whose path is not UTF-8 are still named.
    dir: PathBuf,
    /// The store's OWNING ROOT as the resolver found it, the directory `dir` lies in.
    owner: PathBuf,
    /// The event log this clone's `store.conn` names, by its whole path, where it names one on this
    /// machine and the embedded store is selected ([`StoreLocation::on_its_record`]); `None` where
    /// the log is `dir`'s own. What else a clone keeps (its lock, its graph, its progress store) is
    /// in `dir` whatever record it names.
    named: Option<String>,
}

impl StoreLocation {
    /// The store at `dir`, as a resolver found it, owned by the directory it lies in.
    fn at(dir: PathBuf) -> Self {
        let owner = dir.parent().map_or_else(|| dir.clone(), Path::to_path_buf);
        Self {
            dir,
            owner,
            named: None,
        }
    }

    /// This store on the record the `store.conn` in `conn_dir` names, where `selection` is the
    /// embedded store: the one step from a location to the log a command opens.
    fn on_its_record(
        self,
        conn_dir: &Path,
        selection: &StoreSelection,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        if !selection.is_sqlite() {
            return Ok(self);
        }
        let named = match store_conn_file(conn_dir)? {
            Some(NamedRecord::Local(record)) => Some(record),
            _ => None,
        };
        Ok(Self { named, ..self })
    }

    /// The file of this store's event log: the one this clone names, else the one in its own
    /// directory.
    fn record(&self) -> String {
        self.record_in(&self.dir)
    }

    /// [`record`](Self::record), a log in the clone's own directory spelled under `dir`.
    fn record_in(&self, dir: &Path) -> String {
        self.named
            .clone()
            .unwrap_or_else(|| store_file(dir, EVENT_LOG))
    }

    /// The episode archive as a report names it: under the clone's `.rigger`, or, beside a record
    /// this clone names, by its whole path.
    fn archive_named(&self) -> String {
        match &self.named {
            Some(record) => archive_beside(record),
            None => format!("{RIGGER_DIR}/{}", rigger::retention::EPISODE_ARCHIVE),
        }
    }

    /// The record this clone is set to in place of its own (spec 215), as its status says it: the
    /// local one it names, or the server `selection` is, without its credentials; `None` for a clone
    /// on its own.
    fn set_to(&self, selection: &StoreSelection) -> Option<String> {
        match selection {
            StoreSelection::Sqlite => self.named.clone(),
            StoreSelection::Server(conn) => Some(rigger::eventstore::endpoint_label(conn)),
        }
    }

    /// This store's context graph, opened for one fold: the one opener every command that appends
    /// and then folds hands [`contextgraph::Fold::of`] (directly or through
    /// [`mcpserver::emit_event`]), so each folds into the `graph.db` its store owns, under the
    /// store's identity, opened for write ([`open_graph_for_write`]) under the store `selection`
    /// the command resolved.
    fn graph(
        &self,
        selection: &StoreSelection,
    ) -> Result<Box<dyn RecordFold>, contextgraph::Error> {
        let identity = self.identity().map_err(contextgraph::Error)?;
        open_graph_for_write(self, &identity, selection).map(|g| Box::new(g) as Box<dyn RecordFold>)
    }

    /// A store file path (`events.db` / `graph.db`) under the resolved `.rigger/`, as the
    /// `&str` the sqlite `Store` / `Projector` opens.
    fn file(&self, name: &str) -> String {
        store_file(&self.dir, name)
    }

    /// The whole name this project's run stream has in the store's file: [`run_stream_of`] this
    /// store's [`identity`](Self::identity).
    fn run_stream(&self) -> Result<String, String> {
        Ok(run_stream_of(&self.identity()?))
    }

    /// The identity scoping this store's namespaced streams, bound to the store's OWNING
    /// ROOT (the parent of the resolved `.rigger/`), NOT the process cwd - so a courier
    /// walked up from a nested git worktree records into the same `proj-<repo>-run` stream
    /// the conductor reads, never a `proj-<worktree>-run` misfile (spec 05). An error when git
    /// refuses inside the repository holding the store ([`project_identity_at`]), and where this
    /// clone names a record and has no project id, since its directory's name would keep its runs
    /// apart from every other clone's.
    fn identity(&self) -> Result<String, String> {
        self.identity_in(&Site::of(&self.owner()))
    }

    /// [`identity`](Self::identity), with the owning root's git top-level read from the
    /// discovery of `site`, the site the store was resolved from ([`Site::toplevel_of`]).
    fn identity_in(&self, site: &Site) -> Result<String, String> {
        let root = self.owner();
        let toplevel = site.toplevel_of(&root)?;
        if let Some(record) = &self.named {
            if read_project_id(identity_base(&toplevel, &root)).is_none() {
                return Err(format!(
                    "{}, which the clones of a project share by its \
                     {RIGGER_DIR}/{PROJECT_ID_FILE}, and this clone has none: copy the one \
                     another clone has here, or, in the project's first clone, run `rigger \
                     setup`, which makes one",
                    names_the_record(&root.join(RIGGER_DIR).join(STORE_CONN), record)
                ));
            }
        }
        Ok(project_identity_from(&toplevel, &root))
    }

    /// This store's directory under its owning root ([`owner`](Self::owner)), whichever way the
    /// resolver spelled `dir`, so a writer at the project root names the same files as a reader
    /// below it.
    fn absolute_dir(&self) -> PathBuf {
        self.dir
            .file_name()
            .map_or_else(|| self.dir.clone(), |name| self.owner.join(name))
    }

    /// The store's OWNING ROOT: the directory its `.rigger/` lies in, as the resolver found it.
    /// Every reading of the owning root - [`identity`](Self::identity),
    /// [`repo_root`](Self::repo_root), the identity migration ([`migrate_identity_at`]) and the
    /// registry refresh - is this one.
    fn owner(&self) -> PathBuf {
        self.owner.clone()
    }

    /// The repo root this store lives under (spec 83, criterion 2): the SAME OWNING root
    /// [`identity`](Self::identity) binds to (the parent of the resolved `.rigger/`), NEVER
    /// the process's raw cwd. A courier invoked from a nested unit worktree -
    /// the documented, walk-up-supported shape [`require_store_dir`] exists for - has a
    /// DIFFERENT git toplevel than the main repo whose scratch root the `rigger run` host
    /// (always run from the repo root) touches a spawn's liveness marker under; resolving the
    /// scratch root from that raw cwd instead of this owning root makes `rigger status`/`rigger
    /// watch` read back "no marker" for an agent that is demonstrably alive and heartbeating
    /// (spec 83's Problem statement). Empty when the owning root ([`owner`](Self::owner)) has no
    /// UTF-8 path.
    fn repo_root(&self) -> String {
        self.owner().to_str().map(String::from).unwrap_or_default()
    }
}

/// The shared `defaults.workdir`/`defaults.max_retries` resolver EVERY production reader of
/// those two fields delegates to (spec 83 criterion 2), but for [`watch_poll`], which reads
/// [`workflow_defaults`] itself for the obligation age bound too: [`cmd_status`],
/// [`reclaim_spawn_scratch`] and `rigger mcp --spawn` ([`cmd_mcp`]) (round 2 + round 3's `loc`,
/// resolved by [`require_store_dir`]'s owning-root walk), plus [`cmd_dash`] and `cmd_replay` (round
/// 3, each passing a `StoreLocation` built from ITS OWN pre-existing repo/cwd resolution -
/// `cmd_dash`'s raw process cwd and `cmd_replay`'s [`git_repo`] - unchanged by this function;
/// see each caller's own doc comment for why). Its read is [`workflow_defaults`], the binary's one
/// call of [`config_store::read_scratch_defaults`], NEVER [`config::load`]: `config::load` additionally
/// requires a fully loadable `.rigger/agents/` fleet AND a passing [`config::Config::validate`]
/// just to learn two string/int fields - a committed `.rigger/workflow.yml` may declare a gate
/// whose `requires` names an executable, which `validate` rejects whenever it is off PATH,
/// so ANY environment invoking one of these commands without it on PATH would silently lose a
/// configured `defaults.workdir` (and `defaults.max_retries`) via a call site's own
/// `.unwrap_or_default()` over `config::load`'s `Err`. Separately, for the THREE `loc`-from-
/// `require_store_dir` callers, `loc.dir` is `<owning-root>/.rigger` - the SAME owning root
/// [`StoreLocation::repo_root`] resolves the scratch root from, never a nested unit
/// worktree's own cwd (round 1's original defect). [`config_store::read_scratch_defaults`] requires
/// neither a loadable fleet nor a passing validate, so it can never regress on either axis.
/// Absent/unreadable resolves to `("", 0)`, matching [`config_store::read_scratch_workdir`]'s own
/// tolerant-absent contract. `rigger reset` is the one reader that must NOT degrade - its
/// live-writer guard may only refuse, and a lost `defaults.workdir` would hide a live spawn's
/// marker - so it reads [`config_store::read_scratch_workdir`] fail-closed instead
/// ([`hygiene::ResetEnv`]).
fn scratch_defaults(loc: &StoreLocation) -> (String, u32) {
    let (d, _) = workflow_defaults(loc);
    (d.workdir, d.max_retries)
}

/// The binary's one fail-soft read of the `defaults:` block (spec 138): the one call of
/// [`config_store::read_scratch_defaults`] over `loc.dir`'s `workflow.yml`, answering its
/// `Defaults` and no error, or, over a workflow that read refuses, the default `Defaults` and
/// that read's error. An absent workflow reads as the default `Defaults` with no error.
/// [`scratch_defaults`] reads through it and takes the `Defaults` alone, as `rigger watch`'s poll
/// ([`watch_poll_over`]) does for its scratch workdir and obligation age bound, and the read of what
/// is owed ([`read_owed`]) takes both, saying that error in its bound line.
fn workflow_defaults(loc: &StoreLocation) -> (config::Defaults, Option<config::Error>) {
    match config_store::read_scratch_defaults(&loc.dir) {
        Ok(defaults) => (defaults, None),
        Err(e) => (config::Defaults::default(), Some(e)),
    }
}

/// The [`StoreLocation`] a SERVER-backed project resolves to, anchored at `site`. The server
/// holds ONE remote store, so there is no local `events.db` to walk to: identity binds to the
/// OWNING root (the main repo root - correct even from a nested worktree, exactly as the sqlite
/// walk's identity does), and [`resolve_store`] reaches the server by its connection string (the
/// resolved dir's `events.db` path is ignored for the server backend). This is the ONE
/// server-location authority every server-backed store access shares - the store-opening couriers
/// ([`require_store_dir`]) that WRITE and the residue scan's run-liveness read ([`read_run_units`])
/// that READS - so a server-configured project resolves the SAME store from every path (spec 48,
/// "one resolution authority"), never a second parallel mapping that could drift.
fn server_store_location(site: &Site) -> Result<StoreLocation, String> {
    Ok(StoreLocation::at(site.project_root()?.join(RIGGER_DIR)))
}

/// Marker error: [`require_store_dir`] found no `.rigger/events.db` at or above the cwd, or nothing
/// written yet at the record the clone names (spec
/// 94 criterion 5 round 2 - the checkin adjudication reject on `adv-u94c5-setup-wires-a-
/// command-that-hard-fails-with-no-run-yet`). `cmd_status`'s `--line` path downcasts on this
/// SPECIFIC type, never a string match on the message it carries, to degrade to a graceful
/// placeholder instead of the CLI's hard error; every other caller of `require_store_dir`
/// (and every OTHER failure `--line` itself can hit) still propagates it exactly as the plain
/// error it replaces - only the message text moved into a named type, byte-for-byte.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
struct NoStoreFound {
    /// Why no store was found, as the command says it.
    message: String,
    /// The `.rigger/` at the project root a reader reads as the empty store it is, where it is
    /// made or the command runs at the root itself; `None` below a root that holds none, where the
    /// message is the one sentence naming `rigger setup` there ([`no_store_at_the_root`]).
    root_store: Option<PathBuf>,
}

/// Resolve the `.rigger` store a store-opening COURIER command (`emit`/`result`/`peers`) must
/// use, REFUSING rather than fabricating a fresh empty store when neither
/// the current directory nor any ancestor holds one (spec 05, done-when: "store-opening
/// commands refuse (or walk up) instead of fabricating a fresh `.rigger/events.db` when run
/// from a cwd with no existing store").
///
/// The defect this closes: a courier run from the WRONG cwd - most plausibly a unit
/// worktree, which carries the tracked `.rigger/workflow.yml` + agents but NOT the
/// machine-local, gitignored `.rigger/events.db` - used to `create_dir_all(.rigger)` +
/// `Store::open` a brand-new empty store there, record into that dead store, and print
/// success while the real spawn stayed parked forever in the project's actual run stream.
/// Walking up finds the real store when the cwd is a SUBDIRECTORY (or a nested worktree) of
/// the project root, and a clone that names a record is on it from wherever in the clone the
/// command runs, with no walk; refusing (when no ancestor has one) surfaces the wrong-cwd mistake
/// instead of silently swallowing the write. The returned [`StoreLocation`] additionally
/// binds identity to the resolved root, so a walked-up write lands in the stream the
/// conductor reads (see [`StoreLocation::identity`]). The run driver (`rigger run`) is
/// deliberately NOT routed through here: it legitimately BOOTSTRAPS the store on the first
/// run of a fresh project. Below a project root that holds no `.rigger/` at all it refuses in
/// the one sentence a writer refuses with there ([`no_store_at_the_root`]), naming `rigger setup`
/// at the root; a reader that answers without a store ([`store_if_any`]) reads either refusal as
/// no store.
///
/// `if_moved` is what the command does where the record moved ([`IfMoved`]).
fn require_store_dir(
    if_moved: IfMoved,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    require_store_dir_in(&Site::here(), if_moved)
}

/// [`require_store_dir`], resolved from `site` rather than the cwd.
fn require_store_dir_in(
    site: &Site,
    if_moved: IfMoved,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    let (loc, selection) = found_store_dir_in(site)?;
    if_moved.meet(&loc, &selection)?;
    Ok((loc, selection))
}

/// The store [`require_store_dir_in`] resolves from `site`, wherever its record is now.
fn found_store_dir_in(
    site: &Site,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    // Checked BEFORE store_selection/the walk so a fenced courier never even reads the real
    // backend config or touches the ambient filesystem above `cwd` - a fenced gate sees strictly
    // less ambient state, never more. Unset (every caller that is not a gate's own spawned
    // process), resolution is byte-identical to before this fence existed.
    if let Some(fenced) = fenced_store(site)? {
        return Ok(fenced);
    }
    let sel = store_selection_in(site, None, None)?;
    let cwd = site.located()?;
    // A server-backed project shares ONE remote store; there is no local `events.db` to walk to,
    // so a courier binds identity to the OWNING root (the main repo root, correct even from a
    // nested worktree, exactly as the sqlite walk's identity does) and lets `resolve_store` reach
    // the server - closing the state-fracture where a worker's bare `rigger result` wrote to local
    // sqlite while the run lived on the server. The same [`server_store_location`] the residue
    // scan's read resolves through, so write and read agree on the one server store.
    if !sel.is_sqlite() {
        return Ok((server_store_location(site)?, sel));
    }
    // A clone that names a record has none of its own to walk to: its location is its root's
    // `.rigger`, from wherever in the clone the command runs.
    let conn_dir = config_rigger_dir(site)?;
    let naming = StoreLocation::at(conn_dir.clone()).on_its_record(&conn_dir, &sel)?;
    if let Some(record) = &naming.named {
        if sel.log_absent(record) {
            return Err(Box::new(NoStoreFound {
                message: format!(
                    "no rigger store found: {}, and no run has written it yet: `rigger run \
                     <spec>` starts one there; refusing to make an empty one",
                    names_the_record(&conn_dir.join(STORE_CONN), record)
                ),
                root_store: Some(conn_dir),
            }));
        }
        return Ok((naming, sel));
    }
    let walk = walk_stores_in(site)?;
    let Some(dir) = walk.dir else {
        // Below a root that holds no `.rigger/` at all, the store this resolves to is one
        // `rigger setup` has not made: said in the one sentence a writer refuses with there.
        let root = site.project_root()?;
        let root_store = root.join(RIGGER_DIR);
        if !at_the_root(cwd, &root) && !root_store.is_dir() {
            return Err(Box::new(NoStoreFound {
                message: no_store_at_the_root(cwd, &root),
                root_store: None,
            }));
        }
        return Err(Box::new(NoStoreFound {
            message: format!(
                "no rigger store found: neither {} nor any parent directory has an initialized \
                 {RIGGER_DIR}/events.db. This usually means the command ran from the wrong \
                 directory (e.g. a unit worktree, whose {RIGGER_DIR} is not the run's store). \
                 Run it from the project root that owns the run; refusing to fabricate a fresh \
                 empty store here.",
                cwd.display()
            ),
            root_store: Some(root_store),
        }));
    };
    // Outermost store wins (spec 08 item 6): a NEARER shadow `events.db` (inside a unit
    // worktree or a scratch dir) must never SILENTLY eclipse the repo root's real run
    // stream. When the bounded walk bypassed one, name BOTH the bypassed shadow and the
    // chosen outermost store on stderr so the misfiling hazard is seen, not discovered.
    // (`validate`'s residue scan keeps its own shadow-store warning; this is the
    // courier-time notice at the exact moment a write is about to be routed.)
    for shadow in &walk.shadows {
        rigger::whole_line::say(format_args!(
            "store: warning: bypassing a nearer shadow store at {} in favor of the outermost \
             store at {} (a shadow store never eclipses the real run stream)",
            shadow.display(),
            dir.display()
        ));
    }
    Ok((StoreLocation::at(dir), sel))
}

/// The directory the gate store fence names (spec 70 criterion 3), when [`STORE_FENCE_ENV`] is set
/// and not blank: the gate runner (`gate::ExecRunner::run`) pins it around a unit-worktree gate's
/// spawned process, so a store-opening command that process runs (a test invoking `rigger
/// emit`/`result`/`peers`) resolves to that scratch directory, never to the repository's LIVE
/// store.
fn store_fence() -> Option<PathBuf> {
    let fenced = std::env::var(STORE_FENCE_ENV).ok()?;
    let fenced = fenced.trim();
    (!fenced.is_empty()).then(|| PathBuf::from(fenced))
}

/// The fenced store ([`store_fence`]), its directory created, under the local sqlite selection;
/// `None` when no fence is set. The fenced location is a scratch sibling ExecRunner names but never
/// creates (it must not create it INSIDE target_dir, which cargo owns and may wipe - see
/// ExecRunner::run), and sqlite refuses to create a database file in a directory that does not yet
/// exist, so an uncreated fence would fail every fenced command outright instead of landing it in
/// an isolated EMPTY store. Creating it here, in the one helper every store resolution that honours
/// the fence funnels through, covers every caller of the variable alike.
fn fenced_store(
    site: &Site,
) -> Result<Option<(StoreLocation, StoreSelection)>, Box<dyn std::error::Error>> {
    let Some(fence) = store_fence() else {
        return Ok(None);
    };
    let dir = site.dir.join(fence);
    std::fs::create_dir_all(&dir)?;
    Ok(Some((StoreLocation::at(dir), StoreSelection::Sqlite)))
}

/// The store a command that writes what is kept beside the record and not on it (`graph build`,
/// `playbooks --rebuild`, `setup`) uses, resolved from `site` ([`store_to_write_with`]): one whose record
/// moved is said to have ([`IfMoved::Say`]).
fn store_to_write_in(
    site: &Site,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    store_to_write_with(site, None, None, IfMoved::Say)
}

/// The store a writer uses, resolved from `site`, the cwd's ([`Site::here`]), its backend selected with
/// the command's own flags where it takes any ([`store_selection_in`]). At the project root
/// ([`Site::project_root`]) it is the root's own `.rigger/`, made when absent and spelled relative
/// to the cwd: the one place a store is created. Anywhere else (a subdirectory, a linked worktree)
/// it is the fenced store where a gate set one ([`fenced_store`]), else the `.rigger/` at the
/// project root, which `rigger init` or `rigger setup` made there; where the root holds none it
/// refuses, naming the root and `rigger setup`, so a writer never makes a store in the directory it
/// runs in below the root. `if_moved` is what the command does where the record moved ([`IfMoved`]): one
/// that records on it (`run`, `critique`, `canary`) is refused.
fn store_to_write_with(
    site: &Site,
    flag_store: Option<StoreKind>,
    flag_conn: Option<&str>,
    if_moved: IfMoved,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    let here = site.located()?;
    let root = site.project_root()?;
    let loc = if at_the_root(here, &root) {
        let dir = PathBuf::from(RIGGER_DIR);
        std::fs::create_dir_all(&dir)?;
        StoreLocation {
            dir,
            owner: here.to_path_buf(),
            named: None,
        }
    } else if let Some(fenced) = fenced_store(site)? {
        return Ok(fenced);
    } else {
        let dir = root.join(RIGGER_DIR);
        if !dir.is_dir() {
            return Err(no_store_at_the_root(here, &root).into());
        }
        StoreLocation::at(dir)
    };
    let selection = store_selection_in(site, flag_store, flag_conn)?;
    let loc = loc.on_its_record(&config_rigger_dir(site)?, &selection)?;
    if_moved.meet(&loc, &selection)?;
    Ok((loc, selection))
}

/// The store a command that only READS it opens, resolved from `site`: the store
/// [`require_store_dir_in`] resolves, else, where none holds a log yet, the `.rigger/` at the
/// site's project root ([`Site::project_root`]), whose absent log a reader reads as the empty one
/// it is. Below a root that holds no `.rigger/` at all it refuses as [`require_store_dir_in`]
/// does, naming `rigger setup` at the root; it never reads a store in the directory it runs in. One
/// whose record moved is said to have ([`IfMoved::Say`]).
fn store_to_read_in(
    site: &Site,
) -> Result<(StoreLocation, StoreSelection), Box<dyn std::error::Error>> {
    match require_store_dir_in(site, IfMoved::Say) {
        Err(e) => match e
            .downcast_ref::<NoStoreFound>()
            .and_then(|n| n.root_store.clone())
        {
            Some(dir) => {
                let selection = store_selection_in(site, None, None)?;
                let loc =
                    StoreLocation::at(dir).on_its_record(&config_rigger_dir(site)?, &selection)?;
                Ok((loc, selection))
            }
            None => Err(e),
        },
        found => found,
    }
}

/// The store a report on the current run (`rigger status`, `rigger watch`) reads, resolved from
/// the cwd ([`Site::here`]), or `None` where the project is set up and no run has written its log
/// yet: the root's `.rigger/` exists ([`NoStoreFound::root_store`]) and holds no `events.db`, so
/// the report says no run is recorded. Where no `.rigger/` exists at the root either it refuses as
/// [`require_store_dir_in`] does, naming the wrong directory or `rigger setup`. `if_moved` is what the
/// report does where the record moved ([`IfMoved`]): a watch says so itself, once and not at each poll.
fn store_to_report(
    if_moved: IfMoved,
) -> Result<Option<(StoreLocation, StoreSelection)>, Box<dyn std::error::Error>> {
    match require_store_dir(if_moved) {
        Err(e) => match e.downcast_ref::<NoStoreFound>() {
            Some(NoStoreFound {
                root_store: Some(dir),
                ..
            }) if dir.is_dir() => Ok(None),
            _ => Err(e),
        },
        found => found.map(Some),
    }
}

/// Whether `here` is the project `root` itself, compared as the filesystem resolves both.
fn at_the_root(here: &Path, root: &Path) -> bool {
    canonical_or_spelled(here) == canonical_or_spelled(root)
}

/// The one sentence a command run at `here`, below a project `root` that holds no `.rigger/`,
/// refuses with: the store it resolves to is the root's, which `rigger setup` makes there, and
/// no command makes one anywhere else. Every store resolution (the readers' and the writers')
/// words it here.
fn no_store_at_the_root(here: &Path, root: &Path) -> String {
    format!(
        "no rigger store at {}, the one store {} resolves to: run `rigger setup` in {} to make \
         it; no command makes a store anywhere else",
        root.join(RIGGER_DIR).display(),
        here.display(),
        root.display()
    )
}

/// `dir` as the filesystem resolves it (symbolic links and `..` segments followed), or as spelled
/// where it cannot be resolved: the one form two directories are compared in.
fn canonical_or_spelled(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// The clone at `dir` as it stands now: its full path and this machine's name.
fn clone_at(dir: &Path) -> (String, String) {
    let path = canonical_or_spelled(dir).to_string_lossy().into_owned();
    (path, rigger_process::host::host_name())
}

/// Whose the records of the clone holding the store at `loc` are (spec 215), of no run yet: its
/// full path, the host it is known by and the orchestrator its environment names. That host is this
/// machine, or, where the machine was renamed since, the one its own records name ([`known_host`]),
/// so its run stays its own to every reader.
fn clone_stamp(loc: &StoreLocation) -> Stamp {
    let (path, host) = clone_at(&loc.owner());
    let host = known_host(loc, &path).unwrap_or(host);
    Stamp::of_clone(&path, &host, std::env::var(ORCHESTRATOR_ENV).ok())
}

/// The clone whose store is at `loc` ([`clone_stamp`]).
fn this_clone(loc: &StoreLocation) -> CloneId {
    owned(clone_stamp(loc).clone_id())
}

/// The host the newest record of the progress store at `loc` names, where it names the clone at
/// `path`: that store is the clone's own whatever record it is set to, each driver writes to it as
/// it starts to drive, and a move of the record onto a server keeps that name in it. `None` where the clone has no such store, which is never made here, and where
/// it cannot be read.
fn known_host(loc: &StoreLocation, path: &str) -> Option<String> {
    let progress_db = loc.file("progress.db");
    if !Path::new(&progress_db).exists() {
        return None;
    }
    let store = Store::open(&progress_db).ok()?;
    let before = store.log_head().ok()??.checked_sub(1)?;
    let newest = store.read_all_page(before, &Filter::default(), 1).ok()?;
    let (clone, host) = runscope::stamp::clone_of(newest.first()?)?;
    (clone == path).then(|| host.to_string())
}

/// Whose this process's records are, as the run that launched the session it runs in handed it
/// down ([`Stamp::handed_env`]), and `None` at a terminal. It is never worked out again here: a
/// session's directory is its worktree, and the newest run on the record may be another clone's.
fn handed_stamp() -> Option<Stamp> {
    Stamp::handed(|var| std::env::var(var).ok())
}

/// The spawn whose session this is: the one `named`, else the one the host exported to its session
/// ([`SPAWN_ENV`](rigger::driver::SPAWN_ENV)), an empty one naming nobody; `None` at a terminal.
fn session_spawn(named: Option<&str>) -> Option<String> {
    let names_one = |spawn: &String| !spawn.is_empty();
    let exported = || std::env::var(rigger::driver::SPAWN_ENV).ok();
    let named = named.map(String::from).filter(names_one);
    named.or_else(|| exported().filter(names_one))
}

/// The id of the run a session's own record is of: the run `handed` names, else, for a session
/// handed none, its clone's current run's, empty when that clone has started none. It reads the
/// run's `RunStarted` alone ([`runscope::read::read_session_run_id`]), never the run's events or the
/// knowledge carried into it, since the stop hook runs at every stop of every writer under a timeout.
fn session_run_id(
    handed: Option<&Stamp>,
    run_store: &dyn EventStore,
) -> Result<String, Box<dyn std::error::Error>> {
    let handed = handed.and_then(Stamp::run);
    let run = runscope::read::read_session_run_id(run_store, conductor::STREAM, handed);
    Ok(run?)
}

/// `act`, which reads, over this project's run store: the `events.db` log of the store
/// [`require_store_dir`] resolves, scoped by that store's identity, handed with the location and
/// selection it was resolved at, and said to have moved where it did ([`IfMoved::Say`]). The store
/// borrows its backend, so it is handed to `act` rather than returned.
fn over_the_run_store<T>(
    act: impl FnOnce(
        &StoreLocation,
        &StoreSelection,
        &dyn EventStore,
    ) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    let (loc, selection) = require_store_dir(IfMoved::Say)?;
    over_the_run_store_at(&loc, &selection, |store| act(&loc, &selection, store))
}

/// `act` over the run store at `loc`, opened as [`over_the_run_store`] opens it, for a caller that
/// already holds the store's location and selection. What is appended through it says whose it is
/// (spec 215): a run's session's is its run's ([`handed_stamp`]), and what is made at a terminal is
/// this clone's and of the run live in it as the record lands ([`Namespaced::at_a_terminal`]).
fn over_the_run_store_at<T>(
    loc: &StoreLocation,
    selection: &StoreSelection,
    act: impl FnOnce(&dyn EventStore) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    over_the_backend(resolve_store(selection, &loc.record())?.as_ref(), loc, act)
}

/// `act` over `backend`, open already, as the run store at `loc` ([`over_the_run_store_at`]).
fn over_the_backend<T>(
    backend: &dyn EventStore,
    loc: &StoreLocation,
    act: impl FnOnce(&dyn EventStore) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    let store = Namespaced::new(backend, &loc.identity()?);
    act(&match handed_stamp() {
        Some(handed) => store.stamped(Some(handed)),
        None => store.at_a_terminal(clone_stamp(loc)),
    })
}

/// How a [`KeptStore`] opens a store: [`resolve_store`], but in a test.
type OpenStore =
    dyn Fn(&StoreSelection, &str) -> Result<Box<dyn EventStore>, Box<dyn std::error::Error>> + Send;

/// The run store as one loop of a `rigger watch` reads it, look after look: a server's is opened at the
/// first look, where the look before failed, and where the clone's record is another by now, and is kept
/// open otherwise. A local file is opened for each look, since a reset may put another in its place.
struct KeptStore {
    open: Box<OpenStore>,
    /// The server's store the last look read, with the selection it was opened by.
    kept: Option<(StoreSelection, Box<dyn EventStore>)>,
}

impl Default for KeptStore {
    fn default() -> Self {
        Self {
            open: Box::new(resolve_store),
            kept: None,
        }
    }
}

impl KeptStore {
    /// [`over_the_run_store_at`], for one look of the loop.
    fn over<T>(
        &mut self,
        loc: &StoreLocation,
        selection: &StoreSelection,
        act: impl FnOnce(&dyn EventStore) -> Result<T, Box<dyn std::error::Error>>,
    ) -> Result<T, Box<dyn std::error::Error>> {
        let backend = match self.kept.take().filter(|(of, _)| of == selection) {
            Some((_, backend)) => backend,
            None => (self.open)(selection, &loc.record())?,
        };
        let read = over_the_backend(backend.as_ref(), loc, act)?;
        if !selection.is_sqlite() {
            self.kept = Some((selection.clone(), backend));
        }
        Ok(read)
    }
}

/// `act`, which records, over this project's run stream in the store [`require_store_dir`] resolves,
/// refused where its record moved ([`IfMoved::Refuse`]), opened as [`over_the_run_store_at`] opens it,
/// read through untouched and appended through a folding
/// store, whose graph is opened only after the append (spec 101).
fn on_the_run<T>(
    act: impl FnOnce(&StoreLocation, &dyn EventStore) -> Result<T, Box<dyn std::error::Error>>,
) -> Result<T, Box<dyn std::error::Error>> {
    let (loc, selection) = require_store_dir(IfMoved::Refuse)?;
    over_the_run_store_at(&loc, &selection, |store| {
        let graph = || loc.graph(&selection);
        let folding = rigger::ingest::FoldingStore::new(store, Some(graph), &stderr_line);
        act(&loc, &folding)
    })
}

/// The context graph a read-only graph verb (`rigger graph --around`/`--show`) answers from: the
/// `graph.db` of the store [`require_store_dir`] resolves from `site`, under that store's identity. A read run
/// from a linked worktree so answers from the owning repository's graph, and one run under the
/// gate store fence from the fence - never from a `graph.db` opened in the working directory,
/// which a worktree does not carry and which would answer every lookup empty. A project with no
/// store yet (set up before any run) reads its root's `.rigger/` ([`store_to_read_in`]), so a
/// lookup there still answers its not-found note instead of refusing; every other resolution
/// failure propagates.
fn owning_graph_to_read(site: &Site) -> Result<Projector, Box<dyn std::error::Error>> {
    let (loc, _selection) = store_to_read_in(site)?;
    open_graph_to_read(&loc.file("graph.db"), &loc.identity_in(site)?)
}

/// The site each open of a reader (the graph reader, a grounder's heads) reads through. A reader
/// built and opened in one step (a `rigger graph` read, a dashboard request) serves its first
/// open from its own site, whose discovery its build just made, and a reader held from its build
/// to a later first open (the MCP session's, a run's) asks anew for that open too; every later
/// open of either reads a site at the same directory that asks anew where the repository lies.
/// No open reads a discovery made before its own call.
pub(crate) struct SiteOpens<S> {
    site: S,
    /// Whether the next open asks anew: false only before a one-step reader's first open.
    asks_anew: std::sync::atomic::AtomicBool,
}

impl<S: std::borrow::Borrow<Site>> SiteOpens<S> {
    /// The opens of a reader built and opened in one step.
    pub(crate) fn new(site: S) -> Self {
        Self::asking(site, false)
    }

    /// The opens of a reader held from its build to a later first open.
    pub(crate) fn held(site: S) -> Self {
        Self::asking(site, true)
    }

    fn asking(site: S, asks_anew: bool) -> Self {
        Self {
            site,
            asks_anew: std::sync::atomic::AtomicBool::new(asks_anew),
        }
    }

    /// The reader's own site.
    fn site(&self) -> &Site {
        self.site.borrow()
    }

    /// `open` run over the site this open reads ([`SiteOpens`]).
    pub(crate) fn open<T>(&self, open: impl FnOnce(&Site) -> T) -> T {
        if self
            .asks_anew
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            open(&self.site().anew())
        } else {
            open(self.site())
        }
    }
}

/// The context graph a reader reads (7.3): the record graph `records` composed with the code
/// view of the operator checkout's head, compared with the caller's worktree, the tree its `site`
/// lies in. A reader in a unit worktree reads the operator checkout's store, which owns
/// `.rigger/`. Each open asks where the repository lies, once ([`SiteOpens`]).
pub(crate) struct ReadGraph<'r> {
    records: &'r Projector,
    opens: SiteOpens<&'r Site>,
}

impl<'r> ReadGraph<'r> {
    /// The reader at `site`, comparing with the tree it lies in ([`Site::tree`]), built and
    /// opened in one step ([`SiteOpens::new`]).
    pub(crate) fn new(records: &'r Projector, site: &'r Site) -> Result<Self, String> {
        Self::over(records, SiteOpens::new(site))
    }

    /// [`ReadGraph::new`] for a reader held from its build to a later first open
    /// ([`SiteOpens::held`]).
    pub(crate) fn held(records: &'r Projector, site: &'r Site) -> Result<Self, String> {
        Self::over(records, SiteOpens::held(site))
    }

    fn over(records: &'r Projector, opens: SiteOpens<&'r Site>) -> Result<Self, String> {
        opens.site().tree()?;
        Ok(Self { records, opens })
    }
}

impl ReadGraph<'_> {
    /// The graph as it stands now under `filter`, with the groupings at `resolution` read beside
    /// the stored ones ([`rigger_domain::composed::Composed::at`]), or why it cannot be read: the
    /// open a reader of one grain makes.
    pub(crate) fn open_at(
        &self,
        filter: rigger_domain::code_view::ViewFilter,
        resolution: f64,
    ) -> Result<Box<dyn ContextGraph + '_>, contextgraph::Error> {
        let head = self.head().map_err(contextgraph::Error)?;
        Ok(Box::new(self.composed_at(&head, filter, resolution)?))
    }

    /// [`Self::open_at`] opened for its whole graph alone
    /// ([`rigger_domain::composed::Composed::whole_at`]): the read of the dash's graph view, its
    /// code half taken from `held` when it is given and holds this read
    /// ([`rigger_domain::composed::Composed::whole_held_at`]).
    pub(crate) fn open_whole_at(
        &self,
        filter: rigger_domain::code_view::ViewFilter,
        resolution: f64,
        held: Option<&rigger_domain::composed::WholeMemo>,
    ) -> Result<rigger_domain::composed::WholeOpen<'_>, contextgraph::Error> {
        use rigger_domain::composed::Composed;
        let head = self.head().map_err(contextgraph::Error)?;
        let honesty = rigger_domain::composed::Honesty::of(&head);
        let view = &*head.view;
        match held {
            Some(held) => {
                Composed::whole_held_at(self.records, view, filter, honesty, resolution, held)
            }
            None => Composed::whole_at(self.records, view, filter, honesty, resolution),
        }
    }

    /// The decisions and findings two hops from `seeds` over `head` and the label of the read
    /// ([`rigger_domain::composed::Composed::records_around`]), or why they cannot be read: the
    /// read of the dash's state request, a code half it resolves whole held in `held` when that is
    /// given.
    pub(crate) fn records_around(
        &self,
        head: &rigger_domain::code_view::Head,
        seeds: &[String],
        held: Option<&rigger_domain::composed::WholeMemo>,
    ) -> Result<(contextgraph::Graph, rigger_domain::composed::Label), contextgraph::Error> {
        use rigger_domain::composed::{Composed, Honesty};
        Composed::records_around(self.records, &*head.view, Honesty::of(head), seeds, held)
    }

    /// The graph composed over `head` under `filter`, the groupings at `resolution` beside the
    /// stored ones.
    fn composed_at(
        &self,
        head: &rigger_domain::code_view::Head,
        filter: rigger_domain::code_view::ViewFilter,
        resolution: f64,
    ) -> Result<rigger_domain::composed::Composed<'_>, contextgraph::Error> {
        rigger_domain::composed::Composed::at(
            self.records,
            &*head.view,
            filter,
            rigger_domain::composed::Honesty::of(head),
            resolution,
        )
    }
}

impl OpenGraph for ReadGraph<'_> {
    fn head(&self) -> Result<rigger_domain::code_view::Head, String> {
        self.opens.open(|site| open_head(site, &site.tree()?))
    }

    fn head_in(&self, worktree: &Path) -> Result<rigger_domain::code_view::Head, String> {
        if worktree == self.opens.site().tree()? {
            return self.head();
        }
        open_head(&Site::of(worktree), worktree)
    }

    fn open_on(
        &self,
        head: &rigger_domain::code_view::Head,
        filter: rigger_domain::code_view::ViewFilter,
    ) -> Result<Box<dyn ContextGraph + '_>, contextgraph::Error> {
        let composed = self.composed_at(head, filter, community::DEFAULT_RESOLUTION)?;
        Ok(Box::new(composed))
    }

    /// The graph whose code half resolves near the ids `ask` reads (spec 6.3), over the one view
    /// of the head this answer opens, a node's doc read from the head's worktree as the extractor
    /// the store was opened with gives its text.
    fn answer(
        &self,
        filter: rigger_domain::code_view::ViewFilter,
        ask: &mut dyn FnMut(&dyn ContextGraph) -> Result<(), contextgraph::Error>,
    ) -> Result<(), contextgraph::Error> {
        let head = self.head().map_err(contextgraph::Error)?;
        let lines = rigger_store::code::WorktreeLines::new(&head.worktree);
        let composed =
            rigger_domain::composed::Composed::near_head(self.records, &head, filter, &lines)?;
        ask(&composed)
    }
}

/// The code store's view of the head of the project `site` lies in, how `worktree`, the tree of
/// `site`, differs from it, and why it is behind the head when it is.
fn open_head(site: &Site, worktree: &Path) -> Result<rigger_domain::code_view::Head, String> {
    use rigger_domain::code_view::OpenCodeView;
    project_code_store(site)?.head(worktree)
}

/// The tree source of the project `site` lies in: its repository's checkout when git holds it,
/// else the directory `worktree`, the tree of `site`. A git refusal finding the repository is
/// passed on, never read as no repository.
fn tree_source(
    site: &Site,
    worktree: &Path,
) -> Result<Box<dyn rigger_domain::code_view::TreeSource + Send + Sync>, String> {
    Ok(match site.repository()? {
        Some(checkout) => Box::new(rigger_worktree_git::tree_source::GitTreeSource::new(
            checkout.clone(),
        )),
        None => Box::new(rigger_store::code::DirTreeSource::new(worktree)),
    })
}

/// The episode archive of the event log at `record`: the file beside it, where a reset moves ended
/// runs' episodes and every reader of a whole history finds them.
fn archive_beside(record: &str) -> String {
    Path::new(record)
        .with_file_name(rigger::retention::EPISODE_ARCHIVE)
        .to_string_lossy()
        .into_owned()
}

/// The path to a database file (`events.db` / `graph.db`) inside a resolved store
/// directory, as the `&str` the sqlite `Store` / `Projector` opens.
fn store_file(dir: &Path, name: &str) -> String {
    dir.join(name).to_string_lossy().into_owned()
}

/// The stderr advisories `rigger result` prints from a single pre-write read of the run
/// stream, BEFORE it records. Two independent notes, both purely advisory - the record still
/// lands, because a record that reaches here over a standing result is a deliberate
/// `--supersede` ([`result_refusal`] refuses every other). ORPHAN: no `SpawnRequested` with
/// this id is in the stream, so nothing is parked under it - a typoed id would otherwise
/// silently strand the real spawn while the orphan result records against an id the run never
/// requested. SUPERSEDE: a `SpawnResult` for this id is already recorded (at position N), so
/// this write replaces the earlier outcome.
///
/// Pure over the already-read events (no I/O) so both rules are unit-testable without a
/// store, mirroring the other `rigger result` seams ([`parse_result_args`]/[`build_result`]).
fn result_advisories(events: &[Event], id: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if !spawn::is_recorded(events, id) {
        notes.push(format!(
            "result: note: no spawn request is recorded for {id:?}; recording an orphan \
             result (nothing is parked under this id)"
        ));
    }
    if let Some(e) = spawn::latest_results_lenient(events).get(id) {
        notes.push(format!(
            "result: note: {id:?} already has a recorded result at position {}; this \
             record supersedes it",
            e.position
        ));
    }
    notes
}

/// Why spawn `id` must not record again, once it has ENDED ([`spawn::ended_by`]: a real
/// result, never a liveness fault): `spawn <id> already ended (result at position N)`, naming
/// the result that ended it; `None` while it has not ended.
fn ended_refusal(events: &[Event], id: &str) -> Result<Option<String>, serde_json::Error> {
    if spawn::ended_by(events, id)?.is_none() {
        return Ok(None);
    }
    Ok(spawn::latest_result_event(events, id)?.map(|e| {
        format!(
            "spawn {id} already ended (result at position {})",
            e.position
        )
    }))
}

/// Why a plain `rigger result` for spawn `id` must not record: the spawn already ENDED
/// ([`ended_refusal`]) and the operator did not pass `--supersede`, the explicit repair that
/// replaces a standing result. `None` when it may record: nothing ended the spawn yet, only a
/// liveness fault answers it (the real result replaces that), or `supersede`.
fn result_refusal(
    events: &[Event],
    id: &str,
    supersede: bool,
) -> Result<Option<String>, serde_json::Error> {
    if supersede {
        return Ok(None);
    }
    Ok(ended_refusal(events, id)?
        .map(|refusal| format!("result: {refusal}; pass --supersede to replace it")))
}

/// The busy-refusal token a `rigger run` started beside a held step lock prints (see
/// [`acquire_step_lock`]). Every caller that tells "the lock is held" from any other failure of
/// the take (the live-run probes of `rigger reset` and `rigger setup`) keys on this exact
/// substring, so it is one named constant.
const STEP_BUSY_TOKEN: &str = "another `rigger run` is already running";

/// The step lock's file under `rigger_dir`, a project's `.rigger` directory.
fn step_lock(rigger_dir: &Path) -> PathBuf {
    rigger_dir.join("step.lock")
}

/// Acquire the exclusive advisory lock that SERIALIZES `rigger run`s, returning it held as a
/// [`HeldLock`] guard - released when it drops, explicitly, so a child forked meanwhile never
/// keeps it held, and by the OS when the process dies, so a crashed run never wedges the next. A
/// run holds it for its whole life (spec 105). A NON-blocking take: if a run already holds it,
/// refuse fast and loudly ([`STEP_BUSY_TOKEN`]) rather than blocking, and the refusal stands until
/// the operator re-runs it. See the call sites for why two at once corrupt the run.
///
/// `rigger_dir` is the `.rigger` directory the lock file ([`step_lock`]) lives under, so a caller
/// resolves it exactly as it resolves every other store file: the driver always runs against the
/// CWD-relative [`RIGGER_DIR`] (it just ensured that directory exists), while a probe run from a
/// nested worktree - [`refuse_derived_reset_if_live`]'s live-writer guard (spec 71, criterion 2) -
/// passes the STORE'S resolved [`StoreLocation::dir`] instead. A caller that instead hardcoded
/// [`RIGGER_DIR`] here would probe the wrong (or nonexistent) `.rigger` under its own cwd and
/// misread "not this repo's `.rigger`" as "the lock is held" - the false refusal a nested-worktree
/// caller must never produce.
fn acquire_step_lock(rigger_dir: &Path) -> Result<HeldLock, Box<dyn std::error::Error>> {
    let path = step_lock(rigger_dir);
    HeldLock::try_take(&path)?.ok_or_else(|| {
        format!(
            "{STEP_BUSY_TOKEN} in this repo (lock {}). Refusing to run concurrently: two \
             would race the run-branch checkout and the unit worktrees branched off HEAD, \
             corrupting the run. Wait for the running one to finish and retry.",
            path.display()
        )
        .into()
    })
}

/// The run-start sweep's liveness decision (spec 64, criterion 4 fix): given the outcome of
/// reading the records of this clone's own run ([`runscope::read::read_own_run`]), decide the live
/// branches `run_cli` hands to
/// `worktree::sweep_terminal` - or that the sweep must not run at all.
///
/// Fails CLOSED (`None`) on an unreadable stream, mirroring the fail-closed convention
/// `reclaim_orphan_scratch` and the run teardown already use: liveness can only be UNDER- not
/// OVER-determined, so when `store.read_stream` errors (a real failure class under WAL-mode
/// concurrent writers - see `SQLITE_BUSY_SNAPSHOT` in `eventstore/sqlite.rs`) this returns
/// `None` and prints a warning, which the caller reads as "skip the sweep entirely" - never as
/// an empty live set. An empty live set means "nobody is live" (still runs the sweep,
/// reclaiming everything the ancestry rule would), the OPPOSITE of "we don't know who is live" -
/// conflating the two would silently revert to the ancestry-only rule that force-removes a
/// live unit's empty-diff worktree mid-review.
fn live_branches_for_sweep(
    read: &Result<Vec<Event>, rigger::eventstore::Error>,
) -> Option<std::collections::HashSet<String>> {
    match read {
        Ok(events) => Some(current_run_units(events).live_branches),
        Err(e) => {
            rigger::whole_line::say(format_args!(
                "rigger run: scratch sweep skipped (liveness unreadable): {e}"
            ));
            None
        }
    }
}

/// Reap any process rooted in a leftover unit worktree `dir` (spec 23), then reclaim the dir -
/// the worktree half of the spec-34 orphan-sweep, the analog of [`reap_then_remove_dir`] for a
/// scratch entry git may still track. A killed run can leave a `rigger-wt-<slug>` worktree
/// still REGISTERED, so a plain `remove_dir_all` would strand a dangling admin entry; the removal
/// goes through [`rigger::worktree::remove_worktree_at`], which reaps `dir` first and whose `git
/// worktree remove --force` deregisters it (and tolerates a dirty tree).
///
/// A refusal from git is never answered by removing `dir` another way: git's list is read again,
/// and `dir` goes off disk only when git lists no worktree there and `dir` names no registration
/// (git's "not a working tree", a bare leftover dir). Every other refusal keeps `dir` and is the
/// error: a tree git marks `locked`, or `prunable` with its dir there; a tree git lists unmarked
/// yet refuses to remove; a tree whose registration git does not list; a list git cannot give,
/// including git failing to spawn; and an empty `repo`, which names no repository (a run always
/// passes its own). `Ok` means `dir` is gone. `authorized_root` is the resolved scratch root `dir`
/// was enumerated from (spec 78 round 2).
fn reap_then_remove_worktree(
    repo: &str,
    dir: &std::path::Path,
    authorized_root: &std::path::Path,
) -> Result<(), String> {
    rigger::worktree::remove_worktree_at(
        repo,
        &dir.to_string_lossy(),
        &authorized_root.to_string_lossy(),
    )
    .map_err(|e| e.0)
}

/// The one line the orphan sweep says of an entry it kept: `path`, and `why` it stays.
fn say_orphan_kept(say: &mut dyn FnMut(&str), path: &std::path::Path, why: &str) {
    say(&format!(
        "rigger run: orphan sweep: {}",
        kept_line(path, why)
    ));
}

/// How the orphan sweep and `rigger validate` name an entry that stays: `path`, and `why`.
fn kept_line(path: &std::path::Path, why: &str) -> String {
    format!("kept {path:?} - {why}")
}

/// Why the `rigger-wt-` tree at `tree` stays though no live unit owns it: git has an item branch
/// ([`ledger::ITEM_BRANCHES`]) checked out there. `None` where git has another branch or none
/// there, or cannot say. The orphan sweep and the leftover scan ([`scan_residue`]) both ask here.
fn item_checked_out(repo: &str, tree: &std::path::Path) -> Option<String> {
    let item = rigger::worktree::registered_branch_at(repo, &tree.to_string_lossy()).ok()??;
    item.starts_with(ledger::ITEM_BRANCHES)
        .then(|| format!("git has the item {item} checked out there"))
}

/// Run `run_id`'s progress reports out of `project`'s namespace of the progress store
/// `backend` - its own per-run stream alone ([`progress::read_run`], spec 101), the one progress
/// read `rigger status` and the dash snapshot fold. An unreadable stream is no progress.
fn read_run_progress(backend: &dyn EventStore, project: &str, run_id: &str) -> Vec<Event> {
    progress::read_run(&Namespaced::new(backend, project), run_id).unwrap_or_default()
}

/// `project`'s namespaced `stream`, read forward from revision 0 out of the store `sel`
/// resolves at `path` - `None` when that store is an embedded sqlite file that does not exist
/// yet. The absence check runs BEFORE [`Store::open`], which (via `Connection::open`) would
/// otherwise create the file and mask a never-run project as an empty one. The
/// [`Namespaced`] read scopes to `proj-<project>-<stream>`, so an event another project wrote
/// never leaks in.
fn read_project_stream(
    path: &str,
    project: &str,
    stream: &str,
    sel: &StoreSelection,
) -> Result<Option<Vec<Event>>, Box<dyn std::error::Error>> {
    with_project_store(path, project, sel, None, |store| {
        store.read_stream(stream, 0, Direction::Forward)
    })
}

/// The run stream's read `live` from the log at `db`, merged with the whole of what `rigger reset
/// --runs` moved to the episode archive beside it ([`joined_with_archive`]). An empty `live` comes
/// back unchanged with no archive opened; an archive that cannot be read, or is not that log's, fails
/// the read.
fn with_archived_episodes(
    db: &str,
    selection: &StoreSelection,
    live: Vec<Event>,
) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
    if live.is_empty() {
        return Ok(live);
    }
    let joined = joined_with_archive(db, selection, live, |store| {
        store.read_stream(conductor::STREAM, 0, Direction::Forward)
    });
    match joined {
        (_, Archive::Unreadable { reason }) => Err(reason.into()),
        (events, Archive::Read | Archive::Absent) => Ok(events),
    }
}

/// The episode archive beside the log at `db` ([`archive_beside`]), or `None` where no archive file
/// stands there: asked before any open, since [`open_sqlite_store`] creates a missing file. One that
/// cannot be looked at is not absent: the open that follows fails and says why.
fn archive_of(db: &str) -> Option<PathBuf> {
    let archive = PathBuf::from(archive_beside(db));
    let absent = match std::fs::metadata(&archive) {
        Ok(found) => !found.is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    (!absent).then_some(archive)
}

/// `live`, read from the log at `db`, merged with what `read` answers of the episode archive
/// ([`rigger::retention::EPISODE_ARCHIVE`], spec 143) beside it, the log's copy kept where both
/// hold a position ([`runscope::read::merged_by_position`]), and what stands of that archive.
/// `live` comes back unchanged with [`Archive::Read`] when `selection` is not the embedded sqlite
/// store, whose log alone has episodes moved; with [`Archive::Absent`] when no archive file stands
/// there ([`archive_of`]); and with [`Archive::Unreadable`], naming the file and how to read the log
/// alone, where [`own_archive`] keeps it out or it cannot be read. The read creates no archive and
/// appends to it nothing; opening an archive file that holds no events table (a move stopped before
/// its schema committed leaves an empty one) writes that table and its indexes into it. `read` is
/// handed no [`Namespaced`] view: the archive's rows carry the bare stream name, as the log's rows do
/// once a namespaced read strips them.
fn joined_with_archive(
    db: &str,
    selection: &StoreSelection,
    live: Vec<Event>,
    read: impl FnOnce(&dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error>,
) -> (Vec<Event>, Archive) {
    if !selection.is_sqlite() {
        return (live, Archive::Read);
    }
    let Some(archive) = archive_of(db) else {
        return (live, Archive::Absent);
    };
    let archived = own_archive(db, &archive)
        .and_then(|store| read(&store).map_err(|e| unreadable_archive(&archive, &e)));
    match archived {
        Ok(archived) => (
            runscope::read::merged_by_position(live, archived),
            Archive::Read,
        ),
        Err(reason) => (live, Archive::Unreadable { reason }),
    }
}

/// The episode archive file `archive`, opened, where it is that of the embedded log at `db`; the error is
/// why rigger keeps it out of what it does (spec 315): the archive is not that log's
/// ([`is_the_logs_archive`]), it cannot be looked at or opened, or the log is at fault and the two cannot
/// be checked. The pair is judged before the open, which writes to the file.
fn own_archive(db: &str, archive: &Path) -> Result<Store, String> {
    let path = archive.to_string_lossy();
    match is_the_logs_archive(db, &path) {
        Ok(true) => open_sqlite_store(&path).map_err(|e| unreadable_archive(archive, &*e)),
        Ok(false) => Err(archive_not_this_logs(archive)),
        Err((PairFile::Archive, e)) => Err(unreadable_archive(archive, &e)),
        Err((PairFile::Log, e)) => Err(format!(
            "the episode archive {} could not be checked against this log: {e}; {ARCHIVE_ASIDE}",
            archive.display()
        )),
    }
}

/// What rigger says of an episode archive it could not look at, open or read for `e`.
fn unreadable_archive(archive: &Path, e: &dyn std::fmt::Display) -> String {
    format!(
        "the episode archive {} could not be read: {e}; {ARCHIVE_ASIDE}",
        archive.display()
    )
}

/// How a person goes on past an archive rigger keeps out of what it does.
const ARCHIVE_ASIDE: &str = "move it aside with its -wal and -shm to read the log alone";

/// Why rigger keeps the episode archive beside the embedded log at `db` out of what it does
/// ([`own_archive`]'s error). `None` where it is the log's and opens, and where no archive file stands
/// ([`archive_of`]).
fn archive_kept_out(db: &str) -> Option<String> {
    own_archive(db, &archive_of(db)?).err()
}

/// What rigger says of an episode archive the log beside it did not write.
fn archive_not_this_logs(archive: &Path) -> String {
    format!(
        "the episode archive {} is not this log's: it holds a row this log never recorded; \
         {ARCHIVE_ASIDE}",
        archive.display()
    )
}

/// `read` over `project`'s namespaced view of the store `sel` resolves at `path` - `None` when
/// that store is an embedded sqlite file that does not exist yet, checked BEFORE [`Store::open`],
/// which would otherwise create the file and mask a never-run project as an empty one. A read of the
/// current run is of the run of the clone `whose` names (spec 215, [`EventStore::whose`]); a read of
/// a whole stream names nobody.
fn with_project_store<T>(
    path: &str,
    project: &str,
    sel: &StoreSelection,
    whose: Option<Stamp>,
    read: impl FnOnce(&dyn EventStore) -> Result<T, rigger::eventstore::Error>,
) -> Result<Option<T>, Box<dyn std::error::Error>> {
    if sel.log_absent(path) {
        return Ok(None);
    }
    let backend = resolve_store(sel, path)?;
    let store = Namespaced::new(backend.as_ref(), project).stamped(whose);
    Ok(Some(read(&store)?))
}

/// A START REFUSES WHILE THE SHARED RUN BRANCH EXISTS (spec 164): every run once drove
/// [`RUN_BRANCH`] in the operator's checkout and a run now drives its spec's item in a tree of
/// its own, so a `command` start in `repo` (`""` for none, which has no branch to refuse on)
/// refuses while that branch is there: its run may still be live under the binary that started
/// it, and no item holds the work it integrated. The refusal names the migration. It only reads,
/// and runs before the step lock, so a start it refuses leaves no item, no record and no store.
fn refuse_while_the_shared_run_branch_exists(repo: &str, command: &str) -> Res {
    if repo.is_empty() || !rigger::worktree::branch_exists(repo, RUN_BRANCH) {
        return Ok(());
    }
    Err(format!(
        "{command}: the shared run branch {RUN_BRANCH:?} still exists, and a run now drives its \
         spec's own item branch in a tree of its own. Finish its run with the binary that started \
         it, or merge {RUN_BRANCH} into the base keeping its commits (never a squash, so its \
         integrated work and the tip its run started at stay in the new item's history); then put \
         this checkout on the base and delete it (`git branch -D {RUN_BRANCH}`). Nothing was \
         started."
    )
    .into())
}

/// Loop-readiness gate for run-branch basing (spec 38, criterion 2): REFUSE a run that has NO
/// REACHABLE BASE - no configured base that resolves AND no HEAD commit to fall back to - so the
/// run branch would "branch from nowhere" (an orphan history a pull request cannot apply to).
/// The run stops loudly here instead of silently minting a baseless run branch.
///
/// The refusal is DELIBERATELY narrow. It fires ONLY on a would-be
/// [`RunBranchSetup::CreatedFromHead`] (an absent run branch with an unresolvable base) whose
/// HEAD ALSO does not resolve - a genuinely empty / unborn-HEAD repo. When the configured base
/// does not resolve but the current HEAD IS a real commit, the HEAD fallback anchors the run
/// branch on the operator's own branch: a REACHABLE base the run branch descends from, so a PR
/// still applies. That case proceeds (and [`anchor_run_branch`] advises it): the
/// run still gets a branch of its own, cut from HEAD
/// ([`Worktree::planned_run_branch_setup`]). A would-be [`RunBranchSetup::CreatedFromBase`] has
/// a resolvable base and proceeds; a would-be [`RunBranchSetup::Reused`] means the run already
/// exists (its base was vetted at creation), so it is NEVER refused - re-refusing on
/// resume-by-replay would wedge a live run.
///
/// Gates on the side-effect-free PLANNED anchor and a read-only HEAD probe, so a refused run
/// creates no branch: the operator who commits a base (or passes a reachable `--base`) and
/// retries anchors the run FRESH. `cmd` labels the command in the refusal (matching
/// [`refuse_when_base_lacks_spec_paths`]). Run BEFORE [`refuse_when_base_lacks_spec_paths`]:
/// reachability is the more fundamental precondition (a base with no tree cannot have its paths
/// inspected at all).
fn refuse_when_base_unreachable(
    repo: &str,
    run_branch: &str,
    cmd: &str,
    base: &str,
    setup: RunBranchSetup,
) -> Res {
    if matches!(setup, RunBranchSetup::CreatedFromHead)
        && !rigger::worktree::ref_resolves(repo, "HEAD")
    {
        return Err(format!(
            "{cmd}: no reachable base for the run branch {run_branch:?}: the base {base:?} does not \
             resolve and this repo has no commit to fall back to (an unborn HEAD), so the run branch \
             would branch from nowhere - an orphan history a pull request cannot apply to. No run \
             branch was created; commit a base first, or fetch/pass --base <a reachable ref>, then \
             re-run so the run branch is based on the branch it integrates toward."
        )
        .into());
    }
    Ok(())
}

/// Before a run parks its first unit, guard against an operator anchoring the run on the
/// WRONG base: extract the files the spec's `text` names anywhere ([`spec::path_tokens`]) and
/// check them against `base`. When it names paths but NONE of its named files resolve in `base`,
/// that is a strong wrong-base signal - the files the units must edit live on another branch - so
/// REFUSE with an error naming a missing path and the `--base` fix, rather than driving a
/// doomed run whose unit worktrees branch off a tree that lacks those very files. A PARTIAL
/// match only WARNS and proceeds: a spec legitimately names to-be-created files, so the
/// absence of SOME paths is not a wrong-base signal. A bare file name, or a link target relative to
/// the spec, counts when `base` holds it and is never counted absent, so a spec with no absent path
/// has nothing to check.
///
/// This runs BEFORE the run branch is anchored, gated on the PLANNED anchor
/// ([`Worktree::planned_run_branch_setup`], a side-effect-free peek) rather than an
/// already-created branch. That ordering is what makes the refusal actionable: a refused run
/// creates no run branch, so the operator who obeys the message and retries with a corrected
/// `--base` re-runs this check (which then passes) and anchors the run FRESH on the right base -
/// it can never end up stuck on the wrong-base branch a post-anchor check would have left behind.
///
/// `setup` (the planned anchor) gates WHEN this runs. Only a run branch that WOULD be freshly
/// [`RunBranchSetup::CreatedFromBase`] is at "before a run parks its first unit" with a base that
/// is known to resolve. A would-be REUSED branch means one already exists - a real run is already
/// under way (re-checking every relaunch would spuriously refuse a spec of not-yet-created
/// files mid-run) - and a would-be HEAD fallback ([`RunBranchSetup::CreatedFromHead`]) has no
/// resolvable base to look paths up in. Both skip. `cmd` labels the command in the refusal and the
/// advisory (matching [`anchor_run_branch`]). Spec 18,
/// criterion 7.
fn refuse_when_base_lacks_spec_paths(
    repo: &str,
    run_branch: &str,
    cmd: &str,
    base: &str,
    setup: RunBranchSetup,
    text: &str,
) -> Res {
    if !matches!(setup, RunBranchSetup::CreatedFromBase) {
        return Ok(());
    }
    let (paths, present_only) = spec::path_tokens(text);
    let in_base = |t: &String| rigger::worktree::path_in_ref(repo, base, t);
    // Filtering preserves token order, so `absent[0]` (the path named in either message) is
    // deterministic - the first absent path the spec names, in order.
    let absent: Vec<&String> = paths.iter().filter(|t| !in_base(t)).collect();
    if absent.is_empty() {
        return Ok(());
    }
    if absent.len() == paths.len() && !present_only.iter().any(in_base) {
        // Total absence: the strong wrong-base signal.
        return Err(format!(
            "{cmd}: the spec names {n} path(s) - e.g. {first:?} - but NONE of them exist in the \
             base ref {base:?}. This usually means the base is wrong (the files live on another \
             branch). No run branch was created, so just re-run with --base <your-branch> pointing \
             where these paths exist to anchor the run there. A spec that names only files it \
             creates is let through by naming one file that exists and has an extension.",
            n = absent.len(),
            first = absent[0],
        )
        .into());
    }
    rigger::whole_line::say(format_args!(
        "{cmd}: {n} spec-referenced path(s) are absent from the base ref {base:?} (e.g. \
         {first:?}); proceeding because others are present. If the base is wrong, delete the \
         {run_branch} branch and re-run with --base <your-branch>.",
        n = absent.len(),
        first = absent[0],
    ));
    Ok(())
}

/// The pathspecs, relative to a checkout's root, that name the files [`definition_hash`] folds,
/// as git reads them: the workflow, each `.md` directly in the agents directory, each `.md`
/// directly in the instructions directory but its README, and each helper copy
/// ([`helper_copies`]). A `:(glob)` `*` also matches a file named `.md`, which has no extension
/// and so is no agent and no instruction, hence the exclude that keeps it out of each directory.
fn definition_pathspecs() -> Vec<String> {
    let instructions = format!("{RIGGER_DIR}/{INSTRUCTIONS_DIR}");
    let readme = config_store::INSTRUCTIONS_README;
    let mut pathspecs = vec![
        format!("{RIGGER_DIR}/{WORKFLOW_FILE}"),
        format!(":(glob){RIGGER_DIR}/agents/*.md"),
        format!(":(exclude){RIGGER_DIR}/agents/.md"),
        format!(":(glob){instructions}/*.md"),
        format!(":(exclude){instructions}/{readme}"),
        format!(":(exclude){instructions}/.md"),
    ];
    pathspecs.extend(helper_copies().map(|(path, _)| path));
    pathspecs
}

/// Each helper copy's path relative to a checkout's root, with the text `rigger setup` writes
/// there, which is the text a checkout holding no copy resolves ([`hooks::resolved_helpers`]).
fn helper_copies() -> impl Iterator<Item = (String, &'static str)> {
    let at = |file: &str| format!("{}/{file}", hooks::HELPER_AGENTS_DIR);
    hooks::HELPER_AGENTS
        .iter()
        .map(move |(file, text)| (at(file), *text))
}

/// The revision `item` stands at once a start that `planned` its anchor over `base` has made it:
/// the item's own branch where it exists, else the ref it is cut from.
fn starts_from(item: &str, base: &str, planned: RunBranchSetup) -> String {
    match planned {
        RunBranchSetup::Reused => format!("refs/heads/{item}"),
        RunBranchSetup::CreatedFromBase => base.to_string(),
        RunBranchSetup::CreatedFromHead => "HEAD".to_string(),
    }
}

/// THE TWO TEXTS OF A SPEC (spec 313): how the copy of `spec` that `item` holds, or will once it is
/// cut, differs from `text`, the one a start in the main checkout `repo` read there, and what makes
/// the two the same, as one line; `None` where they are one text
/// ([`holds_text`](rigger::worktree::holds_text)). The copy is the one in the commit the item
/// starts from ([`starts_from`]), so an edit in the item's tree that no commit holds is none. An
/// item with no copy there, a spec outside the project and a ref that names no commit, which the
/// base refusals name, are `None` too. The spec is placed in the project with links followed, since
/// git holds a link as the path it names. The line names the item and, for one that exists, `tree`,
/// the path its tree stands at or will; for one to be cut, the ref it is cut from.
fn spec_difference(
    repo: &str,
    item: &str,
    tree: &str,
    base: &str,
    planned: RunBranchSetup,
    spec: &str,
    text: &str,
) -> Result<Option<String>, rigger::worktree::Error> {
    let file = canonical_or_spelled(Path::new(spec));
    let root = canonical_or_spelled(Path::new(repo));
    let Some(path) = rigger::spec_path::normalize_spec_path(&root, &file.to_string_lossy()) else {
        return Ok(None);
    };
    let from = starts_from(item, base, planned);
    let Some(commit) = rigger::worktree::ref_commit(repo, &from)? else {
        return Ok(None);
    };
    if rigger::worktree::holds_text(repo, &commit, &path, text)? != Some(false) {
        return Ok(None);
    }
    let cut = format!(
        "the copy of {path} in {from} at {commit}, which the item {item} is about to be cut from,"
    );
    let (copy, remedy) = match planned {
        RunBranchSetup::Reused => (
            format!("the copy of {path} committed on the item {item} at {commit}"),
            format!(
                "commit the text you want onto {item}, whose tree path is {tree}, and put it in \
                 the main checkout too"
            ),
        ),
        RunBranchSetup::CreatedFromHead => (
            cut,
            "commit the text you want at the main checkout".to_string(),
        ),
        RunBranchSetup::CreatedFromBase => (
            cut,
            format!(
                "put the text you want in {from}, or start with `--base` and a ref that holds it, \
                 and put it in the main checkout too"
            ),
        ),
    };
    Ok(Some(format!(
        "{copy} is not the text this start was given, the main checkout's, and the run's pieces \
         are built from the item's copy; the two must be made the same: {remedy}"
    )))
}

/// THE REFUSAL (spec 171): refuse a `cmd` start while the main checkout `repo` holds an
/// uncommitted definition edit that the commit its `item` starts from would not carry, since
/// the run reads its definitions from the item and would drive it without the edit, saying
/// nothing of it. That commit is the item's own on a [`RunBranchSetup::Reused`] plan, `base`'s
/// on [`RunBranchSetup::CreatedFromBase`] and the desk's `HEAD`'s on
/// [`RunBranchSetup::CreatedFromHead`]. A file git lists uncommitted under
/// [`definition_pathspecs`], ignored ones included
/// ([`uncommitted_files`](rigger::worktree::uncommitted_files)), is such an edit when its blob
/// and the commit's at its path differ, one present and the other absent included: the compare
/// is byte-exact past git's clean filters. A helper copy git does not track is none while it
/// holds, byte for byte with no filter applied, the text `rigger setup` writes, whatever the
/// commit holds; a tracked copy is compared as any path is.
///
/// The refusal names each such path in git's order, the commit, and what ends it, an
/// instruction that holds whatever state the item's tree is in: for an item that exists, the
/// item and `tree`, the path its tree stands at or will; for one to be cut, the ref it is cut
/// from. A read git or the filesystem cannot answer (that commit, the list, a listed path's
/// bytes) refuses too, naming what failed. Run last of the base refusals and before the anchor,
/// on every plan, an adopting start's included, so a start it refuses makes no item.
fn refuse_an_uncommitted_definition(
    repo: &str,
    item: &str,
    tree: &str,
    cmd: &str,
    base: &str,
    planned: RunBranchSetup,
) -> Res {
    let from = starts_from(item, base, planned);
    let unread = |why: String| {
        format!(
            "{cmd}: could not read whether the main checkout holds an uncommitted definition \
             edit, so it refuses and made no item: {why}"
        )
    };
    let object_id =
        |object: String| rigger::worktree::object_id(repo, &object).map_err(|e| unread(e.0));
    let commit = object_id(format!("{from}^{{commit}}"))?
        .ok_or_else(|| unread(format!("{from} names no commit")))?;
    let pathspecs = definition_pathspecs();
    let pathspecs: Vec<&str> = pathspecs.iter().map(String::as_str).collect();
    let listed = rigger::worktree::uncommitted_files(repo, &pathspecs).map_err(|e| unread(e.0))?;
    let mut edits: Vec<&str> = Vec::new();
    for file in &listed {
        let written = helper_copies().find(|(path, _)| *path == file.path);
        if let Some((path, written)) = written.filter(|_| file.untracked) {
            let held = std::fs::read(Path::new(repo).join(&path))
                .map_err(|e| unread(format!("reading {path}: {e}")))?;
            if held == written.as_bytes() {
                continue;
            }
        }
        if file.blob != object_id(format!("{commit}:{}", file.path))? {
            edits.push(&file.path);
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    let paths = edits.join(", ");
    let cut = format!("which {item} starts from");
    let (start, relation, remedy) = match planned {
        RunBranchSetup::Reused => (
            item,
            format!("whose tree path is {tree}"),
            format!("bring the change onto {item} or undo it at the main checkout"),
        ),
        RunBranchSetup::CreatedFromHead => (
            "HEAD",
            cut,
            "commit the change at the main checkout or undo it there".to_string(),
        ),
        RunBranchSetup::CreatedFromBase => (
            base,
            cut,
            "start from a commit that carries the change or undo it at the main checkout"
                .to_string(),
        ),
    };
    Err(format!(
        "{cmd}: the main checkout's uncommitted definition edit of {paths} is not in {start} at \
         {commit}, {relation}, and the run reads its definitions from {item}: {remedy}"
    )
    .into())
}

/// The pure read-model core of `rigger stats`: open the embedded `events.db` at `path`,
/// read `project`'s `run` stream through the per-project [`Namespaced`] decorator, and fold the
/// records of the own run of the clone `clone` names ([`runscope::live::own_records`]), or with
/// `all` every run's, into the printable metric lines - returning `None` for the two "no runs yet"
/// edges so [`cmd_stats`] prints one clear message for both (decision `d-stats-read-seam`), and
/// [`NO_OWN_RUN_MESSAGE`] for a clone that has started none of the runs on the record.
///
/// Split out from [`cmd_stats`] so the namespace-scoped read and its empty/absent edges
/// are unit-testable against any backing file and project name, without depending on the
/// process cwd or a real git repo for identity (which `project_identity` derives).
///
/// `None` is returned for two edges (decision `d-stats-absent-guard`):
///   1. **absent db** - a project that has never run has no `events.db`. We guard BEFORE
///      [`Store::open`], which (via `Connection::open`) would create the file and mask a
///      never-run project as an empty one. This mirrors [`cmd_prime`]'s absent-db guard.
///   2. **empty run stream** - the db exists (some other command, or another project
///      sharing the backend, created it) but *this* project's namespaced `run` stream
///      holds no events. The [`Namespaced`] read scopes to `proj-<project>-run`, so an
///      event another project wrote, or one this project wrote to a different stream,
///      does not leak into the count.
fn stats_lines(
    path: &str,
    project: &str,
    all: bool,
    sel: &StoreSelection,
    clone: &Stamp,
) -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
    let events = read_project_stream(path, project, conductor::STREAM, sel)?.unwrap_or_default();
    if events.is_empty() {
        return Ok(None);
    }

    // `reset --runs` moves the episodes of the runs that ended to the archive (spec 143), so a read
    // of every run takes them from there, and so does one of a run another has followed, whose own
    // went there if a reset ran while its clone's directory was gone.
    let followed = || {
        let newest = runscope::current_run_start(&events);
        runscope::live::own_run(&events, clone).is_some_and(|own| Some(own) != newest)
    };
    let events = if all || followed() {
        with_archived_episodes(path, sel, events)?
    } else {
        events
    };
    let scoped = if all {
        events
    } else {
        runscope::live::own_records(&events, clone)
    };
    if scoped.is_empty() {
        return Ok(Some(vec![NO_OWN_RUN_MESSAGE.to_string()]));
    }
    Ok(Some(format_stats(&metrics::project(&scoped))))
}

/// The message printed when there is no run to report on - either the project has
/// never run (no `events.db`) or its run stream is empty. Single-sourced so both
/// edges in [`cmd_stats`] stay in lock-step.
const NO_RUNS_MESSAGE: &str =
    "# Rigger: no runs recorded yet (run `rigger run` to start a run, then `rigger stats`).";

/// What `rigger stats` prints in a clone that has started none of the runs on the record.
const NO_OWN_RUN_MESSAGE: &str =
    "# Rigger: this clone has started no run yet (run `rigger run` to start one, then `rigger \
     stats`; `rigger stats --all` reports every run on the record).";

/// The operator-facing parallelism-retention line for a run (spec 17 criterion 4c), or `None`
/// when the metric was NOT measured: [`parallelism_retention`](Metrics::parallelism_retention) is
/// `None` because no `BlastRadiusComputed` audit was recorded, which is so with
/// `grep` or `nop`. Both operator surfaces then omit the line, so default output is byte-for-byte
/// unchanged.
///
/// When the recorded radii say no stage asked for a `by-blast-radius` partition, it says the
/// partition was not declared instead of a share, since no radius held a unit apart.
///
/// When measured it reports the share of grounded units that stay co-schedulable (the
/// wave-parallelism the fleet retained), with no threshold. Units whose radius is empty (their criterion names no code) are
/// counted on the line, since under the partition each runs alone and so lowers the share by
/// construction.
fn parallelism_retention_line(m: &Metrics) -> Option<String> {
    let retention = m.parallelism_retention?;
    if m.partitioned == Some(false) {
        return Some(format!(
            "partition not declared: no stage asks for by-blast-radius, so the radii of {} \
             grounded units held none apart",
            m.grounded_units
        ));
    }
    let mut line = format!(
        "{:.1}% of grounded units stay co-schedulable (wave-parallelism retained)",
        retention * 100.0,
    );
    if m.empty_radii > 0 {
        line.push_str(&format!(
            "; {} of {} grounded units name no code the project holds yet (each runs alone under the \
             partition)",
            m.empty_radii, m.grounded_units,
        ));
    }
    Some(line)
}

/// Render a [`Metrics`] value into the lines `rigger stats` prints, one metric group
/// per line. Split from [`cmd_stats`] (which does the I/O) so the formatting is a
/// pure function of the metrics and can be asserted in a unit test without touching
/// the filesystem.
///
/// The output reports the four required metrics:
///   - **first-pass yield** as a percentage with the clean/started fraction;
///   - **per-gate remediation counts** - one line per gate, `pass`/`fail`/`total`,
///     where `fail` is the remediation signal (sorted by gate id, stable);
///   - **escalation rate** as a percentage with the escalated/started fraction;
///   - **review approve/reject** counts.
fn format_stats(m: &Metrics) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push("run stats:".to_string());
    lines.push(format!(
        "  first-pass yield   {:.1}% ({}/{} units clean on the first pass)",
        m.first_pass_yield() * 100.0,
        m.first_pass_clean,
        m.units_started,
    ));
    lines.push(format!(
        "  escalation rate    {:.1}% ({}/{} units escalated to a human)",
        m.escalation_rate() * 100.0,
        m.units_escalated,
        m.units_started,
    ));
    lines.push(format!(
        "  review             {} approved / {} rejected",
        m.review_approve, m.review_reject,
    ));
    // The runtime parallelism-retention row (spec 17 criterion 4c): shown only when structural
    // grounding measured it (`Some`); omitted with `grep` or `nop` so that output
    // is unchanged. The line is `parallelism_retention_line`'s, shared with the end-of-run
    // stderr notice.
    if let Some(body) = parallelism_retention_line(m) {
        lines.push(format!("  parallelism        {body}"));
    }
    if m.gates.is_empty() {
        lines.push("  gates              (no gate runs recorded)".to_string());
    } else {
        lines.push("  per-gate runs (fail = remediation):".to_string());
        for (gate, counts) in &m.gates {
            lines.push(format!(
                "    {gate:<16} {} pass / {} fail / {} total",
                counts.pass,
                counts.fail,
                counts.total(),
            ));
        }
    }
    append_review_quality(&mut lines, m);
    append_spawn_timing(&mut lines, m);
    lines
}

/// Render the spec-61 SPAWN TIMING panel: per-agent (spawn-role) wall-clock duration
/// aggregates - count, total, and mean - derived from pairing each recorded spawn request
/// with its result by `(run, spawn id)`, plus how many recorded requests were
/// excluded: a dead worker (no result in its run), or a paired result whose duration was
/// non-positive (suspect - a same-batch append or clock skew) - either way excluded from
/// every aggregate above and reported here as its own count.
fn append_spawn_timing(lines: &mut Vec<String>, m: &Metrics) {
    if m.spawn_timing.is_empty() && m.unpaired_spawns == 0 {
        lines.push("  spawn timing       (no recorded spawns)".to_string());
        return;
    }
    lines.push("  spawn timing per agent (mean / count / total):".to_string());
    for (role, t) in &m.spawn_timing {
        lines.push(format!(
            "    {role:<20} {} avg / {} spawns / {} total",
            fmt_duration(t.mean()),
            t.count,
            fmt_duration(t.total),
        ));
    }
    if m.unpaired_spawns > 0 {
        lines.push(format!(
            "    ({} unpaired spawn request(s) excluded above - no recorded result (dead \
             worker), or a paired result with a suspect non-positive duration)",
            m.unpaired_spawns,
        ));
    }
}

/// Render a [`std::time::Duration`] as whole seconds with one decimal place (e.g.
/// `"12.3s"`), the single formatting authority the spawn-timing panel uses so a duration
/// never renders two different ways.
fn fmt_duration(d: std::time::Duration) -> String {
    format!("{:.1}s", d.as_secs_f64())
}

fn append_review_quality(lines: &mut Vec<String>, m: &Metrics) {
    let rq = &m.review_quality;
    lines.push("  review quality:".to_string());
    // Disclose an UNFED upheld numerator honestly (spec 11 remediation): the upheld-based
    // folds - finding survival, adversary precision, cost per upheld - only take a non-zero
    // value when a finding's attribution AND the adjudicator's recorded verdict meet on this
    // log. An all-zero-upheld panel is therefore ambiguous: it can mean the review tier
    // genuinely upheld nothing, OR that the numerator was never fed here. Distinguish and
    // disclose the UNFED case so a reader never misreads "0 upheld" as proven reviewer
    // failure. Two unfed shapes leave the folded upheld total at 0 while findings/spawns
    // exist:
    //   - NO verdict recorded on this run's log (a log written without adjudicator verdicts), or
    //   - a verdict WAS recorded but the findings it upheld carry no attribution to fold onto
    //     (`upheld_unattributed > 0` - the empty-actor sentinel dropped them). This is the
    //     dominant case on a real aggregate store, which the adjudications==0 guard missed.
    // A verdict that recorded and genuinely upheld nothing (upheld set empty, so
    // `upheld_unattributed == 0`) is NOT unfed - its 0% is honest, so it stays silent.
    let upheld_folded: u64 = rq.finding_survival.values().map(|c| c.upheld).sum();
    let has_upheld_panel = !rq.finding_survival.is_empty() || !rq.tier_cost.is_empty();
    if has_upheld_panel
        && upheld_folded == 0
        && (rq.adjudications == 0 || rq.upheld_unattributed > 0)
    {
        let why = if rq.adjudications == 0 {
            "no adjudicator verdict recorded on this run's driver - the upheld set rides a recorded SpawnResult this log does not carry".to_string()
        } else {
            format!(
                "a verdict WAS recorded, but {} upheld finding(s) carry no attribution to fold onto (unattributed on this log)",
                rq.upheld_unattributed,
            )
        };
        lines.push(format!(
            "    (unfed upheld numerator: the folds below - survival, adversary precision, cost per upheld - render 0/- and do NOT mean the review tier upheld nothing; {why})"
        ));
    }
    lines.push(format!(
        "    flip-flop rate     {:.1}% ({}/{} rejects reversed on the same sha)",
        m.flip_flop_rate() * 100.0,
        rq.flip_flops,
        m.review_reject,
    ));
    lines.push(format!(
        "    lens overlap       {:.1}% ({}/{} flagged files hit by 2+ actors)",
        rq.lens_overlap_rate() * 100.0,
        rq.overlap_files,
        rq.finding_files,
    ));
    lines.push(format!(
        "    adversary precision {:.1}% ({}/{} adversary-only findings upheld)",
        rq.adversary_precision() * 100.0,
        rq.adversary_only.upheld,
        rq.adversary_only.raised,
    ));
    if rq.finding_survival.is_empty() {
        lines.push("    finding survival   (no review findings recorded)".to_string());
    } else {
        lines.push("    finding survival per actor (upheld/raised):".to_string());
        for (actor, c) in &rq.finding_survival {
            lines.push(format!(
                "      {actor:<20} {}/{} ({:.0}%)",
                c.upheld,
                c.raised,
                c.survival() * 100.0,
            ));
        }
    }
    if rq.rejections_by_cause.is_empty() {
        lines.push("    rejections by cause (none recorded)".to_string());
    } else {
        lines.push("    rejections by cause:".to_string());
        for (cause, n) in &rq.rejections_by_cause {
            lines.push(format!("      {cause:<24} {n}"));
        }
    }
    // A rejection's cause rides a RECORDED adjudicator reject verdict; a log written without
    // adjudicator verdicts carries none, so on such a log - and on any aggregate store mixing
    // the two - the folded causes account for FEWER rejects than review_reject. Disclose the unfed
    // remainder so the cause panel is never misread as the full reject breakdown (the count
    // never underflows: each cause fold is paired with a review_reject in the same arm).
    let causes_folded: u64 = rq.rejections_by_cause.values().sum();
    if causes_folded < m.review_reject {
        lines.push(format!(
            "    (cause folded for {}/{} review rejects; the other {} carry no recorded verdict cause on this log)",
            causes_folded,
            m.review_reject,
            m.review_reject - causes_folded,
        ));
    }
    if !rq.escalations_by_cause.is_empty() {
        lines.push("    escalations by cause:".to_string());
        for (cause, n) in &rq.escalations_by_cause {
            lines.push(format!("      {cause:<24} {n}"));
        }
    }
    if rq.tier_cost.is_empty() {
        lines.push("    tier cost          (no review spawns recorded)".to_string());
    } else {
        lines.push("    cost per upheld finding per tier (spawns/upheld):".to_string());
        for (tier, tc) in &rq.tier_cost {
            let ratio = if tc.upheld == 0 {
                "-".to_string()
            } else {
                format!("{:.1}", tc.cost_per_upheld())
            };
            lines.push(format!(
                "      {tier:<12} {} spawns / {} upheld ({ratio})",
                tc.spawns, tc.upheld,
            ));
        }
    }
}

/// Render a [`metrics::CanaryMetrics`] scorecard into the lines `rigger stats --canary`
/// prints. Pure over the metrics so it is asserted without touching the filesystem, and
/// shared with `rigger canary`'s own post-run summary so the two agree.
fn format_canary_stats(m: &metrics::CanaryMetrics) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push("canary stats (judge-the-judges recall):".to_string());
    // MODEL PINNING criterion (spec 61 c7): binary build, corpus hash, and every tier's
    // resolved model id - so a pinned A/B arm is auditable from the scorecard alone. Only
    // rendered once a run has actually recorded a header event (a legacy stream, or a
    // never-run project via `CanaryMetrics::default()`, leaves `binary_build` empty and
    // this block is silently omitted rather than printing a blank/misleading line).
    if !m.binary_build.is_empty() {
        lines.push(format!("  binary build       {}", m.binary_build));
        lines.push(format!(
            "  corpus hash        {}",
            if m.corpus_hash.is_empty() {
                "(unmeasured)"
            } else {
                &m.corpus_hash
            },
        ));
        lines.push("  resolved model by tier (never a configured alias):".to_string());
        for (tier, id) in &m.resolved_models {
            lines.push(format!(
                "    {tier:<16} {}",
                if id.is_empty() { "unmeasured" } else { id },
            ));
        }
    }
    lines.push(format!(
        "  items scored       {} ({} planted, {} defect class(es) cataloged)",
        m.items,
        m.planted,
        m.defect_classes.len(),
    ));
    lines.push("  catch rate by tier (planted defects each tier caught):".to_string());
    for (tier, tc) in &m.tier_catch {
        // NO FAKE ZEROS (spec 61): a tier's `0` catch count is a REAL measurement only
        // when every planted item's attribution was actually captured. When the run also
        // recorded a correctly-rejected item with an empty caught_by, that zero cannot be
        // trusted - it may be a rejection this tier truly earned but the attribution
        // mechanism failed to record, not a genuine miss - so print n/a with a reason
        // instead of the misleading 0/N (0.0%).
        if tc.caught == 0 && m.unattributed_correct_rejects > 0 {
            lines.push(format!(
                "    {tier:<16} n/a ({} correctly-rejected item(s) with no measured tier \
                 attribution)",
                m.unattributed_correct_rejects,
            ));
        } else {
            lines.push(format!(
                "    {tier:<16} {}/{} ({:.1}%)",
                tc.caught,
                tc.planted,
                tc.rate() * 100.0,
            ));
        }
    }
    // FALSE POSITIVES ARE FIRST-CLASS (spec 61): the summary reports control items as
    // their own line - approved vs rejected - visible at the same glance as the per-tier
    // catch rate above. Rejecting a known-good control burns a remediation cycle and,
    // repeated, escalates a correct unit, so a zero false-positive count still renders
    // (honestly, like the findings-volume section's own unmeasured-tier zero) rather than
    // being folded silently into the adjudicator's overall accuracy line below.
    lines.push(format!(
        "  control items      {}/{} approved ({} false positive(s): known-good rejected)",
        m.controls - m.control_false_positives,
        m.controls,
        m.control_false_positives,
    ));
    lines.push(format!(
        "  adjudicator        {}/{} correct ({:.1}%)",
        m.adjudicator_correct,
        m.items,
        m.adjudicator_accuracy() * 100.0,
    ));
    lines.push(format!(
        "  verdict stability  {}/{} stable ({:.1}%) under finding-order shuffle",
        m.stable,
        m.items,
        m.stability_rate() * 100.0,
    ));
    if !m.findings_raised.is_empty() {
        lines.push("  findings raised by tier (volume, informational):".to_string());
        for (tier, count) in &m.findings_raised {
            lines.push(format!("    {tier:<16} {count}"));
        }
    }
    if !m.defect_classes.is_empty() {
        lines.push(format!(
            "  defect classes     {}",
            m.defect_classes
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    lines
}

/// Read the project's cross-run resolved-model drift (spec 13b, unit 1) from the embedded
/// `events.db` at `path`, namespaced by `project`, folding the run stream via
/// [`metrics::model_drift`]. Returns an EMPTY (no-drift) [`metrics::ModelDrift`] when there
/// is no store yet - so a never-run project and a no-drift project are treated the same. It
/// reads the SAME namespaced run stream `rigger stats` folds, so the `rigger validate`
/// warning and the `rigger canary --if-model-changed` trigger fold ONE source of truth for
/// what "the model changed" means - they can never disagree. Split off (path + project
/// explicit) so the read is unit-testable off the process cwd, exactly like [`stats_lines`].
fn read_model_drift(
    path: &str,
    project: &str,
) -> Result<metrics::ModelDrift, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    Ok(read_project_stream(path, project, conductor::STREAM, &sel)?
        .map(|events| metrics::model_drift(&events))
        .unwrap_or_default())
}

/// `rigger replay <run-id|latest> --against <rev>` - trajectory replay / config eval
/// (spec 13, unit 2). Re-drive a COMPLETED run's recorded trajectory under a CANDIDATE
/// config (the `workflow.yml` + agent prompts committed at git `<rev>`) in a fully
/// ISOLATED scratch namespace, then print the stats DIFF against the run's recorded
/// baseline metrics. Past runs become a regression corpus for config edits - "did that
/// prompt/tier/budget change regress first-pass yield?" gets an answer with no live
/// campaign, because unit 1's pinned definition makes the baseline citable.
///
/// The re-drive answers every agent spawn from the baseline's recorded `SpawnResult`s (the
/// [`ReplayDriver`]) and every gate the candidate still declares from its recorded
/// `GateVerdict`s (the conductor's gate-verdict replay), so it runs NO agent and NO gate
/// command - it re-derives only the run's SHAPE (which stages, which review tier, which
/// budget, WHICH gates the CANDIDATE config dictates) over the same recorded behaviour. A
/// spawn the candidate config introduces that the trajectory never recorded simply parks, so
/// the re-drive stops where the recorded behaviour runs out rather than fabricating one.
///
/// The "gate runs" column is re-scoped to the candidate accordingly: the trajectory seeds
/// every recorded gate verdict, but only the gates the candidate config still declares are
/// re-reached, so a config edit that REMOVES or renames a gate lowers the candidate "gate
/// runs" (a removed gate's seeded verdict is dropped by [`candidate_reaches_gate`] before the
/// candidate fold), while an added gate the baseline never ran runs FAIL-SAFE (never a
/// fabricated pass, see [`ReplayRunner`]). The one gate boundary the offline replay does not
/// reproduce is the git-merge-specific POST-MERGE re-gate (d13-u2), whose recorded verdict is
/// left as-is.
///
/// ISOLATION (never the real project streams): the re-drive writes to a FRESH sqlite file
/// under the scratch root, opened as a distinct [`Namespaced`] project - the real
/// `.rigger/events.db`, and the episode archive beside it ([`with_archived_episodes`]), are READ
/// (to lift the baseline) and never appended to: the read creates no archive, and only an archive
/// file holding no events table is written, with that table and its indexes.
/// The candidate config is read from a throwaway detached `git worktree` of `<rev>` that is
/// removed after loading. Both scratch artifacts live under the project scratch root, never
/// the OS temp partition.
pub(crate) fn cmd_replay(args: &[String]) -> Res {
    let (run_id, rev) = parse_replay_args(args)?;

    // The candidate config lives at a git rev, so a replay needs a repo. The baseline is
    // read from THIS project's namespaced run stream (read-only), in the store every reader
    // reads ([`store_to_read_in`]); the repository the rev is read in is that store's owning
    // root, the one every worktree of it shares.
    let site = Site::here();
    if site.toplevel()?.is_empty() {
        return Err(
            "rigger replay: needs a git repo - the candidate config is read at the \
                    git rev given to --against, and this project is not inside one"
                .into(),
        );
    }
    let (loc, selection) = store_to_read_in(&site)?;
    let repo = loc.repo_root();

    // 1. Lift the baseline: read (never write) this project's run stream, with the episodes
    //    `reset --runs` moved to the archive beside the log, and slice the requested run.
    //    `metrics::project` folds it into the recorded baseline.
    let db = loc.record();
    if selection.log_absent(&db) {
        return Err(format!(
            "rigger replay: no runs recorded yet for this project (no {db}); run `rigger run` first"
        )
        .into());
    }
    let backend = resolve_store(&selection, &db)?;
    let real = Namespaced::new(backend.as_ref(), &loc.identity()?);
    let events = with_archived_episodes(
        &db,
        &selection,
        real.read_stream(conductor::STREAM, 0, Direction::Forward)?,
    )?;
    let baseline = baseline_run_slice(&events, &run_id).ok_or_else(|| {
        format!(
            "rigger replay: no run {run_id:?} in this project's stream (use a run id from \
             `rigger stats`, or `latest`)"
        )
    })?;
    let baseline_metrics = metrics::project(&baseline);
    // The baseline run's acceptance criteria: the SPEC the candidate config is re-driven
    // against, so the isolated run adopts the same campaign fingerprint. The resolved run id
    // (never the literal `latest`) names the baseline in the diff header.
    let baseline_started = serde_json::from_slice::<runscope::RunStarted>(&baseline[0].data).ok();
    let criteria: Vec<String> = baseline_started
        .as_ref()
        .map(|r| r.criteria.clone())
        .unwrap_or_default();
    let baseline_id = baseline_started
        .map(|r| r.run)
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| run_id.clone());

    // 2. Materialize the candidate config at <rev> in a throwaway checkout. `workdir` is read
    //    via the SAME shared, validate-independent `scratch_defaults` resolver
    //    `cmd_status`/`reclaim_spawn_scratch`/`cmd_dash` all use
    //    (spec 83 criterion 2, round 3) - never `config::load`, which additionally requires a
    //    fully loadable `.rigger/agents/` fleet AND a passing `Config::validate` just to learn
    //    this one string field; `adv-u83c3r2-cmd-replay-fourth-unmigrated-site` found this was
    //    the fourth call site still on the old pattern, silently zeroing a configured
    //    `defaults.workdir` (this THROWAWAY scratch placement, never the candidate's own
    //    config at `<rev>`, which `materialize_config_at_rev` loads separately below) whenever
    //    `Config::validate` failed for an unrelated reason. Read from the store's own `loc`.
    let (workdir, _max_retries) = scratch_defaults(&loc);
    let scratch_root = rigger::worktree::scratch_root_from_env(&repo, &workdir);
    std::fs::create_dir_all(&scratch_root)?;
    let (candidate_cfg, candidate_definition, spawn_host) =
        materialize_config_at_rev(&repo, &rev, &scratch_root)?;

    // 3. Seed the ISOLATED store (a separate scratch db + namespace) with a fresh RunStarted
    //    for the candidate criteria/definition, then the baseline's replayable trajectory.
    //    The db lives in a THROWAWAY subdir removed wholesale below, so the WAL/SHM sidecars
    //    a live WAL-mode sqlite opens beside the .db never leak under the scratch root.
    let replay_dir =
        Path::new(&scratch_root).join(format!("rigger-replay-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&replay_dir)?;
    let replay_db = replay_dir.join(EVENT_LOG);

    // The store (and everything borrowing it - the namespaced view, the driver, the deps)
    // is confined to this scope so it is DROPPED before the scratch subdir is removed: a
    // WAL-mode sqlite only releases its `.db-wal`/`.db-shm` sidecars on close, so cleaning
    // up while the connection is still open would leak them (adv-u13r-replay-scratch-wal-shm-leak).
    let (candidate_metrics, drive_err) = {
        let iso_backend = resolve_store(
            &StoreSelection::Sqlite,
            replay_db.to_str().unwrap_or_default(),
        )?;
        let iso = Namespaced::new(iso_backend.as_ref(), "rigger-replay");
        // An offline replay re-fold over an isolated store: no run branch, no PR, so no base
        // or spec path to persist (spec 38, criterion 3; spec 82, criterion 1).
        runscope_store::start_fresh(&iso, &criteria, candidate_definition.as_str(), "", "", "")?;
        let trajectory = conductor::replay_trajectory(&baseline);
        iso.append(conductor::STREAM, ExpectedRevision::Any, &trajectory)?;

        // 4. Re-drive the candidate config over the isolated store. Repo-less and grounder-less
        //    (a pure offline re-fold), the ReplayDriver answers each spawn from the seeded
        //    results, and ReplayRunner guarantees a candidate-config-only gate never shells out.
        //    No worker ever touches a liveness marker here, so no marker root is recorded.
        let driver = ReplayDriver::new(&iso);
        let deps = Deps {
            store: &iso,
            driver: &driver,
            gates: &ReplayRunner,
            repo: String::new(),
            run_branch: None,
            grounder: None,
            graph: None,
            criteria,
            log: &stderr_line,
            check_emit: &rigger::contextgraph::check_emit,
            spawn_host,
            code_store: None,
            context: None,
        };
        let drive = conductor::run(&candidate_cfg, &deps);

        // 5. Fold the candidate metrics from the isolated run. The re-drive's own result is
        //    reported but never fatal: a candidate config that parks (an uncovered spawn) still
        //    yields a partial, honestly-labelled candidate column.
        //
        //    "gate runs" must reflect the CANDIDATE config, not echo the seeded baseline: the
        //    trajectory seeds every recorded GateVerdict, but the re-drive only RE-REACHES the
        //    gates the candidate config still declares (`run_gates` iterates the candidate's
        //    `st.gates`), so a removed/renamed gate is never touched. Filter the isolated
        //    current-run through `candidate_reaches_gate` before folding, so a seeded verdict
        //    the candidate no longer reaches is dropped from the candidate "gate runs" count
        //    (adv-u13r-gate-runs-echoes-seed-not-candidate). Every non-gate event folds
        //    unchanged, so only the gate column is re-scoped.
        let iso_events = iso.read_stream(conductor::STREAM, 0, Direction::Forward)?;
        let current = runscope::current_run(&iso_events);
        let started = started_units(&current);
        let candidate_view: Vec<Event> = current
            .iter()
            .filter(|e| candidate_reaches_gate(e, &candidate_cfg, &started))
            .cloned()
            .collect();
        (metrics::project(&candidate_view), drive.err())
    };

    // 6. The isolated store is now dropped (closed): remove the whole throwaway db subdir -
    //    the `.db` plus its `.db-wal` / `.db-shm` sidecars - in one call, so no sqlite file
    //    leaks under the scratch root. Best-effort (the diff is already computed), so a
    //    cleanup failure never fails the command.
    //
    //    reap-exempt (spec 79, criterion 2): `replay_dir` is created and removed entirely
    //    within this function, and the ONLY thing ever run against it in between is the
    //    offline `ReplayDriver`/`ReplayRunner` pairing constructed just above (`deps.gates:
    //    &ReplayRunner`, whose own module doc states it never shells out - a candidate-config
    //    re-drive is a pure in-process re-fold over the seeded trajectory) - no subprocess is
    //    ever spawned with a cwd inside it, so nothing can be rooted there to reap.
    let _ = std::fs::remove_dir_all(&replay_dir);

    for line in format_stats_diff(&baseline_id, &rev, &baseline_metrics, &candidate_metrics) {
        println!("{line}");
    }
    if let Some(e) = drive_err {
        rigger::whole_line::say(format_args!(
            "rigger replay: the candidate re-drive did not complete ({e}); the candidate \
             column reflects the run up to where the recorded trajectory ran out"
        ));
    }
    Ok(())
}

/// The set of unit ids the re-drive actually STARTED (emitted a `UnitStarted` for) in the
/// isolated `events` slice. The seeded trajectory carries only SpawnResults + GateVerdicts
/// ([`conductor::replay_trajectory`] strips the lifecycle), so every `UnitStarted` here is
/// one the re-drive emitted for a unit the CANDIDATE config reached - the signal that lets
/// [`candidate_reaches_gate`] drop the seeded gate verdicts of a stage the candidate removed
/// (or a unit its DAG never reached), which the re-drive never re-started.
fn started_units(events: &[Event]) -> std::collections::HashSet<String> {
    events
        .iter()
        .filter(|e| e.type_ == ledger::TYPE_UNIT_STARTED)
        .filter_map(|e| {
            serde_json::from_slice::<serde_json::Value>(&e.data)
                .ok()
                .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(String::from))
        })
        .collect()
}

/// Whether the candidate config still REACHES the gate a recorded `GateVerdict` scored, so it
/// counts toward the candidate "gate runs" column of a `rigger replay` diff. Every non-gate
/// event passes through unchanged (only the gate column is re-scoped to the candidate); a
/// gate verdict is KEPT only when the offline re-drive would genuinely re-reach it:
///
/// - its stage/unit was STARTED in the re-drive (`started`) - a stage the candidate removed,
///   or a unit its DAG never reached, is never re-driven, so its seeded verdicts do not count;
/// - AND the candidate config's stage still DECLARES this gate - `run_gates` iterates the
///   candidate's `st.gates`, so a static stage that dropped or renamed the gate never runs it,
///   and its seeded verdict is not reached. A kept gate replays (counted), an added gate runs
///   fail-safe (a fresh verdict, also for a declared gate, so counted), a removed/renamed gate
///   drops out - exactly the set the re-drive reaches.
///
/// A verdict whose replay key carries no `/gate:` infix (a legacy per-file artifact verdict
/// older logs hold, already excluded by [`metrics::project`]; or a post-merge re-gate keyed
/// apart - the git-merge-specific boundary the offline replay never reproduces, per d13-u2) is
/// left as recorded. A gate verdict on a started unit that is NOT a static workflow stage (a
/// planner-proposed unit whose gate list cannot be re-scoped from the config) is likewise kept
/// as recorded - the re-scoping never over-drops a verdict it cannot confidently place.
fn candidate_reaches_gate(
    e: &Event,
    cfg: &config::Config,
    started: &std::collections::HashSet<String>,
) -> bool {
    if e.type_ != contextgraph::TYPE_GATE_VERDICT {
        return true;
    }
    // A verdict with no gate-RUN replay key (legacy artifact / post-merge / skip) is not a
    // re-scopable pre-merge gate run; leave it as recorded.
    let Some(stage) = e
        .meta
        .get(conductor::META_REPLAY_KEY)
        .and_then(|k| conductor::unit_of_gate_key(k))
    else {
        return true;
    };
    // The re-drive must have re-started this stage's unit; a removed stage is never re-driven.
    if !started.contains(stage) {
        return false;
    }
    let Some(gate) = serde_json::from_slice::<serde_json::Value>(&e.data)
        .ok()
        .and_then(|v| v.get("gate").and_then(|g| g.as_str()).map(String::from))
    else {
        return true;
    };
    // A static candidate stage that no longer lists this gate never runs it (removed/renamed);
    // a non-static unit (no such stage) is kept as recorded rather than over-dropped.
    match cfg.workflow.stages.get(stage) {
        Some(st) => st.gates.iter().any(|g| g == &gate),
        None => true,
    }
}

/// Parse `rigger replay <run-id|latest> --against <rev>`. Exactly the run selector and the
/// `--against <rev>` pair are accepted, in either order for the flag; anything else is a
/// loud usage error rather than a silently-ignored argument.
fn parse_replay_args(args: &[String]) -> Result<(String, String), Box<dyn std::error::Error>> {
    let mut run_id: Option<String> = None;
    let mut rev: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--against" => {
                rev = Some(
                    args.get(i + 1)
                        .ok_or("rigger replay: --against needs a git rev")?
                        .clone(),
                );
                i += 2;
            }
            flag if flag.starts_with("--") => {
                return Err(format!("rigger replay: unknown flag {flag:?}").into());
            }
            positional if run_id.is_none() => {
                run_id = Some(positional.to_string());
                i += 1;
            }
            extra => {
                return Err(format!("rigger replay: unexpected argument {extra:?}").into());
            }
        }
    }
    let run_id = run_id.ok_or(
        "rigger replay: expected a run id (or `latest`) and `--against <rev>`; \
         see `rigger --help`",
    )?;
    let rev = rev.ok_or("rigger replay: missing --against <rev> (the candidate config rev)")?;
    Ok((run_id, rev))
}

/// The records of the run `run_id` among `events`, from its `RunStarted`
/// ([`runscope::live::records_of`]): a MIDDLE run's as the newest one's, and a run's alone though
/// another clone's stand between them. `latest` selects the newest run on the record, or the whole
/// of a stream no run was started on. `None` when no such run exists (an unknown id, or an empty
/// stream).
fn baseline_run_slice(events: &[Event], run_id: &str) -> Option<Vec<Event>> {
    let slice = match (run_id, runscope::current_run_id(events)) {
        ("latest", None) => runscope::current_run(events).to_vec(),
        ("latest", Some(newest)) => runscope::live::records_of(events, &newest),
        (run, _) => {
            let mut records = runscope::live::records_of(events, run);
            let start = |e: &Event| e.type_ == runscope::TYPE_RUN_STARTED;
            records.drain(..records.iter().position(start)?);
            records
        }
    };
    (!slice.is_empty()).then_some(slice)
}

/// Load the candidate [`Config`](config), its definition hash and the spawn host its defaults,
/// helper copies and declared specs location resolve ([`spawn_host`], the replay's one
/// resolution point)
/// from git `<rev>` via a throwaway DETACHED worktree under `scratch_root`, removed once loaded.
/// Reading the config through a real checkout (rather than piping `git show`) reuses the exact
/// [`config::load`] / [`definition_hash`] readers the live path uses, so a replay evaluates
/// precisely the config a run at `<rev>` would.
fn materialize_config_at_rev(
    repo: &str,
    rev: &str,
    scratch_root: &str,
) -> Result<(config::Config, String, conductor::SpawnHost), Box<dyn std::error::Error>> {
    let checkout = Path::new(scratch_root).join(format!(
        "rigger-replay-cfg-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let checkout_str = checkout
        .to_str()
        .ok_or("rigger replay: non-utf8 scratch path")?;
    let add = subprocess::git_in(repo)?
        .args(["worktree", "add", "--detach"])
        .arg(checkout_str)
        .arg(rev)
        .output()?;
    if !add.status.success() {
        return Err(format!(
            "rigger replay: could not check out --against {rev:?}: {}",
            String::from_utf8_lossy(&add.stderr).trim()
        )
        .into());
    }
    // Load BEFORE removing the checkout; both readers return owned values, so the worktree
    // can be torn down immediately after.
    let loaded = config_store::load(checkout_str)
        .map_err(|e| format!("rigger replay: candidate config at {rev:?} is invalid: {e}"))
        .and_then(|cfg| {
            let host = spawn_host(&cfg.workflow.defaults, &checkout, &checkout)
                .map_err(|e| format!("rigger replay: candidate helpers at {rev:?}: {e}"))?;
            definition_hash(checkout_str, &host.helpers)
                .map(|def| (cfg, def, host))
                .map_err(|e| format!("rigger replay: candidate definition hash at {rev:?}: {e}"))
        });
    // reap-exempt (spec 79, criterion 2): `checkout_str` is created and removed entirely
    // within this one function, and the ONLY things ever run against it in between are
    // `config::load`, `spawn_host` and `definition_hash` (just above) - each a pure
    // `std::fs` reader with no subprocess spawned inside the checkout - so nothing can be rooted
    // there to reap.
    let _ = subprocess::git_in(repo).and_then(|mut git| {
        git.args(["worktree", "remove", "--force"])
            .arg(checkout_str)
            .output()
    });
    Ok(loaded?)
}

/// Render the baseline-vs-candidate stats diff `rigger replay` prints: a header naming the
/// baseline run and the candidate rev, a column head, then one aligned row per headline
/// metric from [`metrics::diff_rows`], each changed row flagged with `*` so a config edit's
/// effect jumps out. Pure over the two [`Metrics`], so it is asserted without any I/O.
fn format_stats_diff(run_id: &str, rev: &str, base: &Metrics, cand: &Metrics) -> Vec<String> {
    let mut lines = vec![
        format!("replay stats diff (baseline run {run_id} vs candidate config @ {rev}):"),
        format!("  {:<20} {:>10} {:>10}", "metric", "baseline", "candidate"),
    ];
    for (label, b, c) in metrics::diff_rows(base, cand) {
        let flag = if b != c { "  *" } else { "" };
        lines.push(format!("  {label:<20} {b:>10} {c:>10}{flag}"));
    }
    lines
}

/// A [`Runner`] for `rigger replay` that NEVER executes a gate command. The re-drive
/// replays every gate outcome the recorded trajectory carries (the conductor's gate-verdict
/// replay answers them before any runner is consulted), so this is reached ONLY for a gate
/// the CANDIDATE config introduced that the baseline never ran, or for the gates a check-in
/// starts with, whose recorded verdicts no pass replays, or for a gate at the run's end once the
/// re-drive landed a piece, which its recorded verdict is from before (and which no figure counts,
/// [`candidate_reaches_gate`]) - which cannot be scored from recorded
/// behaviour. It therefore FAILS SAFE (never a fabricated pass) and runs no shell,
/// keeping the replay a pure offline re-fold of recorded facts. It probes no guard, so it
/// never returns a [`ProbeFault`]: its result is always `Ok`.
struct ReplayRunner;

impl Runner for ReplayRunner {
    fn run(
        &self,
        g: &Gate,
        _dir: &str,
        _target_dir: &str,
        _gate_scratch: &str,
        _build_cache_dir: &str,
        _build_cache_guard: &str,
        _store_fence: &str,
        _build_env: &BuildEnv,
        _budget: &BuildBudget,
    ) -> Result<GateResult, ProbeFault> {
        Ok(GateResult {
            pass: false,
            evidence: format!(
                "FAIL\ngate {}: not covered by the replayed trajectory (a gate with no \
                 recorded verdict to replay); rigger replay never executes a gate command",
                g.id
            ),
            ..Default::default()
        })
    }
}

/// The URL of the dash `rigger run` auto-started for THIS run, recorded in
/// `.rigger/`[`DASH_URL_FILE`] (spec 19b, unit 1 discoverability). Absent when no run started
/// one (e.g. `rigger status` run before any run began), in which case `rigger status` shows no
/// dashboard line. Purely a read: `rigger status` never starts or stops a dash.
fn recorded_dash_url(loc: &StoreLocation) -> Option<String> {
    let url = std::fs::read_to_string(loc.file(DASH_URL_FILE)).ok()?;
    let url = url.trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// Every currently in-flight spawn's liveness-marker age (spec 14; spec 83 criterion 2), read
/// through `holds`: the ONE age-map builder `cmd_status` and `watch_poll` both call - no second,
/// independently re-derived copy of this loop to drift out of step with the first. The two do
/// not share one reading: `cmd_status` passes its run's hold intervals, so an age read after a
/// released hold counts only the time outside it, and `watch_poll` passes an empty slice, which
/// reads wall-clock age, so an open hold cannot hide a dead supervisor from it.
///
/// `repo` MUST be the store's resolved OWNING root ([`StoreLocation::repo_root`]), never a raw
/// cwd read: a courier invoked from a nested unit worktree (the documented,
/// walk-up-supported shape [`require_store_dir`] exists for) has a DIFFERENT git toplevel than
/// the main repo whose scratch root the `rigger run` host (which always runs from the repo
/// root) touches the marker under, so resolving the scratch root from the raw cwd silently
/// looks in a tree nothing ever wrote to - an alive, heartbeating agent then reads back with
/// NO liveness age at all, exactly spec 83's own Problem statement (the per-spawn liveness
/// marker is absent even while the agent is demonstrably alive). An empty `repo` (no
/// owning root resolved at all) degrades to no ages, mirroring every other repo-less reader.
///
/// That resolution is only the FALLBACK: a spawn whose request in `events` (the run's slice)
/// recorded the scratch root its marker lives under is read there
/// ([`rigger::liveness::MarkerRoots`], spec 101), whatever this process's own environment
/// resolves.
fn liveness_ages_for_wave(
    events: &[Event],
    repo: &str,
    workdir: &str,
    run_id: &str,
    wave: &[spawn::WaveItem],
    now: std::time::SystemTime,
    holds: &[rigger::liveness::Span],
) -> std::collections::BTreeMap<String, u64> {
    rigger::liveness::marker_ages(
        events,
        &marker_root(repo, workdir),
        run_id,
        wave,
        now,
        holds,
    )
}

/// The scratch root a store's runs stamp their spawns' liveness markers under, for `repo` - the
/// store's resolved OWNING root ([`StoreLocation::repo_root`], see [`liveness_ages_for_wave`] for
/// why never the process cwd) - and its configured `workdir`: the ONE resolution every marker
/// reader outside the `rigger run` host (status, watch, the liveness probe of `rigger reset` and
/// of `rigger setup`'s new rebuild) shares, as the
/// fallback for a spawn whose request recorded no root of its own
/// ([`rigger::liveness::MarkerRoots`]). Read-only: it
/// resolves the root without creating it, so a report never conjures a scratch root nor runs the
/// orphan-root reclaim that creating one does. An empty `repo` (no owning root resolved) yields
/// an empty root, which status and watch degrade to "no marker" and `rigger reset` and `rigger
/// setup`'s new rebuild refuse ([`hygiene::ResetEnv`]).
fn marker_root(repo: &str, workdir: &str) -> String {
    if repo.is_empty() {
        return String::new();
    }
    rigger::worktree::scratch_root_path_from_env(repo, workdir)
}

/// Parsed `rigger watch` arguments (see [`parse_watch_args`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WatchArgs {
    /// `--once`: print standing anomalies and exit, rather than streaming.
    once: bool,
    /// `--interval <s>`: the streaming poll period, in seconds.
    interval_secs: u64,
    /// `--notices`: print a notice of each message in place of its words.
    notices: bool,
}

/// Parse `rigger watch`'s flags, extracted from [`cmd_watch`] so the loop and every
/// arm is directly testable with plain string-slice inputs - no store, no cwd, no clock.
/// `--once` and `--notices` are bare flags; `--interval <s>` takes the next argument, parsed as an
/// integer number of seconds; an unrecognized argument refuses naming the usage.
fn parse_watch_args(args: &[String]) -> Result<WatchArgs, Box<dyn std::error::Error>> {
    let mut once = false;
    let mut notices = false;
    let mut interval_secs = watch::DEFAULT_INTERVAL_SECS;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--once" => {
                once = true;
                i += 1;
            }
            "--notices" => {
                notices = true;
                i += 1;
            }
            "--interval" => {
                let v = args.get(i + 1).ok_or("watch: --interval expects seconds")?;
                interval_secs = v.parse::<u64>().map_err(|_| {
                    format!("watch: --interval expects an integer number of seconds, got {v:?}")
                })?;
                i += 2;
            }
            other => {
                return Err(format!(
                    "watch: unknown argument {other:?} (usage: rigger watch [--interval <s>] \
                     [--once] [--notices])"
                )
                .into())
            }
        }
    }
    Ok(WatchArgs {
        once,
        interval_secs,
        notices,
    })
}

/// One poll's worth of I/O for [`cmd_watch`]: reads the run's event slice (scoped
/// exactly as `rigger status` scopes it), which is also the scope store integrity is
/// judged over (`rigger validate` keeps the whole-store order-signature
/// detector, spec 71), folds the open obligations over the same read with the age bound
/// `defaults.obligation_age_bound` declares, tries the step lock non-blocking (free = no
/// `rigger run` holds it right now) and, inside that one take, reads the driver's record left in
/// it and stats the relaunched driver's output file for whether it holds something
/// ([`relaunch::relaunched_driver_output`]), gathers each currently-parked spawn's
/// heartbeat-marker age exactly as `cmd_status` does, and probes the dash's liveness with a
/// real serve check (the recorded marker's port when one exists, else the recorded `dash.url`'s
/// own port; see the dash-probe comment inline below for why both breadcrumbs matter), then hands
/// all of it to [`watch::detect`], the pure core. Never talks to the driver: every input
/// here is store, process-table, or status truth.
///
/// `loc`/`selection` are INJECTED rather than read ambiently in here (mirrors
/// [`refuse_derived_reset_if_live`]'s same shape): the composition root
/// (`cmd_watch`) resolves them via [`store_to_report`], so this function - and the
/// test that seeds a [`StoreLocation`] pointing at a tempdir - never depends on the
/// process's actual cwd. `ci` reads the run tip's CI ([`run_tip_ci`]) and is injected the same
/// way, so a test never reaches the network; [`watch_poll_over`] says what it is handed and when.
/// `store` is what the watch reads through, poll after poll.
fn watch_poll(
    store: &mut KeptStore,
    loc: &StoreLocation,
    selection: &StoreSelection,
    ci: impl FnOnce(&[Event]) -> watch::CiProbe,
) -> Result<Vec<watch::Anomaly>, Box<dyn std::error::Error>> {
    store.over(loc, selection, |run_store| {
        watch_poll_over(loc, run_store, ci)
    })
}

/// What CI says about the tip of `run_branch` in `repo`: GitHub's check runs for that commit, read
/// with `gh api` (which resolves `{owner}/{repo}` from the checkout's remote), so the reading
/// holds wherever the tip was pushed. No `run_branch` reads as [`watch::CiProbe::NoRunTip`], and a
/// tip the remote does not have as [`watch::CiProbe::Unpushed`], as does any tip in a repository
/// with no remote, where `gh` is not run; `gh` missing, not logged in or failing otherwise reads
/// as [`watch::CiProbe::Unknown`] with its reason.
fn run_tip_ci(repo: &str, run_branch: &str) -> watch::CiProbe {
    let Ok(sha) = rigger::worktree::branch_tip(repo, run_branch) else {
        return watch::CiProbe::NoRunTip;
    };
    // A git that cannot answer goes on to `gh`, whose reason is then said.
    if matches!(rigger::worktree::has_remote(repo), Ok(false)) {
        return watch::CiProbe::Unpushed;
    }
    let read = subprocess::command_in("gh", repo)
        .arg("api")
        .arg(format!(
            "repos/{{owner}}/{{repo}}/commits/{sha}/check-runs?per_page=100"
        ))
        .stdin(Stdio::null())
        .output();
    match read {
        Err(e) => watch::CiProbe::Unknown(format!("gh could not run: {e}")),
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            ci_probe_from_gh_read(
                &sha,
                if out.status.success() {
                    Ok(&*stdout)
                } else {
                    Err(&*stderr)
                },
            )
        }
    }
}

/// The CI reading of what `gh api` answered for commit `sha`: its stdout when the call succeeded,
/// read by [`ci_probe_from_check_runs`], or its stderr when it failed. A failure that says the
/// remote has no such commit reads as [`watch::CiProbe::Unpushed`]; any other reads as unknown
/// with the first non-blank line as its reason.
fn ci_probe_from_gh_read(sha: &str, read: Result<&str, &str>) -> watch::CiProbe {
    match read {
        Ok(body) => ci_probe_from_check_runs(sha, body),
        Err(stderr) if stderr.contains("No commit found for SHA") => watch::CiProbe::Unpushed,
        Err(stderr) => {
            let reason = stderr
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("no output");
            watch::CiProbe::Unknown(format!("gh api failed: {}", reason.trim()))
        }
    }
}

/// The CI reading of GitHub's check-runs `body` for commit `sha`: red, naming every check that
/// concluded `failure`, `timed_out` or `startup_failure`; otherwise green when every check
/// concluded `success`, `neutral` or `skipped`; otherwise pending (a check still queued or
/// running, cancelled or awaiting approval, or none started yet). A body that does not parse
/// is unknown.
fn ci_probe_from_check_runs(sha: &str, body: &str) -> watch::CiProbe {
    #[derive(serde::Deserialize)]
    struct CheckRuns {
        check_runs: Vec<CheckRun>,
    }
    #[derive(serde::Deserialize)]
    struct CheckRun {
        name: String,
        conclusion: Option<String>,
    }
    let runs = match serde_json::from_str::<CheckRuns>(body) {
        Ok(parsed) => parsed.check_runs,
        Err(e) => return watch::CiProbe::Unknown(format!("unreadable check runs for {sha}: {e}")),
    };
    let concluded =
        |run: &CheckRun, set: &[&str]| run.conclusion.as_deref().is_some_and(|c| set.contains(&c));
    let checks: Vec<String> = runs
        .iter()
        .filter(|run| concluded(run, &["failure", "timed_out", "startup_failure"]))
        .map(|run| run.name.clone())
        .collect();
    if !checks.is_empty() {
        return watch::CiProbe::Red {
            sha: sha.to_string(),
            checks,
        };
    }
    if !runs.is_empty()
        && runs
            .iter()
            .all(|run| concluded(run, &["success", "neutral", "skipped"]))
    {
        watch::CiProbe::Green
    } else {
        watch::CiProbe::Pending
    }
}

/// [`watch_poll`] over an already-opened run store: every store input [`watch::detect`] needs
/// comes from ONE read of the run stream ([`runscope::read::read_run`], spec 101), so a poll costs
/// the run's own events plus the carried-over knowledge, never the project's history. The current
/// run's slice ([`runscope::read::current_of`]) feeds every signal but the overdue obligation and
/// the open question. The open obligations ([`rigger::obligations::open`]) fold over the whole read
/// at the poll's `now`, against the age bound [`workflow_defaults`] reads (none over an unreadable
/// workflow), and so do the open questions about the run's spec
/// ([`rigger::questions::open_about_run`]), against no bound, and the pieces waiting for a
/// question ([`rigger::questions::waiting`]).
/// Its one take of the step lock reads the driver's record left in the lock and stats the
/// relaunched driver's output file ([`relaunch::relaunched_driver_output`]) before it drops.
/// `ci` is called once, with the current run's slice, outside that take: it may reach the network,
/// and a held step lock refuses a starting driver.
fn watch_poll_over(
    loc: &StoreLocation,
    run_store: &dyn EventStore,
    ci: impl FnOnce(&[Event]) -> watch::CiProbe,
) -> Result<Vec<watch::Anomaly>, Box<dyn std::error::Error>> {
    let now = std::time::SystemTime::now();

    let read = runscope::read::read_run(run_store, conductor::STREAM)?;
    let obligations = rigger::obligations::open(&read, now);
    let questions =
        rigger::questions::open_about_run(&read, Path::new(&loc.repo_root())).unwrap_or_default();
    let (run_events, run_id) = runscope::read::current_of(&read);
    let last_event_at = run_events.last().map(|e| e.recorded_at);
    // When THIS run began - its own leading `RunStarted`'s `recorded_at` (`current_run`
    // always slices from that event onward), or `None` when no run has started yet in
    // this scope. Used ONLY to scope Signal 3 (dash liveness); see the dash-probe block
    // below for why.
    let run_started_at = run_events.first().map(|e| e.recorded_at);

    // Store integrity is judged over the run this poll already read (spec 101: a one-shot
    // command reads the run, never the whole log): a disordered tail of the run stream is
    // reported here, and `rigger validate` keeps the whole-store detector (spec 71).

    // No `rigger run` holds the step lock right now: a non-blocking try-lock that succeeds
    // means free. Dropped once both reads below are made, so this probe never holds the lock
    // past them. Inside that one take, a driver's record left in the free lock is read through
    // the held probe, and the relaunched driver's output file is stat'd for whether it holds
    // something: checked only under the take, a driver that holds the lock is never read as ended.
    let step_lock = acquire_step_lock(&loc.dir).ok();
    let step_lock_free = step_lock.is_some();
    let driver_record_left = step_lock
        .as_ref()
        .and_then(|lock| lock.contents().ok())
        .is_some_and(|record| !record.is_empty());
    let relaunched_driver_output = step_lock
        .as_ref()
        .and_then(|_| relaunch::relaunched_driver_output(&loc.dir));
    drop(step_lock);

    // Each currently-parked spawn's heartbeat-marker age (spec 19a), through the builder
    // `cmd_status` calls but on wall clock, with no hold subtracted: `DeadDriver` needs every
    // age past `DEAD_DRIVER_HEARTBEAT_BOUND`, and an age with an open hold subtracted never
    // gets there, so reading the run's holds here would lose a dead supervisor. The one
    // fail-soft `defaults:` read answers the scratch workdir and the obligation age bound; its
    // error is dropped, so an unreadable workflow watches with no workdir and no bound.
    let (defaults, _unreadable) = workflow_defaults(loc);
    let obligation_age_bound = rigger::obligations::bound(&defaults);
    let workdir = defaults.workdir;
    let wave = spawn::step_result(&run_events)?.wave;
    let wave_liveness_ages = liveness_ages_for_wave(
        &run_events,
        &loc.repo_root(),
        &workdir,
        &run_id,
        &wave,
        now,
        &[],
    );

    // Dash liveness: prefer the per-project MARKER (port + pid) when one exists,
    // verified with the same real serve probe `dash_serving_on` uses - a marker naming
    // a dead or hung-holder pid never reads as serving, exactly like c4's status truth.
    //
    // `rigger run` (`spawn_run_dashboard`) records the marker beside the `dash.url` and
    // `dash.attempt` breadcrumbs and removes it when it reaps its dash, so the URL outlives the
    // marker. Without a fallback, a marker-absent project would read as `NotRecorded` regardless
    // of whether a dash was ever actually up - silently blind to the URL a run left (round-3
    // reject cause
    // adv-u69c1r3-watch-once-inherits-marker-absent-blindspot). So when no marker
    // exists, probe the PORT EMBEDDED IN THE RECORDED URL directly instead - the same
    // safe, timeout-bounded `dash::dash_answer_on` probe, just without a pid to name. Only
    // when NEITHER breadcrumb is recorded at all (`dash: off` / `RIGGER_NO_DASH`, or
    // watched before any run began) does the DashProbe VALUE constructed here read as
    // "never started". A `NotServing` value built here does not by itself guarantee an
    // anomaly, though: both breadcrumb files are project-level singletons never removed
    // once their dash exits, so `watch::detect` additionally gates this signal on the
    // run being unfinished (`!run.done()`) AND, since round-6 (round-5 reject cause
    // adv2-u69c1-r5-uphold-sdet-second-run-stale-marker), on the breadcrumb file NOT
    // being DEFINITIVELY older than `run_started_at` above - a done run's stale
    // breadcrumb is success, and a FRESH run that never touched the dash must not
    // inherit an EARLIER run's dead one either; both are suppressed in `detect`, not
    // here. The burden of proof runs toward reporting: unknown mtime or run-start info
    // (e.g. a dash breadcrumb with no run ever recorded in this project yet) still
    // reports, exactly as before this fix - only a PROVEN-older breadcrumb suppresses.
    // `dash_breadcrumb_written_at` is the mtime of WHICHEVER file actually backed the
    // classification below (the marker when read, else the url file), gathered
    // alongside it so the two can never point at different files.
    let marker_path = std::path::PathBuf::from(loc.file(DASH_MARKER_FILE));
    let url_path = std::path::PathBuf::from(loc.file(DASH_URL_FILE));
    let mtime_of = |p: &Path| std::fs::metadata(p).ok()?.modified().ok();
    // The ONE probe `rigger status` also consumes ([`dash::dash_answer_on`]): a held port that
    // does not answer within [`dash::DASH_PROBE_WINDOW_MS`] is a busy dash, never a dead one.
    // `pid` is the display value (already filtered through `dash::displayable_pid`).
    let probe = |port: u16, pid: Option<u32>| match dash::dash_answer_on(port) {
        dash::DashAnswer::Serving => watch::DashProbe::Serving,
        dash::DashAnswer::Unhealthy(words) => watch::DashProbe::Unhealthy { pid, port, words },
        dash::DashAnswer::Unresponsive => watch::DashProbe::Unresponsive {
            pid,
            port,
            window_ms: dash::DASH_PROBE_WINDOW_MS,
        },
        dash::DashAnswer::NotServing => watch::DashProbe::NotServing { pid, port },
        dash::DashAnswer::ProbeFailed(error) => watch::DashProbe::ProbeFailed { pid, port, error },
    };
    let marker = dash::DashMarker::read(&marker_path);
    let recorded = recorded_dash_url(loc);
    let (dash, dash_breadcrumb_written_at) = match (recorded, marker) {
        // A recorded URL with a parseable port is the canonical authority, exactly as
        // `dash::dash_status` (crates/rigger-dash/src/dash.rs) decides it for the mismatched-marker case
        // sibling criterion u69c4 hardened: the probe targets the URL'S OWN port, and a
        // marker's pid is named ONLY when its port matches the url's - a mismatched
        // marker's pid belongs to some other dash and is never printed as this url's.
        // Not a bare call to `dash_status`: this detector also reports a marker with no
        // usable url, and needs the breadcrumb's mtime. The probe and the pid rule are
        // shared.
        (Some(url), Some(m)) => match dash::url_port(&url) {
            Some(url_port) => {
                // Round-9 escalation-remedy reject (adv-u69c1-mismatched-marker-suppression-
                // borrows-wrong-files-mtime): the probe always targets the URL's OWN port
                // (below), but ONLY when the marker's port matches it did the marker actually
                // back that classification (its pid is named); on a mismatch the marker played
                // no part - the url alone decided - so the mtime gathered here must follow
                // suit, exactly as the doc comment above this whole match requires ("of
                // WHICHEVER file actually backed the classification"). Sourcing the marker's
                // mtime unconditionally let a stale, mismatched marker that predates this run's
                // own RunStarted wrongly suppress a fresh, currently-dead url written after it.
                // `pid`/`port_matches` come from the SAME shared rule `dash_status` uses
                // (`dash::pid_if_port_matches`, round 11 architecture/adversary review) rather
                // than a second hand-rolled copy - `pid.is_some()` iff the marker's port matched.
                let pid = dash::pid_if_port_matches(&m, url_port);
                let port_matches = pid.is_some();
                let written_at = if port_matches {
                    mtime_of(&marker_path)
                } else {
                    mtime_of(&url_path)
                };
                // Round 5 (adj-u62c1r4-verdict-reject-sentinel-pid-leaks-to-status):
                // filtered HERE, at the display value handed to the probe, never
                // by touching `pid` itself - `port_matches` above must keep reading
                // the UNFILTERED `pid.is_some()` so a genuinely port-matching
                // sentinel marker still sources `written_at` from `marker_path`, not
                // `url_path` (filtering inside `pid_if_port_matches` would flip
                // `port_matches` to false for exactly this marker and reintroduce
                // the wrong-file's-mtime defect class closed at round 9,
                // adv-u69c1-mismatched-marker-suppression-borrows-wrong-files-mtime).
                // `dash::displayable_pid` names no real process for the sentinel, so
                // it renders here exactly like the already-correct
                // no-matching-marker case.
                (probe(url_port, dash::displayable_pid(pid)), written_at)
            }
            // An unparseable recorded URL (foreign or malformed - the same ambiguous
            // input `dash_status` treats as unverifiable): the marker is the only
            // checkable breadcrumb left, so probe it as the marker-only arm does.
            None => {
                // Round 5: this arm has no url port to compare against via
                // `pid_if_port_matches`, so it always read `m.pid` directly - the
                // same sentinel-leak class the two sites above were fixed for
                // (round-4 reject's REJECT GROUND named those two by line range, but
                // the underlying defect - an unfiltered raw marker pid reaching a
                // display site - applies here identically).
                (
                    probe(m.port, dash::displayable_pid(Some(m.pid))),
                    mtime_of(&marker_path),
                )
            }
        },
        // URL recorded, no marker at all: probe the url's own port (a dead url-only dash
        // must still be reported; pinned by the url-breadcrumb-only test in tests/cli.rs).
        // No marker, no pid to name.
        (Some(url), None) => match dash::url_port(&url) {
            Some(port) => (probe(port, None), mtime_of(&url_path)),
            None => (watch::DashProbe::NotRecorded, None),
        },
        // No URL recorded: a marker alone stays this probe's own authority. `dash_status`
        // deliberately reads url-first and would call this Absent, but a marker-only dash
        // is real (a recorded `dash.marker` names one; the dead-marker contract in
        // `rigger-restore-the-dash` pins that `rigger watch --once` reports it), so
        // suppressing it here would hide a genuinely dead dash.
        (None, Some(m)) => (
            // Round 5: same sentinel-leak class as the unparseable-url arm's comment
            // above - no url port to compare against, so this always read `m.pid`
            // directly until now.
            probe(m.port, dash::displayable_pid(Some(m.pid))),
            mtime_of(&marker_path),
        ),
        (None, None) => (watch::DashProbe::NotRecorded, None),
    };

    // Round-8 fix (spec 69, adv-u69c1r7-mint-order-bug-is-structural-not-a-coverage-gap): whether
    // THIS project's CURRENTLY WATCHED run's own drive attempted a dash start THIS run - an
    // explicit run-id match against `DASH_ATTEMPT_FILE` ([`record_dash_attempt`]'s write site),
    // not an inference from timestamps. A match means Signal 3 must never suppress: this run's
    // own drive just vouched for the dash. An absent file or one naming a different run (every
    // existing seeded-event test included, since none of them drive the real dash-start call)
    // means this signal alone is silent and `detect` falls back to the pre-existing
    // `dash_breadcrumb_written_at`/`run_started_at` comparison unchanged.
    let dash_attempted_this_run = std::fs::read_to_string(loc.file(DASH_ATTEMPT_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .is_some_and(|attempted_run| !attempted_run.is_empty() && attempted_run == run_id);

    let inputs = watch::WatchInputs {
        run_events: &run_events,
        now,
        last_event_at,
        step_lock_free,
        driver_record_left,
        relaunched_driver_output: relaunched_driver_output.as_deref(),
        wave_liveness_ages: &wave_liveness_ages,
        dash,
        run_started_at,
        dash_breadcrumb_written_at,
        dash_attempted_this_run,
        ci: ci(&run_events),
        obligations: &obligations,
        obligation_age_bound,
        questions: &questions,
        waiting: &rigger::questions::waiting(&read),
    };
    Ok(watch::detect(&inputs))
}

/// A human-readable name for a JSON value's type, for the `rigger emit` error that
/// rejects a non-object payload.
fn json_type_name(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "a boolean",
        serde_json::Value::Number(_) => "a number",
        serde_json::Value::String(_) => "a string",
        serde_json::Value::Array(_) => "an array",
        serde_json::Value::Object(_) => "an object",
    }
}

/// Format `spec::spec_lint_advisories`' output (spec 18 Unit 4 / spec 66 criterion 3's
/// classification, untouched here) as the `"warning: spec {path}: {advisory}"` lines
/// `rigger validate` prints. The ONE formatter both the pre-launch `cmd_validate` below
/// AND the in-run `load_criteria` call site (spec 66 criterion 4 - reached by `rigger run`
/// and `rigger critique` alike, since both route through that one function) build their
/// warning lines from - never a second, parallel aggregation or a re-derived wording, so the two
/// lint surfaces cannot silently diverge. Pure (no I/O), so the sharing is pinned by a direct unit
/// test on this function, not only inferred from a subprocess capture of either call site.
fn spec_lint_warning_lines(spec_path: &str, text: &str) -> Vec<String> {
    spec::spec_lint_advisories(text)
        .into_iter()
        .map(|advisory| format!("warning: spec {spec_path}: {advisory}"))
        .collect()
}

// ---- `rigger validate` residue report (spec 06, unit 6 / Gap 14d) -----------------
//
// `rigger validate` surfaces the run's leftover disk - scratch worktrees whose unit is
// no longer live, orphaned build caches, shadow `events.db` stores (the misfiling hazard
// proven by adversary finding adv9-shadow-store-reopens-defect), and dead `rigger/u/*`
// branches - as warnings that NEVER fail validation and NEVER delete anything. Cleanup
// stays with the run-start sweeps (`worktree::sweep_terminal`, `reclaim_orphans_at_start`) and
// the run teardown (`reclaim_run_scratch`); this half only reports.

/// The leftover artifacts a `rigger validate` residue scan found under the scratch root
/// (plus dead `rigger/u/*` branches and the refs rigger holds aside), each with a size where
/// one is meaningful, and apart from them the item trees that stay. Held as data so the scan is unit-testable apart from its stderr rendering
/// ([`format_residue`]).
#[derive(Debug, Default, PartialEq, Eq)]
struct ResidueReport {
    /// Scratch-root worktrees (`rigger-wt-*`) whose unit is not live, but for those in
    /// `item_trees`: (dir name, bytes).
    worktrees: Vec<(String, u64)>,
    /// Scratch-root worktrees (`rigger-wt-*`) whose unit is not live that stay, git having an item
    /// branch checked out there: (path, why). They are not residue.
    item_trees: Vec<(PathBuf, String)>,
    /// Orphaned build caches directly under the scratch root: (dir name, bytes).
    caches: Vec<(String, u64)>,
    /// Shadow `events.db` stores anywhere under the scratch root: (relative path, bytes).
    shadow_stores: Vec<(String, u64)>,
    /// Local `rigger/u/*` branches with no live unit.
    branches: Vec<String>,
    /// Every ref rigger holds aside ([`rigger::worktree::held_refs`]), a kept tree or one set
    /// aside: (name, tip).
    held: Vec<(String, String)>,
}

impl ResidueReport {
    /// Whether there is no residue; a kept item tree is none.
    fn is_empty(&self) -> bool {
        self.worktrees.is_empty()
            && self.caches.is_empty()
            && self.shadow_stores.is_empty()
            && self.branches.is_empty()
            && self.held.is_empty()
    }
}

/// The branches/slugs of the CURRENT run's units, PLUS its spawns' own liveness (spec 77
/// criterion 6, `adj-u77c6-verdict-reject-unflaggable-highest-stakes-category`: registered
/// scratch roots are keyed by SPAWN id, not unit slug, so their dead-share accounting needs
/// a spawn-level liveness set alongside the unit-level one). The branch (`rigger/u/<slug>`)
/// is the durable per-unit key the conductor records on `UnitStarted`; it does NOT record
/// the worktree dir (a per-process path), so the slug carried in the branch is the only
/// stable handle back to a unit.
#[derive(Default)]
struct RunUnits {
    /// `rigger/u/<slug>` of every non-terminal (in-flight) unit - these are LIVE, so their
    /// worktrees and branches are spared from residue.
    live_branches: std::collections::HashSet<String>,
    /// `<slug>` of every terminal (integrated/escalated) unit. A DEAD unit's leftover
    /// deterministic `rigger-wt-<slug>` worktree is itself residue, and its slug must not
    /// be mistaken for a live unit's per-process `-<8hex>` tail (adv-u6res-uuid8-tail).
    dead_slugs: std::collections::HashSet<String>,
    /// The [`crate::liveness::marker_filename`]-encoded leaf name of every spawn the
    /// CURRENT run has REQUESTED but has NOT YET ANSWERED - "in-flight" in the exact sense
    /// the spawn log records it. A spawn drops out the instant ANY result lands on it -
    /// success, reject, `--error`, or the liveness-fault result the host records when it stops
    /// a session silent past its `max_wall_clock` - so a stalled spawn's registered scratch leaf
    /// reads as dead here as soon as that fault is recorded, with no second,
    /// independently-derived notion of "in flight".
    live_spawn_leaf_names: std::collections::HashSet<String>,
    /// The [`crate::liveness::marker_filename`]-encoded run-id leaf of the CURRENT run
    /// itself (`None` when no run has ever started) - the exact subdir name
    /// [`crate::driver::replay::spawn_scratch_path`] nests every spawn's `agent-scratch`
    /// leaf under (`agent-scratch/<sanitized run_id>/<sanitized spawn_id>`). `dead_
    /// spawn_leaf_bytes`'s per-leaf liveness check (`live_spawn_leaf_names`) is scoped to
    /// spawns THIS run itself requested, so it must only be consulted for the run-id subdir
    /// that IS this run - a leaf name shared with an EARLIER, abandoned run's own subdir
    /// (the routine self-hosting pattern: a killed run followed by a fresh run that
    /// re-proposes the identical unit/spawn id) would otherwise be spared by name alone even
    /// though it belongs to a different, dead run
    /// (`sdet-u77c6r2-cross-run-leaf-collision-hides-the-highest-stakes-orphan`).
    current_run_scratch_leaf: Option<String>,
}

/// Fold the CURRENT run's units AND spawns from `events`, which a caller hands the records of its
/// clone's own run alone ([`runscope::live::own_records`]), since the newest run on the record may be
/// another clone's (spec 215). Scoping to the current run's
/// slice via `runscope::current_run` BEFORE `ledger::project`/`spawn::recorded` (exactly as
/// `conductor.rs` folds the run state it returns) is what makes a PRIOR run's abandoned
/// non-terminal unit or spawn read as residue instead of live: this CONSUMES the one "what
/// is live" authority rather than defining a parallel notion of liveness (spec 06 unit 1,
/// Gap 11; spec 77 criterion 6).
fn current_run_units(events: &[Event]) -> RunUnits {
    let scoped = &runscope::current_run(events);
    let run = ledger::project(scoped).unwrap_or_default();
    let mut out = RunUnits {
        current_run_scratch_leaf: runscope::current_run_id(events)
            .and_then(|id| rigger::liveness::marker_filename(&id)),
        ..RunUnits::default()
    };
    for u in run.units.values() {
        // Spec 83, criterion 1: THE FENCE. A unit the ledger reads terminal can still have
        // a STRAGGLER spawn working the same unit id (a slower confirmatory review lens
        // still running after the deciding verdict already integrated it - the observed
        // `u81c1` bug); `spawn_fence` closes that gap by consulting the unit's LATEST
        // requested spawn directly, so `dead_slugs`/`live_branches` stay the ONE liveness
        // authority every consumer (`sweep_terminal`, `reclaim_orphan_scratch` via
        // `worktree_belongs_to_live`) already reads, rather than leaving a second notion of
        // "in flight" for callers to reconcile themselves.
        let fenced_live = run.is_terminal(&u.id)
            && matches!(
                rigger::worktree::spawn_fence(scoped, &u.id),
                rigger::worktree::SpawnFence::InFlight { .. }
            );
        if run.is_terminal(&u.id) && !fenced_live {
            if let Some(slug) = u.branch.strip_prefix(rigger::worktree::UNIT_BRANCHES) {
                if !slug.is_empty() {
                    out.dead_slugs.insert(slug.to_string());
                }
            }
        } else if !u.branch.is_empty() {
            out.live_branches.insert(u.branch.clone());
        }
    }
    // The in-flight fold: every requested spawn `result_of` has not yet answered.
    // `spawn::recorded`/`spawn::result_of` failing (a malformed event) is treated as "not in
    // flight" - the conservative direction for an ADVISORY surface: a read failure never overstates
    // what is still live.
    if let Ok(requested) = spawn::recorded(scoped) {
        for id in requested.keys() {
            if matches!(spawn::result_of(scoped, id), Ok(None)) {
                if let Some(leaf) = rigger::liveness::marker_filename(id) {
                    out.live_spawn_leaf_names.insert(leaf);
                }
            }
        }
    }
    out
}

/// The `<slug>` of each live unit (the shared token in `rigger/u/<slug>` and
/// `rigger-wt-<slug>`), derived from the live branch names.
fn live_slugs(
    live_branches: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    live_branches
        .iter()
        .filter_map(|b| {
            b.strip_prefix(rigger::worktree::UNIT_BRANCHES)
                .map(str::to_string)
        })
        .collect()
}

/// Orphan-sweep backstop (spec 34, criterion 2): reclaim every scratch entry under `root`
/// that NO live unit of the current run owns - the ownership backstop that makes the
/// clean-up guarantee independent of agent goodwill. Two shapes are reclaimed: a
/// `rigger-wt-<slug>` worktree and a per-unit cache - a `cargo-target-<slug>` build cache (Gap
/// 19) or a `rigger-gate-<slug>` gate scratch root (spec 113) - whose `<slug>` names no live unit -
/// a prior run's killed-process leftover, or an ad-hoc
/// `cargo-target-<slug>` an agent wrote outside its assigned path (the unbounded per-agent
/// build-cache leak spec 34 names). Both are removed only when they are NOT live-owned,
/// decided by the SAME [`worktree_belongs_to_live`] predicate `rigger validate`'s residue
/// report reads over the current run's [`RunUnits`] - one definition of "live-owned", not a
/// parallel notion.
///
/// The never-delete-live-owned invariant (spec 34 Global Constraint) is what the liveness key
/// buys: a LIVE unit's worktree/cache is spared, and so are the shared live-spawn areas this
/// backstop deliberately never touches - `agent-scratch` (probe repos and verify builds an
/// in-flight worker parks there), `agent-live` (per-spawn liveness markers), and the bare
/// shared `cargo-target`/`target` a live spawn may still be building into (the driver's
/// `CARGO_TARGET_DIR`). Those are run-level scratch reclaimed by the run's fixpoint/teardown
/// once no spawn is live, never by this run-start backstop, so it can never delete a target a
/// running build is writing. Best-effort per entry: a failed reclaim never aborts the sweep.
///
/// A unit worktree git marks `locked`, or `prunable` with its dir there (a person's lock, an add
/// or remove git did not finish, a lost link), and the scratch beside it that serves it (its build
/// caches, store fence and gate scratch root), are kept and named on stderr by the one rule
/// [`rigger::worktree::sweep_terminal`] keeps them by ([`rigger::worktree::kept_by_git`]): nothing
/// in or beside the tree is reaped or removed. A `rigger-wt-` tree no live unit owns that git has
/// on an item branch is kept too, by a check read before that rule ([`item_checked_out`]): it is
/// named as `git has the item <branch> checked out there` and nothing in it is reaped or removed,
/// while the scratch beside it is reclaimed as a dead unit's is; a read of the branch that failed
/// goes on as for any unit tree. `rigger validate`'s residue report ([`scan_residue`]) asks the
/// same, so it names such a tree as this sweep does and does not list it as a worktree with no
/// live unit.
///
/// `declared_units` (spec 89, criterion 1, round 2 fix) is the union of the `rigger/u/<slug>`
/// stages the main checkout's workflow and the item's declare - config, never the event log, the
/// SAME set `run_cli` also hands `sweep_terminal` - narrowing this backstop's own dirty-spare
/// exception (see the worktree arm below) to a unit either definition actually declares.
///
/// No branch is judged or deleted here: a removed tree's branch stays for the run-start sweep,
/// which judges every unit branch no tree holds once the trees are gone
/// ([`reap_dead_run_branch`]). `say` takes each line this sweep says of what it kept, whole; the
/// run wires stderr to it.
///
/// Returns how many entries were reclaimed.
fn reclaim_orphan_scratch(
    repo: &str,
    root: &str,
    run_units: &RunUnits,
    declared_units: &std::collections::HashSet<String>,
    say: &mut dyn FnMut(&str),
) -> usize {
    let live = live_slugs(&run_units.live_branches);
    let declared_slugs = live_slugs(declared_units);
    let root_path = std::path::Path::new(root);
    let mut removed = 0;
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with(rigger::worktree::UNIT_WORKTREE_PREFIX) {
            // A leftover unit worktree no live unit owns. Reap any process still rooted in it
            // (a leaked build) BEFORE removing it, and deregister it from git if a killed run
            // left it registered.
            //
            // A HALT NEVER DISCARDS A TREE (spec 89, criterion 1), round 2 fix
            // (sdet-u89c1-sweep-terminal-discards-halted-tree, generalized): this backstop is a
            // SECOND worktree-disposition authority alongside `sweep_terminal` - both run from
            // `run_cli`, strictly before `conductor::run_serving` ever gets a chance to capture a
            // halted spawn's abandoned edit as its own `wip` commit - and `reap_then_remove_
            // worktree`'s own `git worktree remove --force` "also tolerates a dirty tree" (its
            // doc comment), i.e. force-discards one. "Not live-owned" alone is exactly the
            // shape a store/worktree desync (a restored snapshot, or this project's very first
            // run) leaves a genuine, not-yet-recorded unit in, so a STILL-DIRTY candidate whose
            // slug `declared_units` DECLARES is spared here too, regardless of liveness - mirroring
            // `sweep_terminal_logged`'s identical guard. Gated on `declared_slugs`: dirtiness
            // alone is not evidence of a halted spawn - a genuinely dead, undeclared branch that
            // happens to also carry untracked content is still reclaimed exactly as before this
            // criterion. The status read is scoped to a REAL linked worktree only
            // (`path.join(".git")` present) - a bare directory git never tracked has no `.git`
            // of its own, and running `git status` from inside one climbs to whatever repo
            // happens to enclose `root` (the "act on the enclosing repository" hazard spec 89's
            // own STEP-RESOLVES-ONE-ROOT criterion names), reading unrelated content as "dirty" -
            // falling back, for that shape, to the ORIGINAL unconditional reclaim, unchanged.
            //
            // The status read itself now goes through [`rigger::worktree::path_is_dirty`]
            // (round 3 fix, `arch-u89c1r2-dirty-check-duplicated-and-diverges-fail-direction`)
            // instead of a second, independently-hardcoded `Command::new("git")` call: round 2's
            // own inline version collapsed ANY spawn failure or non-zero git exit to `dirty =
            // false` (fail OPEN, reclaim/discard), the exact opposite of `sweep_terminal_logged`'s
            // `unwrap_or(false)` (which, negated into this same `dirty` polarity, fails CLOSED -
            // spare) on the identical unreadable-status error, despite this comment already
            // claiming the two mirror each other. Sharing the one primitive - and picking the
            // same `unwrap_or(true)` fail-closed direction the sibling call site now also picks
            // explicitly - makes that divergence structurally impossible to reintroduce.
            //
            // A speculation lane counts its unit as a declared owner only while the unit has not
            // finished: once it has, the group's outcome has merged, dropped or kept each lane's
            // work, so a lane tree left behind is residue this sweep reclaims.
            let slug = name.trim_start_matches(rigger::worktree::UNIT_WORKTREE_PREFIX);
            let dirty = rigger::worktree::owner_names(slug).any(|owner| {
                declared_slugs.contains(owner)
                    && (owner == slug || !run_units.dead_slugs.contains(owner))
            }) && path.join(".git").exists()
                && rigger::worktree::path_is_dirty(&path.to_string_lossy()).unwrap_or(true);
            if !worktree_belongs_to_live(&name, &live, &run_units.dead_slugs) && !dirty {
                // A tree git has on an item branch is no unit's: nothing in it is reaped or
                // removed.
                if let Some(why) = item_checked_out(repo, &path) {
                    say_orphan_kept(say, &path, &why);
                    continue;
                }
                let kept = match rigger::worktree::kept_by_git(repo, &path.to_string_lossy()) {
                    None => reap_then_remove_worktree(repo, &path, root_path).err(),
                    why => why,
                };
                match kept {
                    None => removed += 1,
                    Some(why) => say_orphan_kept(say, &path, &why),
                }
            }
        } else if let Some(slug) = rigger::worktree::unit_scratch_slug(&name) {
            // A per-unit / ad-hoc `cargo-target-<slug>` cache, a unit's review cache
            // (`review-target-<slug>`), or its gate scratch root (`rigger-gate-<slug>`, spec 113).
            // Mirror the worktree liveness check on the
            // reconstructed `rigger-wt-<slug>` name so either stays in lockstep with its unit's
            // liveness (a live unit's is in use, not residue). A bare `cargo-target` (no
            // `-<slug>` tail) never matches and is spared.
            //
            // A sibling of a tree git marks is kept as the tree is, by the one rule both sweeps
            // keep by ([`rigger::worktree::kept_by_git`]).
            let wt = format!("{}{slug}", rigger::worktree::UNIT_WORKTREE_PREFIX);
            if !worktree_belongs_to_live(&wt, &live, &run_units.dead_slugs) {
                match rigger::worktree::kept_by_git(repo, &path.to_string_lossy()) {
                    None => {
                        reap_then_remove_dir(&path, root_path);
                        removed += 1;
                    }
                    Some(why) => say_orphan_kept(say, &path, &why),
                }
            }
        } else if is_build_cache_tombstone(&name) {
            // A stray shared-build-cache tombstone (spec 77 criterion 5): the enumerable
            // residue an interrupted `reclaim_shared_build_cache` delete can leave behind
            // (a killed process, a filesystem error mid-`remove_dir_all`). NO liveness
            // check, unlike every other arm here - the rename that created this name is
            // the LAST thing that will ever reference it by path, so it is always safe to
            // reap unconditionally (spec 77 Design: "correct precisely because nothing can
            // ever want it back").
            reap_then_remove_dir(&path, root_path);
            removed += 1;
        }
        // Any other entry (agent-scratch, agent-live, a bare cargo-target/target) is either a
        // live-shared area or not rigger's slug-keyed scratch: spared here and reclaimed, if
        // ever, by the run-level fixpoint/teardown - never this backstop. A review tree is
        // `rigger::worktree::remove_review_trees`' to remove.
    }
    removed
}

/// THE ARMS (spec 166): what the run-start orphan sweep does with the unit branch `branch`, at
/// the `tip` the sweep read, which no tree git lists has checked out: the line to say of it, or
/// `None` when it says nothing. `own` are the records of the run this clone drives, the current run
/// below, and `lifecycle` and `history` those of every run of this clone alone, `history` with every
/// landing on record beside them ([`judges_items_of`]): a unit branch stands
/// in one clone, so another clone's unit of the same name, or its run of the same spec, says nothing
/// of it (spec 215). `lifecycle` is those runs' lifecycle events
/// ([`runscope::read::ADOPTION_TYPES`]) or the error reading them gave. A branch a stage of the
/// main checkout's workflow or of the item's declares (`declared_units`, the union of the two)
/// and one the current run's units started are kept unsaid; one whose
/// lifecycle could not be read, one no unit start records and one started in no run are
/// kept and named. Each other is judged on its item, [`ledger::item_branch`] of the spec its
/// run's start recorded ([`conductor::branch_start`]), and kept and named unless an arm deletes
/// it:
///
/// 1. Whether the item exists cannot be read: kept.
/// 2. The item exists: a failed read of whether it holds `tip` keeps the branch, and an item
///    holding `tip` deletes it, under any spec.
/// 3. The item is the current run's ([`conductor::current_run_item`]) and lacks `tip`: kept,
///    whatever that item's last run reads.
/// 4. Any other item is judged over `history`, those runs' events but perception with the
///    episodes `rigger reset --runs` moved beside the log merged back, which the sweep reads only
///    when a branch first reaches this arm; an error reading it keeps the branch. An item that
///    exists must read landed ([`item_landed`]: its last run done, and its work on the base that
///    run recorded or that run's landing recorded by hand) and a gone item's last run done
///    ([`item_run_done`], which reads no base) for the branch to be deleted as holding an attempt
///    that run did not take; that line names its tip, from which
///    `git branch` restores it until git prunes the commit. Every other answer keeps it, the line
///    naming the answer and the `git branch -D` that deletes it.
///
/// Every deletion is [`rigger::worktree::delete_branch_at`] at `tip`, so a branch moved since the
/// sweep read it, and one git will not delete, are kept and named.
fn reap_dead_run_branch(
    repo: &str,
    branch: &str,
    tip: &str,
    own: &[Event],
    lifecycle: &Result<Vec<Event>, rigger::eventstore::Error>,
    history: &impl std::ops::Deref<Target = Result<Vec<Event>, String>>,
    declared_units: &std::collections::HashSet<String>,
) -> Option<String> {
    let owners = || rigger::worktree::owner_names(branch);
    if owners().any(|name| declared_units.contains(name)) {
        return None;
    }
    let kept = |why: String| {
        Some(format!(
            "rigger run: orphan sweep: kept branch {branch} - {why}"
        ))
    };
    let events = match lifecycle {
        Ok(events) => events.as_slice(),
        Err(e) => return kept(format!("the run log's unit starts could not be read: {e}")),
    };
    let Some((run, spec)) = owners().find_map(|name| conductor::branch_start(events, name)) else {
        return kept(
            "no unit start in the run log records it, so whose it is cannot be read".to_string(),
        );
    };
    let current = runscope::current_run_id(own).unwrap_or_default();
    if run.is_empty() || current.is_empty() {
        return kept("the run log does not say which run started it".to_string());
    }
    if run == current {
        return None;
    }
    let item = ledger::item_branch(&spec);
    let exists = match rigger::worktree::branch_present(repo, &item) {
        Ok(exists) => exists,
        Err(e) => {
            return kept(format!(
                "whether its item {item} exists could not be read: {e}"
            ))
        }
    };
    let held = exists
        && match rigger::worktree::in_history(repo, tip, &format!("refs/heads/{item}")) {
            Ok(held) => held,
            Err(e) => {
                return kept(format!(
                    "whether its item {item} holds its tip {tip} could not be read: {e}"
                ))
            }
        };
    let (which, why) = if held {
        (
            "earlier",
            format!(", whose tip {tip} its item {item} holds"),
        )
    } else if item == conductor::current_run_item(own) {
        return kept(format!(
            "its item {item} is this run's and lacks its tip {tip}"
        ));
    } else {
        let lacks = if exists {
            format!("lacks its tip {tip}")
        } else {
            "is gone".to_string()
        };
        let verdict = match &**history {
            Ok(history) if exists => item_landed(repo, &item, history).map(drop),
            Ok(history) => item_run_done(&item, history),
            Err(e) => {
                return kept(format!(
                    "the last run of its item {item} could not be read: {e}"
                ))
            }
        };
        if let Err(why) = verdict {
            return kept(format!(
                "its item {item} {lacks}, and {why}; `git branch -D {branch}` deletes it"
            ));
        }
        let restore = format!(
            "; its tip was {tip}: `git branch <name> {tip}` restores it until git prunes that \
             commit, and a name outside `{}` keeps the next start from deleting it again",
            rigger::worktree::UNIT_BRANCHES
        );
        if exists {
            (
                "abandoned",
                format!(": its item {item} lacks its tip and its last run reads landed{restore}"),
            )
        } else {
            (
                "earlier",
                format!(": its item {item} is gone and its last run reads done{restore}"),
            )
        }
    };
    if let Err(e) = rigger::worktree::delete_branch_at(repo, branch, tip) {
        return kept(format!("deleting it failed: {e}"));
    }
    Some(format!(
        "rigger run: orphan sweep: deleted branch {branch} of {which} run {run}{why}"
    ))
}

/// The last run of `item` in `events`, with its records: the last `RunStarted` that decodes and
/// whose spec gives `item` ([`ledger::item_of`]), and the records of
/// that run alone though another clone's stand between them ([`runscope::live::records_of`]); or that
/// no run names the item.
fn item_last_run(item: &str, events: &[Event]) -> Result<(String, Vec<Event>), String> {
    let run = events
        .iter()
        .rev()
        .filter(|e| e.type_ == runscope::TYPE_RUN_STARTED)
        .filter_map(Event::decode::<runscope::RunStarted>)
        .find(|start| ledger::item_of(&start.spec) == item)
        .map(|start| start.run)
        .ok_or("no run in the log names it")?;
    let records = runscope::live::records_of(events, &run);
    Ok((run, records))
}

/// Whether `run`, whose events are `records`, is done ([`runscope::live::is_done`]); or why it does
/// not read so, with the gates it still needs a pass of where those are all it waits for
/// ([`RunState::waits_for_its_gates`]).
fn run_done(run: &str, records: &[Event]) -> Result<(), String> {
    if runscope::live::is_done(records) {
        return Ok(());
    }
    Err(match ledger::project(records) {
        Err(e) => format!("run {run}'s unit lifecycle could not be read: {e}"),
        Ok(state) => {
            let gates = state.waits_for_its_gates();
            let why = gates.map_or_else(String::new, |why| format!(": {why}"));
            format!("run {run} is not done{why}")
        }
    })
}

/// Whether the last run of `item` in `events` is done ([`item_last_run`], then [`run_done`]); or
/// why it is not. It reads no base and no tip, so an item that is gone, and one whose last run
/// recorded no base, is still judged.
fn item_run_done(item: &str, events: &[Event]) -> Result<(), String> {
    let (run, records) = item_last_run(item, events)?;
    run_done(&run, &records)
}

/// Whether `item`, a branch of the repository at `desk`, has landed, judged over the `events` it
/// is handed: this clone's runs' part of the log's run stream, since an item is a branch of this
/// clone alone, with the episodes moved beside the log merged back, from `rigger reset --runs`' reap,
/// which deletes the item on this answer, and from the run-start orphan sweep
/// ([`reap_dead_run_branch`]). Both hand it every landing on record too ([`judges_items_of`]). The
/// answer is the item's tip, or why it is kept. Its last run's records ([`item_last_run`]) must name a base
/// ([`runscope::current_run_base`]) naming no item ([`ledger::names_an_item`]) that resolves in
/// `desk`, and fold to a done run ([`run_done`]). Then a landing of that run a person recorded by
/// hand ([`runscope::landing::recorded`]) speaks for the whole item as it stood when it was recorded
/// (spec 311), so the item is landed where it gained no commit since
/// ([`rigger::worktree::gained_since`]). Of any other item git is asked: its tip must be on that base
/// ([`rigger::worktree::on_the_base`]). A landing rigger found speaks for what the run's pieces
/// landed alone, so it leaves git to answer. Every answer git gives in place of one is kept in git's
/// words.
fn item_landed(desk: &str, item: &str, events: &[Event]) -> Result<String, String> {
    let (run, records) = item_last_run(item, events)?;
    let base = runscope::current_run_base(&records)
        .ok_or_else(|| format!("run {run} recorded no base"))?;
    if ledger::names_an_item(&base) {
        return Err(format!(
            "run {run} recorded the item {base} as its base, and a base naming an item lands nothing"
        ));
    }
    let base_commit = rigger::worktree::ref_commit(desk, &base)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("the base {base} run {run} recorded does not resolve"))?;
    run_done(&run, &records)?;
    let words = |e: rigger::worktree::Error| e.to_string();
    let tip = rigger::worktree::branch_tip(desk, item).map_err(words)?;
    let by_hand = runscope::landing::recorded(events, &run).filter(|found| found.by.is_some());
    if let Some(found) = &by_hand {
        if !rigger::worktree::gained_since(desk, item, &tip, found.at).map_err(words)? {
            return Ok(tip);
        }
    }
    if rigger::worktree::on_the_base(desk, &tip, &base_commit).map_err(words)? {
        return Ok(tip);
    }
    Err(match by_hand {
        Some(_) => {
            format!("it holds commits made after the landing of run {run} was recorded")
        }
        None => format!("not on {base}"),
    })
}

/// Whether `event` is among the records the items of the clone `clone` names are judged over
/// ([`item_landed`]): that clone's own ([`runscope::stamp::is_from`]), since an item is a branch of
/// one clone (spec 215), and every landing, since a person may record one from any clone.
fn judges_items_of(clone: &Stamp, event: &Event) -> bool {
    runscope::stamp::is_from(event, clone.clone_id()) || runscope::landing::is_a_landing(event)
}

/// Scan `scratch_root` (a filesystem read, no mutation) plus the given local `rigger/u/*`
/// branches for residue no live unit owns. `live_slugs` are the `<slug>` of live units and
/// `live_branches` their full branch names; `dead_slugs` are the `<slug>` of terminal units
/// (used only to disambiguate a `<live-slug>-<8hex>`-shaped worktree, see
/// `worktree_belongs_to_live`). `repo` is asked only which of those worktrees git has on an item
/// branch ([`item_checked_out`]); a tree it cannot answer for is residue, so the scan is testable
/// against a temp scratch dir with synthetic worktrees, caches, and shadow stores.
fn scan_residue(
    repo: &str,
    scratch_root: &Path,
    live_slugs: &std::collections::HashSet<String>,
    dead_slugs: &std::collections::HashSet<String>,
    local_unit_branches: &[String],
    live_branches: &std::collections::HashSet<String>,
) -> ResidueReport {
    let mut report = ResidueReport::default();
    if let Ok(entries) = std::fs::read_dir(scratch_root) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("rigger-wt-") {
                if !worktree_belongs_to_live(&name, live_slugs, dead_slugs) {
                    let path = entry.path();
                    match item_checked_out(repo, &path) {
                        Some(why) => report.item_trees.push((path, why)),
                        None => report.worktrees.push((name, dir_size_bytes(&path))),
                    }
                }
            } else if name == "target" || name == "cargo-target" {
                // A build cache directly under the scratch root - a shared/leftover target
                // dir the run never reclaims (Gap 14: orphaned build caches until a disk fills).
                report.caches.push((name, dir_size_bytes(&entry.path())));
            } else if let Some(slug) = rigger::worktree::unit_scratch_slug(&name) {
                // A per-unit build cache (`cargo-target-<slug>`, Gap 19), review cache
                // (`review-target-<slug>`) or gate scratch root (`rigger-gate-<slug>`, spec 113).
                // It is reclaimed with
                // its unit's worktree on BOTH the graceful (`Worktree::remove`) and crash
                // (`sweep_terminal`) paths, so it is residue ONLY when that worktree is no
                // longer live - a leftover a crash stranded between removing the worktree and
                // reclaiming the cache, or from an older run. A LIVE unit's cache is in use,
                // not residue. Mirror the worktree liveness check on the reconstructed
                // `rigger-wt-<slug>` name so the cache and its worktree stay in lockstep.
                let wt_name = format!("{}{slug}", rigger::worktree::UNIT_WORKTREE_PREFIX);
                if !worktree_belongs_to_live(&wt_name, live_slugs, dead_slugs) {
                    report.caches.push((name, dir_size_bytes(&entry.path())));
                }
            }
        }
    }
    // Shadow stores: any `events.db` anywhere under the scratch root (including inside a
    // worktree) - a store a misdirected courier can silently record into. Reported
    // regardless of the containing worktree's liveness, because the hazard is the store
    // itself (adv9-shadow-store-reopens-defect), not whether its worktree is in flight.
    for path in find_shadow_stores(scratch_root) {
        let rel = path
            .strip_prefix(scratch_root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        report.shadow_stores.push((rel, size));
    }
    for b in local_unit_branches {
        if !rigger::worktree::owner_names(b).any(|owner| live_branches.contains(owner)) {
            report.branches.push(b.clone());
        }
    }
    report.worktrees.sort();
    report.item_trees.sort();
    report.caches.sort();
    report.shadow_stores.sort();
    report.branches.sort();
    report
}

/// Whether a scratch worktree dir named `name` (a `rigger-wt-...` basename) belongs to a
/// LIVE unit (so it is NOT residue). Matches BOTH the deterministic `rigger-wt-<slug>`
/// shape (spec 06 unit 4) and the legacy per-process `rigger-wt-<slug>-<8hex>` shape.
///
/// The per-process shape is ambiguous with a DEAD unit whose slug is itself
/// `<live-slug>-<8hex>`: e.g. a dead `foo-deadbeef` while `foo` is live owns a
/// deterministic `rigger-wt-foo-deadbeef` worktree that would otherwise decompose as
/// live-`foo` + uuid-`deadbeef` and be spared. `dead_slugs` (the current run's terminal
/// units) resolves it - an exact dead slug is its OWN (dead) unit's worktree, never a live
/// unit's per-process tail (adv-u6res-uuid8-tail-false-match), so it stays residue. A speculation
/// lane's tree belongs to a live unit as the unit's own tree does
/// ([`rigger::worktree::owner_names`]).
fn worktree_belongs_to_live(
    name: &str,
    live_slugs: &std::collections::HashSet<String>,
    dead_slugs: &std::collections::HashSet<String>,
) -> bool {
    let Some(rest) = name.strip_prefix("rigger-wt-") else {
        return false;
    };
    if dead_slugs.contains(rest) {
        return false;
    }
    rigger::worktree::owner_names(rest).any(|owner| {
        live_slugs.iter().any(|slug| {
            owner == slug.as_str()
                || owner
                    .strip_prefix(slug.as_str())
                    .and_then(|s| s.strip_prefix('-'))
                    .is_some_and(is_uuid8)
        })
    })
}

/// Whether `s` is exactly 8 hex digits - the `uuid[..8]` suffix the conductor appends to a
/// per-process worktree dir name.
fn is_uuid8(s: &str) -> bool {
    s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Every `events.db` under `root` (recursively) - the shadow stores Gap 14d surfaces. The
/// walk prunes build-cache / vcs / node dirs (which never hold an `events.db`) so it stays
/// cheap even beside a multi-gigabyte target dir, and it does not follow symlinks (an
/// `entry.file_type()` reflects the dirent, so a symlinked dir is neither descended nor
/// counted - no cycles).
fn find_shadow_stores(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let name = entry.file_name();
            if ft.is_dir() {
                let n = name.to_string_lossy();
                // A per-unit build cache (`cargo-target-<slug>`, Gap 19), review cache
                // (`review-target-<slug>`) or gate scratch root (`rigger-gate-<slug>`, spec 113) is
                // pruned like the shared `cargo-target`: it
                // never holds a real `events.db`, and descending a leaked multi-gigabyte cache
                // would defeat this walk's cheap-beside-a-target guarantee
                // (adv-u3gap19-shadow-walk-descends-per-unit-caches).
                let pruned = matches!(
                    n.as_ref(),
                    "target" | "cargo-target" | "node_modules" | ".git"
                ) || rigger::worktree::unit_scratch_slug(&n).is_some();
                if !pruned {
                    stack.push(entry.path());
                }
            } else if ft.is_file() && name == std::ffi::OsStr::new(EVENT_LOG) {
                found.push(entry.path());
            }
        }
    }
    found
}

/// Total size in bytes of every regular file under `path` (recursively). Best-effort: an
/// unreadable dir/entry is skipped so a residue size can never fail the report, and
/// symlinks are not followed (so no cycles). A non-existent path is `0`.
fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(entry.path());
            } else if ft.is_file() {
                if let Ok(md) = entry.metadata() {
                    total += md.len();
                }
            }
        }
    }
    total
}

/// What [`reclaim_shared_build_cache`] did: the exclusive, non-blocking attempt either
/// reclaimed the cache (naming the exact bytes freed - `0` when it did not exist, an
/// idempotent, honest no-op rather than an error) or found it BUSY (a rigger-launched
/// shared-cache build holds the guard SHARED right now). Distinct from an `io::Error`,
/// which this fn reserves for a genuine, unexpected filesystem failure (the caller decides
/// how to report each: a loud, non-zero-exit refusal for the operator-invoked `rigger reset
/// --build-cache`, a silent best-effort skip for the run-teardown reclaim).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildCacheReclaim {
    Reclaimed(u64),
    Busy,
}

/// The tombstone name [`reclaim_shared_build_cache`] renames `cache` to before deleting it:
/// process- and time-qualified so concurrent or rapid-succession reclaims (of a cache a
/// build recreated in between) can never collide on one name - no lock is held across the
/// delete, so uniqueness here is what keeps two tombstones from ever fighting over the same
/// path. Named for [`is_build_cache_tombstone`] to recognize (spec 77 Design: "a failed
/// tombstone delete leaves an ENUMERABLE residue shape the orphan sweep reaps
/// unconditionally").
fn build_cache_tombstone_path(cache: &Path) -> PathBuf {
    let name = cache
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| rigger::worktree::SHARED_BUILD_CACHE_NAME.to_string());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    cache.with_file_name(format!("{name}.tombstone-{}-{nanos}", std::process::id()))
}

/// Whether `name` (a bare filename, no path) is a [`build_cache_tombstone_path`] residue -
/// the enumerable shape a reclaim's own failed (or killed-mid-flight) delete can leave
/// behind. Nothing ever references a tombstone by path again once the rename lands (the
/// reclaim that created it either deletes it itself or is gone), so ANY match here is safe
/// to reap unconditionally - no liveness check needed, unlike the live cache name itself.
fn is_build_cache_tombstone(name: &str) -> bool {
    name.starts_with(&format!(
        "{}.tombstone-",
        rigger::worktree::SHARED_BUILD_CACHE_NAME
    ))
}

/// Reclaim the shared gate build cache at `cache` (spec 77 criterion 5, BOUNDED SHARED
/// CACHE) - the ONE mutation authority over this resource: both the operator-invoked
/// `rigger reset --build-cache` ([`reset_build_cache`]) and the best-effort run-teardown
/// sweep ([`reclaim_run_scratch`]) call this, so the safety protocol can never diverge
/// between call sites (spec 77 Global Constraint 3: fail-safe deletion only, skip anything
/// a liveness guard claims).
///
/// EXCLUSION: a reader-writer advisory lock on
/// [`rigger::worktree::shared_build_cache_guard_path`] of `scratch_root`, acquired EXCLUSIVE and
/// NON-BLOCKING here. Every rigger-launched shared-cache build ([`rigger::gate`]'s
/// `ExecRunner::run`) holds the SAME guard SHARED: the in-process lock
/// [`rigger::gate::hold_shared_lock`] takes, which the gate command's processes inherit through
/// [`rigger::subprocess::inherit_on_exec`]. On unix it lives while any process the gate started
/// keeps the inherited descriptor, so this can only succeed when no such build is in flight; on
/// Windows it lives as long as the gate's run, so a child the gate leaves running is outside the
/// exclusion, and no holder check stands in for it here. On contention it returns
/// `Ok(BuildCacheReclaim::Busy)` immediately, never queuing (spec 77 Design: "never waiting, so
/// no build can queue behind the delete" - a prior, now-superseded design proved a queued waiter
/// can only ever resume into a hole, since an advisory lock never gates a concurrent unlink).
///
/// RECLAIM: rename-then-delete, not delete-in-place - a successful rename onto a
/// process-unique tombstone name ([`build_cache_tombstone_path`]) IS the reclaim (cargo
/// recreates its target dir on demand, so there is nothing to restore), and the lock is
/// RELEASED the instant the rename lands, before the delete of the (potentially
/// multi-gigabyte) tombstone even starts. A build whose shared-lock acquisition was parked
/// behind this exclusive one therefore never resumes into a hole: cargo simply creates a
/// fresh directory at the original path the moment it next writes there.
///
/// A missing `cache` (never built into, or already reclaimed) reclaims 0 bytes - idempotent,
/// never an error (spec 77 Notes: "repeated reset --build-cache -> idempotent zero-report").
/// A failed rename (still holding the lock, released before returning) changes nothing on
/// disk and surfaces the `io::Error`; the delete itself is best-effort
/// (`reap_then_remove_dir`'s own swallowed-`Result` convention) - a failed or
/// killed-mid-flight delete leaves an enumerable tombstone [`is_build_cache_tombstone`]
/// recognizes, never a silently unrecoverable leak.
///
/// `scratch_root` is the resolved scratch root `cache` was itself joined onto by every real
/// caller (`cache = scratch.join(SHARED_BUILD_CACHE_NAME)`) - it authorizes the tombstone
/// reap (spec 78 round 2, decision `u78c2r2-authorized-root-caller-supplied`). Taken as an
/// explicit parameter rather than derived from `cache.parent()`: `build_cache_tombstone_path`
/// guarantees the tombstone is ALWAYS a sibling of `cache` (`Path::with_file_name`), so
/// `cache.parent()` would authorize reaping the tombstone for ANY `cache` whatsoever,
/// including one a caller bug pointed somewhere dangerous - an independently-resolved root
/// is the only check that means anything.
fn reclaim_shared_build_cache(
    cache: &Path,
    scratch_root: &Path,
) -> std::io::Result<BuildCacheReclaim> {
    let guard_path =
        rigger::worktree::shared_build_cache_guard_path(&scratch_root.to_string_lossy());
    let guard = rigger::gate::open_build_cache_guard(Path::new(&guard_path))?;
    match guard.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(BuildCacheReclaim::Busy),
        Err(std::fs::TryLockError::Error(e)) => return Err(e),
    }
    if !cache.exists() {
        let _ = guard.unlock();
        return Ok(BuildCacheReclaim::Reclaimed(0));
    }
    let tombstone = build_cache_tombstone_path(cache);
    if let Err(e) = std::fs::rename(cache, &tombstone) {
        let _ = guard.unlock();
        return Err(e);
    }
    // Release the instant the rename lands - the delete below never runs with the guard
    // held, so it can never block (or be blocked by) a build starting fresh at the now-absent
    // original path.
    let _ = guard.unlock();
    let bytes = dir_size_bytes(&tombstone);
    reap_then_remove_dir(&tombstone, scratch_root);
    Ok(BuildCacheReclaim::Reclaimed(bytes))
}

/// A short human-readable size (`5.5G`, `12.0M`, `340.0K`, `18B`) for a residue line.
fn human_size(bytes: u64) -> String {
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    const KB: u64 = 1 << 10;
    if bytes >= GB {
        format!("{:.1}G", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1}M", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{:.1}K", bytes as f64 / KB as f64)
    } else {
        format!("{bytes}B")
    }
}

/// Render a [`ResidueReport`] as `rigger validate` stderr advisory lines: one line per item tree
/// that stays ([`kept_line`]), then, when there is residue, a single `warning:`-prefixed block
/// with one indented, sized line per leftover so an operator sees what to reclaim. Empty when
/// there is neither (validate stays silent).
fn format_residue(report: &ResidueReport) -> Vec<String> {
    let mut lines: Vec<String> = report
        .item_trees
        .iter()
        .map(|(path, why)| kept_line(path, why))
        .collect();
    if report.is_empty() {
        return lines;
    }
    let mut msg = String::from(
        "warning: residue found under the scratch root (surfaced only - validate never \
         removes it):",
    );
    for (name, bytes) in &report.worktrees {
        msg.push_str(&format!(
            "\n  worktree with no live unit: {name} ({})",
            human_size(*bytes)
        ));
    }
    for (name, bytes) in &report.caches {
        msg.push_str(&format!(
            "\n  orphaned build cache: {name} ({})",
            human_size(*bytes)
        ));
    }
    for (path, bytes) in &report.shadow_stores {
        msg.push_str(&format!(
            "\n  shadow store: {path} ({})",
            human_size(*bytes)
        ));
    }
    for b in &report.branches {
        msg.push_str(&format!("\n  branch with no live unit: {b}"));
    }
    for (name, tip) in &report.held {
        let short = &tip[..tip.len().min(12)];
        msg.push_str(&format!("\n  ref held aside: {name} at {short}"));
    }
    lines.push(msg);
    lines
}

// ---- spec 77 criterion 6: FOOTPRINT ACCOUNTING ------------------------------------

/// One category of rigger's total on-disk footprint (spec 77 criterion 6): its human name,
/// TOTAL bytes (live and dead together), the bytes within it that are DEAD (no longer
/// needed by anything live - see each producer below for how "dead" is decided per
/// category), and the command an operator runs to reclaim it. `reclaim_hint` is `None` for
/// a category with no rigger-owned reclaim command at all (store, backups: spec 77 Global
/// Constraint 4, "the store and its backups are NEVER auto-deleted... only the operator
/// removes them") - such a category is reported but never flagged. `reclaimable` lists the
/// dead entries `rigger reset --build-cache` removes one by one ([`reclaim_dead_footprint`]) -
/// the SAME entries whose bytes `dead_bytes` counts, so the advisory and the reaper read one
/// accounting (gap 96). It is empty for a category that verb does not reclaim entry by entry:
/// store and backups (never auto-deleted), worktrees (git-registered, reclaimed by the next
/// `rigger run`'s start sweeps), and the shared build cache (reclaimed whole, under its guard, by
/// [`reclaim_shared_build_cache`]).
#[derive(Debug, Clone, PartialEq)]
struct FootprintCategory {
    name: &'static str,
    total_bytes: u64,
    dead_bytes: u64,
    reclaim_hint: Option<&'static str>,
    reclaimable: Vec<DeadEntry>,
}

/// One dead entry a footprint category counts: its path, and the resolved root it was
/// enumerated under, which authorizes the reap that runs before its removal.
#[derive(Debug, Clone, PartialEq)]
struct DeadEntry {
    path: PathBuf,
    root: PathBuf,
}

/// The dead-share threshold (spec 77 criterion 6, "flags any category whose dead share
/// exceeds an advisory threshold"): a category whose `dead_bytes / total_bytes` reaches
/// this percentage is named in a footprint advisory. One fixed constant, not a config
/// knob - the Design text names a threshold, not a tunable, and every other `rigger
/// validate` residue-style advisory in this file is similarly unconditional (ANY residue
/// is reported) or fixed, never per-project configurable.
const FOOTPRINT_DEAD_SHARE_THRESHOLD_PCT: u64 = 50;

/// Reclaim hint for dead worktrees: reclaimed automatically the moment the next `rigger run`
/// starts ([`rigger::worktree::sweep_terminal`] and [`reclaim_orphan_scratch`]), which deregister
/// each from git as they remove it - so a dead entry an operator sees here is transient, not a
/// leak requiring manual action - naming both the automatic path and the manual fallback for an
/// operator with no run to start. A `rigger-wt-` tree git has on an item branch, which the orphan
/// sweep keeps, is never counted dead ([`scan_residue`]), so this hint does not speak of it.
const FOOTPRINT_RECLAIM_HINT_UNIT_SCOPED: &str =
    "reclaimed automatically by the next `rigger run`, or remove the listed dirs directly";

/// Reclaim hint for the code store's facts memo: the store reaps it within its cap by itself,
/// and `rigger reset --derived` clears it whole.
const FOOTPRINT_RECLAIM_HINT_CODE_FACTS_MEMO: &str =
    "reaped by the code store within its cap, or cleared by `rigger reset --derived`";

/// Reclaim hint for dead per-unit caches (gap 96): `rigger reset --build-cache` reclaims them
/// now, and the next `rigger run`'s orphan backstop ([`reclaim_orphan_scratch`]) would too - an
/// operator with no run to start needs the verb, not a run that may never come.
const FOOTPRINT_RECLAIM_HINT_UNIT_CACHES: &str =
    "`rigger reset --build-cache` reclaims it now (the next `rigger run` also does)";

/// Reclaim hint for the registered-scratch-roots category (spec 77 criterion 6): a dead spawn
/// leaf is reclaimed when its spawn's result records - the host reclaims it for every spawn it
/// ends, and `rigger result` for the spawn id it is given, regardless of outcome (spec 34
/// criterion 1, spec 77 criterion 3). The orphan case this category exists to surface is a
/// hung, never-retried spawn whose result is never recorded, its scratch left behind: nothing
/// reclaims it until a recorded result names it, or the operator verb runs.
const FOOTPRINT_RECLAIM_HINT_SPAWN_SCOPED: &str =
    "`rigger reset --build-cache` reclaims it now (recording `rigger result` for the owning spawn also does)";

/// Reclaim hint for the "unowned agent scratch" category (spec 77 criterion 6): a top-level
/// dir (or bare file) directly under `agent-scratch` that carries NO run/spawn structure at
/// all - the ad-hoc leak the AGENT SCRATCH IS SPAWN-OWNED Design bullet names by example
/// (`agent-scratch/u77c4-target`, a `CARGO_TARGET_DIR` an agent pointed directly under
/// `agent-scratch` instead of through the `rigger_scratch` tool's own `<run>/<spawn>`
/// container). The per-spawn reclaim on a recorded result ([`reclaim_spawn_scratch`]) is keyed
/// on a spawn id this shape does not carry, so it will NEVER reach it automatically - this names
/// the operator verb that does.
const FOOTPRINT_RECLAIM_HINT_UNOWNED_AGENT_SCRATCH: &str =
    "no run or spawn owns this, so nothing reclaims it automatically - `rigger reset \
     --build-cache` reclaims it now; point future manual scratch/your build cache variable at the \
     `rigger_scratch` tool's own container instead of a hardcoded agent-scratch/<name> literal";

/// The TOTAL bytes (live and dead together, unconditionally) of the three name-prefix
/// shapes [`scan_residue`] already classifies: `rigger-wt-<slug>` worktrees,
/// `cargo-target-<slug>` per-unit build caches and `rigger-gate-<slug>` gate scratch roots, and the
/// bare `cargo-target`/`target`
/// SHARED build cache. No liveness decision is made here at all - just a name-prefix sum -
/// so [`worktree_belongs_to_live`] is never re-derived a second time; the DEAD half of each
/// category comes from calling [`scan_residue`] itself (see [`scratch_footprint`]), the one
/// place that authority already lives.
///
/// Returns `(worktrees_total, per_unit_caches_total, shared_build_cache_total)`.
fn scratch_totals(scratch_root: &Path) -> (u64, u64, u64) {
    let (mut wt_total, mut cache_total, mut build_cache_total) = (0u64, 0u64, 0u64);
    if let Ok(entries) = std::fs::read_dir(scratch_root) {
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let bytes = dir_size_bytes(&entry.path());
            if name.starts_with(rigger::worktree::UNIT_WORKTREE_PREFIX) {
                wt_total += bytes;
            } else if name == "target" || name == "cargo-target" {
                build_cache_total += bytes;
            } else if rigger::worktree::unit_scratch_slug(&name).is_some() {
                cache_total += bytes;
            }
        }
    }
    (wt_total, cache_total, build_cache_total)
}

/// Measure the three categories composed of many individually-classifiable entries
/// directly under `scratch_root`: `rigger-wt-<slug>` worktrees, `cargo-target-<slug>`
/// per-unit build caches, and the bare `cargo-target`/`target` SHARED build cache (Gap 14,
/// spec 77 criterion 5's `reset --build-cache` target). Per `d-p77-c6-prior-art`
/// ("reusing scan_residue's directory-walking rather than building a second parallel
/// scanner"): the DEAD half of worktrees/per-unit-caches comes DIRECTLY from calling
/// [`scan_residue`] - the same authority [`residue_advisories`] reads - and summing its
/// already-classified entries, never a second, independently-derived liveness decision.
/// [`scan_residue`]'s worktrees and caches only ever hold DEAD entries (by construction: a
/// live one is never pushed), so every byte it returns for a category counts fully toward that
/// category's dead share. The TOTAL half ([`scratch_totals`]) makes no liveness decision at
/// all, so a tree `repo` has on an item branch counts in the worktrees total and, being no
/// residue, never in its dead share. The bare shared cache has no owning unit to be live or
/// dead FOR, so its whole size counts as dead: a pure cache is always fully reclaimable (spec
/// 77 Design, criterion 5).
///
/// Returns `(worktrees, per_unit_caches, shared_build_cache)` in that order.
fn scratch_footprint(
    repo: &str,
    scratch_root: &Path,
    live_slugs: &std::collections::HashSet<String>,
    dead_slugs: &std::collections::HashSet<String>,
) -> (FootprintCategory, FootprintCategory, FootprintCategory) {
    let (wt_total, cache_total, build_cache_total) = scratch_totals(scratch_root);
    let residue = scan_residue(
        repo,
        scratch_root,
        live_slugs,
        dead_slugs,
        &[],
        &std::collections::HashSet::new(),
    );
    let wt_dead: u64 = residue.worktrees.iter().map(|(_, bytes)| bytes).sum();
    // `residue.caches` conflates the shared cache (bare `cargo-target`/`target`) with
    // per-unit caches (`cargo-target-<slug>`, `review-target-<slug>`, `rigger-gate-<slug>`); only the latter belong to
    // THIS category - the shared cache's dead share is decided unconditionally above, not read
    // from here.
    let dead_caches: Vec<&(String, u64)> = residue
        .caches
        .iter()
        .filter(|(name, _)| rigger::worktree::unit_scratch_slug(name).is_some())
        .collect();
    (
        FootprintCategory {
            name: "worktrees",
            total_bytes: wt_total,
            dead_bytes: wt_dead,
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_UNIT_SCOPED),
            reclaimable: Vec::new(),
        },
        FootprintCategory {
            name: "per-unit caches",
            total_bytes: cache_total,
            dead_bytes: dead_caches.iter().map(|(_, bytes)| bytes).sum(),
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_UNIT_CACHES),
            reclaimable: dead_caches
                .iter()
                .map(|(name, _)| DeadEntry {
                    path: scratch_root.join(name),
                    root: scratch_root.to_path_buf(),
                })
                .collect(),
        },
        FootprintCategory {
            name: "shared build cache",
            total_bytes: build_cache_total,
            dead_bytes: build_cache_total,
            reclaim_hint: Some("rigger reset --build-cache"),
            reclaimable: Vec::new(),
        },
    )
}

/// The `store`, `backups` and `episode archive` categories' total bytes, over the regular files
/// directly under `rigger_dir` (the `.rigger` store directory) and, where the clone's `record` is not
/// there, the record's own files (its name's and its archive's) in the directory it lies in: every
/// one whose name contains `.bak` is a
/// BACKUP (spec 77 Design, "the store and its backups"; every backup this codebase creates names
/// itself `<store-file>.bak-<suffix>`), every other file whose name starts with
/// [`rigger::retention::EPISODE_ARCHIVE`] (the archive `rigger reset --runs` moves ended runs'
/// episodes to, with its `-wal` and `-shm`) is the EPISODE ARCHIVE, and every other file whose
/// name starts with `events.db`, `graph.db`, or `progress.db` (covering each store file's own
/// `-shm`/`-wal` sidecars) is the live STORE, as is the relaunched driver's output
/// ([`relaunch::DRIVER_OUTPUT_FILE`], which each relaunch overwrites and `rigger reset --runs`
/// removes) and the keeper output ([`relaunch::KEEPER_OUTPUT_FILE`]). No category has a
/// `dead_bytes` split or a reclaim command - spec 77 Global Constraint 4 forbids rigger from ever
/// auto-deleting the store or a backup, and nothing in rigger deletes the archive (spec 143), so
/// accounting only reports their size.
fn store_and_backup_bytes(rigger_dir: &Path, record: &Path) -> (u64, u64, u64) {
    let mut store = 0u64;
    let mut backups = 0u64;
    let mut episodes = 0u64;
    let files = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let apart = record
        .parent()
        .filter(|dir| canonical_or_spelled(dir) != canonical_or_spelled(rigger_dir));
    let of_the_record = apart.into_iter().flat_map(files).filter(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with(EVENT_LOG) || name.starts_with(rigger::retention::EPISODE_ARCHIVE)
    });
    for entry in files(rigger_dir).chain(of_the_record) {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if name.contains(".bak") {
            backups += size;
        } else if name.starts_with(rigger::retention::EPISODE_ARCHIVE) {
            episodes += size;
        } else if name.starts_with(EVENT_LOG)
            || name.starts_with("graph.db")
            || name.starts_with("progress.db")
            || name == relaunch::DRIVER_OUTPUT_FILE
            || name == relaunch::KEEPER_OUTPUT_FILE
        {
            store += size;
        }
    }
    (store, backups, episodes)
}

/// Paths, each with its size in bytes.
type SizedPaths = Vec<(PathBuf, u64)>;

/// `root`'s direct child directories whose name is NOT in `live_leaf_names`, each with its
/// size - the one-level DEAD half of a scratch root whose direct children
/// are themselves spawn leaves (a well-formed `agent-scratch` run-id container's own shape:
/// every entry directly under it IS a [`crate::liveness::marker_filename`]-encoded spawn
/// leaf, [`crate::driver::replay::spawn_scratch_path`]). A leaf present in `live_leaf_names`
/// is spared (it is a real in-flight spawn's own scratch); everything else - a completed
/// spawn's leaf `reclaim_spawn_scratch` has not yet reclaimed, or a leftover from a run
/// this process no longer tracks - counts fully dead, mirroring how [`scratch_footprint`]
/// already treats an un-owned entry elsewhere in this file. Best-effort like every other
/// scratch walk here: an unreadable `root` reads as empty, never an error.
fn dead_spawn_leaves(
    root: &Path,
    live_leaf_names: &std::collections::HashSet<String>,
) -> SizedPaths {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
        .filter(|e| !live_leaf_names.contains(&e.file_name().to_string_lossy().into_owned()))
        .map(|e| (e.path(), dir_size_bytes(&e.path())))
        .collect()
}

/// Whether `dir`'s own direct children are ALL directories - the shape a WELL-FORMED run-id
/// container under `agent-scratch` always has, since [`crate::driver::replay::spawn_scratch_path`]
/// only ever creates spawn-id SUBDIRECTORIES there, never a bare file directly inside a
/// run-id dir. [`classify_agent_scratch`]'s structural test for telling such a container
/// apart from an ad-hoc dir with no run/spawn nesting at all (a leaked `CARGO_TARGET_DIR`
/// pointed directly under `agent-scratch` always holds at least one bare file at its own
/// root - cargo's `CACHEDIR.TAG` / `.rustc_info.json` sit there unconditionally). An
/// unreadable or empty `dir` reads as well-formed (vacuously true: nothing to misclassify).
fn looks_like_run_container(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries
        .flatten()
        .all(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(true))
}

/// Classify every entry directly under `agent_scratch_root` (spec 77 criterion 6, closing
/// the AGENT SCRATCH IS SPAWN-OWNED Design bullet's own named gap: "top-level ad-hoc dirs
/// ... that footprint accounting folds into dead-run buckets"): a WELL-FORMED run-id
/// container ([`looks_like_run_container`]) is walked one level deeper for its own per-spawn
/// liveness, exactly as the prior single-purpose walk did; anything else - a bare FILE
/// directly under `agent_scratch_root`, or a directory that fails the run-container test -
/// is an UNOWNED, ad-hoc dir with no run/spawn structure at all, returned separately BY NAME
/// rather than folded into the well-formed dead-bytes tally: no run and no spawn owns it, so
/// classifying it via run/spawn liveness would misrepresent what it even is, not just
/// whether it is dead.
///
/// `live_leaf_names` is scoped to spawns the CURRENT run itself requested
/// ([`current_run_units`]), so it may only be consulted for the ONE run-id subdir that IS
/// the current run (`current_run_leaf`) - every OTHER run-id container counts fully dead
/// unconditionally (an empty live set), regardless of whether its own leaf names happen to
/// COINCIDE with a current-run leaf name. This (run_id, leaf) keying, not leaf name alone,
/// is what closes `sdet-u77c6r2-cross-run-leaf-collision-hides-the-highest-stakes-orphan`:
/// the routine self-hosting pattern (a killed run followed by a fresh run that re-proposes
/// the IDENTICAL unit/spawn id) puts a live current-run spawn and an abandoned prior run's
/// orphan under the SAME leaf name in two DIFFERENT run-id subdirs; matching by leaf name
/// alone would spare both, silently hiding the orphan this category exists to surface. When
/// `current_run_leaf` is `None` (no run has ever started, so nothing can be "this run's own
/// subdir") every run-id subdir counts fully dead, matching the same "no live units" degrade
/// [`current_run_units`] itself already falls back to.
///
/// A critique run's directory (`critique-<hash>`, [`rigger::review::is_critique_run`]) is classed whole
/// by the one rule that names a live critique ([`critique::LiveCritiques`]): while it
/// [`spares`](critique::LiveCritiques::spares) the entry, the entry is live, neither dead nor ad
/// hoc; otherwise it is one dead entry, its leaves not walked, so the reclaim removes the
/// container itself whatever its shape.
///
/// Returns `(dead_leaves_of_well_formed_containers, ad_hoc_entries)`: a `(path, bytes)` pair
/// per dead spawn leaf or ended critique container, and a `(name, bytes)` pair per unowned
/// top-level entry.
fn classify_agent_scratch(
    agent_scratch_root: &Path,
    current_run_leaf: Option<&str>,
    live_leaf_names: &std::collections::HashSet<String>,
    live_critiques: &critique::LiveCritiques,
) -> (SizedPaths, Vec<(String, u64)>) {
    let Ok(entries) = std::fs::read_dir(agent_scratch_root) else {
        return (Vec::new(), Vec::new());
    };
    let no_live_leaves = std::collections::HashSet::new();
    let mut dead = Vec::new();
    let mut ad_hoc = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        if !is_dir {
            // A bare file sitting directly under agent-scratch: unowned by construction -
            // no run/spawn nesting can even begin at a file.
            let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            ad_hoc.push((name, bytes));
            continue;
        }
        let path = entry.path();
        if rigger::review::is_critique_run(&name) {
            if !live_critiques.spares(&name) {
                let bytes = dir_size_bytes(&path);
                dead.push((path, bytes));
            }
        } else if looks_like_run_container(&path) {
            let is_current_run = current_run_leaf.is_some_and(|leaf| name == leaf);
            let live = if is_current_run {
                live_leaf_names
            } else {
                &no_live_leaves
            };
            dead.extend(dead_spawn_leaves(&path, live));
        } else {
            ad_hoc.push((name, dir_size_bytes(&path)));
        }
    }
    (dead, ad_hoc)
}

/// Rigger's total on-disk footprint by category (spec 77 criterion 6, FOOTPRINT
/// ACCOUNTING): store, backups, shared build cache, per-unit caches, worktrees, and
/// registered scratch roots - the six categories the Design bullet names, in that order -
/// PLUS a seventh, "unowned agent scratch", the Done-when text's own added requirement: a
/// top-level ad-hoc dir directly under `agent-scratch` with no run/spawn owner is reported
/// separately here, never folded into "registered scratch roots"'s dead-run-keyed tally
/// ([`classify_agent_scratch`]). The registered scratch roots category is `agent-scratch`
/// alone. An eighth, "code facts memo", is the code store's facts memo under the project's
/// `.rigger/store/code/`, which the store reaps within its cap and `rigger reset --derived`
/// clears; none of it is dead. A ninth, "episode archive", is the file `rigger reset --runs`
/// moves ended runs' episodes to, with its `-wal` and `-shm` (spec 143); the operator deletes
/// it, so it has no dead bytes and no reclaim hint.
///
/// Read-only (`read_dir`/`metadata` walks, and git asked which dead trees are on item branches),
/// so a fixture tree with seeded files/dirs drives this directly in a
/// unit test - matching spec 77 criterion 6's own Done-when text ("on a fixture tree with
/// seeded category sizes").
fn footprint_report(
    loc: &StoreLocation,
    scratch_root: &Path,
    live_slugs: &std::collections::HashSet<String>,
    dead_slugs: &std::collections::HashSet<String>,
    current_run_scratch_leaf: Option<&str>,
    live_spawn_leaf_names: &std::collections::HashSet<String>,
    live_critiques: &critique::LiveCritiques,
) -> Vec<FootprintCategory> {
    let rigger_dir = loc.absolute_dir();
    let record = loc.record_in(&rigger_dir);
    let (store_bytes, backup_bytes, episode_bytes) =
        store_and_backup_bytes(&rigger_dir, Path::new(&record));
    let (worktrees, unit_caches, build_cache) =
        scratch_footprint(&loc.repo_root(), scratch_root, live_slugs, dead_slugs);
    // Registered scratch roots (spec 34 `agent-scratch`): a spawn-keyed category, so its
    // dead share is decided by SPAWN liveness (`live_spawn_leaf_names`, `current_run_units`), not
    // the
    // unit liveness `scratch_footprint` reads above - closes
    // `adj-u77c6-verdict-reject-unflaggable-highest-stakes-category`
    // (supersedes `d-u77c6-footprint-design`'s dead_bytes:0/reclaim_hint:None narrowing,
    // which deferred this classification to spec 77 criterion 4; that deferral was empty -
    // criterion 4 only reaps the per-unit cargo-target cache, never this category, per
    // `adv-u77c6-registered-scratch-roots-dead-share-never-flaggable`). `agent-scratch`
    // additionally keys that liveness check by RUN, not just spawn leaf
    // (`current_run_scratch_leaf`, closing
    // `sdet-u77c6r2-cross-run-leaf-collision-hides-the-highest-stakes-orphan`).
    let agent_scratch_root = scratch_root.join("agent-scratch");
    let (agent_scratch_dead, ad_hoc_entries) = classify_agent_scratch(
        &agent_scratch_root,
        current_run_scratch_leaf,
        live_spawn_leaf_names,
        live_critiques,
    );
    // The ad-hoc entries' bytes are excluded from "registered scratch roots"'s own total -
    // NOT just its dead share - so a byte can never appear in both categories at once
    // (spec 77 criterion 6 Done-when: "never folded into a dead-run bucket").
    let ad_hoc_bytes: u64 = ad_hoc_entries.iter().map(|(_, bytes)| bytes).sum();
    let agent_scratch_well_formed_total =
        dir_size_bytes(&agent_scratch_root).saturating_sub(ad_hoc_bytes);
    let code_facts_memo = (rigger_dir.parent())
        .map(|root| rigger_store::code::Store::new(root).memo_dir())
        .unwrap_or_default();
    vec![
        FootprintCategory {
            name: "store",
            total_bytes: store_bytes,
            dead_bytes: 0,
            reclaim_hint: None,
            reclaimable: Vec::new(),
        },
        FootprintCategory {
            name: "backups",
            total_bytes: backup_bytes,
            dead_bytes: 0,
            reclaim_hint: None,
            reclaimable: Vec::new(),
        },
        build_cache,
        unit_caches,
        worktrees,
        FootprintCategory {
            name: "registered scratch roots",
            total_bytes: agent_scratch_well_formed_total,
            dead_bytes: agent_scratch_dead.iter().map(|(_, bytes)| bytes).sum(),
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_SPAWN_SCOPED),
            reclaimable: agent_scratch_dead
                .into_iter()
                .map(|(path, _)| DeadEntry {
                    path,
                    root: scratch_root.to_path_buf(),
                })
                .collect(),
        },
        FootprintCategory {
            name: "unowned agent scratch",
            total_bytes: ad_hoc_bytes,
            // No run and no spawn owns it - the whole point of the classification - so it is
            // always fully dead, mirroring how the bare shared build cache above is always
            // fully dead: there is no "live" reading of a byte nothing owns.
            dead_bytes: ad_hoc_bytes,
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_UNOWNED_AGENT_SCRATCH),
            reclaimable: ad_hoc_entries
                .iter()
                .map(|(name, _)| DeadEntry {
                    path: agent_scratch_root.join(name),
                    root: scratch_root.to_path_buf(),
                })
                .collect(),
        },
        FootprintCategory {
            name: "code facts memo",
            total_bytes: dir_size_bytes(&code_facts_memo),
            // Every entry is one a read may take, and the store reaps the memo itself within its
            // cap on each advance and each overlay read that writes it, so none is dead.
            dead_bytes: 0,
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_CODE_FACTS_MEMO),
            reclaimable: Vec::new(),
        },
        FootprintCategory {
            name: "episode archive",
            total_bytes: episode_bytes,
            dead_bytes: 0,
            reclaim_hint: None,
            reclaimable: Vec::new(),
        },
    ]
}

/// `rigger validate`'s footprint ADVISORY (spec 77 criterion 6): warn, per category, when
/// its dead share (`dead_bytes / total_bytes`) reaches
/// [`FOOTPRINT_DEAD_SHARE_THRESHOLD_PCT`], naming the reclaiming command. Advisory tone -
/// never changes validate's exit status - and a category with no reclaim command at all
/// (`reclaim_hint: None` - store, backups, episode archive) is never flagged regardless of its
/// dead share,
/// matching spec 77 Global Constraint 4 (never auto-deleted, reported only). An empty
/// category (`total_bytes == 0`) is silent, not a divide-by-zero: nothing to flag.
fn footprint_advisories(categories: &[FootprintCategory]) -> Vec<String> {
    categories
        .iter()
        .filter_map(|c| {
            if c.total_bytes == 0 {
                return None;
            }
            let hint = c.reclaim_hint?;
            let dead_pct = c.dead_bytes.saturating_mul(100) / c.total_bytes;
            if dead_pct < FOOTPRINT_DEAD_SHARE_THRESHOLD_PCT {
                return None;
            }
            Some(format!(
                "warning: {} is {dead_pct}% dead ({} of {} reclaimable) - {hint}",
                c.name,
                human_size(c.dead_bytes),
                human_size(c.total_bytes)
            ))
        })
        .collect()
}

/// What `rigger reset --build-cache` did to one footprint category's dead entries (gap 96):
/// the bytes and entries it removed, and each entry it left in place because a live process
/// still holds it.
#[derive(Debug, Default, PartialEq)]
struct FootprintReclaim {
    name: &'static str,
    bytes: u64,
    removed: usize,
    held: Vec<PathBuf>,
}

/// Reclaim every dead entry the footprint accounting lists (gap 96, ONE ACCOUNTING, ONE
/// REAPER): the exact entries `rigger validate` counts dead in each category's `reclaimable`,
/// never a second, independently-derived notion of dead. Before any removal it checks for a
/// holder ([`rigger::holders::processes_holding`]: a process whose cwd or open file descriptor
/// is inside) and leaves a held entry where it is; a directory is then removed through
/// [`reap_then_remove_dir`] under the root it was enumerated from. Best-effort per entry: one
/// that still exists afterwards is neither counted nor reported as removed.
fn reclaim_dead_footprint(categories: &[FootprintCategory]) -> Vec<FootprintReclaim> {
    categories
        .iter()
        .filter(|c| !c.reclaimable.is_empty())
        .map(|c| {
            let mut done = FootprintReclaim {
                name: c.name,
                ..FootprintReclaim::default()
            };
            for entry in &c.reclaimable {
                if !rigger::holders::processes_holding(&entry.path).is_empty() {
                    done.held.push(entry.path.clone());
                    continue;
                }
                let bytes = if entry.path.is_dir() {
                    let bytes = dir_size_bytes(&entry.path);
                    reap_then_remove_dir(&entry.path, &entry.root);
                    bytes
                } else {
                    let bytes = entry.path.metadata().map(|m| m.len()).unwrap_or(0);
                    let _ = std::fs::remove_file(&entry.path);
                    bytes
                };
                if !entry.path.exists() {
                    done.bytes += bytes;
                    done.removed += 1;
                }
            }
            done
        })
        .collect()
}

/// The lines `rigger reset --build-cache` reports for [`reclaim_dead_footprint`]'s outcome:
/// per category, what it reclaimed and, separately, every entry a live process kept.
fn footprint_reclaim_lines(reclaims: &[FootprintReclaim]) -> Vec<String> {
    let mut lines = Vec::new();
    for r in reclaims {
        if r.removed > 0 {
            lines.push(format!(
                "--build-cache: reclaimed {} ({} byte(s)) from {} ({} dead entr{})",
                human_size(r.bytes),
                r.bytes,
                r.name,
                r.removed,
                if r.removed == 1 { "y" } else { "ies" }
            ));
        }
        if !r.held.is_empty() {
            let held: Vec<String> = r.held.iter().map(|p| p.display().to_string()).collect();
            lines.push(format!(
                "--build-cache: left {} dead entr{} of {} in place - a live process still holds \
                 each: {}",
                r.held.len(),
                if r.held.len() == 1 { "y" } else { "ies" },
                r.name,
                held.join(", ")
            ));
        }
    }
    lines
}

/// `entry` under the project's `.rigger/` directory: `<root>/.rigger/<entry>`.
fn rigger_path(root: &Path, entry: &str) -> std::path::PathBuf {
    root.join(RIGGER_DIR).join(entry)
}

/// The project's agent directory, `<root>/.rigger/agents/`: where `rigger init` seeds its
/// starter agents, `rigger setup --agents` imports a fleet, and a run's definition hash reads
/// every agent definition.
fn project_agents_dir(root: &Path) -> std::path::PathBuf {
    rigger_path(root, "agents")
}

/// What an install step did to a file it manages under the project root (a registry skill, the docs pre-commit hook, or an `.mcp.json` or
/// `.claude/settings.json` entry), so `rigger setup` can REPORT a refresh but stay a silent
/// no-op when nothing drifted (spec 05, criterion 4: setup is re-runnable - it detects and
/// refreshes a drifted installed file, reports the refresh, and changes nothing when the file
/// is already current).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallOutcome {
    /// No file was installed before; the managed copy was written fresh.
    Installed,
    /// An installed file had DRIFTED from the managed copy (e.g. an older `rigger` build
    /// wrote it, or a hand-edit) and was refreshed to match this binary.
    Refreshed,
    /// The installed file already matched the managed copy byte-for-byte, so nothing was
    /// written - a rerun changes nothing (not even the file's mtime, which the grounder
    /// keys off).
    AlreadyCurrent,
    /// The installed skill is the project's own copy under `.rigger/skills/`
    /// ([`project_skill_path`]), written verbatim only when the installed file differed (spec
    /// 121, criterion 14). A state, not a write: `rigger setup` reads it as
    /// [`AlreadyCurrent`](Self::AlreadyCurrent) and reports nothing for it.
    ProjectCopy,
    /// What an earlier setup wrote into the file was taken out of it: the docs pre-commit hook's
    /// managed block, where the repository tracks no rendered document, or the lookup hook's entry
    /// in `.claude/settings.json`, where the workflow does not declare `defaults.grep_guard`.
    Removed,
}

impl InstallOutcome {
    /// Whether `rigger setup` reports this outcome as a change: only a fresh install, a refresh
    /// or a removal is one, so a rerun whose every step is
    /// [`AlreadyCurrent`](Self::AlreadyCurrent) or [`ProjectCopy`](Self::ProjectCopy) stays a
    /// silent no-op.
    fn is_change(self) -> bool {
        matches!(self, Self::Installed | Self::Refreshed | Self::Removed)
    }
}

/// Write `contents` to `path` ONLY when it is absent or differs, returning [what it
/// did](InstallOutcome). A byte-identical file is left untouched so a `rigger setup` rerun
/// is a true no-op: rewriting identical content would still bump the file's mtime, an
/// observable side effect (the grounder's staleness gate keys off mtime). Parent
/// directories are created so a fresh checkout installs cleanly. This is the SINGLE
/// authority for the compare-then-write-if-changed install step, shared by
/// every install ([`install_skills`] among them) so none can drift in how it detects and
/// reports a no-op.
fn install_file_if_changed(
    path: &Path,
    contents: &[u8],
) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existed = path.exists();
    if existed && std::fs::read(path)? == contents {
        return Ok(InstallOutcome::AlreadyCurrent);
    }
    std::fs::write(path, contents)?;
    Ok(if existed {
        InstallOutcome::Refreshed
    } else {
        InstallOutcome::Installed
    })
}

/// The directory a skill lives under as `<SKILLS_DIR>/<name>/SKILL.md`: at the project root for
/// a registry skill's committed source ([`skill_source_rel`]), and under `.rigger/` for a
/// project's own copy of one ([`project_skill_path`]), the directory [`install_skills`] lists to
/// find each copy and each stray.
const SKILLS_DIR: &str = "skills";

/// Where `rigger docs` writes a registry skill's rendered content, relative to the project
/// root: `skills/<name>/SKILL.md`. Committed and drift-checked (spec 20, unit 2; spec 68,
/// criterion 1) and installed into `.claude/skills/` by `rigger setup` (see
/// [`skill_install_path`]) - one naming convention, one function, shared by `rigger docs`,
/// the docs-drift gate, and the CI-lane guard, so the three can never disagree on where a
/// skill's committed source lives.
fn skill_source_rel(name: &str) -> String {
    format!("{SKILLS_DIR}/{name}/SKILL.md")
}

/// Where a project keeps its own copy of the registry skill `name`, which `rigger setup`
/// installs verbatim in place of that skill's render (spec 121, criterion 14):
/// `<root>/.rigger/skills/<name>/SKILL.md`, the [`rigger_path`] entry at [`skill_source_rel`].
/// `rigger docs` and the docs-drift gate never read it.
fn project_skill_path(root: &Path, name: &str) -> std::path::PathBuf {
    rigger_path(root, &skill_source_rel(name))
}

/// Where `rigger setup` installs a registry skill, relative to the project root:
/// `<root>/.claude/skills/<name>/SKILL.md`. Claude Code auto-discovers skills under
/// `.claude/skills/`, so the installed file is loadable the moment it is written - a file
/// DISTINCT from the committed, drift-checked source at
/// [`skill_source_rel`] (which `rigger docs` renders and `rigger validate` re-renders
/// against). Rooted at `root` so it is testable against a temp dir.
fn skill_install_path(root: &Path, name: &str) -> std::path::PathBuf {
    root.join(".claude")
        .join("skills")
        .join(name)
        .join("SKILL.md")
}

/// The [`rigger_path`] entry where a repo declares its skill-registry project overlay:
/// `<root>/.rigger/docs-overlay.yml`. Optional - an absent file means every installed skill
/// carries only the shared defaults.
const DOCS_OVERLAY_FILE: &str = "docs-overlay.yml";

/// A per-repo overlay that adds THIS repository's specifics to every INSTALLED registry
/// skill WITHOUT editing the shared discipline source (overlay honored per entry - spec
/// 68, criterion 1). The facts a downstream project may differ on - the base branch a run
/// anchors on, where the repo keeps its specs and the project's own Global constraints -
/// are read from [`DOCS_OVERLAY_FILE`] and merged onto the code-derived [`docs_context`]
/// before each skill is rendered and installed. Every field is OPTIONAL:
/// an absent overlay file, or an absent field, leaves the shared default in place, so the
/// overlay only ever ADDS repo specifics and never restates the shared discipline. Unknown
/// keys are rejected so a typo fails loudly rather than being silently ignored.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DocsOverlay {
    /// This repo's base branch, overriding [`DEFAULT_BASE_REF`] in the rendered skill.
    #[serde(default)]
    base_ref: Option<String>,
    /// Where this repo keeps its specs, overriding [`DEFAULT_SPECS_LOCATION`].
    #[serde(default)]
    specs_location: Option<String>,
    /// This project's own Global constraints, one entry each, listed under step 6 of the
    /// installed `planning-a-spec` (spec 121, criterion 13).
    #[serde(default)]
    global_constraints: Option<Vec<String>>,
}

impl DocsOverlay {
    /// Merge this overlay onto `ctx`, overriding ONLY the fields the overlay declares, so a
    /// repo customizes just the facts it differs on and inherits the shared defaults for
    /// the rest. Its `specs_location` is not merged here: it reaches `ctx` through
    /// [`declared_specs_location`], spelled as every command spells it.
    fn apply(&self, ctx: &mut rigger::docs::DocsContext) {
        if let Some(base) = &self.base_ref {
            ctx.base_ref = base.clone();
        }
        if let Some(constraints) = &self.global_constraints {
            ctx.global_constraints = constraints.clone();
        }
    }
}

/// Read the project's [`DocsOverlay`] from [`DOCS_OVERLAY_FILE`]. An ABSENT file is the
/// common case and yields an empty overlay (no overrides), so a repo that wants only the
/// shared discipline writes no overlay. A PRESENT but malformed overlay is a LOUD error
/// naming the file, never a silent skip that would install a skill missing the repo
/// specifics the author asked for.
fn read_docs_overlay(root: &Path) -> Result<DocsOverlay, Box<dyn std::error::Error>> {
    let path = rigger_path(root, DOCS_OVERLAY_FILE);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(DocsOverlay::default()),
        Err(e) => return Err(setup_read_error(&path, e)),
    };
    serde_yaml::from_str(&raw)
        .map_err(|e| format!("{} is not a valid docs overlay: {e}", path.display()).into())
}

/// The directory a producer's commits may touch in the project at `root`: the `specs_location`
/// its [`DocsOverlay`] declares, else [`DEFAULT_SPECS_LOCATION`], spelled relative to the root
/// with `/` between its parts and one closing `/` (a `\` reads as `/`, and empty and `.` parts
/// are dropped). A declared location naming no directory inside the project - none at all, an
/// absolute one, or one stepping out through `..` - is an error naming the overlay, as is an
/// overlay [`read_docs_overlay`] refuses.
fn declared_specs_location(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let Some(declared) = read_docs_overlay(root)?.specs_location else {
        return Ok(DEFAULT_SPECS_LOCATION.to_string());
    };
    let spelled = declared.trim().replace('\\', "/");
    let parts: Vec<&str> = spelled
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    if parts.is_empty()
        || spelled.starts_with('/')
        || Path::new(&spelled).is_absolute()
        || parts.contains(&"..")
    {
        return Err(format!(
            "{}: specs_location {declared:?} names no directory inside the project",
            rigger_path(root, DOCS_OVERLAY_FILE).display()
        )
        .into());
    }
    Ok(format!("{}/", parts.join("/")))
}

/// The host values every spawn of one command carries, as [`hooks::resolve_spawn_host`] resolves
/// them at `tree`, the checkout whose helper copies the command's spawns are defined from,
/// leaving [`conductor::SpawnHost::offered`] and [`conductor::SpawnHost::spec`] for `rigger run` to
/// set; its producer output the [`declared_specs_location`] of the project at `desk`. A run hands
/// its item's tree apart from the desk its project lies at; a command with one root hands it twice.
/// Fails as either does.
fn spawn_host(
    defaults: &config::Defaults,
    desk: &Path,
    tree: &Path,
) -> Result<conductor::SpawnHost, Box<dyn std::error::Error>> {
    let output = declared_specs_location(desk)?;
    Ok(hooks::resolve_spawn_host(defaults, tree, &output)?)
}

/// The `rigger setup` failure for a project file at `path` it could not read: the path, then
/// the I/O error `e`.
fn setup_read_error(path: &Path, e: std::io::Error) -> Box<dyn std::error::Error> {
    format!("setup: reading {}: {e}", path.display()).into()
}

/// What [`install_skills`] did: each registry entry's `(name, outcome)` in registry order, and
/// each stray under `.rigger/skills/` - an entry that is not a directory named by a registry
/// entry and holding a `SKILL.md`, so it shadows no shipped skill - by its root-relative path,
/// spelled with `/` on every OS, sorted.
struct SkillInstall {
    outcomes: Vec<(&'static str, InstallOutcome)>,
    strays: Vec<String>,
}

/// The name of every entry in the project's `.rigger/skills/`, none when that directory is
/// absent. A `.rigger/skills` that exists but cannot be listed, a plain file included, fails
/// naming it.
fn project_skill_entries(
    root: &Path,
) -> Result<Vec<std::ffi::OsString>, Box<dyn std::error::Error>> {
    let dir = rigger_path(root, SKILLS_DIR);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(setup_read_error(&dir, e)),
    };
    entries
        .map(|entry| {
            entry
                .map(|entry| entry.file_name())
                .map_err(|e| setup_read_error(&dir, e))
        })
        .collect()
}

/// The bytes of the project's own copy of the skill `name` ([`project_skill_path`]), or `None`
/// when `.rigger/skills/<name>` holds no `SKILL.md` or is a plain file. A copy that exists but
/// cannot be read, a `SKILL.md` that is a directory included, fails naming it.
fn read_project_skill(
    root: &Path,
    name: &str,
) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error>> {
    let path = project_skill_path(root, name);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if hooks::is_absent(&e) => Ok(None),
        Err(e) => Err(setup_read_error(&path, e)),
    }
}

/// Install (or refresh) EVERY skill in [`rigger::docs::skill_registry`] under `root` (spec 68,
/// criterion 1: generalizes the single-skill `install_skill` seam over the whole registry),
/// returning each entry's outcome and the strays ([`SkillInstall`]). ONE code-derived context
/// is built and this repo's [overlay](read_docs_overlay) merged onto it ONCE, then EVERY entry
/// no project copy shadows (below) renders against that same context and installs via
/// [`install_file_if_changed`] - so a downstream repo's base branch, specs location and Global
/// constraints reach every rendered skill that carries them without anyone editing the shared
/// discipline source, and adding an entry to the registry is the ONLY step needed to make a new
/// skill install; this loop needs no per-skill edit.
///
/// A project copy shadows the shipped skill of its exact name (spec 121, criterion 14): an
/// entry of `.rigger/skills/` whose name equals a registry entry's byte for byte
/// (case-sensitive, never trimmed) and that holds a `SKILL.md` installs that file's bytes
/// verbatim in place of the render, with no overlay, reported as
/// [`ProjectCopy`](InstallOutcome::ProjectCopy). Every other entry there is a stray, which
/// installs nothing. The loop is the one place the exact-name rule is read: an entry a copy
/// claims leaves the unclaimed entries, and the strays are what is left. A `.rigger/skills` or
/// a copy that cannot be read fails setup naming it, installing no render in place of that
/// copy. Through [`install_file_if_changed`], each entry writes ONLY when its file is absent or
/// differs, so a `rigger setup` rerun on an up-to-date repo is a true no-op that does not even
/// move a file's mtime.
///
/// The skills name the project's specs location as every command spells it
/// ([`declared_specs_location`]), and one every later command refuses fails the install before
/// any skill renders it.
fn install_skills(root: &Path) -> Result<SkillInstall, Box<dyn std::error::Error>> {
    let specs_location = declared_specs_location(root)?;
    let mut ctx = docs_context();
    read_docs_overlay(root)?.apply(&mut ctx);
    ctx.specs_location = specs_location;
    // Every entry no project copy has claimed yet; what is left after the loop is the strays.
    let mut unclaimed = project_skill_entries(root)?;
    let mut outcomes = Vec::new();
    for entry in rigger::docs::skill_registry() {
        let installed = skill_install_path(root, entry.name);
        let copy = match unclaimed
            .iter()
            .position(|name| name.as_os_str() == entry.name)
        {
            Some(at) => read_project_skill(root, entry.name)?.map(|bytes| (at, bytes)),
            None => None,
        };
        let outcome = match copy {
            Some((at, bytes)) => {
                unclaimed.swap_remove(at);
                install_file_if_changed(&installed, &bytes)?;
                InstallOutcome::ProjectCopy
            }
            None => install_file_if_changed(&installed, entry.render(&ctx).as_bytes())?,
        };
        outcomes.push((entry.name, outcome));
    }
    let mut strays: Vec<String> = unclaimed
        .iter()
        .map(|name| format!("{RIGGER_DIR}/{SKILLS_DIR}/{}", name.to_string_lossy()))
        .collect();
    strays.sort();
    Ok(SkillInstall { outcomes, strays })
}

/// The comment line that OPENS rigger's managed block inside a `pre-commit` hook. It is a
/// shell comment (inert) AND the sentinel [`precommit_block_range`] finds the block by, so a
/// rerun refreshes or takes back exactly that block and never duplicates it - and so a chained
/// hook's own lines, which live outside the sentinels, are never disturbed.
const PRECOMMIT_BEGIN: &str = "# >>> BEGIN rigger docs pre-commit (managed - do not edit) >>>";
/// The comment line that CLOSES rigger's managed block (see [`PRECOMMIT_BEGIN`]).
const PRECOMMIT_END: &str = "# <<< END rigger docs pre-commit (managed) <<<";

/// Render rigger's managed `pre-commit` block: the sentinel-bounded shell that asks the
/// resolved `rigger` whether it has `docs --check` and, only when it does, runs that check -
/// which renders every docs output in memory and writes nothing - so that, whenever the check
/// runs, a commit lands only when every tracked rendered output on disk agrees across the
/// index, the working tree and a fresh render. Its safety invariants, baked into the SCRIPT:
///
/// - ONE LIST OF OUTPUTS: the hook names no output path of its own. It acts on the paths the
///   check reports, which come from the same [`rendered_docs`] list [`write_docs`] writes, so
///   an output added to the registry or [`HANDBOOK_PAGES`] is checked with no edit here.
/// - THE HOOK NEVER WRITES OR STAGES (spec 70): beyond resolving the binary it runs `rigger
///   help`, the check, `rigger version`, `git ls-files` and `git diff`, none of which writes
///   the working tree or the index; staging what a commit carries is the operator's job,
///   always. It REFUSES the commit (`exit 1`), naming each path,
///   when a tracked output is `drifted`, or when a tracked output's working-tree file
///   differs from the index - the commit would then carry content the check did not see,
///   so the refusal tells the operator to stage it. A drift refusal also names the checking
///   binary's path AND its build provenance (`rigger version`) and the two remedies
///   (re-render with the tree-built binary, or reinstall). A binary older than the tree can
///   never write or stage its render into a commit; the most it can do is judge by its own
///   older render - block a commit and name itself as the suspect, or pass docs as old as
///   itself - which is why the tree-built candidates come first and `rigger validate` is the
///   backstop.
/// - TOO OLD TO CHECK: a binary that predates `--check` would ignore the flag and render
///   into the working tree, so the hook never gives a binary `docs` until its `rigger help`
///   (the usage text, which writes nothing on any build) lists `rigger docs --check` - the
///   line `USAGE_TEXT` carries and its unit test pins. Any binary whose help lacks that line,
///   whatever its help's exit status (a build older than the `help` verb answers it as an
///   unknown command), refuses the commit, tracked paths or not, naming the binary, its
///   `version` and the remedy (rebuild from this tree or reinstall): a hook newer than the
///   binary that runs it is an inconsistent install, fixed once.
/// - INERT WHERE NOTHING IS TRACKED: only the reported paths git tracks (`git ls-files
///   --error-unmatch`) count. These are rigger's OWN committed docs and an operator project
///   never carries them (see `docs_freshness`: their absence is not drift), so `rigger setup`
///   installs the hook only where one is tracked (spec 231). A repo can stop tracking them, or
///   check out a branch that tracks none, with the hook still installed: there, with a binary
///   that has `--check`, the block refuses nothing.
/// - GRACEFUL DEGRADE ON UNAVAILABILITY: no binary at all, or a check that fails without
///   reporting any output as drifted, warns to stderr and lets the commit proceed - `rigger
///   validate` / the CI drift check is the hard backstop for that case. A check that ran and
///   found a problem is a hard stop, never a warning.
///
/// BINARY SELECTION (spec 75): the block prefers a `rigger` built FROM THIS TREE over
/// whatever is first on PATH, and runs the RESOLVED binary by its path, so a worktree whose
/// code legitimately changes a rendered fact is checked by a binary that reflects that
/// change. The candidates come in tiers, one target dir each, in authority order: the first
/// tier that holds a build is used, and within it the more recently modified of its release and
/// debug builds is checked, so a stale release build never shadows a fresh debug build beside
/// it; a lower tier never wins on recency, since the run's shared build cache can hold a newer
/// build of another worktree's tree. PATH is the last candidate, so a team's clones need no
/// absolute path to one developer's binary. The run's build caches are looked for under the
/// root rigger resolves ([`Site::main_root`]), asked of git rather than derived from the common
/// directory: the main worktree `git worktree list` names, else, where git records no main
/// checkout, the worktree's own top. The block's own git discovery drops a refusal, and keeps
/// that best-effort: a refusal only leaves the tree-built candidates unnamed, so PATH's binary
/// checks, and git runs the hook only inside a repository.
///
/// The trailing `true` on the pass path (rather than `exit 0`) keeps the block cooperative:
/// it contributes a zero exit when it is the last block, without hard-terminating any block a
/// future tool might append after it. Every `exit 1` is deliberately NOT cooperative - it
/// must abort the whole hook (including anything chained after it), because a commit that is
/// about to be refused should not go on to run further gates.
fn precommit_block() -> String {
    // A raw-string template so the shell indentation is exact and readable; the sentinels are
    // injected from their single-source consts.
    const TEMPLATE: &str = r#"__BEGIN__
# Check rigger's code-derived docs before THIS commit lands: run `rigger docs --check`, which
# renders every docs output in memory, writes nothing, and prints `fresh <path>` or
# `drifted <path>` for each output on disk. Only the paths this repo TRACKS count, so with a
# binary that can check, the hook refuses nothing in a project that tracks none of them. The
# commit is REFUSED, naming each path, when a tracked output is drifted or its working-tree
# file differs from the index (the commit would carry content the check did not see). The
# hook never writes the working tree and never stages; staging is always the operator's own
# act. A binary is given `docs` only once its `rigger help`, which writes nothing, lists
# `rigger docs --check` (a build that predates the check would ignore the flag and render
# instead): one whose help lacks that line, or fails, has not shown it can check, so the
# commit is refused, tracked paths or not, naming it. No `rigger` binary, or a check that
# fails without reporting drift, warns and lets the commit proceed (`rigger validate` / the
# CI drift check is the hard backstop).
#
# BINARY SELECTION (spec 75): prefer a `rigger` BUILT FROM THIS TREE over whatever happens to
# sit first on PATH, so a worktree whose code legitimately changes a rendered fact is checked
# by a binary that actually reflects that change instead of deadlocking against a stale PATH
# install. The candidates come in tiers, one target dir each, most authoritative first: the
# env-provided cargo target dir, this working tree's own local target, this worktree's own
# unit-derived scratch cargo-target - its unit is read from the worktree directory name,
# `rigger-wt-<unit>` - first where the binary relocates it and then where it used to live, and
# the run's shared build-cache target (debug only - unit gates build the debug profile only).
# The first tier that holds a build is the one used, and within it the more recently modified
# of its release and debug builds is checked, so a stale release build never shadows a fresh
# debug build beside it. A lower tier never wins on recency: the shared build cache can hold a
# newer build of another worktree's tree. PATH is consulted only when no tier holds a build.
# The check is only as current as the binary that runs it, which is why the tree-built
# candidates come first.
worktree_top=$(git rev-parse --show-toplevel 2>/dev/null)
worktree_base=$(basename "$worktree_top" 2>/dev/null)
unit=
case "$worktree_base" in
    rigger-wt-*) unit="${worktree_base#rigger-wt-}" ;;
esac
# The root the run's build caches lie under is the one rigger resolves, asked of git: the main
# worktree `git worktree list` names first, unless git marks it bare or names the git directory
# itself (a git directory kept apart), where git records no main checkout and the root is this
# worktree's own top. Telling that last case needs `--path-format`, so git 2.31 or newer; an
# older git roots it at the git directory, where no unit or shared build cache lies, so a build
# is found only in the environment's or this worktree's own target, or on PATH.
main_record=$(git worktree list --porcelain 2>/dev/null | sed '/^$/q')
main_worktree=$(printf '%s\n' "$main_record" | sed -n 's/^worktree //p')
common_dir=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null)
repo_root=
if [ -n "$main_worktree" ]; then
    if printf '%s\n' "$main_record" | grep -qx bare || [ "$main_worktree" = "$common_dir" ]; then
        repo_root=$worktree_top
    else
        repo_root=$main_worktree
    fi
fi
# The relocated per-unit target (spec 89): a unit's build cache is the sibling
# `cargo-target-<unit>` of its worktree under `<cache home>/rigger/<encoded repo root>`,
# where the cache home is XDG_CACHE_HOME when it is an absolute path (the XDG base directory
# specification makes a relative value invalid) and `.cache` under the home otherwise, and
# the repo root is encoded byte by byte - alphanumerics and `-` kept, every other byte as
# `_xx` hex - each exactly as the binary resolves it, so this shell derivation and the Rust
# one name the same directory.
encode_repo_path() {
    p="$1"; out=""
    while [ -n "$p" ]; do
        c=${p%"${p#?}"}; p=${p#?}
        case "$c" in
            [A-Za-z0-9-]) out="$out$c" ;;
            *) out="$out$(printf '_%02x' "'$c")" ;;
        esac
    done
    printf '%s' "$out"
}
unit_release=
unit_debug=
relocated_release=
relocated_debug=
shared_debug=
if [ -n "$repo_root" ]; then
    if [ -n "$unit" ]; then
        unit_release="$repo_root/.rigger/tmp/cargo-target-$unit/release/rigger"
        unit_debug="$repo_root/.rigger/tmp/cargo-target-$unit/debug/rigger"
        case "${XDG_CACHE_HOME:-}" in
            /*) cache_home=$XDG_CACHE_HOME ;;
            *) cache_home="$HOME/.cache" ;;
        esac
        cache_root="$cache_home/rigger/$(encode_repo_path "$repo_root")"
        relocated_release="$cache_root/cargo-target-$unit/release/rigger"
        relocated_debug="$cache_root/cargo-target-$unit/debug/rigger"
    fi
    shared_debug="$repo_root/.rigger/tmp/cargo-target/debug/rigger"
fi
rigger_bin=
# One tier is one target dir: take the more recently modified of its builds that exist. A later
# tier is consulted only when every earlier one holds none.
newest_of_tier() {
    for candidate in "$@"; do
        if [ -n "$candidate" ] && [ -x "$candidate" ]; then
            if [ -z "$rigger_bin" ] || [ "$candidate" -nt "$rigger_bin" ]; then
                rigger_bin="$candidate"
            fi
        fi
    done
}
newest_of_tier "${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/release/rigger}" "${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/debug/rigger}"
[ -n "$rigger_bin" ] || newest_of_tier "./target/release/rigger" "./target/debug/rigger"
[ -n "$rigger_bin" ] || newest_of_tier "$relocated_release" "$relocated_debug"
[ -n "$rigger_bin" ] || newest_of_tier "$unit_release" "$unit_debug"
[ -n "$rigger_bin" ] || newest_of_tier "$shared_debug"
if [ -z "$rigger_bin" ] && command -v rigger >/dev/null 2>&1; then
    rigger_bin=$(command -v rigger)
fi
if [ -n "$rigger_bin" ]; then
    # Ask the binary whether it can check BEFORE it is ever given `docs`: `rigger help` prints
    # the usage text and writes nothing on any build, and every build that has the check lists
    # `rigger docs --check` there. A build that predates the check would ignore the flag and
    # render into the working tree, so a binary whose help lacks that line, or fails, has not
    # shown it can check: it never runs `docs` at all and the commit is refused. Only the
    # listed line counts, so neither exit status is read.
    help_out=$("$rigger_bin" help 2>&1) || true
    case "$help_out" in
        *"rigger docs --check"*) ;;
        *)
            rigger_prov=$("$rigger_bin" version 2>/dev/null) || true
            echo "rigger: pre-commit: refusing to commit - $rigger_bin ($rigger_prov) has not shown it can check the docs: its help lists no rigger docs --check, so it is too old to check or does not run" 1>&2
            echo 'rigger: pre-commit: it was never given docs, so nothing was staged or written. Rebuild rigger from this tree or reinstall it, then commit again' 1>&2
            exit 1
            ;;
    esac
    check_status=0
    check_out=$("$rigger_bin" docs --check 2>/dev/null) || check_status=$?
    drift_seen=
    drifted=
    unstaged=
    # One line per output on disk, `fresh <path>` or `drifted <path>`. Read in this shell
    # (a here-document, not a pipe) so the lists below survive the loop.
    while IFS= read -r line; do
        case "$line" in
            'fresh '*) verdict=fresh; doc=${line#fresh } ;;
            'drifted '*) verdict=drifted; doc=${line#drifted }; drift_seen=1 ;;
            *) continue ;;
        esac
        # Only the outputs this repo TRACKS count; an operator project tracks none of them.
        if ! git ls-files --error-unmatch -- "$doc" >/dev/null 2>&1; then
            continue
        fi
        if [ "$verdict" = drifted ]; then
            drifted="${drifted:+$drifted }$doc"
        fi
        # The commit carries the index, so a working-tree file the check saw must equal it.
        if ! git diff --quiet -- "$doc" 2>/dev/null; then
            unstaged="${unstaged:+$unstaged }$doc"
        fi
    done <<RIGGER_DOCS_CHECK
$check_out
RIGGER_DOCS_CHECK
    if [ "$check_status" -ne 0 ] && [ -z "$drift_seen" ]; then
        echo 'rigger: pre-commit: rigger docs --check failed; committing without a docs check (rigger validate is the backstop)' 1>&2
    else
        if [ -n "$drifted" ]; then
            rigger_prov=$("$rigger_bin" version 2>/dev/null)
            echo "rigger: pre-commit: refusing to commit - these tracked docs differ from a fresh render: $drifted" 1>&2
            echo "rigger: pre-commit: checking binary: $rigger_bin ($rigger_prov)" 1>&2
            echo 'rigger: pre-commit: nothing was staged or written. Fix by either re-rendering with the tree-built binary (rigger docs, then git add the result), or reinstalling rigger so PATH points at a binary built from this tree' 1>&2
        fi
        if [ -n "$unstaged" ]; then
            echo "rigger: pre-commit: refusing to commit - these tracked docs have unstaged changes the check saw but the commit would not carry: $unstaged" 1>&2
            echo 'rigger: pre-commit: stage them (git add <path>) or restore them (git checkout <path>), then commit again' 1>&2
        fi
        if [ -n "$drifted" ] || [ -n "$unstaged" ]; then
            exit 1
        fi
    fi
else
    echo 'rigger: pre-commit: no rigger binary found (checked the tree build output and PATH); skipping the docs check (rigger validate is the backstop)' 1>&2
fi
# A passing check, a project that tracks none of the outputs, no `rigger` at all, or a check
# that failed without reporting drift falls through to here and never blocks a commit. Every
# refusal already `exit 1`'d above and never reaches this line.
true
__END__
"#;
    TEMPLATE
        .replace("__BEGIN__", PRECOMMIT_BEGIN)
        .replace("__END__", PRECOMMIT_END)
}

/// Find the byte offset of the first occurrence of `needle` in `haystack`, or `None`. Lets the
/// byte-level composer locate the ASCII sentinels (and the shebang's newline) inside a
/// pre-commit hook that may not be valid UTF-8, so it can refresh/chain at the byte level
/// without ever clobbering the existing hook.
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Where rigger's managed block lies in the pre-commit hook `hook`: from its opening sentinel
/// through its closing one and the newline after it, or `None` when no well-formed
/// (begin-before-end) block is there. The one reader of the block, for the composer that
/// refreshes it and the removal that takes it back.
fn precommit_block_range(hook: &[u8]) -> Option<std::ops::Range<usize>> {
    let start = find_bytes(hook, PRECOMMIT_BEGIN.as_bytes())?;
    let end_start = find_bytes(hook, PRECOMMIT_END.as_bytes())?;
    if start >= end_start {
        return None;
    }
    let end = end_start + PRECOMMIT_END.len();
    Some(start..end + usize::from(hook[end..].starts_with(b"\n")))
}

/// What stays of the pre-commit hook `hook` without rigger's managed block, every byte outside
/// it as it was, or `None` when it holds none ([`precommit_block_range`]).
fn without_precommit_block(hook: &[u8]) -> Option<Vec<u8>> {
    let block = precommit_block_range(hook)?;
    Some([&hook[..block.start], &hook[block.end..]].concat())
}

/// Byte-level core of the pre-commit composer (`compose_precommit` is a thin, test-only UTF-8
/// wrapper over it). Composing on BYTES (not `str`) is what keeps the
/// non-clobbering guarantee for a pre-existing pre-commit hook that is NOT valid UTF-8 (a
/// compiled/binary hook, or one carrying non-UTF-8 bytes): its bytes are preserved verbatim and
/// rigger's block is chained onto them, never replaced by a fresh script
/// (d24-2-nonutf8-byte-compose-no-clobber). Given the CURRENT hook bytes (or `None` when absent):
///
/// - ABSENT -> a fresh `#!/bin/sh` script carrying rigger's managed block.
/// - EXISTING WITH the sentinel-marked block -> the sentinel-bounded region is REPLACED in place
///   with the current block, every byte outside the sentinels preserved. This makes composing
///   IDEMPOTENT (re-composing an installed hook is a fixed point) and refreshes a stale block
///   from an older build without duplicating it.
/// - EXISTING WITHOUT the block -> rigger's block is inserted right AFTER the shebang line (or
///   at the very top when there is no shebang), i.e. BEFORE the existing hook body, so it runs
///   first. rigger's block ends in a bare `true` (never `exit`), so the existing hook still runs
///   after it and BOTH run - even when the existing hook ends in a terminal `exit 0` (the modal
///   hand-written/sample shape). Appending AFTER such a hook would silently shadow rigger's
///   block and skip the docs regeneration (d24-11 / d24-2-prepend-fixes-terminal-shadow).
fn compose_precommit_bytes(existing: Option<&[u8]>) -> Vec<u8> {
    let block = precommit_block();
    let block = block.as_bytes();
    let Some(existing) = existing else {
        let mut out = b"#!/bin/sh\n".to_vec();
        out.extend_from_slice(block);
        return out;
    };
    // Refresh the managed region in place when a block is already present, preserving every byte
    // on both sides of it. The region takes in the newline after the closing sentinel and
    // `block` ends with one, so no blank line creeps in on a refresh.
    if let Some(old) = precommit_block_range(existing) {
        return [&existing[..old.start], block, &existing[old.end..]].concat();
    }
    // No block yet: chain by inserting rigger's block right after the shebang line, so a
    // terminal existing hook cannot shadow it.
    let insert_at = if existing.starts_with(b"#!") {
        match find_bytes(existing, b"\n") {
            Some(nl) => nl + 1,
            // A shebang with no trailing newline (degenerate single line): the whole file is the
            // shebang, so append the block after a newline - there is no body to shadow it.
            None => {
                let mut out = existing.to_vec();
                out.push(b'\n');
                out.extend_from_slice(block);
                return out;
            }
        }
    } else {
        // No shebang: prepend the block at the very top, preserving the existing content after.
        0
    };
    let mut out = Vec::with_capacity(existing.len() + block.len());
    out.extend_from_slice(&existing[..insert_at]);
    out.extend_from_slice(block);
    out.extend_from_slice(&existing[insert_at..]);
    out
}

/// Compose the `pre-commit` hook to install, given the CURRENT hook content (or `None` when
/// absent). PURE and filesystem-free (mirroring [`hooks::install_session_start`]) so the
/// idempotency and non-clobbering-chaining behavior is unit-testable without a real `.git`. A
/// thin UTF-8 wrapper over [`compose_precommit_bytes`], which holds the single composing
/// authority (production, including the non-UTF-8 install path, goes straight through the
/// byte core). Test-only: it exists so the idempotency / non-clobbering / prepend-chaining
/// behavior reads cleanly as `str` in the unit tests.
#[cfg(test)]
fn compose_precommit(existing: Option<&str>) -> String {
    let bytes = compose_precommit_bytes(existing.map(str::as_bytes));
    // UTF-8 in (a `str` existing hook plus the `str` block) yields UTF-8 out: every split point
    // is an ASCII sentinel/newline offset (a char boundary) or a slice endpoint, so this holds.
    String::from_utf8(bytes).expect("composing UTF-8 hook parts yields UTF-8")
}

/// Build the [`rigger::docs::DocsContext`] from the code definitions the runtime uses,
/// so no discipline fact is hand-copied into the rendered document: each field is read
/// from the same const / enum / registry the binary runs on, and changing that source
/// changes the render. This is the composition-root wiring for the render pipeline (spec
/// 20, unit 1) - the pure render lives in `rigger::docs`, and this function is where the
/// concrete facts are injected. A project overlay (unit 3) overrides fields on the
/// returned context BEFORE rendering, so repo specifics and the shared discipline share
/// this one pipeline; `global_constraints`, which only an overlay supplies, starts empty.
fn docs_context() -> rigger::docs::DocsContext {
    use rigger::spec::ShapeRule;
    let fact = |signal: watch::Signal| rigger::docs::WatchSignalFact {
        name: signal.name().to_string(),
        response: signal.response().to_string(),
    };
    rigger::docs::DocsContext {
        base_ref: DEFAULT_BASE_REF.to_string(),
        dash_port: dash::DEFAULT_PORT,
        max_retries: rigger::safety::MAX_RETRIES,
        verdict_approve: conductor::VERDICT_APPROVE.to_string(),
        // Enumerate the lint rules explicitly so the render reads their real `name()` and
        // a removed variant breaks THIS build, not the rendered document at runtime.
        spec_shape_rules: [ShapeRule::MultiBehavior, ShapeRule::SubBulletAsUnit]
            .iter()
            .map(|r| r.name().to_string())
            .collect(),
        spec_shape_recommendation: spec::SHAPE_RECOMMENDATION.to_string(),
        subcommands: SUBCOMMANDS.iter().map(|c| c.to_string()).collect(),
        specs_location: DEFAULT_SPECS_LOCATION.to_string(),
        // Spec 69, criterion 1: the five `rigger watch` signals, in Design order, read from
        // the SAME `watch::Signal::name()`/`response()` `rigger watch` itself prints on an
        // anomaly line - so `rigger-watch-a-run`'s render can never silently drift from the
        // command's real signal set.
        watch_signals: [
            watch::Signal::Escalated,
            watch::Signal::DeadDriver,
            watch::Signal::DashNotServing,
            watch::Signal::RejectRecurrence,
            watch::Signal::FrontierStall,
        ]
        .map(fact),
        obligation_signal: fact(watch::Signal::ObligationOverdue),
        question_signal: fact(watch::Signal::QuestionOpen),
        watch_poll_interval_secs: watch::DEFAULT_INTERVAL_SECS,
        reject_recurrence_diagnose_threshold: blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD,
        asks_between_decisions: rigger::review::ASKS_BETWEEN_DECISIONS,
        // Spec 92, criterion 4 (IN EVERY SESSION'S HAND): the discipline docs' "Looking
        // things up" section states the graph-first rule for a human reader by
        // interpolating the SAME message `rigger grep-guard` (the installed hook's
        // command) denies with - never a hand-copy that could drift from what the hook
        // actually enforces.
        grep_guard_message: GREP_GUARD_MESSAGE.to_string(),
        push_start_command: rigger::claude_push::start_command(),
        // Spec 121, criterion 13: no shared project constraints, so the committed
        // `planning-a-spec` names none; a project's own list arrives through its
        // [`DocsOverlay`] at install.
        global_constraints: Vec::new(),
    }
}

/// Every rendered docs output, in memory: each [registry skill](rigger::docs::skill_registry)
/// at [`skill_source_rel`]`(entry.name)`, then each [`HANDBOOK_PAGES`] entry at its own rel
/// path, paired with its fresh render from [`docs_context`]. Paths are relative to the
/// project root, in registry order followed by [`HANDBOOK_PAGES`] order - a stable order.
/// The ONE list of outputs: [`write_docs`] writes it and `docs_freshness` checks it, so the
/// write and the check can never disagree on what "the docs" are (spec 68, criterion 1;
/// spec 66, criterion 2: generalizes over the whole registry AND the whole handbook-page
/// list - adding an entry to either needs no edit here).
fn rendered_docs() -> Vec<(String, String)> {
    let ctx = docs_context();
    let mut outputs: Vec<(String, String)> = rigger::docs::skill_registry()
        .into_iter()
        .map(|entry| (skill_source_rel(entry.name), entry.render(&ctx)))
        .collect();
    for (rel, body) in HANDBOOK_PAGES {
        outputs.push((rel.to_string(), body.render(&ctx)));
    }
    outputs
}

/// Write every [`rendered_docs`] output under `root`, creating parent directories so a
/// fresh checkout renders every file. Returns the paths written, in [`rendered_docs`]
/// order. Rooted at `root` so it is testable against a temp dir without touching the
/// process cwd.
fn write_docs(root: &Path) -> Result<Vec<std::path::PathBuf>, Box<dyn std::error::Error>> {
    let mut written = Vec::new();
    for (rel, contents) in rendered_docs() {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, contents)?;
        written.push(path);
    }
    Ok(written)
}

/// The line `rigger prime <spec>` ends with, naming `rigger validate <spec>`, the spec lint, as a
/// next step (spec 66, criterion 5). `rigger run <spec>` prints the lint's advisories itself.
fn spec_lint_next_step(spec_path: &str) -> String {
    format!(
        "next: `rigger validate {spec_path}` checks the spec's shape (multi-behavior \
         criteria, missing ownership, draft-smell phrasing, em dashes) before you spend a \
         run on it"
    )
}

/// Build the grounder named by `defaults.grounder` (§3.2, §5.4, R4). The structural
/// `symbols` grounder is the DEFAULT: an UNSET / empty `defaults.grounder` AND the explicit
/// name `symbols` resolve to it. `grep` and `nop` resolve via `grounder::grounder_for` and
/// are reachable ONLY when named explicitly.
///
/// Grep runs ONLY when the user writes `grounder: grep`.
///
/// This is c2's mechanical default-resolution after turbovec's retirement; c1 is the
/// authority that PROVES the accepted-name contract (the exact `symbols`/`grep`/`nop` set
/// and the loud migration error for the retired `turbovec` / `hybrid` names).
fn select_grounder(
    heads: SiteOpens<Site>,
    name: &str,
) -> Result<Box<dyn Grounder>, Box<dyn std::error::Error>> {
    // `symbols` (and the UNSET / empty default) resolve to the real structural grounder, which
    // reads the code store's view of the head, opened on every read through `heads`.
    // Every grounder reads the worktree of the site `heads` opens through, named as every other
    // read names it.
    let worktree = heads.site().tree()?;
    let worktree = worktree.to_string_lossy();
    if rigger::grounder::is_default_grounder(name) {
        return Ok(Box::new(
            rigger::grounder::symbols::grounder::Symbols::over(&worktree, Box::new(heads)),
        ));
    }
    Ok(rigger::grounder::grounder_for(name, &worktree)?)
}

/// The grounder the project governing the cwd in its own worktree ([`project_in_tree`]) configures:
/// its workflow's `defaults.grounder` ([`select_grounder`]), so from below a project set up in a
/// directory of an outer one it is the inner project's, as `rigger validate` finds it. It grounds
/// the caller's worktree, opening its heads through the cwd's site as `opens` does
/// ([`SiteOpens::new`] for a grounder built and opened in one step, [`SiteOpens::held`] for one
/// held to a later first open); a tree with no workflow yet grounds with the default, so an agent
/// can ground before a workflow is authored.
fn configured_grounder(
    opens: fn(Site) -> SiteOpens<Site>,
) -> Result<Box<dyn Grounder>, Box<dyn std::error::Error>> {
    let site = Site::here();
    let name = config_store::load(&project_in_tree(&site)?.to_string_lossy())
        .map(|cfg| cfg.workflow.defaults.grounder)
        .unwrap_or_default();
    select_grounder(opens(site), &name)
}

/// The git top-level directory *containing `root`*, resolved with `git -C <root>` so the
/// answer is anchored at `root` rather than the process cwd - empty when discovery finds no
/// repository enclosing `root`, an error when git refuses inside one. Running git anchored at an explicit directory is what lets the couriers
/// derive a store's identity from the RESOLVED store root (which git reports as the repo
/// root) instead of the cwd (which, inside a git-linked worktree, git reports as the
/// worktree path) - see [`project_identity_at`].
fn git_repo_at(root: &Path) -> Result<String, String> {
    Site::of(root).toplevel()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::assert_teardown_reaps_what_is_rooted_inside;
    use crate::test_support::git_init_quiet;
    use crate::test_support::git_ok;
    use crate::test_support::run_git;
    use crate::test_support::write_file;
    use crate::test_support::CwdGuard;
    use crate::test_support::RecordsRead;
    use rigger::spawn::SpawnEvent;

    /// A store kept by a watch's loop over stand-ins that each answer `calls` calls and fail every later
    /// one, with what it opened so far.
    fn kept_over_stand_ins(calls: usize) -> (KeptStore, std::sync::Arc<std::sync::Mutex<usize>>) {
        let opened = std::sync::Arc::new(std::sync::Mutex::new(0));
        let count = opened.clone();
        let kept = KeptStore {
            open: Box::new(move |_, _| {
                *count.lock().unwrap() += 1;
                let store = Store::open(":memory:")?;
                let store = crate::test_support::ReadCountingStore::owning(store);
                Ok(Box::new(store.capped(calls)))
            }),
            kept: None,
        };
        (kept, opened)
    }

    /// THE BELL KEEPS ONE CONNECTION: its looks at a server's record open it once, the look after one that
    /// failed opens it once more, and one at another record opens that; a local file is opened for each.
    #[test]
    fn the_bell_opens_a_servers_record_once_and_again_only_after_a_failed_look() {
        let dir = tempfile::tempdir().unwrap();
        let loc = StoreLocation::at(dir.path().join(RIGGER_DIR));
        let server = |host: &str| StoreSelection::Server(format!("kurrentdb://{host}:2113"));
        let (kept, opened) = kept_over_stand_ins(3);
        let mut bell = Bell::default();
        bell.store = kept;
        // (the record looked at, whether the look succeeds, what is opened by then)
        for (look, (record, succeeds, opens)) in [
            (server("a"), true, 1),
            (server("a"), true, 1),
            (server("a"), true, 1),
            (server("a"), false, 1),
            (server("a"), true, 2),
            (server("a"), true, 2),
            (server("b"), true, 3),
            (server("b"), true, 3),
            (StoreSelection::Sqlite, true, 4),
            (StoreSelection::Sqlite, true, 5),
        ]
        .into_iter()
        .enumerate()
        {
            let looked = bell.look_at(&loc, &record).map_err(|e| e.to_string());
            assert_eq!(looked.is_ok(), succeeds, "look {look}: {looked:?}");
            assert_eq!(*opened.lock().unwrap(), opens, "look {look}");
        }
    }

    /// A watch's polls of a server's record, each with its look for landings, open it once.
    #[test]
    fn a_watchs_polls_open_a_servers_record_once() {
        let dir = tempfile::tempdir().unwrap();
        let loc = StoreLocation::at(dir.path().join(RIGGER_DIR));
        let server = StoreSelection::Server("kurrentdb://a:2113".to_string());
        let (mut kept, opened) = kept_over_stand_ins(usize::MAX);
        for _ in 0..3 {
            watch_poll(&mut kept, &loc, &server, |_| watch::CiProbe::NoRunTip).unwrap();
            let landings = Landings::default();
            landings.record_found(&mut kept, &loc, &server).unwrap();
        }
        assert_eq!(*opened.lock().unwrap(), 1);
    }

    /// A reader's graph composed over a head it is handed reads that head and opens no other: the
    /// worktree it compares with holds no code, so a graph from a second open holds none.
    #[test]
    fn a_read_graph_composes_over_the_head_it_is_handed() {
        let records = Projector::open(":memory:", "test").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let site = Site::of(dir.path());
        let read = ReadGraph::new(&records, &site).unwrap();
        let tree =
            crate::test_support::planted_file("src/a.rs", &[("alpha", "function")], &[], &[]);
        let head = crate::test_support::matching_head(crate::test_support::facts_view(vec![tree]));
        let graph = read.open_on(&head, Default::default()).unwrap();
        let sub = graph.subgraph(&["src/a.rs".to_string()], 1).unwrap();
        let ids: Vec<&str> = sub.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            ["src/a.rs", "src/a.rs::alpha"],
            "the handed head's tree"
        );
    }

    /// A reader holds no discovery between two opens, and a reader held from its build to a later
    /// first open (the MCP session's, a run's, either's grounder) none from its build to that
    /// open: an open after the directory it stands in became a repository reads that
    /// repository's head.
    #[test]
    fn a_reader_asks_where_its_repository_lies_anew_for_each_open() {
        let records = Projector::open(":memory:", "test").unwrap();
        // (when the directory becomes a repository, whether the reader is held, the directory)
        let moments = [
            ("before the first open", true, tempfile::tempdir().unwrap()),
            ("between two opens", true, tempfile::tempdir().unwrap()),
            ("between two opens", false, tempfile::tempdir().unwrap()),
        ];
        let sites = moments.each_ref().map(|(_, _, dir)| Site::of(dir.path()));
        let reads: Vec<_> = (sites.iter().zip(&moments))
            .map(|(site, (_, held, _))| match held {
                true => ReadGraph::held(&records, site).unwrap(),
                false => ReadGraph::new(&records, site).unwrap(),
            })
            .collect();
        // (reader, when its directory becomes a repository, the directory, its next open's commit)
        type NextOpen<'a> = Box<dyn Fn() -> Option<String> + 'a>;
        let mut readers: Vec<(&str, &str, &Path, NextOpen<'_>)> = Vec::new();
        for ((moment, _, dir), read) in moments.iter().zip(&reads) {
            readers.push((
                "the graph reader",
                moment,
                dir.path(),
                Box::new(move || read.head().unwrap().view.stamp().tip.commit.clone()),
            ));
        }
        for (moment, held, dir) in &moments {
            readers.push(("a grounder's heads", moment, dir.path(), {
                use rigger_domain::code_view::OpenCodeView;
                // Its site has named the worktree, as `select_grounder` names it first.
                let site = Site::of(dir.path());
                let worktree = site.tree().unwrap();
                let heads = match held {
                    true => SiteOpens::held(site),
                    false => SiteOpens::new(site),
                };
                Box::new(move || {
                    let head = heads.head(&worktree).unwrap();
                    head.view.stamp().tip.commit.clone()
                })
            }));
        }
        for (reader, moment, _, next_open) in &readers {
            if *moment == "between two opens" {
                assert_eq!(
                    next_open(),
                    None,
                    "{reader}: a directory's head names no commit"
                );
            }
        }
        for (_, _, dir) in &moments {
            git_init_quiet(dir.path());
            crate::test_support::git_ok_with_identity(
                dir.path(),
                &["commit", "-q", "--allow-empty", "-m", "i"],
            );
        }
        for (reader, moment, dir, next_open) in &readers {
            let sha = crate::test_support::git_out(dir, &["rev-parse", "HEAD"]);
            assert_eq!(
                next_open(),
                Some(sha),
                "{reader}, the directory becoming a repository {moment}: the open after reads it"
            );
        }
    }

    /// Fold one decision into the `graph.db` at `graph_db` for project `p`, current under today's
    /// fold rule.
    fn fold_one_decision(graph_db: &str) {
        let mut decision = Event::new(
            contextgraph::TYPE_DECISION_MADE,
            br#"{"id":"d","summary":"s","governs":[],"supersedes":""}"#.to_vec(),
        );
        decision.position = 1;
        let graph = Projector::open(graph_db, "p").unwrap();
        assert_eq!(
            contextgraph::Fold::of_batch(
                || contextgraph::wired(Some(&graph)),
                std::slice::from_ref(&decision)
            ),
            contextgraph::Fold::Folded
        );
    }

    /// Spec 101: the note a read-only surface prints names `rigger setup` exactly when `graph.db`
    /// owes its rebuild - never for a current file, and never by creating an absent one.
    #[test]
    fn the_rebuild_owed_note_speaks_only_for_a_graph_db_that_owes_it_and_creates_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let graph_db = path.to_str().unwrap();
        assert_eq!(graph_rebuild_owed_note(graph_db, "p"), None);
        assert!(!path.exists(), "an absent graph.db is never created");

        fold_one_decision(graph_db);
        assert_eq!(
            graph_rebuild_owed_note(graph_db, "p"),
            None,
            "a current file owes nothing"
        );

        crate::test_support::stamp_user_version(&path, 0);
        assert_eq!(
            graph_rebuild_owed_note(graph_db, "p"),
            Some(crate::test_support::rebuild_owed_note())
        );
    }

    /// GIVEN no `graph.db`, a current one and one that owes its rebuild, WHEN a read opens it to
    /// answer from, through an opener that counts, THEN each read opens the file exactly once and
    /// takes the owed note, only for the file that owes it, from that one open.
    #[test]
    fn a_read_opens_graph_db_once_and_takes_its_owed_note_from_that_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph.db");
        let graph_db = path.to_str().unwrap();
        let read = || {
            let opens = std::cell::Cell::new(0);
            let (_, note) = graph_to_read(graph_db, "p", |db, project| {
                opens.set(opens.get() + 1);
                Projector::open(db, project)
            })
            .unwrap();
            (opens.get(), note)
        };
        assert_eq!(read(), (1, None), "a file the open creates");
        fold_one_decision(graph_db);
        assert_eq!(read(), (1, None), "a current file");
        crate::test_support::stamp_user_version(&path, 0);
        assert_eq!(
            read(),
            (1, Some(crate::test_support::rebuild_owed_note())),
            "a file that owes its rebuild"
        );
    }

    /// Spec 124, CATCH-UP LINES: the note `rigger validate` prints says how many events
    /// `graph.db` passed over, by cause, read from the `passed_over` rows the file holds - a note
    /// of its own beside the rebuild note when the file also owes its rebuild, which says nothing
    /// of them - and never from a file without the table, which reads as none.
    #[test]
    fn the_passed_over_note_counts_by_cause_the_rows_graph_db_holds() {
        let (_dir, graph_db) = crate::test_support::temp_graph_db();
        let log = [crate::test_support::poisoned_decision_at(1)];
        assert_eq!(
            crate::test_support::rebuild_answer(&graph_db, true, &mut |after, sink| {
                contextgraph::sqlite::stream_past(&log, after, 10, sink)
            }),
            crate::test_support::clean_rebuild()
        );
        let passed_over = crate::test_support::passed_over_note(1);
        assert_eq!(
            (
                graph_rebuild_owed_note(&graph_db, "test"),
                graph_passed_over_note(&graph_db, "test")
            ),
            (None, Some(passed_over.clone()))
        );

        let path = Path::new(&graph_db);
        crate::test_support::stamp_user_version(path, 0);
        assert_eq!(
            (
                graph_rebuild_owed_note(&graph_db, "test"),
                graph_passed_over_note(&graph_db, "test")
            ),
            (
                Some(crate::test_support::rebuild_owed_note()),
                Some(passed_over)
            ),
            "a file that owes its rebuild still says what it passed over, in a note of its own"
        );
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch("DROP TABLE passed_over")
            .unwrap();
        assert_eq!(
            graph_passed_over_note(&graph_db, "test"),
            None,
            "a file without the table passed nothing over"
        );
    }

    /// A minimal spawn request: the deterministic id derived from `unit` + `role` + `attempt`
    /// (so it cannot drift from the labels), every optional field empty.
    fn test_request(
        unit: &str,
        stage: &str,
        role: &str,
        attempt: u32,
        prompt: &str,
    ) -> spawn::SpawnRequest {
        spawn::SpawnRequest {
            id: spawn::spawn_id(unit, role, attempt),
            unit: unit.to_string(),
            stage: stage.to_string(),
            prompt: prompt.to_string(),
            ..Default::default()
        }
    }

    /// The run history a `rigger result` for `u/implementer#0` is checked against.
    #[derive(Clone, Copy)]
    enum ResultHistory {
        /// No request and no result: the id is an orphan.
        Orphan,
        /// The request is parked and unanswered.
        Parked,
        /// The request ended on a real result at position 7.
        Ended,
        /// The request is answered only by a liveness fault at position 4.
        LivenessFaulted,
        /// No request, but a result at position 3: an orphan that already has a result.
        OrphanEnded,
    }

    /// What `rigger result u/implementer#0` (with or without `--supersede`) meets over `history`:
    /// the refusal it stops on ([`result_refusal`]), else the advisories it prints
    /// ([`result_advisories`]); each wanted fragment names one note, in order.
    fn assert_result_guard(
        history: ResultHistory,
        supersede: bool,
        want_refusal: Option<&str>,
        want_notes: &[&str],
    ) {
        let req = test_request("u", "impl", "implementer", 0, "do it");
        let at = |res: spawn::SpawnResult, position| {
            let mut e = res.to_event().unwrap();
            e.position = position;
            e
        };
        let events = match history {
            ResultHistory::Orphan => vec![],
            ResultHistory::Parked => vec![req.to_event().unwrap()],
            ResultHistory::Ended => vec![
                req.to_event().unwrap(),
                at(spawn::SpawnResult::ok(&req.id, "first"), 7),
            ],
            ResultHistory::LivenessFaulted => vec![
                req.to_event().unwrap(),
                at(
                    spawn::SpawnResult::liveness_fault(&req.id, "hung", "infra"),
                    4,
                ),
            ],
            ResultHistory::OrphanEnded => vec![at(spawn::SpawnResult::ok(&req.id, "prev"), 3)],
        };
        let refusal = result_refusal(&events, &req.id, supersede).unwrap();
        assert_eq!(refusal.as_deref(), want_refusal, "the refusal");
        if refusal.is_some() {
            return;
        }
        let notes = result_advisories(&events, &req.id);
        assert_eq!(notes.len(), want_notes.len(), "the advisories: {notes:?}");
        for (note, want) in notes.iter().zip(want_notes) {
            assert!(note.contains(want), "{note:?} names {want:?}");
        }
    }

    rigger::test_cases! {
        /// No request is recorded for the id, so it records with exactly the orphan note.
        result_advisories_flags_an_orphan_id_with_no_spawn_request: assert_result_guard(
            ResultHistory::Orphan, false, None, &["no spawn request is recorded for \"u/implementer#0\""],
        );
        /// The normal path: a parked, unanswered spawn records with no note.
        result_advisories_is_silent_for_a_parked_unanswered_spawn: assert_result_guard(
            ResultHistory::Parked, false, None, &[],
        );
        /// Once a spawn ENDED on a real result, a plain record is refused, naming the standing
        /// result's position and the override, so a stale result never overwrites it.
        result_refuses_a_second_result_without_supersede: assert_result_guard(
            ResultHistory::Ended,
            false,
            Some("result: spawn u/implementer#0 already ended (result at position 7); pass --supersede to replace it"),
            &[],
        );
        /// `--supersede` records over the standing result, with the note naming its position.
        result_advisories_flags_a_supersede_with_the_prior_result_position: assert_result_guard(
            ResultHistory::Ended, true, None, &["already has a recorded result at position 7; this record supersedes it"],
        );
        /// A liveness fault is a diagnosis of a silent agent, never its end, so the real result
        /// replaces it with no override.
        a_real_result_still_replaces_a_recorded_liveness_fault: assert_result_guard(
            ResultHistory::LivenessFaulted, false, None, &["at position 4"],
        );
        /// A result recorded against an id the run never requested: both notes fire.
        result_advisories_flags_both_orphan_and_supersede: assert_result_guard(
            ResultHistory::OrphanEnded, true, None, &["no spawn request is recorded", "at position 3"],
        );
    }

    // --- Spec 66, criterion 5: DISCOVERABILITY - `rigger prime` names the spec lint ---

    /// [`spec_lint_next_step`] must name the exact command (`rigger validate <spec>`) against the
    /// exact spec path handed in, so an operator or agent can copy-paste it verbatim.
    #[test]
    fn spec_lint_next_step_names_rigger_validate_and_the_given_spec_path() {
        let line = spec_lint_next_step("specs/42-widgets.md");
        assert!(
            line.contains("rigger validate specs/42-widgets.md"),
            "must name the exact pre-launch lint command against the given spec path; got: \
             {line:?}"
        );
    }

    // --- Spec 66, criterion 4: ONE LINT AUTHORITY - the shared pure formatter ---

    /// [`spec_lint_warning_lines`] is the ONE formatter both the pre-launch `cmd_validate`
    /// and the in-run `load_criteria` call site build their warning lines from - it just
    /// maps `spec::spec_lint_advisories` (criterion 3's untouched classification) through
    /// the `"warning: spec {path}: {advisory}"` convention `cmd_validate` already used.
    /// Pinning this pure function directly (no process capture needed) proves the exact
    /// count and wording either call site would print for a given spec, independent of
    /// which one actually calls it - the CLI tests in tests/cli.rs pin THAT wiring. This is
    /// the runtime pin criterion 4's Done-when names ("a divergence cannot compile or
    /// cannot pass"): both call sites route through this SAME function, so a divergence
    /// would mean editing this function itself, and any change to what it returns is
    /// caught here and by the CLI tests that pin its output verbatim - never a second,
    /// parallel formatter either call site could drift against.
    #[test]
    fn spec_lint_warning_lines_formats_every_advisory_with_the_spec_path() {
        let text = "# W\n\n## Done when\n\n\
                     - [ ] the daemon starts on boot, and it writes a pidfile, and it \
                     rotates the log nightly\n";
        let lines = spec_lint_warning_lines("specs/x.md", text);
        assert_eq!(
            lines.len(),
            spec::spec_lint_advisories(text).len(),
            "must format exactly the advisories spec_lint_advisories returns, no more, no \
             fewer; got: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .all(|l| l.starts_with("warning: spec specs/x.md: ")),
            "every line must be prefixed with the spec path, matching cmd_validate's own \
             convention; got: {lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("multi-behavior")),
            "the multi-behavior advisory must be present verbatim; got: {lines:?}"
        );
    }

    /// A clean spec yields no warning lines at all - the formatter is advisory, never
    /// fabricates a finding.
    #[test]
    fn spec_lint_warning_lines_is_empty_on_a_clean_spec() {
        let text = "# W\n\n## Done when\n\n- [ ] the store passes the contract suite\n";
        assert!(spec_lint_warning_lines("specs/x.md", text).is_empty());
    }

    /// spec 24/70, crit 1: `compose_precommit` is the PURE, filesystem-free composer for the
    /// docs pre-commit hook. A FRESH install (no existing hook) yields a runnable `/bin/sh`
    /// script carrying rigger's sentinel-marked managed block: it checks the docs with `rigger
    /// docs --check`, which reports every rendered output and writes nothing - so the hook
    /// carries no list of outputs of its own and never runs a render - never stages anything
    /// at all (spec 70), acts ONLY on the outputs the repo already tracks (inert in an
    /// operator repo), guards `rigger` presence for graceful degrade, and ends with `true` on
    /// the no-drift path so a matching render can never block a commit.
    #[test]
    fn compose_precommit_fresh_install_carries_the_managed_block() {
        let hook = compose_precommit(None);
        assert!(
            hook.starts_with("#!/bin/sh\n"),
            "a fresh hook is a runnable sh script; got:\n{hook}"
        );
        assert!(
            hook.contains(PRECOMMIT_BEGIN) && hook.contains(PRECOMMIT_END),
            "carries the sentinel-marked managed block; got:\n{hook}"
        );
        assert!(hook.contains("rigger docs"), "checks the docs");
        assert!(
            hook.contains("command -v rigger"),
            "guards rigger presence (graceful degrade)"
        );
        let invocations: Vec<&str> = hook.split("\"$rigger_bin\" docs").skip(1).collect();
        assert!(
            !invocations.is_empty() && invocations.iter().all(|rest| rest.starts_with(" --check")),
            "every docs invocation is the writing-nothing check, never a render; got:\n{hook}"
        );
        assert!(
            !hook.contains(skill_source_rel("using-rigger").as_str())
                && !hook.contains(HANDBOOK_DISCIPLINE_REL),
            "the hook names no output path - the check's own report is its list; got:\n{hook}"
        );
        assert!(
            !hook.contains("add -A") && !hook.contains("add .") && !hook.contains("git add --"),
            "never stages anything - it may only ever REFUSE more, not stage more (spec 70)"
        );
        assert!(
            hook.contains("ls-files --error-unmatch"),
            "the check is gated on the docs already being TRACKED, so the hook stays inert in \
             an operator repo that does not carry them; got:\n{hook}"
        );
        assert!(
            hook.contains("\ntrue\n"),
            "the managed block ends with `true` so it never blocks a commit"
        );
    }

    /// spec 70, crit 1 (the hook REFUSES instead of REWRITING, pure/structural): the managed
    /// block must never silently launder a stale re-render into the commit by staging it. It
    /// takes the check's verdict on every tracked output and compares each one's working-tree
    /// file against the index (`git diff`, not `git add`), and hard-fails (`exit 1`) naming the
    /// drifted or unstaged files, the checking binary's path AND its build provenance (`rigger
    /// version`), and the remedies - so a stale binary on PATH can never silently overwrite
    /// correctly staged docs (the bug that cost three rejected attempts on one unit). A binary
    /// too old to check is found by asking its `help` for the usage line [`USAGE_TEXT`] pins,
    /// before it is ever given `docs`, and is refused by name, so it never renders. A matching
    /// render still ends in a bare `true` and never touches the index.
    #[test]
    fn precommit_block_refuses_on_drift_instead_of_staging() {
        let hook = compose_precommit(None);
        assert!(
            !hook.contains("git add --"),
            "the block must never invoke `git add` on the docs itself - it may only ever \
             REFUSE more, not stage more (a human-facing remedy may still name `git add` as \
             the operator's own next step); got:\n{hook}"
        );
        assert!(
            hook.contains("git diff"),
            "the block detects drift by comparing the fresh render against what is already \
             staged, not by unconditionally rewriting it; got:\n{hook}"
        );
        assert!(
            hook.contains("exit 1"),
            "a detected drift must hard-fail the commit, not warn-and-proceed; got:\n{hook}"
        );
        assert!(
            hook.contains("command -v rigger") && hook.contains("\"$rigger_bin\" version"),
            "the refusal names the rendering binary's path AND its build provenance; got:\n{hook}"
        );
        assert!(
            hook.to_lowercase().contains("reinstall")
                && (hook.contains("tree-built") || hook.contains("tree built")),
            "the refusal names the two remedies - re-render with the tree-built binary, or \
             reinstall; got:\n{hook}"
        );
        assert!(
            hook.contains("git diff --quiet --") && hook.contains("git add"),
            "a tracked output whose working-tree file differs from the index refuses and tells \
             the operator to stage it; got:\n{hook}"
        );
        let probe = hook
            .find("\"$rigger_bin\" help")
            .expect("the block asks the resolved binary for its help");
        let check = hook
            .find("\"$rigger_bin\" docs --check")
            .expect("the block runs the resolved binary's check");
        assert!(
            probe < check
                && hook.contains("*\"rigger docs --check\"*")
                && USAGE_TEXT.contains("rigger docs --check"),
            "the block asks `help` for the usage line `rigger docs --check` before it ever \
             runs `docs`; got:\n{hook}"
        );
        assert!(
            hook.contains("too old to check") && !hook.contains("'rendered '"),
            "a binary whose help lacks the check is refused as too old to check, and the block \
             never reads a render's output; got:\n{hook}"
        );
    }

    /// The managed block's tier calls: from the first `newest_of_tier` call to the PATH
    /// fallback, one line per tier.
    fn precommit_tiers(hook: &str) -> &str {
        let start = hook
            .find("\nnewest_of_tier \"")
            .expect("the block calls newest_of_tier once per tier")
            + 1;
        let end = start
            + hook[start..]
                .find("if [ -z \"$rigger_bin\" ] && command -v rigger")
                .expect("the PATH fallback follows the tiers");
        &hook[start..end]
    }

    /// spec 75, crit 1 (BINARY SELECTION, pure): the managed block must prefer a `rigger`
    /// built FROM THIS TREE over whatever happens to be first on PATH, so a worktree whose
    /// code legitimately changes a rendered fact renders with a binary that actually reflects
    /// it (rather than deadlocking against a stale PATH install). Proves, at the
    /// `compose_precommit_bytes` seam, that the block consults the candidate tiers in the
    /// spec's order - env target dir, local target, this worktree's own unit-derived scratch
    /// cargo-target, the shared build-cache target (debug only), PATH last - and that BOTH the
    /// render call and the provenance line invoke the RESOLVED binary, not a bare unqualified
    /// `rigger`. This criterion OWNS the candidate order and its rendering in the template (c2
    /// owns the end-to-end fixture-driven behavior, not this test).
    #[test]
    fn precommit_block_finds_the_relocated_unit_target_with_the_binary_s_own_path_encoding() {
        // Spec 89 moved a unit's build cache to `<cache home>/rigger/<encoded repo>/
        // cargo-target-<unit>`; the hook must look there FIRST among the unit-derived
        // candidates (before the pre-relocation `.rigger/tmp` paths), and its shell encoding
        // of the repo root must equal `liveness::marker_filename`'s byte for byte, or the two
        // sides name different directories and the chain silently falls back to PATH.
        let hook = compose_precommit(None);
        let candidates = precommit_tiers(&hook);
        let local_debug = candidates.find("./target/debug/rigger").unwrap();
        let relocated_release = candidates
            .find("$relocated_release")
            .expect("the relocated per-unit release candidate is tried");
        let relocated_debug = candidates
            .find("$relocated_debug")
            .expect("the relocated per-unit debug candidate is tried");
        let unit_release = candidates.find("$unit_release").unwrap();
        assert!(
            local_debug < relocated_release
                && relocated_release < relocated_debug
                && relocated_debug < unit_release,
            "relocated candidates sit after the local target and before the pre-relocation \
             unit paths; got:\n{candidates}"
        );
        // Where the relocated root lies under each XDG_CACHE_HOME value is pinned by running
        // the block (`relocated_build_under`).

        let fn_start = hook.find("encode_repo_path() {").unwrap();
        let fn_end = fn_start + hook[fn_start..].find("\n}\n").unwrap() + "\n}\n".len();
        let shell_fn = &hook[fn_start..fn_end];
        for path in [
            "/home/byran/Documents/Development/rigger",
            "/srv/build farm/proj.x_y-1",
            "/tmp/a~b@c",
        ] {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("{shell_fn}\nencode_repo_path \"$1\"",))
                .arg("sh")
                .arg(path)
                .output()
                .expect("sh runs the hook's encoder");
            let encoded = String::from_utf8(out.stdout).unwrap();
            assert_eq!(
                encoded,
                rigger::liveness::marker_filename(path).unwrap(),
                "shell and Rust encodings must agree for {path}"
            );
        }
    }

    #[test]
    fn precommit_block_resolves_a_tree_built_binary_before_path() {
        let hook = compose_precommit(None);

        // The candidate order is the order of the tier calls, one line per tier (shell
        // variables like `$unit_release` are computed once, above them, for POSIX correctness -
        // their VALUES, not their computation site, are what matters). A tier is one target
        // dir, its release and debug builds handed to `newest_of_tier` together so the more
        // recently modified one is taken, and every tier after the first runs only while no
        // earlier tier has resolved a binary, so a lower tier never wins on recency.
        let tiers: Vec<&str> = precommit_tiers(&hook)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(
            tiers,
            [
                "newest_of_tier \"${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/release/rigger}\" \
                 \"${CARGO_TARGET_DIR:+$CARGO_TARGET_DIR/debug/rigger}\"",
                "[ -n \"$rigger_bin\" ] || newest_of_tier \"./target/release/rigger\" \
                 \"./target/debug/rigger\"",
                "[ -n \"$rigger_bin\" ] || newest_of_tier \"$relocated_release\" \
                 \"$relocated_debug\"",
                "[ -n \"$rigger_bin\" ] || newest_of_tier \"$unit_release\" \"$unit_debug\"",
                "[ -n \"$rigger_bin\" ] || newest_of_tier \"$shared_debug\"",
            ],
            "the tiers must be consulted in the spec's order (env dir, local target, relocated \
             unit target, unit-derived cargo-target, shared build-cache debug), each a later \
             tier only while no binary is resolved; got:\n{hook}"
        );
        assert!(
            hook.contains("[ \"$candidate\" -nt \"$rigger_bin\" ]"),
            "within a tier the more recently modified build is taken; got:\n{hook}"
        );
        // PATH is consulted only as the fallback, after every tier.
        let tiers_end = hook.find("if [ -z \"$rigger_bin\" ] && command -v rigger");
        assert!(
            tiers_end.is_some_and(|end| hook[..end].ends_with(precommit_tiers(&hook))),
            "PATH is tried only after every tier, and only when none resolved a binary; \
             got:\n{hook}"
        );

        // The unit-derived candidates ($unit_release/$unit_debug) are POINTED at paths keyed
        // by the worktree directory name `rigger-wt-<unit>`, and the shared build-cache
        // candidate ($shared_debug) is a DISTINCT debug-only path with no `-$unit` segment.
        assert!(
            hook.contains("rigger-wt-*")
                && hook.contains("cargo-target-$unit/release/rigger")
                && hook.contains("cargo-target-$unit/debug/rigger"),
            "the unit-derived candidates are keyed off the worktree directory name \
             `rigger-wt-<unit>`; got:\n{hook}"
        );
        assert!(
            hook.contains("/.rigger/tmp/cargo-target/debug/rigger")
                && !hook.contains("/.rigger/tmp/cargo-target/release/rigger"),
            "the shared build-cache candidate is DEBUG ONLY (unit gates build the debug profile \
             only); got:\n{hook}"
        );

        // Both the docs check and the provenance line invoke the RESOLVED binary, never a
        // bare unqualified `rigger` (spec 75 done-when 1: "invokes the resolved binary for
        // both the render and the provenance line").
        assert!(
            hook.contains("\"$rigger_bin\" docs --check"),
            "the docs check must invoke the resolved candidate binary; got:\n{hook}"
        );
        assert!(
            hook.contains("\"$rigger_bin\" version"),
            "the provenance line must invoke the resolved candidate binary; got:\n{hook}"
        );
        assert!(
            !hook.contains("if rigger docs"),
            "the old bare-unqualified render invocation must be gone; got:\n{hook}"
        );
        assert!(
            !hook.contains("$(rigger version"),
            "the old bare-unqualified provenance invocation must be gone; got:\n{hook}"
        );

        // The top-level availability gate covers EVERY candidate (including PATH), not PATH
        // alone. The check is only as current as the binary that runs it, which is why the
        // tree-built candidates are tried first.
        assert!(
            hook.contains("[ -n \"$rigger_bin\" ]"),
            "the block gates on a RESOLVED binary (any candidate), not PATH alone; got:\n{hook}"
        );
    }

    /// The candidate builds the managed block derives where git runs it, at the top of the
    /// worktree `top` with `XDG_CACHE_HOME` set to `cache_home` (unset when it is `None`) and the
    /// home at `home`: the unit-derived debug build, its relocated copy and the shared build
    /// cache's, each resolved where it lies, or named missing, and empty where the block derives
    /// none.
    fn precommit_candidates(top: &Path, cache_home: Option<&str>, home: &Path) -> Vec<String> {
        let hook = compose_precommit(None);
        let derived = &hook[..hook
            .find("\nrigger_bin=\n")
            .expect("the block derives its candidates before it resolves a binary")];
        let mut sh = std::process::Command::new("sh");
        sh.arg("-c")
            .arg(format!(
                "{derived}\nprintf '%s\\n' \"$unit_debug\" \"$relocated_debug\" \"$shared_debug\""
            ))
            .current_dir(top)
            .env("HOME", home);
        match cache_home {
            Some(value) => sh.env("XDG_CACHE_HOME", value),
            None => sh.env_remove("XDG_CACHE_HOME"),
        };
        let out = sh.output().expect("sh runs the block's derivation");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|candidate| match candidate {
                "" => String::new(),
                c => std::fs::canonicalize(top.join(c))
                    .map_or_else(|_| format!("{c} (missing)"), |p| p.display().to_string()),
            })
            .collect()
    }

    /// The managed block looks for the run's build caches at the root rigger resolves for the
    /// worktree git runs it in ([`Site::main_root`]): the main checkout git records, from that
    /// checkout and from a unit worktree linked to it, and where git records none (a git
    /// directory kept apart, a bare repository) the worktree's own top.
    #[test]
    fn the_precommit_block_looks_for_the_build_caches_at_the_root_rigger_resolves() {
        let dir = tempfile::tempdir().unwrap();
        let at = std::fs::canonicalize(dir.path()).unwrap();
        let main = at.join("main");
        std::fs::create_dir_all(&main).unwrap();
        init_committed_repo(&main, "README.md", "seed\n");
        let origin = main.to_str().unwrap();
        for (dir, args) in [
            (
                "main",
                &["worktree", "add", "-q", "../rigger-wt-u", "-b", "u"][..],
            ),
            (
                "",
                &[
                    "clone",
                    "-q",
                    "--separate-git-dir",
                    "apart.git",
                    origin,
                    "apart",
                ][..],
            ),
            (
                "apart",
                &["worktree", "add", "-q", "../rigger-wt-v", "-b", "v"][..],
            ),
            ("", &["clone", "-q", "--bare", origin, "bare.git"][..]),
            (
                "bare.git",
                &["worktree", "add", "-q", "../rigger-wt-b", "-b", "b"][..],
            ),
        ] {
            git_ok(at.join(dir), args);
        }
        let cache = at.join("cache");
        for (top, unit) in [
            ("main", None),
            ("rigger-wt-u", Some("u")),
            ("apart", None),
            ("rigger-wt-v", Some("v")),
            ("rigger-wt-b", Some("b")),
        ] {
            let top = at.join(top);
            let root = Site::of(&top).main_root().unwrap().unwrap();
            let built = |dir: PathBuf| {
                let file = dir.join("debug").join("rigger");
                write_file(&file, b"");
                file.display().to_string()
            };
            let scratch = root.join(".rigger").join("tmp");
            let unit_built = |at: &Path| {
                unit.map_or_else(String::new, |u| built(at.join(format!("cargo-target-{u}"))))
            };
            let encoded = rigger::liveness::marker_filename(root.to_str().unwrap()).unwrap();
            let expected = vec![
                unit_built(&scratch),
                unit_built(&cache.join("rigger").join(encoded)),
                built(scratch.join("cargo-target")),
            ];
            assert_eq!(
                precommit_candidates(&top, cache.to_str(), &at.join("home")),
                expected,
                "from {}, the block looks under the root {}",
                top.display(),
                root.display()
            );
        }
    }

    /// From a unit worktree of the main checkout, the managed block looks for the unit's
    /// relocated debug build under the cache home rigger resolves
    /// ([`rigger_process::home::xdg_or_home`]) with `XDG_CACHE_HOME` set to `cache_home` (unset
    /// when it is `None`; `{at}` stands for the fixture's directory) and the home at `<at>/home`:
    /// the cache home is `<at>/<expected>`.
    fn relocated_build_under(cache_home: Option<&str>, expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let at = std::fs::canonicalize(dir.path()).unwrap();
        let main = at.join("main");
        std::fs::create_dir_all(&main).unwrap();
        init_committed_repo(&main, "README.md", "seed\n");
        git_ok(
            &main,
            &["worktree", "add", "-q", "../rigger-wt-u", "-b", "u"],
        );
        let encoded = rigger::liveness::marker_filename(main.to_str().unwrap()).unwrap();
        let build = at
            .join(expected)
            .join("rigger")
            .join(encoded)
            .join("cargo-target-u")
            .join("debug")
            .join("rigger");
        write_file(&build, b"");
        let cache_home = cache_home.map(|v| v.replace("{at}", at.to_str().unwrap()));
        assert_eq!(
            precommit_candidates(
                &at.join("rigger-wt-u"),
                cache_home.as_deref(),
                &at.join("home")
            )[1],
            build.display().to_string(),
            "XDG_CACHE_HOME {cache_home:?} puts the cache home at {expected}"
        );
    }

    // GIVEN a unit worktree, WHEN the managed block derives the unit's relocated build, THEN it
    // looks under an absolute XDG_CACHE_HOME, and under `.cache` in the home when the value is
    // unset, empty or relative (the XDG base directory specification makes a relative value
    // invalid), as the binary resolves the cache home.
    rigger::test_cases! {
        an_absolute_cache_home_holds_the_relocated_build: relocated_build_under(Some("{at}/xdg"), "xdg");
        an_unset_cache_home_falls_to_the_home: relocated_build_under(None, "home/.cache");
        an_empty_cache_home_falls_to_the_home: relocated_build_under(Some(""), "home/.cache");
        a_relative_cache_home_falls_to_the_home: relocated_build_under(Some("xdg"), "home/.cache");
        a_dot_relative_cache_home_falls_to_the_home: relocated_build_under(Some("./xdg"), "home/.cache");
    }

    /// spec 24, crit 1 (idempotency, pure): re-composing an already-installed hook is a
    /// fixed point - the sentinel-marked block appears exactly once, so a `rigger setup`
    /// rerun never duplicates it (the property `install_precommit_hook` reports as
    /// `AlreadyCurrent`).
    #[test]
    fn compose_precommit_is_idempotent() {
        let once = compose_precommit(None);
        let twice = compose_precommit(Some(&once));
        assert_eq!(
            once, twice,
            "re-composing an installed hook changes nothing"
        );
        assert_eq!(
            once.matches(PRECOMMIT_BEGIN).count(),
            1,
            "the managed block is never duplicated"
        );
    }

    /// spec 24, crit 2 (non-clobbering chaining, pure): composing onto a pre-existing hook
    /// PRESERVES the existing commands and inserts rigger's block right after the shebang -
    /// BEFORE the existing hook body, not after it. Prepending is what keeps rigger's block
    /// reachable when the existing hook ends in a terminal `exit 0` (see
    /// `compose_precommit_prepends_before_a_terminal_exit_existing_hook`): rigger's block ends
    /// in a bare `true` (never `exit`), so the existing hook still runs after it and BOTH run.
    /// Re-composing the chained form stays a fixed point (block appears once). Supersedes the
    /// crit-1 append-after ordering (d24-11 / d24-2-prepend-fixes-terminal-shadow).
    #[test]
    fn compose_precommit_chains_without_clobbering_an_existing_hook() {
        let existing = "#!/bin/sh\necho existing-hook-ran\nmake lint\n";
        let chained = compose_precommit(Some(existing));
        assert!(
            chained.contains("echo existing-hook-ran") && chained.contains("make lint"),
            "the existing hook's commands are preserved; got:\n{chained}"
        );
        assert!(chained.contains(PRECOMMIT_BEGIN), "rigger's block is added");
        assert!(
            chained.starts_with("#!/bin/sh\n"),
            "the shebang stays on line 1 so git still runs the hook; got:\n{chained}"
        );
        let user_pos = chained.find("echo existing-hook-ran").unwrap();
        let block_pos = chained.find(PRECOMMIT_BEGIN).unwrap();
        assert!(
            block_pos < user_pos,
            "rigger's block is PREPENDED after the shebang, before the existing hook body, so a \
             terminal existing hook cannot shadow it; got:\n{chained}"
        );
        let again = compose_precommit(Some(&chained));
        assert_eq!(
            chained, again,
            "re-composing the chained hook is a fixed point"
        );
        assert_eq!(
            again.matches(PRECOMMIT_BEGIN).count(),
            1,
            "no duplicate block on a chained rerun"
        );
    }

    /// spec 24, crit 2 (non-clobbering chaining defeats a terminal existing hook, pure): the
    /// modal hand-written / sample pre-commit hook ends in a terminal `exit 0`. If rigger's
    /// block were APPENDED after such a hook it would never be reached and the docs would
    /// silently not regenerate (adv-u24-1r-chained-terminal-hook-shadows-rigger-block-silently
    /// / d24-11). Prepending after the shebang puts rigger's block BEFORE the terminal `exit 0`
    /// so it always runs, and rigger's own block ends in a bare `true` so the existing hook
    /// (including its `exit 0`) still runs after it - BOTH run.
    #[test]
    fn compose_precommit_prepends_before_a_terminal_exit_existing_hook() {
        let terminal = "#!/bin/sh\necho user-hook-ran\nexit 0\n";
        let chained = compose_precommit(Some(terminal));
        let block_pos = chained.find(PRECOMMIT_BEGIN).unwrap();
        let exit_pos = chained.find("exit 0").unwrap();
        assert!(
            block_pos < exit_pos,
            "rigger's block must come BEFORE the existing hook's terminal `exit 0`, or it would \
             be shadowed and never run; got:\n{chained}"
        );
        assert!(
            chained.contains("echo user-hook-ran"),
            "the existing terminal hook is preserved in full; got:\n{chained}"
        );
    }

    /// spec 24, crit 1 (refresh-in-place, pure): a stale managed block (an older rigger
    /// build wrote it, or a hand-edit) is REPLACED with the current block, bounded by its
    /// sentinels, so refresh never leaks stale lines and never disturbs a chained hook's own
    /// commands on either side of the block.
    #[test]
    fn compose_precommit_refreshes_a_stale_block_in_place() {
        let stale = format!(
            "#!/bin/sh\necho keep-me\n{PRECOMMIT_BEGIN}\nstale garbage a new build no longer \
             emits\n{PRECOMMIT_END}\necho trailing-keep\n"
        );
        let refreshed = compose_precommit(Some(&stale));
        assert!(
            !refreshed.contains("stale garbage"),
            "the stale block body is gone; got:\n{refreshed}"
        );
        assert!(
            refreshed.contains("\"$rigger_bin\" docs --check"),
            "the current block body is present; got:\n{refreshed}"
        );
        assert!(
            refreshed.contains("echo keep-me") && refreshed.contains("echo trailing-keep"),
            "surrounding hook lines on both sides of the block are preserved; got:\n{refreshed}"
        );
        assert_eq!(
            refreshed.matches(PRECOMMIT_BEGIN).count(),
            1,
            "still exactly one managed block"
        );
    }

    /// The single-source version line must carry BOTH the go-gitsemver-derived version
    /// (spec 74) and the (non-empty) embedded build provenance, so `rigger version` /
    /// `--version` can identify the exact binary. Pins the format helper both invocation
    /// arms print. The derived-version VALUE (successful derivation vs. the
    /// `+unversioned` fallback) is proven at the derivation seam by
    /// `tests/gitsemver_derivation.rs` against fixture repositories and the real
    /// binary; this test pins only that `version_line` routes through it.
    #[test]
    fn version_line_carries_the_derived_version_and_a_non_empty_build_provenance() {
        assert!(
            !GITSEMVER_VERSION.is_empty(),
            "build.rs must embed a non-empty go-gitsemver-derived version"
        );
        assert!(
            !BUILD_PROVENANCE.is_empty(),
            "build.rs must embed a non-empty build-provenance id"
        );
        let line = version_line();
        assert!(
            line.contains(GITSEMVER_VERSION),
            "version line must report the derived version; got: {line}"
        );
        assert!(
            line.contains(BUILD_PROVENANCE),
            "version line must report the build-provenance id; got: {line}"
        );
    }

    /// The discipline docs' grep-guard message is its one group, `cli::docs_context`'s
    /// `GREP_GUARD_MESSAGE` (spec 121, criterion 16): `docs_context` renders it on its one branch.
    #[test]
    fn the_docs_context_grep_guard_message_is_its_group() {
        use crate::prompt_surface_fixtures::{assert_renders, GroupPicks};
        assert_renders(
            "the docs context's grep-guard message",
            &docs_context().grep_guard_message,
            &GroupPicks::new(rigger::prompt_surface::prompt_groups())
                .rendered("cli::docs_context", &["GREP_GUARD_MESSAGE"]),
        );
    }

    /// Spec 20, unit 1: the render pipeline's context is populated FROM the code the
    /// runtime uses, so no discipline fact is hand-copied. Each field must equal the
    /// SAME const / enum / registry the binary runs on - the wiring that makes changing
    /// a source fact change the render.
    #[test]
    fn docs_context_reads_every_fact_from_code() {
        let ctx = docs_context();
        assert_eq!(ctx.base_ref, DEFAULT_BASE_REF);
        assert_eq!(ctx.dash_port, dash::DEFAULT_PORT);
        assert_eq!(ctx.max_retries, rigger::safety::MAX_RETRIES);
        assert_eq!(ctx.verdict_approve, conductor::VERDICT_APPROVE);
        assert_eq!(ctx.spec_shape_recommendation, spec::SHAPE_RECOMMENDATION);
        assert_eq!(
            ctx.spec_shape_rules,
            vec![
                spec::ShapeRule::MultiBehavior.name(),
                spec::ShapeRule::SubBulletAsUnit.name()
            ]
        );
        assert_eq!(
            ctx.subcommands,
            SUBCOMMANDS
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
        );
        // Spec 69, criterion 1: the watch facts `rigger-watch-a-run`/`rigger-diagnose-churn`
        // interpolate must be the SAME values `rigger watch` itself uses, not a hand copy.
        let expected_signals = [
            watch::Signal::Escalated,
            watch::Signal::DeadDriver,
            watch::Signal::DashNotServing,
            watch::Signal::RejectRecurrence,
            watch::Signal::FrontierStall,
        ]
        .map(|signal| rigger::docs::WatchSignalFact {
            name: signal.name().to_string(),
            response: signal.response().to_string(),
        });
        assert_eq!(ctx.watch_signals, expected_signals);
        assert_eq!(
            ctx.obligation_signal,
            rigger::docs::WatchSignalFact {
                name: "obligation overdue".to_string(),
                response: "do what it owes, then emit a `DecisionMade` whose `supersedes` names \
                           it, or answer an ask by the command its `closes` gives"
                    .to_string(),
            }
        );
        assert_eq!(
            ctx.question_signal,
            rigger::docs::WatchSignalFact {
                name: "open question".to_string(),
                response: "read what each choice leads to, then emit a `DecisionMade` whose \
                           `answer` gives its id as `question` and a choice or your own words as \
                           `says`; it holds a piece only where its line says so"
                    .to_string(),
            }
        );
        assert_eq!(ctx.watch_poll_interval_secs, watch::DEFAULT_INTERVAL_SECS);
        assert_eq!(
            ctx.reject_recurrence_diagnose_threshold,
            blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD
        );
        // Spec 92, criterion 4: the discipline docs' lookup-hook message is read from the
        // SAME const `rigger grep-guard` decides against, not a hand copy.
        assert_eq!(ctx.grep_guard_message, GREP_GUARD_MESSAGE);
        assert_eq!(ctx.push_start_command, rigger::claude_push::start_command());
        // The message names the graph call that answers the search before the guard's rule and
        // its escape hatch, word for word.
        assert_eq!(
            GREP_GUARD_MESSAGE,
"A name lookup is a graph call: rigger_graph `lookup` <term>... answers a name, path or \
             word from the graph, your working tree and the project's prose in one call; who calls \
             <name> is rigger_graph `around` <name>, and where <name> is defined is rigger_graph \
             `show` <name>. A grep, or a sed or awk pattern search, is for literal text - end the \
             command with a `# --literal` comment to proceed",
            "the grep-guard's deny message"
        );
    }

    /// Spec 20, unit 1 (the golden fact test): known code facts appear VERBATIM in BOTH
    /// rendered outputs, read live from the consts. A render that hard-copied a different
    /// literal instead of interpolating the context would diverge from the live const and
    /// fail here - so this ties the rendered document to the code, not a hand-copy.
    #[test]
    fn docs_render_surfaces_known_code_facts_verbatim() {
        let ctx = docs_context();
        let skill = rigger::docs::render_using_rigger_skill(&ctx);
        let handbook = rigger::docs::render_handbook_discipline(&ctx);
        for out in [&skill, &handbook] {
            assert!(
                out.contains(DEFAULT_BASE_REF),
                "base ref not verbatim in render"
            );
            assert!(
                out.contains(&dash::DEFAULT_PORT.to_string()),
                "dash port not verbatim in render"
            );
            assert!(
                out.contains(&rigger::safety::MAX_RETRIES.to_string()),
                "retry bound not verbatim in render"
            );
            assert!(
                out.contains(conductor::VERDICT_APPROVE),
                "verdict word not verbatim in render"
            );
            assert!(
                out.contains(spec::ShapeRule::MultiBehavior.name()),
                "spec-shape rule not verbatim in render"
            );
            // Spec 92, criterion 4: the graph-first lookup hook's stated bounce message
            // appears verbatim - the skill's lookup section can never drift from what
            // `rigger grep-guard` actually enforces.
            assert!(
                out.contains(GREP_GUARD_MESSAGE),
                "grep-guard message not verbatim in render"
            );
            assert!(
                out.contains("rigger_ground") && out.contains("rigger_graph"),
                "the operator's own MCP lookup tool names not named in render"
            );
        }
        // The two outputs render from the ONE context: the skill also carries its loadable
        // frontmatter (distinguishing it from the handbook chapter).
        assert!(skill.starts_with("---\nname: using-rigger\n"));
        assert!(handbook.starts_with("# Using rigger: the operating discipline"));
    }

    /// Spec 20, unit 1: the `SUBCOMMANDS` registry is the single command surface the docs
    /// read - it must be non-empty, unique, name the commands the docs pipeline references,
    /// and stay in step with the dispatch (its own `docs` arm and the pre-existing ones).
    #[test]
    fn commands_registry_is_well_formed_and_covers_dispatch() {
        assert!(!SUBCOMMANDS.is_empty());
        let mut sorted = SUBCOMMANDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            SUBCOMMANDS.len(),
            "SUBCOMMANDS has a duplicate"
        );
        for cmd in SUBCOMMANDS {
            assert!(!cmd.is_empty(), "a command name is empty");
        }
        for expected in ["run", "validate", "setup", "docs", "version"] {
            assert!(
                SUBCOMMANDS.contains(&expected),
                "SUBCOMMANDS must name the {expected:?} dispatch arm"
            );
        }
    }

    /// Spec 20, unit 1; spec 68, criterion 1; spec 66, criterion 2: `rigger docs` renders
    /// EVERY registry skill plus every [`HANDBOOK_PAGES`] entry and writes them to their
    /// committed paths under the project root. Proven against a temp root so it needs no
    /// process-cwd change: every file lands at its single-source path with the code facts
    /// (and, for a skill, the operator-binary prohibition) in it.
    #[test]
    fn write_docs_writes_every_registry_skill_plus_the_handbook() {
        let dir = tempfile::tempdir().unwrap();
        let written = write_docs(dir.path()).unwrap();
        let mut expected: Vec<std::path::PathBuf> = rigger::docs::skill_registry()
            .iter()
            .map(|e| dir.path().join(skill_source_rel(e.name)))
            .collect();
        for (rel, _) in HANDBOOK_PAGES {
            expected.push(dir.path().join(rel));
        }
        assert_eq!(written, expected);

        let skill_path = dir.path().join(skill_source_rel("using-rigger"));
        let handbook_path = dir.path().join(HANDBOOK_DISCIPLINE_REL);
        let guide_path = dir.path().join(PLANNING_FIELD_GUIDE_REL);
        let skill = std::fs::read_to_string(&skill_path).unwrap();
        let handbook = std::fs::read_to_string(&handbook_path).unwrap();
        let guide = std::fs::read_to_string(&guide_path).unwrap();
        assert!(skill.contains(DEFAULT_BASE_REF) && skill.contains("name: using-rigger"));
        assert!(skill.contains(rigger::docs::OPERATOR_BINARY_PROHIBITION));
        assert!(handbook.contains(DEFAULT_BASE_REF));
        assert!(
            guide.contains("Planning a loop run: the field guide")
                && guide.contains("F1 - Duplicated or ambiguously-owned units")
        );
        // Byte-stable: a second render writes identical bytes (the drift check needs this).
        write_docs(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&skill_path).unwrap(), skill);
        assert_eq!(std::fs::read_to_string(&handbook_path).unwrap(), handbook);
        assert_eq!(std::fs::read_to_string(&guide_path).unwrap(), guide);
    }

    /// Spec 68, criterion 1 (the structural pin): the SET of names `rigger setup` installs
    /// and the SET of skill paths `rigger docs` renders are each computed as EXACTLY
    /// `rigger::docs::skill_registry()`'s own names - never a second, hand-maintained list
    /// either surface could fall out of step with. Because both [`install_skills`] and
    /// [`write_docs`] loop over the registry directly (proven above and by this equality),
    /// adding an entry to the registry is the ONLY step that can make a skill install and
    /// render; neither surface can be updated without the other.
    #[test]
    fn install_and_docs_each_cover_exactly_the_registry_no_more_no_less() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let registry_names: Vec<&str> = rigger::docs::skill_registry()
            .iter()
            .map(|e| e.name)
            .collect();
        assert!(
            registry_names.len() >= 2,
            "the registry must carry at least using-rigger and planning-a-spec"
        );

        let installed_names: std::collections::BTreeSet<&str> = install_skills(root)
            .expect("install must succeed")
            .outcomes
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let expected: std::collections::BTreeSet<&str> = registry_names.iter().copied().collect();
        assert_eq!(
            installed_names, expected,
            "rigger setup must install EXACTLY the registry's skills, no more, no less"
        );

        let written: std::collections::BTreeSet<std::path::PathBuf> =
            write_docs(root).unwrap().into_iter().collect();
        let mut expected_written: std::collections::BTreeSet<std::path::PathBuf> = registry_names
            .iter()
            .map(|name| root.join(skill_source_rel(name)))
            .collect();
        for (rel, _) in HANDBOOK_PAGES {
            expected_written.insert(root.join(rel));
        }
        assert_eq!(
            written, expected_written,
            "rigger docs must render EXACTLY the registry's skill paths plus the (non-registry) \
             handbook pages, no more, no less"
        );
    }

    /// Every bare `rigger <cmd>` each `(skill, commands)` case teaches names a REAL entry in
    /// [`SUBCOMMANDS`] and is literally present in that skill's rendered content.
    fn assert_skills_reference_only_real_subcommands(cases: &[(&str, &[&str])]) {
        let ctx = docs_context();
        let registry = rigger::docs::skill_registry();
        for (name, commands) in cases {
            let entry = registry
                .iter()
                .find(|e| e.name == *name)
                .unwrap_or_else(|| panic!("{name} must be in the registry"));
            let rendered = entry.render(&ctx);
            for cmd in *commands {
                assert!(
                    SUBCOMMANDS.contains(cmd),
                    "{name} references `rigger {cmd}`, but {cmd:?} is not in SUBCOMMANDS - \
                     the binary has no such command"
                );
                let literal = format!("rigger {cmd}");
                assert!(
                    rendered.contains(&literal),
                    "{name} must actually reference `{literal}` somewhere in its rendered \
                     content, not just claim to via this test's own table"
                );
            }
        }
    }

    rigger::test_cases! {
        /// Spec 68, criterion 2 (the accuracy pin): every bare `rigger <cmd>` a per-operation
        /// skill teaches names a REAL entry in [`SUBCOMMANDS`] - the one dispatch registry the
        /// runtime and `rigger docs` both read. `rigger::docs` cannot see `SUBCOMMANDS` (it
        /// lives in the binary crate), so this pin lives here: if a command a skill teaches
        /// were ever dropped from dispatch, this test - not just an operator hitting a dead
        /// command - would catch it.
        per_operation_skills_reference_only_real_subcommands:
            assert_skills_reference_only_real_subcommands(&[
            ("rigger-reset-store", &["reset", "validate", "status"]),
            ("rigger-build-graph", &["graph"]),
            (
                "rigger-resume-a-run",
                &["status", "run"],
            ),
            (
                "rigger-handle-an-escalation",
                &["status", "peers", "run"],
            ),
        ]);
    }

    /// The escalation skill names the refs a keep writes by the names the code writes them
    /// under ([`rigger::worktree::kept_ref`], [`rigger::worktree::orphaned_ref`]) and the unit
    /// branch it never moves, so a person sent to the kept tree reads the ref that holds it, and
    /// tells that person to free the branch from their own tree before the relaunch, since a run
    /// finding it checked out outside rigger's work root holds.
    #[test]
    fn the_escalation_skill_names_the_refs_a_keep_writes() {
        let registry = rigger::docs::skill_registry();
        let rendered = registry
            .iter()
            .find(|e| e.name == "rigger-handle-an-escalation")
            .expect("the escalation skill is in the registry")
            .render(&docs_context());
        let branch = format!("{}<unit-id>", rigger::worktree::UNIT_BRANCHES);
        for name in [
            rigger::worktree::kept_ref(&branch),
            rigger::worktree::orphaned_ref("<unit-id>", "<sha>"),
            branch.clone(),
        ] {
            assert!(
                rendered.contains(&format!("`{name}`")),
                "the escalation skill names `{name}`"
            );
        }
        assert!(
            rendered.contains("`git -C <tree> switch --detach`"),
            "the escalation skill frees the unit's branch from the person's tree before the relaunch"
        );
    }

    rigger::test_cases! {
        /// Spec 69, criterion 1 (the accuracy pin, extending the spec-68 sibling
        /// [`per_operation_skills_reference_only_real_subcommands`] to the three watch-discipline
        /// skills): every bare `rigger <cmd>` `rigger-watch-a-run` / `rigger-restore-the-dash` /
        /// `rigger-diagnose-churn` teach names a REAL entry in [`SUBCOMMANDS`], and is literally
        /// present in the rendered output - so a dropped or renamed `rigger dash`, `rigger
        /// status`, `rigger watch`, or `rigger emit` reference in this family fails here, not
        /// just misleads an operator.
        watching_discipline_skills_reference_only_real_subcommands:
            assert_skills_reference_only_real_subcommands(&[
            ("rigger-watch-a-run", &["status", "watch"]),
            ("rigger-restore-the-dash", &["dash", "status", "watch"]),
            ("rigger-diagnose-churn", &["emit", "watch"]),
        ]);
    }

    rigger::test_cases! {
        /// Spec 112, criterion 4 (the accuracy pin, extending its spec-68 and spec-69 siblings to
        /// the preflight skill): every bare `rigger <cmd>` `spec-preflight` teaches - `rigger
        /// critique`, `rigger validate` and `rigger emit` - names a REAL entry in [`SUBCOMMANDS`]
        /// and is literally present in its rendered output.
        spec_preflight_skill_references_only_real_subcommands:
            assert_skills_reference_only_real_subcommands(&[
            ("spec-preflight", &["critique", "validate", "emit"]),
        ]);
        /// Spec 205 (the same pin): every bare `rigger <cmd>` `spec-meeting` teaches - `rigger
        /// critique`, `rigger emit` and `rigger run` - names a REAL entry in [`SUBCOMMANDS`] and
        /// is literally in its render.
        spec_meeting_skill_references_only_real_subcommands:
            assert_skills_reference_only_real_subcommands(&[
            ("spec-meeting", &["critique", "emit", "run"]),
        ]);
    }

    /// Spec 20, unit 2; spec 68, criterion 1; spec 66, criterion 2 (the CI-lane guard,
    /// generalized over the whole registry AND every [`HANDBOOK_PAGES`] entry): EVERY REAL
    /// committed registry skill plus every handbook page must be byte-identical to a fresh
    /// render of the current code facts, so a changed const/template/registry entry that
    /// was NOT followed by `rigger docs` reddens `cargo test` in CI - not only `rigger
    /// validate` on a live checkout (the validate fixture renders fresh in a temp project,
    /// so it is always in sync THERE and cannot catch real repo drift). Reads the committed
    /// files from the crate manifest dir.
    #[test]
    fn committed_registry_docs_are_in_sync_with_a_fresh_render() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        for (rel, fresh) in rendered_docs() {
            let path = manifest.join(rel);
            let committed = crate::test_support::read_text(&path);
            assert_eq!(
                committed,
                fresh,
                "the committed {} has drifted from a fresh render; run `rigger docs` and \
                 commit the result so the discipline matches the code",
                path.display()
            );
        }
    }

    /// Spec 19a, unit 1 (the shared current-blocker classifier): `rigger status` and the
    /// dashboard render the SAME one-line current-blocker per unfinished unit, from ONE
    /// classifier - covering building, a check-in in its first checks (spec 310),
    /// reject-recurrence (#n/max), approved-not-integrated, and escalated. Proven over the PRODUCTION render of each
    /// surface: the exact `Vec<String>` `cmd_status` prints (via `console::fold`, spec 93
    /// criterion 4) versus the `line` field the dashboard serializes into its `/api/state`
    /// snapshot (via `dash::build_state`). Byte-identical lines are the structural proof
    /// there is one shared classifier, not two that can drift.
    #[test]
    fn status_and_dashboard_render_the_same_current_blocker_lines() {
        use rigger::contextgraph::Graph;
        use std::collections::HashMap;

        // A run holding a unit in every classifier arm.
        let mut events = vec![
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u-build"}"#.to_vec()),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u-fail"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_FAILED,
                br#"{"id":"u-fail","attempts":2}"#.to_vec(),
            ),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u-appr"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_STATUS,
                br#"{"id":"u-appr","status":"reviewed"}"#.to_vec(),
            ),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u-esc"}"#.to_vec()),
            Event::new(ledger::TYPE_UNIT_ESCALATED, br#"{"id":"u-esc"}"#.to_vec()),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"checkin"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_STATUS,
                br#"{"id":"checkin","status":"first-checks-start"}"#.to_vec(),
            ),
        ];
        for (i, e) in events.iter_mut().enumerate() {
            e.position = (i + 1) as u64;
        }
        let max_retries = 6;

        // The `rigger status` production render: the exact lines cmd_status prints, via the
        // console fold (spec 93, criterion 4) - the SAME `blocker::from_state` classifier the
        // dashboard render below also calls.
        let status_lines = console::fold(&events, max_retries, Path::new(""))
            .unwrap()
            .blockers;

        // The dashboard production render: the `line` fields in the /api/state snapshot.
        let state = dash::build_state(
            &events,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            max_retries,
            dash::Release::unasked(RUN_BRANCH, DEFAULT_BASE_REF),
        )
        .unwrap();
        let dash_lines: Vec<String> = state.blockers.iter().map(|b| b.line.clone()).collect();

        // One shared classifier: byte-identical lines on both surfaces.
        assert_eq!(
            status_lines, dash_lines,
            "rigger status and the dashboard must render identical current-blocker lines"
        );

        // Every required kind is covered, deterministically ordered (units lexically).
        assert_eq!(
            status_lines,
            vec![
                "checkin: checking the merged tree (its gates run before its writer starts)"
                    .to_string(),
                "u-appr: approved, not yet integrated (review passed; integration pending)"
                    .to_string(),
                "u-build: building (attempt 1)".to_string(),
                "u-esc: escalated (awaiting a human)".to_string(),
                "u-fail: reject-recurrence #2/6 (unknown)".to_string(),
            ]
        );
    }

    // ---- `rigger validate` residue report (spec 06:60 / Gap 14d): pure seams --------

    use std::collections::HashSet;

    fn slugs<const N: usize>(xs: [&str; N]) -> HashSet<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    /// `git init` a repo at `root` and commit a single file `rel` with `contents`, so a
    /// base ref like `HEAD` resolves and `rel` is present in its tree (for the
    /// missing-files base-refusal tests, spec 18 criterion 7).
    fn init_committed_repo(root: &Path, rel: &str, contents: &str) {
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
        ] {
            git_ok(root, args);
        }
        write_file(&root.join(rel), contents.as_bytes());
        for args in [&["add", rel][..], &["commit", "-q", "-m", "seed"]] {
            git_ok(root, args);
        }
    }

    // --- Spec 91 checkin round 4 (op-checkin-round-4-hang-class-mutants-fail-fast-or-justify):
    // a direct, zero-wait contract test for `resolve_main_worktree_or_refuse`'s SUCCESS return
    // value - the whole-diff mutation sweep's own machinery (the mutation tool, spec 91)
    // reported this mutant (line 1807, both String-literal stubs) reachable ONLY through the
    // real-subprocess suite in tests/cli.rs, whose narrowest existing coverage
    // (`serve_from_a_linked_worktree_refuses_naming_both_trees`) exercises only the REFUSAL
    // arm - never the plain, non-linked, single-root SUCCESS arm every other real-subprocess
    // test relies on implicitly. A wholesale body swap there (`Ok("xyzzy".into())` /
    // `Ok(String::new())`) is invisible to every test that merely asserts on a DOWNSTREAM
    // side effect (a store file, a branch, an exit code) reachable via many other paths too;
    // this pins the function's OWN contract directly, in-process, with no subprocess and no
    // wall-clock wait, so a wrong return value fails on the spot rather than only surfacing (if
    // ever) as one of many bounded-wait real-subprocess tests whose CUMULATIVE waits are what
    // exhausted the mutation gate's per-mutant timeout budget (op-checkin-mutation-budget-3x-
    // 95cfdd0) instead of ever reaching a fast, deterministic failure.
    #[test]
    fn resolve_main_worktree_or_refuse_returns_exactly_git_rev_parse_show_toplevel() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "README.md", "seed\n");
        let expected = git_repo_at(root).unwrap();
        assert!(
            !expected.is_empty(),
            "the fixture is a real git repo, so git_repo_at must resolve a real toplevel"
        );
        let got = resolve_main_worktree_or_refuse(&Site::of(root), "test-cmd")
            .expect("a plain, non-linked worktree must never refuse");
        assert_eq!(
            got, expected,
            "resolve_main_worktree_or_refuse must return EXACTLY `git rev-parse --show-toplevel`'s \
             own output for a plain (non-linked) worktree, not a stand-in value"
        );
    }

    /// A run resolves its checkout only where git records a main checkout: from a checkout whose
    /// git directory lies apart and from a bare repository's linked worktree it refuses saying so,
    /// a submodule's checkout is the main checkout its configuration records, and a linked
    /// worktree of a repository with a main checkout is refused as a linked worktree.
    #[test]
    fn a_run_resolves_its_checkout_only_where_git_records_a_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let main = root.join("main");
        std::fs::create_dir_all(&main).unwrap();
        init_committed_repo(&main, "README.md", "seed\n");
        let origin = main.to_str().unwrap();
        for (at, args) in [
            (
                "",
                &[
                    "clone",
                    "-q",
                    "--separate-git-dir",
                    "apart.git",
                    origin,
                    "apart",
                ][..],
            ),
            ("", &["clone", "-q", "--bare", origin, "bare.git"][..]),
            (
                "bare.git",
                &["worktree", "add", "-q", "../bare-wt", "-b", "bwt"][..],
            ),
            (
                "main",
                &["worktree", "add", "-q", "../linked", "-b", "linked"][..],
            ),
            ("", &["init", "-q", "outer"][..]),
            (
                "outer",
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "submodule",
                    "add",
                    "-q",
                    origin,
                    "sub",
                ][..],
            ),
            (
                "outer/sub",
                &["worktree", "add", "-q", "../../sub-linked", "-b", "subl"][..],
            ),
        ] {
            git_ok(root.join(at), args);
        }
        let no_main = "git records no main checkout";
        let linked = "refusing to run from inside a linked worktree";
        for (checkout, answer) in [
            ("main", Ok("main")),
            ("apart", Err(no_main)),
            ("bare-wt", Err(no_main)),
            ("linked", Err(linked)),
            ("outer/sub", Ok("outer/sub")),
            ("sub-linked", Err(linked)),
        ] {
            let got = resolve_run_checkout_or_refuse(&Site::of(&root.join(checkout)), "rigger run");
            match answer {
                Ok(top) => assert_eq!(
                    got,
                    Ok(root.join(top).to_string_lossy().into_owned()),
                    "{checkout}: the run resolves its checkout"
                ),
                Err(says) => {
                    let why = got.expect_err(checkout);
                    assert!(
                        why.contains(says),
                        "{checkout}: the refusal says {says:?}: {why}"
                    );
                }
            }
        }
    }

    #[test]
    fn refuse_when_base_lacks_spec_paths_refuses_on_total_absence_and_names_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "src/main.rs", "fn main() {}\n");
        let repo = root.to_str().unwrap();
        // The spec's only path token is absent from HEAD => refuse, naming it AND --base.
        let err = refuse_when_base_lacks_spec_paths(
            repo,
            RUN_BRANCH,
            "rigger run",
            "HEAD",
            RunBranchSetup::CreatedFromBase,
            "the file crates/foo/src/bar.rs exports Zed",
        )
        .expect_err("a spec referencing only-absent paths must refuse");
        let msg = err.to_string();
        assert!(
            msg.contains("crates/foo/src/bar.rs"),
            "the refusal must name the missing path; got: {msg}"
        );
        assert!(
            msg.contains("--base"),
            "the refusal must suggest --base; got: {msg}"
        );
    }

    /// Over a repo whose base commits only `src/main.rs`, each `(setup, text, why)` case
    /// proceeds: the missing-paths base refusal never fires.
    fn assert_base_path_check_proceeds(cases: &[(RunBranchSetup, &str, &str)]) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "src/main.rs", "fn main() {}\n");
        let repo = root.to_str().unwrap();
        for (setup, text, why) in cases {
            assert!(
                refuse_when_base_lacks_spec_paths(
                    repo,
                    RUN_BRANCH,
                    "rigger run",
                    "HEAD",
                    *setup,
                    text,
                )
                .is_ok(),
                "{why}"
            );
        }
    }

    rigger::test_cases! {
        refuse_when_base_lacks_spec_paths_proceeds_when_the_base_contains_them:
            assert_base_path_check_proceeds(&[(
            RunBranchSetup::CreatedFromBase,
            "touches `src/main.rs`",
            "a spec whose referenced path exists in the base must proceed",
        )]);
        /// One present, one absent => partial => warn + proceed, never a refusal.
        refuse_when_base_lacks_spec_paths_partial_match_warns_and_proceeds:
            assert_base_path_check_proceeds(&[(
            RunBranchSetup::CreatedFromBase,
            "touches src/main.rs and adds crates/new/src/lib.rs",
            "a partial match must proceed (some named paths may be to-be-created)",
        )]);
        /// No path-like tokens => nothing to check, even on a fresh-from-base anchor. Only-absent
        /// paths, but a REUSED or HEAD-fallback anchor skips the check: the run already began (or
        /// has no resolvable base), so it must never refuse mid-run.
        refuse_when_base_lacks_spec_paths_skips_without_tokens_or_off_a_fresh_from_base_anchor:
            assert_base_path_check_proceeds(&[
            (
                RunBranchSetup::CreatedFromBase,
                "the store passes its contract suite",
                "a criterion with no path-like tokens has nothing to check",
            ),
            (
                RunBranchSetup::Reused,
                "the file crates/foo/src/bar.rs",
                "a reused run branch must not re-refuse",
            ),
            (
                RunBranchSetup::CreatedFromHead,
                "the file crates/foo/src/bar.rs",
                "a HEAD fallback (no resolvable base) must not refuse",
            ),
        ]);
    }

    #[test]
    fn refuse_when_base_unreachable_fails_loudly_only_when_no_reachable_base() {
        // Loop-readiness gate (spec 38, criterion 2): a run with NO reachable base - an
        // unresolvable base AND no HEAD commit to fall back to (an unborn / empty repo) - is
        // REFUSED loudly rather than minting a run branch that branches from nowhere. The
        // refusal is side-effect-free, so the corrected retry anchors the run fresh. Each case
        // runs over each branch it is handed, and the refusal names the branch it is handed.
        for run_branch in [RUN_BRANCH, "item-x"] {
            let empty = tempfile::tempdir().unwrap();
            let empty_root = empty.path();
            for args in [
                &["init", "-q"][..],
                &["config", "user.email", "t@example.com"],
                &["config", "user.name", "t"],
            ] {
                git_ok(empty_root, args);
            }
            let empty_repo = empty_root.to_str().unwrap();
            let err = refuse_when_base_unreachable(
                empty_repo,
                run_branch,
                "rigger run",
                "origin/main",
                RunBranchSetup::CreatedFromHead,
            )
            .expect_err("an unborn-HEAD repo with an unresolvable base has no reachable base");
            let msg = err.to_string();
            assert!(
                msg.contains("origin/main"),
                "the refusal must name the unresolved base; got: {msg}"
            );
            assert!(
                msg.contains("--base"),
                "the refusal must point at a reachable --base; got: {msg}"
            );
            assert!(
                msg.contains(&format!("for the run branch {run_branch:?}:")),
                "the refusal must name the branch it is handed, {run_branch:?}; got: {msg}"
            );

            // A repo whose base is unresolvable but whose HEAD IS a real commit: the HEAD
            // fallback anchors on the operator's own branch - a REACHABLE base a PR still applies
            // to - so it PROCEEDS (the established CLI HEAD-fallback contract), never a refusal.
            let live = tempfile::tempdir().unwrap();
            let live_root = live.path();
            init_committed_repo(live_root, "src/main.rs", "fn main() {}\n");
            let live_repo = live_root.to_str().unwrap();
            assert!(
                refuse_when_base_unreachable(
                    live_repo,
                    run_branch,
                    "rigger run",
                    "origin/main",
                    RunBranchSetup::CreatedFromHead,
                )
                .is_ok(),
                "a HEAD fallback with a real HEAD is a reachable base and must proceed"
            );

            // A resolvable base (CreatedFromBase) always has a real anchor and passes. An
            // existing run branch (Reused) is NEVER refused - its base was vetted at creation, so
            // re-checking on resume-by-replay must not wedge a live run (proven here even on the
            // empty repo).
            assert!(
                refuse_when_base_unreachable(
                    live_repo,
                    run_branch,
                    "rigger run",
                    "main",
                    RunBranchSetup::CreatedFromBase,
                )
                .is_ok(),
                "a reachable base must pass the loop-readiness gate"
            );
            assert!(
                refuse_when_base_unreachable(
                    empty_repo,
                    run_branch,
                    "rigger run",
                    "main",
                    RunBranchSetup::Reused,
                )
                .is_ok(),
                "a reused run branch must never be refused (resume-safe), even on an empty repo"
            );
        }
    }

    /// What [`rigger::worktree::uncommitted_files`] lists of the tree at `root` under
    /// [`definition_pathspecs`]: each path, whether it is untracked, and its blob.
    fn uncommitted_definitions(root: &Path) -> Result<Vec<(String, bool, Option<String>)>, String> {
        let pathspecs = definition_pathspecs();
        let pathspecs: Vec<&str> = pathspecs.iter().map(String::as_str).collect();
        rigger::worktree::uncommitted_files(root.to_str().unwrap(), &pathspecs)
            .map(|files| {
                let fields = |file: rigger::worktree::UncommittedFile| {
                    (file.path, file.untracked, file.blob)
                };
                files.into_iter().map(fields).collect()
            })
            .map_err(|e| e.0)
    }

    /// THE DEFINITION PATHSPECS NAME WHAT THE DEFINITION HASH FOLDS (spec 171): over a project
    /// committing one file of each kind, an edit of one moves [`definition_hash`] over the
    /// project's files and helper copies exactly when the uncommitted files under
    /// [`definition_pathspecs`] list its path, and they then list that path alone.
    #[test]
    fn the_definition_hash_moves_exactly_when_the_definition_pathspecs_list_the_edit() {
        // Each row: the file edited, and whether it is part of the definition.
        let mut rows: Vec<(String, bool)> = [
            (".rigger/workflow.yml", true),
            (".rigger/agents/worker.md", true),
            (".rigger/agents/sub/nested.md", false),
            (".rigger/instructions/sub/x.md", false),
            (".rigger/agents/worker.txt", false),
            (".rigger/agents/.md", false),
            (".rigger/instructions/.md", false),
            (".rigger/instructions/house.md", true),
            (".rigger/instructions/README.md", false),
            (".claude/agents/other.md", false),
            (".rigger/seat/seat.md", false),
            ("notes.txt", false),
        ]
        .map(|(path, folded)| (path.to_string(), folded))
        .to_vec();
        // Each helper copy holds its embedded text, which parses as the helper it defines.
        let helpers: Vec<(String, &str)> = hooks::HELPER_AGENTS
            .iter()
            .map(|(file, text)| (format!(".claude/agents/{file}"), *text))
            .collect();
        rows.extend(helpers.iter().map(|(path, _)| (path.clone(), true)));
        for (edited, folded) in &rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            init_committed_repo(root, "seed.txt", "seed\n");
            for (path, _) in &rows {
                let helper = helpers.iter().find(|(helper, _)| helper == path);
                let text = helper.map_or(path.as_str(), |(_, text)| text);
                write_file(&root.join(path), text.as_bytes());
            }
            // Forced, so a file an ignore rule of the machine names is committed too.
            git_ok(root, &["add", "-f", "-A"]);
            git_ok(root, &["commit", "-q", "-m", "one file of each kind"]);
            let hash = || {
                let helpers = hooks::resolved_helpers(root).unwrap();
                definition_hash(root.to_str().unwrap(), &helpers).unwrap()
            };
            let (committed, clean) = (hash(), uncommitted_definitions(root));

            let mut text = std::fs::read(root.join(edited)).unwrap();
            text.extend_from_slice(b"an edit\n");
            std::fs::write(root.join(edited), text).unwrap();

            let listed: Vec<String> = uncommitted_definitions(root)
                .unwrap()
                .into_iter()
                .map(|(path, ..)| path)
                .collect();
            let wanted = if *folded {
                vec![edited.clone()]
            } else {
                vec![]
            };
            assert_eq!(
                (clean, hash() != committed, listed),
                (Ok(vec![]), *folded, wanted),
                "{edited}: nothing listed while committed, then whether the hash moved and what \
                 is listed"
            );
        }
    }

    /// A project holding its workflow alone, no agent, instruction or helper directory: the
    /// uncommitted files under [`definition_pathspecs`] list the workflow, with the blob git
    /// stores for it, and git warns of no directory it cannot open.
    #[test]
    fn the_definition_pathspecs_list_the_workflow_of_a_tree_holding_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "seed.txt", "seed\n");
        write_file(&root.join(".rigger/workflow.yml"), b"defaults:\n");

        let listed = uncommitted_definitions(root);

        git_ok(root, &["add", "-f", ".rigger/workflow.yml"]);
        let stored =
            String::from_utf8(git_ok(root, &["rev-parse", ":.rigger/workflow.yml"]).stdout);
        assert_eq!(
            listed,
            Ok(vec![(
                ".rigger/workflow.yml".to_string(),
                true,
                Some(stored.unwrap().trim().to_string())
            )])
        );
    }

    /// A START WHOSE COMMIT CANNOT BE READ REFUSES (spec 171): the commit an item starts from
    /// that git names none for is a failed read, refused naming what names no commit, on each
    /// plan.
    #[test]
    fn an_uncommitted_definition_read_refuses_a_start_whose_commit_git_does_not_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        let repo = root.to_str().unwrap();
        // Each row: the plan, and what the refusal says names no commit, the repository holding
        // no commit at all.
        let rows = [
            (RunBranchSetup::Reused, "refs/heads/rigger/item/x"),
            (RunBranchSetup::CreatedFromBase, "nosuch"),
            (RunBranchSetup::CreatedFromHead, "HEAD"),
        ];
        for (planned, named) in rows {
            let refused = refuse_an_uncommitted_definition(
                repo,
                "rigger/item/x",
                "/scratch/tree",
                "rigger run",
                "nosuch",
                planned,
            );
            assert_eq!(
                refused.map_err(|e| e.to_string()),
                Err(format!(
                    "rigger run: could not read whether the main checkout holds an uncommitted \
                     definition edit, so it refuses and made no item: {named} names no commit"
                )),
                "{planned:?}"
            );
        }
    }

    #[test]
    fn human_size_formats_bytes_through_gib() {
        assert_eq!(human_size(0), "0B");
        assert_eq!(human_size(18), "18B");
        assert_eq!(human_size(1024), "1.0K");
        assert_eq!(human_size(1536), "1.5K");
        assert_eq!(human_size(5 * (1 << 20)), "5.0M");
        assert_eq!(human_size(3 * (1 << 30) + (1 << 29)), "3.5G");
    }

    #[test]
    fn is_uuid8_accepts_exactly_eight_hex_digits() {
        assert!(is_uuid8("99dd4e29"));
        assert!(is_uuid8("deadbeef"));
        assert!(!is_uuid8("99dd4e2")); // 7
        assert!(!is_uuid8("99dd4e299")); // 9
        assert!(!is_uuid8("99dd4e2g")); // non-hex
    }

    #[test]
    fn worktree_belongs_to_live_matches_both_naming_shapes_without_prefix_false_match() {
        let live = slugs(["unit-6-rigger-validate-reports-residue-w", "unit-1"]);
        let no_dead = slugs([]);
        // Legacy per-process shape `rigger-wt-<slug>-<8hex>`.
        assert!(worktree_belongs_to_live(
            "rigger-wt-unit-6-rigger-validate-reports-residue-w-99dd4e29",
            &live,
            &no_dead
        ));
        // Deterministic shape `rigger-wt-<slug>` (spec 06 unit 4, no uuid).
        assert!(worktree_belongs_to_live(
            "rigger-wt-unit-1",
            &live,
            &no_dead
        ));
        // A dead unit's worktree is NOT live.
        assert!(!worktree_belongs_to_live(
            "rigger-wt-unit-99-ghost-12345678",
            &live,
            &no_dead
        ));
        // `unit-1` is a prefix of the longer slug but must not false-match a foreign uuid:
        // `rigger-wt-unit-1-2-abcdef12` has slug `unit-1-2`, not live.
        assert!(!worktree_belongs_to_live(
            "rigger-wt-unit-1-2-abcdef12",
            &live,
            &no_dead
        ));

        // adv-u6res-uuid8-tail-false-match: a DEAD unit `unit-1-deadbeef` (while `unit-1`
        // is live) owns a deterministic `rigger-wt-unit-1-deadbeef`. Without the dead-slug
        // set it decomposes as live-`unit-1` + uuid-`deadbeef` and is (wrongly) spared...
        assert!(worktree_belongs_to_live(
            "rigger-wt-unit-1-deadbeef",
            &live,
            &no_dead
        ));
        // ...but knowing `unit-1-deadbeef` is a terminal unit, it is its OWN dead unit's
        // worktree - residue, NOT live. (Reverting the `dead_slugs` guard reddens this.)
        let dead = slugs(["unit-1-deadbeef"]);
        assert!(!worktree_belongs_to_live(
            "rigger-wt-unit-1-deadbeef",
            &live,
            &dead
        ));
    }

    #[test]
    fn current_run_units_scopes_to_the_current_run_and_splits_live_from_dead() {
        let events = [
            // A PRIOR run left a still-non-terminal unit. Under an UNSCOPED fold it reads
            // as live; scoping to the current run's slice must EXCLUDE it (it is residue of
            // an aborted run) - this is the dispositive current-run clause (spec 06:50/30).
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r0","criteria":["old"]}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-prior","branch":"rigger/u/unit-prior"}"#.to_vec(),
            ),
            // The CURRENT run begins here.
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":["new"]}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-6","branch":"rigger/u/unit-6"}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-old","branch":"rigger/u/unit-old"}"#.to_vec(),
            ),
            // unit-old integrated -> terminal -> dead, not live.
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"unit-old","commit":"abc"}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-gone","branch":"rigger/u/unit-gone"}"#.to_vec(),
            ),
            // unit-gone escalated -> terminal -> dead, not live.
            Event::new(
                ledger::TYPE_UNIT_ESCALATED,
                br#"{"id":"unit-gone"}"#.to_vec(),
            ),
        ];
        let run = current_run_units(&events);
        // Only THIS run's in-flight unit is live: unit-prior is excluded by run-scoping,
        // and this run's terminal units are dead, not live.
        assert_eq!(run.live_branches, slugs(["rigger/u/unit-6"]));
        assert_eq!(live_slugs(&run.live_branches), slugs(["unit-6"]));
        assert_eq!(run.dead_slugs, slugs(["unit-old", "unit-gone"]));
    }

    #[test]
    fn current_run_units_spares_a_terminal_units_branch_whose_latest_spawn_is_still_in_flight() {
        // Spec 83, criterion 1: THE FENCE. `unit-old` reads TERMINAL by the ledger alone
        // (Integrated), the pre-spec-83 signal `dead_slugs` used exclusively - but a
        // straggler spawn for the SAME unit (a slower review lens still working after the
        // deciding verdict already integrated it) is still unanswered. The fence must keep
        // its branch OUT of `dead_slugs` and IN `live_branches`, so neither
        // `sweep_terminal`'s ancestry sweep nor `reclaim_orphan_scratch`'s backstop
        // (`worktree_belongs_to_live`, keyed off these exact two sets) can remove its
        // worktree out from under the straggler.
        let events = [
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":["new"]}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-old","branch":"rigger/u/unit-old"}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"unit-old","commit":"abc"}"#.to_vec(),
            ),
            // The straggler: requested AFTER integration, still unanswered.
            test_request("unit-old", "review", "adversary", 1, "p")
                .to_event()
                .unwrap(),
        ];
        let run = current_run_units(&events);
        assert_eq!(
            run.live_branches,
            slugs(["rigger/u/unit-old"]),
            "the fenced unit's branch must be LIVE despite the ledger reading it terminal"
        );
        assert!(
            run.dead_slugs.is_empty(),
            "a fenced unit must not ALSO appear dead - the two sets stay a partition"
        );
    }

    #[test]
    fn current_run_units_still_retires_a_terminal_unit_once_its_latest_spawn_answers() {
        // The counterpart: once that same straggler spawn answers (any result, including a
        // liveness fault), the unit reverts to dead exactly as it always has.
        let events = [
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":["new"]}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-old","branch":"rigger/u/unit-old"}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"unit-old","commit":"abc"}"#.to_vec(),
            ),
            test_request("unit-old", "review", "adversary", 1, "p")
                .to_event()
                .unwrap(),
            spawn::SpawnResult::ok("unit-old/adversary#1", "approve")
                .to_event()
                .unwrap(),
        ];
        let run = current_run_units(&events);
        assert_eq!(run.dead_slugs, slugs(["unit-old"]));
        assert!(run.live_branches.is_empty());
    }

    #[test]
    fn current_run_units_splits_live_spawns_from_answered_ones_scoped_to_the_current_run() {
        // spec 77 criterion 6, `adj-u77c6-verdict-reject-unflaggable-highest-stakes-
        // category`: the registered-scratch-roots dead-share accounting needs a SPAWN-
        // level liveness set, folded conservatively - requested, no result yet - and scoped
        // to the CURRENT run
        // exactly like `live_branches`/`dead_slugs` above.
        let prior_spawn = test_request("unit-prior", "impl", "implementer", 0, "p")
            .to_event()
            .unwrap();
        let in_flight = test_request("unit-6", "impl", "implementer", 0, "p")
            .to_event()
            .unwrap();
        let answered = test_request("unit-6", "impl", "implementer", 1, "p")
            .to_event()
            .unwrap();
        let answered_result = spawn::SpawnResult::ok("unit-6/implementer#1", "done")
            .to_event()
            .unwrap();
        let events = [
            // A PRIOR run's own in-flight spawn - excluded by run-scoping, exactly like
            // `unit-prior`'s branch above.
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r0","criteria":["old"]}"#.to_vec(),
            ),
            prior_spawn,
            // The CURRENT run begins here.
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":["new"]}"#.to_vec(),
            ),
            in_flight,
            answered,
            answered_result,
        ];
        let run = current_run_units(&events);
        let want_live = rigger::liveness::marker_filename("unit-6/implementer#0").unwrap();
        let want_answered = rigger::liveness::marker_filename("unit-6/implementer#1").unwrap();
        let want_prior = rigger::liveness::marker_filename("unit-prior/implementer#0").unwrap();
        assert_eq!(
            run.live_spawn_leaf_names,
            slugs([want_live.as_str()]),
            "only the current run's UNANSWERED spawn - the answered sibling and the prior \
             run's own in-flight spawn are both excluded"
        );
        assert!(!run.live_spawn_leaf_names.contains(&want_answered));
        assert!(!run.live_spawn_leaf_names.contains(&want_prior));
    }

    /// Spec 64, criterion 4 fix (the rejected round): an unreadable run stream must make the
    /// run-start sweep decision fail CLOSED (`None`, read by `run_cli` as "skip the sweep
    /// call entirely"), never degrade to `Some(HashSet::new())` - the rejected bug, which
    /// `sweep_terminal` would still run with an EMPTY live set, silently reverting to the
    /// pre-c4 ancestry-only rule that force-removes a live unit's empty-diff worktree mid-review.
    /// `Err` is asserted first (the exact arm the prior round shipped with zero coverage of);
    /// `Ok` is asserted too, so this also pins that a readable stream still hands back the SAME
    /// fold `current_run_units` computes elsewhere in this function - one liveness authority,
    /// not a second one reimplemented here.
    #[test]
    fn live_branches_for_sweep_fails_closed_on_an_unreadable_stream_but_folds_a_readable_one() {
        let err = live_branches_for_sweep(&Err(rigger::eventstore::Error::Backend(
            "simulated read failure (e.g. SQLITE_BUSY_SNAPSHOT under a concurrent writer)"
                .to_string(),
        )));
        assert_eq!(
            err, None,
            "an unreadable run stream must decide None (skip the sweep outright), never \
             Some(empty set) - the rejected silent degrade that still runs the sweep"
        );

        let events = vec![
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":["c"]}"#.to_vec(),
            ),
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                br#"{"id":"unit-6","branch":"rigger/u/unit-6"}"#.to_vec(),
            ),
        ];
        assert_eq!(
            live_branches_for_sweep(&Ok(events)),
            Some(slugs(["rigger/u/unit-6"])),
            "a readable stream decides Some(the current_run_units fold) - the sweep still runs"
        );
    }

    #[test]
    fn find_shadow_stores_finds_nested_events_db_and_prunes_build_caches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A shadow store inside a worktree, and one in a scratch probe repo.
        write_file(
            &root.join("rigger-wt-x").join(".rigger").join("events.db"),
            b"shadow",
        );
        write_file(
            &root.join("probe").join(".rigger").join("events.db"),
            b"shadow2",
        );
        // A same-named file buried in a build cache must be PRUNED (never a real store).
        write_file(
            &root.join("cargo-target").join("debug").join("events.db"),
            b"not-a-store",
        );
        // A per-unit build cache (`cargo-target-<slug>`, Gap 19) is pruned the same way -
        // descending a leaked multi-gigabyte unit cache would defeat the walk's
        // cheap-beside-a-target guarantee (adv-u3gap19-shadow-walk-descends-per-unit-caches).
        write_file(
            &root
                .join("cargo-target-unit-9")
                .join("debug")
                .join("events.db"),
            b"not-a-store-either",
        );
        // A unit's gate scratch root (`rigger-gate-<slug>`, spec 113) is a per-unit cache too,
        // holding the build copies a gate's tool makes there: pruned the same way.
        write_file(
            &root
                .join("rigger-gate-unit-9")
                .join("tool-copy")
                .join("events.db"),
            b"not-a-store-at-all",
        );
        let mut found: Vec<String> = find_shadow_stores(root)
            .iter()
            .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned())
            .collect();
        found.sort();
        assert_eq!(
            found,
            vec![
                "probe/.rigger/events.db".to_string(),
                "rigger-wt-x/.rigger/events.db".to_string(),
            ],
            "shadow-store walk finds nested events.db but prunes build caches"
        );
    }

    #[test]
    fn dir_size_bytes_sums_files_recursively() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_file(&root.join("a.txt"), &[0u8; 100]);
        write_file(&root.join("sub").join("b.txt"), &[0u8; 250]);
        assert_eq!(dir_size_bytes(root), 350);
        assert_eq!(
            dir_size_bytes(&root.join("nonexistent")),
            0,
            "a missing path sizes to 0, never a panic"
        );
    }

    // --- Spec 77 criterion 4: BOUNDED SHARED CACHE (`reclaim_shared_build_cache`) ---

    #[test]
    fn reclaim_shared_build_cache_deletes_a_populated_cache_and_reports_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cargo-target");
        write_file(&cache.join("debug").join("a.rlib"), &[0u8; 100]);
        write_file(&cache.join("debug").join("b.rlib"), &[0u8; 250]);

        let reclaimed = match reclaim_shared_build_cache(&cache, dir.path()).expect("no io error") {
            BuildCacheReclaim::Reclaimed(n) => n,
            BuildCacheReclaim::Busy => panic!("an unheld guard must never report busy"),
        };
        assert_eq!(reclaimed, 350, "must report the exact bytes it reclaimed");
        assert!(
            !cache.exists(),
            "reset does not recreate a fresh dir at the original path (spec 77 Notes: cargo \
             creates its target dir on demand): {cache:?} must be gone, not an empty dir"
        );
    }

    #[test]
    fn reclaim_shared_build_cache_is_idempotent_zero_report_when_absent() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cargo-target");
        // Never created at all (a virgin project) - and calling it a SECOND time after a
        // real reclaim (simulated here by just never creating it) must both read as a
        // clean, honest zero, never an error (spec 77 Notes: "repeated reset --build-cache
        // -> idempotent zero-report").
        for _ in 0..2 {
            let reclaimed =
                match reclaim_shared_build_cache(&cache, dir.path()).expect("no io error") {
                    BuildCacheReclaim::Reclaimed(n) => n,
                    BuildCacheReclaim::Busy => panic!("nothing holds the guard here"),
                };
            assert_eq!(
                reclaimed, 0,
                "a missing cache reclaims 0 bytes, not an error"
            );
        }
    }

    #[test]
    fn reclaim_shared_build_cache_refuses_rather_than_waits_when_a_build_holds_the_guard() {
        // spec 77 Design: the exclusion is EXCLUSIVE and NON-BLOCKING - "never waiting, so
        // no build can queue behind the delete". Simulate a rigger-launched shared-cache
        // build by holding the SAME guard path SHARED (as `gate::ExecRunner::run` does through
        // `gate::hold_shared_lock`) before calling the reclaim.
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cargo-target");
        write_file(&cache.join("debug").join("a.rlib"), &[0u8; 64]);
        let guard_path =
            rigger::worktree::shared_build_cache_guard_path(dir.path().to_str().unwrap());
        let held = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&guard_path)
            .expect("open guard");
        held.lock_shared().expect("a build's own shared lock");

        let outcome = reclaim_shared_build_cache(&cache, dir.path()).expect("no io error");
        assert!(
            matches!(outcome, BuildCacheReclaim::Busy),
            "a build holding the guard SHARED must refuse the reclaim, never wait for it: \
             {outcome:?}"
        );
        assert!(
            cache.join("debug").join("a.rlib").exists(),
            "a refused reclaim must leave the cache completely untouched"
        );
    }

    #[test]
    fn reclaim_shared_build_cache_releases_the_guard_promptly_after_a_successful_reclaim() {
        // The lock is released the INSTANT the rename lands, well before the (potentially
        // slow) delete of the tombstone even starts (spec 77 Design) - proven here as: once
        // `reclaim_shared_build_cache` returns successfully, an independent probe can take
        // the guard EXCLUSIVE immediately, with nothing still holding it.
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cargo-target");
        write_file(&cache.join("debug").join("a.rlib"), &[0u8; 32]);

        reclaim_shared_build_cache(&cache, dir.path()).expect("no io error");

        let guard_path =
            rigger::worktree::shared_build_cache_guard_path(dir.path().to_str().unwrap());
        let probe = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&guard_path)
            .expect("open guard for probe");
        assert!(
            probe.try_lock().is_ok(),
            "the guard must be free the instant a successful reclaim returns"
        );
    }

    #[test]
    fn scan_residue_reports_dead_worktrees_caches_shadows_and_branches() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path();
        // A LIVE unit's worktree - must NOT be flagged.
        write_file(
            &scratch.join("rigger-wt-unit-6-99dd4e29").join("keep.txt"),
            &[0u8; 10],
        );
        // A DEAD unit's worktree - flagged, with size.
        write_file(
            &scratch
                .join("rigger-wt-unit-99-ghost-12345678")
                .join("big.bin"),
            &[0u8; 4096],
        );
        // An orphaned build cache directly under the scratch root.
        write_file(&scratch.join("cargo-target").join("x.rlib"), &[0u8; 2048]);
        // A DEAD unit's per-unit build cache (`cargo-target-<slug>`, Gap 19) - its owning
        // worktree is not live, so the leaked cache is residue and must be reported.
        write_file(
            &scratch.join("cargo-target-unit-99-ghost").join("i.rlib"),
            &[0u8; 512],
        );
        // A LIVE unit's per-unit build cache - in use, NOT residue, must be omitted.
        write_file(
            &scratch.join("cargo-target-unit-6").join("i.rlib"),
            &[0u8; 128],
        );
        // The same two units' gate scratch roots (`rigger-gate-<slug>`, spec 113): the dead
        // one reported among the caches with its size, the live one omitted.
        write_file(
            &scratch.join("rigger-gate-unit-99-ghost").join("rerun.list"),
            &[0u8; 256],
        );
        write_file(
            &scratch.join("rigger-gate-unit-6").join("rerun.list"),
            &[0u8; 64],
        );
        // A shadow store inside the dead worktree.
        write_file(
            &scratch
                .join("rigger-wt-unit-99-ghost-12345678")
                .join(".rigger")
                .join("events.db"),
            b"shadow",
        );
        let live_slugs = slugs(["unit-6"]);
        let live_branches = slugs(["rigger/u/unit-6"]);
        let local_branches = vec![
            "rigger/u/unit-6".to_string(),        // live -> kept
            "rigger/u/unit-99-ghost".to_string(), // dead -> flagged
        ];

        let report = scan_residue(
            scratch.to_str().unwrap(),
            scratch,
            &live_slugs,
            &slugs([]),
            &local_branches,
            &live_branches,
        );

        assert_eq!(
            report.worktrees,
            vec![("rigger-wt-unit-99-ghost-12345678".to_string(), 4096 + 6)],
            "only the DEAD unit's worktree is residue, sized (payload + shadow store)"
        );
        assert_eq!(
            report.caches,
            vec![
                ("cargo-target".to_string(), 2048),
                ("cargo-target-unit-99-ghost".to_string(), 512),
                ("rigger-gate-unit-99-ghost".to_string(), 256),
            ],
            "the shared orphan cache and the DEAD unit's per-unit cache and gate scratch root are residue; the LIVE unit's are omitted"
        );
        assert_eq!(
            report.shadow_stores,
            vec![(
                "rigger-wt-unit-99-ghost-12345678/.rigger/events.db".to_string(),
                6
            )],
        );
        assert_eq!(report.branches, vec!["rigger/u/unit-99-ghost".to_string()]);
        assert!(!report.is_empty());
    }

    #[test]
    fn scan_residue_is_empty_when_everything_is_live_and_no_shadow_stores() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path();
        write_file(
            &scratch.join("rigger-wt-unit-6-99dd4e29").join("keep.txt"),
            &[0u8; 10],
        );
        let report = scan_residue(
            scratch.to_str().unwrap(),
            scratch,
            &slugs(["unit-6"]),
            &slugs([]),
            &["rigger/u/unit-6".to_string()],
            &slugs(["rigger/u/unit-6"]),
        );
        assert!(
            report.is_empty(),
            "a scratch root holding only the live unit's clean worktree is not residue: {report:?}"
        );
        assert!(format_residue(&report).is_empty());
    }

    #[test]
    fn format_residue_renders_a_sized_warning_block() {
        let report = ResidueReport {
            item_trees: Vec::new(),
            worktrees: vec![("rigger-wt-unit-99-ghost-12345678".to_string(), 4096)],
            caches: vec![("cargo-target".to_string(), 5_905_580_032)],
            shadow_stores: vec![("probe/.rigger/events.db".to_string(), 6)],
            branches: vec!["rigger/u/unit-99-ghost".to_string()],
            held: vec![(
                "rigger/kept/unit-99-ghost".to_string(),
                "0123456789abcdef0123456789abcdef01234567".to_string(),
            )],
        };
        let lines = format_residue(&report);
        assert_eq!(lines.len(), 1, "the residue report is one stderr block");
        let block = &lines[0];
        assert!(block.starts_with("warning: residue found under the scratch root"));
        assert!(
            block.contains("worktree with no live unit: rigger-wt-unit-99-ghost-12345678 (4.0K)")
        );
        assert!(block.contains("orphaned build cache: cargo-target (5.5G)"));
        assert!(block.contains("shadow store: probe/.rigger/events.db (6B)"));
        assert!(block.contains("branch with no live unit: rigger/u/unit-99-ghost"));
        assert!(block.ends_with("\n  ref held aside: rigger/kept/unit-99-ghost at 0123456789ab"));
    }

    // ---- spec 77 criterion 6: FOOTPRINT ACCOUNTING -----------------------------------

    #[test]
    fn store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups() {
        let dir = tempfile::tempdir().unwrap();
        let rigger_dir = dir.path();
        write_file(&rigger_dir.join("events.db"), &[0u8; 100]);
        write_file(&rigger_dir.join("events.db-wal"), &[0u8; 10]);
        write_file(&rigger_dir.join("graph.db"), &[0u8; 50]);
        write_file(&rigger_dir.join("progress.db"), &[0u8; 5]);
        write_file(&rigger_dir.join(relaunch::DRIVER_OUTPUT_FILE), &[0u8; 3]);
        write_file(&rigger_dir.join(relaunch::KEEPER_OUTPUT_FILE), &[0u8; 2]);
        write_file(&rigger_dir.join("events.db.bak-20260810"), &[0u8; 200]);
        write_file(&rigger_dir.join("events.db.bak-20260810-wal"), &[0u8; 20]);
        write_file(&rigger_dir.join("workflow.yml"), &[0u8; 7]); // neither category
        let archive = rigger::retention::EPISODE_ARCHIVE;
        write_file(&rigger_dir.join(archive), &[0u8; 40]);
        write_file(&rigger_dir.join(format!("{archive}-wal")), &[0u8; 4]);
        write_file(&rigger_dir.join(format!("{archive}-shm")), &[0u8; 1]);
        write_file(&rigger_dir.join(format!("{archive}.bak-1")), &[0u8; 7]);

        let (store, backups, episodes) =
            store_and_backup_bytes(rigger_dir, &rigger_dir.join(EVENT_LOG));

        assert_eq!(
            store,
            100 + 10 + 50 + 5 + 3 + 2,
            "every store file + sidecar, the relaunched driver's output and the keeper output, \
             no backups and no episode archive"
        );
        assert_eq!(
            backups,
            200 + 20 + 7,
            "every .bak- file, a backup of the episode archive included, no live store files"
        );
        assert_eq!(
            episodes,
            40 + 4 + 1,
            "the episode archive with its -wal and -shm, outside the store total and no backup"
        );
    }

    #[test]
    fn store_and_backup_bytes_is_zero_on_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let totals = store_and_backup_bytes(&missing, &missing.join(EVENT_LOG));
        assert_eq!(totals, (0, 0, 0));
    }

    /// THE FOOTPRINT OF A CLONE ON ANOTHER RECORD (spec 215): given a clone's own files and a record
    /// that lies elsewhere, among files that are not its own, then the record, its archive and their
    /// backups are counted with the clone's, and nothing else of that directory.
    #[test]
    fn store_and_backup_bytes_counts_a_record_that_lies_elsewhere_with_the_clones_own_files() {
        let (dir, shared) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let archive = rigger::retention::EPISODE_ARCHIVE;
        write_file(&dir.path().join("graph.db"), &[0u8; 50]);
        for (name, bytes) in [
            (EVENT_LOG.to_string(), 100),
            (format!("{EVENT_LOG}-wal"), 10),
            (format!("{EVENT_LOG}.bak-1"), 200),
            (archive.to_string(), 40),
            ("graph.db".to_string(), 1000),
            ("notes.bak".to_string(), 2000),
        ] {
            write_file(&shared.path().join(name), &vec![0u8; bytes]);
        }

        let totals = store_and_backup_bytes(dir.path(), &shared.path().join(EVENT_LOG));

        assert_eq!(totals, (50 + 100 + 10, 200, 40));
    }

    #[test]
    fn scratch_footprint_totals_every_entry_and_dead_only_the_non_live_share() {
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path();
        write_file(
            &scratch.join("rigger-wt-unit-live").join("a.txt"),
            &[0u8; 10],
        );
        write_file(
            &scratch.join("rigger-wt-unit-dead").join("b.txt"),
            &[0u8; 40],
        );
        write_file(
            &scratch.join("cargo-target-unit-live").join("l.rlib"),
            &[0u8; 3],
        );
        write_file(
            &scratch.join("cargo-target-unit-dead").join("d.rlib"),
            &[0u8; 7],
        );
        // Each unit's gate scratch root (`rigger-gate-<slug>`, spec 113) counts in the
        // per-unit caches category beside its cache sibling.
        write_file(
            &scratch.join("rigger-gate-unit-live").join("rerun.list"),
            &[0u8; 20],
        );
        write_file(
            &scratch.join("rigger-gate-unit-dead").join("rerun.list"),
            &[0u8; 100],
        );
        write_file(
            &scratch.join("cargo-target").join("shared.rlib"),
            &[0u8; 900],
        );

        let live = slugs(["unit-live"]);
        let dead = slugs(["unit-dead"]);
        let (worktrees, unit_caches, build_cache) =
            scratch_footprint(scratch.to_str().unwrap(), scratch, &live, &dead);

        assert_eq!(worktrees.total_bytes, 10 + 40, "live + dead worktree bytes");
        assert_eq!(worktrees.dead_bytes, 40, "only the dead unit's worktree");
        assert_eq!(
            unit_caches.total_bytes,
            3 + 7 + 20 + 100,
            "live + dead per-unit cache and gate scratch root bytes"
        );
        assert_eq!(
            unit_caches.dead_bytes,
            7 + 100,
            "only the dead unit's cache and gate scratch root"
        );
        let mut reclaimable: Vec<PathBuf> = unit_caches
            .reclaimable
            .iter()
            .map(|e| e.path.clone())
            .collect();
        reclaimable.sort();
        assert_eq!(
            reclaimable,
            vec![
                scratch.join("cargo-target-unit-dead"),
                scratch.join("rigger-gate-unit-dead"),
            ],
            "the reclaimable list holds the dead unit's cache and gate scratch root, never the live one's"
        );
        assert_eq!(build_cache.total_bytes, 900);
        assert_eq!(
            build_cache.dead_bytes, 900,
            "a pure shared cache is always fully reclaimable"
        );
        assert_eq!(build_cache.reclaim_hint, Some("rigger reset --build-cache"));
    }

    #[test]
    fn footprint_report_measures_every_category_on_a_seeded_fixture_tree() {
        // Mirrors the Done-when text verbatim: "on a fixture tree with seeded category
        // sizes, [rigger validate] reports each category's total".
        let root = tempfile::tempdir().unwrap();
        let rigger_dir = root.path().join(".rigger");
        write_file(&rigger_dir.join("events.db"), &[0u8; 100]);
        write_file(&rigger_dir.join("events.db.bak-1"), &[0u8; 30]);
        let archive = rigger::retention::EPISODE_ARCHIVE;
        write_file(&rigger_dir.join(archive), &[0u8; 60]);
        write_file(&rigger_dir.join(format!("{archive}-wal")), &[0u8; 6]);
        let memo = rigger_store::code::Store::new(root.path()).memo_dir();
        write_file(&memo.join("a.facts"), &[0u8; 25]);

        let scratch = root.path().join("scratch");
        write_file(&scratch.join("rigger-wt-unit-dead").join("x"), &[0u8; 40]);
        write_file(&scratch.join("cargo-target").join("x"), &[0u8; 900]);
        // A well-formed <run>/<spawn> container - the real shape `spawn_scratch_path` creates.
        write_file(
            &scratch
                .join("agent-scratch")
                .join("run-1")
                .join("spawn-1")
                .join("x"),
            &[0u8; 12],
        );
        // A top-level AD-HOC dir with no run/spawn nesting - a bare file sits directly
        // inside it, exactly like a leaked `CARGO_TARGET_DIR` pointed straight under
        // `agent-scratch` (spec 77 criterion 6's own added Done-when clause).
        write_file(
            &scratch.join("agent-scratch").join("u-target").join("y"),
            &[0u8; 5],
        );

        let categories = footprint_report(
            &StoreLocation::at(rigger_dir.clone()),
            &scratch,
            &slugs([]),
            &slugs(["unit-dead"]),
            None,
            &slugs([]),
            &critique::LiveCritiques::Named(slugs([])),
        );

        assert_eq!(
            categories.len(),
            9,
            "the six Design-named categories plus 'unowned agent scratch', 'code facts memo' and \
             'episode archive', no more no less"
        );
        let by_name = |n: &str| categories.iter().find(|c| c.name == n).unwrap().clone();
        assert_eq!(by_name("store").total_bytes, 100);
        let episodes = by_name("episode archive");
        assert_eq!(
            (
                episodes.total_bytes,
                episodes.dead_bytes,
                episodes.reclaim_hint
            ),
            (60 + 6, 0, None),
            "the archive and its write-ahead log, with no dead bytes and no reclaim hint"
        );
        assert_eq!(episodes.reclaimable.len(), 0);
        assert_eq!(by_name("code facts memo").total_bytes, 25);
        assert_eq!(by_name("code facts memo").dead_bytes, 0);
        assert_eq!(by_name("backups").total_bytes, 30);
        assert_eq!(by_name("shared build cache").total_bytes, 900);
        assert_eq!(by_name("worktrees").total_bytes, 40);
        assert_eq!(by_name("worktrees").dead_bytes, 40);
        assert_eq!(by_name("per-unit caches").total_bytes, 0);
        assert_eq!(
            by_name("registered scratch roots").total_bytes,
            12,
            "the well-formed agent-scratch container alone - the ad-hoc dir's bytes are \
             excluded"
        );
        assert_eq!(
            by_name("unowned agent scratch").total_bytes,
            5,
            "the ad-hoc dir's bytes, reported on its own"
        );
        assert_eq!(by_name("unowned agent scratch").dead_bytes, 5);
    }

    /// Write `n` bytes at `probe-repo/<file>` inside the spawn leaf `spawn_leaf` of the run
    /// subdir `run_leaf` under `scratch`'s `agent-scratch` - the real
    /// `agent-scratch/<run-id>/<spawn-id>` nesting [`crate::driver::replay::spawn_scratch_path`]
    /// creates.
    fn seed_agent_scratch_leaf(
        scratch: &Path,
        run_leaf: &str,
        spawn_leaf: &str,
        file: &str,
        n: usize,
    ) {
        write_file(
            &scratch
                .join("agent-scratch")
                .join(run_leaf)
                .join(spawn_leaf)
                .join("probe-repo")
                .join(file),
            &vec![0u8; n],
        );
    }

    /// [`footprint_report`] over `scratch` with no unit liveness, `run_leaf` as the current
    /// run's subdir and `live_leaf` its one live spawn leaf.
    fn spawn_scoped_footprint(
        root: &Path,
        scratch: &Path,
        run_leaf: &str,
        live_leaf: &str,
    ) -> Vec<FootprintCategory> {
        footprint_report(
            &StoreLocation::at(root.join(RIGGER_DIR)),
            scratch,
            &slugs([]),
            &slugs([]),
            Some(run_leaf),
            &slugs([live_leaf]),
            &critique::LiveCritiques::Named(slugs([])),
        )
    }

    /// The category named `name` in `categories`.
    fn category<'a>(categories: &'a [FootprintCategory], name: &str) -> &'a FootprintCategory {
        categories.iter().find(|c| c.name == name).unwrap()
    }

    /// Seed one LIVE spawn's agent scratch and one DEAD spawn's, each `(run id, spawn id,
    /// bytes)`, where the live spawn's run is the current run and its spawn the one live leaf;
    /// assert "registered scratch roots" totals both and counts only the dead one dead (`why`
    /// names the case), and return every category.
    fn registered_scratch_roots_with(
        live: (&str, &str, usize),
        dead: (&str, &str, usize),
        why: &str,
    ) -> Vec<FootprintCategory> {
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        let leaf = |id: &str| rigger::liveness::marker_filename(id).unwrap();
        let (live_run, live_spawn) = (leaf(live.0), leaf(live.1));
        seed_agent_scratch_leaf(&scratch, &live_run, &live_spawn, "live", live.2);
        seed_agent_scratch_leaf(&scratch, &leaf(dead.0), &leaf(dead.1), "dead", dead.2);

        let categories = spawn_scoped_footprint(root.path(), &scratch, &live_run, &live_spawn);
        let cat = category(&categories, "registered scratch roots");
        assert_eq!(
            cat.total_bytes,
            (live.2 + dead.2) as u64,
            "every byte, live and dead"
        );
        assert_eq!(cat.dead_bytes, dead.2 as u64, "{why}");
        categories
    }

    #[test]
    fn footprint_report_flags_registered_scratch_roots_dead_share_and_spares_a_live_spawn() {
        // adj-u77c6-verdict-reject-unflaggable-highest-stakes-category: the ONE category
        // the spec 77 Problem statement names as the worst observed leak must be able to
        // flag a dead-share breach like every other reclaimable category - mirrors
        // `footprint_advisories_flags_a_category_whose_dead_share_reaches_the_threshold`
        // for THIS category, over the real `agent-scratch/<run-id>/<spawn-id>` nesting
        // ([`crate::driver::replay::spawn_scratch_path`]'s own doc comment), not a
        // synthetic flat fixture. The DEAD spawn shares the live one's run but has no result
        // recorded and is not in the live set (a hung, never-retried spawn: nothing has
        // reclaimed it, and nothing else will until a real `rigger result` names it).
        let categories = registered_scratch_roots_with(
            ("r1", "u-live/implementer#0", 10),
            ("r1", "u-dead/implementer#0", 90),
            "only the dead spawn's leaf - the live spawn's is spared",
        );
        assert_eq!(
            category(&categories, "registered scratch roots").reclaim_hint,
            Some(FOOTPRINT_RECLAIM_HINT_SPAWN_SCOPED)
        );

        let advisories = footprint_advisories(&categories);
        assert!(
            advisories
                .iter()
                .any(|a| a.contains("registered scratch roots is 90% dead")),
            "advisories: {advisories:?}"
        );
    }

    /// `sdet-u77c6r2-cross-run-leaf-collision-hides-the-highest-stakes-orphan` /
    /// `adj-u77c6r2-verdict-reject-cross-run-leaf-collision`: round 2's fix classified a
    /// spawn leaf live-vs-dead by LEAF NAME ALONE, never by (run_id, leaf) - so the moment a
    /// LATER run re-proposes the SAME unit/spawn id as an EARLIER, abandoned run (the routine
    /// self-hosting pattern: a killed run followed by a fresh run that reuses the identical
    /// unit-title slug), the earlier run's own orphaned `agent-scratch` tree is silently
    /// spared merely because its leaf name coincides with the current run's live spawn - the
    /// exact killed-run-then-rerun shape the round-1 reject exists to prevent. This test
    /// seeds TWO run-id subdirs sharing the IDENTICAL spawn leaf name: one an orphan under an
    /// ABANDONED prior run, the other a genuinely live spawn under the CURRENT run.
    #[test]
    fn footprint_report_keys_agent_scratch_liveness_by_run_id_and_leaf_not_leaf_name_alone() {
        registered_scratch_roots_with(
            ("r-current", "u77c6/implementer#2", 5),
            ("r-old-abandoned", "u77c6/implementer#2", 500),
            "the OLD, abandoned run's orphan under a DIFFERENT run-id subdir must count \
             dead even though its spawn leaf name is identical to the current run's live \
             spawn - classification must key off (run_id, leaf), never leaf name alone",
        );
    }

    #[test]
    fn looks_like_run_container_true_when_every_direct_child_is_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("spawn-a")).unwrap();
        std::fs::create_dir_all(dir.path().join("spawn-b")).unwrap();
        assert!(looks_like_run_container(dir.path()));
    }

    #[test]
    fn looks_like_run_container_false_when_a_direct_child_is_a_bare_file() {
        // A leaked CARGO_TARGET_DIR always holds at least one bare file at its own root
        // (cargo's CACHEDIR.TAG / .rustc_info.json) - the exact signal that tells it apart
        // from a real run-id container, whose direct children are only ever spawn-id dirs.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("debug")).unwrap();
        write_file(&dir.path().join("CACHEDIR.TAG"), &[0u8; 3]);
        assert!(!looks_like_run_container(dir.path()));
    }

    #[test]
    fn looks_like_run_container_is_true_on_an_empty_or_missing_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            looks_like_run_container(&dir.path().join("does-not-exist")),
            "unreadable reads as well-formed - nothing to misclassify"
        );
        std::fs::create_dir_all(dir.path().join("empty")).unwrap();
        assert!(looks_like_run_container(&dir.path().join("empty")));
    }

    #[test]
    fn classify_agent_scratch_separates_a_bare_top_level_file_from_a_well_formed_container() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A bare top-level FILE directly under agent-scratch: unowned by construction - no
        // run/spawn nesting can even begin at a file.
        write_file(&root.join("stray.log"), &[0u8; 7]);
        // A well-formed, DEAD (not live) run/spawn container.
        write_file(&root.join("run-1").join("spawn-1").join("x"), &[0u8; 20]);

        let (dead, ad_hoc) = classify_agent_scratch(
            root,
            None,
            &std::collections::HashSet::new(),
            &critique::LiveCritiques::Named(std::collections::HashSet::new()),
        );

        assert_eq!(
            dead,
            vec![(root.join("run-1").join("spawn-1"), 20)],
            "only the well-formed container's dead leaf"
        );
        assert_eq!(ad_hoc, vec![("stray.log".to_string(), 7)]);
    }

    #[test]
    fn footprint_report_reports_a_top_level_adhoc_agent_scratch_dir_as_its_own_category_never_folded_into_the_dead_run_bucket(
    ) {
        // spec 77 criterion 6 Done-when: "a top-level ad-hoc dir directly under
        // agent-scratch (no run/spawn owner) is reported as its own recognized-residue
        // category with a reclaim command, never folded into a dead-run bucket" - the exact
        // defect the AGENT SCRATCH IS SPAWN-OWNED Design bullet names by example
        // (`agent-scratch/u77c4-target`, a CARGO_TARGET_DIR an agent pointed directly under
        // `agent-scratch` instead of through the `rigger_scratch` tool's own <run>/<spawn>
        // container).
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");

        let run_leaf = rigger::liveness::marker_filename("r1").unwrap();
        let live_leaf = rigger::liveness::marker_filename("u-live/implementer#0").unwrap();

        // A well-formed, LIVE spawn's own container - must stay spared, and counted ONLY in
        // "registered scratch roots".
        seed_agent_scratch_leaf(&scratch, &run_leaf, &live_leaf, "x", 10);
        // The ad-hoc, unowned dir: a bare file sits directly inside it - no run/spawn
        // nesting at all.
        write_file(
            &scratch
                .join("agent-scratch")
                .join("u77c4-target")
                .join("CACHEDIR.TAG"),
            &[0u8; 500],
        );

        let categories = spawn_scoped_footprint(root.path(), &scratch, &run_leaf, &live_leaf);

        let scratch_roots = category(&categories, "registered scratch roots");
        assert_eq!(
            scratch_roots.total_bytes, 10,
            "the ad-hoc dir's bytes must NOT appear here"
        );
        assert_eq!(
            scratch_roots.dead_bytes, 0,
            "the live spawn's own container is spared, and the ad-hoc bytes never land in \
             this dead-run bucket either"
        );

        let unowned = category(&categories, "unowned agent scratch");
        assert_eq!(unowned.total_bytes, 500);
        assert_eq!(
            unowned.dead_bytes, 500,
            "no run or spawn owns it, so it is fully reclaimable"
        );
        assert!(unowned.reclaim_hint.is_some(), "its own reclaim command");

        let advisories = footprint_advisories(&categories);
        assert!(
            advisories
                .iter()
                .any(|a| a.contains("unowned agent scratch is 100% dead")),
            "advisories: {advisories:?}"
        );
    }

    #[test]
    fn footprint_advisories_flags_a_category_whose_dead_share_reaches_the_threshold() {
        let categories = vec![FootprintCategory {
            name: "shared build cache",
            total_bytes: 1000,
            dead_bytes: 1000,
            reclaim_hint: Some("rigger reset --build-cache"),
            reclaimable: Vec::new(),
        }];
        let advisories = footprint_advisories(&categories);
        assert_eq!(advisories.len(), 1);
        assert!(advisories[0].contains("shared build cache is 100% dead"));
        assert!(advisories[0].contains("rigger reset --build-cache"));
    }

    /// Gap 96, ONE ACCOUNTING, ONE REAPER: every dead class `rigger reset --build-cache`
    /// reclaims names that verb in its validate advisory, so the advisory and the reaper can
    /// never disagree about what reclaims the bytes it reports.
    #[test]
    fn footprint_advisories_name_reset_build_cache_for_every_class_it_reclaims() {
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        write_file(&scratch.join("cargo-target-gone").join("a"), &[0u8; 10]);
        let leaf = scratch
            .join("agent-scratch")
            .join("run-gone")
            .join("spawn-gone");
        write_file(&leaf.join("b"), &[0u8; 10]);
        write_file(
            &scratch.join("agent-scratch").join("adhoc").join("c"),
            &[0u8; 10],
        );
        let none = std::collections::HashSet::new();
        let categories = footprint_report(
            &StoreLocation::at(root.path().join(RIGGER_DIR)),
            &scratch,
            &none,
            &none,
            None,
            &none,
            &critique::LiveCritiques::Named(none.clone()),
        );
        let advisories = footprint_advisories(&categories);
        for name in [
            "per-unit caches",
            "registered scratch roots",
            "unowned agent scratch",
        ] {
            let line = advisories
                .iter()
                .find(|a| a.contains(&format!("{name} is 100% dead")))
                .unwrap_or_else(|| panic!("no advisory for {name}: {advisories:?}"));
            assert!(
                line.contains("`rigger reset --build-cache`"),
                "the advisory names the verb that reclaims it: {line}"
            );
        }
    }

    /// One unit-scoped category `name` of `total_bytes`, `dead_bytes` of them dead, draws no
    /// footprint advisory.
    fn assert_hinted_category_is_silent(name: &'static str, total_bytes: u64, dead_bytes: u64) {
        let categories = vec![FootprintCategory {
            name,
            total_bytes,
            dead_bytes,
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_UNIT_SCOPED),
            reclaimable: Vec::new(),
        }];
        assert!(footprint_advisories(&categories).is_empty());
    }

    rigger::test_cases! {
        /// 10% dead, below FOOTPRINT_DEAD_SHARE_THRESHOLD_PCT (50).
        footprint_advisories_is_silent_below_the_threshold: assert_hinted_category_is_silent("per-unit caches", 1000, 100);
    }

    #[test]
    fn footprint_advisories_flags_a_category_exactly_at_the_threshold_boundary() {
        // The Design/doc text says "reaches" the threshold, not "exceeds" it - so the exact
        // boundary value itself (50%, not 49% or 51%) must still warn. Distinguishes `<`
        // from `<=` in the comparison, unlike the 100%-dead fixture above.
        let categories = vec![FootprintCategory {
            name: "per-unit caches",
            total_bytes: 1000,
            dead_bytes: 500, // exactly FOOTPRINT_DEAD_SHARE_THRESHOLD_PCT (50%), not above it
            reclaim_hint: Some(FOOTPRINT_RECLAIM_HINT_UNIT_SCOPED),
            reclaimable: Vec::new(),
        }];
        let advisories = footprint_advisories(&categories);
        assert_eq!(
            advisories.len(),
            1,
            "dead share exactly AT the threshold must still warn, not stay silent"
        );
        assert!(advisories[0].contains("per-unit caches is 50% dead"));
    }

    #[test]
    fn footprint_advisories_never_flags_a_category_with_no_reclaim_command() {
        // store/backups: spec 77 Global Constraint 4, never auto-deleted, reported only -
        // even a 100%-dead-looking category must stay silent when it carries no hint.
        let categories = vec![FootprintCategory {
            name: "backups",
            total_bytes: 1_000_000,
            dead_bytes: 1_000_000,
            reclaim_hint: None,
            reclaimable: Vec::new(),
        }];
        assert!(footprint_advisories(&categories).is_empty());
    }

    rigger::test_cases! {
        footprint_advisories_is_silent_on_an_empty_category: assert_hinted_category_is_silent("worktrees", 0, 0);
    }

    #[test]
    fn the_stores_owning_root_wins_over_the_git_toplevel() {
        // The doc comment's stated precedence: the STORE's owning root (found by the
        // `.rigger`-holding walk-up) wins over the git top-level when the two differ - the
        // store lives in `child`, one level below the git root `grandparent`, so a fixture
        // where both resolve to the SAME directory could not tell the two branches apart
        // (and could not distinguish the real function from the `.filter` predicate flipped
        // to keep only the EMPTY case, since git_repo_at's non-empty fallback would then
        // coincidentally match too).
        let dir = tempfile::tempdir().unwrap();
        let grandparent = dir.path();
        git_init_quiet(grandparent);
        let child = grandparent.join("child");
        plant_store(&child);
        let deep = child.join("src").join("deep");
        std::fs::create_dir_all(&deep).unwrap();

        let dir = walk_stores_in(&Site::of(&deep)).unwrap().dir.unwrap();
        assert_eq!(
            StoreLocation::at(dir).repo_root(),
            child.to_string_lossy().into_owned(),
            "must resolve to the store's own root (child), not the outer git toplevel \
             (grandparent) - proving the store-root branch actually wins over the fallback"
        );
    }

    // ---- spec 34 (criterion 2): the orphan-sweep backstop reclaim seam --------------

    #[test]
    fn reclaim_orphan_scratch_removes_non_live_owned_scratch_and_spares_live_and_shared_areas() {
        // spec 34 (criterion 2): the ORPHAN-SWEEP reclaims every scratch entry no LIVE unit of
        // the current run owns - a prior run's stranded worktree/cache, or a `cargo-target-<slug>`
        // an agent wrote outside its assigned path - keyed on the SAME liveness-ownership
        // predicate the residue report reads. The never-delete-live-owned rail (spec 34 Global
        // Constraint): a LIVE unit's worktree/cache is spared, proving the sweep can never remove
        // scratch a live spawn/run owns; the shared live-spawn areas (`agent-scratch`,
        // `agent-live`, the bare `cargo-target` a live spawn builds into) are spared too.
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path();

        // A LIVE unit (`rigger/u/live-unit`, non-terminal) owns a worktree + per-unit cache.
        write_file(
            &scratch.join("rigger-wt-live-unit").join("keep.txt"),
            &[0u8; 8],
        );
        write_file(
            &scratch.join("cargo-target-live-unit").join("live.rlib"),
            &[0u8; 8],
        );
        // A DEAD (terminal) unit's stranded worktree + per-unit cache - residue.
        write_file(
            &scratch.join("rigger-wt-dead-unit").join("stale.txt"),
            &[0u8; 8],
        );
        write_file(
            &scratch.join("cargo-target-dead-unit").join("dead.rlib"),
            &[0u8; 8],
        );
        // Each unit's gate scratch root (`rigger-gate-<slug>`, spec 113) is a per-unit cache
        // like its `cargo-target-<slug>` sibling: the live unit's spared, the dead one's
        // reclaimed. A directory of another prefix matches no arm and stays.
        write_file(
            &scratch.join("rigger-gate-live-unit").join("rerun.list"),
            &[0u8; 8],
        );
        write_file(
            &scratch.join("rigger-gate-dead-unit").join("rerun.list"),
            &[0u8; 8],
        );
        write_file(
            &scratch.join("mutation-tool-dead-unit").join("rerun.list"),
            &[0u8; 8],
        );
        // An ad-hoc `cargo-target-<slug>` an agent wrote outside its assigned path (no live
        // owner) - the unbounded per-agent build-cache leak spec 34 names.
        write_file(
            &scratch.join("cargo-target-adhoc-x1").join("junk.rlib"),
            &[0u8; 8],
        );
        // A prior run's killed-process leftover worktree (no live unit) - residue.
        write_file(
            &scratch
                .join("rigger-wt-old-run-deadbeef")
                .join("leftover.txt"),
            &[0u8; 8],
        );
        // The shared live-spawn areas a running spawn is still using - MUST be spared.
        write_file(
            &scratch
                .join("agent-scratch")
                .join("probe")
                .join("Cargo.toml"),
            b"[package]",
        );
        write_file(&scratch.join("agent-live").join("run").join("marker"), b"");
        write_file(&scratch.join("cargo-target").join("shared.rlib"), &[0u8; 8]);

        let run_units = RunUnits {
            live_branches: slugs(["rigger/u/live-unit"]),
            dead_slugs: slugs(["dead-unit"]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        // The worktree dirs here are registered with no repository, so git refuses each as not a
        // working tree, the one refusal the sweep answers by removing the dir.
        let repo_dir = tempfile::tempdir().unwrap();
        init_committed_repo(repo_dir.path(), "README.md", "seed\n");
        let repo = repo_dir.path().to_str().unwrap();
        let removed = reclaim_orphan_scratch(
            repo,
            scratch.to_str().unwrap(),
            &run_units,
            &std::collections::HashSet::new(),
            &mut |_| {},
        );
        assert_eq!(
            removed, 5,
            "exactly the five non-live-owned entries are reclaimed"
        );
        assert!(
            scratch.join("rigger-gate-live-unit").exists(),
            "the LIVE unit's gate scratch root is spared"
        );
        assert!(
            !scratch.join("rigger-gate-dead-unit").exists(),
            "the DEAD unit's gate scratch root is reclaimed"
        );
        assert!(
            scratch.join("mutation-tool-dead-unit").exists(),
            "a directory of another prefix matches no arm and is never reclaimed"
        );

        // Live-owned scratch: spared.
        assert!(
            scratch.join("rigger-wt-live-unit").exists(),
            "the LIVE unit's worktree is spared (keyed on liveness)"
        );
        assert!(
            scratch.join("cargo-target-live-unit").exists(),
            "the LIVE unit's per-unit build cache is in use, not residue"
        );
        // Shared live-spawn areas: spared (reclaimed by the run teardown, never this backstop).
        assert!(
            scratch.join("agent-scratch").exists(),
            "agent-scratch (in-flight worker probe/build area) is spared"
        );
        assert!(
            scratch.join("agent-live").exists(),
            "agent-live (per-spawn liveness markers) is spared"
        );
        assert!(
            scratch.join("cargo-target").exists(),
            "the bare shared cargo-target a live spawn may still build into is spared"
        );
        // Non-live-owned scratch: reclaimed.
        assert!(
            !scratch.join("rigger-wt-dead-unit").exists(),
            "the DEAD unit's worktree is reclaimed"
        );
        assert!(
            !scratch.join("cargo-target-dead-unit").exists(),
            "the DEAD unit's per-unit cache is reclaimed"
        );
        assert!(
            !scratch.join("cargo-target-adhoc-x1").exists(),
            "an ad-hoc cargo-target outside a spawn's assigned path is reclaimed"
        );
        assert!(
            !scratch.join("rigger-wt-old-run-deadbeef").exists(),
            "a prior run's leftover worktree is reclaimed"
        );

        // Idempotent: a re-run over the now-clean root reclaims nothing and errors on nothing.
        assert_eq!(
            reclaim_orphan_scratch(
                repo,
                scratch.to_str().unwrap(),
                &run_units,
                &std::collections::HashSet::new(),
                &mut |_| {},
            ),
            0,
            "the sweep is idempotent - a clean root reclaims nothing"
        );
    }

    #[test]
    fn reclaim_orphan_scratch_spares_a_non_live_worktree_that_is_still_dirty() {
        // Spec 89, criterion 1 (A HALT NEVER DISCARDS A TREE), round 2 fix: this backstop is a
        // SECOND, independent worktree-disposition authority alongside `sweep_terminal` (both
        // run from `run_cli`, before `conductor::run_serving` ever gets a chance to capture a halted
        // spawn's abandoned edit as its own `wip` commit) - so the SAME "never force-remove a
        // dirty candidate" guard `sweep_terminal_logged` now carries must apply here too, or a
        // unit's tree can still be discarded through this door alone. `reap_then_remove_worktree`
        // itself runs `git worktree remove --force`, which "also tolerates a dirty tree" (its
        // own doc comment) - i.e. force-discards it. Not-yet-live is exactly the "no spawn
        // recorded yet" shape (a store/worktree desync, or this project's very first step): the
        // worktree here is real, dirty, and NOT in `live_branches` at all.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "README.md", "seed\n");
        let repo = root.to_str().unwrap();

        let wt_dir = root.join("rigger-wt-halted-unit");
        Worktree::create(repo, wt_dir.to_str().unwrap(), "rigger/u/halted-unit", "").unwrap();
        write_file(&wt_dir.join("halted-work.txt"), b"abandoned mid-edit\n");

        let run_units = RunUnits {
            live_branches: slugs([]),
            dead_slugs: slugs([]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        // Declared (round 3 fix): this workflow's own current definition still names
        // "halted-unit" as one of its units - the signal that distinguishes it from
        // `reclaim_orphan_scratch_spares_only_a_declared_dirty_worktree` below's genuinely
        // dead, undeclared one.
        let declared_units = slugs(["rigger/u/halted-unit"]);
        let removed = reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &declared_units,
            &mut |_| {},
        );
        assert_eq!(
            removed, 0,
            "a dirty, non-live-owned, but DECLARED worktree is spared, never force-removed"
        );
        assert!(
            wt_dir.join("halted-work.txt").exists(),
            "the abandoned edit must survive the sweep untouched"
        );

        // The paired negative-space case: once the SAME worktree is clean (its work
        // committed - exactly what the halt-recovery wip commit, or an ordinary landed unit,
        // leaves behind) it is reclaimed exactly as before this fix - dirtiness, not mere
        // non-liveness, is what changed.
        run_git(&wt_dir, &["add", "-A"]);
        run_git(&wt_dir, &["commit", "-q", "-m", "resolved"]);
        let removed = reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &declared_units,
            &mut |_| {},
        );
        assert_eq!(
            removed, 1,
            "a CLEAN non-live-owned worktree is still reclaimed as before"
        );
        assert!(!wt_dir.exists(), "the clean worktree is gone");
    }

    #[test]
    fn reclaim_orphan_scratch_spares_only_a_declared_dirty_worktree() {
        // Spec 89, criterion 1, round 3 fix: the negative-space twin of the test above.
        // Dirtiness ALONE is not proof of a halted spawn - a genuinely dead, UNDECLARED branch
        // (a prior run's leftover, a hand-made fixture) that happens to also carry untracked
        // content is still reclaimed exactly as it was before this criterion, matching
        // `sweep_terminal`'s own identical `declared_units` gate.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "README.md", "seed\n");
        let repo = root.to_str().unwrap();

        let wt_dir = root.join("rigger-wt-undeclared-orphan");
        Worktree::create(
            repo,
            wt_dir.to_str().unwrap(),
            "rigger/u/undeclared-orphan",
            "",
        )
        .unwrap();
        write_file(&wt_dir.join("stray.txt"), b"unrelated debris\n");

        let run_units = RunUnits {
            live_branches: slugs([]),
            dead_slugs: slugs([]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        // Declares an UNRELATED unit only - never "undeclared-orphan".
        let declared_units = slugs(["rigger/u/halted-unit"]);
        let removed = reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &declared_units,
            &mut |_| {},
        );
        assert_eq!(
            removed, 1,
            "a dirty, non-live-owned, and UNDECLARED worktree is still reclaimed"
        );
        assert!(
            !wt_dir.exists(),
            "the undeclared, unrelated worktree is gone"
        );
    }

    /// A SPECULATION LANE IS ITS UNIT'S: the orphan sweep and `rigger validate`'s residue scan
    /// read a lane's tree (`rigger-wt-<unit>-spec<lane>`) and branch (`rigger/u/<unit>-spec<lane>`)
    /// as their unit's. A lane of a live unit, such as the tree a run held on a lane leaves in
    /// place for its release, is neither reclaimed nor named residue; a dirty lane of a unit the
    /// workflow declares is spared as the unit's own tree is, and named residue as that tree is
    /// while no run records the unit; a lane of a terminal unit is named and reclaimed, whether or
    /// not the workflow still declares the unit, since the group's outcome has passed it by.
    #[test]
    fn the_orphan_sweep_and_the_residue_scan_read_a_speculation_lane_as_its_unit() {
        /// Where the run stands with the lane's unit.
        #[derive(Clone, Copy)]
        enum Unit {
            /// In flight.
            Live,
            /// Not yet recorded.
            Unrecorded,
            /// Integrated or escalated.
            Terminal,
        }
        // Each row: where the run stands with the unit, whether the workflow declares it, whether
        // the sweep keeps the lane's tree, and whether the scan names the tree and branch residue.
        let cases = [
            ("a lane of a live unit", Unit::Live, true, true, false),
            (
                "a dirty lane of a declared unit no run records",
                Unit::Unrecorded,
                true,
                true,
                true,
            ),
            (
                "a lane of a terminal unit no longer declared",
                Unit::Terminal,
                false,
                false,
                true,
            ),
            (
                "a dirty lane of a terminal unit still declared",
                Unit::Terminal,
                true,
                false,
                true,
            ),
        ];
        for (row, unit, declared, kept, residue) in cases {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            init_committed_repo(root, "README.md", "seed\n");
            let repo = root.to_str().unwrap();
            let lane = root.join("rigger-wt-held-spec1");
            Worktree::create(repo, lane.to_str().unwrap(), "rigger/u/held-spec1", "").unwrap();
            write_file(&lane.join("refused.txt"), b"work git refused\n");
            let run_units = RunUnits {
                live_branches: match unit {
                    Unit::Live => slugs(["rigger/u/held"]),
                    _ => slugs([]),
                },
                dead_slugs: match unit {
                    Unit::Terminal => slugs(["held"]),
                    _ => slugs([]),
                },
                live_spawn_leaf_names: slugs([]),
                current_run_scratch_leaf: None,
            };
            let declared = if declared {
                slugs(["rigger/u/held"])
            } else {
                slugs([])
            };

            let report = scan_residue(
                repo,
                root,
                &live_slugs(&run_units.live_branches),
                &run_units.dead_slugs,
                &["rigger/u/held-spec1".to_string()],
                &run_units.live_branches,
            );
            let removed = reclaim_orphan_scratch(
                repo,
                root.to_str().unwrap(),
                &run_units,
                &declared,
                &mut |_| {},
            );

            assert_eq!(
                lane.join("refused.txt").exists(),
                kept,
                "{row}: reclaimed {removed}"
            );
            assert_eq!(
                report
                    .worktrees
                    .iter()
                    .any(|(name, _)| name == "rigger-wt-held-spec1"),
                residue,
                "{row}: {report:?}"
            );
            assert_eq!(
                report.branches == ["rigger/u/held-spec1"],
                residue,
                "{row}: {report:?}"
            );
        }
    }

    /// The orphan sweep keeps a tree git marks locked (a person's lock, an add git did not
    /// finish) out of its reclaim: nothing in it is reaped or removed and its registration stays,
    /// and the trees beside it are still reclaimed.
    #[test]
    fn reclaim_orphan_scratch_keeps_a_tree_git_marks_locked_and_reclaims_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        init_committed_repo(&root, "README.md", "seed\n");
        let repo = root.to_str().unwrap();
        let locked = root.join("rigger-wt-a-locked");
        let done = root.join("rigger-wt-done");
        Worktree::create(repo, locked.to_str().unwrap(), "rigger/u/a-locked", "").unwrap();
        Worktree::create(repo, done.to_str().unwrap(), "rigger/u/done", "").unwrap();
        write_file(&locked.join("work.txt"), b"a person's work\n");
        git_ok(&locked, &["add", "work.txt"]);
        git_ok(&locked, &["commit", "-q", "-m", "work"]);
        git_ok(
            &root,
            &[
                "worktree",
                "lock",
                "--reason",
                "a person's lock",
                locked.to_str().unwrap(),
            ],
        );
        let run_units = RunUnits {
            live_branches: slugs([]),
            dead_slugs: slugs(["a-locked", "done"]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        let removed = reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &std::collections::HashSet::new(),
            &mut |_| {},
        );
        assert_eq!(removed, 1, "only the tree git does not mark is reclaimed");
        assert!(
            locked.join("work.txt").exists(),
            "the tree git marks locked keeps its work"
        );
        let listed = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout);
        assert!(
            listed
                .lines()
                .any(|line| line == format!("worktree {}", locked.display())),
            "the tree git marks locked keeps its registration: {listed}"
        );
        assert!(!done.exists(), "the tree beside it is reclaimed");
    }

    /// The orphan sweep keeps a `rigger-wt-` tree git has on an item branch: a tree of an
    /// undeclared, dead slug, registered on `rigger/item/x`, keeps its uncommitted file and the
    /// process working inside it, and the one line says it stays; a dead unit's tree beside it is
    /// reclaimed as before.
    #[test]
    fn reclaim_orphan_scratch_keeps_a_tree_git_has_on_an_item_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        init_committed_repo(&root, "README.md", "seed\n");
        let repo = root.to_str().unwrap();
        let item = root.join("rigger-wt-item-orphan");
        let unit = root.join("rigger-wt-dead");
        Worktree::create(repo, item.to_str().unwrap(), "rigger/item/x", "").unwrap();
        Worktree::create(repo, unit.to_str().unwrap(), "rigger/u/dead", "").unwrap();
        write_file(&item.join("work.txt"), b"a person's work\n");
        let mut child =
            crate::test_support::OwnedChild::new(crate::test_support::sleeper_in(&item));
        let rooted = crate::test_support::wait_until(|| {
            rigger::reap::processes_rooted_under(&item)
                .iter()
                .any(|(pid, _)| *pid == child.id())
        });
        let run_units = RunUnits {
            live_branches: slugs([]),
            dead_slugs: slugs(["item-orphan", "dead"]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        let mut said = Vec::new();
        let removed = reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &std::collections::HashSet::new(),
            &mut |line| said.push(line.to_string()),
        );
        let running = matches!(child.child().try_wait(), Ok(None));

        assert!(
            rooted,
            "the child is rooted in the item tree before the sweep"
        );
        assert_eq!(
            (
                removed,
                item.join("work.txt").exists(),
                running,
                unit.exists()
            ),
            (1, true, true, false),
            "(reclaimed, the item tree's file, its child running, the unit tree); said {said:?}"
        );
        assert_eq!(said, [crate::test_support::kept_item_tree_line(&item)]);
    }

    /// The orphan sweep's removal never answers a refusal from git by removing the dir another
    /// way: a tree git tracks goes through git, a dir git never tracked goes off disk, and a tree
    /// git marks locked or prunable, a tree another repository registers, and a tree git lists
    /// but refuses to remove, keep their work and their registration.
    #[test]
    fn reap_then_remove_worktree_removes_off_disk_only_a_dir_git_registers_nothing_at() {
        // Each row: the case, what is done to the dir (answering the repository whose list names
        // the tree while it is kept), and whether its work is kept.
        type Row = (&'static str, fn(&str, &Path) -> PathBuf, bool);
        let rows: [Row; 6] = [
            (
                "a dir git never tracked",
                |repo, dir| {
                    write_file(&dir.join("work.txt"), b"work\n");
                    PathBuf::from(repo)
                },
                false,
            ),
            (
                "a tree git tracks",
                |repo, dir| {
                    add_tree(repo, dir);
                    PathBuf::from(repo)
                },
                false,
            ),
            (
                "a tree git marks prunable, its dir still there",
                |repo, dir| {
                    add_tree(repo, dir);
                    std::fs::remove_file(dir.join(".git")).unwrap();
                    PathBuf::from(repo)
                },
                true,
            ),
            (
                "a tree git marks locked",
                |repo, dir| {
                    add_tree(repo, dir);
                    let at = dir.to_str().unwrap();
                    git_ok(
                        repo,
                        &["worktree", "lock", "--reason", "a person's lock", at],
                    );
                    PathBuf::from(repo)
                },
                true,
            ),
            (
                "a tree another repository registers",
                |repo, dir| {
                    let other = Path::new(repo).join("other-repo");
                    std::fs::create_dir_all(&other).unwrap();
                    init_committed_repo(&other, "README.md", "seed\n");
                    add_tree(other.to_str().unwrap(), dir);
                    other
                },
                true,
            ),
            (
                "a tree git lists but refuses",
                |repo, dir| {
                    add_tree(repo, dir);
                    let other = Path::new(repo).join("rigger-wt-other");
                    let at = other.to_str().unwrap();
                    Worktree::create(repo, at, "rigger/u/other", "").unwrap();
                    let admin = run_git(&other, &["rev-parse", "--absolute-git-dir"]);
                    let admin = String::from_utf8_lossy(&admin.stdout);
                    write_file(
                        &dir.join(".git"),
                        format!("gitdir: {}\n", admin.trim_end()).as_bytes(),
                    );
                    PathBuf::from(repo)
                },
                true,
            ),
        ];
        let mut violations = Vec::new();
        for (row, plant, kept) in rows {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            init_committed_repo(&root, "README.md", "seed\n");
            let repo = root.to_str().unwrap();
            let dir = root.join("rigger-wt-unit");
            let registers = plant(repo, &dir);
            let removed = reap_then_remove_worktree(repo, &dir, &root);
            if removed.is_ok() == kept {
                violations.push(format!("{row}: the removal answers {removed:?}"));
            }
            if dir.join("work.txt").exists() != kept {
                violations.push(format!("{row}: its work is kept: {}", !kept));
            }
            let listed = run_git(&registers, &["worktree", "list", "--porcelain"]);
            let listed = String::from_utf8_lossy(&listed.stdout)
                .lines()
                .any(|line| line == format!("worktree {}", dir.display()));
            if listed != kept {
                violations.push(format!("{row}: its registration is kept: {listed}"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// Add a tree on the unit branch `rigger/u/unit` of `repo` at `dir`, holding work in
    /// `work.txt`.
    fn add_tree(repo: &str, dir: &Path) {
        Worktree::create(repo, dir.to_str().unwrap(), "rigger/u/unit", "").unwrap();
        write_file(&dir.join("work.txt"), b"work\n");
    }

    /// The orphan sweep keeps the scratch siblings of a tree git marks (its build caches, its
    /// store fence, its review cache and its gate scratch root) as it keeps the tree, the rule
    /// the terminal sweep keeps them by, and still reclaims the siblings of a tree git does not
    /// mark.
    #[test]
    fn reclaim_orphan_scratch_keeps_the_siblings_of_a_tree_git_marks() {
        // Each row: the unit's slug, what is done to its tree, and whether its siblings are kept.
        type Row = (&'static str, fn(&str, &Path), bool);
        let rows: [Row; 3] = [
            (
                "a-locked",
                |repo, dir| {
                    let at = dir.to_str().unwrap();
                    git_ok(
                        repo,
                        &["worktree", "lock", "--reason", "a person's lock", at],
                    );
                },
                true,
            ),
            (
                "a-prunable",
                |_, dir| std::fs::remove_file(dir.join(".git")).unwrap(),
                true,
            ),
            ("done", |_, _| {}, false),
        ];
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        init_committed_repo(&root, "README.md", "seed\n");
        let repo = root.to_str().unwrap();
        let siblings = |slug: &str| {
            [
                format!("cargo-target-{slug}"),
                format!("cargo-target-{slug}-store-fence"),
                format!("review-target-{slug}"),
                format!("rigger-gate-{slug}"),
            ]
            .map(|name| root.join(name))
        };
        for (slug, mark, _) in rows {
            let dir = root.join(format!("rigger-wt-{slug}"));
            Worktree::create(repo, dir.to_str().unwrap(), &format!("rigger/u/{slug}"), "").unwrap();
            for sibling in siblings(slug) {
                write_file(&sibling.join("kept.txt"), b"build\n");
            }
            mark(repo, &dir);
        }
        let run_units = RunUnits {
            live_branches: slugs([]),
            dead_slugs: slugs(["a-locked", "a-prunable", "done"]),
            live_spawn_leaf_names: slugs([]),
            current_run_scratch_leaf: None,
        };
        reclaim_orphan_scratch(
            repo,
            root.to_str().unwrap(),
            &run_units,
            &std::collections::HashSet::new(),
            &mut |_| {},
        );
        let violations: Vec<String> = rows
            .iter()
            .flat_map(|&(slug, _, kept)| {
                siblings(slug)
                    .into_iter()
                    .filter(move |sibling| sibling.join("kept.txt").exists() != kept)
                    .map(move |sibling| format!("{slug}: {} is kept: {}", sibling.display(), !kept))
            })
            .collect();
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    #[test]
    fn reclaim_orphan_scratch_reaps_a_stray_build_cache_tombstone_unconditionally() {
        // spec 77 criterion 5 (BOUNDED SHARED CACHE), Design: "a failed tombstone delete
        // leaves an ENUMERABLE residue shape the orphan sweep reaps unconditionally -
        // correct precisely because nothing can ever want it back". A tombstone
        // (`reclaim_shared_build_cache`'s own rename target) is never referenced by path
        // again once the rename lands, so - unlike every other entry this sweep classifies -
        // it needs NO liveness check at all: it is reaped every time, regardless of any
        // `RunUnits` liveness state.
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path();
        let tombstone = scratch.join("cargo-target.tombstone-12345-67890");
        write_file(&tombstone.join("stranded.rlib"), &[0u8; 16]);
        // The LIVE bare cache must still be spared alongside it - the tombstone shape is a
        // distinct, disjoint name (a `.tombstone-` suffix), never confused with the live
        // cache's own bare name.
        write_file(&scratch.join("cargo-target").join("live.rlib"), &[0u8; 8]);

        let run_units = RunUnits::default();
        let removed = reclaim_orphan_scratch(
            "",
            scratch.to_str().unwrap(),
            &run_units,
            &std::collections::HashSet::new(),
            &mut |_| {},
        );
        assert_eq!(removed, 1, "exactly the one stray tombstone is reclaimed");
        assert!(!tombstone.exists(), "the stray tombstone must be reaped");
        assert!(
            scratch.join("cargo-target").exists(),
            "the live bare cache must be spared - its name is disjoint from the tombstone shape"
        );
    }

    // ---- store-open hardening: walk up to an existing store, never fabricate one ----

    #[test]
    fn the_store_walk_returns_the_dir_that_holds_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        plant_store(root);
        assert_eq!(
            walk_stores_in(&Site::of(root)).unwrap().dir,
            Some(root.join(RIGGER_DIR))
        );
    }

    #[test]
    fn the_store_walk_walks_up_from_a_subdirectory() {
        // A courier run from a SUBDIR of the project root still resolves the root's
        // store. The root is a git repo: the walk is bounded at the main-repo root, so
        // only git-governed ancestry is walkable (adv9-walkup-cross-project).
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        plant_store(root);
        let sub = root.join("src").join("deep");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(
            walk_stores_in(&Site::of(&sub)).unwrap().dir,
            Some(root.join(RIGGER_DIR))
        );
    }

    /// Plant a rigger store (`.rigger/events.db`) under `dir`.
    fn plant_store(dir: &Path) {
        std::fs::create_dir_all(dir.join(RIGGER_DIR)).unwrap();
        std::fs::File::create(dir.join(RIGGER_DIR).join("events.db")).unwrap();
    }

    /// `git worktree add` a new `branch` worktree of the repo at `root`, at `worktree`.
    fn add_worktree(root: &Path, worktree: &Path, branch: &str) {
        let worktree = worktree.to_str().unwrap();
        git_ok(root, &["worktree", "add", "-q", worktree, "-b", branch]);
    }

    #[test]
    fn the_store_walk_never_escapes_the_repo_into_a_parent_store() {
        // adv9-walkup-cross-project: a courier in a storeless NESTED repo (an
        // agent-scratch probe under the parent's .rigger/tmp, say) must NOT bind to the
        // parent project's store - that writes into a foreign run stream. The walk stops
        // at the nested repo's own root. And with no git context at all there is no
        // sanctioned walk: only the start dir itself counts.
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        git_init_quiet(parent);
        plant_store(parent);

        // A nested, storeless git repo below the parent (not a linked worktree).
        let nested = parent
            .join(".rigger")
            .join("tmp")
            .join("agent-scratch")
            .join("probe");
        std::fs::create_dir_all(&nested).unwrap();
        git_init_quiet(&nested);
        assert_eq!(
            walk_stores_in(&Site::of(&nested)).unwrap().dir,
            None,
            "a storeless nested repo must refuse, never bind the parent's store"
        );

        // No git context: no walk-up at all (a store AT the start dir still counts).
        let bare = tempfile::tempdir().unwrap();
        let sub = bare.path().join("deep");
        std::fs::create_dir_all(&sub).unwrap();
        plant_store(bare.path());
        assert_eq!(
            walk_stores_in(&Site::of(&sub)).unwrap().dir,
            None,
            "without a git scope the walk is unsanctioned"
        );
    }

    /// The store the walk from `start` (a path inside a storeless repository below a directory
    /// holding a store) binds.
    fn walked_from_inside_a_storeless_repository(start: &str) -> Option<PathBuf> {
        let dir = tempfile::tempdir().unwrap();
        plant_store(dir.path());
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(start)).unwrap();
        git_init_quiet(&repo);
        walk_stores_in(&Site::of(&repo.join(start))).unwrap().dir
    }

    // GIVEN a store above a storeless repository, WHEN the walk starts anywhere inside the
    // repository, THEN it binds none: the repository's root bounds the climb wherever it starts.
    rigger::test_cases! {
        the_walk_from_a_repository_top_never_climbs_above_it:
            assert_eq!(walked_from_inside_a_storeless_repository(""), None);
        the_walk_from_a_subdirectory_never_climbs_above_its_repository:
            assert_eq!(walked_from_inside_a_storeless_repository("src"), None);
        the_walk_from_a_deep_subdirectory_never_climbs_above_its_repository:
            assert_eq!(walked_from_inside_a_storeless_repository("crate/src/deep"), None);
    }

    #[test]
    fn reap_then_remove_dir_reaps_processes_rooted_inside_then_removes_the_dir() {
        // spec 23: the run's scratch-area reclaim (`reclaim_run_scratch`, through
        // `remove_agent_area_entries`) reaps every process rooted in a scratch dir BEFORE
        // removing it, so a build or tool a worker left running under
        // agent-scratch does not outlive the deleted dir. A process rooted OUTSIDE the swept dir
        // is untouched (the safety boundary). The inside child IGNORES SIGTERM, so only the
        // SIGKILL escalation can reap it - exercising the full SIGTERM-then-SIGKILL mechanism at
        // this second teardown point (the first is Worktree::remove). `reap_then_remove_dir`
        // requires the swept dir to be strictly under the given `authorized_root` (here, the
        // `.rigger/tmp` its production caller resolves it under), so the fixture sweeps
        // `.rigger/tmp/agent-scratch` itself; in production `remove_agent_area_entries` sweeps
        // each entry inside that dir under the same root.
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        git_init_quiet(&root_path);
        let scratch_root = root_path.join(".rigger").join("tmp");
        let swept = scratch_root.join("agent-scratch");
        std::fs::create_dir_all(&swept).unwrap();

        assert_teardown_reaps_what_is_rooted_inside(
            &swept,
            Some(&root_path),
            || reap_then_remove_dir(&swept, &scratch_root),
            "the scratch-area sweep",
        );
        assert!(
            !swept.exists(),
            "the swept scratch dir is removed after its rooted processes are reaped"
        );
    }

    #[test]
    fn the_store_walk_refuses_the_worktree_shape_with_no_events_db() {
        // The unit-worktree shape: a `.rigger/` (tracked workflow.yml/agents) with NO
        // machine-local events.db must NOT count as a store, so a courier there refuses
        // rather than fabricating a fresh empty store - the exact defect this unit closes.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(root.join(RIGGER_DIR).join("workflow.yml"), "stages: []\n").unwrap();
        let sub = root.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(walk_stores_in(&Site::of(&sub)).unwrap().dir, None);
    }

    #[test]
    fn the_store_walk_walks_past_a_storeless_rigger_to_the_real_store_above() {
        // The REAL production topology: a git-linked unit worktree nested under the repo
        // carries a TRACKED but storeless `.rigger/` (workflow.yml + agents, no machine-
        // local events.db), while the repo root above it holds the real store. A courier
        // run from inside that worktree must walk PAST its own storeless `.rigger/` and
        // resolve the repo's real store - not stop at (nor fabricate under) the storeless
        // one. the store walk keys on `.rigger/events.db` as a FILE, so the storeless
        // intermediate `.rigger/` is correctly skipped; a regression that refused at the
        // first `.rigger/` dir would strand every worker in a real rigger worktree.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        // The repo root's real store.
        plant_store(root);
        // A nested worktree with a tracked-but-storeless `.rigger/` (no events.db).
        let worktree = root.join(".rigger").join("tmp").join("rigger-wt-x");
        std::fs::create_dir_all(worktree.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            worktree.join(RIGGER_DIR).join("workflow.yml"),
            "stages: []\n",
        )
        .unwrap();
        // A courier running from inside the storeless worktree resolves the root's store.
        assert_eq!(
            walk_stores_in(&Site::of(&worktree)).unwrap().dir,
            Some(root.join(RIGGER_DIR)),
            "must walk past the storeless worktree `.rigger/` to the repo's real store"
        );
    }

    #[test]
    fn the_store_walk_resolves_the_owning_repo_even_when_the_worktree_lives_outside_it() {
        // Spec 89, criterion 2 (SCRATCH IS OUTSIDE THE STORE TREE): a unit's real
        // git-linked worktree does not nest under `<repo>/.rigger/tmp` - it lives wherever
        // the relocated (cache-home) scratch root resolves, which is OUTSIDE the repo's own
        // directory tree entirely. A worker's own courier calls (`rigger
        // result`/`emit`/`progress`/`peers`) run from INSIDE that worktree, so
        // the store walk must still resolve the repo's real store even though a plain
        // filesystem `.parent()` climb from the worktree never physically passes through the
        // repo root - the exact regression a naive relocation would otherwise ship silently (every
        // courier call from a real relocated worktree would refuse "no rigger store found").
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "README", "x");
        plant_store(root);

        // The worktree lives in a WHOLLY UNRELATED location - a sibling tempdir, never a
        // descendant of `root` - mirroring the relocated cache-home default exactly.
        let elsewhere = tempfile::tempdir().unwrap();
        let worktree = elsewhere.path().join("rigger-wt-x");
        add_worktree(root, &worktree, "rigger/u/x");

        assert_eq!(
            walk_stores_in(&Site::of(&worktree)).unwrap().dir,
            Some(root.join(RIGGER_DIR)),
            "a courier inside a worktree the relocated scratch root put OUTSIDE the repo \
             must still resolve the repo's real store"
        );
    }

    #[test]
    fn the_store_walk_never_climbs_a_relocated_worktrees_own_unrelated_ancestors_into_a_foreign_store(
    ) {
        // The adv9-walkup-cross-project hazard, re-proven for the relocated (non-nested)
        // case: when the worktree lives OUTSIDE the repo, this must NOT fall back to a
        // plain unbounded ancestor climb from the worktree - that would let a courier
        // inside a worktree parked under, say, `<cache-home>/rigger/<project>/rigger-wt-x`
        // bind to a store an ancestor of the CACHE HOME happens to carry (an unrelated
        // project's, or a leftover fixture's), exactly the cross-project escape the
        // original bound was built to close. The sanctioned set for a relocated worktree
        // is exactly {the worktree itself, the resolved repo root} - nothing between.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_committed_repo(root, "README", "x");
        plant_store(root);

        // A FOREIGN store sitting at an ancestor of the relocated worktree - the exact
        // shape a plain unbounded climb would wrongly bind to.
        let elsewhere = tempfile::tempdir().unwrap();
        plant_store(elsewhere.path());
        let worktree = elsewhere.path().join("nested").join("rigger-wt-x");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        add_worktree(root, &worktree, "rigger/u/y");

        assert_eq!(
            walk_stores_in(&Site::of(&worktree)).unwrap().dir,
            Some(root.join(RIGGER_DIR)),
            "must resolve the REAL owning repo's store, never the foreign one sitting at an \
             ancestor of the relocated worktree"
        );
    }

    #[test]
    fn the_store_walk_prefers_the_outermost_store_over_a_nearer_shadow() {
        // Spec 08 item 6: within the bounded walk scope the OUTERMOST store wins. A nested
        // subdir carries its own shadow `.rigger/events.db`; a courier there must bind the
        // repo root's real store, and the walk must REPORT the bypassed shadow so the
        // caller can warn. One git repo => the whole ancestry up to the root is in scope.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        // The repo root's real store (the outermost in scope).
        plant_store(root);
        // A nearer SHADOW store in a nested dir under the repo.
        let nested = root.join("sub").join("deep");
        plant_store(&nested);

        let walk = walk_stores_in(&Site::of(&nested)).unwrap();
        assert_eq!(
            walk.dir,
            Some(root.join(RIGGER_DIR)),
            "the outermost (repo root) store must win over the nearer shadow"
        );
        assert_eq!(
            walk.shadows,
            vec![nested.join(RIGGER_DIR)],
            "the bypassed nearer shadow must be reported so the courier can warn"
        );
    }

    #[test]
    fn the_store_walk_reports_no_shadow_for_a_single_store() {
        // The normal topology - exactly one store in scope - bypasses nothing, so no
        // warning ever fires. Guards against a spurious shadow warning on every courier.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        plant_store(root);
        let sub = root.join("crate").join("src");
        std::fs::create_dir_all(&sub).unwrap();

        let walk = walk_stores_in(&Site::of(&sub)).unwrap();
        assert_eq!(walk.dir, Some(root.join(RIGGER_DIR)));
        assert!(
            walk.shadows.is_empty(),
            "a single store in scope bypasses nothing; got {:?}",
            walk.shadows
        );
    }

    // ---- gate store fence (spec 70 criterion 3): pinned store resolution, never a live store ----

    /// Mutates the process-global CWD and `STORE_FENCE_ENV`; shares the `cwd` serial key
    /// with every other cwd-sensitive test in this file so none of them observe each
    /// other's changed CWD mid-window.
    #[test]
    #[serial_test::serial(cwd)]
    fn require_store_dir_pins_to_the_fence_env_and_never_reaches_the_live_store_above_it() {
        struct Restore(std::path::PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
                std::env::remove_var(STORE_FENCE_ENV);
            }
        }
        let prev = std::env::current_dir().unwrap();
        let _restore = Restore(prev);
        std::env::remove_var(STORE_FENCE_ENV);

        // The REAL production topology this defect hits (matching
        // find_store_dir_from_walks_past_a_storeless_rigger_to_the_real_store_above): a
        // git-linked unit worktree nested under `.rigger/tmp`, carrying no events.db of
        // its own, with the repo root's real (LIVE) store above it.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_init_quiet(root);
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        let live_events = root.join(RIGGER_DIR).join("events.db");
        std::fs::write(&live_events, b"LIVE-STORE-BYTES-BEFORE").unwrap();
        let live_before = std::fs::read(&live_events).unwrap();

        let worktree = root.join(RIGGER_DIR).join("tmp").join("rigger-wt-x");
        std::fs::create_dir_all(worktree.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            worktree.join(RIGGER_DIR).join("workflow.yml"),
            "stages: []\n",
        )
        .unwrap();
        std::env::set_current_dir(&worktree).unwrap();

        // WITHOUT the fence: a real courier from inside the worktree walks up and binds
        // the repo's LIVE store - today's sanctioned behavior for a deliberate agent
        // command (spec 05), reconfirmed here as the baseline the fence must override.
        let (unfenced_loc, _unfenced_sel) = require_store_dir(IfMoved::Leave)
            .expect("an unfenced courier must resolve the live store above it");
        assert_eq!(
            unfenced_loc.dir,
            root.join(RIGGER_DIR),
            "without a fence, resolution walks up to the repo's live store (the baseline)"
        );

        // WITH the fence set (as ExecRunner sets it for a unit-worktree gate): resolution
        // must land at the fenced scratch dir instead - never the live store above.
        let fence = tempfile::tempdir().unwrap();
        let fence_rigger = fence.path().join(RIGGER_DIR);
        std::env::set_var(STORE_FENCE_ENV, &fence_rigger);
        let (fenced_loc, fenced_sel) = require_store_dir(IfMoved::Leave)
            .expect("a fenced courier must resolve the pinned scratch dir");
        std::env::remove_var(STORE_FENCE_ENV);
        assert_eq!(
            fenced_loc.dir, fence_rigger,
            "a fenced courier must resolve to the pinned scratch dir, not the live store"
        );
        assert_ne!(
            fenced_loc.dir,
            root.join(RIGGER_DIR),
            "a fenced courier must never resolve to the repo's live store dir"
        );
        assert!(fenced_sel.is_sqlite(), "the fence pins the sqlite backend");

        // The live store is byte-identical before and after the fenced resolution.
        let live_after = std::fs::read(&live_events).unwrap();
        assert_eq!(
            live_before, live_after,
            "the live store must be untouched by a fenced gate's resolution"
        );
    }

    #[test]
    #[serial_test::serial(cwd)]
    fn require_store_dir_fence_is_off_by_default() {
        // Additive, defaulted off (spec 70 Notes): with STORE_FENCE_ENV unset, an
        // unfenced courier's resolution is byte-identical to before the fence existed -
        // a plain store at the cwd resolves normally.
        let prev = std::env::current_dir().unwrap();
        let _restore = CwdGuard(prev);
        std::env::remove_var(STORE_FENCE_ENV);

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        plant_store(root);
        std::env::set_current_dir(root).unwrap();

        let (loc, _sel) =
            require_store_dir(IfMoved::Leave).expect("a plain store must resolve normally");
        assert_eq!(loc.dir, root.join(RIGGER_DIR));
    }

    // ---- `rigger result` stderr advisories: orphan id and superseding result ----

    // ---- `rigger result` refuses to replace the result of an ended spawn (gap 108) ----

    /// The two checked-in workflows that ship with the repo - the self-hosted
    /// `.rigger/workflow.yml` and `examples/demo` - each load and validate, so neither
    /// carries a retired key such as `defaults.budget`.
    #[test]
    // Reads relative paths (`.`, `..`) so it depends on the process CWD. Another test
    // (`cmd_stats_on_a_never_run_project...`) temporarily `set_current_dir`s to a temp
    // dir; if that runs concurrently, `config_store::load(".")` here resolves `.` to that
    // temp dir and fails ("read architecture-reviewer.md: No such file"). CWD is
    // process-global, so a restore guard in the other test does not close the window -
    // the two must be mutually exclusive. Both share the `cwd` serial key.
    #[serial_test::serial(cwd)]
    fn shipped_workflows_load_and_validate() {
        for root in ["..", "../examples/demo", ".", "examples/demo"] {
            // The test runs from the crate root in CI and from the workspace root
            // locally; probe both layouts and skip a path that does not resolve to a
            // loadable config rather than hard-failing on the working directory.
            let path = std::path::Path::new(root);
            if !path.join(RIGGER_DIR).join("workflow.yml").exists() {
                continue;
            }
            config_store::load(root)
                .unwrap_or_else(|e| panic!("shipped workflow at {root:?} must load: {e}"));
        }
    }

    /// The single-positional-spec rule every spec-taking verb's parser shares: an argument no
    /// flag arm claimed is an unknown flag when it starts with `--`, the spec when none was
    /// taken yet, and a refused second positional after one was - each refusal naming the verb.
    #[test]
    fn an_unclaimed_argument_is_an_unknown_flag_the_spec_or_a_refused_second_positional() {
        let mut spec = None;
        assert_eq!(
            spec_positional("--frob", &mut spec, "run")
                .unwrap_err()
                .to_string(),
            "run: unknown flag \"--frob\""
        );
        assert_eq!(spec, None, "a refused flag takes no spec");
        spec_positional("a.md", &mut spec, "critique").unwrap();
        assert_eq!(spec.as_deref(), Some("a.md"));
        assert_eq!(
            spec_positional("b.md", &mut spec, "critique")
                .unwrap_err()
                .to_string(),
            "critique: unexpected second positional argument \"b.md\""
        );
        assert_eq!(spec.as_deref(), Some("a.md"), "the first spec stands");
        let (second_err, flag_err) = (
            parse_run_args(&["a.md".into(), "b.md".into()])
                .err()
                .unwrap(),
            parse_run_args(&["--frob".into()]).err().unwrap(),
        );
        assert_eq!(
            (second_err.to_string(), flag_err.to_string()),
            (
                "run: unexpected second positional argument \"b.md\"".to_string(),
                "run: unknown flag \"--frob\"".to_string()
            ),
            "rigger run refuses through the shared rule"
        );
    }

    #[test]
    fn parse_run_args_defaults_to_an_unset_store() {
        let a = parse_run_args(&[]).unwrap();
        // No `--eventstore` flag leaves the store UNSET, so the resolver picks it up from the
        // configuration chain (env, then default sqlite) - a flagless `run` is not pinned to
        // sqlite at parse time, which is what lets it honor a server-configured project.
        assert!(a.store.is_none());
        assert!(a.conn.is_none());
        assert!(a.spec.is_none());
        assert!(!a.fresh, "--fresh is off unless asked");
    }

    #[test]
    fn parse_run_args_reads_fresh_alongside_a_spec() {
        // `--fresh` is a bare boolean flag; it composes with a positional spec and the
        // other run flags without consuming a value.
        let a = parse_run_args(&["--fresh".to_string(), "spec.md".to_string()]).unwrap();
        assert!(a.fresh, "--fresh sets the fresh-restart flag");
        assert_eq!(a.spec.as_deref(), Some("spec.md"));
        assert!(
            !a.rebase_definition,
            "--rebase-definition is off unless asked"
        );
    }

    #[test]
    fn parse_run_args_reads_rebase_definition() {
        // `--rebase-definition` (spec 13, unit 1) is a bare boolean flag, off by default.
        assert!(!parse_run_args(&[]).unwrap().rebase_definition);
        let a =
            parse_run_args(&["--rebase-definition".to_string(), "spec.md".to_string()]).unwrap();
        assert!(
            a.rebase_definition,
            "--rebase-definition sets the mid-campaign-edit escape"
        );
        assert_eq!(a.spec.as_deref(), Some("spec.md"));
    }

    #[test]
    fn parse_run_args_reads_eventstore_conn_and_spec() {
        let args = [
            "spec.md".to_string(),
            "--eventstore".to_string(),
            "kurrentdb".to_string(),
            "--conn".to_string(),
            "kurrentdb://localhost:2113".to_string(),
        ];
        let a = parse_run_args(&args).unwrap();
        assert!(a.store == Some(StoreKind::KurrentDb));
        assert_eq!(a.conn.as_deref(), Some("kurrentdb://localhost:2113"));
        assert_eq!(a.spec.as_deref(), Some("spec.md"));
    }

    /// `parse` refuses every one of the `cases` argument lists.
    fn assert_every_arg_list_refused<T, E>(
        parse: fn(&[String]) -> Result<T, E>,
        cases: &[&[&str]],
    ) {
        for args in cases {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            assert!(parse(&args).is_err(), "{args:?} must be refused");
        }
    }

    rigger::test_cases! {
        parse_run_args_rejects_unknown_flags_and_values: assert_every_arg_list_refused(
            parse_run_args,
            &[
                &["--driver", "workflow"],
                &["--eventstore", "bogus"],
                &["--nope"],
                &["a", "b"],
                &["--adopt"],
                &["--fresh", "--adopt", "r-1"],
                &["--at-login"],
                &["--at-login", "/home/dev/project", "spec.md"],
                &["--relaunch-at-login", "--at-login", "/home/dev/project"],
            ],
        );
    }

    /// `rigger run --relaunch-at-login` opts the run into a login entry, beside a spec in either
    /// order, and `--at-login <root>` names the project a login entry relaunches; with neither flag
    /// the run opts in to nothing.
    #[test]
    fn parse_run_args_reads_the_login_start_flags() {
        let r = |a: &[&str]| parse_run_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        /// The arguments, whether they opt in, the root a login entry names, and the spec.
        type Row<'a> = (&'a [&'a str], bool, Option<&'a str>, Option<&'a str>);
        let rows: [Row; 4] = [
            (&[], false, None, None),
            (
                &["--relaunch-at-login", "spec.md"],
                true,
                None,
                Some("spec.md"),
            ),
            (
                &["spec.md", "--relaunch-at-login"],
                true,
                None,
                Some("spec.md"),
            ),
            (
                &["--at-login", "/home/dev/a project"],
                false,
                Some("/home/dev/a project"),
                None,
            ),
        ];
        for (args, relaunch_at_login, at_login, spec) in rows {
            let a = r(args).unwrap();
            assert_eq!(
                (
                    a.relaunch_at_login,
                    a.at_login.as_deref(),
                    a.spec.as_deref()
                ),
                (relaunch_at_login, at_login, spec),
                "{args:?}"
            );
        }
    }

    /// `rigger run --adopt <run>` names the run the start must adopt, beside a spec in either
    /// order; with no flag it names none.
    #[test]
    fn parse_run_args_reads_the_run_to_adopt() {
        let r = |a: &[&str]| parse_run_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(r(&[]).unwrap().adopt, None);
        for args in [["--adopt", "r-1", "spec.md"], ["spec.md", "--adopt", "r-1"]] {
            let a = r(&args).unwrap();
            assert_eq!(
                (a.adopt.as_deref(), a.spec.as_deref()),
                (Some("r-1"), Some("spec.md"))
            );
        }
    }

    /// `rigger run` accepts `--base <ref>` (spec 18, criterion 6): it is no
    /// longer an "unknown flag". The raw argv base is captured (None when absent, so the
    /// default resolves to `origin/main`), it composes with a positional spec in any order,
    /// and a valueless `--base` is a clear error.
    #[test]
    fn parse_run_args_accepts_base_alongside_a_spec() {
        let r = |a: &[&str]| parse_run_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());

        // No --base: the raw base is None (it resolves to the default downstream).
        assert_eq!(r(&[]).unwrap().base, None);

        // `rigger run <spec> --base <ref>` accepts BOTH the spec and the flag, no
        // "unknown flag" / "unexpected second positional".
        let a = r(&["spec.md", "--base", "my-feature"]).unwrap();
        assert_eq!(a.spec.as_deref(), Some("spec.md"));
        assert_eq!(a.base.as_deref(), Some("my-feature"));

        // Order-free: the flag may precede the positional.
        let a = r(&["--base", "origin/next", "spec.md"]).unwrap();
        assert_eq!(a.spec.as_deref(), Some("spec.md"));
        assert_eq!(a.base.as_deref(), Some("origin/next"));

        // A valueless --base is a hard error naming the fix, never a silent default.
        let err = match r(&["--base"]) {
            Ok(_) => panic!("--base without a value must error"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("--base expects a ref"),
            "the error must explain --base needs a ref; got: {err:?}"
        );
    }

    /// [`resolve_run_base`] fixes the run-branch base precedence for a run entry:
    /// an explicit `--base` flag wins, then the `RIGGER_BASE` environment override, then the
    /// load-bearing [`DEFAULT_BASE_REF`]. The bool reports
    /// whether the base was chosen explicitly (flag or env) vs. defaulted.
    #[test]
    fn resolve_run_base_precedence_flag_then_env_then_default() {
        // The explicit flag wins even when the env is also set.
        assert_eq!(
            resolve_run_base(Some("flag-ref"), Some("env-ref")),
            ("flag-ref".to_string(), true)
        );
        // No flag: the RIGGER_BASE env is honored.
        assert_eq!(
            resolve_run_base(None, Some("env-ref")),
            ("env-ref".to_string(), true)
        );
        // Neither: the default, NOT flagged explicit.
        assert_eq!(
            resolve_run_base(None, None),
            (DEFAULT_BASE_REF.to_string(), false)
        );
        assert_eq!(resolve_run_base(None, None).0, "origin/main");
        // An empty env value is treated as unset (never anchors on "").
        assert_eq!(
            resolve_run_base(None, Some("")),
            (DEFAULT_BASE_REF.to_string(), false)
        );
    }

    /// THE BASE A START RECORDS (spec 231): the ref [`resolve_run_base`] answered where it was chosen
    /// or resolves; else the branch the main checkout is on, and that ref still where the checkout is
    /// on none or on an item, or there is no repository.
    #[test]
    fn resolve_run_base_records_the_checkouts_branch_only_where_the_default_does_not_resolve() {
        const NO_REMOTE: &[&[&str]] = &[];
        // (the case, what git does in a repository on its one branch `trunk`, the base chosen, the
        // base recorded)
        type Case<'a> = (&'a str, &'a [&'a [&'a str]], Option<&'a str>, &'a str);
        let cases: [Case; 8] = [
            ("the default, no remote", NO_REMOTE, None, "trunk"),
            (
                "the default, resolving",
                &[&["update-ref", "refs/remotes/origin/main", "HEAD"]],
                None,
                "origin/main",
            ),
            (
                "the default, a remote whose main is not here",
                &[&["remote", "add", "origin", "."]],
                None,
                "trunk",
            ),
            ("chosen, not resolving", NO_REMOTE, Some("nosuch"), "nosuch"),
            (
                "the default, chosen by name",
                NO_REMOTE,
                Some("origin/main"),
                "origin/main",
            ),
            (
                "on no branch",
                &[&["checkout", "-q", "--detach"]],
                None,
                "origin/main",
            ),
            (
                "on an item",
                &[&["checkout", "-q", "-b", "rigger/item/x"]],
                None,
                "origin/main",
            ),
            (
                "on a branch whose name holds a slash",
                &[&["checkout", "-q", "-b", "feat/item"]],
                None,
                "feat/item",
            ),
        ];
        for (case, git, chosen, recorded) in cases {
            let dir = on_trunk(git);
            let (base, explicit) = resolve_run_base(chosen, None);
            let repo = dir.path().to_str().unwrap();
            assert_eq!(recorded_run_base(repo, &base, explicit), recorded, "{case}");
        }
        assert_eq!(recorded_run_base("", "origin/main", false), "origin/main");
    }

    /// HOW A DONE RUN IS LANDED (spec 231): by a pull request where the repository has any remote or
    /// git cannot be asked; else by a merge, into the base only where that is a local branch as it was
    /// recorded, a local branch of the name `origin/` leads being none.
    #[test]
    fn a_done_run_is_landed_by_a_merge_only_where_there_is_no_remote() {
        let remote: &[&str] = &["remote", "add", "elsewhere", "."];
        let tag: &[&str] = &["tag", "v1"];
        // (what git does in a repository on its one branch `trunk`, the base, how it is landed)
        let cases: [(&[&[&str]], &str, HandOver); 6] = [
            (&[], "trunk", HandOver::Merge),
            (&[], "origin/trunk", HandOver::MergeAlone),
            (&[], "nosuch", HandOver::MergeAlone),
            (&[tag], "v1", HandOver::MergeAlone),
            (&[remote], "trunk", HandOver::PullRequest),
            (&[remote], "nosuch", HandOver::PullRequest),
        ];
        for (git, base, landed_by) in cases {
            let dir = on_trunk(git);
            let repo = dir.path().to_str().unwrap();
            assert_eq!(hand_over(repo, base), landed_by, "{base}, {git:?}");
        }
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        assert_eq!(hand_over(nowhere, "trunk"), HandOver::PullRequest);
    }

    /// A repository with one commit on its one branch `trunk` and no remote, in which each of `git`
    /// was then run.
    fn on_trunk(git: &[&[&str]]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        crate::test_support::init_repo(dir.path());
        for args in [&[&["branch", "-M", "trunk"][..]], git].concat() {
            crate::test_support::git_ok_with_identity(dir.path(), args);
        }
        dir
    }

    /// The definition hash (spec 13, unit 1) is a DETERMINISTIC function of the on-disk
    /// definition that CHANGES when any part of it - a prompt above all - changes, and is
    /// independent of agent-file iteration order and of trailing-whitespace / line-ending noise.
    #[test]
    fn definition_hash_is_stable_and_content_sensitive() {
        let write_def = |root: &std::path::Path, workflow: &str, prompt: &str| {
            let agents = root.join(".rigger").join("agents");
            std::fs::create_dir_all(&agents).unwrap();
            std::fs::write(root.join(".rigger").join("workflow.yml"), workflow).unwrap();
            std::fs::write(
                agents.join("worker.md"),
                format!("---\nid: worker\n---\n{prompt}\n"),
            )
            .unwrap();
        };

        let base = tempfile::tempdir().unwrap();
        write_def(base.path(), "dash: on\n", "Do the unit.");
        let dir = base.path().to_str().unwrap();
        let h0 = definition_hash(dir, &[]).unwrap();
        // Deterministic: recomputing over the same on-disk definition is byte-identical.
        assert_eq!(
            h0,
            definition_hash(dir, &[]).unwrap(),
            "same definition, same hash"
        );
        // Canonicalization: trailing whitespace and CRLF do NOT change the hash.
        write_def(base.path(), "dash: on\r\n", "Do the unit.   ");
        assert_eq!(
            h0,
            definition_hash(dir, &[]).unwrap(),
            "trailing-ws / CRLF noise is canonicalized away"
        );
        // A PROMPT edit changes the hash - the mid-campaign edit spec 13 must catch.
        write_def(base.path(), "dash: on\n", "Do the unit differently.");
        assert_ne!(
            h0,
            definition_hash(dir, &[]).unwrap(),
            "a prompt edit changes the definition hash"
        );
        // A workflow.yml edit changes the hash too.
        let with_wf = definition_hash(dir, &[]).unwrap();
        write_def(base.path(), "dash: off\n", "Do the unit differently.");
        assert_ne!(
            with_wf,
            definition_hash(dir, &[]).unwrap(),
            "a workflow edit changes the hash"
        );
        // The operator instruction layer is part of the definition: adding a file changes the
        // hash, editing it changes it again, and trailing-whitespace noise does not.
        let before_instructions = definition_hash(dir, &[]).unwrap();
        let ins_dir = crate::test_support::instructions_dir(base.path());
        std::fs::write(ins_dir.join("10-house.md"), "House rule.\n").unwrap();
        let with_instruction = definition_hash(dir, &[]).unwrap();
        assert_ne!(
            before_instructions, with_instruction,
            "adding an operator instruction changes the hash"
        );
        std::fs::write(ins_dir.join("10-house.md"), "House rule.   \r\n").unwrap();
        assert_eq!(
            with_instruction,
            definition_hash(dir, &[]).unwrap(),
            "trailing-ws / CRLF noise in an instruction is canonicalized away"
        );
        std::fs::write(ins_dir.join("10-house.md"), "A different house rule.\n").unwrap();
        assert_ne!(
            with_instruction,
            definition_hash(dir, &[]).unwrap(),
            "editing an operator instruction changes the hash"
        );
    }

    /// The operator's helper copies are part of the definition: each present copy folds one
    /// section tagged `helper:<file>`, in helper order, after the agent sections and before the
    /// instruction sections, a copy equal to the embedded text included, while an absent one
    /// folds nothing, so a project with no copies keeps its hash byte for byte.
    #[test]
    fn definition_hash_folds_each_present_helper_copy_between_the_agents_and_the_instructions() {
        const WORKFLOW: &str = "dash: on\n";
        const WORKER: &str = "---\nid: worker\n---\nDo the unit.\n";
        const HOUSE: &str = "House rule.\n";
        let base = tempfile::tempdir().unwrap();
        let rigger_dir = base.path().join(RIGGER_DIR);
        std::fs::create_dir_all(rigger_dir.join("agents")).unwrap();
        std::fs::write(rigger_dir.join(WORKFLOW_FILE), WORKFLOW).unwrap();
        std::fs::write(rigger_dir.join("agents/worker.md"), WORKER).unwrap();
        std::fs::write(
            crate::test_support::instructions_dir(base.path()).join("10-house.md"),
            HOUSE,
        )
        .unwrap();
        let dir = base.path().to_str().unwrap();
        let copy = |file: &str, text: &str, present: bool| conductor::HelperCopy {
            name: file.to_string(),
            text: text.to_string(),
            present,
        };
        let [(_, lookup), (_, verify)] = crate::test_support::OPERATOR_HELPER_COPIES;
        let embedded_lookup = hooks::HELPER_AGENTS[0].1;
        let embedded_verify = hooks::HELPER_AGENTS[1].1;
        let rows = [
            ("no helpers fold nothing", vec![], vec![]),
            (
                "absent copies fold nothing",
                vec![
                    copy("lookup.md", embedded_lookup, false),
                    copy("verify.md", embedded_verify, false),
                ],
                vec![],
            ),
            (
                "a present lookup copy folds its own section",
                vec![
                    copy("lookup.md", lookup, true),
                    copy("verify.md", embedded_verify, false),
                ],
                vec![("helper:lookup.md", lookup)],
            ),
            (
                "both present copies fold in helper order",
                vec![
                    copy("lookup.md", lookup, true),
                    copy("verify.md", verify, true),
                ],
                vec![("helper:lookup.md", lookup), ("helper:verify.md", verify)],
            ),
            (
                "a present copy equal to the embedded text still folds",
                vec![
                    copy("lookup.md", embedded_lookup, false),
                    copy("verify.md", embedded_verify, true),
                ],
                vec![("helper:verify.md", embedded_verify)],
            ),
        ];
        for (name, helpers, folded) in rows {
            let mut buf = String::new();
            config_store::push_definition_section(&mut buf, WORKFLOW_FILE, WORKFLOW);
            config_store::push_definition_section(&mut buf, "agent:worker.md", WORKER);
            for (tag, content) in folded {
                config_store::push_definition_section(&mut buf, tag, content);
            }
            config_store::push_definition_section(&mut buf, "instruction:10-house.md", HOUSE);
            assert_eq!(
                definition_hash(dir, &helpers).map_err(|e| e.to_string()),
                Ok(format!("{:016x}", fnv1a_64(buf.as_bytes()))),
                "{name}"
            );
        }
    }

    /// Spec 121's THE OPERATOR'S HELPER COPY IS THE DEFINITION, at a replay: the candidate
    /// [`materialize_config_at_rev`] reads at `--against <rev>` hashes the helper copies that rev
    /// tracks, exactly as a run's pin over the tree at that rev does, never the copies the head
    /// holds.
    #[test]
    fn a_replay_hashes_the_helper_copies_its_rev_tracks() {
        use crate::test_support::{git_ok, git_ok_with_identity, git_out, write_helper_copy};
        let [(file, lookup), _] = crate::test_support::OPERATOR_HELPER_COPIES;
        let edited = lookup.replace("model: sonnet", "model: opus");
        let remove = |root: &Path| std::fs::remove_file(root.join(".claude/agents").join(file));
        // A step over the project's root, writing or removing its copy.
        type Step<'a> = &'a dyn Fn(&Path);
        // Each row: the step to the rev, then the step to the head.
        let rows: [(&str, Step, Step); 3] = [
            (
                "the head edits the copy the rev tracks",
                &|root| write_helper_copy(root, file, lookup),
                &|root| write_helper_copy(root, file, &edited),
            ),
            ("the head adds a copy the rev lacks", &|_| {}, &|root| {
                write_helper_copy(root, file, lookup)
            }),
            (
                "the head removes the copy the rev tracks",
                &|root| write_helper_copy(root, file, lookup),
                &|root| remove(root).unwrap(),
            ),
        ];
        for (name, at_rev, at_head) in rows {
            let dir = crate::test_support::temp_git_project_with_commit();
            let root = dir.path();
            let repo = root.to_str().unwrap();
            std::fs::create_dir_all(root.join(RIGGER_DIR).join("agents")).unwrap();
            std::fs::write(
                root.join(RIGGER_DIR).join(WORKFLOW_FILE),
                "stages:\n  s:\n    agent: worker\n",
            )
            .unwrap();
            std::fs::write(
                root.join(RIGGER_DIR).join("agents/worker.md"),
                "---\nid: worker\n---\nDo the unit.\n",
            )
            .unwrap();
            let pinned = || {
                let cfg = config_store::load(repo).unwrap();
                let host = spawn_host(&cfg.workflow.defaults, root, root).unwrap();
                definition_hash(repo, &host.helpers).unwrap()
            };
            at_rev(root);
            git_ok(root, &["add", "-A"]);
            git_ok_with_identity(root, &["commit", "-q", "-m", "the rev"]);
            let rev = git_out(root, &["rev-parse", "HEAD"]);
            let at_the_rev = pinned();
            at_head(root);
            git_ok(root, &["add", "-A"]);
            git_ok_with_identity(root, &["commit", "-q", "-m", "the head"]);
            let at_the_head = pinned();
            assert_ne!(
                at_the_rev, at_the_head,
                "{name}: the head's definition differs"
            );
            let scratch = tempfile::tempdir().unwrap();
            let (_, candidate, _) =
                materialize_config_at_rev(repo, &rev, scratch.path().to_str().unwrap()).unwrap();
            assert_eq!(
                candidate, at_the_rev,
                "{name}: the replay's candidate is the definition a run at the rev pins"
            );
        }
    }

    /// A LOCAL RECORD IN STORE.CONN (spec 215): given a line that names one, over a committed config that
    /// pins a server, then the embedded store is selected on that record, the environment's server
    /// still wins and is on no local record, and a server asked for by its flag finds no address in
    /// the line.
    #[test]
    fn a_local_record_in_store_conn_outranks_the_committed_config_and_is_no_servers_address() {
        let dir = tempfile::tempdir().unwrap();
        let conn_dir = dir.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&conn_dir).unwrap();
        let pinned = "store:\n  backend: kurrentdb\n  url: kurrentdb://pinned:2113\n";
        std::fs::write(conn_dir.join(WORKFLOW_FILE), pinned).unwrap();
        let record = store_file(dir.path(), EVENT_LOG);
        std::fs::write(conn_dir.join(STORE_CONN), format!("sqlite:{record}\n")).unwrap();
        let select = |flag, env: Option<&str>| {
            store_selection_at(flag, None, env.map(String::from), &conn_dir)
        };
        let located = |selection: &StoreSelection| {
            let loc = StoreLocation::at(conn_dir.clone());
            loc.on_its_record(&conn_dir, selection).unwrap()
        };
        let own = store_file(&conn_dir, EVENT_LOG);
        let server = "kurrentdb://u:p@env:2113";
        for (flag, env, record, set_to) in [
            (None, None, &record, Some(record.as_str())),
            (
                Some(StoreKind::Sqlite),
                Some(server),
                &record,
                Some(&*record),
            ),
            (None, Some(server), &own, Some("kurrentdb://env:2113")),
        ] {
            let selection = select(flag, env).unwrap();
            let loc = located(&selection);
            assert_eq!(&loc.record(), record, "{env:?}");
            assert_eq!(loc.set_to(&selection).as_deref(), set_to, "{env:?}");
        }
        std::fs::remove_file(conn_dir.join(WORKFLOW_FILE)).unwrap();
        let unaddressed = select(Some(StoreKind::KurrentDb), None).err().unwrap();
        assert_eq!(
            unaddressed.to_string(),
            "the server event store is selected but no connection string is set - provide one via \
             --conn <url>, the KURRENTDB_CONN environment variable, or the .rigger/store.conn \
             secret file"
        );
    }

    /// THE HOST A CLONE IS KNOWN BY (spec 215): given what a clone's own progress store last recorded, then
    /// its stamp names the host that record does, whatever the machine is called now, only where the
    /// record names this clone's path; else the machine's name. A clone with no such store is given none.
    #[test]
    fn a_clones_stamp_keeps_the_host_its_own_progress_store_names() {
        let now = rigger_process::host::host_name();
        let was = format!("was-{now}");
        let dir = tempfile::tempdir().unwrap();
        let here = canonical_or_spelled(dir.path());
        let here = here.to_str().unwrap();
        let of = |clone: &str, host: &str| Some(Stamp::of_clone(clone, host, None));
        // (what the progress records say, in order, and the host the stamp names)
        let rows = [
            (vec![], &now),
            (vec![None], &now),
            (vec![of("/work/other", &was)], &now),
            (vec![of(here, &was)], &was),
            (vec![of(here, &now), of(here, &was)], &was),
            (vec![of(here, &was), of("/work/other", &was)], &now),
        ];
        for (n, (records, host)) in rows.into_iter().enumerate() {
            let loc = StoreLocation::at(dir.path().join(RIGGER_DIR));
            let _ = std::fs::remove_dir_all(&loc.dir);
            std::fs::create_dir_all(&loc.dir).unwrap();
            let named = || clone_stamp(&loc).clone_id().1.to_string();
            assert_eq!(named(), now, "{n}: no progress store");
            assert!(!Path::new(&loc.file("progress.db")).exists(), "{n}");
            let backend = open_progress_backend(&loc).unwrap();
            for stamp in records {
                let store = Namespaced::new(&backend, "p").stamped(stamp);
                rigger::progress_store::record(&store, "r", "u/implementer#0", "x").unwrap();
            }
            assert_eq!(&named(), host, "{n}");
        }
    }

    /// TWO SPELLINGS OF ONE RECORD (spec 215): given two clones that name one local record, one of them
    /// through a link to its directory, then the instance registry knows both by one identity, so
    /// each sees the other's driver.
    #[cfg(unix)]
    #[test]
    fn clones_that_name_one_record_through_a_link_register_one_store() {
        let dir = tempfile::tempdir().unwrap();
        let [shared, link] = ["shared", "link"].map(|name| dir.path().join(name));
        std::fs::create_dir(&shared).unwrap();
        std::os::unix::fs::symlink(&shared, &link).unwrap();
        let [one, other] = [(&shared, "one"), (&link, "other")].map(|(record, clone)| {
            let root = dir.path().join(clone);
            let conn_dir = root.join(RIGGER_DIR);
            std::fs::create_dir_all(&conn_dir).unwrap();
            let line = format!("sqlite:{}", store_file(record, EVENT_LOG));
            std::fs::write(conn_dir.join(STORE_CONN), line).unwrap();
            let loc = StoreLocation::at(conn_dir.clone());
            let loc = loc.on_its_record(&conn_dir, &StoreSelection::Sqlite);
            registry_store_identity(&StoreSelection::Sqlite, &loc.unwrap(), &root)
        });
        assert_eq!(one, other);
    }

    /// KurrentDB is ALWAYS AVAILABLE (spec 47): the adapter is compiled into every
    /// build, not gated behind a cargo feature. Selecting it WITHOUT a connection
    /// string fails with the missing-`--conn` error - proving the real adapter is
    /// compiled in and reachable - and NEVER with a missing-cargo-feature error
    /// (which can no longer happen). Ungated on purpose: this must hold in BOTH
    /// feature lanes (default and `--no-default-features`).
    #[test]
    fn kurrentdb_is_always_available_and_needs_a_conn() {
        // Resolve over an EMPTY `.rigger` with no credential source anywhere - no flag conn, no
        // environment (threaded as `None`), no secret file - so the flag-selected server has
        // nothing to resolve and hits the missing-connection-string guard. Hermetic: independent
        // of both the ambient repo's config and the process environment.
        let tmp = tempfile::tempdir().unwrap();
        let rigger_dir = tmp.path().join(".rigger");
        std::fs::create_dir_all(&rigger_dir).unwrap();

        let err = match store_selection_at(Some(StoreKind::KurrentDb), None, None, &rigger_dir) {
            Ok(_) => panic!("kurrentdb without a conn must not select a store"),
            Err(e) => e.to_string(),
        };

        // The real adapter's missing-conn guard names the --conn / KURRENTDB_CONN
        // channel - reaching it proves the adapter is compiled in.
        assert!(
            err.contains("--conn") || err.contains("KURRENTDB_CONN"),
            "the error must be the missing-connection-string error, proving the adapter is \
             reachable; got: {err}"
        );
        // It must NOT be the retired missing-feature error: the adapter is always
        // compiled in, so no "requires the cargo feature" dead end can occur.
        assert!(
            !err.contains("feature"),
            "the adapter is always compiled in, so no missing-feature error can occur; got: {err}"
        );
    }

    /// Spec 48, criterion 4 - NO TOPOLOGY OPINIONS, the resolver's half. The selection chain is a
    /// pure conduit for the connection string: whichever rung supplies it - an explicit `--conn`
    /// flag, the `KURRENTDB_CONN` environment, or the `.rigger/store.conn` secret file - the string
    /// reaches `StoreSelection::Server` BYTE FOR BYTE. The resolver strips no credential, normalizes
    /// no TLS parameter, and rewrites no host; the only code that ever interprets the address is the
    /// adapter's client (proven in `eventstore::kurrentdb`). Exercised with a REMOTE, TLS-secured,
    /// CREDENTIALED address - nothing a localhost default would produce - through each credential
    /// rung, asserting the resolved string is identical to the input. Hermetic: a temp `.rigger`
    /// and threaded environment, so no process-env mutation and deterministic under parallelism.
    #[test]
    fn store_selection_preserves_a_credentialed_tls_conn_verbatim() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let rigger_dir = tmp.path().join(".rigger");
        fs::create_dir_all(&rigger_dir).unwrap();

        // A remote host, TLS on, real credentials, a non-default port: every part a topology
        // opinion (a localhost default, a forced tls=false, a dropped credential) would corrupt.
        let conn = "kurrentdb://operator:s3cr3t@events.internal.example:2113?tls=true";
        let expected = StoreSelection::Server(conn.to_string());

        // Rung 1: an explicit --conn flag reaches Server verbatim.
        assert_eq!(
            store_selection_at(None, Some(conn), None, &rigger_dir).unwrap(),
            expected,
            "a --conn flag reaches the adapter verbatim - the resolver injects no topology opinion"
        );
        // Rung 2: the KURRENTDB_CONN environment value reaches Server verbatim.
        assert_eq!(
            store_selection_at(None, None, Some(conn.to_string()), &rigger_dir).unwrap(),
            expected,
            "the environment connection string reaches the adapter verbatim"
        );
        // Rung 3: the .rigger/store.conn secret file reaches Server verbatim (no surrounding
        // whitespace, so the file rung's line-trim leaves the address itself untouched).
        fs::write(rigger_dir.join("store.conn"), conn).unwrap();
        assert_eq!(
            store_selection_at(None, None, None, &rigger_dir).unwrap(),
            expected,
            "the secret-file connection string reaches the adapter verbatim"
        );
    }

    /// Spec 48, criterion 2 - PRECEDENCE. `store_selection_at` resolves the event-log backend
    /// from the configuration sources in one STRICT order every command shares: an explicit flag
    /// beats the environment beats the local secret file (`.rigger/store.conn`) beats the
    /// committed project config (`store:` in `workflow.yml`) beats the embedded-sqlite default.
    /// Proven here over the PURE core - a temp `.rigger` for the two file-backed rungs and the
    /// environment threaded as a value, so no process-env mutation is needed and the ordering is
    /// deterministic under parallel test execution. Each source carries a DISTINCT value, so the
    /// value the result carries names the winning rung unambiguously.
    #[test]
    fn store_selection_precedence_flag_env_secret_file_config_then_default() {
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let rigger_dir = tmp.path().join(".rigger");
        fs::create_dir_all(&rigger_dir).unwrap();

        // (Re)write the two file-backed rungs; `None` removes the file so the rung is absent.
        let write_secret = |conn: Option<&str>| match conn {
            Some(c) => fs::write(rigger_dir.join("store.conn"), c).unwrap(),
            None => {
                let _ = fs::remove_file(rigger_dir.join("store.conn"));
            }
        };
        let write_config = |body: Option<&str>| match body {
            Some(b) => fs::write(rigger_dir.join("workflow.yml"), b).unwrap(),
            None => {
                let _ = fs::remove_file(rigger_dir.join("workflow.yml"));
            }
        };
        let sel = |flag_store, flag_conn: Option<&str>, env: Option<&str>| {
            store_selection_at(flag_store, flag_conn, env.map(String::from), &rigger_dir)
        };
        let server = |host: &str| StoreSelection::Server(host.to_string());

        // The two lower file-backed sources present together, each a DISTINCT address.
        write_secret(Some("kurrentdb://secret-file:2113?tls=false"));
        write_config(Some(
            "store:\n  backend: kurrentdb\n  url: \"kurrentdb://config-host:2113?tls=false\"\n",
        ));

        // 1. The explicit flag wins over env, the secret file, and the config.
        assert_eq!(
            sel(
                Some(StoreKind::KurrentDb),
                Some("kurrentdb://flag-host:2113?tls=false"),
                Some("kurrentdb://env-host:2113?tls=false"),
            )
            .unwrap(),
            server("kurrentdb://flag-host:2113?tls=false"),
            "an explicit --conn flag is the highest-precedence source"
        );
        // A flag selecting sqlite also wins outright, even with a server env/secret/config live.
        assert_eq!(
            sel(
                Some(StoreKind::Sqlite),
                None,
                Some("kurrentdb://env-host:2113?tls=false"),
            )
            .unwrap(),
            StoreSelection::Sqlite,
            "--eventstore sqlite beats every lower source"
        );
        // A BARE --conn (flag_store=None) SELECTS the server addressed verbatim by it: a non-empty
        // --conn is a first-class highest-precedence source, never silently dropped to a lower rung
        // (the store-fracture footgun spec 48 motivates against - d-u2-conn-flag-selects-server).
        assert_eq!(
            sel(None, Some("kurrentdb://bare-conn:2113?tls=false"), None).unwrap(),
            server("kurrentdb://bare-conn:2113?tls=false"),
            "a bare --conn selects the server, beating the secret file and config beneath it"
        );
        // The bare --conn outranks the environment too (it is rung 1; KURRENTDB_CONN is rung 2).
        assert_eq!(
            sel(
                None,
                Some("kurrentdb://bare-conn:2113?tls=false"),
                Some("kurrentdb://env-host:2113?tls=false"),
            )
            .unwrap(),
            server("kurrentdb://bare-conn:2113?tls=false"),
            "a bare --conn outranks KURRENTDB_CONN"
        );
        // An explicit --eventstore sqlite still wins OUTRIGHT over a --conn: the flag-store is the
        // unambiguous backend override, so contradictory flags resolve to sqlite, never the server.
        assert_eq!(
            sel(
                Some(StoreKind::Sqlite),
                Some("kurrentdb://bare-conn:2113?tls=false"),
                None,
            )
            .unwrap(),
            StoreSelection::Sqlite,
            "--eventstore sqlite wins outright even with a --conn present"
        );
        // An EMPTY --conn is not a selection: it is unset, so the rungs beneath decide (here the
        // secret file), exactly as an absent flag would - a stray `--conn ''` never selects a
        // server with no address.
        assert_eq!(
            sel(None, Some(""), None).unwrap(),
            server("kurrentdb://secret-file:2113?tls=false"),
            "an empty --conn is unset, so the secret file wins beneath it"
        );

        // 2. No flag: the environment beats the secret file and the config.
        assert_eq!(
            sel(None, None, Some("kurrentdb://env-host:2113?tls=false")).unwrap(),
            server("kurrentdb://env-host:2113?tls=false"),
            "KURRENTDB_CONN beats the secret file and the committed config"
        );
        // An empty environment value is treated as unset (never selects a server with no address).
        assert_eq!(
            sel(None, None, Some("")).unwrap(),
            server("kurrentdb://secret-file:2113?tls=false"),
            "an empty env value is unset, so the secret file wins beneath it"
        );

        // 3. No flag, no env: the local secret file beats the config.
        assert_eq!(
            sel(None, None, None).unwrap(),
            server("kurrentdb://secret-file:2113?tls=false"),
            ".rigger/store.conn beats the committed config"
        );

        // 4. No flag, no env, no secret file: the committed config's non-secret URL is used.
        write_secret(None);
        assert_eq!(
            sel(None, None, None).unwrap(),
            server("kurrentdb://config-host:2113?tls=false"),
            "the committed store: config beats the default"
        );
        // A config pinning sqlite explicitly resolves the embedded store.
        write_config(Some("store:\n  backend: sqlite\n"));
        assert_eq!(
            sel(None, None, None).unwrap(),
            StoreSelection::Sqlite,
            "store: sqlite in the config selects the embedded backend"
        );

        // 5. Nothing configured anywhere: the embedded-sqlite default (backward compatible).
        write_config(None);
        assert_eq!(
            sel(None, None, None).unwrap(),
            StoreSelection::Sqlite,
            "no source configured resolves the sqlite default"
        );
        // A workflow.yml with no `store:` key is also "no opinion" -> the default.
        write_config(Some("{}"));
        assert_eq!(
            sel(None, None, None).unwrap(),
            StoreSelection::Sqlite,
            "a config without a store: key defaults to sqlite"
        );

        // The three-source error: the server is selected (config pins kurrentdb) with NO url and
        // no credential source anywhere - the error must name ALL THREE credential channels.
        write_config(Some("store:\n  backend: kurrentdb\n"));
        // The TWIN of the rung-1 drop (config-kurrentdb-with-no-url + a CLI --conn): the config
        // selects the server but carries no url, and the CLI --conn is the credential that resolves
        // it. The --conn is NEVER dropped here either - the exact input that previously fell through
        // to the sqlite default now resolves the server verbatim from the flag.
        assert_eq!(
            sel(None, Some("kurrentdb://flag-conn:2113?tls=false"), None).unwrap(),
            server("kurrentdb://flag-conn:2113?tls=false"),
            "a config-selected server with no url takes the --conn credential, never drops it"
        );
        let err = sel(None, None, None).unwrap_err().to_string();
        assert!(
            err.contains("--conn") && err.contains("KURRENTDB_CONN") && err.contains("store.conn"),
            "a config-selected server with no resolvable conn must name all three credential \
             sources; got: {err}"
        );
        // And the same three-source error when the flag selects the server with nothing to resolve.
        let err = sel(Some(StoreKind::KurrentDb), None, None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("--conn") && err.contains("KURRENTDB_CONN") && err.contains("store.conn"),
            "--eventstore kurrentdb with no conn must name all three credential sources; got: {err}"
        );

        // An unknown backend in the committed config is a clear configuration error, not a silent
        // fallback to the default.
        write_config(Some("store:\n  backend: bogus\n"));
        let err = sel(None, None, None).unwrap_err().to_string();
        assert!(
            err.contains("bogus") && err.contains("sqlite") && err.contains("kurrentdb"),
            "an unknown store.backend must be rejected naming the valid values; got: {err}"
        );
    }

    #[test]
    fn project_identity_is_never_empty() {
        assert!(!project_identity_at(Path::new(env!("CARGO_MANIFEST_DIR")))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn decide_migration_covers_every_case() {
        // No minted identity distinct from the basename: nothing to migrate, ever.
        assert_eq!(
            decide_migration("same", "same", false, false),
            MigrationOutcome::NoOp
        );
        assert_eq!(
            decide_migration("same", "same", true, true),
            MigrationOutcome::NoOp
        );
        // Legacy history with an empty minted namespace: rename once.
        assert_eq!(
            decide_migration("minted", "legacy", false, true),
            MigrationOutcome::Rename
        );
        // BOTH namespaces populated: ambiguous, refuse.
        assert_eq!(
            decide_migration("minted", "legacy", true, true),
            MigrationOutcome::Ambiguous
        );
        // Already migrated (minted populated, legacy empty) or fresh (both empty): no-op.
        assert_eq!(
            decide_migration("minted", "legacy", true, false),
            MigrationOutcome::NoOp
        );
        assert_eq!(
            decide_migration("minted", "legacy", false, false),
            MigrationOutcome::NoOp
        );
    }

    /// The one-time move of `backend`'s history from `oldname` to `mint123`, made in some clone.
    fn migrate(
        backend: &Store,
        graph: Option<&Projector>,
    ) -> Result<Option<(usize, mcpserver::Emitted)>, Box<dyn std::error::Error>> {
        let clone = Stamp::of_clone("/work/a", "host", None);
        migrate_project_identity(backend, "mint123", "oldname", graph, clone)
    }

    #[test]
    fn migrate_project_identity_renames_legacy_history_and_records_a_decision() {
        use rigger::eventstore::ExpectedRevision;
        let backend = Store::open(":memory:").unwrap();
        // Pre-spec-09 history under the legacy basename namespace.
        backend
            .append(
                "proj-oldname-run",
                ExpectedRevision::Any,
                &[Event::new("UnitStarted", b"{}".to_vec())],
            )
            .unwrap();

        let moved = migrate(&backend, None).unwrap();
        assert_eq!(
            moved.map(|(n, decision)| (n, decision.fold)),
            Some((
                1,
                contextgraph::Fold::NotFolded(crate::test_support::unwired())
            )),
            "one legacy stream renamed; with no graph wired its decision says it was not folded"
        );

        // The legacy namespace is now empty; the minted namespace holds the history.
        assert!(backend
            .read_stream("proj-oldname-run", 0, Direction::Forward)
            .unwrap()
            .is_empty());
        let migrated = backend
            .read_stream("proj-mint123-run", 0, Direction::Forward)
            .unwrap();
        assert!(
            migrated.iter().any(|e| e.type_ == "UnitStarted"),
            "the original history moved to the minted namespace"
        );
        assert!(
            migrated
                .iter()
                .any(|e| e.type_ == contextgraph::TYPE_DECISION_MADE),
            "the migration is recorded as a DecisionMade in the minted namespace"
        );

        // Idempotent: a second open sees the legacy namespace empty and does nothing.
        assert_eq!(migrate(&backend, None).unwrap(), None);
    }

    #[test]
    fn migrate_project_identity_refuses_when_both_namespaces_hold_history() {
        use rigger::eventstore::ExpectedRevision;
        let backend = Store::open(":memory:").unwrap();
        backend
            .append(
                "proj-oldname-run",
                ExpectedRevision::Any,
                &[Event::new("A", b"".to_vec())],
            )
            .unwrap();
        backend
            .append(
                "proj-mint123-run",
                ExpectedRevision::Any,
                &[Event::new("B", b"".to_vec())],
            )
            .unwrap();

        let err = migrate(&backend, None).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("mint123") && msg.contains("oldname"),
            "the refusal names BOTH identities; got: {msg}"
        );
        // Nothing was renamed - both namespaces are intact.
        assert_eq!(
            backend
                .read_stream("proj-oldname-run", 0, Direction::Forward)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            backend
                .read_stream("proj-mint123-run", 0, Direction::Forward)
                .unwrap()
                .len(),
            1
        );
    }

    /// A pre-mint deployment under its basename identity `oldname`, in `dir`: one event on the
    /// legacy `proj-oldname-run` stream and one decision (`pre-d`, governing `pre.rs`) folded
    /// into the graph tagged `oldname`. Returns the store and the graph's path.
    fn pre_mint_deployment(dir: &Path) -> (Store, String) {
        use rigger::eventstore::ExpectedRevision;
        let store_path = dir.join("events.db");
        let graph_path = dir.join("graph.db").to_str().unwrap().to_string();
        let backend = Store::open(store_path.to_str().unwrap()).unwrap();
        backend
            .append(
                "proj-oldname-run",
                ExpectedRevision::Any,
                &[Event::new("UnitStarted", b"{}".to_vec())],
            )
            .unwrap();
        let legacy_graph = Projector::open(&graph_path, "oldname").unwrap();
        let payload = serde_json::json!({
            "id": "pre-d", "summary": "s", "governs": ["pre.rs"], "supersedes": "",
        });
        let mut e = Event::new(
            contextgraph::TYPE_DECISION_MADE,
            serde_json::to_vec(&payload).unwrap(),
        );
        e.position = 1;
        crate::test_support::folds(&legacy_graph, std::slice::from_ref(&e));
        (backend, graph_path)
    }

    /// Run the identity migration `oldname` -> `mint123` over `backend` wired to `graph`, and
    /// assert it renamed the one legacy stream and folded its decision into `graph` (`why` names
    /// the scenario).
    fn migrates_one_stream_folding_into(backend: &Store, graph: &Projector, why: &str) {
        let moved = migrate(backend, Some(graph)).unwrap();
        assert_eq!(
            moved.map(|(n, decision)| (n, decision.fold)),
            Some((1, contextgraph::Fold::Folded)),
            "{why}, and its decision folds into the wired graph"
        );
    }

    #[test]
    fn migrate_project_identity_rekeys_graph_rows_so_pre_mint_history_is_not_orphaned() {
        // Spec 28 GC5 (backward-compat): a single-project deployment behaves EXACTLY as before,
        // even across the spec-09 identity mint. The identity migration renames event STREAMS
        // (`rename_stream_prefix`), but the graph folds incrementally, so the renamed streams are
        // NEVER re-folded - its pre-mint rows keep the legacy scope. Once the read filter
        // (criterion 2) scopes reads to the minted identity, that pre-mint history would be
        // SILENTLY ORPHANED. `migrate_project_identity` must therefore re-key the graph rows the
        // same way it renames the streams, so the minted read still returns the pre-mint history.
        let dir = tempfile::tempdir().unwrap();
        // The deployment runs under its basename identity "oldname": it appends a stream under
        // the legacy namespace and folds a decision into the graph tagged "oldname".
        let (backend, graph_path) = pre_mint_deployment(dir.path());
        let graph_path = graph_path.as_str();

        // It then mints `.rigger/project.id`: the migration opens the graph under the MINTED
        // identity and migrates. Before the re-key fix the graph rows kept the legacy scope, so
        // the minted read returned nothing - the pre-mint history was orphaned.
        let graph = Projector::open(graph_path, "mint123").unwrap();
        migrates_one_stream_folding_into(
            &backend,
            &graph,
            "the one legacy stream is renamed to the minted namespace",
        );

        // Backward-compat: the minted projector still returns the pre-mint decision and its
        // governed file - the single-project deployment behaves EXACTLY as before the mint.
        let g = graph.subgraph(&["pre.rs".to_string()], 2).unwrap();
        assert!(
            g.nodes.iter().any(|n| n.id == "pre-d"),
            "the pre-mint decision is re-keyed to the minted scope and stays reachable, got {g:?}"
        );
        assert!(
            g.nodes.iter().any(|n| n.id == "pre.rs"),
            "the pre-mint governed file is re-keyed too, got {g:?}"
        );
        assert_eq!(
            graph.resolve("pre-d").unwrap().as_deref(),
            Some("pre-d"),
            "the pre-mint node resolves under the minted identity after migration"
        );
    }

    #[test]
    fn migrate_project_identity_rekeys_the_graph_before_the_irreversible_stream_rename() {
        use rigger::eventstore::ExpectedRevision;
        // Spec 28 GC5 (backward-compat), crash-safety ORDERING. The identity migration mutates
        // TWO databases with no shared transaction: it re-keys the graph (graph.db) and renames
        // the event streams (events.db). `decide_migration` returns `Rename` ONLY while the legacy
        // namespace still holds streams, and `rename_stream_prefix` is the SOLE step that clears
        // it - so the rename is the irreversible commit point and MUST run LAST. Were the rename
        // to run first, a graph re-key that then failed (a composite-key collision in any re-keyed
        // table, or a locked shared backend) would leave the streams renamed but the graph rows
        // un-re-keyed, and because the legacy namespace is now empty a re-open would NoOp forever,
        // permanently orphaning the pre-mint graph history under the minted read filter. Pin the
        // ordering: a FAILED re-key must leave the stream rename UNCOMMITTED, so the whole
        // migration stays retryable on recovery.
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("events.db");
        let graph_path = dir.path().join("graph.db");
        let store_path = store_path.to_str().unwrap();
        let graph_path = graph_path.to_str().unwrap();

        // Pre-mint history under the legacy basename identity "oldname": a stream plus a folded
        // decision (its node "pre-d" and its governed-file node).
        let backend = Store::open(store_path).unwrap();
        backend
            .append(
                "proj-oldname-run",
                ExpectedRevision::Any,
                &[Event::new("UnitStarted", b"{}".to_vec())],
            )
            .unwrap();
        let apply_pre_d = |g: &Projector, pos: u64, governs: &str| {
            let payload = serde_json::json!({
                "id": "pre-d", "summary": "s", "governs": [governs], "supersedes": "",
            });
            let mut e = Event::new(
                contextgraph::TYPE_DECISION_MADE,
                serde_json::to_vec(&payload).unwrap(),
            );
            e.position = pos;
            crate::test_support::folds(g, std::slice::from_ref(&e));
        };
        {
            let legacy_graph = Projector::open(graph_path, "oldname").unwrap();
            apply_pre_d(&legacy_graph, 1, "pre.rs");
        }

        // Force the graph re-key to FAIL: seed the MINTED scope with a node whose id ("pre-d")
        // collides with a legacy node, so `migrate_project`'s `UPDATE nodes SET project=minted`
        // hits the composite `(id, project)` primary key and errors (the whole re-key transaction
        // rolls back atomically). A collision on a node's key is one of the `migrate_project` Err
        // paths the design flags; one on any other re-keyed table's key fails the same way.
        let graph = Projector::open(graph_path, "mint123").unwrap();
        apply_pre_d(&graph, 2, "other.rs");

        // The migration must ERROR (the re-key cannot complete)...
        let err = migrate(&backend, Some(&graph)).unwrap_err();
        assert!(
            !err.to_string().is_empty(),
            "the failed graph re-key surfaces an error"
        );

        // ...and because the re-key runs BEFORE the rename, the irreversible stream rename never
        // committed: the legacy namespace is STILL populated and the minted namespace is STILL
        // empty, so a re-open decides `Rename` again and the migration is retryable. (Under the
        // rejected ordering the rename committed first, emptying the legacy namespace and stranding
        // the graph forever.)
        assert!(
            !backend
                .read_stream("proj-oldname-run", 0, Direction::Forward)
                .unwrap()
                .is_empty(),
            "the stream rename did NOT commit when the graph re-key failed (rename must run last)"
        );
        assert!(
            backend
                .read_stream("proj-mint123-run", 0, Direction::Forward)
                .unwrap()
                .is_empty(),
            "the aborted migration moved no history into the minted namespace"
        );
    }

    #[test]
    fn migrate_project_identity_recovers_from_a_crash_between_the_rekey_and_the_rename() {
        // Spec 28 GC5 (backward-compat), crash-safety RECOVERY. Because the graph re-key runs
        // BEFORE the irreversible stream rename, a crash in the window (graph re-key committed, the
        // rename not yet) leaves the legacy namespace still populated. Recovery therefore decides
        // `Rename` again, REPLAYS the idempotent re-key (which now moves 0 rows, never a duplicate
        // or a collision), and completes the rename - so the pre-mint history stays visible under
        // the minted read filter, exactly as before the mint.
        let dir = tempfile::tempdir().unwrap();
        let (backend, graph_path) = pre_mint_deployment(dir.path());
        let graph_path = graph_path.as_str();

        // Reproduce the crash-window STATE the correct ordering leaves behind: the graph re-key
        // committed (both pre-mint nodes are already at minted) but the stream rename did not.
        let graph = Projector::open(graph_path, "mint123").unwrap();
        assert_eq!(
            graph.migrate_project("oldname", "mint123").unwrap(),
            2,
            "the crash lands AFTER the graph re-key: the two pre-mint nodes are already at minted"
        );
        assert!(
            !backend
                .read_stream("proj-oldname-run", 0, Direction::Forward)
                .unwrap()
                .is_empty(),
            "the crash lands BEFORE the rename: the legacy namespace is still populated"
        );

        // Recovery: re-run the migration. It decides `Rename` again (legacy still populated),
        // replays the idempotent re-key, and completes the rename that the crash interrupted.
        migrates_one_stream_folding_into(
            &backend,
            &graph,
            "recovery completes the stream rename the crash interrupted",
        );
        // The re-key was a clean 0-row no-op on the recovery replay: a further replay still moves
        // nothing (idempotent), so recovery never duplicated or re-moved a row.
        assert_eq!(
            graph.migrate_project("oldname", "mint123").unwrap(),
            0,
            "the graph re-key is idempotent: once re-keyed, replays move 0 rows"
        );

        // Backward-compat holds after recovery: the minted read still returns the pre-mint history
        // (exactly one un-duplicated decision node), and the rename completed.
        let g = graph.subgraph(&["pre.rs".to_string()], 2).unwrap();
        assert_eq!(
            g.nodes.iter().filter(|n| n.id == "pre-d").count(),
            1,
            "exactly one pre-mint decision node is reachable under minted (no duplicate), got {g:?}"
        );
        assert_eq!(
            graph.resolve("pre-d").unwrap().as_deref(),
            Some("pre-d"),
            "the pre-mint node resolves under the minted identity after recovery"
        );
        assert!(
            backend
                .read_stream("proj-oldname-run", 0, Direction::Forward)
                .unwrap()
                .is_empty(),
            "the legacy namespace is empty after the recovered rename"
        );
        assert!(
            backend
                .read_stream("proj-mint123-run", 0, Direction::Forward)
                .unwrap()
                .iter()
                .any(|e| e.type_ == "UnitStarted"),
            "the pre-mint history now lives under the minted namespace"
        );
    }

    /// Find `name`'s outcome in an [`install_skills`] result's outcomes, panicking if the registry
    /// somehow did not install it - a test-only convenience so each assertion below reads
    /// by skill name rather than by a brittle vec index.
    fn outcome_for<'a>(
        outcomes: &'a [(&'static str, InstallOutcome)],
        name: &str,
    ) -> &'a InstallOutcome {
        &outcomes
            .iter()
            .find(|e| e.0 == name)
            .unwrap_or_else(|| panic!("{name} missing from install_skills output"))
            .1
    }

    /// The `using-rigger` entry's [`rigger::docs::SkillEntry`], for tests that need to
    /// render it directly (registry order is not pinned, so callers look it up by name).
    fn registry_entry(name: &str) -> rigger::docs::SkillEntry {
        rigger::docs::skill_registry()
            .into_iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("{name} missing from the skill registry"))
    }

    /// Spec 20, unit 3; spec 68, criterion 1: `rigger setup` installs EVERY registry
    /// skill. `using-rigger` lands at `.claude/skills/using-rigger/SKILL.md` (a loadable
    /// skill the host auto-discovers), and it carries the rendered skill (loadable
    /// frontmatter) PLUS the operator-binary prohibition. Install is re-runnable: absent -> Installed, unchanged -> a silent no-op that
    /// does not even move the mtime, drifted -> Refreshed.
    #[test]
    fn setup_installs_the_using_rigger_skill() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = skill_install_path(root, "using-rigger");
        assert_eq!(
            path,
            root.join(".claude")
                .join("skills")
                .join("using-rigger")
                .join("SKILL.md"),
            "the skill installs at .claude/skills/using-rigger/SKILL.md"
        );

        // 1. Absent -> a fresh install carrying the rendered skill (loadable frontmatter),
        //    byte-identical to a fresh default render (no overlay in this repo).
        let outcomes = install_skills(root)
            .expect("installing writes every skill file")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "using-rigger"),
            InstallOutcome::Installed,
            "the first install reports a fresh install"
        );
        let installed = std::fs::read_to_string(&path).unwrap();
        assert!(
            installed.starts_with("---\nname: using-rigger\n"),
            "the installed skill must open with its loadable frontmatter; got: {}",
            &installed[..installed.len().min(60)]
        );
        assert_eq!(
            installed,
            registry_entry("using-rigger").render(&docs_context()),
            "with no overlay the installed skill is the default code-derived render"
        );
        assert!(
            installed.contains(rigger::docs::OPERATOR_BINARY_PROHIBITION),
            "the installed skill must carry the operator-binary prohibition"
        );

        // 2. Already current -> a silent no-op that does not move the mtime.
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let outcomes = install_skills(root)
            .expect("a no-op rerun must succeed")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "using-rigger"),
            InstallOutcome::AlreadyCurrent,
            "an up-to-date skill must be detected as current"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before,
            "an up-to-date skill must NOT be rewritten (its mtime must not move)"
        );

        // 3. Drifted -> refreshed to the rendered skill.
        std::fs::write(&path, "stale hand-edit\n").unwrap();
        let outcomes = install_skills(root)
            .expect("re-install must succeed")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "using-rigger"),
            InstallOutcome::Refreshed,
            "a drifted skill must be refreshed"
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            registry_entry("using-rigger").render(&docs_context()),
            "refreshing must overwrite the drift with the rendered skill"
        );
    }

    /// Spec 66, criterion 1 (SKILL IS A REGISTRY ENTRY): `planning-a-spec` is enumerated by
    /// [`rigger::docs::skill_registry`] exactly once, and it travels through the
    /// registry's OWN generic surfaces - [`install_skills`] and [`write_docs`] - the SAME
    /// two calls that install and render every other entry, with no planning-specific
    /// install code anywhere: neither function has a `planning`-named branch, arm, or
    /// helper (each loops `for entry in rigger::docs::skill_registry()`, see their doc
    /// comments), and no `install_planning_a_spec`-shaped function exists in this crate.
    /// This test's claim is narrower than the sibling `using-rigger` coverage above (whose
    /// job is proving the generic install/render contract exists at all - registry
    /// mechanics are spec 68's, not this spec's): here the claim is only that
    /// planning-a-spec RIDES that contract - its installed bytes, its rendered bytes, and
    /// its install/rerun semantics (Installed -> AlreadyCurrent, drift -> Refreshed) are
    /// byte-for-byte and behaviorally identical to going through
    /// [`registry_entry`]`("planning-a-spec").render(&docs_context())`, the exact generic
    /// per-entry render path.
    #[test]
    fn planning_a_spec_installs_and_renders_through_the_registry_with_no_planning_specific_code() {
        let registry = rigger::docs::skill_registry();
        assert_eq!(
            registry
                .iter()
                .filter(|e| e.name == "planning-a-spec")
                .count(),
            1,
            "planning-a-spec must be enumerated by the skill registry exactly once"
        );

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let expected_render = registry_entry("planning-a-spec").render(&docs_context());

        // `rigger setup` (install_skills) installs it at the registry's OWN generic path -
        // the same loop iteration that installs using-rigger and every other entry, with no
        // separate call or branch for planning-a-spec.
        let install_path = skill_install_path(root, "planning-a-spec");
        let outcomes = install_skills(root)
            .expect("installing writes every skill file")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "planning-a-spec"),
            InstallOutcome::Installed,
            "the first install reports a fresh install"
        );
        assert_eq!(
            std::fs::read_to_string(&install_path).unwrap(),
            expected_render,
            "the installed planning-a-spec skill must be the registry's own generic render, \
             not a planning-specific rendering path"
        );

        // Non-destructive rerun: the same no-op contract as every other entry - a rerun does
        // not even move the mtime, proving there is no separate planning-specific install
        // path with its own (possibly divergent) rerun behavior.
        let before = std::fs::metadata(&install_path)
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let outcomes = install_skills(root)
            .expect("a no-op rerun must succeed")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "planning-a-spec"),
            InstallOutcome::AlreadyCurrent,
            "an up-to-date planning-a-spec skill must be detected as current"
        );
        assert_eq!(
            std::fs::metadata(&install_path)
                .unwrap()
                .modified()
                .unwrap(),
            before,
            "an up-to-date planning-a-spec skill must NOT be rewritten"
        );

        // Drifted -> refreshed to the registry's own render, same as every other entry.
        std::fs::write(&install_path, "stale hand-edit\n").unwrap();
        let outcomes = install_skills(root)
            .expect("re-install must succeed")
            .outcomes;
        assert_eq!(
            *outcome_for(&outcomes, "planning-a-spec"),
            InstallOutcome::Refreshed,
            "a drifted planning-a-spec skill must be refreshed"
        );
        assert_eq!(
            std::fs::read_to_string(&install_path).unwrap(),
            expected_render,
            "refreshing must overwrite the drift with the registry's own render"
        );

        // `rigger docs` (write_docs) renders it at the registry's OWN committed path -
        // skill_source_rel, the same naming convention every entry shares - byte-identical
        // to what `rigger setup` installed.
        let written = write_docs(root).expect("write_docs must render every registry entry");
        let source_path = root.join(skill_source_rel("planning-a-spec"));
        assert!(
            written.contains(&source_path),
            "write_docs must render planning-a-spec at the registry's own committed path"
        );
        assert_eq!(
            std::fs::read_to_string(&source_path).unwrap(),
            expected_render,
            "rigger docs must render planning-a-spec through the registry's own generic \
             render, identical to what rigger setup installed"
        );
    }

    /// Spec 20, unit 3; spec 68, criterion 1 (overlay honored per entry): a project
    /// overlay adds this repo's specifics - the base branch and where specs live - into
    /// EVERY installed skill WITHOUT editing the shared discipline source.
    /// `.rigger/docs-overlay.yml` declares the two repo facts; they override the
    /// code-derived context BEFORE each render, so an installed skill that carries the
    /// fact (`using-rigger`) reflects it while the shared render still defaults for a repo
    /// with no overlay.
    #[test]
    fn setup_skill_install_applies_the_project_overlay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            rigger_path(root, DOCS_OVERLAY_FILE),
            "base_ref: work/trunk\nspecs_location: requirements/\n",
        )
        .unwrap();

        install_skills(root).expect("installing with an overlay must succeed");
        let installed = std::fs::read_to_string(skill_install_path(root, "using-rigger")).unwrap();

        // The repo specifics appear in the installed skill...
        assert!(
            installed.contains("work/trunk"),
            "the overlay base branch must flow into the installed skill"
        );
        assert!(
            installed.contains("requirements/"),
            "the overlay specs location must flow into the installed skill"
        );
        // ...and they REPLACE the shared defaults (the override is real, not additive).
        assert!(
            !installed.contains(DEFAULT_BASE_REF),
            "the overlay base branch must REPLACE the default base ref"
        );

        // The shared discipline source is untouched: docs_context() still yields the
        // defaults, and a repo with no overlay renders those defaults.
        assert_eq!(docs_context().base_ref, DEFAULT_BASE_REF);
        assert_eq!(docs_context().specs_location, DEFAULT_SPECS_LOCATION);
        assert!(
            rigger::docs::render_using_rigger_skill(&docs_context()).contains(DEFAULT_BASE_REF),
            "the shared render is unchanged; the overlay only overrode the install"
        );
    }

    /// Install every skill under a fresh project whose overlay file reads `overlay`, then
    /// assert the installed `planning-a-spec` is the shipped render with `list` - the project's
    /// constraint block - set between step 6 and step 7, while `rigger docs` still writes the
    /// committed source without it.
    fn assert_installed_planning_skill_carries(overlay: &str, list: &str) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(rigger_path(root, DOCS_OVERLAY_FILE), overlay).unwrap();
        install_skills(root).expect("installing with the overlay must succeed");
        let shipped = registry_entry("planning-a-spec").render(&docs_context());
        assert_eq!(
            std::fs::read_to_string(skill_install_path(root, "planning-a-spec")).unwrap(),
            crate::test_support::planning_skill_carrying(&shipped, list),
            "the installed planning-a-spec must carry the overlay's constraints under step 6"
        );
        write_docs(root).expect("write_docs must render every registry entry");
        assert_eq!(
            std::fs::read_to_string(root.join(skill_source_rel("planning-a-spec"))).unwrap(),
            shipped,
            "rigger docs must render the committed planning-a-spec without the overlay"
        );
    }

    rigger::test_cases! {
        /// Spec 121, criterion 13 (THE PLANNING SKILL CARRIES THE PROJECT'S CONSTRAINTS): an
        /// overlay that declares no `global_constraints` installs step 6 with no project list.
        an_overlay_without_global_constraints_installs_no_project_list:
            assert_installed_planning_skill_carries("specs_location: requirements/\n", "");
        /// Spec 121, criterion 13: an empty `global_constraints` list installs no project list
        /// either, not a "This project's:" line with nothing under it.
        an_empty_global_constraints_list_installs_no_project_list:
            assert_installed_planning_skill_carries("global_constraints: []\n", "");
        /// Spec 121, criterion 13: one declared constraint installs as one `- ` line under
        /// "This project's:", right after step 6.
        one_global_constraint_installs_under_step_6: assert_installed_planning_skill_carries(
            "global_constraints:\n  - Every lane green.\n",
            "This project's:\n- Every lane green.\n\n",
        );
    }

    /// A record that names a spec in the default specs location is about that spec to `rigger peers
    /// spec:<number>`: the domain, which cannot read this constant, spells the directory's name alike.
    #[test]
    fn a_label_reads_a_spec_in_the_default_specs_location() {
        let named =
            rigger::labels::Label::of_named_spec(&format!("{DEFAULT_SPECS_LOCATION}7-x.md"));
        assert_eq!(named, Some("spec:7".parse().unwrap()));
    }

    /// The overlay overrides ONLY the fields it declares: a partial overlay (base_ref
    /// only) leaves specs_location at the shared default, so a repo customizes just the
    /// facts it differs on.
    #[test]
    fn docs_overlay_overrides_only_declared_fields() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            rigger_path(root, DOCS_OVERLAY_FILE),
            "base_ref: only-base\n",
        )
        .unwrap();

        let mut ctx = docs_context();
        read_docs_overlay(root)
            .expect("a valid partial overlay reads")
            .apply(&mut ctx);
        assert_eq!(ctx.base_ref, "only-base", "declared field is overridden");
        assert_eq!(
            ctx.specs_location, DEFAULT_SPECS_LOCATION,
            "an undeclared field keeps the shared default"
        );

        // An absent overlay file yields no overrides (the common case, not an error).
        let empty = tempfile::tempdir().unwrap();
        let none = read_docs_overlay(empty.path()).expect("an absent overlay is not an error");
        let mut ctx2 = docs_context();
        none.apply(&mut ctx2);
        assert_eq!(
            ctx2,
            docs_context(),
            "no overlay leaves the context unchanged"
        );
    }

    /// A PRESENT but malformed overlay is a LOUD error naming the file, never a silent
    /// skip that would install a skill missing the repo specifics the author asked for.
    #[test]
    fn docs_overlay_malformed_is_a_loud_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            rigger_path(root, DOCS_OVERLAY_FILE),
            "base_ref: [not, a, string]\n",
        )
        .unwrap();
        let err = read_docs_overlay(root).expect_err("a malformed overlay must fail loudly");
        assert!(
            err.to_string().contains("docs-overlay.yml"),
            "the error must name the overlay file; got: {err}"
        );
    }

    /// A PRODUCER'S OUTPUT IS THE SPECS LOCATION THE PROJECT DECLARES: the spawn host every
    /// command resolves carries the overlay's `specs_location`, spelled relative to the root with
    /// `/` between its parts and one closing `/`, and `specs/` when the project declares none; a
    /// location naming no directory inside the project fails the resolution, naming the overlay,
    /// and fails `rigger setup`'s skill install the same way. An installed skill names the
    /// location as the spawn host carries it.
    #[test]
    fn a_producers_output_is_the_specs_location_the_project_declares() {
        // Each row: the case, the overlay (none for no file), and the output the host carries or
        // the declared location the error quotes.
        let rows: [(&str, Option<&str>, Result<&str, &str>); 10] = [
            ("no overlay", None, Ok("specs/")),
            (
                "an overlay declaring no location",
                Some("base_ref: main\n"),
                Ok("specs/"),
            ),
            (
                "a location with its closing slash",
                Some("specs_location: requirements/\n"),
                Ok("requirements/"),
            ),
            (
                "a location without it",
                Some("specs_location: requirements\n"),
                Ok("requirements/"),
            ),
            (
                "a location spelled from the root",
                Some("specs_location: ./docs//requirements/\n"),
                Ok("docs/requirements/"),
            ),
            (
                "a location spelled with backslashes",
                Some("specs_location: 'docs\\requirements\\'\n"),
                Ok("docs/requirements/"),
            ),
            (
                "an empty location",
                Some("specs_location: ''\n"),
                Err("\"\""),
            ),
            (
                "the root itself",
                Some("specs_location: ./\n"),
                Err("\"./\""),
            ),
            (
                "an absolute location",
                Some("specs_location: /abs/\n"),
                Err("\"/abs/\""),
            ),
            (
                "a location stepping out of the project",
                Some("specs_location: docs/../../x/\n"),
                Err("\"docs/../../x/\""),
            ),
        ];
        for (case, overlay, expected) in rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            if let Some(overlay) = overlay {
                std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
                std::fs::write(rigger_path(root, DOCS_OVERLAY_FILE), overlay).unwrap();
            }
            let expected = expected.map(str::to_string).map_err(|declared| {
                format!(
                    "{}: specs_location {declared} names no directory inside the project",
                    rigger_path(root, DOCS_OVERLAY_FILE).display()
                )
            });
            assert_eq!(
                spawn_host(&config::Defaults::default(), root, root)
                    .map(|host| host.producer_output)
                    .map_err(|e| e.to_string()),
                expected,
                "{case}"
            );
            assert_eq!(
                install_skills(root).map(|_| ()).map_err(|e| e.to_string()),
                expected.clone().map(|_| ()),
                "{case}: rigger setup installs no skill naming a location every later command \
                 refuses"
            );
            if let Ok(output) = &expected {
                let installed =
                    std::fs::read_to_string(skill_install_path(root, "using-rigger")).unwrap();
                assert!(
                    installed.contains(&format!("This repo keeps its specs in {output}.")),
                    "{case}: the installed using-rigger names the location as every command \
                     spells it"
                );
            }
        }
    }

    /// Spec 05, criterion 4 and spec 121, criterion 14: `rigger setup` reports an install step's
    /// outcome as a change only when the step installed, refreshed or took back what it writes; an
    /// already-current file and a project copy installed in place of a skill are states it reports
    /// nothing for.
    #[test]
    fn an_install_outcome_is_a_change_only_when_it_installs_refreshes_or_removes() {
        for (outcome, change) in [
            (InstallOutcome::Installed, true),
            (InstallOutcome::Refreshed, true),
            (InstallOutcome::AlreadyCurrent, false),
            (InstallOutcome::ProjectCopy, false),
            (InstallOutcome::Removed, true),
        ] {
            assert_eq!(outcome.is_change(), change, "{outcome:?} is a change");
        }
    }

    /// The bytes a project copy under `.rigger/skills/` holds in the shadow tests below: no
    /// overlay fact, no stamped prohibition, and one byte that is not UTF-8, so only a verbatim
    /// byte copy installs them.
    const PROJECT_SKILL_COPY: &[u8] = b"---\ndescription: this project's own copy, installed \
        verbatim\n---\nNo overlay, no stamped prohibition, and one byte that is not UTF-8: \xff\n";

    /// Spec 121, criterion 14 (A PROJECT SKILL SHADOWS THE SHIPPED ONE): with each of `seeds`
    /// under the root (a root-relative path holding its bytes, or an empty directory for `None`),
    /// [`install_skills`] installs the `shadow` entry's project copy byte for byte and every other
    /// registry entry's shipped render, reporting the shadow `ProjectCopy` and every other entry
    /// `Installed` in registry order, and returns exactly `strays`; `.claude/skills/` then holds
    /// exactly the registry's names, so a stray installs nothing. A second install writes nothing:
    /// the shadow is still `ProjectCopy`, every other entry `AlreadyCurrent`, the strays the same
    /// and no installed file's mtime moved. `rigger docs` ([`write_docs`]) then writes every
    /// registry skill's shipped render, the shadowed one's included.
    fn assert_skill_shadow(
        seeds: &[(&str, Option<&[u8]>)],
        shadow: Option<(&str, &[u8])>,
        strays: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (rel, bytes) in seeds {
            match bytes {
                Some(bytes) => write_file(&root.join(rel), bytes),
                None => std::fs::create_dir_all(root.join(rel)).unwrap(),
            }
        }
        let names: Vec<&'static str> = rigger::docs::skill_registry()
            .iter()
            .map(|e| e.name)
            .collect();
        let shipped = |name: &str| registry_entry(name).render(&docs_context()).into_bytes();
        let copy_of = |name: &str| shadow.filter(|(shadowed, _)| *shadowed == name);
        let outcomes = |unshadowed: InstallOutcome| -> Vec<(&'static str, InstallOutcome)> {
            names
                .iter()
                .map(|&name| match copy_of(name) {
                    Some(_) => (name, InstallOutcome::ProjectCopy),
                    None => (name, unshadowed),
                })
                .collect()
        };
        let mtimes = || -> Vec<std::time::SystemTime> {
            names
                .iter()
                .map(|&name| {
                    std::fs::metadata(skill_install_path(root, name))
                        .unwrap()
                        .modified()
                        .unwrap()
                })
                .collect()
        };
        let strays: Vec<String> = strays.iter().map(|stray| stray.to_string()).collect();

        let first = install_skills(root).expect("installing beside project skill copies succeeds");
        assert_eq!(
            (first.outcomes, first.strays),
            (outcomes(InstallOutcome::Installed), strays.clone()),
            "the first install's outcomes and strays"
        );
        assert_eq!(
            names
                .iter()
                .map(|&name| (name, std::fs::read(skill_install_path(root, name)).unwrap()))
                .collect::<Vec<_>>(),
            names
                .iter()
                .map(|&name| (name, copy_of(name).map_or_else(|| shipped(name), |c| c.1.to_vec())))
                .collect::<Vec<_>>(),
            "the shadow installs its project copy verbatim and every other skill its shipped render"
        );
        assert_eq!(
            std::fs::read_dir(root.join(".claude").join("skills"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect::<std::collections::BTreeSet<String>>(),
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<std::collections::BTreeSet<String>>(),
            "only the registry's skills install; a stray installs nothing"
        );

        let before = mtimes();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second = install_skills(root).expect("a rerun beside project skill copies succeeds");
        assert_eq!(
            (second.outcomes, second.strays),
            (outcomes(InstallOutcome::AlreadyCurrent), strays),
            "a rerun's outcomes and strays"
        );
        assert_eq!(mtimes(), before, "a rerun writes no installed skill");

        write_docs(root).expect("rigger docs renders beside project skill copies");
        assert_eq!(
            names
                .iter()
                .map(|&name| (
                    name,
                    std::fs::read(root.join(skill_source_rel(name))).unwrap()
                ))
                .collect::<Vec<_>>(),
            names
                .iter()
                .map(|&name| (name, shipped(name)))
                .collect::<Vec<_>>(),
            "rigger docs renders every skill's shipped text, never a project copy"
        );
    }

    rigger::test_cases! {
        /// No `.rigger/skills/` at all: every registry skill installs its shipped render and
        /// nothing is a stray.
        no_project_skill_home_installs_every_shipped_render:
            assert_skill_shadow(&[], None, &[]);
        /// A copy at the exact name installs verbatim in place of that skill alone; a near name
        /// beside it shadows nothing and is the one stray.
        a_project_copy_at_the_exact_name_shadows_the_shipped_skill:
            assert_skill_shadow(
                &[
                    (".rigger/skills/using-rigger/SKILL.md", Some(PROJECT_SKILL_COPY)),
                    (".rigger/skills/using-riggers/SKILL.md", Some(PROJECT_SKILL_COPY)),
                ],
                Some(("using-rigger", PROJECT_SKILL_COPY)),
                &[".rigger/skills/using-riggers"],
            );
        /// A near name - another letter case, a trailing space that is never trimmed, one more
        /// letter - shadows nothing and is a stray.
        a_near_name_shadows_nothing_and_is_a_stray:
            assert_skill_shadow(
                &[
                    (".rigger/skills/Using-rigger/SKILL.md", Some(PROJECT_SKILL_COPY)),
                    (".rigger/skills/using-rigger /SKILL.md", Some(PROJECT_SKILL_COPY)),
                    (".rigger/skills/using-riggers/SKILL.md", Some(PROJECT_SKILL_COPY)),
                ],
                None,
                &[
                    ".rigger/skills/Using-rigger",
                    ".rigger/skills/using-rigger ",
                    ".rigger/skills/using-riggers",
                ],
            );
        /// A registry-named directory holding no `SKILL.md`, a plain file named by a registry
        /// entry and a plain file naming none each shadow nothing and are strays.
        an_entry_holding_no_project_copy_shadows_nothing_and_is_a_stray:
            assert_skill_shadow(
                &[
                    (".rigger/skills/planning-a-spec", None),
                    (".rigger/skills/using-rigger", Some(PROJECT_SKILL_COPY)),
                    (".rigger/skills/README.md", Some(b"notes\n")),
                ],
                None,
                &[
                    ".rigger/skills/README.md",
                    ".rigger/skills/planning-a-spec",
                    ".rigger/skills/using-rigger",
                ],
            );
    }

    /// Spec 121, criterion 14 (a shadow kept, then DROPPED): while `planning-a-spec`'s project
    /// copy is in place, a hand-edit of its installed file is rewritten to the copy, still
    /// `ProjectCopy`; once the copy is deleted the next install refreshes the installed file to
    /// the shipped render and lists no stray.
    #[test]
    fn a_shadow_rewrites_a_hand_edit_and_once_deleted_gives_way_to_the_shipped_render() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let copy = root.join(".rigger/skills/planning-a-spec");
        write_file(&copy.join("SKILL.md"), PROJECT_SKILL_COPY);
        let installed = skill_install_path(root, "planning-a-spec");
        install_skills(root).expect("installing the shadow succeeds");

        std::fs::write(&installed, "an operator's hand-edit\n").unwrap();
        let kept = install_skills(root).expect("a rerun beside the shadow succeeds");
        assert_eq!(
            (
                *outcome_for(&kept.outcomes, "planning-a-spec"),
                std::fs::read(&installed).unwrap()
            ),
            (InstallOutcome::ProjectCopy, PROJECT_SKILL_COPY.to_vec()),
            "a hand-edit of a shadowed skill is rewritten to the project copy"
        );

        std::fs::remove_dir_all(&copy).unwrap();
        let dropped = install_skills(root).expect("a rerun after the copy is deleted succeeds");
        assert_eq!(
            (
                *outcome_for(&dropped.outcomes, "planning-a-spec"),
                dropped.strays,
                std::fs::read_to_string(&installed).unwrap()
            ),
            (
                InstallOutcome::Refreshed,
                Vec::<String>::new(),
                registry_entry("planning-a-spec").render(&docs_context())
            ),
            "a deleted project copy gives way to the shipped render"
        );
    }

    /// Spec 121, criterion 14 (an unreadable project copy): with the root-relative `seeded` made
    /// a directory where a file is read (`dir`) or a file where a directory is listed,
    /// [`install_skills`] fails naming that path with the error reading it gives, and installs no
    /// shipped `using-rigger` in place of a copy it could not read.
    fn assert_install_skills_refuses(seeded: &str, dir: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let error = crate::test_support::seed_unreadable_project_skill(root, seeded, dir);
        assert_eq!(
            install_skills(root).err().map(|e| e.to_string()),
            Some(format!(
                "setup: reading {}: {error}",
                root.join(seeded).display()
            )),
            "setup fails naming the path it could not read"
        );
        assert!(
            !skill_install_path(root, "using-rigger").exists(),
            "no shipped render installs in place of an unreadable project copy"
        );
    }

    rigger::test_cases! {
        /// A `SKILL.md` that is a directory cannot be read as a project copy.
        a_project_copy_that_is_a_directory_fails_setup_naming_it:
            assert_install_skills_refuses(".rigger/skills/using-rigger/SKILL.md", true);
        /// A `.rigger/skills` that is a plain file cannot be read as the project's skill home.
        a_project_skill_home_that_is_a_file_fails_setup_naming_it:
            assert_install_skills_refuses(".rigger/skills", false);
    }

    /// Spec 48, SECRETS DISCIPLINE (the permission-hygiene rung): the store-connection secret file
    /// carries a credential, so the resolver flags it when it is readable by users other than its
    /// owner. Owner-only modes (`0o600` and friends) are clean; any group-read or other-read bit
    /// exposes the secret and must be flagged. Pins the exact threshold so the nudge neither
    /// false-positives on a locked-down file nor misses an exposed one.
    #[cfg(unix)]
    #[test]
    fn a_group_or_other_readable_secret_file_mode_is_flagged_owner_only_is_not() {
        use super::conn_file_is_group_or_other_readable as exposed;
        // Owner-only: the credential is not exposed.
        assert!(!exposed(0o600), "0o600 (owner rw) is owner-only");
        assert!(!exposed(0o700), "0o700 (owner rwx) is owner-only");
        assert!(!exposed(0o400), "0o400 (owner read) is owner-only");
        // Any group-read or other-read bit exposes the credential.
        assert!(exposed(0o640), "0o640 grants group read");
        assert!(exposed(0o604), "0o604 grants other read");
        assert!(
            exposed(0o644),
            "0o644 (a default umask) grants group+other read"
        );
        assert!(exposed(0o444), "0o444 is world-readable");
    }

    use rigger::metrics::{GateCounts, SpawnTiming};
    use std::collections::BTreeMap;

    /// `format_stats` must surface ALL FOUR required metrics - first-pass yield,
    /// per-gate remediation (pass/fail) counts, escalation rate, and review
    /// approve/reject - from a fully-populated `Metrics` value. This pins the CLI
    /// contract for `rigger stats` (the spec's "stats prints the four metrics")
    /// without touching the filesystem.
    #[test]
    fn format_stats_prints_all_four_metrics() {
        let mut gates = BTreeMap::new();
        gates.insert("build".to_string(), GateCounts { pass: 4, fail: 1 });
        gates.insert("clippy".to_string(), GateCounts { pass: 3, fail: 2 });
        let m = Metrics {
            units_started: 4,
            first_pass_clean: 3,
            gates,
            units_escalated: 1,
            review_approve: 5,
            review_reject: 2,
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");

        // 1. First-pass yield: 3/4 = 75.0%, with the fraction shown.
        assert!(
            out.contains("first-pass yield   75.0% (3/4 units clean on the first pass)"),
            "first-pass yield line missing/wrong:\n{out}"
        );
        // 2. Escalation rate: 1/4 = 25.0%, with the fraction shown.
        assert!(
            out.contains("escalation rate    25.0% (1/4 units escalated to a human)"),
            "escalation rate line missing/wrong:\n{out}"
        );
        // 3. Review approve/reject counts.
        assert!(
            out.contains("review             5 approved / 2 rejected"),
            "review approve/reject line missing/wrong:\n{out}"
        );
        // 4. Per-gate remediation counts: one line per gate (fail = remediation),
        // sorted by gate id (build before clippy).
        assert!(
            out.contains("build            4 pass / 1 fail / 5 total"),
            "build gate line missing/wrong:\n{out}"
        );
        assert!(
            out.contains("clippy           3 pass / 2 fail / 5 total"),
            "clippy gate line missing/wrong:\n{out}"
        );
        let build_at = out.find("build ").expect("build gate present");
        let clippy_at = out.find("clippy ").expect("clippy gate present");
        assert!(build_at < clippy_at, "gates must be sorted by id:\n{out}");
    }

    /// A zeroed `Metrics` (the shape `project(&[])` returns) must render guarded,
    /// NaN-free output: 0.0% rates and a "no gate runs" line, never `NaN%` from a
    /// divide-by-zero or an empty/blank gates section.
    #[test]
    fn format_stats_handles_zeroed_metrics_without_nan() {
        let out = format_stats(&Metrics::default()).join("\n");
        assert!(out.contains("first-pass yield   0.0%"), "{out}");
        assert!(out.contains("escalation rate    0.0%"), "{out}");
        assert!(
            out.contains("review             0 approved / 0 rejected"),
            "{out}"
        );
        assert!(
            out.contains("gates              (no gate runs recorded)"),
            "a run with no gate runs must say so, not print a blank section:\n{out}"
        );
        assert!(
            !out.to_lowercase().contains("nan"),
            "rates must be guarded, never NaN:\n{out}"
        );
    }

    /// `m`'s printed canary scorecard, one line per row.
    fn canary_scorecard(m: &metrics::CanaryMetrics) -> String {
        format_canary_stats(m).join("\n")
    }

    /// The findings-volume section renders each `(tier, count)` finding count raised this run.
    fn assert_findings_raised_render(counts: &[(&str, u64)]) {
        let mut m = metrics::CanaryMetrics::default();
        for (tier, count) in counts {
            m.findings_raised.insert(tier.to_string(), *count);
        }
        let out = canary_scorecard(&m);
        assert!(
            out.contains("findings raised by tier"),
            "the findings-volume section must appear:\n{out}"
        );
        for (tier, count) in counts {
            assert!(
                out.contains(&format!("{tier:<16} {count}")),
                "{tier}'s aggregated finding count must render (an honest 0 included):\n{out}"
            );
        }
    }

    rigger::test_cases! {
        /// spec 61, FINDINGS VOLUME criterion: the per-tier finding count `project_canary`
        /// aggregates onto `CanaryMetrics::findings_raised` must reach the printed scorecard,
        /// exactly like every other canary measure `format_canary_stats` renders.
        format_canary_stats_reports_findings_raised_by_tier:
            assert_findings_raised_render(&[("lens", 7), ("adversary", 4)]);
        /// A tier that raised nothing this run still renders its honest `0` (mirrors the
        /// catch-rate section's own `0/N` discipline) rather than a blank or omitted line.
        format_canary_stats_reports_a_zero_findings_count_honestly:
            assert_findings_raised_render(&[("lens", 0), ("adversary", 0)]);
    }

    /// A never-populated scorecard omits every one of `sections` entirely (`why`).
    fn assert_empty_scorecard_omits(sections: &[&str], why: &str) {
        let out = canary_scorecard(&metrics::CanaryMetrics::default());
        for section in sections {
            assert!(!out.contains(section), "{why}:\n{out}");
        }
    }

    rigger::test_cases! {
        /// No findings-volume section at all when the metrics carry none - a caller that never
        /// populated the map (e.g. an older/foreign scorecard) gets the pre-existing render
        /// unchanged rather than an empty header with nothing under it.
        format_canary_stats_omits_the_findings_volume_section_when_empty:
            assert_empty_scorecard_omits(
            &["findings raised by tier"],
            "an empty findings_raised map must not print a bare header",
        );
    }

    /// spec 61, NO FAKE ZEROS criterion: a tier whose catch count is 0 AND the run
    /// recorded at least one correctly-rejected item with no measured attribution must
    /// render `n/a` with a reason, NEVER a fake `0/N (0.0%)` - the exact real-run
    /// misdiagnosis the spec's bug report names. A sibling tier that DID measure a catch
    /// (caught > 0) still renders its real percentage even in the same scorecard.
    #[test]
    fn format_canary_stats_renders_na_for_a_tier_with_unattributed_correct_rejects() {
        let mut m = metrics::CanaryMetrics::default();
        m.tier_catch.insert(
            "lens".to_string(),
            metrics::TierCatch {
                caught: 0,
                planted: 3,
            },
        );
        m.tier_catch.insert(
            "adversary".to_string(),
            metrics::TierCatch {
                caught: 2,
                planted: 3,
            },
        );
        m.unattributed_correct_rejects = 2;
        let out = format_canary_stats(&m).join("\n");
        assert!(
            out.contains(&format!("{:<16} n/a", "lens"))
                && out.to_lowercase().contains("no measured tier attribution"),
            "an unmeasured tier catch rate must render n/a with a reason, not 0/N:\n{out}"
        );
        assert!(
            !out.contains("0/3 (0.0%)"),
            "the fake-zero percentage must never appear for the unmeasured tier:\n{out}"
        );
        assert!(
            out.contains(&format!("{:<16} 2/3 (66.7%)", "adversary")),
            "a tier with a real measured catch still renders its true rate:\n{out}"
        );
    }

    /// A genuine `0/N (0.0%)` - no unattributed correct rejections anywhere in the run -
    /// is a REAL measurement (the tier looked and truly caught nothing) and must keep
    /// rendering the honest percentage, not n/a. This is the regression guard that keeps
    /// the n/a branch from swallowing every zero.
    #[test]
    fn format_canary_stats_renders_the_real_zero_when_attribution_was_fully_measured() {
        let mut m = metrics::CanaryMetrics::default();
        m.tier_catch.insert(
            "lens".to_string(),
            metrics::TierCatch {
                caught: 0,
                planted: 2,
            },
        );
        // unattributed_correct_rejects left at its Default of 0.
        let out = format_canary_stats(&m).join("\n");
        assert!(
            out.contains(&format!("{:<16} 0/2 (0.0%)", "lens")),
            "a genuinely-measured zero catch rate must still print 0/N (0.0%):\n{out}"
        );
        assert!(
            !out.to_lowercase().contains("n/a"),
            "n/a must not appear when every item's attribution was measured:\n{out}"
        );
    }

    /// Over `controls` known-good control items, `false_positives` of them wrongly rejected, the
    /// summary renders its control/false-positive line with the `approved` and `rejected` counts.
    fn assert_control_line(controls: u64, false_positives: u64, approved: &str, rejected: &str) {
        let out = canary_scorecard(&metrics::CanaryMetrics {
            controls,
            control_false_positives: false_positives,
            ..Default::default()
        });
        assert!(
            out.contains("control items") && out.contains("false positive"),
            "the control/false-positive line must appear on the summary:\n{out}"
        );
        assert!(out.contains(approved), "{approved} must render:\n{out}");
        assert!(
            out.contains(rejected),
            "{rejected} must render honestly, never omitted:\n{out}"
        );
    }

    rigger::test_cases! {
        /// spec 61, FALSE POSITIVES criterion: a rejected known-good control must render its own
        /// control/false-positive line on the summary, visible at the same glance as the catch
        /// rate - computed purely from `CanaryMetrics::controls`/`control_false_positives`
        /// (themselves folded from `CanaryOutcome`'s existing `planted`/`verdict_approved`
        /// fields; no new `CanaryOutcome` field). Distinct from the NO FAKE ZEROS criterion's
        /// per-tier n/a branch and the FINDINGS VOLUME criterion's finding-count aggregate.
        format_canary_stats_reports_control_items_and_false_positives:
            assert_control_line(3, 2, "1/3 approved", "2 false positive");
        /// A run with no false positives still renders the control line, with an honest `0` -
        /// mirroring the findings-volume section's own "unmeasured tier reports an honest 0, not
        /// an absent key" discipline. Not the NO FAKE ZEROS n/a case: a control's approve/reject
        /// verdict is always recorded by the adjudicator, never subject to a missing-attribution
        /// failure the way tier catch counts are.
        format_canary_stats_reports_zero_false_positives_honestly:
            assert_control_line(4, 0, "4/4 approved", "0 false positive");
    }

    /// MODEL PINNING criterion (spec 61 c7): the scorecard header names binary build,
    /// corpus hash, and every tier's resolved model id once a run has recorded one -
    /// including a tier the header reported no id for, which must render honestly as
    /// `unmeasured` rather than a blank or a fabricated value.
    #[test]
    fn format_canary_stats_reports_the_model_pinning_header_when_present() {
        let mut resolved_models = BTreeMap::new();
        resolved_models.insert("lens".to_string(), "resolved-lens".to_string());
        resolved_models.insert("adversary".to_string(), String::new());
        resolved_models.insert("adjudicator".to_string(), "resolved-adj".to_string());
        let m = metrics::CanaryMetrics {
            binary_build: "rigger 1.2.3 (build abcdef)".to_string(),
            corpus_hash: "deadbeef".to_string(),
            resolved_models,
            ..Default::default()
        };
        let out = format_canary_stats(&m).join("\n");
        assert!(
            out.contains("binary build       rigger 1.2.3 (build abcdef)"),
            "{out}"
        );
        assert!(out.contains("corpus hash        deadbeef"), "{out}");
        assert!(
            out.contains(&format!("{:<16} resolved-lens", "lens")),
            "{out}"
        );
        assert!(
            out.contains(&format!("{:<16} unmeasured", "adversary")),
            "an unreported tier renders honestly, never a fake id:\n{out}"
        );
        assert!(
            out.contains(&format!("{:<16} resolved-adj", "adjudicator")),
            "{out}"
        );
    }

    rigger::test_cases! {
        /// A run that never recorded a header event (a legacy stream, or `rigger stats
        /// --canary` on a never-run project) must not fabricate one - the section is omitted
        /// entirely, byte-for-byte like the pre-MODEL-PINNING render.
        format_canary_stats_omits_the_model_pinning_header_when_the_run_never_recorded_one:
            assert_empty_scorecard_omits(
            &["binary build", "resolved model by tier"],
            "a legacy/never-run scorecard must not fabricate a header",
        );
    }

    /// spec 17 criterion 4c: the runtime parallelism-retention metric must REACH an operator on
    /// the production `rigger stats` render (previously it was computed by `metrics::project` but
    /// no path surfaced it). A MEASURED retention shows a row with the co-schedulable share and
    /// no threshold or WARN at any value; and an UNMEASURED retention (`None` - a
    /// `grep` or `nop` run records no `BlastRadiusComputed` audit) OMITS the row entirely,
    /// so the default `rigger stats` output is byte-for-byte unchanged.
    #[test]
    fn format_stats_surfaces_parallelism_retention_with_no_threshold() {
        // Measured: a row with the share, no WARN.
        let healthy = Metrics {
            parallelism_retention: Some(0.95),
            ..Default::default()
        };
        let out = format_stats(&healthy).join("\n");
        assert!(
            out.contains("parallelism        95.0%"),
            "a measured retention must appear on an operator-visible stats row:\n{out}"
        );
        assert!(!out.contains("WARN"), "no retention warns:\n{out}");

        // Measured low: the share is shown, still with no WARN.
        let serializing = Metrics {
            parallelism_retention: Some(0.5),
            ..Default::default()
        };
        let out = format_stats(&serializing).join("\n");
        assert!(
            out.contains("parallelism        50.0%"),
            "a low retention share is shown:\n{out}"
        );
        assert!(!out.contains("WARN"), "no retention warns:\n{out}");

        // Unmeasured (a `grep` or `nop` run): no retention row at all.
        let unmeasured = Metrics {
            parallelism_retention: None,
            ..Default::default()
        };
        let out = format_stats(&unmeasured).join("\n");
        assert!(
            !out.contains("parallelism"),
            "an unmeasured retention (a `grep` or `nop` run) must omit the row:\n{out}"
        );
    }

    /// spec 61 SPAWN TIMING: `rigger stats` renders the per-agent (spawn-role) duration
    /// aggregate - mean/count/total - and separately discloses how many recorded requests
    /// went unanswered (excluded from every aggregate above, reported as its own count so a
    /// dead worker never masquerades as a zero-duration measurement).
    #[test]
    fn format_stats_surfaces_spawn_timing_and_reports_unpaired_separately() {
        let mut spawn_timing = BTreeMap::new();
        spawn_timing.insert(
            "implementer".to_string(),
            SpawnTiming {
                count: 1,
                total: std::time::Duration::from_secs(10),
            },
        );
        spawn_timing.insert(
            "adversary".to_string(),
            SpawnTiming {
                count: 2,
                total: std::time::Duration::from_secs(10),
            },
        );
        let m = Metrics {
            spawn_timing,
            unpaired_spawns: 1,
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");
        assert!(
            out.contains("implementer          10.0s avg / 1 spawns / 10.0s total"),
            "implementer spawn-timing row missing/wrong:\n{out}"
        );
        assert!(
            out.contains("adversary            5.0s avg / 2 spawns / 10.0s total"),
            "adversary spawn-timing row (mean=5.0s) missing/wrong:\n{out}"
        );
        assert!(
            out.contains("1 unpaired spawn request"),
            "the unpaired count must be disclosed on its own:\n{out}"
        );
        let implementer_at = out.find("implementer ").expect("implementer row present");
        let unpaired_at = out.find("unpaired").expect("unpaired disclosure present");
        assert!(
            implementer_at < unpaired_at,
            "aggregates must render before the unpaired disclosure:\n{out}"
        );
    }

    /// A run with no recorded spawn requests at all renders a clear "no recorded spawns" line
    /// rather than an empty section or a spurious unpaired count.
    #[test]
    fn format_stats_spawn_timing_reports_no_spawns_when_none_recorded() {
        let out = format_stats(&Metrics::default()).join("\n");
        assert!(
            out.contains("spawn timing       (no recorded spawns)"),
            "a run with no spawn requests must say so plainly, not print a blank section:\n{out}"
        );
    }

    /// The "no recorded spawns" line is gated on BOTH `spawn_timing` being empty AND
    /// `unpaired_spawns == 0` (an AND, not an OR): a run with a paired aggregate but zero
    /// unpaired requests must still render the aggregate (not the "no recorded spawns"
    /// line), and must NOT render the unpaired disclosure either.
    #[test]
    fn format_stats_spawn_timing_no_spawns_line_requires_both_empty_and_zero_unpaired() {
        let mut spawn_timing = BTreeMap::new();
        spawn_timing.insert(
            "implementer".to_string(),
            SpawnTiming {
                count: 1,
                total: std::time::Duration::from_secs(3),
            },
        );
        let m = Metrics {
            spawn_timing,
            unpaired_spawns: 0,
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");
        assert!(
            !out.contains("(no recorded spawns)"),
            "a run with a real paired aggregate must not say nothing was recorded:\n{out}"
        );
        assert!(
            out.contains("implementer          3.0s avg / 1 spawns / 3.0s total"),
            "the aggregate must still render:\n{out}"
        );
        assert!(
            !out.contains("unpaired spawn request"),
            "zero unpaired requests must not render an unpaired disclosure:\n{out}"
        );
    }

    /// The "no recorded spawns" line is gated on `unpaired_spawns == 0`, not merely on
    /// `spawn_timing` being empty: a run where every recorded request went unanswered
    /// (spawn_timing empty, unpaired_spawns > 0) must NOT claim nothing was recorded - it
    /// must render the (empty) aggregate header plus the unpaired disclosure.
    #[test]
    fn format_stats_spawn_timing_all_unpaired_is_not_reported_as_no_spawns() {
        let m = Metrics {
            spawn_timing: BTreeMap::new(),
            unpaired_spawns: 2,
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");
        assert!(
            !out.contains("(no recorded spawns)"),
            "an all-unpaired run must not claim nothing was recorded:\n{out}"
        );
        assert!(
            out.contains("2 unpaired spawn request"),
            "the 2 unanswered requests must be disclosed:\n{out}"
        );
    }

    /// The parallelism-retention line: `None` when unmeasured, and the measured share with no
    /// `WARN` at any value.
    #[test]
    fn parallelism_retention_line_states_the_share_with_no_threshold() {
        assert!(
            parallelism_retention_line(&Metrics {
                parallelism_retention: None,
                ..Default::default()
            })
            .is_none(),
            "an unmeasured retention yields no line (nothing to surface)"
        );
        let healthy = parallelism_retention_line(&Metrics {
            parallelism_retention: Some(0.9),
            ..Default::default()
        })
        .expect("a measured retention yields a line");
        assert!(
            healthy.contains("90.0%") && !healthy.contains("WARN"),
            "a retention shows the share without a warning: {healthy}"
        );
        let low = parallelism_retention_line(&Metrics {
            parallelism_retention: Some(0.4),
            ..Default::default()
        })
        .expect("a measured retention yields a line");
        assert!(
            low.contains("40.0%") && !low.contains("WARN"),
            "a low retention shows the share without a warning: {low}"
        );
    }

    /// A retention reading explains itself: when some grounded units have an EMPTY radius (their
    /// criterion names no code, so under the partition each runs alone), the line says how many
    /// of how many.
    #[test]
    fn parallelism_retention_line_counts_the_units_whose_radius_is_empty() {
        let line = parallelism_retention_line(&Metrics {
            parallelism_retention: Some(0.0),
            grounded_units: 20,
            empty_radii: 2,
            ..Default::default()
        })
        .expect("a measured retention yields a line");
        assert!(
            line.contains("2 of 20 grounded units name no code"),
            "the line counts the empty radii: {line}"
        );
        let none_empty = parallelism_retention_line(&Metrics {
            parallelism_retention: Some(0.9),
            grounded_units: 10,
            ..Default::default()
        })
        .expect("a measured retention yields a line");
        assert!(
            !none_empty.contains("name no code"),
            "no empty radius, no count: {none_empty}"
        );
    }

    /// A run whose recorded radii were taken under no declared partition says so instead of a
    /// share, since no radius held a unit apart; a declared partition, or a log whose radii do
    /// not record the fact, keeps the share.
    #[test]
    fn parallelism_retention_line_says_when_no_partition_was_declared() {
        let line = |partitioned| {
            parallelism_retention_line(&Metrics {
                parallelism_retention: Some(0.5),
                grounded_units: 4,
                partitioned,
                ..Default::default()
            })
            .expect("a measured retention yields a line")
        };
        assert_eq!(
            line(Some(false)),
            "partition not declared: no stage asks for by-blast-radius, so the radii of 4 \
             grounded units held none apart"
        );
        for partitioned in [Some(true), None] {
            assert!(
                line(partitioned).starts_with("50.0% of grounded units stay co-schedulable"),
                "{partitioned:?}: {}",
                line(partitioned)
            );
        }
    }

    /// A run whose `lens:sdet` finding survival reads `raised`/`upheld` across `adjudications`
    /// recorded verdicts, `unattributed` upheld findings carrying no actor.
    fn sdet_review(raised: u64, upheld: u64, adjudications: u64, unattributed: u64) -> Metrics {
        let mut finding_survival = BTreeMap::new();
        finding_survival.insert(
            "lens:sdet".to_string(),
            metrics::FindingCounts { raised, upheld },
        );
        Metrics {
            review_quality: metrics::ReviewQuality {
                finding_survival,
                adjudications,
                upheld_unattributed: unattributed,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// `m`'s printed stats, one line per row.
    fn stats_text(m: &Metrics) -> String {
        format_stats(m).join("\n")
    }

    /// spec 11 remediation: a workflow-driver run has findings but records NO adjudicator
    /// verdict (no SpawnResult), so the upheld-based folds are unfed. The render must
    /// DISCLOSE that honestly rather than let a reader misread the 0% survival as the
    /// adjudicator having discarded every finding.
    #[test]
    fn stats_discloses_when_no_verdict_was_recorded_on_this_driver() {
        let out = stats_text(&sdet_review(3, 0, 0, 0));
        assert!(
            out.contains("no adjudicator verdict recorded on this run's driver"),
            "an in-process run with findings but no recorded verdict must disclose the unfed numerator:\n{out}"
        );

        // With a verdict recorded (the courier path), the disclosure is suppressed.
        let out = stats_text(&sdet_review(3, 2, 1, 0));
        assert!(
            !out.contains("no adjudicator verdict recorded"),
            "a run WITH a recorded verdict must not print the disclosure:\n{out}"
        );
    }

    /// spec 11 remediation (the reject this unit fixes): a run RECORDS an adjudicator verdict
    /// (adjudications > 0) yet folds ZERO upheld per actor because the upheld findings carry
    /// no attribution on this log (the empty-actor sentinel dropped them - the dominant shape
    /// on a real aggregate store). The prior guard keyed the disclosure on `adjudications == 0`
    /// only, so this case rendered an all-zero survival / "-" cost panel with NO disclosure -
    /// the exact "review upheld nothing" misread this unit exists to prevent. The render must
    /// now DISCLOSE the unfed numerator whenever an all-zero-upheld panel hides a dropped
    /// numerator, and stay SILENT only when the adjudicator genuinely upheld nothing.
    #[test]
    fn stats_discloses_unfed_numerator_when_verdict_recorded_but_findings_unattributed() {
        // A verdict WAS recorded ... but the findings it upheld are unattributed here.
        let mut m = sdet_review(3, 0, 1, 2);
        m.review_reject = 5;
        for (tier, spawns) in [("lens", 2), ("adjudicator", 1)] {
            m.review_quality
                .tier_cost
                .insert(tier.to_string(), metrics::TierCost { spawns, upheld: 0 });
        }
        let out = stats_text(&m);
        assert!(
            out.contains("unfed upheld numerator"),
            "an all-zero-upheld panel with a recorded verdict but unattributed upheld findings must disclose the unfed numerator:\n{out}"
        );
        assert!(
            out.contains("2 upheld finding(s) carry no attribution"),
            "the disclosure must name the count of dropped upheld findings:\n{out}"
        );
        assert!(
            !out.contains("no adjudicator verdict recorded"),
            "with a verdict recorded, the disclosure must not claim none was recorded:\n{out}"
        );

        // A verdict that recorded and GENUINELY upheld nothing (nothing dropped) is NOT unfed;
        // its 0% is honest, so the render must stay silent rather than cry an unfed numerator.
        let out = stats_text(&sdet_review(3, 0, 1, 0));
        assert!(
            !out.contains("unfed upheld numerator"),
            "a genuine all-discard verdict (nothing upheld, nothing dropped) must not claim an unfed numerator:\n{out}"
        );
    }

    /// spec 11 remediation (adv-u1r-cause-split-folds-undisclosed-on-cli): a rejection's cause
    /// folds only from a RECORDED adjudicator reject verdict, so on a real aggregate store the
    /// cause panel accounts for far fewer rejects than `review_reject` (e.g. `spec-ambiguity 1`
    /// beside `64 rejected`). The render must disclose the unfed remainder so the cause panel
    /// is never misread as the full reject breakdown.
    #[test]
    fn stats_discloses_cause_split_remainder_when_fewer_causes_than_rejects() {
        let mut rejections_by_cause = BTreeMap::new();
        rejections_by_cause.insert("spec-ambiguity".to_string(), 1u64);
        let m = Metrics {
            review_reject: 64,
            review_quality: metrics::ReviewQuality {
                rejections_by_cause,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");
        assert!(
            out.contains("cause folded for 1/64 review rejects"),
            "a cause panel accounting for fewer rejects than review_reject must disclose the remainder:\n{out}"
        );
        assert!(
            out.contains("the other 63 carry no recorded verdict cause"),
            "the disclosure must name the unfed remainder count:\n{out}"
        );

        // When every reject carries a folded cause, no remainder disclosure fires.
        let mut rejections_by_cause = BTreeMap::new();
        rejections_by_cause.insert("genuine-defect".to_string(), 2u64);
        let m = Metrics {
            review_reject: 2,
            review_quality: metrics::ReviewQuality {
                rejections_by_cause,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = format_stats(&m).join("\n");
        assert!(
            !out.contains("carry no recorded verdict cause"),
            "with every reject's cause folded, no remainder disclosure should fire:\n{out}"
        );
    }

    #[test]
    fn baseline_run_slice_selects_a_run_by_id_including_a_middle_run() {
        // A multi-run store. An explicit id answers THAT run's records even for a MIDDLE run - so
        // replaying an OLD run never folds the newer runs appended after it, nor another clone's
        // interleaved with it - while `latest` selects the newest run and an unknown id (or
        // empty stream) is None.
        let rs = |run: &str| {
            Event::new(
                runscope::TYPE_RUN_STARTED,
                serde_json::to_vec(&serde_json::json!({"run": run, "criteria": []})).unwrap(),
            )
        };
        let unit = |id: &str| {
            Event::new(
                ledger::TYPE_UNIT_STARTED,
                serde_json::to_vec(&serde_json::json!({"id": id, "agent": "w"})).unwrap(),
            )
        };
        let events = vec![
            rs("run-A"),
            unit("a1"),
            rs("run-B"),
            unit("b1"),
            unit("b2"),
            rs("run-C"),
            unit("c1"),
        ];

        let b = baseline_run_slice(&events, "run-B").expect("run-B exists");
        assert_eq!(b.len(), 3, "run-B is its RunStarted plus its two units");
        assert_eq!(b[0].type_, runscope::TYPE_RUN_STARTED);
        assert!(String::from_utf8_lossy(&b[1].data).contains("b1"));
        assert!(
            !b.iter()
                .any(|e| String::from_utf8_lossy(&e.data).contains("c1")),
            "run-C is excluded from run-B's slice"
        );
        assert_eq!(
            baseline_run_slice(&events, "run-A").unwrap().len(),
            2,
            "the first run is bounded by run-B's boundary"
        );
        let latest = baseline_run_slice(&events, "latest").unwrap();
        assert!(String::from_utf8_lossy(&latest[1].data).contains("c1"));
        assert!(baseline_run_slice(&events, "run-Z").is_none(), "unknown id");
        assert!(baseline_run_slice(&[], "latest").is_none(), "empty stream");
        let no_run = [unit("a1"), unit("a2")];
        assert_eq!(baseline_run_slice(&no_run, "latest"), Some(no_run.to_vec()));

        let of = |run: &str, event: Event| event.with_meta(runscope::META_RUN_ID, run);
        let ours = [of("ours", rs("ours")), of("ours", unit("u1"))];
        let theirs = [of("theirs", rs("theirs")), of("theirs", unit("u1"))];
        let [[our_start, our_unit], [their_start, their_unit]] = [ours.clone(), theirs.clone()];
        let interleaved = [our_start, their_start, our_unit, their_unit];
        for (run, records) in [("ours", &ours), ("theirs", &theirs), ("latest", &theirs)] {
            let slice = baseline_run_slice(&interleaved, run);
            assert_eq!(
                slice.as_deref(),
                Some(&records[..]),
                "{run} among the other's"
            );
        }
    }

    /// THE JUDGE (spec 163): an item's judged tip is answered only for a done run whose recorded
    /// base resolves and names no item, where that base holds the item's work or the run's landing
    /// was recorded by hand and the item gained no commit since; every other arm answers why the
    /// item is kept, in git's words where git refused.
    #[test]
    fn item_landed_answers_the_tip_only_for_a_done_run_on_its_base() {
        let repo = tempfile::tempdir().unwrap();
        let desk = repo.path().to_str().unwrap();
        init_committed_repo(repo.path(), "a.txt", "a\n");
        let git = |args: &[&str]| {
            git_ok(repo.path(), args);
        };
        git(&["branch", "-M", "main"]);
        for item in ["rigger/item/landed", "rigger/item/-no-spec"] {
            git(&["branch", item]);
        }
        // An item with a commit of its own, the base never taking it.
        git(&["checkout", "-q", "-b", "rigger/item/off"]);
        write_file(&repo.path().join("off.txt"), b"off\n");
        git(&["add", "off.txt"]);
        git(&["commit", "-q", "-m", "off"]);
        // An item of a history unrelated to the base's.
        git(&["checkout", "-q", "--orphan", "rigger/item/orphan"]);
        git(&["commit", "-q", "-m", "orphan"]);
        git(&["checkout", "-q", "main"]);
        let tip = |item: &str| rigger::worktree::branch_tip(desk, item).unwrap();
        let main = tip("main");
        let plain = tempfile::tempdir().unwrap();
        let nowhere = plain.path().to_str().unwrap();
        let run = |spec: &str, base: &str| crate::test_support::item_run("r1", spec, base, true);
        let refused = |e: rigger::worktree::Error| Err(e.to_string());
        let mut garbled = run("specs/x.md", "main");
        garbled.truncate(1);
        garbled.push(crate::test_support::ev(ledger::TYPE_UNIT_STARTED, "{"));
        let mut redone = run("specs/x.md", "main");
        redone.extend(crate::test_support::item_run(
            "r2",
            "specs/x.md",
            "main",
            false,
        ));
        // The item's done run, then a run of another spec on another base, its unit open.
        let mut then_another = run("specs/landed.md", "main");
        then_another.extend(crate::test_support::item_run(
            "r2",
            "specs/y.md",
            "other",
            false,
        ));
        // The item's done run, then a RunStarted that does not decode.
        let mut then_garbled = run("specs/landed.md", "main");
        then_garbled.push(crate::test_support::ev(
            runscope::TYPE_RUN_STARTED,
            r#"{"spec":"specs/landed.md"}"#,
        ));
        // An earlier run of the item whose unit u0 never lands, then its done run.
        let mut early_open = crate::test_support::item_run("r0", "specs/landed.md", "main", false);
        early_open[1] =
            crate::test_support::ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u0","agent":"worker"}"#);
        early_open.extend(run("specs/landed.md", "main"));
        // The item's run, its unit open, among the records of another clone's run, whose unit of the
        // same name landed after the item's run started.
        let [mine, theirs] = [("r1", "specs/x.md"), ("r2", "specs/y.md")].map(|(run, spec)| {
            let clone = format!("/work/{run}");
            crate::test_support::item_run(run, spec, "main", true)
                .into_iter()
                .map(|event| crate::test_support::of_run(event, run, &clone))
                .collect::<Vec<Event>>()
        });
        let among_anothers = vec![
            theirs[0].clone(),
            mine[0].clone(),
            theirs[1].clone(),
            mine[1].clone(),
            theirs[2].clone(),
        ];
        // The item's done run, its landing recorded after another clone's run started.
        let landed = run("specs/landed.md", "main")
            .into_iter()
            .map(|event| crate::test_support::of_run(event, "r1", "/work/r1"));
        let mut landed_among_anothers: Vec<Event> = landed.collect();
        landed_among_anothers.insert(2, theirs[0].clone());
        // The item's run, which defers two gates to its end, its one unit landed after one of them
        // passed.
        let mut gates_to_pass = run("specs/landed.md", "main");
        let passed = crate::test_support::ev(
            contextgraph::TYPE_GATE_VERDICT,
            r#"{"gate":"late","pass":true}"#,
        );
        let key = ledger::deferred_gate_verdict_key("late");
        gates_to_pass.insert(2, passed.with_meta(conductor::META_REPLAY_KEY, key));
        gates_to_pass.push(crate::test_support::ev(
            ledger::TYPE_DAG_RECORDED,
            r#"{"units":["u1"],"deferred":["scan","late"]}"#,
        ));
        // The run of the item `spec` names, then its landing recorded this many seconds from now,
        // by hand or by rigger. Every commit and move of the fixture's is made about now.
        let hour = std::time::Duration::from_secs(3600);
        let now = std::time::SystemTime::now();
        let (before, after) = (now - hour, now + hour);
        let by_hand = |at| Event {
            recorded_at: at,
            ..crate::test_support::landed_by_hand("r1", "main")
        };
        let by_rigger = |at| {
            let landed = runscope::landing::Landed {
                run: "r1".to_string(),
                base: "main".to_string(),
                commit: main.clone(),
            };
            Event {
                recorded_at: at,
                ..runscope::landing::entry(&run("specs/off.md", "main")[0], &landed)
            }
        };
        let with = |mut events: Vec<Event>, landings: Vec<Event>| {
            events.extend(landings);
            events
        };
        let off = || run("specs/off.md", "main");
        let later_commits = || Err(crate::test_support::HOLDS_LATER_COMMITS.to_string());
        // (row, desk, item, events, the answer)
        type Row<'a> = (
            &'a str,
            &'a str,
            &'a str,
            Vec<Event>,
            Result<String, String>,
        );
        let rows: Vec<Row> = vec![
            (
                "no run names the item",
                desk,
                "rigger/item/x",
                run("specs/y.md", "main"),
                Err("no run in the log names it".into()),
            ),
            (
                "a RunStarted that does not decode",
                desk,
                "rigger/item/x",
                vec![crate::test_support::ev(
                    runscope::TYPE_RUN_STARTED,
                    r#"{"spec":"specs/x.md"}"#,
                )],
                Err("no run in the log names it".into()),
            ),
            (
                "a run recording no base",
                desk,
                "rigger/item/x",
                run("specs/x.md", ""),
                Err("run r1 recorded no base".into()),
            ),
            (
                "a done run whose recorded base is its own item",
                desk,
                "rigger/item/x",
                run("specs/x.md", "rigger/item/x"),
                Err(
                    "run r1 recorded the item rigger/item/x as its base, and a base naming an \
                     item lands nothing"
                        .into(),
                ),
            ),
            (
                "a base that does not resolve",
                desk,
                "rigger/item/x",
                run("specs/x.md", "gone"),
                Err("the base gone run r1 recorded does not resolve".into()),
            ),
            (
                "a desk holding no repository",
                nowhere,
                "rigger/item/x",
                run("specs/x.md", "main"),
                refused(rigger::worktree::object_id(nowhere, "main^{commit}").unwrap_err()),
            ),
            (
                "a lifecycle payload the ledger refuses",
                desk,
                "rigger/item/x",
                garbled,
                Err(
                    "run r1's unit lifecycle could not be read: EOF while parsing an object \
                     at line 1 column 1"
                        .into(),
                ),
            ),
            (
                "an earlier run done and the last not",
                desk,
                "rigger/item/x",
                redone,
                Err("run r2 is not done".into()),
            ),
            (
                "a run whose end-of-run gates have no pass since its last landing",
                desk,
                "rigger/item/landed",
                gates_to_pass,
                Err(
                    "run r1 is not done: no pass of its end-of-run gate(s) late, scan is recorded \
                     since its last landing"
                        .into(),
                ),
            ),
            (
                "an open run among another clone's landing of a unit of the same name",
                desk,
                "rigger/item/x",
                among_anothers,
                Err("run r1 is not done".into()),
            ),
            (
                "a done run whose landing follows another clone's start",
                desk,
                "rigger/item/landed",
                landed_among_anothers,
                Ok(main.clone()),
            ),
            (
                "an item with no branch",
                desk,
                "rigger/item/x",
                run("specs/x.md", "main"),
                refused(rigger::worktree::branch_tip(desk, "rigger/item/x").unwrap_err()),
            ),
            (
                "an orphan item",
                desk,
                "rigger/item/orphan",
                run("specs/orphan.md", "main"),
                refused(
                    rigger::worktree::on_the_base(desk, &tip("rigger/item/orphan"), &main)
                        .unwrap_err(),
                ),
            ),
            (
                "a done run whose item is off its base",
                desk,
                "rigger/item/off",
                run("specs/off.md", "main"),
                Err("not on main".into()),
            ),
            (
                "a done run whose item is on its base",
                desk,
                "rigger/item/landed",
                run("specs/landed.md", "main"),
                Ok(main.clone()),
            ),
            (
                "a done run followed by another spec's open run on another base",
                desk,
                "rigger/item/landed",
                then_another,
                Ok(main.clone()),
            ),
            (
                "a done run followed by a RunStarted that does not decode",
                desk,
                "rigger/item/landed",
                then_garbled,
                Ok(main.clone()),
            ),
            (
                "an earlier run whose unit never landed, then the done run",
                desk,
                "rigger/item/landed",
                early_open,
                Ok(main.clone()),
            ),
            (
                "a done spec-less run",
                desk,
                "rigger/item/-no-spec",
                run("", "main"),
                Ok(main.clone()),
            ),
            (
                "an item off its base, its landing recorded by hand since",
                desk,
                "rigger/item/off",
                with(off(), vec![by_hand(after)]),
                Ok(tip("rigger/item/off")),
            ),
            (
                "an item git cannot judge, its landing recorded by hand since",
                desk,
                "rigger/item/orphan",
                with(run("specs/orphan.md", "main"), vec![by_hand(after)]),
                Ok(tip("rigger/item/orphan")),
            ),
            (
                "an item off its base that gained commits once its landing was recorded by hand",
                desk,
                "rigger/item/off",
                with(off(), vec![by_hand(before)]),
                later_commits(),
            ),
            (
                "an item on its base that gained commits once its landing was recorded by hand",
                desk,
                "rigger/item/landed",
                with(run("specs/landed.md", "main"), vec![by_hand(before)]),
                Ok(main.clone()),
            ),
            (
                "an item off its base whose landing rigger found",
                desk,
                "rigger/item/off",
                with(off(), vec![by_rigger(after)]),
                Err("not on main".into()),
            ),
            (
                "a landing recorded by hand after rigger found it, the first being the run's",
                desk,
                "rigger/item/off",
                with(off(), vec![by_rigger(after), by_hand(after)]),
                Err("not on main".into()),
            ),
            (
                "an item off its base, the landing of an earlier run of it recorded by hand",
                desk,
                "rigger/item/off",
                with(
                    with(off(), vec![by_hand(after)]),
                    crate::test_support::item_run("r2", "specs/off.md", "main", true),
                ),
                Err("not on main".into()),
            ),
            (
                "a landing recorded by hand of a run that is not done",
                desk,
                "rigger/item/off",
                with(
                    crate::test_support::item_run("r1", "specs/off.md", "main", false),
                    vec![by_hand(after)],
                ),
                Err("run r1 is not done".into()),
            ),
            (
                "a landing recorded by hand of a run recording no base",
                desk,
                "rigger/item/off",
                with(run("specs/off.md", ""), vec![by_hand(after)]),
                Err("run r1 recorded no base".into()),
            ),
            (
                "a landing recorded by hand of a run whose base names an item",
                desk,
                "rigger/item/off",
                with(
                    run("specs/off.md", "rigger/item/landed"),
                    vec![by_hand(after)],
                ),
                Err(
                    "run r1 recorded the item rigger/item/landed as its base, and a base naming \
                     an item lands nothing"
                        .into(),
                ),
            ),
            (
                "a landing recorded by hand of a run whose base does not resolve",
                desk,
                "rigger/item/off",
                with(run("specs/off.md", "gone"), vec![by_hand(after)]),
                Err("the base gone run r1 recorded does not resolve".into()),
            ),
        ];
        for (row, at, item, events, expected) in rows {
            assert_eq!(item_landed(at, item, &events), expected, "{row}");
        }
    }

    #[test]
    fn format_stats_diff_flags_only_the_changed_rows() {
        let base = Metrics {
            review_approve: 1,
            ..Default::default()
        };
        let cand = Metrics {
            review_approve: 0,
            ..Default::default()
        };
        let lines = format_stats_diff("run-X", "abc123", &base, &cand);
        assert!(
            lines[0].contains("run-X") && lines[0].contains("abc123"),
            "the header names the baseline run and the candidate rev; got: {:?}",
            lines[0]
        );
        let review = lines
            .iter()
            .find(|l| l.contains("review approved"))
            .expect("a review-approved row");
        assert!(
            review.trim_end().ends_with('*'),
            "the changed review row is flagged; got: {review:?}"
        );
        let units = lines
            .iter()
            .find(|l| l.contains("units started"))
            .expect("a units-started row");
        assert!(
            !units.trim_end().ends_with('*'),
            "an unchanged row carries no flag; got: {units:?}"
        );
    }

    /// A config that never sets `defaults.max_parallel_units` loads it as unset (`0`), so the
    /// width follows the build slot count.
    #[test]
    fn defaults_max_parallel_units_is_unset_when_the_key_is_absent() {
        let wf: config::Workflow = serde_yaml::from_str("stages: {}\ngates: {}\n")
            .expect("a workflow with no defaults: block must still parse");
        assert_eq!(
            wf.defaults.max_parallel_units, 0,
            "an absent max_parallel_units key must load as 0 (unset)"
        );
    }

    #[test]
    fn parse_replay_args_requires_a_run_and_a_rev_in_either_order() {
        assert!(parse_replay_args(&[]).is_err(), "no args is an error");
        assert!(
            parse_replay_args(&["latest".to_string()]).is_err(),
            "missing --against is an error"
        );
        let (run, rev) =
            parse_replay_args(&["latest".into(), "--against".into(), "HEAD".into()]).unwrap();
        assert_eq!((run.as_str(), rev.as_str()), ("latest", "HEAD"));
        // The flag may lead the positional.
        let (run, rev) =
            parse_replay_args(&["--against".into(), "rev1".into(), "run-7".into()]).unwrap();
        assert_eq!((run.as_str(), rev.as_str()), ("run-7", "rev1"));
        assert!(
            parse_replay_args(&["a".into(), "b".into(), "--against".into(), "r".into()]).is_err(),
            "a second positional is an error, not silently ignored"
        );
    }

    /// `rigger run` SERIALIZES: while one run holds the lock, a second concurrent run
    /// REFUSES (with the recognizable busy token) instead of running - so two drivers never
    /// race the shared run state. And the refusal is not permanent: once the first releases, a
    /// later run acquires at once.
    #[test]
    #[serial_test::serial(cwd)]
    fn a_second_concurrent_rigger_run_refuses_and_the_lock_frees_on_release() {
        let dir = tempfile::tempdir().unwrap();
        let prev = std::env::current_dir().unwrap();
        let _restore = CwdGuard(prev);
        std::env::set_current_dir(dir.path()).unwrap();
        std::fs::create_dir_all(RIGGER_DIR).unwrap();

        // The first run holds the exclusive lock for its whole duration.
        let held =
            acquire_step_lock(Path::new(RIGGER_DIR)).expect("the first run must acquire the lock");
        // A second concurrent run must REFUSE fast (not block, not double-run) and carry the
        // token the live-run probes key on.
        let err = acquire_step_lock(Path::new(RIGGER_DIR))
            .expect_err("a second concurrent run must refuse");
        assert!(
            err.to_string().contains(STEP_BUSY_TOKEN),
            "the refusal must carry the busy token for the driver: {err}"
        );
        // Releasing the first frees the lock AT ONCE, whatever copies of its descriptor stand:
        // a child process forked by any thread of this process holds a copy of every descriptor
        // until its exec closes the close-on-exec ones, so closing the run's own copy alone
        // would leave the lock held through that window and a later run would be refused as
        // busy. The copy below stands in for such a child's: the released lock is free for the
        // very next run, with no retry.
        let forked_copy = held.file().try_clone().unwrap();
        drop(held);
        let next = acquire_step_lock(Path::new(RIGGER_DIR));
        drop(forked_copy);
        assert!(
            next.is_ok(),
            "the released lock must be free at once, a forked copy of its descriptor \
             notwithstanding: {:?}",
            next.err()
        );
    }

    /// The no-runs message single-sourced for both the absent-db and empty-stream
    /// edges must actually point the user at `rigger run` - a pinned, greppable
    /// contract so the two edges can never drift apart or lose the next-step hint.
    #[test]
    fn no_runs_message_points_at_rigger_run() {
        assert!(NO_RUNS_MESSAGE.contains("rigger run"), "{NO_RUNS_MESSAGE}");
        assert!(NO_RUNS_MESSAGE.contains("no runs"), "{NO_RUNS_MESSAGE}");
    }

    /// The clone the `stats_lines` reads here are made from. No log they read names one.
    fn a_clone() -> Stamp {
        Stamp::of_clone("/work/a", "host", None)
    }

    /// Append `events` to `project`'s namespaced `run` stream in the sqlite db at
    /// `path` - the exact stream and namespace the conductor writes its run to, so a
    /// `stats_lines` read sees them exactly as it would a real run. Returns nothing;
    /// the db file now exists with the events committed.
    fn seed_run(path: &str, project: &str, events: &[rigger::eventstore::Event]) {
        use rigger::eventstore::ExpectedRevision;
        let backend = Store::open(path).expect("open sqlite backend");
        let store = Namespaced::new(&backend, project);
        store
            .append(conductor::STREAM, ExpectedRevision::Any, events)
            .expect("append run events");
    }

    /// `read` (the read behind `what`) against an absent `events.db` returns `None` (it
    /// `reads_as`) and does NOT create the file - opening would create it and mask a never-run
    /// project as an empty one, so the guard must precede the open.
    fn assert_absent_db_reads_none<T: std::fmt::Debug>(
        read: impl FnOnce(&str) -> Result<Option<T>, Box<dyn std::error::Error>>,
        what: &str,
        reads_as: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let out = read(path.to_str().unwrap()).expect("absent db is not an error");
        assert!(out.is_none(), "an absent db must read as {reads_as} (None)");
        assert!(
            !path.exists(),
            "{what} must not create events.db when it is absent"
        );
    }

    rigger::test_cases! {
        /// `stats_lines` against an absent `events.db` returns `None` (the "no runs yet"
        /// signal) and - critically - does NOT create the file. Opening would create it
        /// and mask a never-run project as an empty one, so the guard must precede the open.
        stats_lines_absent_db_returns_none_and_creates_no_file: assert_absent_db_reads_none(
            |path| stats_lines(path, "proj-x", false, &StoreSelection::Sqlite, &a_clone()),
            "stats_lines",
            "no runs",
        );
    }

    /// spec 143, THE READERS: `with_archived_episodes` answers the live read unchanged, opening
    /// no archive and creating none, when that read is empty, when the log is server-backed or
    /// when no `episodes.db` file stands beside the log, a directory at that path included; an
    /// archive store's run stream rows merge into the live read by position, the live row kept
    /// where both hold one; and an `episodes.db` that is no database, is another log's (spec 315) or
    /// cannot be checked against the log fails the read with an error naming it and how to read the log
    /// alone. `joined_with_archive` says in each case what stands of the archive, a server-backed log's
    /// being read since none of its episodes are ever moved, and beside one it did not read answers the
    /// live read as it was. Beside an embedded log `archive_kept_out`, the reset's answer, gives the same
    /// reason, and none where the archive is read or absent.
    #[test]
    fn with_archived_episodes_reads_only_an_archive_file_beside_a_sqlite_log() {
        use crate::test_support::{
            archive_not_the_logs, seed_another_history, unreadable_archive, NOT_A_DATABASE,
            NOT_A_DATABASE_BYTES, NO_STORE, NO_STORE_SQL,
        };
        /// What stands at the archive's path before the read.
        #[derive(Clone, Copy, PartialEq)]
        enum Setup {
            /// Nothing.
            Absent,
            /// A file holding [`NOT_A_DATABASE_BYTES`].
            NotADatabase,
            /// A directory.
            Directory,
            /// The log's own: a move of its two rows, `Live` and `Archived`, that stopped before it
            /// took `Live` out of the log.
            Own,
            /// Another log's, beside a log holding `Live`.
            AnotherLogs,
            /// A store holding a row, beside a log that is no database.
            BesideNoDatabase,
            /// A database [`NO_STORE_SQL`] made, which can be looked at and opens as no store.
            NoStore,
        }
        let live = || {
            vec![Event {
                position: 1,
                ..Event::new("Live", b"{}".to_vec())
            }]
        };
        let at_position = |position| Event {
            position,
            ..Event::new(format!("At{position}"), b"{}".to_vec())
        };
        let server = StoreSelection::Server("esdb://localhost:2113".to_string());
        let unreadable = || unreadable_archive("{archive}", NOT_A_DATABASE);
        let no_store = || unreadable_archive("{archive}", NO_STORE);
        let another_logs = || archive_not_the_logs("{archive}");
        let unchecked = || {
            format!(
                "the episode archive {{archive}} could not be checked against this log: event store: \
                 {NOT_A_DATABASE}; move it aside with its -wal and -shm to read the log alone"
            )
        };
        // (row, the live read, the selection, what stands at the archive's path, what is said to
        // stand of the archive, and the answer: the types read, or the error; each reason with
        // `{archive}` for the archive's path)
        let cases = [
            (
                "an empty live read",
                vec![],
                &StoreSelection::Sqlite,
                Setup::NotADatabase,
                Archive::Unreadable {
                    reason: unreadable(),
                },
                Ok(vec![]),
            ),
            (
                "a server-backed log",
                live(),
                &server,
                Setup::NotADatabase,
                Archive::Read,
                Ok(vec!["Live"]),
            ),
            (
                "no archive file",
                live(),
                &StoreSelection::Sqlite,
                Setup::Absent,
                Archive::Absent,
                Ok(vec!["Live"]),
            ),
            (
                "no archive file beside a read out of position order",
                [2, 1].map(at_position).to_vec(),
                &StoreSelection::Sqlite,
                Setup::Absent,
                Archive::Absent,
                Ok(vec!["At2", "At1"]),
            ),
            (
                "a directory at the archive's path",
                live(),
                &StoreSelection::Sqlite,
                Setup::Directory,
                Archive::Absent,
                Ok(vec!["Live"]),
            ),
            (
                "the log's own archive, sharing a position with the live read",
                live(),
                &StoreSelection::Sqlite,
                Setup::Own,
                Archive::Read,
                Ok(vec!["Live", "Archived"]),
            ),
            (
                "another log's archive",
                live(),
                &StoreSelection::Sqlite,
                Setup::AnotherLogs,
                Archive::Unreadable {
                    reason: another_logs(),
                },
                Err(another_logs()),
            ),
            (
                "an empty live read beside another log's archive",
                vec![],
                &StoreSelection::Sqlite,
                Setup::AnotherLogs,
                Archive::Unreadable {
                    reason: another_logs(),
                },
                Ok(vec![]),
            ),
            (
                "an archive that reads, beside a log that does not",
                live(),
                &StoreSelection::Sqlite,
                Setup::BesideNoDatabase,
                Archive::Unreadable {
                    reason: unchecked(),
                },
                Err(unchecked()),
            ),
            (
                "an archive that is no database",
                live(),
                &StoreSelection::Sqlite,
                Setup::NotADatabase,
                Archive::Unreadable {
                    reason: unreadable(),
                },
                Err(unreadable()),
            ),
            (
                "an archive that opens to be looked at and not as a store",
                live(),
                &StoreSelection::Sqlite,
                Setup::NoStore,
                Archive::Unreadable { reason: no_store() },
                Err(no_store()),
            ),
        ];
        for (case, read, selection, setup, mut stands, expected) in cases {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("events.db");
            let archive = dir.path().join("episodes.db");
            match setup {
                Setup::Absent => {}
                Setup::NotADatabase => std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap(),
                Setup::Directory => std::fs::create_dir(&archive).unwrap(),
                Setup::NoStore => rusqlite::Connection::open(&archive)
                    .unwrap()
                    .execute_batch(NO_STORE_SQL)
                    .unwrap(),
                Setup::Own => {
                    let events = ["Live", "Archived"].map(|t| Event::new(t, b"{}".to_vec()));
                    for file in [&db, &archive] {
                        open_sqlite_store(file.to_str().unwrap())
                            .unwrap()
                            .append(conductor::STREAM, ExpectedRevision::Any, &events)
                            .unwrap();
                    }
                }
                Setup::AnotherLogs | Setup::BesideNoDatabase => {
                    let store = open_sqlite_store(archive.to_str().unwrap()).unwrap();
                    seed_another_history(&store, conductor::STREAM);
                    if let Setup::BesideNoDatabase = setup {
                        std::fs::write(&db, NOT_A_DATABASE_BYTES).unwrap();
                    } else {
                        seed_run(
                            db.to_str().unwrap(),
                            "p",
                            &[Event::new("Live", b"{}".to_vec())],
                        );
                    }
                }
            }
            let log_stands = db.exists();
            if let Archive::Unreadable { reason } = &mut stands {
                *reason = reason.replace("{archive}", &archive.display().to_string());
            }
            let of_the_run = |store: &dyn EventStore| {
                store.read_stream(conductor::STREAM, 0, Direction::Forward)
            };
            let (joined, state) =
                joined_with_archive(db.to_str().unwrap(), selection, read.clone(), of_the_run);
            if let Archive::Unreadable { .. } = &stands {
                assert_eq!(joined, read, "{case}: nothing of it is read");
            }
            assert_eq!(state, stands, "{case}: what stands of the archive");
            if selection.is_sqlite() {
                let reason = match stands {
                    Archive::Unreadable { reason } => Some(reason),
                    Archive::Read | Archive::Absent => None,
                };
                let kept_out = archive_kept_out(db.to_str().unwrap());
                assert_eq!(kept_out, reason, "{case}: why the reset keeps out of it");
            }
            let answer = with_archived_episodes(db.to_str().unwrap(), selection, read)
                .map(|events| events.iter().map(|e| e.type_.clone()).collect::<Vec<_>>())
                .map_err(|e| e.to_string());
            let expected = expected
                .map(|types| types.into_iter().map(String::from).collect::<Vec<_>>())
                .map_err(|e| e.replace("{archive}", &archive.display().to_string()));
            assert_eq!(answer, expected, "{case}");
            assert_eq!(
                archive.exists(),
                setup != Setup::Absent,
                "{case}: no archive is created"
            );
            assert_eq!(db.exists(), log_stands, "{case}: no log is created");
        }
    }

    /// `stats_lines` against an existing db whose namespaced `run` stream is empty
    /// returns `None`. This is the db-exists-but-no-run edge: another command (or
    /// another project sharing the backend) created the file, but this project has no
    /// run. It must read as "no runs yet", not a zeroed/empty table.
    #[test]
    fn stats_lines_existing_db_with_empty_run_stream_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path_str = path.to_str().unwrap();

        // Create the db file via the real store path, but leave "proj-me"'s run stream
        // empty (append zero events still opens/creates the backing file).
        seed_run(path_str, "proj-me", &[]);
        assert!(path.exists(), "the db file must exist for this edge");

        let out = stats_lines(
            path_str,
            "proj-me",
            false,
            &StoreSelection::Sqlite,
            &a_clone(),
        )
        .expect("empty run stream is not an error");
        assert!(
            out.is_none(),
            "an existing db with an empty run stream must read as no runs (None)"
        );
    }

    /// The read is scoped to the per-project namespace: a run that ANOTHER project
    /// wrote to the SAME shared backend must not leak into this project's stats. With
    /// the backend holding `proj-other`'s run, `proj-me`'s `stats_lines` still reads
    /// `None` - proving the [`Namespaced`] decorator (`proj-<project>-run`) is on the
    /// read path, not just the write path.
    #[test]
    fn stats_lines_does_not_read_another_projects_namespaced_run() {
        use rigger::eventstore::Event;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path_str = path.to_str().unwrap();

        // proj-other has a real run in the shared backend.
        seed_run(
            path_str,
            "proj-other",
            &[Event::new("UnitStarted", b"{}".to_vec())],
        );

        // proj-me, reading the same file, sees its OWN (empty) namespace - no runs.
        let mine = stats_lines(
            path_str,
            "proj-me",
            false,
            &StoreSelection::Sqlite,
            &a_clone(),
        )
        .expect("read is not an error");
        assert!(
            mine.is_none(),
            "stats must be namespace-scoped: another project's run must not leak in"
        );

        // Sanity: the other project's run IS visible to it, so the data really is there
        // and the None above is the namespace boundary, not a read failure.
        let theirs = stats_lines(
            path_str,
            "proj-other",
            false,
            &StoreSelection::Sqlite,
            &a_clone(),
        )
        .expect("read is not an error");
        assert!(
            theirs.is_some(),
            "the project that owns the run must see its stats"
        );
    }

    /// A populated namespaced run reads back through `stats_lines` as the rendered
    /// metric lines - the positive case that pins the read-fold-format path end to end
    /// against a real on-disk db (not just the pure formatter), and that the events the
    /// fold sees came back through the namespace with their clean stream name.
    #[test]
    fn stats_lines_existing_run_renders_metric_lines() {
        use rigger::eventstore::Event;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path_str = path.to_str().unwrap();

        seed_run(
            path_str,
            "proj-me",
            &[
                Event::new("UnitStarted", br#"{"id":"u1"}"#.to_vec()),
                Event::new("UnitIntegrated", br#"{"id":"u1"}"#.to_vec()),
            ],
        );

        let lines = stats_lines(
            path_str,
            "proj-me",
            false,
            &StoreSelection::Sqlite,
            &a_clone(),
        )
        .expect("read is not an error")
        .expect("a populated run must render lines, not None");
        let out = lines.join("\n");
        assert!(
            out.contains("run stats:"),
            "a populated run must render the stats header:\n{out}"
        );
        assert!(
            out.contains("first-pass yield"),
            "a populated run must render the first-pass yield metric:\n{out}"
        );
        assert!(
            out != NO_RUNS_MESSAGE,
            "a populated run must not print the no-runs message"
        );
    }

    /// spec 61 SPAWN TIMING end to end, through the REAL sqlite store's `recorded_at` stamping
    /// (`eventstore::sqlite`: "the store stamps recorded_at on ingest, one clock per batch") -
    /// proving the fold in `metrics::project` and its rendering in `format_stats` are wired
    /// together on the real read path, not just unit-tested apart, for BOTH outcomes the
    /// truthfulness guard must distinguish:
    ///
    ///   - a request and its result landing in the SAME append batch (`seed_run`'s one call)
    ///     get the SAME store-stamped `recorded_at` - a deterministic, non-flaky way to drive
    ///     the real store through the exact SUSPECT same-batch-zero-duration path (finding
    ///     adv-u61c9-same-batch-append-yields-silent-zero-duration) and prove it is excluded,
    ///     not silently folded in as a fabricated zero. This is the gap the shipped test
    ///     previously missed: it seeded exactly this same-batch shape but never asserted
    ///     whether the resulting duration was real or suspect.
    ///   - a request and its result landing in SEPARATE batches get their OWN store-stamped
    ///     `recorded_at`, a genuine (if real-clock-small) elapsed duration that pairs and
    ///     counts normally - proving the guard does not over-exclude an ordinary cross-batch
    ///     pairing, the common case in production.
    ///
    /// A wholly unanswered park (no matching result at all) reaches `rigger stats` as a
    /// disclosed unpaired count in both cases.
    #[test]
    fn stats_lines_pairs_recorded_spawn_request_and_result_into_spawn_timing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let path_str = path.to_str().unwrap();

        let same_batch = test_request("u1", "impl", "implementer", 0, "same batch");
        let cross_batch = test_request("u2", "review", "adversary", 0, "cross batch");
        let dead = test_request("u3", "impl", "implementer", 0, "never answered");

        // u1's request+result share ONE append call, so the real store stamps them with the
        // SAME recorded_at - the deterministic same-batch-suspect shape.
        seed_run(
            path_str,
            "proj-me",
            &[
                same_batch.to_event().unwrap(),
                spawn::SpawnResult::ok(same_batch.id.clone(), "done")
                    .to_event()
                    .unwrap(),
            ],
        );
        // u2's request lands in its own batch; its result and u3's dead park land in a LATER,
        // separate batch, so the real store stamps u2's pair with two DIFFERENT recorded_at
        // values - a genuine cross-batch pairing. A short, real sleep guarantees the two
        // batches' store-stamped clocks are measurably distinct even under a loaded/parallel
        // test run (mirrors `spawn_timing_pairs_real_writer_events_through_a_real_store_by_role`
        // in tests/spawn_timing_periphery.rs).
        seed_run(path_str, "proj-me", &[cross_batch.to_event().unwrap()]);
        std::thread::sleep(std::time::Duration::from_millis(20));
        seed_run(
            path_str,
            "proj-me",
            &[
                spawn::SpawnResult::ok(cross_batch.id.clone(), "done")
                    .to_event()
                    .unwrap(),
                dead.to_event().unwrap(),
            ],
        );

        let lines = stats_lines(
            path_str,
            "proj-me",
            false,
            &StoreSelection::Sqlite,
            &a_clone(),
        )
        .expect("read is not an error")
        .expect("a populated run must render lines, not None");
        let out = lines.join("\n");
        assert!(
            !out.contains("implementer"),
            "the SAME-BATCH pair must NOT fold into an implementer spawn-timing row - a \
             same-batch zero duration is suspect, not a real measurement:\n{out}"
        );
        let adversary = out
            .lines()
            // "avg /" is unique to a spawn-timing aggregate row - "adversary" alone also
            // matches the (unrelated) "adversary precision" review-quality line above it.
            .find(|l| l.contains("adversary") && l.contains("avg /"))
            .unwrap_or_else(|| {
                panic!("the CROSS-BATCH pair must fold into an adversary spawn-timing row:\n{out}")
            });
        assert!(
            adversary.contains("1 spawns"),
            "the cross-batch pairing must be COUNTED, not excluded as suspect - its very \
             presence here (unlike u1's same-batch pair above) proves the production fold saw \
             a positive duration, since a non-positive one can only ever land in \
             unpaired_spawns: {adversary}"
        );
        assert!(
            out.contains("2 unpaired spawn request"),
            "the same-batch suspect pair AND the never-answered u3 park must both surface as \
             unpaired, disclosed together:\n{out}"
        );
    }

    // --- Spec 69, criterion 2: THE WATCHDOG (`rigger watch --once`, wired end to end) ---

    /// Open a fresh sqlite store at a tempdir'd [`StoreLocation`], returning it alongside the
    /// project identity `watch_poll` will scope to. Mirrors
    /// `refuse_derived_reset_if_live_fails_safe_on_a_malformed_spawn_event`'s own setup, so
    /// `watch_poll` is exercised with an INJECTED location - never the process cwd.
    fn watch_test_store() -> (tempfile::TempDir, StoreLocation, String) {
        let dir = tempfile::tempdir().unwrap();
        let rigger_dir = dir.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger_dir).unwrap();
        let loc = StoreLocation::at(rigger_dir.clone());
        let identity = loc.identity().unwrap();
        (dir, loc, identity)
    }

    /// Spec 105's LIVENESS closing clause, at `rigger watch`: given an open hold standing since
    /// before the wave's marker was last touched, a quiet store and a free step lock, the marker
    /// past the heartbeat bound raises `DeadDriver`, one short of it does not. `watch` reads the
    /// marker on wall clock: an age with the open hold subtracted stops growing at the hold's
    /// start, never reaches the bound, and `rigger watch` would lose a dead supervisor.
    #[test]
    fn watch_reads_a_marker_on_wall_clock_so_a_dead_supervisor_behind_an_open_hold_is_seen() {
        let (dir, loc, _identity) = watch_test_store();
        let db = loc.file("events.db");
        Store::open(&db).unwrap();
        std::fs::write(
            loc.file("workflow.yml"),
            format!("defaults:\n  workdir: \"{}\"\n", dir.path().display()),
        )
        .unwrap();
        let run_id = "r-held";
        let spawn_id = "u-held/implementer#0";
        let stamped_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos() as i64
            - (watch::DEAD_DRIVER_QUIET_BOUND + watch::DEAD_DRIVER_HEARTBEAT_BOUND).as_nanos()
                as i64;
        crate::test_support::insert_aged_rows(
            std::path::Path::new(&db),
            &loc.run_stream().unwrap(),
            &[
                (
                    0,
                    runscope::TYPE_RUN_STARTED,
                    format!(r#"{{"run":"{run_id}","criteria":["held"]}}"#),
                    stamped_at,
                ),
                (
                    1,
                    spawn::TYPE_SPAWN_REQUESTED,
                    format!(
                        r#"{{"id":"{spawn_id}","unit":"u-held","stage":"implementer","prompt":"do it"}}"#
                    ),
                    stamped_at,
                ),
                (
                    2,
                    runscope::TYPE_RUN_HELD,
                    serde_json::to_string(&runscope::RunHeld::default()).unwrap(),
                    stamped_at,
                ),
            ],
        );
        let marker = rigger::liveness::marker_path(
            &marker_root(&loc.repo_root(), &scratch_defaults(&loc).0),
            run_id,
            spawn_id,
        )
        .unwrap();
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, b"heartbeat").unwrap();

        let a_minute = std::time::Duration::from_secs(60);
        for (marker_age, expected) in [
            (watch::DEAD_DRIVER_HEARTBEAT_BOUND - a_minute, vec![]),
            (
                watch::DEAD_DRIVER_HEARTBEAT_BOUND + a_minute,
                vec![watch::Signal::DeadDriver],
            ),
        ] {
            std::fs::File::options()
                .write(true)
                .open(&marker)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - marker_age)
                .unwrap();
            let anomalies = watch_poll(
                &mut KeptStore::default(),
                &loc,
                &StoreSelection::Sqlite,
                |_| watch::CiProbe::NoRunTip,
            )
            .unwrap();
            let signals: Vec<watch::Signal> = anomalies.iter().map(|a| a.signal).collect();
            assert_eq!(signals, expected, "at {marker_age:?}: {anomalies:?}");
        }
    }

    // --- Spec 101, criterion 2: ONE-SHOT COMMANDS READ FROM THE BOUNDARY ---

    /// The read of the current run alone, which `rigger progress` folds
    /// ([`runscope::read::read_current_run`], spec 190): over a log holding 200,000 ledger entries
    /// and two superseded runs before the boundary it is one read costing exactly the run's own
    /// events, asserted through the counting store double, and hands back the current run's slice
    /// and id.
    #[test]
    fn the_current_run_read_reads_the_run_from_its_boundary_alone() {
        use crate::test_support::{seed_one_shot_fixture, ReadCountingStore};

        let inner = Store::open(":memory:").unwrap();
        let fixture = seed_one_shot_fixture(&inner, conductor::STREAM, &[]);
        let store = ReadCountingStore::new(&inner);
        let (run, run_id) = runscope::read::read_current_run(&store, conductor::STREAM).unwrap();
        assert_eq!(store.reads(), fixture.read_current(conductor::STREAM));
        assert_eq!(store.materialized(), fixture.run_events);
        assert_eq!(run_id, "run-c");
        let types: Vec<&str> = run.iter().map(|e| e.type_.as_str()).collect();
        assert_eq!(
            types,
            [
                "RunStarted",
                "RunNote",
                "DecisionMade",
                "ReviewFinding",
                "RunNote"
            ]
        );
        assert_eq!(run[0].revision, fixture.boundary);
    }

    /// `rigger status` and the dash snapshot read the run's progress from its boundary in the
    /// progress store (spec 101): through the project namespace, ONE read of the current run's
    /// own progress stream from its start, materializing exactly that run's reports - never a
    /// superseded run's - asserted through the counting store double.
    #[test]
    fn status_and_the_dash_read_the_runs_progress_from_its_own_stream() {
        use crate::test_support::{seed_one_shot_progress, CountedRead, ReadCountingStore};

        let backend = Store::open(":memory:").unwrap();
        seed_one_shot_progress(&Namespaced::new(&backend, "alpha"), 3);
        let counted = ReadCountingStore::new(&backend);
        let reports = read_run_progress(&counted, "alpha", "run-c");
        let activities: Vec<String> = reports
            .iter()
            .map(|e| {
                serde_json::from_slice::<progress::AgentProgress>(&e.data)
                    .unwrap()
                    .activity
            })
            .collect();
        assert_eq!(activities, ["run-c step 0", "run-c step 1", "run-c step 2"]);
        assert_eq!(
            counted.reads(),
            [CountedRead::Stream {
                stream: format!("{}progress/run-c", Namespaced::prefix_for("alpha")),
                from: 0,
                forward: true,
                materialized: 3,
            }]
        );
    }

    /// `rigger watch`'s reading of GitHub's check runs for the run tip, by conclusion: a failed,
    /// timed-out or unstartable check is red, naming each one, even while others still run; a
    /// check still running, cancelled or awaiting approval leaves it pending, as does a tip no
    /// check has run on yet; only checks that all passed (success, neutral or skipped) are
    /// green; a body that does not parse is unknown.
    #[test]
    fn check_runs_parse_into_a_ci_probe_by_conclusion() {
        let probe = |runs: &[String]| {
            ci_probe_from_check_runs(
                "0123abcd",
                &format!(
                    r#"{{"total_count":{},"check_runs":[{}]}}"#,
                    runs.len(),
                    runs.join(",")
                ),
            )
        };
        let run = |name: &str, status: &str, conclusion: &str| {
            format!(r#"{{"name":"{name}","status":"{status}","conclusion":{conclusion}}}"#)
        };
        let red = |checks: &[&str]| watch::CiProbe::Red {
            sha: "0123abcd".to_string(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
        };
        assert_eq!(
            probe(&[
                run("build-test", "completed", r#""failure""#),
                run("kurrentdb", "completed", r#""timed_out""#),
                run("install-nolock", "in_progress", "null"),
            ]),
            red(&["build-test", "kurrentdb"])
        );
        assert_eq!(
            probe(&[run("build-test", "completed", r#""startup_failure""#)]),
            red(&["build-test"])
        );
        for pending in [
            vec![run("build-test", "queued", "null")],
            vec![run("build-test", "completed", r#""cancelled""#)],
            vec![run("build-test", "completed", r#""action_required""#)],
            vec![],
        ] {
            assert_eq!(probe(&pending), watch::CiProbe::Pending, "{pending:?}");
        }
        assert_eq!(
            probe(&[
                run("build-test", "completed", r#""success""#),
                run("kurrentdb", "completed", r#""neutral""#),
                run("install-nolock", "completed", r#""skipped""#),
            ]),
            watch::CiProbe::Green
        );
        assert!(matches!(
            ci_probe_from_check_runs("0123abcd", "not json"),
            watch::CiProbe::Unknown(_)
        ));
    }

    /// The run tip's CI reading starts from the branch it is handed: a checkout without that
    /// branch has no tip to read CI for, a tip in a repository with no remote reads as unpushed,
    /// and a tip whose CI `gh` cannot read (here the checkout's remote is no GitHub one) reads as
    /// unknown with a reason - never as pending or green.
    /// `item-x` is read after `rigger-run` exists, so a reading of the run branch by name fails.
    /// In a repository holding the current run's item and no `rigger-run`, the branch
    /// [`run_branch_at`] answers is read, where [`RUN_BRANCH`] has no tip.
    #[test]
    fn the_run_tip_ci_needs_a_run_branch_and_reads_unknown_when_gh_cannot_read_it() {
        let dir = crate::test_support::temp_git_project_with_commit();
        let repo = dir.path().to_str().unwrap();
        for run_branch in [RUN_BRANCH, "item-x"] {
            assert_eq!(
                run_tip_ci(repo, run_branch),
                watch::CiProbe::NoRunTip,
                "{run_branch}: no such branch yet"
            );
            crate::test_support::git_ok(dir.path(), &["branch", run_branch]);
        }
        for run_branch in [RUN_BRANCH, "item-x"] {
            assert_eq!(
                run_tip_ci(repo, run_branch),
                watch::CiProbe::Unpushed,
                "{run_branch}: no remote"
            );
        }
        crate::test_support::git_ok(dir.path(), &["remote", "add", "origin", "."]);
        for run_branch in [RUN_BRANCH, "item-x"] {
            assert!(
                matches!(run_tip_ci(repo, run_branch), watch::CiProbe::Unknown(reason) if !reason.is_empty()),
                "{run_branch}: a CI gh cannot read is unknown, with its reason"
            );
        }

        let dir = crate::test_support::temp_git_project_with_commit();
        let repo = dir.path().to_str().unwrap();
        crate::test_support::git_ok(dir.path(), &["branch", "rigger/item/x"]);
        crate::test_support::git_ok(dir.path(), &["remote", "add", "origin", "."]);
        let events = [crate::test_support::run_started_with_spec("specs/x.md")];
        let ci = run_tip_ci(repo, &run_branch_at(Some(repo), &events));
        assert!(
            matches!(&ci, watch::CiProbe::Unknown(reason) if !reason.is_empty()),
            "the item's tip is read: {ci:?}"
        );
        assert_eq!(run_tip_ci(repo, RUN_BRANCH), watch::CiProbe::NoRunTip);
    }

    /// The branch a reporting surface names, over a store whose last `RunStarted` names a spec:
    /// the run's item where the repository holds it, else [`RUN_BRANCH`].
    #[test]
    fn a_reporting_surface_names_the_runs_item_only_where_the_repository_holds_it() {
        use crate::test_support::{git_ok, physical, run_started, run_started_with_spec};

        enum Dir {
            /// No path at all.
            Absent,
            /// A plain directory inside a repository holding `rigger/item/x`, which
            /// `GIT_CEILING_DIRECTORIES` keeps git from reaching: it holds no repository.
            NoRepository,
            /// A repository with no commit.
            Unborn,
            /// A repository with a commit and these branches.
            Holding(&'static [&'static str]),
        }
        let named = || run_started_with_spec("specs/x.md");
        let cases = [
            (
                "the item is held, beside the shared branch",
                named(),
                Dir::Holding(&["rigger-run", "rigger/item/x"]),
                "rigger/item/x",
            ),
            (
                "the shared branch alone",
                named(),
                Dir::Holding(&["rigger-run"]),
                "rigger-run",
            ),
            (
                "a repository with no commits",
                named(),
                Dir::Unborn,
                "rigger-run",
            ),
            ("no repository", named(), Dir::NoRepository, "rigger-run"),
            ("no path", named(), Dir::Absent, "rigger-run"),
            (
                "a run with no spec",
                run_started("r", &[]),
                Dir::Holding(&["rigger/item/-no-spec"]),
                "rigger/item/-no-spec",
            ),
        ];
        for (case, last_start, dir, expected) in cases {
            let store = Store::open(":memory:").unwrap();
            let starts = [run_started_with_spec("specs/earlier.md"), last_start];
            store
                .append(conductor::STREAM, ExpectedRevision::Any, &starts)
                .unwrap();
            let events = store
                .read_stream(conductor::STREAM, 0, Direction::Forward)
                .unwrap();

            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let holding = |branches: &[&str]| {
                crate::test_support::init_repo(root);
                for branch in branches {
                    git_ok(root, &["branch", branch]);
                }
            };
            let mut ceiling = None;
            let repo = match dir {
                Dir::Absent => None,
                Dir::Unborn => {
                    git_init_quiet(root);
                    Some(root.to_path_buf())
                }
                Dir::Holding(branches) => {
                    holding(branches);
                    Some(root.to_path_buf())
                }
                Dir::NoRepository => {
                    holding(&["rigger/item/x"]);
                    let plain = root.join("plain");
                    std::fs::create_dir(&plain).unwrap();
                    ceiling = Some(PathBuf::from(physical(root)));
                    Some(plain)
                }
            };
            // Added to what is already there, so no sibling test's walk goes further, and put
            // back before the assertion.
            let before = std::env::var_os("GIT_CEILING_DIRECTORIES");
            if let Some(ceiling) = ceiling {
                let entries = before.iter().flat_map(std::env::split_paths);
                let fenced = std::env::join_paths(entries.chain([ceiling])).unwrap();
                std::env::set_var("GIT_CEILING_DIRECTORIES", fenced);
            }
            let got = run_branch_at(repo.as_deref().and_then(Path::to_str), &events);
            match &before {
                Some(before) => std::env::set_var("GIT_CEILING_DIRECTORIES", before),
                None => std::env::remove_var("GIT_CEILING_DIRECTORIES"),
            }
            assert_eq!(got, expected, "{case}");
        }
    }

    /// `rigger watch`: one poll over the same log reads the run once from its boundary with the
    /// carried-over knowledge by type - no whole-log read for store integrity or anything else -
    /// and a healthy run reports nothing. `ci` is asked once, with the current run's events and
    /// none of the carried-over ones.
    #[test]
    fn a_watch_poll_reads_the_run_from_its_boundary_and_nothing_else() {
        use crate::test_support::{seed_one_shot_fixture, ReadCountingStore};

        let (_dir, loc, _identity) = watch_test_store();
        let inner = Store::open(":memory:").unwrap();
        let fixture = seed_one_shot_fixture(&inner, conductor::STREAM, &[]);
        let store = ReadCountingStore::new(&inner);
        let mut ci_calls = Vec::new();
        let anomalies = watch_poll_over(&loc, &store, |events| {
            ci_calls.push(events.to_vec());
            watch::CiProbe::NoRunTip
        })
        .unwrap();
        let current_run = inner
            .read_stream(conductor::STREAM, fixture.boundary, Direction::Forward)
            .unwrap();
        assert_eq!(current_run.len(), fixture.run_events);
        assert_eq!(ci_calls, [current_run]);
        assert_eq!(store.reads(), fixture.read(conductor::STREAM));
        assert_eq!(store.materialized(), fixture.cost());
        let signals: Vec<watch::Signal> = anomalies.iter().map(|a| a.signal).collect();
        assert_eq!(signals, [], "{anomalies:?}");
    }

    // --- Spec 83, criterion 2: HEARTBEATS ARE VISIBLE AGAIN (write/read agreement) ---

    /// `StoreLocation::repo_root` - the repo [`liveness_ages_for_wave`] resolves the scratch
    /// root from - MUST be the store's resolved OWNING root, never the process's raw cwd. A
    /// courier invoked from a nested unit worktree is the DOCUMENTED, walk-up-supported shape
    /// [`require_store_dir`] exists for (see its own doc comment: "most plausibly a unit
    /// worktree"), and that worktree's OWN git toplevel is a DIFFERENT directory than the main
    /// repo whose scratch root the `rigger run` host (which always runs from the repo root)
    /// touches the marker under - so a cwd-based resolution looks for the marker in a scratch
    /// tree nothing ever wrote to, while the real marker sits fresh under the actual owning
    /// root (spec 83's own Problem statement: the per-spawn liveness marker is absent even while
    /// the agent is demonstrably alive).
    ///
    /// This test never touches the process's real cwd (which would race every other parallel
    /// test) - it points a fabricated `StoreLocation` at a tempdir wholly unrelated to wherever
    /// `cargo test` itself runs from, so ANY cwd-based resolution necessarily disagrees with it, exactly reproducing the divergence live
    /// rigger hit - pinned at the real writer (`scratch_root_from_env` + `marker_path`, the
    /// SAME functions `rigger run` resolves its scratch root with and its host touches a
    /// spawn's marker at) and the real reader
    /// (`liveness_ages_for_wave` via `StoreLocation::repo_root`), never a mock of either side.
    #[test]
    fn store_location_repo_root_resolves_the_owning_root_not_the_process_cwd_so_a_real_marker_is_found(
    ) {
        let owning_root = tempfile::tempdir().unwrap();
        let rigger_dir = owning_root.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger_dir).unwrap();
        let loc = StoreLocation::at(rigger_dir);

        // The REAL writer computation - byte-identical to the marker path the `rigger run` host
        // touches for a spawn ([`project_scratch_root`], then the host's `marker_path` call):
        // the scratch root resolved from the owning root, then the single marker-path
        // authority.
        let run_id = "r-seam";
        let spawn_id = "u-seam/implementer#0";
        let scratch_root =
            rigger::worktree::scratch_root_from_env(owning_root.path().to_str().unwrap(), "");
        let marker = rigger::liveness::marker_path(&scratch_root, run_id, spawn_id).unwrap();
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, b"heartbeat").unwrap();
        let touched_at = std::fs::metadata(&marker).unwrap().modified().unwrap();

        let wave = vec![spawn::WaveItem {
            id: spawn_id.to_string(),
            ..Default::default()
        }];
        let now = touched_at + std::time::Duration::from_secs(5);
        let ages = liveness_ages_for_wave(&[], &loc.repo_root(), "", run_id, &wave, now, &[]);

        assert_eq!(
            ages.get(spawn_id).copied(),
            Some(5),
            "the reader must resolve the SAME scratch root the writer stamped the marker \
             under (the store's owning root), never a raw process-cwd read: {ages:?}"
        );
    }

    /// Spec 83 criterion 2, ROUND 2 (the reject's own required fix - a half-applied fix left
    /// standing): [`scratch_defaults`] - the shared resolver [`cmd_status`] and
    /// [`reclaim_spawn_scratch`] ALL now delegate to - must resolve `defaults.workdir`
    /// AND `defaults.max_retries` from the store's OWNING root (`loc.dir`'s `workflow.yml`)
    /// and must succeed even when that owning root has NO loadable `.rigger/agents/` fleet
    /// at all (the exact shape `config::load` refuses outright, silently zeroing both fields
    /// for any caller that `.unwrap_or_default()`s past that unrelated failure - the round-2
    /// reject's second, independently-found axis of the same gap). This test never touches
    /// the process's real cwd at all (it only ever hands `scratch_defaults` a fabricated
    /// `StoreLocation`), which is itself part of the proof: the shared resolver has no cwd
    /// input to leak through in the first place.
    #[test]
    fn scratch_defaults_reads_the_owning_roots_config_with_no_agents_fleet_present() {
        let owning_root = tempfile::tempdir().unwrap();
        let rigger_dir = owning_root.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger_dir).unwrap();
        std::fs::write(
            rigger_dir.join("workflow.yml"),
            "defaults:\n  workdir: \"/configured/scratch\"\n  max_retries: 5\n",
        )
        .unwrap();
        // Fixture guard: no `.rigger/agents/` dir exists at all, so `config::load` (the
        // buggy call site's own resolver) fails outright on this exact root - proving this
        // test genuinely discriminates the validate-independent axis, not just field
        // plumbing.
        assert!(
            config_store::load(owning_root.path().to_str().unwrap()).is_err(),
            "fixture bug: config::load must fail on an agents-less root for this test to \
             discriminate the lightweight resolver from the full one"
        );

        let loc = StoreLocation::at(rigger_dir);
        let (workdir, max_retries) = scratch_defaults(&loc);
        assert_eq!(
            workdir, "/configured/scratch",
            "must read the owning root's configured workdir via the lightweight resolver, \
             never silently defaulting to empty because config::load would have failed"
        );
        assert_eq!(
            max_retries, 5,
            "must read the owning root's configured max_retries via the lightweight \
             resolver, never silently defaulting to 0 because config::load would have failed"
        );
    }

    /// Spec 138 THE AGE BOUND: [`workflow_defaults`] answers a readable workflow's `Defaults`
    /// with no error, an absent one's default `Defaults` with no error, and the default
    /// `Defaults` with the read's own error over a workflow that does not parse, and
    /// [`scratch_defaults`] answers that read's `workdir` and `max_retries`.
    #[test]
    fn workflow_defaults_answers_the_read_or_the_default_with_its_error() {
        let read = config::Defaults {
            workdir: "/configured/scratch".to_string(),
            max_retries: 5,
            obligation_age_bound: 3600,
            ..Default::default()
        };
        let unread = config::Defaults::default();
        // (the case, the workflow.yml body or none, the Defaults answered, whether it errs)
        let cases = [
            (
                "a readable workflow",
                Some(
                    "defaults:\n  workdir: \"/configured/scratch\"\n  max_retries: 5\n  \
                     obligation_age_bound: 3600\n",
                ),
                &read,
                false,
            ),
            ("no workflow", None, &unread, false),
            (
                "a workflow whose YAML does not parse",
                Some("defaults: [\n"),
                &unread,
                true,
            ),
            (
                "a workflow whose defaults name an unknown key",
                Some("defaults:\n  max_retries: 5\n  no_such_key: 1\n"),
                &unread,
                true,
            ),
        ];
        for (case, body, defaults, errs) in cases {
            let root = tempfile::tempdir().unwrap();
            let rigger_dir = root.path().join(RIGGER_DIR);
            std::fs::create_dir_all(&rigger_dir).unwrap();
            if let Some(body) = body {
                std::fs::write(rigger_dir.join(WORKFLOW_FILE), body).unwrap();
            }
            let read_error = config_store::read_scratch_defaults(&rigger_dir)
                .err()
                .map(|e| e.to_string());
            assert_eq!(read_error.is_some(), errs, "fixture: {case}");
            let loc = StoreLocation::at(rigger_dir);
            let (answered, error) = workflow_defaults(&loc);
            assert_eq!(
                (
                    format!("{answered:?}"),
                    error.map(|e| e.to_string()),
                    scratch_defaults(&loc),
                ),
                (
                    format!("{defaults:?}"),
                    read_error,
                    (defaults.workdir.clone(), defaults.max_retries),
                ),
                "{case}"
            );
        }
    }

    #[test]
    fn watch_once_on_a_clean_store_reports_no_anomalies() {
        let (_dir, loc, identity) = watch_test_store();
        let db = loc.file("events.db");
        {
            let backend = Store::open(&db).unwrap();
            let store = Namespaced::new(&backend, &identity);
            store
                .append(
                    conductor::STREAM,
                    ExpectedRevision::Any,
                    &[
                        Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u"}"#.to_vec()),
                        Event::new(
                            ledger::TYPE_UNIT_INTEGRATED,
                            br#"{"id":"u","commit":"c"}"#.to_vec(),
                        ),
                    ],
                )
                .unwrap();
        }
        let anomalies = watch_poll(
            &mut KeptStore::default(),
            &loc,
            &StoreSelection::Sqlite,
            |_| watch::CiProbe::NoRunTip,
        )
        .unwrap();
        assert!(
            anomalies.is_empty(),
            "a clean store must report no anomalies: {anomalies:?}"
        );
    }

    #[test]
    fn parse_watch_args_defaults_to_streaming_with_the_default_interval() {
        let a = parse_watch_args(&[]).unwrap();
        assert!(!a.once);
        assert!(!a.notices);
        assert_eq!(a.interval_secs, watch::DEFAULT_INTERVAL_SECS);
    }

    /// The loop must run to completion over MULTIPLE arguments, in either flag order,
    /// consuming each flag's own width (`--once` is 1, `--interval <s>` is 2) - a
    /// mutated loop-continuation comparison either stops after the first flag or
    /// walks past the slice, so a single-flag input cannot tell the arms apart.
    #[test]
    fn parse_watch_args_accepts_once_and_interval_together_in_either_order() {
        let a = parse_watch_args(&["--interval".to_string(), "5".to_string()]).unwrap();
        assert!(!a.once);
        assert_eq!(a.interval_secs, 5);

        let a = parse_watch_args(&[
            "--interval".to_string(),
            "5".to_string(),
            "--once".to_string(),
        ])
        .unwrap();
        assert!(a.once, "--interval then --once must still set once");
        assert_eq!(a.interval_secs, 5);

        let a = parse_watch_args(&[
            "--once".to_string(),
            "--interval".to_string(),
            "7".to_string(),
        ])
        .unwrap();
        assert!(a.once, "--once then --interval must still set once");
        assert_eq!(a.interval_secs, 7);
        assert!(!a.notices);

        let args = ["--notices", "--once", "--interval", "7"].map(String::from);
        let a = parse_watch_args(&args).unwrap();
        assert!(a.notices && a.once, "--notices takes no value");
        assert_eq!(a.interval_secs, 7);
    }

    rigger::test_cases! {
        parse_watch_args_rejects_a_non_integer_interval_a_missing_value_and_an_unknown_flag:
            assert_every_arg_list_refused(
            parse_watch_args,
            &[&["--interval", "soon"], &["--interval"], &["--bogus"]],
        );
    }

    /// The headline scenario (spec 69, Done-when "a test proves THE WATCHDOG"): a store
    /// seeded with a multi-result spawn, an escalated unit, a unit at reject-recurrence
    /// three, and an out-of-order tail. `rigger watch --once` (here, `watch_poll` - the
    /// function `cmd_watch` calls with no further logic between it and stdout) must print
    /// one line per anomaly naming signal, subject, and response.
    #[test]
    fn watch_once_on_the_seeded_store_reports_one_line_per_anomaly() {
        let (_dir, loc, identity) = watch_test_store();
        let db = loc.file("events.db");
        {
            let backend = Store::open(&db).unwrap();
            let store = Namespaced::new(&backend, &identity);
            // An event recorded before the run (revision 0, corrupted below), then the run's
            // boundary in front of every anomaly: the poll reads the run from here (spec 101).
            store
                .append(
                    conductor::STREAM,
                    ExpectedRevision::Any,
                    &[
                        Event::new("E", vec![0]),
                        Event::new(
                            runscope::TYPE_RUN_STARTED,
                            br#"{"run":"watch-run"}"#.to_vec(),
                        ),
                    ],
                )
                .unwrap();
            // An escalated unit.
            store
                .append(
                    conductor::STREAM,
                    ExpectedRevision::Any,
                    &[
                        Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u-esc"}"#.to_vec()),
                        Event::new(ledger::TYPE_UNIT_ESCALATED, br#"{"id":"u-esc"}"#.to_vec()),
                    ],
                )
                .unwrap();
            // A unit at reject-recurrence three, same cause each time.
            for attempt in 1..=3u32 {
                store
                    .append(
                        conductor::STREAM,
                        ExpectedRevision::Any,
                        &[Event::new(
                            ledger::TYPE_UNIT_STARTED,
                            br#"{"id":"u-fail"}"#.to_vec(),
                        )],
                    )
                    .unwrap();
                store
                    .append(
                        conductor::STREAM,
                        ExpectedRevision::Any,
                        &[Event::new(
                            ledger::TYPE_UNIT_FAILED,
                            format!(r#"{{"id":"u-fail","attempts":{attempt},"cause":"gate:fmt"}}"#)
                                .into_bytes(),
                        )],
                    )
                    .unwrap();
            }
            // A spawn answered three times without the run advancing.
            for _ in 0..3 {
                store
                    .append(
                        conductor::STREAM,
                        ExpectedRevision::Any,
                        &[Event::new(
                            spawn::TYPE_SPAWN_RESULT,
                            br#"{"id":"u-stall/implementer#0"}"#.to_vec(),
                        )],
                    )
                    .unwrap();
            }
        }

        // An out-of-order tail (spec 71's own corruption signature): delete the run stream's
        // revision-0 row - recorded before the run's boundary - and reissue it at the newest
        // position, exactly what a stale (pre-append-guard) writer would do, and exactly the
        // shape `Store::append` itself refuses, so it can only be reproduced by going around it
        // with a raw connection - mirrors
        // `append_refuses_a_stream_whose_position_order_and_revision_order_already_
        // disagree` (src/eventstore/sqlite.rs). The reissued row now sits AFTER the boundary
        // in the log, so the run the poll reads holds it where the log recorded it.
        let scoped_run_stream = loc.run_stream().unwrap();
        {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute(
                "DELETE FROM events WHERE stream = ?1 AND revision = 0",
                [&scoped_run_stream],
            )
            .unwrap();
            // Stamped now: the reissue is the run's newest event, and a stale timestamp would
            // read as a silent driver rather than the disorder under test.
            let now_nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos() as i64;
            conn.execute(
                "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, \
                 revision) VALUES (?1, 'E', 'reissued', X'00', '{}', ?2, ?2, 0)",
                rusqlite::params![scoped_run_stream, now_nanos],
            )
            .unwrap();
        }

        let anomalies = watch_poll(
            &mut KeptStore::default(),
            &loc,
            &StoreSelection::Sqlite,
            |_| watch::CiProbe::NoRunTip,
        )
        .unwrap();
        let signals: Vec<watch::Signal> = anomalies.iter().map(|a| a.signal).collect();
        assert_eq!(
            signals,
            vec![
                watch::Signal::Escalated,
                watch::Signal::RejectRecurrence,
                watch::Signal::FrontierStall,
                watch::Signal::StoreIntegrity,
            ],
            "one line per anomaly, in Design order: {anomalies:?}"
        );
        // Each line names its signal, subject, and response - never a bare fact.
        let by_signal = |s: watch::Signal| anomalies.iter().find(|a| a.signal == s).unwrap();
        let esc = by_signal(watch::Signal::Escalated).line();
        assert!(esc.contains("escalated blockers") && esc.contains("u-esc"));
        assert!(esc.contains("rigger-handle-an-escalation"));
        let rr = by_signal(watch::Signal::RejectRecurrence).line();
        assert!(rr.contains("reject-recurrence trend") && rr.contains("u-fail"));
        assert!(rr.contains("rigger-diagnose-churn"));
        let fs = by_signal(watch::Signal::FrontierStall).line();
        assert!(fs.contains("frontier progress") && fs.contains("u-stall/implementer#0"));
        assert!(fs.contains("stop the driver and diagnose"));
        let si = by_signal(watch::Signal::StoreIntegrity).line();
        assert!(si.contains("store integrity"));
        assert_eq!(
            by_signal(watch::Signal::StoreIntegrity).subject,
            conductor::STREAM
        );
        assert_eq!(by_signal(watch::Signal::StoreIntegrity).magnitude, 1);
        assert!(si.contains(watch::ORDER_SIGNATURE_REPAIR_DOC_REF));
    }

    /// `rigger watch`'s signal set covers every signal `rigger-watch-a-run` names (spec 69
    /// Done-when), pinned against the same [`watch::SKILL_SIGNAL_NAMES`] the pure `detect`
    /// tests pin against - a superset relation (store integrity is the automation's own
    /// sixth check), never equality.
    #[test]
    fn the_watchdog_command_signal_set_covers_every_signal_the_watch_skill_names() {
        let command_signals: std::collections::BTreeSet<&str> = [
            watch::Signal::Escalated,
            watch::Signal::DeadDriver,
            watch::Signal::DashNotServing,
            watch::Signal::RejectRecurrence,
            watch::Signal::FrontierStall,
            watch::Signal::StoreIntegrity,
        ]
        .iter()
        .map(|s| s.name())
        .collect();
        for skill_signal in watch::SKILL_SIGNAL_NAMES {
            assert!(
                command_signals.contains(skill_signal),
                "the watchdog command must cover skill signal {skill_signal:?}; got \
                 {command_signals:?}"
            );
        }
    }

    /// `watch_poll` must ACTUALLY PROBE a recorded dash marker's port over a real socket
    /// (`dash::dash_serving_on`), not merely thread the marker through unexamined: a marker
    /// naming a port nothing answers on (the process is gone / the port was never bound) is
    /// reported as [`watch::Signal::DashNotServing`], naming the dead pid and port, exactly
    /// as `rigger-restore-the-dash` diagnoses.
    #[test]
    fn watch_once_reports_dash_not_serving_when_the_marker_names_a_dead_holder() {
        let (_dir, loc, _identity) = watch_test_store();
        // A port nothing listens on - a probe against it gets connection-refused, exactly the
        // "hung holder is gone" case the marker/probe split exists to catch. It is the reserved
        // `tcpmux`, which the OS never hands to a caller that names no port, so no other test
        // process can be given it.
        let dead_port = 1;
        let marker_path = std::path::PathBuf::from(loc.file(DASH_MARKER_FILE));
        dash::DashMarker {
            port: dead_port,
            pid: 999_999,
        }
        .write(&marker_path)
        .unwrap();

        let anomalies = watch_poll(
            &mut KeptStore::default(),
            &loc,
            &StoreSelection::Sqlite,
            |_| watch::CiProbe::NoRunTip,
        )
        .unwrap();
        assert_eq!(anomalies.len(), 1, "got: {anomalies:?}");
        let a = &anomalies[0];
        assert_eq!(a.signal, watch::Signal::DashNotServing);
        assert!(a.detail.contains("999999"), "detail: {}", a.detail);
        assert!(
            a.detail.ends_with(&format!("on port {dead_port}")),
            "detail: {}",
            a.detail
        );
        assert!(a.line().contains("rigger-restore-the-dash"));
    }

    /// The [`watch::DashProbe::Serving`] counterpart: a marker naming a port a REAL
    /// rigger-dash-shaped listener answers on (carrying [`dash::DASH_HEADER`], the exact
    /// marker `dash_serving_on` itself checks for) reports NO anomaly - the probe's actual
    /// result gates the branch, not just whether a marker is present.
    #[test]
    fn watch_once_reports_no_anomaly_when_the_dash_marker_names_a_real_serving_holder() {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\n{}: probe\r\nConnection: close\r\n\r\n",
                        dash::DASH_HEADER
                    )
                    .as_bytes(),
                );
            }
        });

        let (_dir, loc, _identity) = watch_test_store();
        let marker_path = std::path::PathBuf::from(loc.file(DASH_MARKER_FILE));
        dash::DashMarker {
            port,
            pid: std::process::id(),
        }
        .write(&marker_path)
        .unwrap();

        let anomalies = watch_poll(
            &mut KeptStore::default(),
            &loc,
            &StoreSelection::Sqlite,
            |_| watch::CiProbe::NoRunTip,
        )
        .unwrap();
        assert!(
            anomalies.is_empty(),
            "a marker naming a real serving dash must report no anomaly: {anomalies:?}"
        );
    }
}
