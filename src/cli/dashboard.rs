use super::{
    clone_stamp, community, conductor, config_store, configured_grounder, contextgraph,
    critique_store, dash, graph_rebuild_owed_note, handed_stamp, joined_with_archive, ledger,
    matters_of, mcpserver, on_record, open_graph_for_write, open_sqlite_store, over_the_run_store,
    progress, read_owed, read_run_progress, registry_entry, relaunch, resolve_run_base,
    resolve_store, run_branch_at, runscope, scratch_defaults, store_selection, store_selection_at,
    store_to_read_in, talk, tree_source, with_project_store, Bell, ContextGraph, Event, EventStore,
    HandOver, KeptStore, Landings, Namespaced, OpenGraph, Path, PathBuf, Position, Projector,
    ReadGraph, Res, Sidecar, Site, SiteOpens, SocketAddr, Stamp, Store, StoreLocation,
    StoreSelection, RIGGER_DIR,
};
use rigger::claude_push::ClaudePush;
use rigger::eventstore::{connected_at_once, redact_conn};
use rigger::matters::Matter;
use rigger::message_store::HeldMessages;
use rigger::messages::{notice, Conversation, HostPush, Sought};
use rigger::worktree::InRepo;
use rigger_domain::code_view::{Tests, ViewFilter};
use rigger_domain::composed::{Label, WholeMemo};
use rigger_domain::contextgraph::part::{part, standings, Found, Standing};
use rigger_domain::review::{last_spoken_in, Meetings, MetOn, Opened, PieceMeetings};
use rigger_domain::run::list::{read_runs, Archive};
use rigger_domain::run::opened::{find_run, OpenedRun, RunPlace};
use rigger_domain::run::read::HeldRun;
use rigger_os::host::clone_is_gone;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

/// Env override (milliseconds) for the self-reap watcher's poll interval (spec 39, criterion 3),
/// and its production default. The crate's own integration test sets the env small so the
/// detached dash's self-reap is observable within the test, without changing the shipped cadence.
const DASH_REAP_POLL_ENV: &str = "RIGGER_DASH_REAP_POLL_MS";
const DASH_REAP_POLL_DEFAULT_MS: u64 = 5_000;

/// Env override (seconds) for the self-reap watcher's IDLE WINDOW (spec 50, criterion 5): a
/// registered instance whose heartbeat is older than this counts as no longer live. Absent, the
/// window defaults to the registry's own idle bound ([`rigger::registry::DEFAULT_IDLE_MS`]) so the
/// reader and the reaper share one staleness authority; the crate's own integration test sets it
/// small so the singleton's self-reap is observable within the test rather than on the shipped
/// multi-minute cadence.
const DASH_REAP_STALE_ENV: &str = "RIGGER_DASH_REAP_STALE_SECS";

