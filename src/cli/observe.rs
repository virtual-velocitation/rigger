use super::{
    canary, clone_stamp, conductor, config, console, dash, fmt_duration, format_canary_stats,
    handed_stamp, ledger, liveness_ages_for_wave, marker_root, mcpserver, metrics, moved_from,
    over_the_run_store, over_the_run_store_at, parse_watch_args, progress, read_project_stream,
    read_run_progress, recorded_dash_url, refresh_registry_entry, relaunch, require_store_dir,
    resolve_run_base, run_branch_at, run_tip_ci, runscope, scratch_defaults, session_run_id,
    stats_lines, store_if_any, store_to_read_in, store_to_report, watch, watch_poll,
    with_project_store, workflow_defaults, Bell, Event, EventStore, IfMoved, KeptStore, Landings,
    Namespaced, Path, Res, Sidecar, Site, Store, StoreLocation, StoreSelection, WatchArgs,
    DASH_MARKER_FILE, NO_RUNS_MESSAGE, RIGGER_DIR,
};
use rigger::eventstore::utc;
use rigger::labels::Label;
use rigger::matters::{self, Matter};
use rigger::obligations;
use rigger::operator_lines::{NOTHING_NEEDS_YOU, NOT_YOURS_YET};
use rigger::prompt_surface::{NOTHING_OWED, OWED_BOUND, OWED_BOUND_UNREADABLE, OWED_NO_BOUND};
use rigger::worktree::InRepo;
use rigger_domain::prompt_surface::fill;
use rigger_domain::reply::normalize_ws;
use rigger_domain::run::accounts::{self, Checked, Closing};
use rigger_domain::run::landing::{self, Landing, Shown};
use rigger_domain::watch::DASH_SAYS_WRONG;
use rigger_os::host::{clone_is_gone, is_this_machine};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

/// `rigger stats` - print the operator metrics of this clone's own run, or with `--all` of every
/// run on the project's record: the
/// implement -> review loop's first-pass yield, per-gate remediation (pass/fail)
/// counts, escalation rate, and review approve/reject counts.
///
/// Composition mirrors `run_cli` (decision `d-stats-namespace`): resolve this project's
/// identity and `.rigger/events.db` path, then delegate to [`stats_lines`], which opens
/// the db via [`Store`], wraps it in the per-project [`Namespaced`] decorator, reads the
/// conductor's run stream ([`conductor::STREAM`]) forward - merged with the episode archive beside
/// the db ([`with_archived_episodes`](super::with_archived_episodes)) where `rigger reset --runs` may have moved what it folds -
/// and folds it through the pure [`metrics::project`] read-model.
///
/// Both no-run edges (absent db, empty namespaced run stream) come back from
/// [`stats_lines`] as `None` and print the same clear "no runs yet" message instead of
/// an empty table or a panic (decision `d-stats-absent-guard`); see that function for
/// the per-edge rationale.
///
/// `rigger stats` takes no argument, `--all` or `--canary`; any other argument is a clear error.
pub(crate) fn cmd_stats(args: &[String]) -> Res {
    // `rigger stats` reports this clone's own run (spec 215); `rigger stats --all` reports the
    // historical aggregate over every run in the store (spec 06, unit 1); `rigger stats --canary`
    // reports the judge-the-judges scorecard of the latest canary run (spec 13, unit 5).
    // No other argument is accepted.
    if let [flag] = args {
        if flag == "--canary" {
            return cmd_stats_canary();
        }
    }
    let all = match args {
        [] => false,
        [flag] if flag == "--all" => true,
        _ => {
            return Err(format!(
                "stats: expected no arguments, --all, or --canary, got {}",
                args.join(" ")
            )
            .into())
        }
    };

    // Resolve the store every reader reads ([`store_to_read_in`]) and its identity, then
    // delegate the namespace-scoped read + no-runs decision to `stats_lines`. This wrapper owns
    // only the I/O boundary (which file, which project, and the printing); the read-model edges
    // live in the testable seam below.
    let (loc, selection) = store_to_read_in(&Site::here())?;
    let (db, clone) = (loc.record(), clone_stamp(&loc));
    match stats_lines(&db, &loc.identity()?, all, &selection, &clone)? {
        Some(lines) => {
            for line in lines {
                println!("{line}");
            }
        }
        // No run to report on - absent db (never-run project) or an empty namespaced
        // run stream. One clear message for both edges.
        None => println!("{NO_RUNS_MESSAGE}"),
    }
    Ok(())
}

/// The message `rigger stats --canary` prints when no canary run has been recorded yet -
/// either the project has never run (no `events.db`) or its canary stream is empty.
const NO_CANARY_MESSAGE: &str =
    "# Rigger: no canary run recorded yet (run `rigger canary` to score the review panel \
     against the corpus, then `rigger stats --canary`).";

/// `rigger stats --canary` (spec 13, unit 5): report the judge-the-judges scorecard of the
/// LATEST canary run - per-tier catch rate, adjudicator correctness, and finding-order
/// stability - folded from the project's DISTINCT canary stream (never the run stream).
fn cmd_stats_canary() -> Res {
    let (loc, selection) = store_to_read_in(&Site::here())?;
    match canary_stats_lines(&loc.record(), &loc.identity()?, &selection)? {
        Some(lines) => {
            for line in lines {
                println!("{line}");
            }
        }
        None => println!("{NO_CANARY_MESSAGE}"),
    }
    Ok(())
}

/// The pure read-model core of `rigger stats --canary`: open the embedded `events.db`,
/// read `project`'s namespaced `canary` stream, and fold it into the printable canary
/// scorecard - `None` for the two "no canary run yet" edges (absent db / empty stream),
/// so [`cmd_stats_canary`] prints one clear message for both. Split out for the same
/// reason [`stats_lines`] is: the namespace-scoped read is unit-testable off the process
/// cwd.
fn canary_stats_lines(
    path: &str,
    project: &str,
    sel: &StoreSelection,
) -> Result<Option<Vec<String>>, Box<dyn std::error::Error>> {
    let events = read_project_stream(path, project, canary::STREAM, sel)?.unwrap_or_default();
    if events.is_empty() {
        return Ok(None);
    }
    // `project_canary` scopes internally to the latest canary run (its batch marker).
    Ok(Some(format_canary_stats(&metrics::project_canary(&events))))
}

/// Render `rigger status`'s dashboard line (spec 69, criterion 4: "`rigger status` never lies
/// about the dash"). `None` when nothing was ever recorded ([`dash::DashStatus::Absent`]) - the
/// unchanged silent case. A trusted URL prints EXACTLY as before
/// ([`dash::DashStatus::Serving`]). A probe PROVED the recorded URL dead prints the truthful
/// line instead - naming the matching marker's pid when one is known, or naming none when only
/// a mismatched marker (or none at all) was recorded (round 3: a mismatched marker's pid
/// belongs to an unrelated dash and must never be printed as though it were this URL's) - plus
/// both self-heal paths, so an operator is never sent chasing a URL nothing answers. A dash that
/// answers that something is wrong prints its URL with its words (spec 307). A probe
/// that failed on this side prints its error, never a busy or a dead dash.
fn dash_status_line(status: &dash::DashStatus) -> Option<String> {
    let named = |pid: &Option<u32>| pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
    match status {
        dash::DashStatus::Absent => None,
        dash::DashStatus::Serving(url) => Some(format!("dashboard: {url}")),
        dash::DashStatus::NotServing { pid: Some(pid) } => Some(format!(
            "dashboard: not serving (marker names dead pid {pid}) - run 'rigger dash' or the \
             next 'rigger run' restarts it"
        )),
        dash::DashStatus::NotServing { pid: None } => Some(
            "dashboard: not serving (recorded url is unreachable) - run 'rigger dash' or the \
             next 'rigger run' restarts it"
                .to_string(),
        ),
        dash::DashStatus::Unhealthy { url, pid, words } => Some(format!(
            "dashboard: {url}{} {DASH_SAYS_WRONG}: {words}",
            named(pid)
        )),
        dash::DashStatus::Unresponsive { url, pid } => Some(format!(
            "dashboard: {url}{} did not answer within {}ms - busy, not dead",
            named(pid),
            dash::DASH_PROBE_WINDOW_MS
        )),
        dash::DashStatus::ProbeFailed { url, pid, error } => Some(format!(
            "dashboard: {url}{} could not be probed: {error} - unknown, not dead",
            named(pid)
        )),
    }
}

/// Render `rigger status --json`'s dashboard entry (spec 69, criterion 4's third clause:
/// "`--json` carries the same truth"), the JSON sibling of [`dash_status_line`]. `None` for
/// [`dash::DashStatus::Absent`] - nothing to append, mirroring the text render's silent case.
/// A trusted URL and a proven-dead marker each render as a small, self-describing object
/// under a `"dashboard"` key - never a bare string or a shape that could be mistaken for an
/// [`progress::AgentActivity`] entry - so the caller can tell it apart from an agent entry by
/// its keys alone. `pid` serializes as `null` when no matching marker named one (round 3).
fn dash_status_json(status: &dash::DashStatus) -> Option<serde_json::Value> {
    let dashboard = match status {
        dash::DashStatus::Absent => return None,
        dash::DashStatus::Serving(url) => serde_json::json!({"status": "serving", "url": url}),
        dash::DashStatus::NotServing { pid } => {
            serde_json::json!({"status": "not_serving", "pid": pid})
        }
        dash::DashStatus::Unhealthy { url, pid, words } => {
            serde_json::json!({"status": "unhealthy", "url": url, "pid": pid, "words": words})
        }
        dash::DashStatus::Unresponsive { url, pid } => {
            serde_json::json!({"status": "unresponsive", "url": url, "pid": pid})
        }
        dash::DashStatus::ProbeFailed { url, pid, error } => {
            serde_json::json!({"status": "probe_failed", "url": url, "pid": pid, "error": error})
        }
    };
    Some(serde_json::json!({ "dashboard": dashboard }))
}

/// `rigger progress <id> "<activity>"` - record one live progress report for spawn `<id>`
/// to the SEPARATE progress store (`.rigger/progress.db`), stamped with the run its session was
/// handed, else the current run ([`session_run_id`]; spec 14, Gap 27), and with whose it is: the
/// session's, else this clone's and the orchestrator's at the terminal ([`clone_stamp`]).
/// `<activity>` is a short one-line description of what the agent just
/// did (a grep, a build, a commit, a decision). The report NEVER touches the run stream -
/// it lands in its own store, so replay stays byte-identical - and rigger reads it back
/// (the consolidator) to PRESENT a live per-agent view. A pure append: the run is resolved
/// read-only from the run store to scope the report, and only the progress store is written.
/// Routed through [`require_store_dir`] like the other courier commands, so a worker running
/// it from a nested worktree records into the project's real store, never a misfiled one.
pub(crate) fn cmd_progress(args: &[String]) -> Res {
    let id = args
        .first()
        .ok_or("progress: expected a spawn id: rigger progress <id> \"<activity>\"")?;
    let activity = args
        .get(1)
        .ok_or("progress: expected an activity: rigger progress <id> \"<activity>\"")?;
    if args.len() > 2 {
        return Err(format!(
            "progress: expected an id and a single activity string, got {} arguments",
            args.len()
        )
        .into());
    }
    if activity.trim().is_empty() {
        return Err("progress: <activity> must be non-empty".into());
    }

    let (loc, selection) = require_store_dir(IfMoved::Leave)?;
    // Spec 62 (couriers count as activity): re-stamp this project's registry heartbeat before
    // the real work below, so the instance stays discoverable even if this progress report is
    // the only traffic in the run for a while. Best-effort/warn-only; never fails the report.
    refresh_registry_entry(&loc, &selection);
    // Resolve the run READ-ONLY from the run store, only to scope the report.
    let stamp = handed_stamp();
    let run_id = over_the_run_store_at(&loc, &selection, |store| {
        session_run_id(stamp.as_ref(), store)
    })?;
    // Append to the SEPARATE progress store - never the run stream.
    let prog_backend = Store::open(&loc.file("progress.db"))?;
    let whose = stamp.unwrap_or_else(|| clone_stamp(&loc));
    let prog_store = Namespaced::new(&prog_backend, &loc.identity()?).stamped(Some(whose));
    let pos = rigger::progress_store::record(&prog_store, &run_id, id, activity)?;
    println!("progress recorded for {id} (position {pos})");
    Ok(())
}

/// Spec 94 CONSTRAINTS WALK's own empty-store text ("no run recorded; start one with `rigger
/// run <spec>`"): the ONE placeholder [`cmd_status`] and `rigger watch --once` ([`cmd_watch`])
/// render for the literal state `rigger setup` itself leaves every project in (no `.rigger/events.db` anywhere yet,
/// until the first `rigger run` - or again after a store reset), so this line and the future
/// console page's identical empty-store render (specs 95-98) are never two independently-
/// worded copies of the same fact.
const NO_RUN_RECORDED_LINE: &str = "no run recorded; start one with `rigger run <spec>`";

/// `rigger status [--json|--line]` - present the live per-agent view of the current run (spec
/// 14, unit 2) and, in the readable form, each run another clone has live on the record
/// ([`live_elsewhere_lines`], spec 216). Rigger CONSOLIDATES its three signals for every in-flight spawn - the
/// run-stream milestone, the latest progress report, and the liveness-marker age it reads in
/// Rust here (so no consumer stats a file) - into one view: what each agent is at, what it is
/// doing, how long since its last activity and heartbeat, and how long since its last store
/// event (the blackout this closes). Beside that view it says what has stopped or waits in the run and who
/// has it, its matters ([`matters::of`], spec 322): under what needs the owner once a matter is his, and in
/// a section of their own until then. `--json` prints the machine shape the dash also consumes, the
/// matters after it; `--line` prints ONLY the core's one-line statusline, and beside it the record of a clone set to
/// another than its own ([`on_its_record`]; spec 94, criterion 5 -
/// the same command `rigger setup` registers as the editor's status bar); the default is a
/// readable table. Read-only over the run store, the separate progress store, and the
/// liveness markers. Once it has found a run's store, and before it reads the run store, the
/// readable path takes what a session's keeper left running ([`relaunch::left_running_lines`]),
/// so a status that cannot read the run store still takes it; it prints those lines after a held
/// run's HELD line and its detail, ahead of every other line ([`status_over`]), or ahead of the
/// error it ends on.
pub(crate) fn cmd_status(args: &[String]) -> Res {
    let mut json = false;
    // Spec 94, criterion 5 (THE STATUSLINE COMMAND): `--line` prints ONLY the core's
    // `console::statusline` text, with the clone's record where it is set to another - the same line the human-readable path below prints over its
    // table - for an editor's status bar (`rigger setup` registers this exact
    // command; see `install_status_line`). Mutually exclusive with `--json`: the two are
    // different output modes for the same command, never composed.
    let mut line = false;
    for a in args {
        match a.as_str() {
            "--json" => json = true,
            "--line" => line = true,
            other => {
                return Err(
                    format!("status: unknown argument {other:?} (only --json or --line)").into(),
                )
            }
        }
    }
    if json && line {
        return Err("status: --line and --json are mutually exclusive".into());
    }
    // Spec 94 criterion 5 round 2 (checkin adjudication reject on
    // `adv-u94c5-setup-wires-a-command-that-hard-fails-with-no-run-yet`): `--line` is the
    // exact command `rigger setup` registers as the editor's status line, so an editor polls
    // it automatically and unconditionally - with no human present to read a hard error. The
    // literal state `rigger setup` itself leaves every project in (no `.rigger/events.db`
    // anywhere yet, until the first `rigger run`, and again after any store reset) must
    // render [`NO_RUN_RECORDED_LINE`] with exit 0 instead of propagating
    // `require_store_dir`'s refusal - the SAME graceful degradation the console's own
    // empty-store shell takes (spec 94 CONSTRAINTS WALK), never a second wording. Matched through
    // [`store_if_any`], which DOWNCASTS on [`NoStoreFound`] specifically (never a string match on
    // its message), so every OTHER `--line` failure (a corrupt store, an unreadable stream) still
    // propagates exactly as before this round - only the no-store-at-all case degrades. The
    // default and `--json` paths are human-invoked: a project set up before its first run
    // says the same (`--json` as the empty view it is), and a directory with no store at all
    // keeps the wrong-directory refusal ([`store_to_report`]).
    let found = if line {
        store_if_any()?
    } else {
        store_to_report(IfMoved::Say)?
    };
    let Some((loc, selection)) = found else {
        if json {
            println!("[]");
            return Ok(());
        }
        let named = store_to_read_in(&Site::here()).ok();
        let record = named.and_then(|(loc, selection)| loc.set_to(&selection));
        println!("{}", on_its_record(NO_RUN_RECORDED_LINE, record));
        return Ok(());
    };
    let mut left_running = if relaunch::status_read_by_a_person(args) {
        relaunch::left_running_lines(&loc.dir)
    } else {
        Vec::new()
    };
    let shown = status_over(&loc, &selection, json, line, &mut left_running);
    relaunch::print_left_running(&mut left_running);
    shown
}

/// The status line `line` of a clone, saying beside it which record it is read from where the clone is
/// set to another than its own (spec 215), `record` ([`StoreLocation::set_to`]).
fn on_its_record(line: &str, record: Option<String>) -> String {
    match record {
        Some(record) => format!("{line} . record {record}"),
        None => line.to_string(),
    }
}