/// `rigger dash` - serve the project's dashboard (spec 11, unit 2).
///
/// A READ-ONLY window over the existing projections: the conductor stays the sole mutation
/// authority, so the dash has no write or control surface (enforced in [`dash::route`],
/// which answers only `GET`). It is served on loopback (`127.0.0.1`, default
/// [`dash::DEFAULT_PORT`], override with `--port`). `--export <path>`, which wrote the old page as
/// one file, is refused before any store is read (spec 307).
///
/// Composition mirrors the sibling operator reads (`stats`, `graph`): it reads the root's
/// `events.db` + `graph.db`, resolved as every reader resolves its store ([`store_to_read_in`]),
/// and answers each request as they stand then, so the page reflects the run
/// as it advances: it holds the run it read, and reads what was recorded since ([`HeldRead`]).
/// An ABSENT `events.db` reads as an empty run (guarded BEFORE
/// [`Store::open`], which would otherwise create it), so an operator can launch the dash
/// first and watch the run populate it. The context graph is best-effort: a grep-only run
/// never builds one, and an absent or unreadable `graph.db` yields an empty graph rather
/// than failing the whole page.
pub(crate) fn cmd_dash(args: &[String]) -> Res {
    // `--port <n>`; loopback only (no host flag by design).
    // `--reap-on-idle` makes this dash SELF-REAP when the run it serves goes idle/complete
    // (spec 39, criterion 3) - never passed by the guard-bound `rigger run` dash (which keeps
    // its `ReapedChild`). `--exit-on-stdin-close` makes this dash exit once its stdin reaches
    // its end: the `rigger run` dash passes it, so the run's pipe bounds the dash's life.
    // `--port-from <n>` binds the first free port at or above `n` instead of the one fixed
    // `--port`, and prints the URL it serves at as a line on stdout: the `rigger run` dash passes
    // it, so the address the run records is the one its own dash bound.
    let mut port: u16 = dash::DEFAULT_PORT;
    let mut first_free = false;
    let mut reap_on_idle = false;
    let mut exit_on_stdin_close = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--export" => {
                return Err("dash: --export is refused: the old page is gone, and a run and the \
                            project's understanding each save as one file from the console's palette"
                    .into())
            }
            flag @ ("--port" | "--port-from") => {
                i += 1;
                port = args
                    .get(i)
                    .and_then(|p| p.parse().ok())
                    .ok_or_else(|| format!("dash: {flag} expects a port number (1-65535)"))?;
                first_free = flag == "--port-from";
            }
            "--reap-on-idle" => reap_on_idle = true,
            "--exit-on-stdin-close" => exit_on_stdin_close = true,
            other => return Err(format!("dash: unknown argument {other:?}").into()),
        }
        i += 1;
    }

    // The store every reader reads ([`store_to_read_in`]): from a subdirectory or a linked
    // worktree, the root's own.
    let site = Site::here();
    let (loc, selection) = store_to_read_in(&site)?;
    let events_db = loc.record();
    let graph_db = loc.file("graph.db");
    let progress_db = loc.file("progress.db");
    let identity = loc.identity()?;
    // The open project is the entry a run or courier of this store writes: the registry's id is
    // over the folder and the store, never the name, which two projects may share.
    let writer = rigger::registry::Writer::Driver;
    let open = registry_entry(identity.clone(), &loc, &loc.owner(), &selection, writer).id();
    // The dashboard only reads the graph: one that owes its rebuild is served as it stands, and
    // the dash says so once at start (spec 101).
    if let Some(note) = graph_rebuild_owed_note(&graph_db, &identity) {
        rigger::whole_line::say(format_args!("{note}"));
    }
    // The scratch root whose markers rigger stats to present each agent's liveness age (spec
    // 14). Resolved once; a repo-less invocation with no `RIGGER_TMPDIR`/configured `workdir`
    // either leaves it empty and the view omits ages (see the resolution below for why an
    // explicit override still resolves without a repo).
    // The configured remediation bound (same config) sets the `#n/max` on a current-blocker
    // `reject-recurrence` line whose failure carries no stamped bound, so the dashboard and
    // `rigger status` agree on it. Read via the SAME
    // shared, validate-independent `scratch_defaults` resolver `cmd_status`/
    // `reclaim_spawn_scratch`/`cmd_replay` all use (spec 83 criterion 2, round 3)
    // - never `config::load`, which additionally requires a fully loadable `.rigger/agents/`
    // fleet AND a passing `Config::validate` just to learn these two fields; `arch-u83c3-dash-
    // scratch-defaults-not-migrated` found `cmd_dash` was left on the old pattern, silently
    // losing a configured `defaults.workdir`/`defaults.max_retries` (and every agent's
    // liveness age on the dashboard with it) whenever `Config::validate` failed for an
    // unrelated reason. Read from the resolved store's own `loc`, so the scratch root below is
    // the store's owning root's, keeping its documented repo-less degrade.
    let (workdir, max_retries) = scratch_defaults(&loc);
    let scratch_root = {
        let repo = if site.toplevel()?.is_empty() {
            String::new()
        } else {
            loc.repo_root()
        };
        // An empty `repo` alone must NOT force an empty scratch root: `RIGGER_TMPDIR` (or a
        // configured `workdir`) is an EXPLICIT override that `worktree::scratch_root_path`
        // already answers correctly with no git repo at all (its own first match arm checks the
        // override before ever consulting `repo`) - a `rigger dash` launched from a directory
        // with no git repository above it is not exotic: a whole-tree copy that excludes `.git`
        // (this project's own gate sweep's scratch-tree build, spec 78's
        // test-efficacy step) produces exactly that cwd, and silently dropping an explicit
        // `RIGGER_TMPDIR` there blinds the self-reap watcher (spec 62, criterion 5) to this
        // project's own agent-liveness marker. Only when NEITHER signal is present (no repo, no
        // env override, no configured `workdir`) does this stay empty, preserving the original
        // repo-less degrade below (no scratch to probe, no directory fabricated from a bare cwd).
        let has_explicit_root = std::env::var(rigger::worktree::SCRATCH_ROOT_ENV)
            .is_ok_and(|v| !v.trim().is_empty())
            || !workdir.trim().is_empty();
        if repo.is_empty() && !has_explicit_root {
            String::new()
        } else {
            // The dash only READS this root (marker probes); it never places work under it,
            // so it resolves without creating - creation is the run's (`scratch_root_from_env`),
            // and creation is where the cache home's orphan-root reclaim runs.
            rigger::worktree::scratch_root_path_from_env(&repo, &workdir)
        }
    };
    // A clone taken BEFORE the `provider` closure below moves the original: the self-reap
    // watcher (spec 62, criterion 5) needs this project's own scratch root to check its agent
    // liveness markers directly, but `provider` is a `move` closure that would otherwise
    // consume `scratch_root` entirely, leaving nothing for the watcher spawned much later in
    // this function. Cheap regardless of `reap_on_idle` (an empty string when repo-less).
    let reap_scratch_root = scratch_root.clone();
    // The FALLBACK release-target base the ready-to-release handoff (spec 38, criterion 3) names
    // on the dash. `build_state` reads the base PERSISTED on this run's RunStarted from the
    // events it projects each request, so the live dash names the base the run actually anchored
    // on even though it inherits only the environment (never the run's `--base` flag). This
    // env/default resolution is used ONLY when the run predates base persistence (or ran with no
    // repo) and carries no persisted base, keeping the dash and `rigger status` on one handoff.
    let (release_base, _) = resolve_run_base(None, std::env::var("RIGGER_BASE").ok().as_deref());

    // The machine-global instance registry the singleton's self-reap watcher polls (spec 50,
    // criterion 5) - resolved ONLY when this is the detached, self-reaping singleton
    // (`--reap-on-idle`) and the environment has a state home (a homeless environment holds no
    // registry, so the watcher never starts and the dash simply serves). `None` for the guard-bound
    // `rigger run` dash, which never starts a watcher (it keeps its `ReapedChild`).
    // Retargets spec 39's per-run liveness snapshot at the singleton: the reap trigger is now the
    // registry (every instance on the machine), not this one project's run, so no per-RUN inputs
    // are captured here. Spec 62 criterion 5 adds a second, per-PROJECT (never per-run) signal
    // alongside it: `reap_scratch_root` above, so the watcher can also see THIS project's own
    // agent-liveness markers directly - and, as of round 2, every OTHER registered project's own
    // too, derived from the registry it already polls - see `watch_and_self_reap_on_idle`.
    let reap_registry_dir = reap_on_idle.then(rigger::registry::default_dir).flatten();

    // The SEPARATE, lazy graph provider for `/api/graph` (spec 45, criteria 1+2). It opens the
    // projection and reads the graph ONLY when a graph request, or one for the project's understanding
    // as one file (spec 306), arrives - never on the state
    // poll - so a whole-graph read never rides the poll. It reads the WHOLE projection DIRECTLY
    // (`dash_read_whole_graph`), NOT the records around `graph_seeds(events)` the state
    // graph provider draws, so the overview and the seeded neighborhood reach any node the
    // projection holds - fixing the never-built-repo dead-end where an empty run-seed set collapsed
    // the graph to `Graph::default()`. Read-only, and opened anew for each request: the
    // dash still starts before the store exists, and an absent/empty graph degrades to an empty
    // result, never an error. Its own clones of the db path + identity, captured before the state
    // graph and polled providers below move the originals.
    // The machine-global instance registry (spec 50), for the landing list AND the ATTACH
    // resolver (criterion 3). `None` in a homeless environment: the landing is then empty and no
    // `?instance=` selector can resolve, but the dash still serves its own local project.
    let registry_dir = rigger::registry::default_dir();

    // The code halves the dash's own project resolved whole, held for the life of the dash
    // beside the worktree facts its head reads keep ([`WholeMemo`]): a request of a tree,
    // worktree files, filter and grain the memo holds resolves no code again, and merges the
    // log as it stands. A read of another tree drops every held whole; of one tree it holds
    // [`WholeMemo::BOUND`], dropping the least recently read. An attached instance's read is
    // never held: its stamps are another store's. The graph view and the state request share it,
    // the state request taking from it only over a worktree that differs from its snapshot.
    let held = Arc::new(WholeMemo::new(WholeMemo::BOUND));

    let graph_provider = {
        let graph_db = graph_db.clone();
        let identity = identity.clone();
        let registry_dir = registry_dir.clone();
        let held = Arc::clone(&held);
        // The selected instance (spec 50, criterion 3) chooses WHICH store's whole graph is read:
        // the dash's own project by default, an attached instance's LOCAL graph projection when
        // one is selected, or an empty graph for a since-gone selector - never an error.
        move |instance: Option<&str>, tests: Tests, resolution: f64| -> dash::GraphRead {
            match dash_resolve_attach(instance, registry_dir.as_deref()) {
                DashAttach::Local => {
                    dash_read_whole_graph(&graph_db, &identity, tests, resolution, Some(&held))
                }
                DashAttach::Instance(inst) => dash_attach_graph(&inst, tests, resolution),
                DashAttach::Empty => dash::GraphRead {
                    label: Some(unattached(instance)),
                    ..dash::GraphRead::default()
                },
            }
        }
    };

    // The DIRECTED-CALL provider for `/api/graph?view=calls` (spec 52, criterion 4): the SAME lazy
    // direct-projection provider the whole-graph views use, but running the store-side directed
    // traversal `ContextGraph::calls` (the execution path / call sites of a seed) instead of reading
    // the whole graph. Opened only on a call request, never on the state poll; per-request-open and
    // best-effort like `graph_provider`, so an absent / empty graph or a seed with no calls degrades
    // to an empty `CallGraph`, never an error. Chooses WHICH store to walk from the same spec-50
    // attach selector.
    let calls_provider = {
        let graph_db = graph_db.clone();
        let identity = identity.clone();
        let registry_dir = registry_dir.clone();
        move |instance: Option<&str>,
              seed: &[String],
              direction: contextgraph::Direction,
              depth: i64,
              tier_floor: &str,
              tests: Tests|
              -> dash::CallsRead {
            match dash_resolve_attach(instance, registry_dir.as_deref()) {
                DashAttach::Local => dash_read_calls(
                    &graph_db, &identity, seed, direction, depth, tier_floor, tests,
                ),
                DashAttach::Instance(inst) => {
                    dash_attach_calls(&inst, seed, direction, depth, tier_floor, tests)
                }
                DashAttach::Empty => dash::CallsRead {
                    label: Some(unattached(instance)),
                    ..dash::CallsRead::default()
                },
            }
        }
    };

    // The parts of the dash's own project's code that the words a person types name (spec 303), read
    // near those words only when it is asked for.
    let words_provider = {
        let (graph_db, identity) = (graph_db.clone(), identity.clone());
        move |words: &[String]| dash_read_words(&graph_db, &identity, words)
    };

    // One part of the dash's own project's code by its id (spec 303), read only when the console
    // opens it.
    let part_provider = {
        let (graph_db, identity) = (graph_db.clone(), identity.clone());
        move |id: &str| dash_read_part(&graph_db, &identity, id)
    };

    // Where the places a record of that project's memory names stand in its code (spec 304), read
    // near them only when the console opens the record, or near those of every record when the
    // project's understanding is made into one file (spec 306).
    let places_provider = {
        let (graph_db, identity) = (graph_db.clone(), identity.clone());
        let root = loc.repo_root();
        move |ids: &[String]| dash_read_places(&graph_db, &identity, Path::new(&root), ids)
    };

    // The decisions and findings around the run's own that `/api/state` draws,
    // from the selected instance's store; no other path or poll reads them.
    let state_graph_provider = {
        let identity = identity.clone();
        let registry_dir = registry_dir.clone();
        move |instance: Option<&str>, events: &[Event]| -> dash::GraphRead {
            match dash_resolve_attach(instance, registry_dir.as_deref()) {
                DashAttach::Local => dash_read_graph(&graph_db, &identity, events, Some(&held)),
                DashAttach::Instance(inst) => {
                    let graph_db = instance_rigger_dir(&inst).join("graph.db");
                    dash_read_graph(&graph_db.to_string_lossy(), &inst.project, events, None)
                }
                DashAttach::Empty => dash::GraphRead {
                    label: Some(unattached(instance)),
                    ..dash::GraphRead::default()
                },
            }
        }
    };

    // How a done run of the dash's own project is landed (spec 231), or none once it has (specs 206 and
    // 311), judged in its repository and record; asked only of a run ready to merge.
    let landings = Arc::new(Landings::default());
    let own_to_land = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        let root = loc.repo_root();
        let landings = Arc::clone(&landings);
        Arc::new(move |events: &[Event], base: &str| {
            let decisions = decisions_since_the_start(events);
            landings.to_land(&root, events, base, || {
                on_record(events, || {
                    dash_read_decisions(&events_db, &identity, &decisions)
                })
            })
        })
    };

    // The same of a run of the selected instance, judged in that one's repository and record.
    let to_land_provider = {
        let registry_dir = registry_dir.clone();
        let (landings, own_to_land) = (Arc::clone(&landings), Arc::clone(&own_to_land));
        move |instance: Option<&str>, events: &[Event], base: &str| -> Option<HandOver> {
            match dash_resolve_attach(instance, registry_dir.as_deref()) {
                DashAttach::Local => own_to_land(events, base),
                DashAttach::Instance(inst) => {
                    let decisions = decisions_since_the_start(events);
                    landings.to_land(&inst.root, events, base, || {
                        on_record(events, || dash_attach_read(&inst, &decisions))
                    })
                }
                DashAttach::Empty => Some(HandOver::PullRequest),
            }
        }
    };

    // The console's list of the dash's own project's runs (spec 212), read only when it is asked
    // for.
    let runs_provider = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        move || dash_read_runs(&events_db, &identity).map_err(|e| e.to_string())
    };

    // The console's list of what is owed across those runs (spec 213), read only when it is asked
    // for.
    let owed_provider = {
        let loc = loc.clone();
        move || dash_read_owed(&loc).map_err(|e| e.to_string())
    };

    // What the console page's header names (spec 308), and what a saved run says it is a run of
    // (spec 305) and a saved understanding that it is of (spec 306): the folder's name, never where
    // it is on disk.
    let project = {
        let root = loc.owner();
        root.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };

    // One run of the dash's own project by its id (spec 301), read only for what the console asks
    // about the run its address names.
    let run_provider = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        move |id: &str| dash_read_opened_run(&events_db, &identity, id).map_err(|e| e.to_string())
    };

    // That project's memory (spec 304), read only when the console shows it or it is made into a file.
    let memory_provider = {
        let (events_db, identity, clone) = (events_db.clone(), identity.clone(), clone_stamp(&loc));
        let root = loc.repo_root();
        move || dash_read_memory(&events_db, &identity, &root, &clone).map_err(|e| e.to_string())
    };

    // The meetings held on that project's specs (spec 236) and on the pieces of its runs (spec 239), read only
    // when the console shows them, and held from one asking to the next, which reads what was recorded since.
    let held = Rc::new(RefCell::new(HeldMeetings::default()));
    let room_provider = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        let (root, held) = (loc.repo_root(), Rc::clone(&held));
        move |on: Option<&MetOn>, at: Option<Position>| {
            let (root, held) = (Path::new(&root), &mut held.borrow_mut());
            dash_read_room(&events_db, &identity, root, held, on, at).map_err(|e| e.to_string())
        }
    };

    // What that project's agents and orchestrators said to each other (spec 321), read only when the console
    // asks for it, and held beside the meetings as they are.
    let messages_provider = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        let root = loc.repo_root();
        move |sought: &Sought, at: Option<Position>| {
            let (root, held) = (Path::new(&root), &mut held.borrow_mut());
            dash_read_messages(&events_db, &identity, root, held, sought, at)
                .map_err(|e| e.to_string())
        }
    };

    // The matters of that project's current run (spec 322), as `rigger status` lists them, over the run
    // the console's stream read: git, the record of its landing, its agents' markers, the workflow and
    // the step lock's file are read only when the stream asks.
    let matters_provider = {
        let (loc, base) = (loc.clone(), release_base.clone());
        move |events: &[Event],
              progress: &[Event],
              waiting: &BTreeMap<String, rigger::questions::Waiting>| {
            let to_land = |base: &str| own_to_land(events, base);
            dash_matters(&loc, &landings, &base, events, progress, waiting, to_land)
                .map_err(|e| e.to_string())
        }
    };

    // Whether that project's record can be read (spec 307), read only when the dash's liveness is
    // asked for.
    let record_provider = {
        let (events_db, identity) = (events_db.clone(), identity.clone());
        move || dash_read_record(&events_db, &identity).map_err(|e| e.to_string())
    };

    // The workflow that project declares today (spec 302), read only when it is asked for.
    let workflow_provider = {
        let root = loc.repo_root();
        move || match config_store::load_project_workflow(Path::new(&root)) {
            Ok(Some(workflow)) => Ok(dash::WorkflowView::of(&workflow)),
            Ok(None) => Err("there is no .rigger/workflow.yml in this project".to_string()),
            Err(why) => Err(why.0),
        }
    };

    // The projection inputs as they stand at every request. The selected instance (spec 50,
    // criterion 3) chooses WHICH store is read: the dash's own project by default, whose run is held
    // from one request to the next, so each reads what was recorded since (spec 242), an attached
    // instance's stores, read whole, when one is selected, or an empty state for a since-gone selector
    // (an empty store renders empty, never an error). The dash starts before the store exists and picks
    // the run up once it does, since an absent log is asked for again at each request.
    let provider = {
        let registry_dir = registry_dir.clone();
        let clone = clone_stamp(&loc);
        let held = Mutex::new(HeldRead::default());
        move |instance: Option<&str>| -> Result<dash::DashInputs, String> {
            match dash_resolve_attach(instance, registry_dir.as_deref()) {
                DashAttach::Local => {
                    // A request that panicked left what is held as it was before it.
                    let read = {
                        let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                        dash_read_run(&events_db, &identity, &clone, &mut held)
                            .map_err(|e| e.to_string())?
                    };
                    let (events, run_id) = runscope::read::current_of(&read);
                    let progress = dash_read_progress(&progress_db, &identity, &run_id);
                    let liveness = dash_read_liveness(&events, &progress, &scratch_root, &run_id);
                    let questions = dash_questions(read, loc.repo_root());
                    Ok((events, progress, liveness, questions, Some(loc.repo_root())))
                }
                DashAttach::Instance(inst) => Ok(dash_attach_inputs(&inst)),
                DashAttach::Empty => Ok((
                    Vec::new(),
                    Vec::new(),
                    std::collections::HashMap::new(),
                    dash::Questions::none(),
                    None,
                )),
            }
        }
    };

    // The LANDING provider (spec 50, criterion 3): the machine-global registry projected into the
    // credential-free instance list, freshly read (and stale-FILTERED, never pruned) on each
    // `/api/instances` poll. `read_live_no_prune`, not `read_live`: an open dash tab polls this on
    // its own schedule, unsynchronized with the self-reap watcher's tick, so a delete here could
    // win a race against the watcher's own `read_all` and permanently erase a foreign project's
    // only route into its `known_roots` set (spec 62 criterion 5 round 4 -
    // `adv-u62c5r4-known-roots-prune-race-with-instances-provider`; see `read_live_no_prune`'s doc).
    let instances_provider = {
        let registry_dir = registry_dir.clone();
        move || -> Vec<dash::InstanceView> {
            match registry_dir.as_deref() {
                Some(dir) => {
                    let now = rigger::registry::now_ms();
                    let live = rigger::registry::read_live_no_prune(
                        dir,
                        now,
                        rigger::registry::DEFAULT_IDLE_MS,
                    );
                    dash::instance_views(&live, now, &open)
                }
                None => Vec::new(),
            }
        }
    };

    // Fixed address + singleton (spec 50, criterion 1): bind the RESOLVED address
    // DIRECTLY - no free-port search. If a rigger dash is already serving that address,
    // report it and exit 0 (never a second dash, never a drifted port); a non-dash
    // holder is a genuine conflict the bind error surfaces (resolve it with `--port`).
    // `--port-from` searches instead and never short-circuits: the dash that binds is the
    // one that chose the port.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let bound = if first_free {
        dash::bind_first_free_from(port).map(dash::SingletonBind::Bound)
    } else {
        dash::bind_singleton(addr)
    };
    match bound {
        Ok(dash::SingletonBind::AlreadyServing(existing)) => {
            // The singleton is the point: a second invocation reports the ONE known
            // address and exits cleanly instead of starting a rival dash.
            println!("rigger dash: already serving on http://{existing}/");
            Ok(())
        }
        // A held port is explained, not silent (spec 62, criterion 3 - HELD-PORT
        // DIAGNOSIS): `bind_singleton` only ever returns `Err` for a genuine, non-dash
        // conflict (a real rigger dash already on this address resolves to
        // `AlreadyServing` above instead), so an `AddrInUse` here always means SOME
        // other process holds the port - name it, and its process state when the
        // process interface can discover it, instead of the bare `io::Error` a plain `?`
        // used to propagate. Any OTHER bind error (e.g. a privileged port with no
        // permission) is unrelated to a held port and passes through unchanged.
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            Err(dash::describe_held_port(addr).into())
        }
        Err(e) => Err(e.into()),
        Ok(dash::SingletonBind::Bound(listener)) => {
            // Self-reap on machine idle (spec 50, criterion 5; spec 62, criterion 5): a
            // SINGLETON started with `--reap-on-idle` runs a background thread that polls
            // the machine-global instance registry AND the agent-liveness markers of THIS
            // project plus EVERY OTHER registered project
            // (round 2's cross-project widening - `watch_and_self_reap_on_idle`'s own doc
            // comment), exiting this process only once NONE of that shows anything live -
            // leaving no orphaned dash on a quiet machine, while surviving one project's
            // run ending as long as another's is still live, AND surviving a live agent
            // on ANY registered project whose courier cadence has lapsed even as THAT
            // project's own registry entry ages out. This retargets spec 39's per-run
            // liveness trigger at the machine-level singleton; it is driven by the
            // registry plus every known project's own agent-liveness check, NOT by any
            // single run's process exiting. Read-only: the watcher only reads the
            // registry and stats marker files. The guard-bound `rigger run` dash
            // omits the flag and keeps its `ReapedChild` reaping
            // instead. Started ONLY on the branch that actually binds and serves - a
            // short-circuited singleton invocation serves nothing and starts no watcher.
            if exit_on_stdin_close {
                std::thread::spawn(exit_once_stdin_closes);
            }
            if first_free {
                println!("http://{}/", listener.local_addr()?);
            }
            if let Some(registry_dir) = reap_registry_dir {
                let poll = dash_reap_poll();
                let idle_window = dash_reap_idle_window();
                std::thread::spawn(move || {
                    watch_and_self_reap_on_idle(registry_dir, reap_scratch_root, idle_window, poll)
                });
            }
            dash::serve_on(
                listener,
                provider,
                state_graph_provider,
                to_land_provider,
                graph_provider,
                calls_provider,
                instances_provider,
                runs_provider,
                owed_provider,
                run_provider,
                workflow_provider,
                words_provider,
                part_provider,
                memory_provider,
                places_provider,
                room_provider,
                messages_provider,
                matters_provider,
                record_provider,
                max_retries,
                run_branch_at,
                &release_base,
                &project,
            )?;
            Ok(())
        }
    }
}