/// [`cmd_status`] over the run store it found at `loc`: `json` and `line` choose its output, and
/// `left_running`, the lines it took of what a session's keeper left running, print right after
/// any HELD line and its detail.
fn status_over(
    loc: &StoreLocation,
    selection: &StoreSelection,
    json: bool,
    line: bool,
    left_running: &mut Vec<String>,
) -> Res {
    let now = std::time::SystemTime::now();

    // One read of the run stream: the records of this clone's own run with its id, and beside them
    // the questions of every other run with their answers and claims, which the open questions about
    // the run's spec fold over, and none of those runs' other records (spec 206). The readable form
    // alone then reads the runs other clones have live.
    let (read, elsewhere) = over_the_run_store_at(loc, selection, |run_store| {
        let read = runscope::read::read_run_with_questions(run_store, conductor::STREAM)?;
        if json || line {
            return Ok((read, Vec::new()));
        }
        let clone = handed_stamp().unwrap_or_else(|| clone_stamp(loc));
        let stream = conductor::STREAM;
        let elsewhere =
            runscope::read::read_live_elsewhere(run_store, stream, &clone, clone_is_gone)?;
        Ok((read, elsewhere))
    })?;
    let (run_slice, run_id) = runscope::read::current_of(&read);
    let run_events = run_slice.as_slice();
    let root = loc.repo_root();

    // Spec 94, criterion 5: `--line` needs only the run-stream read, the configured
    // remediation bound and the project's folder, all that console::fold takes, so it
    // short-circuits HERE, before the progress-store read, the liveness marker stat and the
    // dash-server probe below, none of which the statusline text depends on. An editor polling
    // this command on every render stays cheap. `console::fold`, not a second
    // independently-composed copy, so a repeated poll can never drift from `rigger status`'s own
    // statusline.
    if line {
        let (_, max_retries) = scratch_defaults(loc);
        let console_state = console::fold(&read, max_retries, Path::new(&root))?;
        let record = loc.set_to(selection);
        println!("{}", on_its_record(&console_state.statusline, record));
        return Ok(());
    }

    // This run's progress, from the SEPARATE store's per-run stream (absent/empty is fine - the
    // store is created lazily by the first `rigger progress`).
    let prog_events: Vec<Event> = match Store::open(&loc.file("progress.db")) {
        Ok(backend) => read_run_progress(&backend, &loc.identity()?, &run_id),
        Err(_) => Vec::new(),
    };

    // Liveness ages: rigger stats each open request's marker IN RUST here. The configured
    // remediation bound is read from the SAME config (via the shared `workflow_defaults`, spec
    // 83 criterion 2 round 2): the current-blocker classifier's `#n/max` line names it for a
    // failure carrying no stamped bound, and the bound the conductor stamped (the one it
    // escalates that unit at) for every other. An age reads through the run's hold intervals, so an
    // age read after a released hold counts only the time outside it and a held spawn never
    // reads as a dead one (spec 105 LIVENESS).
    let (defaults, _) = workflow_defaults(loc);
    let wave = progress::open_requests(run_events, &prog_events)?;
    let liveness_ages: std::collections::HashMap<String, u64> = liveness_ages_for_wave(
        run_events,
        &root,
        &defaults.workdir,
        &run_id,
        &wave,
        now,
        &rigger::liveness::hold_intervals(run_events, now),
    )
    .into_iter()
    .collect();

    let view = progress::consolidate(run_events, &prog_events, &liveness_ages, now)?;

    // Spec 69, criterion 4: never printed (or, under `--json`, ever wired) on trust alone.
    // [`dash::dash_status`] probes with [`dash::dash_answer_on`] directly - the SAME probe
    // `rigger watch` consumes, so the two surfaces can never disagree about whether a recorded
    // dash is alive. It probes the recorded URL's own port, whether no marker is left (what a
    // run leaves once it reaps its dash) or the marker names a DIFFERENT dash, never the
    // marker's unrelated one. Computed HERE, before the `--json` early return below, so `--json`
    // carries the same truth as the human table (round 2: the prior placement after the
    // `--json` return left `--json` structurally unable to compute it at all).
    let dash_marker = dash::DashMarker::read(Path::new(&loc.file(DASH_MARKER_FILE)));
    let dash_status = dash::dash_status(recorded_dash_url(loc), dash_marker, dash::dash_answer_on);

    let state = ledger::project(run_events)?;

    // The ready-to-release handoff (spec 38, criterion 3): surfaced on this status surface
    // when the run is DONE (every unit integrated, every deferred gate passed), naming the run
    // branch, the release-target base, the integrated-unit count, the commands that land it, and the open
    // questions about the run's spec. Empty for a run that is not done, so an unfinished run
    // surfaces NO release-ready signal, and for one whose work has landed (specs 206 and 311,
    // [`Landings::to_land`], asked for a done run alone); the commands are the ones [`hand_over`] reads
    // off the repository (spec 231).
    // The base is the one PERSISTED on this run's RunStarted, so
    // status names the SAME base the run anchored on - `rigger status` runs without the run's
    // `--base` flag on its argv and so cannot re-resolve it. A run predating base persistence (or
    // with no repo) carries none, so fall back to the `RIGGER_BASE` env / load-bearing default. A
    // done run has no live spawns, so this must also print in the no-agents-in-flight branch below,
    // never only in the agents-in-flight path.
    let release_base = runscope::current_run_base(run_events)
        .unwrap_or_else(|| resolve_run_base(None, std::env::var("RIGGER_BASE").ok().as_deref()).0);
    let landings = Landings::default();
    // Where the run's work landed (spec 218), read from the record, or of a done run with no landing on
    // it from git, which this only asks: `rigger watch` is what records one.
    let shown = || landings.shown_as_of(&root, run_events);
    let decisions = || {
        over_the_run_store_at(loc, selection, |store| {
            Ok(runscope::read_decisions(store, conductor::STREAM)?)
        })
    };
    let landing = landing::of(run_events, decisions, shown)?;
    let on_record = || matches!(landing, Landing::Found(_));
    let release = state.release_ready(
        &run_branch_at(Some(&root), run_events),
        &release_base,
        || landings.to_land(&root, run_events, &release_base, on_record),
        || rigger::questions::open_about_run(&read, Path::new(&root)),
    );

    // The run's matters (spec 322), from the same reads: what has stopped in it or waits, who has it and
    // when it becomes the owner's. Git is asked what it shows only of a run that is handed over.
    let handed_over = release.as_ref().map(|release| (release, shown()));
    let handed_over = handed_over
        .as_ref()
        .map(|(release, shown)| (*release, shown));
    let waiting = rigger::questions::waiting(&read);
    let matters = matters_of(loc, run_events, &prog_events, &waiting, handed_over, now)?;

    if json {
        // The dashboard truth is APPENDED to the in-flight-agent array rather than wrapping
        // it in a new top-level shape: a consumer that looks an agent up by `id` reads the
        // top level as a bare array, so it MUST stay one.
        // Absent (nothing ever recorded) appends nothing, so a project with no dash history
        // gets byte-identical `--json` output to before this criterion; the appended object
        // carries no `id` field, so it can never collide with a real spawn id. Each matter is
        // appended after it, an object with no `id` either.
        let mut value = serde_json::to_value(&view)?;
        if let Some(arr) = value.as_array_mut() {
            arr.extend(dash_status_json(&dash_status));
            arr.extend(matters.iter().map(Matter::json));
        }
        println!("{}", serde_json::to_string(&value)?);
        return Ok(());
    }

    // ONE FOLD (spec 93, criterion 4): the console's own fold over the run-stream read (its
    // current run, and every run's questions for what a piece waiting for its questions
    // waits on, spec 202, and which are open about the run's spec, spec 231) - unit
    // statuses, the current-blocker lines (the SAME shared classifier the dashboard also
    // renders, spec 19a), the needs-you dock, the statusline, the run's open hold (spec 105)
    // and its name (spec 308) - so `rigger status` prints exactly what the future console page will render from the
    // identical stream, never a second, independently-composed copy of any of the six. Computed
    // even when no agent is parked, so an escalated unit (which has no live
    // spawn) is still surfaced.
    let console_state = console::fold(&read, defaults.max_retries, Path::new(&root))?;

    // WHAT A PERSON SEES (spec 105): a held run's status opens with its HELD line, ahead of
    // every other line, so the hold is the first thing an operator reads.
    // The hold's detail follows, each line indented: what whoever resolves it reads first.
    if let Some(hold) = &console_state.hold {
        let last_beat = rigger::liveness::beat_times(&prog_events).last().copied();
        println!("{}", held_line(hold, last_beat, now));
        for line in hold.latest.detail.lines() {
            println!("  {line}");
        }
    }
    // What a session's keeper left running comes next (spec 151), first where no hold stands.
    relaunch::print_left_running(left_running);

    // The recorded dash's line (spec 19b, unit 1 discoverability): its URL, or that it is not
    // serving when the probe above found nothing answering there. Printed before the run
    // summary, even for an otherwise-quiet run, so it appears in the "no agents in flight" case
    // too.
    if let Some(line) = dash_status_line(&dash_status) {
        println!("{line}");
    }
    if let Some(line) = relaunch::stopped_relaunch_line(&loc.dir, &state) {
        println!("{line}");
    }

    // The run-id header (spec 82, criterion 1's truncation authority): printed only when a
    // `RunStarted` is on the stream, so a legacy or run-less read stays exactly as bare as the
    // statusline below leaves it. Kept as ITS OWN line, separate from the statusline, so the
    // statusline's text - the SAME text a later criterion's `rigger status --line` and the
    // console page print - never carries a run id the page's own header already
    // shows.
    if let Some(run) = &console_state.run {
        println!("run {}", run.id);
    }

    // The statusline (spec 93, criterion 4): the console's own one-line summary, the line
    // over the table `rigger status` prints - the same text a later criterion's `rigger status
    // --line` prints alone for an editor status bar, so the terminal table and that one-liner
    // are never two derivations. Printed unconditionally, even for a run holding no units at
    // all, so the line is always there to anchor the table under it.
    let record = loc.set_to(selection);
    println!("{}", on_its_record(&console_state.statusline, record));

    // The per-agent "doing" detail: one block per in-flight spawn, an agent with nothing reported
    // yet reading as starting. The blackout is visible as `last store event` age >> activity age.
    // The heartbeat age is the marker's silence counted outside the run's holds (spec 105
    // LIVENESS), so the line says so rather than reading as wall-clock time.
    if !view.is_empty() {
        let age = |s: Option<u64>| s.map(|s| format!("{s}s ago")).unwrap_or_else(|| "-".into());
        for a in &view {
            println!("  {} [{}]", a.id, a.stage);
            println!(
                "      doing: {} ({}) | heartbeat {} | last store event: {} ({})",
                a.latest_activity,
                age(a.activity_age_s),
                a.liveness_age_s
                    .map(|s| format!("{s}s ago outside holds"))
                    .unwrap_or_else(|| "-".into()),
                a.last_milestone.as_deref().unwrap_or("-"),
                age(a.milestone_age_s),
            );
        }
    }

    // The needs-you section: every CURRENT outstanding condition an operator must act on, from
    // `console::fold`'s own dock (spec 93, criterion 4), then each matter that is the owner's (spec
    // 322) - printed even when empty, with the design's own reassurance line (spec 93 Design, "6.8"),
    // so a quiet run never leaves an operator wondering whether the check ran at all. Every other
    // matter stands in a section of its own.
    let (yours, others): (Vec<Matter>, Vec<Matter>) =
        matters.into_iter().partition(|matter| matter.due.is_owners);
    let mut needs_you = console_state.dock.lines();
    needs_you.extend(yours.iter().flat_map(Matter::lines));
    println!("needs you:");
    if needs_you.is_empty() {
        println!("  {NOTHING_NEEDS_YOU}");
    }
    for line in needs_you {
        println!("  {line}");
    }
    if !others.is_empty() {
        println!("{NOT_YOURS_YET}");
    }
    for line in others.iter().flat_map(Matter::lines) {
        println!("  {line}");
    }

    if !console_state.blockers.is_empty() {
        println!("current blockers:");
        for line in &console_state.blockers {
            println!("  {line}");
        }
    }
    for line in piece_account_lines(run_events, &state) {
        println!("{line}");
    }
    for line in closing_account_lines(run_events) {
        println!("{line}");
    }
    if let Some(line) = landing_line(run_events, &landing) {
        println!("{line}");
    }
    let alive = |run: &runscope::LiveElsewhere| {
        let store = Path::new(&run.clone).join(RIGGER_DIR);
        is_this_machine(&run.host).then(|| relaunch::driver_at_work(&store))
    };
    for line in live_elsewhere_lines(&elsewhere, alive) {
        println!("{line}");
    }
    // Non-empty only when the run is done and its work not landed; the hand-over comes last.
    for line in release.iter().flat_map(|release| release.lines()) {
        println!("{line}");
    }
    Ok(())
}