/// The dash self-reap watcher's poll interval (spec 50, criterion 5): how often the detached
/// singleton dash re-checks the machine-global instance registry for a live instance. Env-tunable
/// via [`DASH_REAP_POLL_ENV`] (milliseconds) - the crate's own integration test sets it small so
/// the self-reap is observable quickly - defaulting to [`DASH_REAP_POLL_DEFAULT_MS`]. Clamped to at
/// least 1ms so a `0` override never spins the watcher into a busy loop.
fn dash_reap_poll() -> std::time::Duration {
    let ms = std::env::var(DASH_REAP_POLL_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DASH_REAP_POLL_DEFAULT_MS)
        .max(1);
    std::time::Duration::from_millis(ms)
}

/// The dash self-reap watcher's IDLE WINDOW (spec 50, criterion 5): a registered instance whose
/// heartbeat is older than this counts as no longer live, so once EVERY registered instance has
/// aged past it (and none was refreshed within it) the singleton reaps. Defaults to the registry's
/// own idle window ([`rigger::registry::DEFAULT_IDLE_MS`]) so the reader and the reaper share ONE
/// staleness bound; env-tunable via [`DASH_REAP_STALE_ENV`] (seconds) so the crate's own
/// integration test can make the reap observable on a short window without the shipped multi-minute
/// cadence.
fn dash_reap_idle_window() -> std::time::Duration {
    match std::env::var(DASH_REAP_STALE_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        Some(secs) => std::time::Duration::from_secs(secs),
        None => std::time::Duration::from_millis(rigger::registry::DEFAULT_IDLE_MS),
    }
}

/// The scratch root a REGISTERED project at `root` would resolve for ITSELF (spec 62 criterion
/// 5 round 2: cross-project agent liveness) - that project's OWN `.rigger/workflow.yml`
/// configured workdir, read through the LIGHTWEIGHT [`config_store::read_scratch_workdir`] probe
/// (never the full [`config_store::load`], which would additionally require a loadable agent fleet
/// and a passing [`config_store::Validate::validate`] just to learn one string field - a foreign
/// project this singleton never launched has no business failing this scan over its own
/// unrelated config shape), applied through the SAME read-only resolver every other
/// scratch-touching command in this binary shares ([`rigger::worktree::scratch_root_path`], the
/// authority `reset --build-cache` and `validate`'s residue scan both resolve through) -
/// deliberately WITHOUT this process's own `RIGGER_TMPDIR` override (`env_override: None`):
/// that variable states where THIS invocation places its OWN scratch and carries no meaning for
/// a DIFFERENT project's placement (which, if it set `RIGGER_TMPDIR` at all, did so under its
/// own separate invocation's environment - a value this long-lived singleton was never handed
/// and cannot reconstruct; honoring it here would also collapse EVERY registered project onto
/// the identical directory whenever the operator sets it, defeating the per-project distinction
/// this check exists to draw). Never creates a directory, so scanning a registered project's
/// markers never conjures a `.rigger/tmp` under a project that has none.
fn foreign_instance_scratch_root(root: &str) -> String {
    let rigger_dir = Path::new(root).join(RIGGER_DIR);
    let workdir = config_store::read_scratch_workdir(&rigger_dir).unwrap_or_default();
    rigger::worktree::scratch_root_path(root, &workdir, None)
}

/// The dash self-reap watcher loop (spec 50, criterion 5; spec 62, criterion 5), run on a
/// background thread inside a `--reap-on-idle` SINGLETON dash. On each `poll` tick it reads
/// the machine-global instance registry read-only ([`rigger::registry::read_live`], which prunes
/// entries whose heartbeat has aged past `idle_window`) AND scans for a fresh in-flight AGENT
/// liveness marker ([`rigger::liveness::any_marker_fresh`], the SAME marker mechanism `rigger
/// status` reads, checked against the SAME `idle_window` bound) under `scratch_root` (this
/// LAUNCHING project's own) AND under every OTHER registered project's own derived scratch root
/// (spec 62 criterion 5 round 2 - [`foreign_instance_scratch_root`]); when
/// [`dash::should_reap_singleton`] says the machine is quiet - no registered instance is live,
/// at least one has been seen, and no agent liveness marker anywhere is fresh - it exits the
/// process, terminating the [`dash::serve_on`] that serves it. This RETARGETS spec 39's
/// per-run liveness watch at the machine-level singleton: the dash serves every registered
/// instance and outlives any single run, so it SURVIVES one project's run ending while
/// another's is still live (that instance keeps `read_live` non-empty), SURVIVES a live agent on
/// ANY registered project whose courier cadence has lapsed even as THAT project's own registry
/// entry ages out (spec 62 criterion 5's headline, now closed for every registered project, not
/// only the launching one), and reaps only on a genuinely idle machine - driven by the registry
/// plus every known project's own agent-liveness check, NOT by any single run's process
/// exiting. The `ever_seen_live` latch is the startup-race guard (a just-ensured singleton must
/// not reap before its ensuring run writes its entry); it stays scoped to the registry,
/// unchanged by the agent-liveness addition.
///
/// `known_roots` accumulates every OTHER project's root this watcher has EVER seen registered
/// ([`rigger::registry::read_all`], which - unlike `read_live` - applies no freshness filter and
/// prunes nothing), and is never forgotten: a project once seen keeps its own scratch root
/// checked for the rest of THIS singleton's lifetime, even past the poll where its registry
/// entry itself goes stale and `read_live` prunes it from disk. Without this durability, checking
/// only the CURRENT tick's registry snapshot would re-open almost the exact gap this criterion
/// closes for the launching project: the instant a project's own registry entry ages out and gets
/// pruned, a snapshot-only check would lose the only place it ever learned that project's root
/// from, and go blind to that project's still-fresh agent marker one poll later - mirroring the
/// exact registry-dependence gap criterion 5 round 2 exists to close for every OTHER project.
/// Bounded by how many distinct projects register on this one machine during the singleton's
/// lifetime - small and stable in practice, and each check is a cheap, mostly-empty directory
/// scan. Never returns (it either loops or exits the process).
fn watch_and_self_reap_on_idle(
    registry_dir: PathBuf,
    scratch_root: String,
    idle_window: std::time::Duration,
    poll: std::time::Duration,
) -> ! {
    let ttl_ms = u64::try_from(idle_window.as_millis()).unwrap_or(u64::MAX);
    let mut ever_seen_live = false;
    let mut known_roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    loop {
        std::thread::sleep(poll);
        // Grow the known-roots set from EVERY currently-registered instance BEFORE the
        // `read_live` call below can prune any of them - so a project is remembered the moment
        // it is first seen, even one whose registry entry goes stale and is pruned this very
        // tick. `read_all` applies no freshness filter and deletes nothing.
        for inst in rigger::registry::read_all(&registry_dir) {
            known_roots.insert(inst.root);
        }
        // Read-only scan of the machine-global registry: every instance whose heartbeat is fresher
        // than the idle window. `read_live` also prunes the entries that have aged out, so a dead
        // run's stale entry cannot keep the singleton alive.
        let live = rigger::registry::read_live(&registry_dir, rigger::registry::now_ms(), ttl_ms);
        if !live.is_empty() {
            // Latch: once any live instance has been seen, a later return to zero is genuine machine
            // idle (not the startup gap before the ensuring run's entry has landed).
            ever_seen_live = true;
        }
        // Read-only scan of this LOCAL project's own agent-liveness markers (spec 62, criterion
        // 5), OR any OTHER registered project's own (round 2): the same `idle_window` bound the
        // registry check above uses, so a fresh touch (spec 10's heartbeat) counts as live for
        // exactly as long as a fresh registry heartbeat would. An empty `scratch_root` (repo-less
        // launching project) degrades to no signal, matching every other reader.
        let now = std::time::SystemTime::now();
        let agent_live = rigger::liveness::any_marker_fresh(&scratch_root, now, idle_window)
            || known_roots.iter().any(|root| {
                rigger::liveness::any_marker_fresh(
                    &foreign_instance_scratch_root(root),
                    now,
                    idle_window,
                )
            });
        if dash::should_reap_singleton(live.len(), ever_seen_live, agent_live) {
            // Self-reap: exit the whole process so the singleton leaves no orphan on a quiet
            // machine.
            std::process::exit(0);
        }
    }
}

/// Read this process's stdin to its end, then exit the process: a dash started with
/// `--exit-on-stdin-close` lives exactly as long as the pipe its starter holds open, which the
/// system closes however that starter ends, its own teardown or none.
fn exit_once_stdin_closes() {
    let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    std::process::exit(0);
}

/// What the log of questions says of `read`'s current run: the pieces waiting for a question
/// that holds them or going on with its answer, and the records of questions of every other run (spec
/// 202), and the open questions about its spec, for the dash's one place that says a run is ready to
/// merge (spec 201). `read` is a project's run with the questions of every other run, and `root` that
/// project's root.
fn dash_questions(read: Vec<Event>, root: String) -> dash::Questions {
    dash::Questions {
        waiting: rigger::questions::waiting(&read),
        asked_before: rigger::questions::before_the_run(&read),
        open: Box::new(move || rigger::questions::open_about_run(&read, Path::new(&root))),
    }
}

/// The run the dash answers a page's stream, its snapshot and its list of agents from, held from one
/// request to the next with the store it is read from (spec 242): one for all its pages.
#[derive(Default)]
struct HeldRead {
    store: KeptStore,
    run: HeldRun,
}

impl HeldRead {
    /// The run of the clone `clone` names, the one the dash was started from, from the log `sel` selects,
    /// a local one at `events_db`, under `identity`, whichever other clone's run is newer (spec 215), with
    /// the questions of every other run and none of those runs' other records ([`HeldRun::read`]). An
    /// absent log holds nothing and no file is created ([`KeptStore::over_project`]). A request that fails
    /// leaves what is held, and the next reads what it missed.
    fn read(
        &mut self,
        sel: &StoreSelection,
        events_db: &str,
        identity: &str,
        clone: &Stamp,
    ) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
        let run = &mut self.run;
        let read = |store: &dyn EventStore| Ok(run.read(store, conductor::STREAM)?.to_vec());
        let whose = Some(clone.clone());
        let held = (self.store).over_project(events_db, identity, sel, whose, read)?;
        Ok(held.unwrap_or_default())
    }
}

/// What `held` answers of the dash's own project ([`HeldRead::read`]), from the store its configuration
/// selects at this request.
fn dash_read_run(
    events_db: &str,
    identity: &str,
    clone: &Stamp,
    held: &mut HeldRead,
) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
    // Resolve WHICH backend through the one authority, and SURFACE a genuine selection failure
    // (an unreadable `.rigger/store.conn`, an unreadable/malformed `workflow.yml`, an invalid
    // `store.backend`) with `?` - matching every other real-run-stream read (`canary_stats_lines`,
    // `read_model_drift`, `read_run_units`). Swallowing it into a silent local-sqlite default would
    // read the WRONG store on a server-pinned box whose secret file this user cannot read (the
    // different-user / permission edge §48 contemplates), so the dashboard read reports an empty run
    // against a live server (d-u2rr-observer-selection-loud, spec-19c loud-failure-surfacing).
    let sel = store_selection(None, None)?;
    held.read(&sel, events_db, identity, clone)
}