/// The matters at `now` ([`matters::of`], spec 322) of the run whose records are `events`, the current
/// one of the project whose store is at `loc`: what `rigger status` lists and the console's dock is
/// sent. `progress` is that run's progress, `waiting` what its pieces wait on, and `release` its
/// hand-over where it has one, with what git shows of its work. When each agent's marker was touched,
/// the times the project allows and what sets the run going are read here, and no lock is taken.
pub(super) fn matters_of(
    loc: &StoreLocation,
    events: &[Event],
    progress: &[Event],
    waiting: &BTreeMap<String, rigger::questions::Waiting>,
    release: Option<(&ledger::ReleaseReady, &Shown)>,
    now: SystemTime,
) -> Result<Vec<Matter>, serde_json::Error> {
    let (defaults, _) = workflow_defaults(loc);
    let marker_root = marker_root(&loc.repo_root(), &defaults.workdir);
    let run = runscope::current_run_id(events).unwrap_or_default();
    let wave = progress::open_requests(events, progress)?;
    matters::of(&matters::Reading {
        events,
        waiting,
        now,
        touched: &rigger::liveness::marker_touches(events, &marker_root, &run, &wave),
        progress,
        beats: &rigger::liveness::beat_times(progress),
        release,
        way_on: &relaunch::way_on(&loc.dir, &ledger::project(events)?),
        allowed: config::AllowedTimes::of(&defaults),
    })
}

/// What `rigger status` says each piece of the run of `events`, which fold to `state`, changed (spec
/// 218), in its writer's words, with that it has not landed where it has not and what was asked and not
/// done where anything was; that it is not recorded for a run from before accounts were, and nothing
/// while no piece has told its account.
fn piece_account_lines(events: &[Event], state: &ledger::RunState) -> Vec<String> {
    let Some(pieces) = accounts::pieces(events) else {
        return vec!["what each piece changed: not recorded".to_string()];
    };
    let of_each = pieces.iter().flat_map(|piece| {
        let not_done = (piece.leaves_undone())
            .then(|| format!("      not done: {}", normalize_ws(&piece.not_done)));
        let landed = state.landed(&piece.unit);
        let stands = if landed { "" } else { " (not landed)" };
        let said = format!("  {}{stands}: {}", piece.unit, normalize_ws(&piece.summary));
        std::iter::once(said).chain(not_done)
    });
    let heading = (!pieces.is_empty()).then(|| "what each piece changed:".to_string());
    heading.into_iter().chain(of_each).collect()
}

/// What `rigger status` says of the closing account of the run of `events` (spec 218): its words, with
/// who checked or refused it or that nobody did; which piece's account serves for one; that none was
/// written, once the run ended without; that it is not recorded for a run from before accounts were;
/// and nothing while the run goes on without one.
fn closing_account_lines(events: &[Event]) -> Vec<String> {
    let only = |said: String| vec![format!("the run's closing account: {said}")];
    let by = |checked| match checked {
        Checked::By(agent) => format!("checked by {agent}"),
        Checked::RefusedBy(agent) => format!("refused by {agent}"),
        Checked::Nobody => "checked by nobody".to_string(),
    };
    let (account, checked) = match accounts::closing(events) {
        Closing::NotYet => return Vec::new(),
        Closing::NotRecorded => return only("not recorded".to_string()),
        Closing::NotWritten => return only("no closing account was written".to_string()),
        Closing::OnePiece(piece, agent) => {
            let (of, checked) = (piece.unit, by(Checked::By(agent)));
            return only(format!("that of its one piece, {of}, {checked}"));
        }
        Closing::Written(account, checked) => (account, checked),
    };
    vec![
        format!("the run's closing account, {}:", by(checked)),
        format!("  {}", normalize_ws(&account.summary)),
        format!("      planned: {}", normalize_ws(&account.planned)),
        format!("      delivered: {}", normalize_ws(&account.delivered)),
        format!("      changed: {}", normalize_ws(&account.changed)),
    ]
}

/// What `rigger status` says of where the work of the run of `events` landed (spec 218), and nothing
/// while the run is not done.
fn landing_line(events: &[Event], landing: &Landing) -> Option<String> {
    let base = runscope::current_run_base(events).unwrap_or_else(|| "its base".to_string());
    let as_of = |at: &Option<SystemTime>| match at {
        Some(at) => format!("{base} was last brought up to date here at {}", utc(*at)),
        None => format!("when {base} was last brought up to date here is not known"),
    };
    let said = match landing {
        Landing::NotDone => return None,
        Landing::NotRecorded => "not recorded".to_string(),
        Landing::Found(found) => {
            let by = found.by.as_ref();
            let how = by.map_or("found".to_string(), |by| {
                format!("recorded by hand by {by}")
            });
            let landing::Landed { base, commit, .. } = &found.landed;
            format!(
                "{how} at {}, on {base} at its commit {commit}",
                utc(found.at)
            )
        }
        Landing::Shown(Shown::There(_)) => {
            format!("on {base} now, and not on record yet: `rigger watch` records it")
        }
        Landing::Shown(Shown::Nothing) => "there was nothing to land".to_string(),
        Landing::Shown(Shown::NotThere(at)) => {
            format!("not found on the main line; {}", as_of(at))
        }
        Landing::Shown(Shown::CannotTell(at)) => format!("cannot tell yet; {}", as_of(at)),
    };
    Some(format!("landing: {}", normalize_ws(&said)))
}

/// What `rigger status` says, ahead of a done run's hand-over, of the runs other clones have live on the
/// record (spec 216), nothing where they have none: of each its orchestrator, its spec, the run, clone
/// and machine it is, whether its driver is `alive`, `None` where that cannot be read from here, and the
/// files its pieces at work name.
fn live_elsewhere_lines(
    runs: &[runscope::LiveElsewhere],
    alive: impl Fn(&runscope::LiveElsewhere) -> Option<bool>,
) -> Vec<String> {
    let or = |said: String, none: &str| if said.is_empty() { none.into() } else { said };
    let of_each = runs.iter().flat_map(|run| {
        let driver = match alive(run) {
            Some(true) => "alive",
            Some(false) => "not alive",
            None => "not known from this machine",
        };
        [
            format!(
                "  {}: {} (run {} in {} on {})",
                run.orchestrator,
                or(run.spec.clone(), "no spec"),
                ledger::short_run_id(&run.run),
                run.clone,
                run.host
            ),
            format!("      driver: {driver}"),
            format!("      files: {}", or(run.files.join(", "), "not known yet")),
        ]
    });
    let heading = (!runs.is_empty()).then(|| "live runs of other clones:".to_string());
    heading.into_iter().chain(of_each).collect()
}

/// The HELD line `rigger status` opens with on a held run (spec 105, WHAT A PERSON SEES): how
/// long the run has been held at `now`, the hold's [`ledger::Hold::reason`] and what ends the
/// hold. The run resumes by itself while a probe can release the hold
/// ([`rigger::hold_probe::is_probed`]) and the supervisor's `latest_beat` is no older than the
/// 90 s of LIVENESS ([`rigger::liveness::unwatched`]); otherwise `rigger release` ends it. A
/// hold a clock set backwards dates after `now` reads as held no time.
pub(crate) fn held_line(
    hold: &ledger::Hold,
    latest_beat: Option<std::time::SystemTime>,
    now: std::time::SystemTime,
) -> String {
    let resumes = rigger::hold_probe::is_probed(hold)
        && latest_beat.is_some_and(|beat| !rigger::liveness::unwatched(beat, now));
    let ends = if resumes {
        "the run resumes by itself"
    } else {
        "rigger release ends it"
    };
    let held_for = now.duration_since(hold.since).unwrap_or_default();
    format!(
        "HELD {} - {}; {ends}",
        fmt_duration(held_for),
        hold.reason()
    )
}

/// `rigger watch [--interval <s>] [--once] [--notices]` (spec 69, criterion 2): the
/// driver-independent watchdog. Gathers the store, process-table, and status truth
/// [`watch::detect`] needs and prints one line per anomaly - naming signal, subject,
/// and response - so an orchestrator armed on this command sees exactly what a
/// manual `rigger-watch-a-run` look would, without polling anything by hand. Each poll also
/// reads CI ([`run_tip_ci`]) for the tip of the branch [`run_branch_at`] answers for the run the
/// poll read; when `gh` cannot read it, why is printed on stderr once per distinct reason
/// ([`unread_ci_note`]), never as an anomaly. In a repository with no remote there is no CI to
/// read: `gh` is not run and nothing is said of CI.
///
/// Each poll also looks for the work of every done run not yet found on its base, whichever clone's, and
/// records the landing of each whose whole work is there (spec 218, [`Landings::record_found`]). That is
/// all it writes to the project's record, once for a run, and it prints nothing of it: `rigger status`
/// tells it. A look that fails is said on stderr, `--once` or not, and made again at the next poll.
///
/// It is also the bell for what the orchestrators of the project's other clones say (spec 216): each
/// message sent to this clone is printed as it arrives, by a [`Bell`] on a thread of its own, so neither
/// `--interval` nor a slow poll holds one back, and those the session it runs in was not given yet, or at
/// a terminal whose host names no session those no reader of the clone was, are
/// printed first. With `--notices` (spec 226) a [`messages::notice`](rigger::messages::notice) of each is
/// printed in place of its words, and everything else as without it.
///
/// `--once` prints those messages and the CURRENT standing anomalies and exits (the cron/CI shape): a
/// failure to read either here (no store, a genuinely unreadable one, a bad flag upstream) propagates and
/// exits non-zero, exactly like every other one-shot courier command.
///
/// Without it, this STREAMS: poll, print only what is new, or whose magnitude changed, since the
/// last poll (in-process [`watch::Dedup`] - spec 69 Design: "dedup state lives in process memory
/// only"), sleep `--interval` seconds (default [`watch::DEFAULT_INTERVAL_SECS`]), and repeat
/// forever - the harness's background monitor is the intended host for this loop. A poll
/// failure while streaming is FAIL-SOFT, not fatal: reported on stderr and retried on the
/// next tick, never propagated out of the process. This is the whole point named by this
/// command's own Design text ("it must work with the driver dead" - the watchdog reads only
/// store, process table, and status, never the driver, exactly the process that may be dead)
/// carried one step further: a watchdog armed unattended must also outlive a TRANSIENT fault
/// in the very store it reads (a torn read racing a concurrent writer, a momentarily locked
/// file) rather than itself becoming the thing that silently stops monitoring. Matches every
/// other fallible read [`watch_poll`] already performs beyond the store (the shared
/// `workflow_defaults` config probe, the step-lock probe, the relaunched driver's output stat,
/// the liveness-marker stat, the dash marker, url and attempt reads) - all deliberately
/// fail-soft; only the store reads used to be the exception.
pub(crate) fn cmd_watch(args: &[String]) -> Res {
    let WatchArgs {
        once,
        interval_secs,
        notices,
    } = parse_watch_args(args)?;

    let told = match notices {
        true => rigger::messages::notice,
        false => rigger::messages::line,
    };
    let mut bell = Bell::of(rigger::claude_typed::TypedInSession::of_a_command);
    if once {
        for message in bell.look()? {
            println!("{}", told(&message));
        }
    } else {
        std::thread::spawn(move || bell.ring("watch", Bell::look, told));
    }
    let mut store = KeptStore::default();
    let mut dedup = watch::Dedup::new();
    let mut ci_unread: Option<String> = None;
    let mut moved: Option<String> = None;
    let landings = Landings::default();
    loop {
        // A project set up before its first run has nothing to watch yet: `--once` says so, and
        // the watch polls on until the first run writes the log ([`store_to_report`]).
        let poll = store_to_report(IfMoved::Leave).and_then(|found| {
            let Some((loc, selection)) = found else {
                if once {
                    println!("{NO_RUN_RECORDED_LINE}");
                }
                return Ok(Vec::new());
            };
            // Said at the first poll that finds the record moved, and not at each.
            let now = moved_from(&loc, &selection);
            if let Some(note) = now.as_ref().filter(|now| moved.as_ref() != Some(*now)) {
                rigger::whole_line::say(format_args!("note: {note}"));
            }
            moved = now;
            let polled = watch_poll(&mut store, &loc, &selection, handed_stamp(), |run_events| {
                let repo = loc.repo_root();
                let ci = run_tip_ci(&repo, &run_branch_at(Some(&repo), run_events));
                if let Some(note) = unread_ci_note(&ci, &mut ci_unread) {
                    eprintln!("{note}");
                }
                ci
            });
            // A record that moved takes nothing more, one the poll could not read is not read again,
            // and a look that fails costs no anomaly.
            if polled.is_ok() && moved.is_none() {
                if let Err(e) = landings.record_found(&mut store, &loc, &selection) {
                    eprintln!("rigger: watch: landings not looked for: {e}");
                }
            }
            polled
        });
        let anomalies = match poll {
            Ok(anomalies) => anomalies,
            Err(e) if once => return Err(e),
            Err(e) => {
                eprintln!("rigger: watch: poll failed, will retry: {e}");
                std::thread::sleep(std::time::Duration::from_secs(interval_secs.max(1)));
                continue;
            }
        };
        let to_print = if once {
            anomalies
        } else {
            dedup.step(anomalies)
        };
        for a in &to_print {
            println!("{}", a.line());
        }
        if once {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(interval_secs.max(1)));
    }
}