/// The read of the decisions recorded since the run of `run` started, where a landing of it recorded
/// by hand since stands ([`runscope::landing::of`]): the state is polled, so no earlier one is read.
fn decisions_since_the_start(
    run: &[Event],
) -> impl Fn(&dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error> {
    let from = runscope::current_run_start(run).map_or(0, |start| start.revision);
    move |store| runscope::read_decisions_from(store, conductor::STREAM, from)
}

/// The matters, now, of the run whose records are `events`, the current one of the dash's own project,
/// whose store is at `loc` ([`matters_of`]): its `progress` and what its pieces wait on are `waiting`.
/// Once it is done it is handed over as `rigger status` hands it over, on the base it recorded or else
/// `base`, by the way `to_land` answers for that base, or not at all where it answers none.
fn dash_matters(
    loc: &StoreLocation,
    landings: &Landings,
    base: &str,
    events: &[Event],
    progress: &[Event],
    waiting: &BTreeMap<String, rigger::questions::Waiting>,
    to_land: impl FnOnce(&str) -> Option<HandOver>,
) -> Result<Vec<Matter>, serde_json::Error> {
    let root = loc.repo_root();
    let base = runscope::current_run_base(events).unwrap_or_else(|| base.to_string());
    let release = ledger::project(events)?.release_ready(
        &run_branch_at(Some(&root), events),
        &base,
        || to_land(&base),
        // No matter says what is open about the run's spec.
        || None,
    );
    let shown = release.map(|release| (release, landings.shown_as_of(&root, events)));
    let shown = shown.as_ref().map(|(release, shown)| (release, shown));
    matters_of(loc, events, progress, waiting, shown, SystemTime::now())
}

/// `read` over the log at `events_db` under `identity`, of the dash's own project. An absent log
/// holds nothing, and no file is created ([`with_project_store`]).
fn dash_read_decisions(
    events_db: &str,
    identity: &str,
    read: impl FnOnce(&dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error>,
) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    Ok(with_project_store(events_db, identity, &sel, None, read)?.unwrap_or_default())
}

/// Every run of this project, whichever clone's, for the console's list (spec 212): the records the list folds, by
/// type, from the log at `events_db` under `identity` and from the episode archive beside it, whose
/// state the list says. An archive that cannot be read, or is not that log's, leaves the list what the
/// log holds. An absent log is no runs, whatever archive stands there, and no file is created
/// ([`with_project_store`]).
fn dash_read_runs(
    events_db: &str,
    identity: &str,
) -> Result<dash::RunsView, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    let read = |store: &dyn EventStore| read_runs(store, conductor::STREAM);
    let live = with_project_store(events_db, identity, &sel, None, read)?.unwrap_or_default();
    let (events, archive) = joined_with_archive(events_db, &sel, live, None, read);
    Ok(dash::RunsView::of(&events, archive))
}

/// The run `id` of this project, whichever clone's (spec 301), `None` when it has none: its records from the log at
/// `events_db` under `identity`, joined, where that may lack one ([`run_in_the_log`]), with those the
/// episode archive beside it holds, as [`dash_read_runs`] joins the list's, and nothing of any other run ([`RunPlace::read`]), whose blocks
/// of a sealed archive are left unopened.
fn dash_read_opened_run(
    events_db: &str,
    identity: &str,
    id: &str,
) -> Result<Option<OpenedRun>, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    let read = |store: &dyn EventStore, place: &RunPlace| place.read(store, conductor::STREAM);
    let found = with_project_store(events_db, identity, &sel, None, |store| {
        run_in_the_log(store, &sel, id)
    })?;
    Ok(found.flatten().map(|(live, place, is_whole)| {
        let (events, archive) = match is_whole {
            true => (live, Archive::Read),
            false => {
                joined_with_archive(events_db, &sel, live, Some(id), |store| read(store, &place))
            }
        };
        OpenedRun {
            events,
            archive,
            latest: place.latest,
        }
    }))
}

/// The records of the run `id` the log `store`, under `sel`, holds, where they lie, and whether they are all there
/// are of it: no reset moves any out of a server's, so whether one did is asked of the embedded log alone
/// ([`RunPlace::is_whole`]).
fn run_in_the_log(
    store: &dyn EventStore,
    sel: &StoreSelection,
    id: &str,
) -> Result<Option<(Vec<Event>, RunPlace, bool)>, rigger::eventstore::Error> {
    let Some(place) = find_run(store, conductor::STREAM, id, clone_is_gone)? else {
        return Ok(None);
    };
    let is_whole = !sel.is_sqlite() || place.is_whole(store, conductor::STREAM)?;
    let live = place.read(store, conductor::STREAM)?;
    Ok(Some((live, place, is_whole)))
}

/// The project's messages and the meetings on its specs and on the pieces of its runs, as the dash holds them
/// between one asking and the next, and the store they were read from, `None` before the first.
#[derive(Default)]
struct HeldMeetings {
    of: Option<StoreSelection>,
    messages: HeldMessages,
    meetings: Meetings,
    runs: PieceMeetings,
    /// When a meeting on a piece was first opened, which [`PieceMeetings::open`] is told the time since.
    first_opened: Option<Instant>,
}

impl HeldMeetings {
    /// Nothing read yet, of the store `sel` selects, out of which a reset moves records where it is the embedded
    /// log.
    fn none_of(sel: &StoreSelection) -> Self {
        HeldMeetings {
            of: Some(sel.clone()),
            runs: PieceMeetings::of_a_record(sel.is_sqlite()),
            ..HeldMeetings::default()
        }
    }

    /// The store to read on from, of the log at `events_db`; `None` for an absent log, of which no file is
    /// created. What was read of it before it was gone, or of another store, is let go: one under another
    /// selection, or another record put at the same path, an earlier copy of the one read among them
    /// ([`Self::is_of`]).
    fn store_at(
        &mut self,
        events_db: &str,
    ) -> Result<Option<Box<dyn EventStore>>, Box<dyn std::error::Error>> {
        let sel = store_selection(None, None)?;
        let nothing_read = || HeldMeetings::none_of(&sel);
        let is_absent = sel.log_absent(events_db);
        if is_absent || self.of.as_ref() != Some(&sel) {
            *self = nothing_read();
        }
        if is_absent {
            return Ok(None);
        }
        if !sel.is_sqlite() {
            return resolve_store(&sel, events_db).map(Some);
        }
        let log = open_sqlite_store(events_db)?;
        if !self.is_of(&log)? {
            *self = nothing_read();
        }
        Ok(Some(Box::new(log)))
    }

    /// Whether what is held was read of `log`: it holds the last event read of each stream where that stood
    /// ([`Store::holds_event`]), and so each before it, or held it until a reset moved it, where one moves its
    /// type ([`Store::has_held_event`]). It reads no event.
    fn is_of(&self, log: &Store) -> Result<bool, rigger::eventstore::Error> {
        let of_the_meetings = self.meetings.last().chain(self.runs.last());
        for last in self.messages.last().into_iter().chain(of_the_meetings) {
            if !log.holds_event(last)? {
                return Ok(false);
            }
        }
        let moved = self.runs.last_moved();
        moved.map_or(Ok(true), |last| log.has_held_event(last))
    }
}

/// Have `held` hold every meeting held on a spec of the project at `root`, read from the critique's own stream
/// and the project's record under `identity`, both in `backend`, as far as it does not yet ([`Meetings::read`]).
fn read_meetings(
    held: &mut Meetings,
    backend: &dyn EventStore,
    identity: &str,
    root: &Path,
) -> Result<(), rigger::eventstore::Error> {
    let critiques = critique_store(backend, identity);
    let project = Namespaced::new(backend, identity);
    held.read(&critiques, &project, root)?;
    Ok(())
}

/// Every meeting held on a spec of the project at `root` (spec 236) and on a piece of any run on record (spec
/// 239), whichever clone's, as they stood at the place `at` of the log, where one is given ([`read_meetings`],
/// and [`PieceMeetings::read`] with the decisions that read, none twice), and open at the one `on` names, or else
/// the one last spoken in, of the log at `events_db`. A run of which the log does not hold all, or that no longer
/// stands, is read whole, as [`dash_read_opened_run`] reads it, as its meeting is opened ([`PieceMeetings::open`]).
/// An absent log holds none ([`HeldMeetings::store_at`]).
fn dash_read_room(
    events_db: &str,
    identity: &str,
    root: &Path,
    held: &mut HeldMeetings,
    on: Option<&MetOn>,
    at: Option<Position>,
) -> Result<dash::RoomView, Box<dyn std::error::Error>> {
    let Some(backend) = held.store_at(events_db)? else {
        return Ok(dash::RoomView::of(&[], &[], None));
    };
    read_meetings(&mut held.meetings, backend.as_ref(), identity, root)?;
    let HeldMeetings {
        meetings,
        runs,
        first_opened,
        ..
    } = held;
    let heard = meetings.heard();
    let project = Namespaced::new(backend.as_ref(), identity);
    runs.read(&project, heard, clone_is_gone)?;
    let then = at.map(|at| (meetings.at(at), runs.at(heard, at)));
    let (specs_then, runs_then) = then.unzip();
    let specs = specs_then.as_deref().unwrap_or(meetings.shown());
    let of_runs = runs_then.as_deref().unwrap_or(runs.shown());
    let on = on.cloned().or_else(|| last_spoken_in(specs, of_runs));
    let whole = |id: &str| -> Result<_, Box<dyn std::error::Error>> {
        let Some(run) = dash_read_opened_run(events_db, identity, id)? else {
            return Ok(Default::default());
        };
        let unread = match &run.archive {
            Archive::Unreadable { reason } => Some(reason.clone()),
            Archive::Read | Archive::Absent => None,
        };
        Ok((run.events, unread))
    };
    let opened = match on {
        None => None,
        Some(on @ MetOn::Spec { .. }) => {
            let meeting = specs.iter().find(|one| one.on == on).cloned();
            let unread = None;
            Some(Opened {
                on,
                meeting,
                unread,
            })
        }
        Some(on) => {
            let now = first_opened.get_or_insert_with(Instant::now).elapsed();
            Some(runs.open(&on, heard, at, now, whole)?)
        }
    };
    let of_runs = runs_then.as_deref().unwrap_or(runs.shown());
    Ok(dash::RoomView::of(specs, of_runs, opened))
}

/// The page `sought` of what the agents and orchestrators of the project at `root` said to each other (spec
/// 321), the questions asked and their answers among it, whichever clone's, as it stood at the place `at` of
/// the log where one is given, each message and question with the meetings it stands in: read from the
/// project's record under `identity`, in the log at `events_db`, as far as `held` does not hold it yet
/// ([`HeldMessages::read`]), and then the meetings, so each that one read stands in is known. An absent log
/// holds no message ([`HeldMeetings::store_at`]).
fn dash_read_messages(
    events_db: &str,
    identity: &str,
    root: &Path,
    held: &mut HeldMeetings,
    sought: &Sought,
    at: Option<Position>,
) -> Result<dash::MessagesView, Box<dyn std::error::Error>> {
    let Some(backend) = held.store_at(events_db)? else {
        let none = Conversation::default();
        return Ok(none.page(sought, at, |_| Default::default()).into());
    };
    let messages = held
        .messages
        .read(&Namespaced::new(backend.as_ref(), identity))?;
    read_meetings(&mut held.meetings, backend.as_ref(), identity, root)?;
    let page = messages.page(sought, at, |place| held.meetings.standing_at(place));
    Ok(page.into())
}

/// The project's memory (spec 304), read as [`cmd_peers`](super::observe::cmd_peers) reads it in the folder of the clone `clone`
/// names, so each record is marked as `rigger peers` marks it there: over the log at `events_db` under
/// `identity`, and the main line of the repository at `root`. An absent log is an empty memory, and no file is created ([`with_project_store`]).
fn dash_read_memory(
    events_db: &str,
    identity: &str,
    root: &str,
    clone: &Stamp,
) -> Result<Sidecar, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    let read = |store: &dyn EventStore| {
        Sidecar::read_beside_live_runs(store, conductor::STREAM, clone_is_gone, &InRepo(root))
    };
    let memory = with_project_store(events_db, identity, &sel, Some(clone.clone()), read)?;
    Ok(memory.unwrap_or_default())
}

/// Whether the project's log at `events_db` under `identity` can be read (spec 307): it is opened as
/// every read of it opens it, and the head and the first event of the run stream are read and no more,
/// so a long log answers as soon as a short one, and a server is connected to at once
/// ([`connected_at_once`]), though what is wrong names it by the string the project gave. So a log
/// damaged past its first event, or in an index this does not read, can still be said to be readable.
/// An absent log can be, and no file is created ([`with_project_store`]).
fn dash_read_record(events_db: &str, identity: &str) -> Res {
    let given = store_selection(None, None)?;
    let StoreSelection::Server(conn) = &given else {
        return dash_read_first_event(events_db, identity, &given);
    };
    let at_once = connected_at_once(conn);
    let sel = StoreSelection::Server(at_once.clone());
    dash_read_first_event(events_db, identity, &sel).map_err(|e| {
        let told = e.to_string();
        told.replace(&redact_conn(&at_once), &redact_conn(conn))
            .into()
    })
}

/// The read [`dash_read_record`] makes, of the log `sel` names.
fn dash_read_first_event(events_db: &str, identity: &str, sel: &StoreSelection) -> Res {
    with_project_store(events_db, identity, sel, None, |store| {
        let mut read_one = false;
        let read = store.read_stream_batched(conductor::STREAM, 0, 1, &mut |_, _| {
            read_one = true;
            Err(rigger::eventstore::Error::Backend(
                "one event is enough".into(),
            ))
        });
        if read_one {
            Ok(())
        } else {
            read
        }
    })?;
    Ok(())
}