/// The stderr note for a run tip CI that could not be read, once per distinct reason: an
/// unread CI is reported beside the anomalies, never as one. `last` carries the reason noted
/// last, cleared once CI reads again, so a repeat of it notes nothing.
fn unread_ci_note(ci: &watch::CiProbe, last: &mut Option<String>) -> Option<String> {
    let watch::CiProbe::Unknown(reason) = ci else {
        *last = None;
        return None;
    };
    if last.as_deref() == Some(reason.as_str()) {
        return None;
    }
    *last = Some(reason.clone());
    Some(format!("rigger: watch: CI not read: {reason}"))
}

/// `rigger peers [<file|label> ...]` - print the peer decisions, lessons, and review findings
/// from the context graph that meet one of the given files or labels (or all if none), refusing what opens
/// as a label and is none, and a run's label that names no one run by its id or the start of it
/// ([`Sidecar::resolved`]), EXACTLY as the MCP
/// `rigger_peers` tool does (both render through [`mcpserver::peers_json`]). The store
/// is RESOLVED by walking up to the project's existing `.rigger` (refusing to fabricate
/// one, spec 05 - see [`require_store_dir`]); the side-car reads the `conductor::STREAM` run
/// from its boundary with the carried-over knowledge by type, and this command prints the
/// shared core's records, one line each, best-ranked first, then a line for each run asked for that has
/// nothing to list, then the core's `left_out` note when records were left out, then its `words_cut`
/// note when a printed record's words were cut. The command runs as no spawn, so no unit's own
/// records are raised.
pub(crate) fn cmd_peers(args: &[String]) -> Res {
    let asked = Label::asked(args).map_err(|why| format!("peers: {why}"))?;

    // The side-car reads the run from its boundary and the carried-over decisions, lessons and
    // findings by type (spec 101) - every record committed before this call but those
    // `rigger_domain::telling::is_listed` leaves out, never the whole log.
    // The runs other clones have live are read only where one may have recorded a peer.
    // Git is asked only where an account was written over a correction of the owner's that it holds.
    let peers = over_the_run_store(|loc, _, store| {
        let line = InRepo(&loc.repo_root());
        let read = Sidecar::read_beside_live_runs(store, conductor::STREAM, clone_is_gone, &line);
        Ok(read?)
    })?;
    let asked = (peers.resolved(asked)).map_err(|why| format!("peers: {why}"))?;

    let result = mcpserver::peers_json(&peers, &asked, None);
    let lines = ["records", "nothing_to_list"].map(|key| result[key].as_array());
    for line in lines.into_iter().flatten().flatten() {
        println!("{}", line.as_str().unwrap_or_default());
    }
    for object in ["left_out", "words_cut"] {
        if let Some(note) = result[object]["note"].as_str() {
            println!("{note}");
        }
    }
    Ok(())
}

/// `rigger owed` (spec 138): each obligation open on this project's log, oldest first, through
/// [`obligations::line`], then each open question about a spec (spec 201), in the order they were
/// asked and never marked overdue, through [`rigger::questions::owed_line`], or [`NOTHING_OWED`]
/// with neither open, then the age bound line: [`OWED_BOUND`] with `defaults.obligation_age_bound`
/// declared, [`OWED_NO_BOUND`] with none, and over a workflow store resolution reads and
/// [`workflow_defaults`] cannot, [`OWED_BOUND_UNREADABLE`] naming that read's error, with nothing
/// marked overdue. With no store it prints [`NOTHING_OWED`] alone; a workflow store resolution
/// cannot read (YAML that does not parse, a file that cannot be opened) fails there, naming that
/// refusal and printing nothing. The open obligations are [`OwedRead::obligations`], and the open
/// questions [`OwedRead::questions`], over the one read [`read_owed`] makes of the store
/// [`store_if_any`] resolves. It reads no argument, appends nothing and takes no lock.
pub(crate) fn cmd_owed() -> Res {
    let Some((loc, selection)) = store_if_any()? else {
        println!("{NOTHING_OWED}");
        return Ok(());
    };
    let read = read_owed(&loc, &selection)?;
    let open = read.obligations();
    let questions = read.questions();
    if open.is_empty() && questions.is_empty() {
        println!("{NOTHING_OWED}");
    }
    for obligation in &open {
        println!("{}", obligations::line(obligation, read.bound));
    }
    for question in &questions {
        println!("{}", rigger::questions::owed_line(question, read.now));
    }
    println!("{}", read.bound_line);
    Ok(())
}

/// The one read of what is owed, which `rigger owed` ([`cmd_owed`]) prints and the console's list
/// (`dashboard::dash_read_owed`) shows, counting its open questions: the project's run, the clock's now it
/// is judged at, and the age bound with the line that says it.
pub(super) struct OwedRead {
    events: Vec<Event>,
    pub(super) now: SystemTime,
    pub(super) bound: Option<Duration>,
    pub(super) bound_line: String,
}

impl OwedRead {
    /// The obligations open at [`Self::now`], oldest first ([`obligations::open`]).
    pub(super) fn obligations(&self) -> Vec<obligations::Obligation> {
        obligations::open(&self.events, self.now)
    }

    /// The questions about a spec still open, in the order asked ([`rigger::questions::open`]).
    pub(super) fn questions(&self) -> Vec<rigger::questions::Asked> {
        rigger::questions::open(&self.events)
    }
}

/// Read what is owed ([`OwedRead`]) from the store `selection` resolves at `loc`, through one
/// [`rigger::run::read::read_run`], and the age bound from that location's workflow
/// ([`workflow_defaults`]). An absent log holds nothing, and no file is created
/// ([`with_project_store`]).
pub(super) fn read_owed(
    loc: &StoreLocation,
    selection: &StoreSelection,
) -> Result<OwedRead, Box<dyn std::error::Error>> {
    let read = |store: &dyn EventStore| rigger::run::read::read_run(store, conductor::STREAM);
    let whose = handed_stamp().unwrap_or_else(|| clone_stamp(loc));
    let events = with_project_store(
        &loc.record(),
        &loc.identity()?,
        selection,
        Some(whose),
        read,
    )?;
    let (defaults, unreadable) = workflow_defaults(loc);
    let bound = obligations::bound(&defaults);
    let bound_line = match (unreadable, bound) {
        (Some(error), _) => fill(OWED_BOUND_UNREADABLE, &[("error", &error.to_string())]),
        (None, Some(bound)) => fill(OWED_BOUND, &[("bound", &bound.as_secs().to_string())]),
        (None, None) => OWED_NO_BOUND.to_string(),
    };
    Ok(OwedRead {
        events: events.unwrap_or_default(),
        now: SystemTime::now(),
        bound,
        bound_line,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{ci_probe_from_gh_read, HandOver, DEFAULT_BASE_REF, RUN_BRANCH};
    use super::*;
    use crate::test_support::CwdGuard;

    /// WHAT A PERSON SEES: the HELD line names how long the run has been held, its cause and its
    /// action, and says the run resumes by itself only while the latest supervisor beat is no
    /// older than 90 s and the hold is neither a manual hold nor a `model_not_found` hold;
    /// every other hold reads that `rigger release` ends it.
    #[test]
    fn held_line_says_the_run_resumes_by_itself_only_for_a_probed_hold_under_a_fresh_beat() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        let ago = |millis: u64| now - Duration::from_millis(millis);
        let hold = |cause: &str, manual: bool, since: SystemTime| ledger::Hold {
            since,
            manual,
            latest: runscope::RunHeld {
                cause: cause.to_string(),
                action: "wait it out".to_string(),
                ..Default::default()
            },
            revision: 7,
        };
        let host = |cause: &str| hold(cause, false, ago(600_000));
        let resumes = "HELD 600.0s - rate_limit - wait it out; the run resumes by itself";
        let release = "HELD 600.0s - rate_limit - wait it out; rigger release ends it";
        let cases = vec![
            ("a beat now", host("rate_limit"), Some(now), resumes),
            (
                "a beat 89 s old",
                host("rate_limit"),
                Some(ago(89_000)),
                resumes,
            ),
            (
                "a beat 90 s old",
                host("rate_limit"),
                Some(ago(90_000)),
                resumes,
            ),
            (
                "a beat 91 s old",
                host("rate_limit"),
                Some(ago(91_000)),
                release,
            ),
            ("no beat", host("rate_limit"), None, release),
            (
                "a beat a clock set backwards dates after now",
                host("rate_limit"),
                Some(now + Duration::from_secs(5)),
                resumes,
            ),
            (
                "an operator hold under a fresh beat",
                hold("operator", true, ago(600_000)),
                Some(now),
                "HELD 600.0s - operator - wait it out; rigger release ends it",
            ),
            (
                "a model_not_found hold under a fresh beat",
                host("model_not_found"),
                Some(now),
                "HELD 600.0s - model_not_found - wait it out; rigger release ends it",
            ),
            (
                "a hold 1.5 s old",
                hold("rate_limit", false, ago(1_500)),
                Some(now),
                "HELD 1.5s - rate_limit - wait it out; the run resumes by itself",
            ),
            (
                "a hold a clock set backwards dates after now",
                hold("rate_limit", false, now + Duration::from_secs(30)),
                Some(now),
                "HELD 0.0s - rate_limit - wait it out; the run resumes by itself",
            ),
        ];
        for (name, hold, latest_beat, want) in cases {
            assert_eq!(held_line(&hold, latest_beat, now), want, "{name}");
        }
    }

    /// `rigger watch` notes an unread CI on stderr once per distinct reason, never on every
    /// poll: the same reason again notes nothing, a new reason notes, and a CI that reads again
    /// clears the note, so a later unread CI is noted afresh.
    #[test]
    fn an_unread_ci_is_noted_once_per_reason() {
        let unread = |reason: &str| watch::CiProbe::Unknown(reason.to_string());
        let noted = |reason: &str| Some(format!("rigger: watch: CI not read: {reason}"));
        let mut last = None;
        let mut note = |ci: watch::CiProbe| unread_ci_note(&ci, &mut last);
        assert_eq!(
            note(unread("gh is not installed")),
            noted("gh is not installed")
        );
        assert_eq!(note(unread("gh is not installed")), None);
        assert_eq!(
            note(unread("gh api failed: HTTP 401")),
            noted("gh api failed: HTTP 401")
        );
        assert_eq!(note(watch::CiProbe::Green), None);
        assert_eq!(
            note(unread("gh api failed: HTTP 401")),
            noted("gh api failed: HTTP 401")
        );
    }

    /// `rigger watch` prints no line for a run tip the remote does not have (a run never pushes
    /// mid-run, so there is no CI to read), still notes every other `gh` failure as before, and
    /// notes nothing for a CI that reads.
    #[test]
    fn an_unpushed_run_tip_notes_nothing_and_every_other_gh_failure_still_notes() {
        let checks = r#"{"check_runs":[{"name":"build-test","conclusion":"success"}]}"#;
        for (outcome, read, expected) in [
            (
                "unpushed tip",
                Err("gh: No commit found for SHA: 0123abcd (HTTP 422)\n"),
                None,
            ),
            (
                "other gh failure",
                Err("gh: HTTP 401: Bad credentials\n"),
                Some("rigger: watch: CI not read: gh api failed: gh: HTTP 401: Bad credentials"),
            ),
            ("CI read", Ok(checks), None),
        ] {
            let ci = ci_probe_from_gh_read("0123abcd", read);
            assert_eq!(
                unread_ci_note(&ci, &mut None).as_deref(),
                expected,
                "{outcome}: {ci:?}"
            );
        }
    }

    /// Spec 69, criterion 4: `dash_status_line` renders each [`dash::DashStatus`] outcome to
    /// the EXACT text `rigger status` prints - `Absent` prints nothing (today's silent
    /// no-recorded-dash case), `Serving` prints the unchanged `dashboard: <url>` line, a
    /// `NotServing` with a known pid (a MATCHING marker proven dead) prints the truthful line
    /// naming that pid and both self-heal paths, and a `NotServing` with no pid (round 3: a
    /// mismatched-or-absent marker, the url's own port directly proven dead) prints the
    /// truthful line WITHOUT fabricating a pid - never a stale URL either way.
    #[test]
    fn dash_status_line_renders_each_outcome_to_its_exact_text() {
        assert_eq!(
            dash_status_line(&dash::DashStatus::Absent),
            None,
            "no recorded dash prints nothing"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::Serving("http://127.0.0.1:7420/".into())),
            Some("dashboard: http://127.0.0.1:7420/".to_string()),
            "a trusted URL prints exactly as before this criterion"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::NotServing { pid: Some(4242) }),
            Some(
                "dashboard: not serving (marker names dead pid 4242) - run 'rigger dash' or \
                 the next 'rigger run' restarts it"
                    .to_string()
            ),
            "a matching marker proven dead names the pid and both self-heal paths, never a \
             stale URL"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::NotServing { pid: None }),
            Some(
                "dashboard: not serving (recorded url is unreachable) - run 'rigger dash' or \
                 the next 'rigger run' restarts it"
                    .to_string()
            ),
            "a directly-proven-dead url with no matching marker names both self-heal paths \
             without fabricating a pid"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::Unresponsive {
                url: "http://127.0.0.1:7420/".into(),
                pid: Some(4242),
            }),
            Some(
                "dashboard: http://127.0.0.1:7420/ (pid 4242) did not answer within 750ms - \
                 busy, not dead"
                    .to_string()
            ),
            "a held port that did not answer in the window is busy, never reported dead"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::ProbeFailed {
                url: "http://127.0.0.1:7420/".into(),
                pid: Some(4242),
                error: "Too many open files (os error 24)".into(),
            }),
            Some(
                "dashboard: http://127.0.0.1:7420/ (pid 4242) could not be probed: Too many \
                 open files (os error 24) - unknown, not dead"
                    .to_string()
            ),
            "a probe that failed locally prints its error, never a busy or a dead dash"
        );
        assert_eq!(
            dash_status_line(&dash::DashStatus::Unhealthy {
                url: "http://127.0.0.1:7420/".into(),
                pid: None,
                words: "the record did not answer within 500 ms".into(),
            }),
            Some(
                "dashboard: http://127.0.0.1:7420/ answers that something is wrong: the record did \
                 not answer within 500 ms"
                    .to_string()
            ),
            "a dash that says something is wrong is there, and its words are printed"
        );
    }

    /// Spec 69, criterion 4's third clause ("`--json` carries the same truth"): the JSON
    /// sibling of the text-render test above, over the same [`dash::DashStatus`] outcomes.
    /// `Absent` appends nothing (round 2: this is what closes the "vacuously true" gap - before
    /// round 2, `--json` never even reached a computed [`dash::DashStatus`], so this branch and
    /// the informative ones below were indistinguishable).
    #[test]
    fn dash_status_json_renders_each_outcome_to_its_exact_shape() {
        assert_eq!(
            dash_status_json(&dash::DashStatus::Absent),
            None,
            "no recorded dash appends nothing to the --json array"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::Serving("http://127.0.0.1:7420/".into())),
            Some(serde_json::json!({
                "dashboard": {"status": "serving", "url": "http://127.0.0.1:7420/"}
            })),
            "a trusted URL carries its status and url"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::NotServing { pid: Some(4242) }),
            Some(serde_json::json!({
                "dashboard": {"status": "not_serving", "pid": 4242}
            })),
            "a matching marker proven dead carries its status and the dead pid, never a URL"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::NotServing { pid: None }),
            Some(serde_json::json!({
                "dashboard": {"status": "not_serving", "pid": null}
            })),
            "a directly-proven-dead url with no matching marker carries null, never a \
             fabricated pid"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::Unresponsive {
                url: "http://127.0.0.1:7420/".into(),
                pid: None,
            }),
            Some(serde_json::json!({
                "dashboard": {"status": "unresponsive", "url": "http://127.0.0.1:7420/", "pid": null}
            })),
            "a held port that did not answer in the window carries its url, never not_serving"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::ProbeFailed {
                url: "http://127.0.0.1:7420/".into(),
                pid: None,
                error: "Too many open files (os error 24)".into(),
            }),
            Some(serde_json::json!({
                "dashboard": {
                    "status": "probe_failed",
                    "url": "http://127.0.0.1:7420/",
                    "pid": null,
                    "error": "Too many open files (os error 24)"
                }
            })),
            "a probe that failed locally carries its url and its error, never not_serving"
        );
        assert_eq!(
            dash_status_json(&dash::DashStatus::Unhealthy {
                url: "http://127.0.0.1:7420/".into(),
                pid: None,
                words: "the record did not answer within 500 ms".into(),
            }),
            Some(serde_json::json!({
                "dashboard": {
                    "status": "unhealthy",
                    "url": "http://127.0.0.1:7420/",
                    "pid": null,
                    "words": "the record did not answer within 500 ms"
                }
            })),
            "a dash that says something is wrong carries its url and its words"
        );
    }

    /// A run not landed yet, in a repository with a remote.
    fn unlanded() -> Option<HandOver> {
        Some(HandOver::PullRequest)
    }

    /// The lines `rigger status` prints of the hand-over of the run of `events`, none without one.
    fn release_ready_lines(
        events: &[Event],
        run_branch: &str,
        base: &str,
        to_land: impl FnOnce() -> Option<HandOver>,
        questions: impl FnOnce() -> Option<Vec<rigger::questions::Asked>>,
    ) -> Vec<String> {
        let run = ledger::project(events).unwrap();
        let release = run.release_ready(run_branch, base, to_land, questions);
        release.map_or_else(Vec::new, |release| release.lines())
    }

    /// Spec 38, criterion 3 (the ready-to-release handoff): the exact lines the `rigger
    /// status` surface prints are non-empty and name the run branch, the release-target base,
    /// the integrated-unit count, and the PR command ONLY when the run is done; a run that is
    /// NOT done, and a done one whose work has landed (specs 206 and 311), surfaces no release-ready
    /// signal, and only of a done one is it asked whether it has. Proven over the one authority
    /// `cmd_status` prints, [`ledger::RunState::release_ready`] and [`ledger::ReleaseReady::lines`].
    ///
    /// Spec 82, criterion 1 (the status handoff is unique): the PR command is the two-command
    /// unique-head flow - the head derived from the run's OWN RunStarted (spec stem +
    /// run-short-id), never the literal run branch as `--head`.
    #[test]
    fn release_ready_lines_surface_only_on_a_done_run() {
        // A done run: one integrated unit, no failed deferred gate.
        let done = [
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"7ad52031-01f1-4d37-aa19-ad48090f84a5","spec":"specs/82-unique-pr-heads.md"}"#
                    .to_vec(),
            ),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u1"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"u1","commit":"abc"}"#.to_vec(),
            ),
        ];
        let lines = release_ready_lines(&done, RUN_BRANCH, DEFAULT_BASE_REF, unlanded, || None);
        assert!(
            !lines.is_empty(),
            "a done run surfaces the release-ready handoff"
        );
        let text = lines.join("\n");
        assert!(text.contains(RUN_BRANCH), "names the run branch: {text}");
        assert!(
            text.contains("1 unit"),
            "names the integrated-unit count: {text}"
        );
        // `origin/main` is stripped to the release-target branch in the PR command, and the
        // head is the per-run-unique `pr/<spec-stem>-<run-short-id>` branch - never the run
        // branch itself.
        let head = "pr/82-unique-pr-heads-7ad52031-01f";
        assert!(
            text.contains(&format!("git push origin {RUN_BRANCH}:{head}")),
            "names the push command: {text}"
        );
        assert!(
            text.contains(&format!("gh pr create --base main --head {head}")),
            "names the PR command: {text}"
        );
        assert!(
            !text.contains("--head rigger-run"),
            "the literal `--head <run_branch>` form must never appear: {text}"
        );

        // A run with a still-un-integrated unit surfaces NO release-ready signal.
        let running = [
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u1"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"u1","commit":"abc"}"#.to_vec(),
            ),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u2"}"#.to_vec()),
        ];
        let unasked = || panic!("an unfinished run is not asked whether it landed");
        assert!(
            release_ready_lines(&running, RUN_BRANCH, DEFAULT_BASE_REF, unasked, || None)
                .is_empty(),
            "an unfinished run surfaces no release-ready signal"
        );
        // Nor does a done one whose work has landed.
        let landed = release_ready_lines(&done, RUN_BRANCH, DEFAULT_BASE_REF, || None, || None);
        assert_eq!(landed, Vec::<String>::new());
    }

    #[test]
    fn status_and_dash_read_the_runs_persisted_base_not_a_re_resolution() {
        // The base-asymmetry fix (spec 38, criterion 3): a run started with an explicit
        // `--base` and NO `RIGGER_BASE` in the environment persists that base as `META_BASE`
        // on its RunStarted. `rigger status` and `rigger dash` run WITHOUT the run's `--base`
        // flag on their argv, so before this fix they re-resolved via `resolve_run_base(None,
        // env)` and named the WRONG default base for a `rigger run --base X` run. Now every
        // surface reads the ONE persisted base, so all of status/dash/print_run_state name the
        // base the run actually anchored on.

        // `rigger run --base release/2.0` with no `RIGGER_BASE` resolves to the flag base...
        let (flag_base, explicit) = resolve_run_base(Some("release/2.0"), None);
        assert_eq!(flag_base, "release/2.0");
        assert!(explicit, "an explicit --base is flagged explicit");

        // ...and that resolved base is stamped as `META_BASE` on the run's RunStarted, exactly
        // as `begin`/`ensure_started_pinned` now stamp it at mint. A done run follows.
        let events = [
            Event::new(
                runscope::TYPE_RUN_STARTED,
                br#"{"run":"r1","criteria":[]}"#.to_vec(),
            )
            .with_meta(runscope::META_RUN_ID, "r1")
            .with_meta(runscope::META_BASE, &flag_base),
            Event::new(ledger::TYPE_UNIT_STARTED, br#"{"id":"u1"}"#.to_vec()),
            Event::new(
                ledger::TYPE_UNIT_INTEGRATED,
                br#"{"id":"u1","commit":"abc"}"#.to_vec(),
            ),
        ];

        // The persisted base is read straight back from the log - the single authority.
        assert_eq!(
            runscope::current_run_base(&events).as_deref(),
            Some("release/2.0")
        );

        // The status/dash read pattern (persisted base, else the env/default fallback) names
        // the flag base even though the surface's own argv has no `--base` and the env is
        // empty here - the parity the fix restores...
        let status_base =
            runscope::current_run_base(&events).unwrap_or_else(|| resolve_run_base(None, None).0);
        assert_eq!(status_base, "release/2.0");

        // ...whereas the OLD asymmetric re-resolution (the defect) named the DEFAULT, not the
        // run's base - documenting exactly the wrong PR command the persisted base eliminates.
        assert_eq!(resolve_run_base(None, None).0, DEFAULT_BASE_REF);
        assert_ne!(status_base, DEFAULT_BASE_REF);

        // Every surface renders through `release_ready`, so the PR command names the run's
        // actual base - not `main` - while the head (unaffected by base) is this run's
        // per-run-unique `pr/<run-short-id>` branch (no spec was seeded, so the head degrades
        // to the run-short-id alone).
        let text =
            release_ready_lines(&events, RUN_BRANCH, &status_base, unlanded, || None).join("\n");
        assert!(
            text.contains("gh pr create --base release/2.0 --head pr/r1"),
            "the PR command targets the run's persisted base: {text}"
        );

        // A run started BEFORE base persistence carries no `META_BASE`, so a surface falls back
        // to the live env/default resolution - the legacy behavior is preserved untouched.
        let legacy = [Event::new(
            runscope::TYPE_RUN_STARTED,
            br#"{"run":"r0","criteria":[]}"#.to_vec(),
        )
        .with_meta(runscope::META_RUN_ID, "r0")];
        assert_eq!(runscope::current_run_base(&legacy), None);
    }

    /// `cmd_stats` rejects any positional argument with a clear error (it takes none),
    /// mirroring the strict-arity errors the other CLI commands raise.
    #[test]
    fn cmd_stats_rejects_extra_arguments() {
        let err = cmd_stats(&["unexpected".to_string()]).expect_err("stats takes no arguments");
        assert!(
            err.to_string().contains("stats: expected no arguments"),
            "the error must explain stats takes no arguments; got: {err}"
        );
    }

    /// On an absent `events.db` (a project that has never run) `cmd_stats` must print
    /// the clear "no runs yet" message and succeed, NOT create the db or panic. Run in
    /// a temp dir so the real project's `.rigger/` is untouched.
    #[test]
    // Mutates the process-global CWD (`set_current_dir` below). Shares the `cwd` serial
    // key with `shipped_workflows_load_and_validate` (which reads relative
    // paths) so the two never run concurrently: the restore guard prevents LEAKING a
    // changed CWD past this test, but only mutual exclusion prevents the other test from
    // OBSERVING the changed CWD mid-window.
    #[serial_test::serial(cwd)]
    fn cmd_stats_on_a_never_run_project_says_no_runs_and_creates_no_db() {
        let dir = tempfile::tempdir().unwrap();
        let prev = std::env::current_dir().unwrap();
        // current_dir is process-global; serialize against the other cwd-sensitive
        // path via a guard that always restores it even on a failed assertion.
        let _restore = CwdGuard(prev);
        std::env::set_current_dir(dir.path()).unwrap();

        cmd_stats(&[]).expect("stats on a never-run project must succeed");

        // The absent-db guard must run BEFORE Store::open, so no events.db is created.
        assert!(
            !dir.path().join(RIGGER_DIR).join("events.db").exists(),
            "stats on a never-run project must not create events.db"
        );
    }
}