/// What is owed across this project's runs, for the console's list (spec 213): what `rigger owed`
/// prints of the obligations and the age bound, and how many questions it lists, from the same read
/// of the store at `loc` ([`read_owed`]).
fn dash_read_owed(loc: &StoreLocation) -> Result<dash::OwedView, Box<dyn std::error::Error>> {
    let read = read_owed(loc, &store_selection(None, None)?)?;
    Ok(dash::OwedView::of(
        read.obligations(),
        read.questions().len(),
        read.now,
        read.bound,
        read.bound_line,
    ))
}

/// The decisions and findings within two hops of the run's own and of the files they name (seeds
/// via [`dash::graph_seeds`]), those of earlier runs included, and which replaces which, from
/// `graph_db`, with what that read describes (spec 6.1): no code node, and no entity of those
/// files read but one a record names ([`ReadGraph::records_around`], which `held` is handed to).
/// Best-effort: an absent graph or any query error yields an
/// empty graph with the reason it read none, so the rest of the dash still serves. A run with no
/// seeds opens no store, so its read describes nothing.
fn dash_read_graph(
    graph_db: &str,
    identity: &str,
    events: &[Event],
    held: Option<&WholeMemo>,
) -> dash::GraphRead {
    let seeds = dash::graph_seeds(events);
    if seeds.is_empty() {
        return dash::GraphRead::default();
    }
    let (graph, label) = described(dash_open(graph_db, identity, |reader| {
        let head = (reader.head()).map_err(|e| format!("the graph cannot be opened: {e}"))?;
        (reader.records_around(&head, &seeds, held))
            .map_err(|e| format!("the graph cannot be read: {}", e.0))
    }));
    dash::GraphRead {
        graph,
        label: Some(label),
        ..dash::GraphRead::default()
    }
}

/// What `read` answers of the context graph (7.3) over the record graph at `graph_db`, compared
/// with the worktree of the checkout whose `.rigger/` holds it, with the label of that same open
/// (spec 6.1), taken once `read` has withheld what it withholds; the reason, when no graph was
/// built there or it cannot be opened or read, so the dash states it in place of a graph.
fn dash_read<T>(
    graph_db: &str,
    identity: &str,
    tests: Tests,
    read: impl FnOnce(&dyn ContextGraph) -> Result<T, contextgraph::Error>,
) -> Result<(T, Label), String> {
    dash_open(graph_db, identity, |reader| {
        let graph = reader
            .open_at(ViewFilter { tests }, community::DEFAULT_RESOLUTION)
            .map_err(|e| format!("the graph cannot be opened: {}", e.0))?;
        let answer =
            read(graph.as_ref()).map_err(|e| format!("the graph cannot be read: {}", e.0))?;
        Ok((answer, graph.stamp_label()))
    })
}

/// The parts `words` name in the graph at `graph_db`, as `rigger graph --lookup` names them: read
/// near the words, tests left out, and none from a graph that owes its rebuild
/// ([`contextgraph::answer_unowed`]); or why it names none.
fn dash_read_words(
    graph_db: &str,
    identity: &str,
    words: &[String],
) -> Result<rigger::lookup::Parts, String> {
    dash_open(graph_db, identity, |reader| {
        contextgraph::answer_unowed(reader.records, reader, ViewFilter::default(), |graph| {
            rigger::lookup::parts(words, graph.map_err(|e| e.0)?)
        })
    })
}

/// The part `id` of the graph at `graph_db` as its page shows it, or why it cannot be read. It is
/// read near the part with tests shown, the one read that gives a part's comment.
fn dash_read_part(graph_db: &str, identity: &str, id: &str) -> Result<Found, String> {
    let tests = Tests::Include;
    dash_open(graph_db, identity, |graph| {
        contextgraph::answered(graph, ViewFilter { tests }, |graph| part(graph, id))
            .map_err(|e| format!("the graph cannot be read: {}", e.0))
    })
}

/// Where each of `ids`, places a record names, stands in the code the graph at `graph_db` describes, or
/// why that cannot be told ([`standings`]). `root` is the project's folder; a place outside it is never
/// looked for on disk ([`rigger::spec_path::normalize_spec_path`]).
fn dash_read_places(
    graph_db: &str,
    identity: &str,
    root: &Path,
    ids: &[String],
) -> Result<Vec<Standing>, String> {
    let in_project = |place: &str| {
        rigger::spec_path::normalize_spec_path(root, place)
            .is_some_and(|place| root.join(place).exists())
    };
    let tests = Tests::Include;
    dash_open(graph_db, identity, |graph| {
        contextgraph::answered(graph, ViewFilter { tests }, |graph| {
            standings(graph, ids, in_project)
        })
        .map_err(|e| format!("the graph cannot be read: {}", e.0))
    })
}

/// What `read` answers of the reader of the record graph at `graph_db`, compared with the
/// worktree of the checkout whose `.rigger/` holds it ([`ReadGraph`]); the reason, when no graph
/// was built there or it cannot be opened or read, so the dash states it in place of a graph.
fn dash_open<T>(
    graph_db: &str,
    identity: &str,
    read: impl FnOnce(&ReadGraph) -> Result<T, String>,
) -> Result<T, String> {
    let path = Path::new(graph_db);
    if !path.exists() {
        return Err(format!("no graph has been built at {graph_db}"));
    }
    let records = Projector::open(graph_db, identity)
        .map_err(|e| format!("the graph at {graph_db} cannot be opened: {e}"))?;
    let checkout = path
        .parent()
        .and_then(Path::parent)
        .unwrap_or(Path::new(""));
    let site = Site::of(checkout);
    let read_graph = ReadGraph::new(&records, &site)
        .map_err(|e| format!("the worktree of {graph_db} cannot be read: {e}"))?;
    read(&read_graph)
}

/// What a dash graph read describes: the label of its open, or why it read no graph.
fn described<T: Default>(read: Result<(T, Label), String>) -> (T, dash::GraphLabel) {
    match read {
        Ok((answer, label)) => (answer, dash::GraphLabel::Read(label)),
        Err(reason) => (T::default(), dash::GraphLabel::Unread(reason)),
    }
}

/// Why a request naming `instance` reads no graph: no registered instance has that id.
fn unattached(instance: Option<&str>) -> dash::GraphLabel {
    let id = instance.unwrap_or_default();
    dash::GraphLabel::Unread(format!("no registered instance is named {id:?}"))
}

/// The WHOLE projection for the `/api/graph` provider (spec 45, criterion 2): the direct-projection
/// read the dedicated, lazy graph provider consults on a graph request. Unlike [`dash_read_graph`]
/// it does NOT go through `graph_seeds` - it reads the entire live projection ([`Projector::whole`]),
/// so the seeded neighborhood and whole-graph overview reach ANY node the projection holds. That
/// fixes the never-built-repo dead-end: on a graph populated by code ingest with no run
/// decisions/findings, `graph_seeds` is empty and the run-seeded read collapses to
/// `Graph::default()`, whereas this read still returns the code nodes and their edges. Best-effort
/// like the run-seeded read: an absent graph, an open error, or a
/// query error all degrade to an empty graph, never an error, so the rest of the dash still serves.
fn dash_read_whole_graph(
    graph_db: &str,
    identity: &str,
    tests: Tests,
    resolution: f64,
    held: Option<&WholeMemo>,
) -> dash::GraphRead {
    let ((graph, withheld, tests_hidden), label) =
        described(dash_open(graph_db, identity, |reader| {
            let open = reader
                .open_whole_at(ViewFilter { tests }, resolution, held)
                .map_err(|e| format!("the graph cannot be opened: {}", e.0))?;
            let read = open
                .into_whole()
                .map_err(|e| format!("the graph cannot be read: {}", e.0))?;
            Ok(((read.graph, read.withheld, read.tests_hidden), read.label))
        }));
    dash::GraphRead {
        graph,
        tests_hidden,
        withheld,
        label: Some(label),
    }
}

/// The DIRECTED-CALL walk for the `/api/graph?view=calls` provider (spec 52, criterion 4): the
/// store-side `ContextGraph::calls` traversal (the seed's execution path or call sites) read through
/// the SAME lazy direct-projection open as [`dash_read_whole_graph`], never the polled read. Opens
/// the projection per request and runs the walk `direction`/`depth`/`tier_floor` select. Best-effort
/// exactly like the whole-graph read: an absent graph, an open
/// error, or a walk error all degrade to an empty [`contextgraph::CallGraph`], never an error, so a
/// call request over a never-built or empty graph renders an empty view instead of failing.
fn dash_read_calls(
    graph_db: &str,
    identity: &str,
    seed: &[String],
    direction: contextgraph::Direction,
    depth: i64,
    tier_floor: &str,
    tests: Tests,
) -> dash::CallsRead {
    let (calls, label) = described(dash_read(graph_db, identity, tests, |g| {
        g.calls(seed, direction, depth, tier_floor)
    }));
    dash::CallsRead {
        calls,
        label: Some(label),
    }
}

/// The directed-call walk over an ATTACHED instance's graph store (spec 52 c4 + spec 50 c3): the
/// [`dash_read_calls`] analogue of [`dash_attach_graph`], opening the selected instance's `graph.db`
/// read-only. Best-effort - a since-gone or never-built instance graph degrades to an empty
/// [`contextgraph::CallGraph`], never an error.
fn dash_attach_calls(
    inst: &rigger::registry::Instance,
    seed: &[String],
    direction: contextgraph::Direction,
    depth: i64,
    tier_floor: &str,
    tests: Tests,
) -> dash::CallsRead {
    let graph_db = instance_rigger_dir(inst)
        .join("graph.db")
        .to_string_lossy()
        .into_owned();
    dash_read_calls(
        &graph_db,
        &inst.project,
        seed,
        direction,
        depth,
        tier_floor,
        tests,
    )
}

/// This run's progress from the SEPARATE progress store (spec 14), for the dash's live
/// per-agent view and the launch records `rigger watch` reads. Absent/empty is fine (the store
/// is created lazily by the first `rigger progress`), and only the current run's reports (its
/// own stream) are read.
pub(super) fn dash_read_progress(progress_db: &str, identity: &str, run_id: &str) -> Vec<Event> {
    if !Path::new(progress_db).exists() {
        return Vec::new();
    }
    let Ok(backend) = Store::open(progress_db) else {
        return Vec::new();
    };
    read_run_progress(&backend, identity, run_id)
}

/// The liveness-marker age (whole seconds since last touch) for each open request in
/// `events` (the current run's slice) and `progress`, that run's progress
/// ([`progress::open_requests`]), read HERE in Rust so the dash PRESENTS it (spec 14) -
/// a stat of each marker's modification time, done by rigger rather than a spawned agent. Each
/// marker is read under the root its request recorded, `scratch_root` only for one that recorded
/// none (spec 101); a spawn found under neither has no age.
fn dash_read_liveness(
    events: &[Event],
    progress: &[Event],
    scratch_root: &str,
    run_id: &str,
) -> std::collections::HashMap<String, u64> {
    let Ok(open) = progress::open_requests(events, progress) else {
        return std::collections::HashMap::new();
    };
    rigger::liveness::marker_ages(
        events,
        scratch_root,
        run_id,
        &open,
        std::time::SystemTime::now(),
        &[],
    )
    .into_iter()
    .collect()
}

/// Which registered instance a dash request ATTACHES to (spec 50, criterion 3), resolved from the
/// request's `?instance=<id>` selector against the machine-global registry.
enum DashAttach {
    /// No instance selected: serve the dash's OWN local project (backward compatible - today's
    /// single-project dash).
    Local,
    /// Serve this registered instance's stores, read-only.
    Instance(rigger::registry::Instance),
    /// An instance was requested but is unknown or has aged out of the registry: serve an EMPTY
    /// state - never the local default (a since-gone selection must not silently show the local
    /// run) and never an error (an empty store renders an empty state, spec 50).
    Empty,
}

/// Resolve which instance a dash request attaches to (spec 50, criterion 3). An absent/empty
/// selector keeps the dash on its own local project; a selector names a registry entry by its
/// stable id, resolved through a fresh [`rigger::registry::read_live_no_prune`] (which filters out
/// stale entries WITHOUT deleting them - see that function's doc for why an attach resolve must
/// never prune, spec 62 criterion 5 round 4) so a per-request open always lands on a
/// currently-live instance. An unresolvable selector (homeless environment, unknown id, or a
/// stale entry) degrades to [`DashAttach::Empty`].
fn dash_resolve_attach(instance: Option<&str>, dir: Option<&Path>) -> DashAttach {
    let Some(id) = instance.filter(|s| !s.is_empty()) else {
        return DashAttach::Local;
    };
    let Some(dir) = dir else {
        return DashAttach::Empty;
    };
    let live = rigger::registry::read_live_no_prune(
        dir,
        rigger::registry::now_ms(),
        rigger::registry::DEFAULT_IDLE_MS,
    );
    match live.into_iter().find(|i| i.id() == id) {
        Some(inst) => DashAttach::Instance(inst),
        None => DashAttach::Empty,
    }
}

/// A registered instance's `.rigger` directory, where its LOCAL knowledge-graph and progress
/// projections live regardless of whether its EVENT store is local sqlite or a shared server (the
/// KG is built locally per project - spec 50: "the knowledge-graph views open that instance's
/// local graph projection").
fn instance_rigger_dir(inst: &rigger::registry::Instance) -> PathBuf {
    Path::new(&inst.root).join(RIGGER_DIR)
}

/// `read` over an embedded sqlite event log at `path` as the clone `clone` names, READ-ONLY: an
/// ABSENT file degrades to nothing read (`Ok(Vec::new())`) rather than opening it, because
/// [`open_sqlite_store`] -> [`Store::open`] CREATES the file AND its schema, and a dash attach is a
/// read-only projection that MUST NEVER write a store under a foreign project (spec 50, the
/// read-only global constraint). This is the ONE read-only sqlite attach reader: the Local arm and
/// the Shared arm's Sqlite-degrade BOTH route through it, so the existence guard lives in exactly
/// one place and no attach path can open-create a phantom `events.db`.
fn dash_read_sqlite_stream_readonly(
    path: &str,
    project: &str,
    clone: Stamp,
    read: impl FnOnce(&dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error>,
) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
    let sqlite = StoreSelection::Sqlite;
    Ok(with_project_store(path, project, &sqlite, Some(clone), read)?.unwrap_or_default())
}

/// `read` over a registered instance's event store, as the clone at its root (spec 215), read-only
/// (spec 50, criterion 3). A Local instance is opened directly as sqlite at its registered log path; a
/// Shared instance resolves its connection through the store-resolution authority at the instance's
/// OWN `.rigger` (the same config that lets a worker report to that shared store lets the dash read
/// it), read under the instance's namespace identity. An absent store holds nothing.
fn dash_attach_read(
    inst: &rigger::registry::Instance,
    read: impl Fn(&dyn EventStore) -> Result<Vec<Event>, rigger::eventstore::Error>,
) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
    let clone = clone_stamp(&StoreLocation::at(instance_rigger_dir(inst)));
    let all = match &inst.store {
        rigger::registry::StoreIdentity::Local { path } => {
            dash_read_sqlite_stream_readonly(path, &inst.project, clone, &read)?
        }
        rigger::registry::StoreIdentity::Shared { .. } => {
            let rigger_dir = instance_rigger_dir(inst);
            // Resolve through the ATTACHED instance's OWN `.rigger` with NO ambient environment
            // (`None`, never `env_conn()`): the dash process's own `KURRENTDB_CONN` addresses a
            // DIFFERENT project's store, so letting it win (§48 rung 2) would attach the wrong
            // store. The instance's own secret file / committed choice (rungs 3-4) is the
            // authority for reading THAT instance (adv-u50c3-uphold-sdet-env-precedence).
            let sel = store_selection_at(None, None, None, &rigger_dir)?;
            let events_db_path = StoreLocation::at(rigger_dir.clone())
                .on_its_record(&rigger_dir, &sel)?
                .record();
            match sel {
                // The instance registered as Shared but its own config no longer resolves a
                // server (its secret file / config is gone): a Sqlite DEGRADE. Guard existence
                // EXACTLY like the Local arm - a read-only attach must NEVER open-create the
                // store, so an absent `events.db` renders an empty run, never a phantom store
                // file written under a foreign project (adv-u50c3-shared-attach-creates-phantom-store).
                StoreSelection::Sqlite => {
                    dash_read_sqlite_stream_readonly(&events_db_path, &inst.project, clone, &read)?
                }
                StoreSelection::Server(_) => {
                    let backend = resolve_store(&sel, &events_db_path)?;
                    let store =
                        Namespaced::new(backend.as_ref(), &inst.project).stamped(Some(clone));
                    read(&store)?
                }
            }
        }
    };
    Ok(all)
}

/// Read a registered instance's run ([`runscope::read::read_run_with_questions`]), that of the clone at
/// its root whichever other clone's is newer ([`dash_attach_read`]). Best-effort: an absent,
/// unreachable, or unreadable store degrades to an empty run - "an empty store renders an empty state,
/// never an error" - because the selected instance is discovery metadata, not a source of truth.
fn dash_attach_run(inst: &rigger::registry::Instance) -> Vec<Event> {
    let run =
        |store: &dyn EventStore| runscope::read::read_run_with_questions(store, conductor::STREAM);
    dash_attach_read(inst, run).unwrap_or_default()
}

/// The cheap per-request inputs for an ATTACHED instance (spec 50, criterion 3): its run events,
/// this-run progress and what the log of questions says of its run, from that instance's stores, read
/// read-only, and its registered root, which its run branch is read at. Progress is ALWAYS the
/// instance's LOCAL projection under its `.rigger`; only the event store may be remote. Liveness
/// ages are the LOCAL run's scratch, which a possibly-remote instance has none of reachable here,
/// so its per-agent ages are simply absent.
fn dash_attach_inputs(inst: &rigger::registry::Instance) -> dash::DashInputs {
    let read = dash_attach_run(inst);
    let (events, run_id) = runscope::read::current_of(&read);
    let progress_db = instance_rigger_dir(inst)
        .join("progress.db")
        .to_string_lossy()
        .into_owned();
    let progress = dash_read_progress(&progress_db, &inst.project, &run_id);
    let questions = dash_questions(read, inst.root.clone());
    (
        events,
        progress,
        std::collections::HashMap::new(),
        questions,
        Some(inst.root.clone()),
    )
}

/// The WHOLE knowledge-graph projection for an ATTACHED instance (spec 50, criterion 3), the
/// `/api/graph` view's lazy read: that instance's LOCAL `graph.db` under its `.rigger`, read
/// directly ([`dash_read_whole_graph`]) so it reaches any node the projection holds even when the
/// run seeded none. Best-effort/empty-degrade like the local read.
fn dash_attach_graph(
    inst: &rigger::registry::Instance,
    tests: Tests,
    resolution: f64,
) -> dash::GraphRead {
    let graph_db = instance_rigger_dir(inst)
        .join("graph.db")
        .to_string_lossy()
        .into_owned();
    dash_read_whole_graph(&graph_db, &inst.project, tests, resolution, None)
}

/// `rigger mcp` (spec 92, criterion 4: IN EVERY SESSION'S HAND): the operator's own
/// MCP surface, the one `rigger setup` registers into `.mcp.json` for the
/// interactive session. This command has no run to drive and, as it starts, touches NOTHING on
/// disk beyond opening the existing event store, side-car, grounder, and context graph: it
/// answers `rigger_peers`, `rigger_ground`, and `rigger_graph` over stdio, the same three
/// read-only lookups a loop agent has - given to an interactive session as tools instead of a
/// shell - and `rigger_say`, `rigger_listen` and `rigger_messages` (spec 223), which record what
/// `rigger say` and `rigger listen` do.
///
/// Served through the SAME [`mcpserver::Server`] a spawn-bound `rigger mcp --spawn <id>`
/// uses, wired with [`Server::with_grounder`](mcpserver::Server::with_grounder) and
/// [`Server::with_graph`](mcpserver::Server::with_graph) - ONE read loop, JSON-RPC dispatch,
/// and ok/err envelope answering both tool surfaces, rather than a second small stdio loop
/// reaching for the concrete grounder/`Projector` across the crate boundary.
///
/// Grounder resolution is NEVER propagated with `?`: a misconfigured/unavailable grounder
/// (an unknown or retired `defaults.grounder`, spec 57's own loud-refusal contract) must not take
/// the WHOLE server down - `rigger_peers`/`rigger_graph` have nothing to do with grounding and must
/// keep answering.
/// A resolution failure is instead recorded via `with_grounder`'s `Err` arm, so only
/// `rigger_ground` itself reports it, lazily, exactly as the pre-fix operator surface did.
/// Parse `rigger mcp`'s one optional flag: `--spawn <id>` (spec 104, criterion 3) binds the
/// server to one spawn - see [`mcpserver::Server::with_spawn`]'s doc comment for what that
/// switches this instance to serve. No positional arguments; an unknown flag, a second
/// argument, or a valueless `--spawn` is a clear error rather than silently ignored (the
/// pre-spec-104 `cmd_mcp` accepted and discarded every argument).
fn parse_mcp_spawn_flag(args: &[String]) -> Result<Option<String>, Box<dyn std::error::Error>> {
    match args {
        [] => Ok(None),
        [flag, id] if flag == "--spawn" => {
            if id.is_empty() {
                return Err("mcp: --spawn expects a non-empty spawn id".into());
            }
            Ok(Some(id.clone()))
        }
        [flag] if flag == "--spawn" => {
            Err("mcp: --spawn expects a spawn id: rigger mcp --spawn <id>".into())
        }
        _ => Err(format!("mcp: unexpected arguments {args:?}: rigger mcp [--spawn <id>]").into()),
    }
}

/// `rigger mcp [--spawn <id>]`: serve MCP over stdio. With no `--spawn`, the operator's
/// surface `rigger setup` registers into `.mcp.json`: the read-only lookups
/// (`rigger_peers`/`rigger_ground`/`rigger_graph`) and what orchestrators talk by
/// (`rigger_say`/`rigger_listen`/`rigger_messages`, [`talk::ThisSession`]). With `--spawn <id>` (spec 104, THE SPAWN MCP SERVER,
/// criterion 3), the launched agent's own spawn-bound surface instead - every write it
/// serves (`rigger_emit`, `rigger_progress`, `rigger_say`, and what `rigger_messages` records it gave)
/// attributed to `id` BY CONSTRUCTION, over the
/// SAME progress-store + scratch-root resolution `cmd_progress` already uses, never a second
/// parallel one.
///
/// The operator's surface also wakes an idle session (spec 226): where the session's host takes a push
/// ([`ClaudePush`]), a [`Bell`] on a thread of its own pushes a [`notice`] of each message for the clone
/// that the session was not given, those that wait as the session is ready first. A server bound to a spawn, and one inside a
/// run, push nothing.
pub(crate) fn cmd_mcp(args: &[String]) -> Res {
    let spawn = parse_mcp_spawn_flag(args)?;
    over_the_run_store(|loc, selection, store| {
        let grounder = configured_grounder(SiteOpens::held);
        // The resolved store's own graph, so a server started in a linked worktree serves and folds
        // into the owning repository's graph, never one opened in the worktree. Opened as it
        // stands: an emit this server serves appends whether or not the graph owes its rebuild (the
        // fold refuses while it does), and the graph and grounding tools, which depend on the fold,
        // refuse naming `rigger setup` until it is paid (spec 101).
        let identity = loc.identity()?;
        let graph = open_graph_for_write(loc, &identity, selection)?;
        // `rigger_graph` reads the graph composed for the caller's own tree.
        let site = Site::here();
        let context = ReadGraph::held(&graph, &site)?;

        // Only opened/resolved when `--spawn` is given - a plain `rigger mcp` (the operator's
        // surface) must not conjure `.rigger/progress.db` or a scratch root it never uses.
        let prog_backend: Option<Store> = spawn
            .is_some()
            .then(|| Store::open(&loc.file("progress.db")))
            .transpose()?;
        let stamp = handed_stamp();
        let run = stamp.as_ref().and_then(Stamp::run).map(String::from);
        let prog_store = prog_backend
            .as_ref()
            .map(|b| Namespaced::new(b, &identity).stamped(stamp));
        let scratch_root = if spawn.is_some() {
            let repo = loc.repo_root();
            if repo.is_empty() {
                return Err("mcp: could not resolve the project root".into());
            }
            let (workdir, _max_retries) = scratch_defaults(loc);
            rigger::worktree::scratch_root_path_from_env(&repo, &workdir)
        } else {
            String::new()
        };

        let tree = site.tree()?;
        let lookup = rigger::lookup::TreeLookup::new(tree.clone(), tree_source(&site, &tree)?);
        let talk = talk::ThisSession {
            spawn: spawn.clone(),
        };
        let (repo, here) = (loc.repo_root(), tree.to_string_lossy().into_owned());
        let line = rigger::worktree::InTree {
            repo: &repo,
            tree: &here,
        };
        let mut server = mcpserver::Server::new(store, conductor::STREAM)
            .with_gone(clone_is_gone)
            .with_main_line(&line, tree)
            .with_graph(&graph)
            .with_context(&context)
            .with_lookup(&lookup)
            .with_talk(&talk);
        server = server.with_grounder(match &grounder {
            Ok(g) => Ok(g.as_ref()),
            Err(e) => Err(e.to_string()),
        });
        if let Some(ps) = &prog_store {
            server = server.with_progress(ps, &scratch_root);
        }
        let begin = || {
            let push = |message: &_| ClaudePush.pushed(&notice(message)).to_string();
            let session = rigger::claude_typed::TypedInSession::of_a_server;
            std::thread::spawn(move || Bell::of(session).ring("mcp", Bell::look_ungiven, push));
        };
        match spawn {
            Some(id) => server = server.with_spawn(id).with_run(run.as_deref()),
            None if relaunch::inside_a_run() => {}
            None => server = server.with_push(&ClaudePush, &begin),
        }
        // Not locked here, or a push would wait for the server's end.
        server.run(std::io::stdin().lock(), std::io::stdout())?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::kept_over_stand_ins;
    use super::*;
    use crate::test_support::{
        a_shared_log, asking_about, ev, ev_value, insert_aged_rows, of_run, run_started,
        CountedRead, PreLedgerStore, ReadCountingStore,
    };
    use rigger::eventstore::ExpectedRevision;
    use rigger::retention::TYPE_GENERATION_INGESTED;

    /// A RECORD NO RESET MOVES ANY OF IS NEVER ASKED whether one did: opening a latest run, and a look of the
    /// Conference room, each read past the run's start for that in the embedded log alone, and on a server make no
    /// read for it.
    #[test]
    fn whether_a_reset_moved_records_is_asked_of_the_embedded_log_alone() {
        let server = StoreSelection::Server("kurrentdb://a:2113".to_string());
        // (the record, how many reads of a page an opened run makes, and a look of the room)
        for (sel, opened, looked) in [(StoreSelection::Sqlite, 2, 1), (server, 1, 0)] {
            let log = Store::open(":memory:").unwrap();
            let events = [
                run_started("r-1", &[]),
                ev_value("SpawnRequested", serde_json::json!({"id": "u/lens:a#0"})),
            ];
            let events = events.map(|event| event.with_meta(runscope::META_RUN_ID, "r-1"));
            log.append(conductor::STREAM, ExpectedRevision::Any, &events)
                .unwrap();
            let pages = |store: &ReadCountingStore| {
                let is_page = |read: &&CountedRead| matches!(read, CountedRead::AllPage { .. });
                store.reads().iter().filter(is_page).count()
            };
            let store = ReadCountingStore::new(&log);
            let (live, _, is_whole) = run_in_the_log(&store, &sel, "r-1").unwrap().unwrap();
            assert_eq!((live.len(), is_whole), (2, true), "{sel:?}");
            assert_eq!(pages(&store), opened, "{sel:?}: an opened run");
            let store = ReadCountingStore::new(&log);
            let mut runs = HeldMeetings::none_of(&sel).runs;
            runs.read(&store, &[], clone_is_gone).unwrap();
            assert_eq!(pages(&store), looked, "{sel:?}: a look of the room");
        }
    }

    /// Spec 45, criterion 2 (DIRECT-PROJECTION REACH): the `/api/graph` provider reads the WHOLE
    /// projection directly, not the records around `graph_seeds(events)`. So on an
    /// indexed-but-never-built repo - a graph populated by code ingest with NO run
    /// decisions/findings, hence an EMPTY `graph_seeds` - a seed naming a real node still returns
    /// its neighborhood and the whole-graph overview still returns its clusters, instead of the
    /// `Graph::default()` dead-end the run-seeded read produced.
    #[test]
    fn dash_graph_provider_reaches_the_whole_projection_when_run_seeds_are_empty() {
        use std::collections::HashMap;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::test_support::git_ok_with_identity(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join(".rigger")).unwrap();
        let graph_path = root.join(".rigger").join("graph.db");
        let graph_path = graph_path.to_str().unwrap();
        let identity = "reachtest";

        // A tree holding CODE INGEST alone: the code store's view of the committed `src/combat.rs`,
        // one definition and one reference, beside a record half with no record. No decision, no
        // finding - so nothing a run would seed a subgraph from.
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src").join("combat.rs"),
            "pub fn apply_damage() { clamp(); }\n",
        )
        .unwrap();
        crate::test_support::commit_tree(root);
        Projector::open(graph_path, identity).unwrap();

        // Precondition = the never-built dead-end. The run log carries no content events, so
        // `graph_seeds` is EMPTY and the OLD run-seeded read collapses to `Graph::default()`.
        let no_run_events: Vec<Event> = Vec::new();
        assert!(
            dash::graph_seeds(&no_run_events).is_empty(),
            "the never-built repo has no run seeds"
        );
        let run_seeded = dash_read_graph(graph_path, identity, &no_run_events, None).graph;
        assert!(
            run_seeded.nodes.is_empty(),
            "the run-seeded read is the empty dead-end this criterion removes, got {run_seeded:?}"
        );

        // The fix: the graph provider reads the whole projection directly, so a real code node is
        // reachable with no run seeds at all.
        let whole = dash_read_whole_graph(
            graph_path,
            identity,
            Tests::Exclude,
            community::DEFAULT_RESOLUTION,
            None,
        )
        .graph;
        assert!(
            whole
                .nodes
                .iter()
                .any(|n| n.id == "src/combat.rs::apply_damage"),
            "the whole-projection read reaches a code node with no run seeds, got {whole:?}"
        );

        // Seeded-neighborhood reach: `/api/graph?seed=<real node>` over the whole graph returns the
        // node's neighborhood - not the empty default.
        let seed = "src/combat.rs::apply_damage";
        let resp = dash::route(
            "GET",
            &format!("/api/graph?seed={seed}"),
            &no_run_events,
            &whole,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).unwrap();
        let nb: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            nb["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["id"] == seed),
            "the seeded neighborhood over the whole projection contains the seed node, got {body}"
        );

        // Whole-graph overview reach: `/api/graph` (no seed) returns clusters over the whole graph,
        // never an empty default.
        let resp2 = dash::route(
            "GET",
            "/api/graph",
            &no_run_events,
            &whole,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "main",
            &[],
        );
        assert_eq!(resp2.status, 200);
        let body2 = String::from_utf8(resp2.body).unwrap();
        let ov: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert!(
            !ov["clusters"].as_array().unwrap().is_empty() && ov["total"].as_u64().unwrap() > 0,
            "the whole-graph overview returns clusters, not an empty default, got {body2}"
        );
    }

    /// The run-seeded read the polled snapshot draws its decisions from states what it read: the
    /// label of its open over a built graph, the reason over a graph never built or a worktree git
    /// refuses to read, and nothing when the run seeds no read.
    #[test]
    fn the_run_seeded_read_states_what_it_describes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::test_support::git_ok_with_identity(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join(".rigger")).unwrap();
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        crate::test_support::commit_tree(root);
        let graph_path = root.join(".rigger").join("graph.db");
        let graph_db = graph_path.to_str().unwrap();
        let identity = "labeltest";
        let decided = vec![Event::new(
            contextgraph::TYPE_DECISION_MADE,
            br#"{"id":"d-1","summary":"s","governs":["a.txt"]}"#.to_vec(),
        )];

        let read = dash_read_graph(graph_db, identity, &decided, None);
        assert_eq!(
            read.label,
            Some(dash::GraphLabel::Unread(format!(
                "no graph has been built at {graph_db}"
            ))),
            "a graph never built is stated, never an empty graph alone"
        );

        Projector::open(graph_db, identity).unwrap();
        let read = dash_read_graph(graph_db, identity, &decided, None);
        match read.label {
            Some(dash::GraphLabel::Read(label)) => assert_eq!(
                label.worktree,
                root.to_str().unwrap(),
                "the label names the checkout that holds the graph"
            ),
            other => panic!("a built graph's read states its label, got {other:?}"),
        }

        let read = dash_read_graph(graph_db, identity, &[], None);
        assert_eq!(read.label, None, "a run with no seeds opens no store");

        // A checkout whose git administrative directory is gone: git refuses inside it.
        std::fs::rename(root.join(".git"), root.join(".git-moved")).unwrap();
        let gone = root.join(".git-gone");
        std::fs::write(root.join(".git"), format!("gitdir: {}\n", gone.display())).unwrap();
        let read = dash_read_graph(graph_db, identity, &decided, None);
        let want = format!("the worktree of {graph_db} cannot be read: ");
        match read.label {
            Some(dash::GraphLabel::Unread(reason)) => assert!(
                reason.starts_with(&want),
                "a worktree git refuses is stated as unread, got {reason:?}"
            ),
            other => panic!("a worktree git refuses reads no graph, got {other:?}"),
        }
    }

    /// The state request answers the records of earlier runs about the files its run names and the
    /// code in and around them, and no code: GIVEN a run whose decision governs `src/a.rs`, and
    /// earlier runs' records about an entity of it, an entity its code calls, a name it does not
    /// hold and a file it never touches, WHEN the state is read over the worktree as committed and
    /// with a file edited, holding the code half it resolves and not, THEN the first two are
    /// answered and the others are not.
    #[test]
    fn the_state_read_answers_earlier_runs_records_through_the_code_it_leaves_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::test_support::git_ok_with_identity(root, &["init", "-q"]);
        for made in [".rigger", "src"] {
            std::fs::create_dir_all(root.join(made)).unwrap();
        }
        let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();
        write("src/a.rs", "pub fn run() { Tool::make(); }\n");
        write(
            "src/b.rs",
            "pub struct Tool;\nimpl Tool {\n    pub fn make() {}\n}\n",
        );
        write("src/c.rs", "pub fn apart() {}\n");
        crate::test_support::commit_tree(root);
        let graph_path = root.join(".rigger").join("graph.db");
        let (graph_db, identity) = (graph_path.to_str().unwrap(), "statetest");
        let decision = |position: u64, id: &str, governs: &str, supersedes: &str| {
            let data = serde_json::json!({
                "id": id, "summary": id, "governs": [governs], "supersedes": supersedes,
            });
            let mut e = Event::new(
                contextgraph::TYPE_DECISION_MADE,
                serde_json::to_vec(&data).unwrap(),
            );
            e.position = position;
            e
        };
        let earlier = [
            decision(1, "d-member", "src/a.rs::run", ""),
            decision(2, "d-called", "src/b.rs::Tool::make", ""),
            decision(3, "d-no-such-entity", "src/a.rs::gone", ""),
            decision(4, "d-apart", "src/c.rs", ""),
            decision(5, "d-replaced", "src/a.rs", ""),
        ];
        let run = [decision(6, "d-now", "src/a.rs", "d-replaced")];
        let records = Projector::open(graph_db, identity).unwrap();
        crate::test_support::folds_each(&records, &earlier);
        crate::test_support::folds_each(&records, &run);
        let drawn = |graph: &contextgraph::Graph| {
            let ages = std::collections::HashMap::new();
            let state = dash::route(
                "GET",
                "/api/state",
                &run,
                graph,
                &[],
                &ages,
                3,
                "rigger-run",
                "main",
                &[],
            );
            let state: serde_json::Value = serde_json::from_slice(&state.body).unwrap();
            assert_eq!(
                state["graph"]["decisions"].as_array().map(Vec::len),
                Some(4)
            );
            state["graph"].clone()
        };
        let held = WholeMemo::new(WholeMemo::BOUND);
        for (tree, edit) in [
            ("as committed", ""),
            ("with a file edited", "pub fn more() {}\n"),
        ] {
            write("src/c.rs", &format!("pub fn apart() {{}}\n{edit}"));
            for held in [None, Some(&held)] {
                let graph = dash_read_graph(graph_db, identity, &run, held).graph;
                let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
                let want = ["d-called", "d-member", "d-now", "d-replaced"];
                assert_eq!(ids, want, "{tree}, held {}", held.is_some());
                let replaces: Vec<(&str, &str)> = (graph.edges.iter())
                    .map(|e| (e.from.as_str(), e.to.as_str()))
                    .collect();
                assert_eq!(replaces, [("d-now", "d-replaced")], "{tree}");
                // The page draws from it what it draws from the whole walk.
                let walk = dash_read(graph_db, identity, Tests::default(), |g| {
                    g.subgraph(&dash::graph_seeds(&run), 2)
                });
                assert_eq!(drawn(&graph), drawn(&walk.unwrap().0), "{tree}");
            }
        }
    }

    /// Spec 45 GLOBAL CONSTRAINT (read-only provider, L33-34 / L72-73): the direct-projection
    /// provider is READ-ONLY, and "the dash still starts before the store exists; an absent graph
    /// degrades to an empty result, never an error". `dash_read_whole_graph` over an ABSENT graph db
    /// (the never-built repo that has no `.rigger/graph.db`) must return an EMPTY graph
    /// and MUST NOT materialize the db.
    ///
    /// This pins the load-bearing `if !Path::new(graph_db).exists()` guard: `Projector::open` opens
    /// with the default `OPEN_READWRITE | OPEN_CREATE` and runs `execute_batch(SCHEMA)`, so WITHOUT
    /// the guard a read would spuriously CREATE the file+schema on a repo that never built one - a
    /// real, user-facing WRITE that breaks the read-only contract. The file-not-created assertion is
    /// the guard's teeth: delete the guard and this test reddens.
    #[test]
    fn dash_read_whole_graph_on_an_absent_db_is_empty_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // A path that does NOT exist: the never-built repo has no graph projection at all.
        let graph_path = dir.path().join("graph.db");
        let graph_db = graph_path.to_str().unwrap();
        let identity = "reachtest";
        assert!(
            !Path::new(graph_db).exists(),
            "precondition: the never-built repo has no graph db yet"
        );

        // (a) The read degrades to an EMPTY graph, never an error.
        let whole = dash_read_whole_graph(
            graph_db,
            identity,
            Tests::Exclude,
            community::DEFAULT_RESOLUTION,
            None,
        )
        .graph;
        assert!(
            whole.nodes.is_empty() && whole.edges.is_empty(),
            "an absent projection reads as an empty graph, got {whole:?}"
        );

        // (b) The read is READ-ONLY: it must NOT have materialized the db. Removing the
        // `if !Path::new(graph_db).exists()` guard makes `Projector::open` CREATE + SCHEMA-write the
        // file here, reddening this assertion - these are the guard's teeth.
        assert!(
            !Path::new(graph_db).exists(),
            "a read over an absent projection must NOT create {graph_db} (read-only provider)"
        );

        // The composed provider closure the dash consults on /api/graph (main.rs, the
        // `move || dash_read_whole_graph(..)` provider) honors the same read-only contract over the
        // absent path.
        let provider = || -> contextgraph::Graph {
            dash_read_whole_graph(
                graph_db,
                identity,
                Tests::Exclude,
                community::DEFAULT_RESOLUTION,
                None,
            )
            .graph
        };
        let via_provider = provider();
        assert!(
            via_provider.nodes.is_empty() && via_provider.edges.is_empty(),
            "the composed provider over an absent projection is empty, got {via_provider:?}"
        );
        assert!(
            !Path::new(graph_db).exists(),
            "the composed provider must NOT create the db either (read-only provider)"
        );
    }

    /// The stamp of the clone at `/work/<name>` on this suite's one machine, which has started a run or none.
    fn clone_named(name: &str) -> Stamp {
        Stamp::of_clone(&format!("/work/{name}"), "host", None)
    }

    /// `event` as the clone `/work/<name>` records it, `name` the first letter of the run `run`.
    fn of(run: &str, event: Event) -> Event {
        of_run(event, run, &format!("/work/{}", &run[..1]))
    }

    /// [`a_shared_log`] of the clones `a` and `b`, as [`clone_named`] names them.
    fn of_a_and_b(grouped: bool) -> Vec<Event> {
        a_shared_log(["/work/a", "/work/b"], "host", grouped)
    }

    /// Record `events` on the run stream of the project `p` in the log at `db`, one of perception as a store
    /// took it before it refused them.
    fn record(db: &Path, events: &[Event]) {
        let backend = Store::open(db.to_str().unwrap()).unwrap();
        let inner = PreLedgerStore {
            db,
            inner: &backend,
        };
        Namespaced::new(&inner, "p")
            .append(conductor::STREAM, ExpectedRevision::Any, events)
            .unwrap();
    }

    /// What a dash started now reads of the run of `clone` from `backend`.
    fn a_first_read(backend: &dyn EventStore, clone: &Stamp) -> Vec<Event> {
        let store = Namespaced::new(backend, "p").stamped(Some(clone.clone()));
        runscope::read::read_run_with_questions(&store, conductor::STREAM).unwrap()
    }

    /// AT EVERY RECORD WHAT IS HELD IS WHAT A FIRST READ GIVES: given [`of_a_and_b`]'s log as it grows a record
    /// at a time, and for each of its two clones, and one that starts no run, a dash first asked at each of
    /// its lengths, when each is asked again at every later one, a request failing at each call it makes
    /// before one succeeds, then each answers what a dash started then reads.
    #[test]
    fn at_every_record_what_is_held_is_what_a_first_read_gives() {
        for grouped in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("events.db");
            let backend = Store::open(db.to_str().unwrap()).unwrap();
            let events = of_a_and_b(grouped);
            let mut dashes: Vec<(usize, Stamp, HeldRun)> = Vec::new();
            for length in 0..=events.len() {
                record(&db, &events[length.saturating_sub(1)..length]);
                let begun = ["a", "b", "c"].map(clone_named);
                dashes.extend(begun.map(|clone| (length, clone, HeldRun::default())));
                for (first_asked, clone, held) in &mut dashes {
                    let store = Namespaced::new(&backend, "p").stamped(Some(clone.clone()));
                    let answered = (0..20).find_map(|calls| {
                        let failing = ReadCountingStore::new(&store).capped(calls);
                        let answer = held.read(&failing, conductor::STREAM);
                        answer.ok().map(<[Event]>::to_vec)
                    });
                    assert_eq!(
                        answered,
                        Some(a_first_read(&backend, clone)),
                        "{clone:?}, first asked at {first_asked} of {length}, grouped: {grouped}"
                    );
                }
            }
        }
    }

    /// PUT BACK TO AN EARLIER COPY OF ITSELF, whichever, the log is answered as a dash started then reads it,
    /// and so is it once it grows again by other records; while it is gone it holds nothing, and no file is
    /// made.
    #[test]
    fn a_log_put_back_to_an_earlier_copy_is_answered_as_it_stands() {
        let (log, dir) = (of_a_and_b(true), tempfile::tempdir().unwrap());
        let at = |name: &str| dir.path().join(name);
        let (db, whole) = (at("events.db"), at("whole"));
        let path = db.to_str().unwrap();
        for length in 0..=log.len() {
            record(&whole, &log[length.saturating_sub(1)..length]);
            std::fs::copy(&whole, at(&length.to_string())).unwrap();
        }
        for length in 0..=log.len() {
            for clone in ["a", "b", "c"].map(clone_named) {
                let mut held = HeldRead::default();
                let mut ask = || {
                    held.read(&StoreSelection::Sqlite, path, "p", &clone)
                        .unwrap()
                };
                let now = || a_first_read(&Store::open(path).unwrap(), &clone);
                std::fs::copy(&whole, &db).unwrap();
                assert_eq!(ask(), now(), "{clone:?}");
                std::fs::remove_file(&db).unwrap();
                assert_eq!(ask(), [], "{clone:?}, no log");
                assert!(!db.exists(), "the read makes no log");
                std::fs::copy(at(&length.to_string()), &db).unwrap();
                assert_eq!(ask(), now(), "{clone:?}, put back to {length}");
                record(&db, &of_a_and_b(false)[2..5]);
                assert_eq!(ask(), now(), "{clone:?}, grown again from {length}");
            }
        }
    }

    /// A REQUEST HANDS BACK THE LAST RECORD READ AND WHAT FOLLOWS IT, and no other read is made for it,
    /// however many records of the run and decisions of other runs stand before them: none of another run's,
    /// which a page does not keep, is handed back twice, nor one of perception.
    #[test]
    fn a_request_after_the_first_hands_back_only_what_is_new() {
        for before in [3, 300] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("events.db");
            let backend = Store::open(db.to_str().unwrap()).unwrap();
            let theirs = || of("b-1", ev("DecisionMade", r#"{"id":"d-b"}"#));
            let note = || of("a-1", ev("RunNote", "{}"));
            let perceived = || ev(TYPE_GENERATION_INGESTED, "{}");
            let mut log = vec![theirs(); before];
            log.push(of("a-1", run_started("a-1", &[])));
            log.extend(vec![note(); before]);
            let mut last_read = log.len() - 1;
            log.extend([perceived(), perceived()]);
            for event in &mut log {
                event.id = backend.new_id();
            }
            record(&db, &log);

            let store = Namespaced::new(&backend, "p").stamped(Some(clone_named("a")));
            let counting = ReadCountingStore::new(&store);
            let mut held = HeldRun::default();
            held.read(&counting, conductor::STREAM).unwrap();
            // (what lands, how many records the next request hands back in each batch)
            let requests = [
                (vec![], vec![3]),
                (vec![], vec![1]),
                (vec![], vec![1]),
                (vec![note(), note(), note()], vec![4]),
                (vec![], vec![1]),
                (vec![theirs()], vec![2]),
                (vec![], vec![1]),
                (vec![perceived(), note(), perceived()], vec![4]),
                (vec![], vec![1]),
                ((0..600).map(|_| note()).collect(), vec![500, 101]),
                (vec![], vec![1]),
            ];
            for (request, (lands, batches)) in requests.into_iter().enumerate() {
                record(&db, &lands);
                let asked = counting.reads().len();
                held.read(&counting, conductor::STREAM).unwrap();
                let read = CountedRead::StreamBatched {
                    stream: conductor::STREAM.to_string(),
                    from: last_read as i64,
                    batches: batches.clone(),
                };
                assert_eq!(
                    counting.reads()[asked..],
                    [read],
                    "request {request}, {before} before"
                );
                last_read += batches.iter().sum::<usize>() - 1;
            }
            let answer = held.read(&counting, conductor::STREAM).unwrap();
            assert_eq!(answer, a_first_read(&backend, &clone_named("a")));
        }
    }

    /// WHAT LANDS WHILE A FIRST READ IS MADE IS IN THE NEXT ANSWER: given a clone with no run, when a
    /// question and then a start, another clone's or its own first, land behind each call of its first read,
    /// then the next answer is what a first read gives then, the question in it, whether or not the first
    /// answer had it; and where the log is put back to the copy from before they landed, neither is.
    #[test]
    fn what_lands_between_the_calls_of_a_first_read_is_in_the_next_answer() {
        let (reader, dir) = (clone_named("c"), tempfile::tempdir().unwrap());
        let [db, copy] = ["events.db", "copy"].map(|name| dir.path().join(name));
        let of_b = [run_started("b-1", &[]), ev("RunNote", "{}")].map(|event| of("b-1", event));
        record(&copy, &of_b);
        for (starts, is_put_back) in [("b-2", false), ("c-1", false), ("b-2", true), ("c-1", true)]
        {
            let missed = (0..5).filter(|call| {
                std::fs::copy(&copy, &db).unwrap();
                let open = || Store::open(db.to_str().unwrap()).unwrap();
                let asked = ev_value("DecisionMade", asking_about("q-b", "specs/x.md"));
                let mut asked = of_run(asked, "", "/work/b");
                asked.id = "asked".to_string();
                let has_it = |answer: &[Event]| answer.iter().any(|event| event.id == "asked");
                let mut held = HeldRun::default();
                let mut ask = |backend: &dyn EventStore| {
                    let store = Namespaced::new(backend, "p").stamped(Some(reader.clone()));
                    held.read(&store, conductor::STREAM).unwrap().to_vec()
                };

                let first = {
                    let backend = open();
                    let lands = vec![asked, of(starts, run_started(starts, &[]))];
                    let stream = Namespaced::scoped_name("p", conductor::STREAM);
                    let busy = ReadCountingStore::new(&backend).interleaving(*call, &stream, lands);
                    has_it(&ask(&busy))
                };
                if is_put_back {
                    std::fs::copy(&copy, &db).unwrap();
                }
                let case = format!("{starts}, behind call {call}, put back: {is_put_back}");
                let next = ask(&open());
                assert_eq!(next, a_first_read(&open(), &reader), "{case}");
                assert_eq!(has_it(&next), !is_put_back, "{case}");
                !first
            });
            assert_eq!(missed.collect::<Vec<_>>(), [2, 3, 4], "{starts}");
        }
    }

    /// A RECORD A READ BY REVISION DOES NOT REACH is answered all the same: one a stale writer recorded last,
    /// at a revision below the last one read.
    #[test]
    fn a_record_standing_last_at_a_lower_revision_is_answered() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let backend = Store::open(db.to_str().unwrap()).unwrap();
        let row = |revision| [(revision, "RunNote", "{}".to_string(), 0)];
        let stream = Namespaced::scoped_name("p", conductor::STREAM);
        let store = Namespaced::new(&backend, "p").stamped(Some(clone_named("a")));
        let mut held = HeldRun::default();
        // (the revision recorded next, the revisions answered, in the order recorded)
        for (revision, answered) in [(5, &[5][..]), (2, &[5, 2]), (3, &[5, 2, 3])] {
            insert_aged_rows(&db, &stream, &row(revision));
            for asking in ["as it lands", "once more"] {
                let answer = held.read(&store, conductor::STREAM).unwrap();
                let revisions: Vec<_> = answer.iter().map(|event| event.revision).collect();
                assert_eq!(revisions, answered, "{asking}");
            }
        }
    }

    /// THE DASH KEEPS ONE CONNECTION: a hundred requests open a server's record once, the one after a failed
    /// request opens it once more, and another record is opened, and read, in its place.
    #[test]
    fn a_servers_record_is_opened_once_and_again_only_after_a_failed_request() {
        let server = |host: &str| StoreSelection::Server(format!("kurrentdb://{host}:2113"));
        let clone = clone_named("a");
        // A server with no record answers a first read by three calls, and each later one by one.
        let (store, opened) = kept_over_stand_ins(3 + 99);
        let mut held = HeldRead {
            store,
            run: HeldRun::default(),
        };
        for request in 0..=101 {
            let answer = held.read(&server("a"), "events.db", "p", &clone);
            let answer = answer.map_err(|e| e.to_string());
            assert_eq!(
                answer.is_ok(),
                request != 100,
                "request {request}: {answer:?}"
            );
            let opens = if request > 100 { 2 } else { 1 };
            assert_eq!(*opened.lock().unwrap(), opens, "request {request}");
        }

        let dir = tempfile::tempdir().unwrap();
        let [theirs, ours] = [true, false].map(of_a_and_b);
        let records = [("a", &theirs[..]), ("b", &ours[..12])];
        for (host, log) in records {
            record(&dir.path().join(host), log);
        }
        let at = dir.path().to_path_buf();
        let record_of = move |host: &str| Store::open(at.join(host).to_str().unwrap()).unwrap();
        let opens = record_of.clone();
        let mut held = HeldRead {
            store: KeptStore {
                open: Box::new(move |selection, _| match selection {
                    StoreSelection::Server(conn) => Ok(Box::new(opens(&conn[12..13]))),
                    StoreSelection::Sqlite => Err("no local record is read".into()),
                }),
                kept: None,
            },
            run: HeldRun::default(),
        };
        for host in ["a", "b", "b", "a"] {
            let answer = held.read(&server(host), "events.db", "p", &clone).unwrap();
            assert_eq!(answer, a_first_read(&record_of(host), &clone), "{host}");
        }
    }
}
