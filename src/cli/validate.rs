use super::*;
use std::time::{Duration, Instant};

/// Whether the tracked `.rigger/project.id` is present (and non-blank) for the project at
/// `root`, resolved relative to the git top-level (else `root`) - the same anchoring
/// [`project_identity_at`] uses. `false` means identity falls back to the volatile basename,
/// which `rigger validate` surfaces as a rename-orphans-history hazard. An error when git refuses
/// inside a repository ([`git_repo_at`]).
fn has_tracked_project_id(root: &Path) -> Result<bool, String> {
    let toplevel = git_repo_at(root)?;
    let base: &Path = if toplevel.is_empty() {
        root
    } else {
        Path::new(&toplevel)
    };
    Ok(read_project_id(base).is_some())
}

/// How long `rigger validate` waits on `claude auth status --json` for the login it reports.
const CLAUDE_LOGIN_BOUND: Duration = Duration::from_secs(5);

/// The `rigger validate` CLAUDE LOGIN report (spec 105, WHAT A PERSON SEES): the auth method the
/// one login reader ([`rigger::claude_auth::auth_method`]) reads from `host` within
/// [`CLAUDE_LOGIN_BOUND`], on stdout, whatever the method; when no report came, one warning on
/// stderr in its place. Neither changes the exit status.
fn print_claude_login(host: &rigger::claude_auth::SessionHost) {
    match rigger::claude_auth::auth_method(host, Instant::now() + CLAUDE_LOGIN_BOUND) {
        Some(method) => println!("claude login: {method}"),
        None => eprintln!(
            "warning: claude login: `claude auth status --json` gave no report within {} s \
             (claude is not on PATH, its status failed or gave no answer by the bound, or its \
             report is not one JSON object naming an authMethod string); a run launches `claude` \
             from PATH, logged in.",
            CLAUDE_LOGIN_BOUND.as_secs()
        ),
    }
}

/// The `rigger validate` SESSION HOST VERSION report: the version the one reader
/// ([`rigger::claude_version::read`]) reads from `host` within its bound, on stdout; below the
/// version the installed exec-form hooks need, the one too-old line `rigger run` refuses with
/// ([`rigger::claude_version::too_old`]) as a warning in its place; when it read no version, one
/// warning saying the read failed and why. None changes the exit status.
fn print_session_host_version(host: &rigger::claude_auth::SessionHost) {
    use rigger::claude_version::{read, too_old, READ_BOUND};
    match read(host, READ_BOUND) {
        Ok(version) => match too_old(host, version) {
            Some(line) => eprintln!("warning: {line}"),
            None => println!("session host version: {version}"),
        },
        Err(why) => eprintln!("warning: the session host version read failed: {why}"),
    }
}

/// The `rigger validate` model-drift advisory (spec 13b, unit 1): a stderr warning naming
/// each tier whose resolved model id re-pointed since the previous run and recommending the
/// drift-gated canary, or `None` when nothing drifted. Pure over the [`metrics::ModelDrift`]
/// so it is asserted without touching the filesystem (like [`format_stats`]); the caller
/// prints it without changing the exit status, exactly like the other validate advisories.
fn model_drift_advisory(drift: &metrics::ModelDrift) -> Option<String> {
    if !drift.changed() {
        return None;
    }
    // DRIFT SEVERITY (spec 61, c11): a drift where EVERY change is a same-base date-suffix
    // bump (the resolved id moved to a fresher snapshot, not a different model) is worded as
    // a low-urgency advisory rather than the mandate-style warning below - a real re-point
    // among the changes still gets the full warning, since one is enough to warrant it.
    if drift.snapshot_only() {
        let mut msg = String::from(
            "advisory: a tier's resolved model id moved to a newer snapshot since the previous \
             run (same model, a date-suffix bump):",
        );
        for c in &drift.changes {
            let alias = if c.alias.is_empty() {
                "(unnamed tier)"
            } else {
                c.alias.as_str()
            };
            msg.push_str(&format!("\n  - {alias}: {} -> {}", c.previous, c.current));
        }
        msg.push_str(
            "\nRun `rigger canary --if-model-changed` when convenient to re-measure - same \
             model, so there is no urgency.",
        );
        return Some(msg);
    }
    let mut msg = String::from(
        "warning: a tier's resolved model id changed since the previous run (a silent alias \
         re-point):",
    );
    for c in &drift.changes {
        let alias = if c.alias.is_empty() {
            "(unnamed tier)"
        } else {
            c.alias.as_str()
        };
        msg.push_str(&format!("\n  - {alias}: {} -> {}", c.previous, c.current));
    }
    msg.push_str(
        "\nRun `rigger canary --if-model-changed` to re-measure the review panel against the \
         seeded-defect corpus before trusting a run under the new model.",
    );
    Some(msg)
}

/// The `rigger validate` order-signature advisories (spec 71, VALIDATE DETECTS THE
/// SIGNATURE): one warning per affected stream naming the row count, the affected position
/// range, and [`watch::ORDER_SIGNATURE_REPAIR_DOC_REF`] - or an empty vec on a clean log. Pure
/// over already-detected signatures, mirroring [`model_drift_advisory`]'s split between
/// reading and formatting. Report-only like every validate advisory: printed to stderr, never
/// changing the exit status - repair stays a documented operator procedure, never a command
/// this binary performs (spec 71 Notes: fail-safe directions only).
fn order_signature_advisories(signatures: &[watch::OrderSignature]) -> Vec<String> {
    signatures
        .iter()
        .map(|s| {
            format!(
                "warning: stream {} has {} row(s) where position order and revision order \
                 disagree (positions {}..={}): a write likely landed in a revision hole a \
                 compaction opened. This is report-only - `rigger validate` never repairs it; \
                 see {} for the repair procedure.",
                s.stream,
                s.rows,
                s.first_position,
                s.last_position,
                watch::ORDER_SIGNATURE_REPAIR_DOC_REF
            )
        })
        .collect()
}

/// Read [`watch::OrderSignature`]s (spec 71) from the embedded `events.db` at `path`,
/// namespaced by `project`, scanning the FULL log in position order (mirrors
/// [`cmd_prime`]'s full-log read - the store defends its own order for every stream, not one
/// distinguished stream, so there is no narrower slice to scan). Returns an empty vec when
/// there is no store yet, like [`read_model_drift`]. Detection itself
/// ([`watch::order_signatures`]) is the SAME shared algorithm `rigger watch`'s own store-
/// integrity signal calls - one implementation, not two kept in sync by hand.
fn read_order_signatures(
    path: &str,
    project: &str,
) -> Result<Vec<watch::OrderSignature>, Box<dyn std::error::Error>> {
    let sel = store_selection(None, None)?;
    if sel.log_absent(path) {
        return Ok(Vec::new());
    }
    let backend = resolve_store(&sel, path)?;
    let store = Namespaced::new(backend.as_ref(), project);
    let events = store.read_all(0, Direction::Forward, &Filter::default())?;
    Ok(watch::order_signatures(&events))
}

pub(crate) fn cmd_validate(args: &[String]) -> Res {
    // The configuration judged is the project governing the caller in its own worktree
    // ([`project_in_tree`]), where an edit to the configuration is made before it lands. The run
    // store every advisory below reads is the one every reader reads ([`store_to_read_in`]).
    let site = Site::here();
    let project = project_in_tree(&site)?;
    let root = project.as_path();
    // Optional `<spec>` path (spec 18, Unit 4; spec 66, unit c3): emit heuristic spec-lint
    // advisories - shape (multi-behavior / sub-bullet-as-unit / over-long), ownership
    // (F1), open dispositions (F4), and hygiene (em dash) - each naming its criterion (when
    // tied to one) and field-guide class. These are ADVISORY - they never change the exit
    // status - so a badly-shaped or ownerless criterion is surfaced, not refused. Run
    // before config validation so a spec can be linted from a fresh checkout whose rigger
    // config is not yet valid; an unreadable spec path is still an input error (the lint is
    // heuristic, but "you named a spec that does not exist" is not). `spec_lint_advisories`
    // is the ONE combined lint surface (it internally reuses `spec_shape_advisories`),
    // never a second, parallel aggregation - and `spec_lint_warning_lines` above is the ONE
    // formatter this and the in-run call site (`load_criteria`, spec 66 criterion 4) share.
    if let Some(spec_path) = args.first() {
        let text = std::fs::read_to_string(spec_path)
            .map_err(|e| format!("read spec {spec_path}: {e}"))?;
        for line in spec_lint_warning_lines(spec_path, &text) {
            eprintln!("{line}");
        }
    }
    let config_store::LoadedConfig {
        config: cfg,
        gate_requirements,
    } = config_store::load_with_gate_requirements(&root.to_string_lossy())?;
    // The operator's helper copies are the definition every spawn carries, so a copy that cannot
    // be read or does not parse fails here, naming its file, as every spawning command would.
    hooks::resolved_helpers(root)?;
    // Static verdict-line lint (spec 18, unit 1): a gating adjudicator whose persona only
    // records its verdict via `rigger_emit` - never on its result output - is a guaranteed
    // stall, because the integration gate reads the result channel, not emitted events. This
    // is a HARD error (deterministic hang) that names the fix, so `rigger validate` refuses a
    // config that would silently ferment into an escalation loop.
    config::lint_gating_verdict_lines(&cfg)?;
    // Surface the running binary's version + build provenance (spec 18) so an agent driving
    // `rigger validate` can identify the exact binary - the same provenance the drift
    // advisory below uses to name which side is stale.
    println!("{}", version_line());
    println!(
        "config valid: {} agents, {} stages, {} gates",
        cfg.agents.len(),
        cfg.workflow.stages.len(),
        cfg.workflow.gates.len()
    );
    // The stamp line: the tip the code store describes, advanced to the operator checkout's head
    // first, and how many files the caller's tree differs from it by. A store that cannot be
    // opened is said, never a refusal: the config is what validate judges.
    match open_project_code_store(rigger_store::code::Mode::Read) {
        Ok(Some(opened)) => println!("{}", opened.line()),
        Ok(None) => {}
        Err(e) => eprintln!("warning: the code store cannot be opened: {e}"),
    }
    // NO UNGATED FAN-OUT TEMPLATE advisory (spec 103, criterion 2): warn when a fan-out
    // implement template declares no gates at all - the author-time half of the runtime
    // invariant `conductor::run` enforces once a spec actually decomposes against the
    // template (`conductor::assert_no_ungated_fanout_unit`). Non-fatal, like every other
    // advisory here: an author who deliberately wants an ungated fan-out stage still gets
    // one, just no longer by silent omission.
    for template in conductor::ungated_fan_out_templates(&cfg.workflow.stages) {
        eprintln!(
            "warning: fan-out template '{template}' declares no gates - every unit it \
             decomposes into will run ungated; add a `gates:` list to the template if this \
             is unintended"
        );
    }
    // Build-environment SURFACE: the declared `build.env`, each variable with its template, and
    // the build budget. A declaration the one check refuses already failed above
    // (`config::load`'s `Config::validate` refuses it before `cfg` could exist), so every line
    // names a variable a run exports; the formatting lives in the pure, unit-tested
    // `build_environment_report` below.
    //
    // Gate requirement SURFACE (spec 113): one line per declared gate, in gate-id order,
    // rendered from the resolution the load itself made - a missing requirement already
    // refused the load above, before any output, so every line names a resolved path and no
    // second lookup runs here.
    for line in build_environment_report(&cfg.workflow.build)
        .into_iter()
        .chain(gate_requirement_lines(&gate_requirements))
    {
        println!("{line}");
    }
    // The session host a run would start: its login and its version are read from the one host.
    let host = rigger::claude_auth::SessionHost::default();
    print_claude_login(&host);
    print_session_host_version(&host);
    // Non-fatal advisories (spec 05:55): surface config/install drift so it is seen,
    // not discovered by accident. Each is a stderr warning that never changes the exit
    // status - `rigger validate` still succeeds so long as the config itself is valid.
    for advisory in validate_advisories(root, cfg.workflow.defaults.grep_guard)? {
        eprintln!("{advisory}");
    }
    // Unbounded wall-clock advisory (spec 19c, unit 3): warn when a gating role's
    // `max_wall_clock` resolves to `0` (its own, or the default it inherits), so a hung gating
    // agent that is never swept - a silent stall - is visible at author time. Non-fatal like
    // the others; reuses the single `config::gating_agent_ids` authority the verdict-line lint
    // uses.
    if let Some(advisory) = config::unbounded_wall_clock_advisory(&cfg) {
        eprintln!("{advisory}");
    }
    // Built-in shadow advisories (spec 120): one warning per built-in instruction an operator
    // file replaces or switches off, read from the operator layer the load above already read
    // (`cfg.instructions`), so the directory is read no second time. Non-fatal like the others.
    for advisory in instructions::shadow_advisories(&cfg.instructions) {
        eprintln!("{advisory}");
    }
    // The store advisories read the run store every reader reads ([`store_to_read_in`]); below a
    // root that holds no `.rigger/` there is none to read, and the configuration alone is judged.
    if let Some((loc, selection)) = if_any(store_to_read_in(&site))? {
        store_advisories(&site, &loc, &selection, &cfg)?;
    }
    // Docs-drift GATE (spec 20, unit 2): the committed `using-rigger` skill and handbook
    // discipline chapter are generated by `rigger docs` from the same code facts this binary
    // runs on. When a source fact or a template changes, a fresh render diverges from the
    // committed copy - so re-render here and, UNLIKE the warning advisories above, FAIL
    // LOUDLY (a non-zero exit, surfaced by `main`) when the committed docs no longer match,
    // naming the drifted files and the `rigger docs` fix. This is what makes the discipline
    // STAY accurate rather than merely start accurate. Runs last so the config summary and the
    // soft advisories are still seen before the hard failure. Absent files are skipped, so an
    // operator project that never carries rigger's own committed docs still passes validate.
    if let Some(failure) = docs_drift_failure(root) {
        return Err(failure.into());
    }
    Ok(())
}

/// Every advisory `rigger validate` reads from the run store `loc` holds, selected by `selection`:
/// residue, model drift, order signatures, log bloat, footprint and the graph's rebuild notes.
fn store_advisories(
    site: &Site,
    loc: &StoreLocation,
    selection: &StoreSelection,
    cfg: &config::Config,
) -> Res {
    // Residue surfacing (spec 06, unit 6 / Gap 14d): report leftover scratch worktrees,
    // orphaned build caches, shadow stores, and dead `rigger/u/*` branches - with sizes -
    // so residue is seen before a disk fills. Warnings only; validate NEVER fails or
    // deletes anything (cleanup stays with the run-start sweeps and the run teardown).
    // A genuine store-SELECTION failure here (unreadable `.rigger/store.conn`, malformed
    // `workflow.yml`, invalid `store.backend`) SURFACES loudly - `?` fails validate - rather than
    // degrading to a wrong-store read that would misreport live worktrees/branches as residue
    // (d-u2rr-observer-selection-loud). The residue FINDINGS themselves stay warning-only below;
    // this only makes an inability to even resolve the run store loud, never silent.
    for advisory in residue_advisories(site, loc, selection, cfg)? {
        eprintln!("{advisory}");
    }
    // Model-drift advisory (spec 13b, unit 1): warn when a tier's resolved model id
    // re-pointed since the previous run and recommend `rigger canary --if-model-changed`.
    // A store-read failure just skips the advisory (never fails validate); git refusing inside a
    // repository fails it, as it does every advisory above.
    let identity = loc.identity_in(site)?;
    let (events_db, graph_db) = (loc.record(), loc.file("graph.db"));
    if let Ok(drift) = read_model_drift(&events_db, &identity) {
        if let Some(advisory) = model_drift_advisory(&drift) {
            eprintln!("{advisory}");
        }
    }
    // Order-signature advisory (spec 71, VALIDATE DETECTS THE SIGNATURE): warn when a
    // stream's position order and revision order disagree - the tail a write leaves when it
    // lands at a revision a compaction opened as a hole. Report-only, like every other
    // validate advisory: this NEVER repairs, reorders, or changes the exit status (fail-safe
    // direction only - the spec's repair stays a documented operator procedure, never a
    // command). A store-read failure just skips the advisory (never fails validate), exactly
    // like the model-drift advisory above.
    if let Ok(signatures) = read_order_signatures(&events_db, &identity) {
        for advisory in order_signature_advisories(&signatures) {
            eprintln!("{advisory}");
        }
    }
    // LOG BLOAT advisory: warn while the event log still holds a derived event and name `rigger
    // reset --derived`, the delete that removes it. Reads the store's own count
    // ([`Store::count_derived`]), the read the reset menu prints and the delete acts on. `None`
    // on a server-backed project (the delete is a mechanic of the sqlite store), on a project with no events.db yet, or on any read
    // failure; this never fails validate and never creates a store that does not already exist.
    if let Some(advisory) = bloat_advisory_for(&events_db, &identity) {
        eprintln!("{advisory}");
    }
    // FOOTPRINT ACCOUNTING (spec 77 criterion 6): rigger's total on-disk footprint by
    // category, ALWAYS printed (an honest surface, not conditional on anything crossing a
    // threshold), plus an advisory for any category whose dead share breaches the
    // threshold, naming the reclaiming command. A store-ACCESS-miss failure degrades to an
    // empty report (mirrors residue_advisories/read_run_units); only a genuine store-
    // SELECTION failure or git refusing inside a repository is worth surfacing, and either
    // already will be by the residue block above sharing the same read - so this stays a silent
    // skip, never a second error path for the identical cause.
    if let Ok((totals, advisories)) = footprint_report_for(loc, selection, cfg) {
        for line in totals {
            println!("{line}");
        }
        for advisory in advisories {
            eprintln!("{advisory}");
        }
    }
    // REBUILD OWED advisory (spec 101): a `graph.db` that owes its rebuild - folded under an older
    // fold rule - answers as it stands until `rigger setup` rebuilds it; validate says so, and
    // writes nothing to it. Validate alone then says how many events the file passed over, by
    // cause (spec 124, CATCH-UP LINES).
    if let Some(note) = graph_rebuild_owed_note(&graph_db, &identity) {
        eprintln!("{note}");
    }
    if let Some(note) = graph_passed_over_note(&graph_db, &identity) {
        eprintln!("{note}");
    }
    Ok(())
}

/// The build-environment lines `rigger validate` prints: one `build env: NAME=template` line
/// per variable the workflow's `build.env` declares, in name order, or `build env: none
/// declared` when it declares none; then the machine-wide build budget, ALWAYS:
/// `build.max_concurrent` gates every compiler invocation this loop runs (spec 65 unit 3). `0`
/// is the documented unlimited convention, reported in words rather
/// than a bare, easily-misread `0`.
///
/// Pure formatting over the declaration `Config::validate` already accepted, so it is
/// unit-tested without touching PATH or the filesystem.
fn build_environment_report(build: &config::BuildConfig) -> Vec<String> {
    let mut lines: Vec<String> = build
        .env
        .iter()
        .map(|(name, template)| format!("build env: {name}={template}"))
        .collect();
    if lines.is_empty() {
        lines.push("build env: none declared".to_string());
    }
    lines.push(format!(
        "build budget: {}",
        if build.max_concurrent == 0 {
            "unlimited".to_string()
        } else {
            build.max_concurrent.to_string()
        }
    ));
    lines
}

/// The `gate <id>:` lines `rigger validate` prints after its build budget line (spec 113):
/// one per declared gate, in the order the load's resolution holds them (gate-id order),
/// `gate <id>: requires nothing`, or each resolved entry as `<name> at <path>` joined by
/// `, `. Pure over that resolution, which holds resolved entries only, so no line can name
/// an unresolved requirement.
fn gate_requirement_lines(gates: &[GateRequirements]) -> Vec<String> {
    gates
        .iter()
        .map(|g| {
            let requires = if g.requires.is_empty() {
                "nothing".to_string()
            } else {
                g.requires
                    .iter()
                    .map(|r| format!("{} at {}", r.name, r.at.display()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!("gate {}: requires {requires}", g.gate)
        })
        .collect()
}

/// The non-fatal `rigger validate` advisories (spec 05:55), in report order:
///   (a) tracked `.rigger/` files carry uncommitted modifications;
///   (b) the checkout's `.claude/settings.json` lacks rigger's session hooks, or carries the
///       grep-guard `grep_guard` (the workflow's `defaults.grep_guard`) does not declare.
/// Both are warnings only - they are collected here and printed to stderr by the caller
/// without affecting the exit status; git refusing inside a repository is the error. Rooted at
/// `root` so the seam is testable against a temp dir without mutating the process-wide current
/// directory.
fn validate_advisories(root: &Path, grep_guard: bool) -> Result<Vec<String>, String> {
    let mut advisories = Vec::new();
    // Identity durability (spec 09): without a tracked project.id, identity is the volatile
    // directory basename, so a rename away orphans this project's run history. Warn (like
    // the other drift advisories) so it is seen before a rename loses the log.
    if !has_tracked_project_id(root)? {
        advisories.push(format!(
            "warning: no tracked {RIGGER_DIR}/{PROJECT_ID_FILE}; this project's identity falls \
             back to the directory basename, so renaming the checkout orphans its run history. \
             Run `rigger setup` (or `rigger init`) to mint a durable id, then commit it."
        ));
    }
    if let Some(dirty) = uncommitted_rigger_advisory(root) {
        advisories.push(dirty);
    }
    advisories.extend(session_hooks_advisory(root, grep_guard));
    // Spec 74, criterion 2: the missing-go-gitsemver-binary advisory (fires whenever
    // THIS binary's own embedded version carries the `+unversioned` marker, regardless
    // of cause) and the behind-the-tree advisory (fires when the checkout's freshly
    // re-derived version is genuinely ahead of it) are independent - both wired here,
    // never mutually exclusive in code even though in practice at most one condition
    // tends to hold at a time (an unversioned installed side already silences the
    // behind-the-tree comparison on its own, inside `behind_the_tree_message`).
    if let Some(advisory) = missing_gitsemver_binary_advisory(GITSEMVER_VERSION) {
        advisories.push(advisory);
    }
    if let Some(advisory) = behind_the_tree_advisory(root, GITSEMVER_VERSION, BUILD_PROVENANCE) {
        advisories.push(advisory);
    }
    Ok(advisories)
}

/// The LOG BLOAT advisory line, rendered from an already-read count of derived events
/// ([`Store::count_derived`]) - pure formatting, separate from the gathering in
/// [`bloat_advisory_for`]. `None` for a count of none; any other names what the log still holds
/// and `rigger reset --derived` - the one reading of a count, [`derived_events_held`], which the
/// reset menu's line asks too.
fn bloat_advisory(counted: usize) -> Option<String> {
    derived_events_held(counted).map(|held| {
        format!(
            "warning: the event log still holds {held}; run `rigger reset --derived` to delete \
             them."
        )
    })
}

/// Gather the LOG BLOAT advisory's input (spec 107): open the sqlite event log at `path` and
/// count the derived events `project`'s run stream holds ([`Store::count_derived`]), the read
/// the reset menu prints and the delete acts on, so the advisory never names a count `rigger
/// reset --derived` would not delete. `None`, never an error, on every reason there is nothing
/// to count: a server-backed project (the delete does not run there - see
/// [`cmd_reset`]), or a project with no `events.db` file YET - checked BEFORE opening anything,
/// because [`open_sqlite_store`] (like [`Store::open`] under it) creates a missing file, and a
/// read-only advisory must never have that side effect. Any read error after that point (a
/// malformed store, a lock) is likewise swallowed, exactly like the model-drift and
/// order-signature advisories above.
fn bloat_advisory_for(path: &str, project: &str) -> Option<String> {
    let sel = store_selection(None, None).ok()?;
    if !sel.is_sqlite() || sel.log_absent(path) {
        return None;
    }
    let store = open_sqlite_store(path).ok()?;
    let counted = store.count_derived(&run_stream_of(project)).ok()?;
    bloat_advisory(counted)
}

/// Whether commit `ancestor` is an ancestor of commit `descendant` in the git repository
/// rooted at `root`: `Some(true)`/`Some(false)` when git can decide, `None` when it cannot
/// (git unavailable, not a repo, or either id unresolvable - e.g. an operator project that
/// does not carry rigger's history). Uses `git merge-base --is-ancestor`, whose exit status
/// is 0 for an ancestor and 1 otherwise; any other status is treated as undecidable.
///
/// Spec 74, criterion 2 periphery finding: captures the child's stdout/stderr (`.output()`)
/// rather than inheriting the parent's (`.status()`), so an unresolvable `ancestor` - the
/// exact "does not carry rigger's history" case this doc comment already calls out as
/// normal and silently handled via `None` - never leaks git's own `fatal: Not a valid
/// object name ...` onto the CALLER's stderr. `behind_the_tree_advisory` (below) calls
/// this on every `rigger validate` invocation, so a leak would fire on nearly every
/// non-self-hosting target project; mirrors [`git_commit_distance`]'s already-correct `.output()` pattern immediately below.
fn git_is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> Option<bool> {
    let out = subprocess::git_in(root)
        .and_then(|mut git| {
            git.args(["merge-base", "--is-ancestor", ancestor, descendant])
                .output()
        })
        .ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Number of commits `descendant` carries beyond `ancestor` (`git rev-list --count
/// ancestor..descendant`), or `None` when git cannot decide (unavailable, not a repo, or
/// either id unresolvable - the same undecidable cases [`git_is_ancestor`] reports).
/// Meaningful only once the caller already knows `ancestor` truly is a (proper) ancestor
/// of `descendant`: this just counts, it never itself verifies order (spec 74, criterion
/// 2's commit-distance figure for the behind-the-tree advisory).
fn git_commit_distance(root: &Path, ancestor: &str, descendant: &str) -> Option<u64> {
    let out = subprocess::git_in(root)
        .and_then(|mut git| {
            git.args(["rev-list", "--count", &format!("{ancestor}..{descendant}")])
                .output()
        })
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

/// The missing-`go-gitsemver`-binary advisory (spec 74, criterion 2): whenever THIS
/// installed binary's own embedded version ([`GITSEMVER_VERSION`]) carries the
/// [`gitsemver::UNVERSIONED_SUFFIX`] marker - REGARDLESS OF CAUSE (the tool missing from
/// PATH at build time, the build not run inside a git checkout, or any other reason
/// [`gitsemver::derive_version`] fell back). One uniform advisory for every cause,
/// mirroring `derive_version`'s own one-uniform-fallback contract (see
/// `build/gitsemver.rs`'s module doc: the embedded marker itself cannot distinguish its
/// cause, so every cause folds into one signal - here too, into one advisory). `None`
/// when the version was genuinely derived.
fn missing_gitsemver_binary_advisory(installed_version: &str) -> Option<String> {
    if !installed_version.ends_with(gitsemver::UNVERSIONED_SUFFIX) {
        return None;
    }
    Some(format!(
        "warning: this rigger binary's version ({installed_version}) could not be derived by \
         go-gitsemver at build time (the tool may be missing from PATH, or the build did not \
         run inside a git checkout - the embedded marker cannot distinguish which). Install \
         go-gitsemver (github.com/MyCarrier-DevOps/go-gitsemver) and rebuild so future builds \
         report a real, comparable version instead of the crate's bare semver."
    ))
}

/// The pure "behind-the-tree" decision (spec 74, criterion 2): given the installed
/// binary's version, the checkout's freshly re-derived version, and how many commits (if
/// decidable) the checkout is ahead of the installed build, decide the advisory text.
/// `None` whenever there is nothing actionable: the two version strings already agree
/// (nothing that would change the derived order actually changed), either side carries
/// the `+unversioned` marker (derivation unavailable is a DIFFERENT condition, reported
/// separately by [`missing_gitsemver_binary_advisory`] - a string comparison against a
/// fallback marker would be meaningless noise here), the git order was undecidable, or
/// the checkout is not (or no longer) ahead. `commit_distance` is injected so this stays
/// pure and testable without a live repo.
fn behind_the_tree_message(
    installed_version: &str,
    checkout_version: &str,
    commit_distance: Option<u64>,
) -> Option<String> {
    if installed_version == checkout_version
        || installed_version.ends_with(gitsemver::UNVERSIONED_SUFFIX)
        || checkout_version.ends_with(gitsemver::UNVERSIONED_SUFFIX)
    {
        return None;
    }
    let distance = commit_distance?;
    if distance == 0 {
        return None;
    }
    Some(format!(
        "warning: this checkout's derived version ({checkout_version}) is {distance} commit(s) \
         ahead of the installed rigger binary's version ({installed_version}); rebuild rigger \
         so the binary matches the tree."
    ))
}

/// Gather the behind-the-tree advisory (spec 74, criterion 2) at `root`, given
/// `installed_version` and `installed_commit` (the composition root wires
/// [`GITSEMVER_VERSION`] and [`BUILD_PROVENANCE`] - the commit-determined identity, per the
/// spec's global constraint that stored provenance keeps the build hash as its identity
/// key). Re-derives the
/// CHECKOUT's current version through the SAME derivation seam criterion 1 embeds at
/// compile time ([`gitsemver::derive_version`], reused here rather than reimplemented -
/// a live, runtime invocation of `go-gitsemver`/git for VALIDATE's comparison
/// specifically, never for `rigger version`'s own compile-time-only self-report; see the
/// `mod gitsemver` doc comment above for why this is in-bounds). "Ahead" is decided by
/// real git ANCESTRY of `installed_commit` in `HEAD` (via [`git_is_ancestor`]) rather than a hand-rolled semver comparison: under
/// this project's Mainline config the derived order is monotonic with commit order along
/// one line of history, and ancestry is the more literal reading of the Problem
/// statement's own "behind the tree" framing, with no new dependency. Only when
/// `installed_commit` truly is a proper ancestor of `HEAD` is a distance even computed;
/// the actual decision is the pure [`behind_the_tree_message`].
fn behind_the_tree_advisory(
    root: &Path,
    installed_version: &str,
    installed_commit: &str,
) -> Option<String> {
    let checkout_version = gitsemver::derive_version("go-gitsemver", root);
    let distance = if git_is_ancestor(root, installed_commit, "HEAD") == Some(true) {
        git_commit_distance(root, installed_commit, "HEAD")
    } else {
        None
    };
    behind_the_tree_message(installed_version, &checkout_version, distance)
}

/// The warnings on the checkout's `.claude/settings.json`, in order: one when it lacks any of
/// the session settings `rigger setup` installs (the prime hook and the status line, and the
/// grep-guard when `grep_guard`, the workflow's `defaults.grep_guard`, declares it), one when
/// it carries the grep-guard the workflow does not declare, and one when it lacks the message hook
/// ([`rigger::hooks::install_tell_hook`]). A headless spawn gets its settings
/// from the host, but the operator's own interactive session reads them from here.
fn session_hooks_advisory(root: &Path, grep_guard: bool) -> Vec<String> {
    let settings = std::fs::read(root.join(".claude").join("settings.json")).unwrap_or_default();
    let mut advisories = Vec::new();
    if !rigger::hooks::carries_session_settings(&settings, grep_guard) {
        advisories.push(if grep_guard {
            "warning: .claude/settings.json does not carry rigger's session hooks (the \
             SessionStart prime hook, the PreToolUse grep-guard and the status line), so an \
             interactive session in this checkout starts unprimed and without the graph-first \
             lookup guard. Run `rigger setup` to install them."
        } else {
            "warning: .claude/settings.json does not carry rigger's session hooks (the \
             SessionStart prime hook and the status line), so an interactive session in this \
             checkout starts unprimed. Run `rigger setup` to install them."
        });
    }
    if !grep_guard && rigger::hooks::carries_grep_guard(&settings) {
        advisories.push(
            "warning: .claude/settings.json carries the PreToolUse grep-guard, which the \
             workflow does not declare (`defaults.grep_guard` is not true), so it still denies a \
             grep in an interactive session in this checkout. Run `rigger setup` to remove it.",
        );
    }
    if !rigger::hooks::carries_tell_hook(&settings) {
        advisories.push(
            "warning: .claude/settings.json does not carry rigger's message hook (`rigger hook \
             tell` before every tool call), so an interactive session in this checkout is not given \
             what the project's other orchestrators send with `rigger say`. Run `rigger setup` to \
             install it.",
        );
    }
    advisories.into_iter().map(str::to_string).collect()
}

/// Advisory naming the tracked `.rigger/` files that carry uncommitted modifications, or
/// `None` when the tracked `.rigger/` tree is clean (or the project is not a git repo, or
/// git is unavailable - in which case there is nothing to flag). Runs `git status
/// --porcelain -- .rigger` rooted at `root` and folds its output through the pure
/// [`dirty_tracked_paths`] seam.
fn uncommitted_rigger_advisory(root: &Path) -> Option<String> {
    let out = subprocess::git_in(root)
        .and_then(|mut git| {
            git.args(["status", "--porcelain", "--", RIGGER_DIR])
                .output()
        })
        .ok()?;
    if !out.status.success() {
        return None; // not a git repo / git absent: nothing to flag
    }
    let porcelain = String::from_utf8_lossy(&out.stdout);
    let dirty = dirty_tracked_paths(&porcelain);
    if dirty.is_empty() {
        return None;
    }
    let mut msg = String::from("warning: tracked .rigger/ files have uncommitted modifications:");
    for path in &dirty {
        msg.push_str("\n  - ");
        msg.push_str(path);
    }
    msg.push_str("\nCommit or discard them so a run starts from a clean, reproducible state.");
    Some(msg)
}

/// Given `git status --porcelain` output already scoped to `.rigger/`, return the paths
/// of TRACKED files with uncommitted modifications. Untracked (`??`) and ignored (`!!`)
/// entries are excluded - the criterion flags TRACKED files, and a machine-local
/// untracked/ignored file (e.g. `.rigger/events.db`, `.rigger/graph.db`) is not a drift the
/// operator must commit. A porcelain line is `XY <path>` (two status columns, a space,
/// then the path); rename entries (`R  old -> new`) are reported verbatim.
fn dirty_tracked_paths(porcelain: &str) -> Vec<String> {
    porcelain
        .lines()
        .filter_map(|line| {
            // A well-formed porcelain line is at least "XY " followed by the path.
            if line.len() < 4 {
                return None;
            }
            let status = &line[..2];
            if status == "??" || status == "!!" {
                return None; // untracked or ignored: not a tracked modification
            }
            Some(line[3..].to_string())
        })
        .collect()
}

/// The stderr advisory (spec 06:60) naming the run's residue, or empty when nothing is
/// leftover. Reuses the two impure seams a courier uses - the run store (for the LIVE
/// unit set) and git (for local `rigger/u/*` branches) - then folds the pure
/// [`scan_residue`]. Anchored at `root`'s owning store so the scanned scratch root is the
/// SAME `<repo>/.rigger/tmp` the run uses; the path is resolved WITHOUT creating it, so
/// validate stays read-only.
fn residue_advisories(
    site: &Site,
    loc: &StoreLocation,
    selection: &StoreSelection,
    cfg: &config::Config,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    // The repo whose `<repo>/.rigger/tmp` the run uses: the resolved store's owning root (spec 77
    // criterion 6: the SAME one [`footprint_report_for`] resolves its own scratch root from).
    // Keeps the scanned scratch root aligned with the run's actual one.
    let repo = loc.repo_root();
    let scratch = PathBuf::from(rigger::worktree::scratch_root_path_from_env(
        &repo,
        &cfg.workflow.defaults.workdir,
    ));
    // A genuine store-SELECTION failure (unreadable secret file / malformed config / invalid
    // backend) SURFACES here rather than silently reading the wrong store - which, folding zero live
    // units, would misreport every LIVE `rigger/u/*` worktree/branch as removable residue
    // (d-u2rr-observer-selection-loud). The benign no-run/no-store and store-access-miss cases still
    // yield an empty live set inside `read_run_units`, so an unconfigured or never-run project scans
    // cleanly.
    let run_units = read_run_units(loc, selection)?;
    let slugs = live_slugs(&run_units.live_branches);
    let local_branches = rigger::worktree::unit_branches(Path::new(&repo));
    let mut report = scan_residue(
        &scratch,
        &slugs,
        &run_units.dead_slugs,
        &local_branches,
        &run_units.live_branches,
    );
    // Every ref rigger holds aside, a kept tree or one set aside, live or not: only a person
    // or the run-start reaper removes one. Outside any repository no ref is held, so none is read
    // (the site's own discovery answers where `repo` lies, and git refusing inside a repository
    // fails validate, as the identity read below does). A read inside one that fails lists none
    // and says so on its own line, naming git's error, so an empty list is never read as none held.
    let unread = if site.toplevel_of(Path::new(&repo))?.is_empty() {
        None
    } else {
        match rigger::worktree::held_refs(&repo) {
            Ok(held) => {
                report.held = held;
                None
            }
            Err(e) => Some(held_refs_unread(&e.0)),
        }
    };
    let mut advisories = format_residue(&report);
    advisories.extend(unread);
    // Leaked-process advisory (spec 23, unit 2): any process still rooted under the SAME
    // resolved scratch root, warning-only like the residue block above. Reuses the `scratch`
    // path already resolved here and the shared scan authority - no second resolver, no second
    // scan - so a process left holding a now-deleted (or soon-to-be-removed) scratch dir is
    // visible even when no teardown is running.
    advisories.extend(leaked_process_advisories(&scratch));
    Ok(advisories)
}

/// The advisory `rigger validate` gives when the refs rigger holds aside cannot be read: one line
/// naming `error`, the read's own failure, its lines joined.
fn held_refs_unread(error: &str) -> String {
    format!(
        "warning: the refs rigger holds aside could not be read, so none are listed: {}",
        rigger::wave::normalize_ws(error)
    )
}

/// The warning-only `rigger validate` advisories (spec 23, unit 2) naming every process still
/// rooted under the scratch root: a leak the teardown reap missed, or a process left running
/// while no teardown is active. ONE advisory per process, each naming its pid and executable,
/// never its arguments, which can hold a secret, so an operator can see and reclaim it -
/// surfaced only, like the residue block, never a hard failure and never a kill (the teardown
/// reaps, such as `Worktree::remove`'s, are the only kill). Empty when nothing is rooted there; and because the shared scan authority
/// ([`rigger::reap::processes_rooted_under`] - the SAME one the teardown reap consumes) returns
/// empty where the dir is absent or the process interface cannot read the OS, this is a
/// graceful no-op (empty, never an error) on such an OS too.
fn leaked_process_advisories(scratch_root: &Path) -> Vec<String> {
    rigger::reap::processes_rooted_under(scratch_root)
        .into_iter()
        .map(|(pid, program)| {
            let named = if program.is_empty() {
                format!("pid {pid}")
            } else {
                format!("pid {pid} ({program})")
            };
            format!(
                "warning: process rooted under the scratch root (surfaced only - validate \
                 never reaps it): {named} - its cwd is under {}; it outlives a dir rigger owns \
                 until the next teardown or run start reaps it.",
                scratch_root.display()
            )
        })
        .collect()
}

/// The CURRENT run's unit liveness, read from the run store the SAME way the couriers do
/// (walk UP to the owning store, scope by its identity). No store (a project that never
/// ran) means no live units, so every scratch worktree and `rigger/u/*` branch reads as
/// residue.
///
/// This reads the DURABLE real run stream, so it resolves WHICH backend through the one
/// authority ([`store_selection`]) exactly as every other real-run-stream read does
/// (`dash_read_run`, `canary_stats_lines`, `read_model_drift`): a project configured for the
/// server backend reads the SERVER's run (spec 48 criterion 1, "a command invoked in a project
/// configured for the server-backed store resolves that store"), never a stale local sqlite
/// file. It is NOT local-by-construction like the isolated replay store, so it must not pin
/// [`StoreSelection::Sqlite`].
///
/// A genuine selection FAILURE off a PRESENT source - an unreadable `.rigger/store.conn`, an
/// unreadable/malformed `workflow.yml`, an invalid `store.backend`, or the server selected with no
/// resolvable connection string - SURFACES as an `Err` here (propagated with `?`), never a silent
/// degrade to the local sqlite default: reading the wrong (empty local) store would fold zero live
/// units and misreport every LIVE `rigger/u/<slug>` worktree/branch as residue (via
/// [`residue_advisories`], spec 06 line 60) - the exact silent-wrong-store fracture spec 48's one
/// resolution authority and spec 19c's loud-failure-surfacing forbid (d-u2rr-observer-selection-loud).
/// Only the BENIGN "no run ever happened / nothing selected" cases degrade to `Ok(RunUnits::default())`
/// (no live units): a sqlite selection whose local store was never created, and a store that resolves
/// but cannot be opened or read (e.g. an unreachable configured server) - a store-ACCESS miss, distinct
/// from a selection FAILURE.
fn read_run_units(
    loc: &StoreLocation,
    selection: &StoreSelection,
) -> Result<RunUnits, Box<dyn std::error::Error>> {
    Ok(read_run_units_or_why(loc, selection)?.unwrap_or_default())
}

/// [`read_run_units`] without its best-effort degrade: a store-ACCESS miss comes back as the
/// inner `Err`, naming why, instead of as an empty live set. A caller that DELETES what it
/// judges dead (`rigger reset --build-cache`, gap 96) must fail closed on it - "cannot tell which
/// units are live" is never "no unit is live". A project whose store was never created still
/// reads as no live units: nothing ever ran there.
fn read_run_units_or_why(
    loc: &StoreLocation,
    sel: &StoreSelection,
) -> Result<Result<RunUnits, String>, Box<dyn std::error::Error>> {
    // The store `loc` is the one every reader resolves ([`store_to_read_in`]): for sqlite a local
    // file whose absence means no run ever happened => no live units; for the server backend the
    // shared [`server_store_location`], identity bound to the main repo root.
    if sel.log_absent(&loc.record()) {
        return Ok(Ok(RunUnits::default()));
    }
    // A store-ACCESS miss (an unreachable configured server, a corrupt local log) degrades to no
    // live units - best-effort, distinct from the selection FAILURE surfaced above: the store WAS
    // resolved, it just cannot be reached, so the residue scan stays warning-only rather than
    // failing validate on a transient outage.
    let backend = match resolve_store(sel, &loc.record()) {
        Ok(backend) => backend,
        Err(e) => return Ok(Err(format!("the run log cannot be opened: {e}"))),
    };
    let store = Namespaced::new(backend.as_ref(), &loc.identity()?);
    Ok(
        runscope::read::read_own_run(&store, conductor::STREAM, &clone_stamp(loc))
            .map(|own| current_run_units(&own))
            .map_err(|e| format!("the run log cannot be read: {e}")),
    )
}

/// `rigger validate`'s unconditional FOOTPRINT report (spec 77 criterion 6): one line per
/// category naming its total size, ALWAYS printed - like [`build_environment_report`]'s
/// HONEST SURFACES - so an operator sees every category that exists even when none has
/// crossed the advisory threshold below. Pure formatting over already-measured categories.
fn footprint_report_lines(categories: &[FootprintCategory]) -> Vec<String> {
    categories
        .iter()
        .map(|c| format!("footprint: {} {}", c.name, human_size(c.total_bytes)))
        .collect()
}

/// `rigger validate`'s two FOOTPRINT ACCOUNTING output streams (spec 77 criterion 6): the
/// unconditional per-category totals (stdout) and the dead-share advisories (stderr).
/// Resolves the SAME repo/scratch-root/liveness inputs [`residue_advisories`] does, via the
/// SAME shared authorities (the store's owning root, [`rigger::worktree::scratch_root_path_from_env`],
/// [`read_run_units`]) - never a second, independently-derived notion of what is live. A
/// store-ACCESS miss (no run ever happened) degrades to an empty live set, exactly like
/// `residue_advisories`, so an unconfigured or never-run project still gets a footprint
/// report; a genuine store-SELECTION failure surfaces as `Err` (propagated with `?`),
/// never a silent wrong-store read.
fn footprint_report_for(
    loc: &StoreLocation,
    selection: &StoreSelection,
    cfg: &config::Config,
) -> Result<(Vec<String>, Vec<String>), Box<dyn std::error::Error>> {
    let (categories, _liveness_unknown) =
        measure_footprint(loc, selection, &cfg.workflow.defaults.workdir)?;
    Ok((
        footprint_report_lines(&categories),
        footprint_advisories(&categories),
    ))
}

/// Rigger's footprint by category, measured over the store `loc` with the scratch root `workdir`
/// configures - the ONE measurement both `rigger validate`'s report and `rigger reset
/// --build-cache`'s reclaim read (gap 96), so the verb reclaims exactly what the advisory
/// calls dead. See [`footprint_report_for`] for how each input resolves. The second value is
/// `Some(why)` when the run log could not be read: the liveness-dependent classes were then
/// measured against an EMPTY live set, which an advisory may report but a reclaim must never act
/// on ([`read_run_units_or_why`]).
pub(super) fn measure_footprint(
    loc: &StoreLocation,
    selection: &StoreSelection,
    workdir: &str,
) -> Result<(Vec<FootprintCategory>, Option<String>), Box<dyn std::error::Error>> {
    let repo = loc.repo_root();
    let scratch = PathBuf::from(rigger::worktree::scratch_root_path_from_env(&repo, workdir));
    let (run_units, liveness_unknown) = match read_run_units_or_why(loc, selection)? {
        Ok(units) => (units, None),
        Err(why) => (RunUnits::default(), Some(why)),
    };
    let slugs = live_slugs(&run_units.live_branches);
    let categories = footprint_report(
        loc,
        &scratch,
        &slugs,
        &run_units.dead_slugs,
        run_units.current_run_scratch_leaf.as_deref(),
        &run_units.live_spawn_leaf_names,
        &super::critique::LiveCritiques::in_store(
            loc,
            selection,
            &scratch.to_string_lossy(),
            std::time::SystemTime::now(),
        ),
    );
    Ok((categories, liveness_unknown))
}

/// How `rigger docs` answers an argument it does not take: the one accepted form, printed
/// on stderr before the exit [`DOCS_USAGE_EXIT_CODE`] refuses with.
const DOCS_USAGE: &str = "usage: rigger docs [--check]";

/// The exit code `rigger docs` refuses an unknown argument with, before rendering anything:
/// a usage error, apart from the 1 a `--check` that found drift exits with.
const DOCS_USAGE_EXIT_CODE: i32 = 2;

/// `rigger docs` renders the operating discipline from the code the binary runs on into
/// its committed outputs - every registry skill plus every handbook page in
/// [`HANDBOOK_PAGES`] - so the discipline stays in lock-step with behavior instead of
/// drifting from it. Re-run it after changing a source fact or a template and commit the
/// result; `rigger validate` (spec 20, unit 2; spec 68, criterion 1; spec 66, criterion 2)
/// fails loudly if a committed copy drifts from a fresh render.
///
/// `rigger docs --check` renders the same outputs in memory and writes nothing: it prints
/// `fresh <path>` or `drifted <path>` for each output on disk ([`docs_freshness`]) and exits
/// 1 when any drifted - the check the docs pre-commit hook runs. Any other argument is
/// refused with [`DOCS_USAGE_EXIT_CODE`] before anything is rendered.
///
/// Both answer for the project governing the caller in its own worktree ([`project_in_tree`]), so
/// from a subdirectory they render and check that project's outputs as at its root, and each
/// output is named relative to that root.
pub(crate) fn cmd_docs(args: &[String]) -> Res {
    match args {
        [] => {
            let root = project_in_tree(&Site::here())?;
            for path in write_docs(&root)? {
                let rel = path.strip_prefix(&root).unwrap_or(&path);
                println!("rendered ./{}", rel.display());
            }
            Ok(())
        }
        [flag] if flag == "--check" => check_docs(&project_in_tree(&Site::here())?),
        _ => {
            eprintln!(
                "rigger: docs does not take {}; {DOCS_USAGE}",
                args.join(" ")
            );
            std::process::exit(DOCS_USAGE_EXIT_CODE);
        }
    }
}

/// `rigger docs --check` under `root`: print `fresh <path>` or `drifted <path>` for each
/// output [`docs_freshness`] reports, and fail naming the drifted count and the fix when any
/// drifted.
fn check_docs(root: &Path) -> Res {
    let report = docs_freshness(root);
    for (rel, drifted) in &report {
        let verdict = if *drifted { "drifted" } else { "fresh" };
        println!("{verdict} {rel}");
    }
    let drifted = report.iter().filter(|(_, drifted)| *drifted).count();
    if drifted > 0 {
        return Err(format!(
            "{drifted} rendered docs output(s) differ from a fresh render; run `rigger docs` \
             and commit the result"
        )
        .into());
    }
    Ok(())
}

/// Every rendered output that EXISTS under `root`, as its root-relative path and whether its
/// bytes DRIFTED from a fresh render (`true`) or match it byte for byte (`false`), in
/// [`rendered_docs`] order (registry order, then
/// [`HANDBOOK_PAGES`] order). An ABSENT (or unreadable) output is skipped - these are
/// rigger's OWN committed docs, and an operator project never carries them, so their
/// absence is not drift (nothing installed, nothing to drift). Byte comparison (not
/// `read_to_string`): a committed file corrupted to non-UTF-8 is genuinely drifted, and
/// comparing bytes catches it rather than silently skipping it. Renders through the ONE
/// list [`write_docs`] writes, so the check and the write can never disagree on what "the
/// docs" are. Rooted at `root` so the seam is testable against a temp dir without touching
/// the cwd.
fn docs_freshness(root: &Path) -> Vec<(String, bool)> {
    rendered_docs()
        .into_iter()
        .filter_map(|(rel, fresh)| {
            let bytes = std::fs::read(root.join(&rel)).ok()?;
            Some((rel, bytes != fresh.as_bytes()))
        })
        .collect()
}

/// The committed discipline outputs under `root` that have DRIFTED from a fresh render of
/// the current code-derived context (spec 20, unit 2; spec 68, criterion 1: the docs-drift
/// gate covers EVERY registry entry; spec 66, criterion 2: AND every [`HANDBOOK_PAGES`]
/// entry): the [`docs_freshness`] verdicts that drifted, joined to `root`, in its order.
fn docs_drift(root: &Path) -> Vec<std::path::PathBuf> {
    docs_freshness(root)
        .into_iter()
        .filter(|(_, drifted)| *drifted)
        .map(|(rel, _)| root.join(rel))
        .collect()
}

/// The `rigger validate` docs-drift FAILURE (spec 20, unit 2; spec 68, criterion 1): when a
/// committed discipline output has drifted from a fresh render, a single loud message
/// naming EVERY drifted file and the one-command fix, or `None` when the committed docs
/// are in sync (or absent). Unlike the warning advisories, the caller surfaces this as a
/// HARD, non-zero exit - a changed const/template/hand-edit is a definition drift that
/// must be regenerated, not a soft nudge - so the discipline STAYS in lock-step with the
/// code the binary runs on.
fn docs_drift_failure(root: &Path) -> Option<String> {
    let drifted = docs_drift(root);
    if drifted.is_empty() {
        return None;
    }
    let names = drifted
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "the committed rigger skill/discipline docs have drifted from a fresh render \
         ({names}): a source fact or template changed but the committed copy was not \
         regenerated, so the discipline no longer matches the code it describes. Run \
         `rigger docs` and commit the result so they are in lock-step again."
    ))
}

/// `rigger instructions` - print the instruction layers every spawned agent is held to: each
/// built-in (the law, the working discipline and the communication discipline) with its state -
/// in force, replaced or switched off by a same-named operator file - then the other operator
/// files in the governing project's `.rigger/instructions/`, read at that project even from a
/// subdirectory, a nested worktree or a gate's store fence ([`project_instruction_layer`]). In a
/// repository that is the main checkout's layer: a run reads its definition from its item's
/// tree, where an edit reaches it once committed onto the item and a live run takes it with
/// `--rebase-definition`.
pub(crate) fn cmd_instructions(_args: &[String]) -> Res {
    let (_, ops) = project_instruction_layer()?;
    print!("{}", instructions::render(&ops));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// THE LIVE UNITS ARE THIS CLONE'S: over a record on which another clone started its run since,
    /// what `rigger validate` calls residue and `rigger reset --build-cache` reclaims is judged
    /// against the units of this clone's own run, and against none for a clone that started none.
    #[test]
    fn the_live_units_are_those_of_this_clones_own_run() {
        use rigger::eventstore::{EventStore, ExpectedRevision};
        let started = |stamp: &Stamp, run: &str, unit: &str| {
            let body = format!(r#"{{"id":"{unit}","branch":"rigger/u/{unit}"}}"#);
            let started = crate::test_support::ev("UnitStarted", &body);
            [crate::test_support::run_started(run, &[]), started]
                .map(|event| stamp.of_run(run, &[]).mark(event))
        };
        for (ours_ran, live) in [(true, &["rigger/u/u1"][..]), (false, &[])] {
            let project = tempfile::tempdir().unwrap();
            let dir = project.path().join(RIGGER_DIR);
            std::fs::create_dir_all(&dir).unwrap();
            let loc = StoreLocation::at(dir);
            let theirs = Stamp::of_clone("/work/theirs", "their-host", None);
            let mut record = Vec::new();
            if ours_ran {
                record.extend(started(&clone_stamp(&loc), "ours", "u1"));
            }
            record.extend(started(&theirs, "theirs", "u2"));
            let backend = Store::open(&loc.file("events.db")).unwrap();
            Namespaced::new(&backend, &loc.identity().unwrap())
                .append(conductor::STREAM, ExpectedRevision::Any, &record)
                .unwrap();

            let units = read_run_units(&loc, &StoreSelection::Sqlite).unwrap();

            let live: std::collections::HashSet<String> =
                live.iter().map(|branch| branch.to_string()).collect();
            assert_eq!(units.live_branches, live, "this clone ran: {ours_ran}");
        }
    }
    use crate::test_support::git_ok_with_identity;
    use crate::test_support::git_out;
    use crate::test_support::tool_available;
    use crate::test_support::trimmed_stdout;
    use crate::test_support::{build_declaring, DECLARED_BJL};
    use rigger::gate::ResolvedRequirement;
    use std::process::Command;

    /// Spec 20, unit 2 (the drift seam, at the unit level); spec 68, criterion 1 (the gate
    /// covers EVERY registry entry): `docs_drift` flags a committed output whose bytes
    /// differ from a fresh render, is SILENT when the committed copies are in sync, and
    /// SKIPS an absent file (an operator project that never carries rigger's own committed
    /// docs must not be flagged). Proven against a temp root so it needs no cwd.
    #[test]
    fn docs_drift_flags_a_changed_file_and_skips_absent_or_in_sync_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let skill_path = root.join(skill_source_rel("using-rigger"));
        let other_skill_path = root.join(skill_source_rel("planning-a-spec"));
        let handbook_path = root.join(HANDBOOK_DISCIPLINE_REL);

        // Absent (nothing rendered yet) -> no drift, no failure: these are rigger's OWN docs,
        // which an operator project never carries, so their absence must not fail validate.
        assert!(
            docs_drift(root).is_empty(),
            "absent committed docs are not drift"
        );
        assert!(docs_drift_failure(root).is_none());

        // Rendered from code -> in sync -> still no drift.
        write_docs(root).unwrap();
        assert!(
            docs_drift(root).is_empty(),
            "freshly rendered docs must be in sync with a fresh render"
        );
        assert!(docs_drift_failure(root).is_none());

        // Hand-edit the using-rigger skill the render would never produce -> ONLY that
        // skill drifts (planning-a-spec stays in sync), and the failure names it plus the
        // `rigger docs` fix.
        std::fs::write(&skill_path, "hand-edited, not a render\n").unwrap();
        assert_eq!(
            docs_drift(root),
            vec![skill_path.clone()],
            "only the changed committed file is flagged"
        );
        let failure = docs_drift_failure(root).expect("a drifted skill must produce a failure");
        assert!(
            failure.contains(skill_source_rel("using-rigger").as_str())
                && failure.contains("rigger docs"),
            "the drift failure must name the drifted file and the `rigger docs` fix; got: {failure}"
        );

        // Drift the OTHER registry skill too -> both are reported, in registry order.
        std::fs::write(&other_skill_path, "hand-edited, not a render\n").unwrap();
        assert_eq!(
            docs_drift(root),
            vec![skill_path.clone(), other_skill_path.clone()],
            "both drifted skills are flagged, in registry order"
        );

        // Drift the handbook too -> it reports next, after every registry skill.
        std::fs::write(&handbook_path, "hand-edited handbook, not a render\n").unwrap();
        assert_eq!(
            docs_drift(root),
            vec![
                skill_path.clone(),
                other_skill_path.clone(),
                handbook_path.clone()
            ]
        );

        // Drift the SECOND handbook page (spec 66, criterion 2) too -> it reports LAST,
        // after every registry skill and the first handbook page - proving the drift gate
        // holds over the planning field guide the same way it holds over using-rigger.md.
        let guide_path = root.join(PLANNING_FIELD_GUIDE_REL);
        std::fs::write(&guide_path, "hand-edited guide, not a render\n").unwrap();
        assert_eq!(
            docs_drift(root),
            vec![skill_path, other_skill_path, handbook_path, guide_path]
        );
    }

    /// Spec 66, criterion 2 (the handbook-page-renders criterion, stated exactly as
    /// written): `rigger docs` writes the planning field guide handbook page,
    /// `authoring-loops.md` links to it, and the docs-drift gate holds over both. The
    /// render/write half is proven against a temp root (mirroring
    /// [`write_docs_writes_every_registry_skill_plus_the_handbook`]); the link and the
    /// drift-gate-holds halves are proven against the REAL committed repo tree, so a
    /// dropped link or a hand-edit that skips `rigger docs` fails `cargo test`, not only a
    /// live `rigger validate`.
    #[test]
    fn planning_field_guide_page_renders_and_is_linked_from_authoring_loops() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));

        // `rigger docs` writes the planning field guide handbook page.
        let dir = tempfile::tempdir().unwrap();
        let written = write_docs(dir.path()).unwrap();
        assert!(written.contains(&dir.path().join(PLANNING_FIELD_GUIDE_REL)));
        let rendered = std::fs::read_to_string(dir.path().join(PLANNING_FIELD_GUIDE_REL))
            .expect("write_docs must create the planning field guide page");
        assert_eq!(rendered, rigger::docs::PLANNING_FIELD_GUIDE_BODY);
        assert!(rendered.contains("F1 - Duplicated or ambiguously-owned units"));

        // `authoring-loops.md` links to it.
        let authoring_loops =
            std::fs::read_to_string(manifest.join("docs/handbook/authoring-loops.md"))
                .expect("authoring-loops.md must be readable from the committed tree");
        assert!(
            authoring_loops.contains("planning-field-guide.md"),
            "authoring-loops.md must link to the planning field guide handbook page"
        );

        // The docs-drift gate holds over both, against the REAL committed tree (not a
        // synthetic fixture): the committed guide page (and every other registry/handbook
        // output) is in sync with a fresh render right now.
        assert!(
            docs_drift_failure(manifest).is_none(),
            "the committed planning field guide must be in sync with a fresh render"
        );
    }

    // ---- `rigger validate` advisories (spec 05:55): pure seams + drift compare ----

    #[test]
    fn dirty_tracked_paths_keeps_tracked_modifications_and_drops_untracked_and_ignored() {
        // A mix of porcelain status codes scoped to `.rigger/`: modified-in-worktree,
        // staged, added, deleted (all TRACKED), plus untracked (`??`) and ignored (`!!`).
        let porcelain = " M .rigger/workflow.yml\n\
                         M  .rigger/agents/sdet.md\n\
                         A  .rigger/agents/new.md\n\
                         D  .rigger/agents/gone.md\n\
                         ?? .rigger/events.db\n\
                         !! .rigger/graph.db\n";
        let dirty = dirty_tracked_paths(porcelain);
        assert_eq!(
            dirty,
            vec![
                ".rigger/workflow.yml".to_string(),
                ".rigger/agents/sdet.md".to_string(),
                ".rigger/agents/new.md".to_string(),
                ".rigger/agents/gone.md".to_string(),
            ],
            "only TRACKED+modified paths are flagged; untracked `??` and ignored `!!` \
             entries are excluded"
        );
    }

    #[test]
    fn dirty_tracked_paths_on_a_clean_tree_is_empty() {
        assert!(dirty_tracked_paths("").is_empty());
    }

    // ---- spec 18, criterion 9: workflow-drift "which side is stale" diagnostic --------

    /// A fresh repo at `root` with a linear history of `commits` commits (each rewriting one
    /// file), returning their ids oldest first.
    fn linear_history(root: &Path, commits: usize) -> Vec<String> {
        let git = |args: &[&str]| trimmed_stdout(&git_ok_with_identity(root, args));
        git(&["init", "-q"]);
        (1..=commits)
            .map(|n| {
                std::fs::write(root.join("a"), n.to_string()).unwrap();
                git(&["add", "."]);
                git(&["commit", "-q", "-m", &format!("commit {n}")]);
                git(&["rev-parse", "HEAD"])
            })
            .collect()
    }

    #[test]
    fn git_is_ancestor_decides_commit_order_in_a_real_repo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = linear_history(root, 2);
        let (first, second) = (&history[0], &history[1]);

        assert_eq!(
            git_is_ancestor(root, first, second),
            Some(true),
            "the parent commit is an ancestor of the child"
        );
        assert_eq!(
            git_is_ancestor(root, second, first),
            Some(false),
            "the child commit is not an ancestor of the parent"
        );
        assert_eq!(
            git_is_ancestor(root, &"0".repeat(40), second),
            None,
            "an unresolvable id makes the order undecidable"
        );
    }

    #[test]
    fn git_commit_distance_counts_commits_ahead_in_a_real_repo() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = linear_history(root, 3);
        let (first, third) = (&history[0], &history[2]);

        assert_eq!(
            git_commit_distance(root, first, third),
            Some(2),
            "two commits separate first and third"
        );
        assert_eq!(
            git_commit_distance(root, first, first),
            Some(0),
            "a commit is zero commits ahead of itself"
        );
        assert_eq!(
            git_commit_distance(root, &"0".repeat(40), third),
            None,
            "an unresolvable id makes the distance undecidable"
        );
    }

    #[test]
    fn missing_gitsemver_binary_advisory_fires_only_on_the_unversioned_marker() {
        assert!(
            missing_gitsemver_binary_advisory("1.2.3+abcdef").is_none(),
            "a genuinely derived version names no missing-binary advisory"
        );
        for installed in ["0.3.0+unversioned", "9.9.9+unversioned"] {
            let advisory = missing_gitsemver_binary_advisory(installed).unwrap_or_else(|| {
                panic!("every +unversioned-marked version must yield an advisory (cause is irrelevant); got None for {installed}")
            });
            assert!(
                advisory.contains("go-gitsemver") && advisory.contains(installed),
                "the advisory must name go-gitsemver and the installed version; got: {advisory}"
            );
        }
    }

    /// Each `(installed, checkout, distance, why)` case carries nothing actionable: the
    /// behind-the-tree advisory stays silent.
    fn assert_behind_the_tree_silent(cases: &[(&str, &str, Option<u64>, &str)]) {
        for (installed, checkout, distance, why) in cases {
            assert!(
                behind_the_tree_message(installed, checkout, *distance).is_none(),
                "{why}"
            );
        }
    }

    rigger::test_cases! {
        behind_the_tree_message_is_silent_when_versions_already_match:
            assert_behind_the_tree_silent(&[(
            "1.2.3+abc",
            "1.2.3+abc",
            Some(5),
            "identical versions carry nothing actionable, regardless of a nonzero distance",
        )]);
        behind_the_tree_message_is_silent_when_either_side_is_unversioned:
            assert_behind_the_tree_silent(&[
            (
                "0.3.0+unversioned",
                "1.0.0+abc",
                Some(3),
                "an unversioned installed side is reported by the missing-binary advisory, not \
                 this one",
            ),
            (
                "1.0.0+abc",
                "0.3.0+unversioned",
                Some(3),
                "an unversioned checkout side has nothing comparable to report",
            ),
        ]);
        behind_the_tree_message_is_silent_on_an_undecidable_or_zero_distance:
            assert_behind_the_tree_silent(&[
            (
                "1.0.0+abc",
                "1.1.0+def",
                None,
                "an undecidable git order (diverged history, an unresolvable id) reports nothing",
            ),
            (
                "1.0.0+abc",
                "1.1.0+def",
                Some(0),
                "zero commits ahead is not behind the tree",
            ),
        ]);
    }

    #[test]
    fn behind_the_tree_message_names_both_versions_and_the_commit_distance() {
        let msg = behind_the_tree_message("1.0.0+abc123", "1.1.0+def456", Some(4))
            .expect("a genuine ahead-by-N case must yield an advisory");
        assert!(
            msg.contains("1.0.0+abc123") && msg.contains("1.1.0+def456") && msg.contains('4'),
            "the advisory must name both versions and the commit distance; got: {msg}"
        );
    }

    #[test]
    fn behind_the_tree_advisory_names_the_real_derived_version_ahead_of_the_installed_commit() {
        if !tool_available("go-gitsemver", "version") {
            eprintln!("skipping: go-gitsemver not on PATH");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_ok_with_identity(root, &["init", "-q"]);
        std::fs::write(
            root.join("go-gitsemver.yml"),
            "mode: Mainline\ntag-prefix: v\n",
        )
        .unwrap();
        git_ok_with_identity(root, &["add", "."]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "chore: initial"]);
        git_ok_with_identity(root, &["tag", "v1.0.0"]);
        let installed_commit = git_out(root, &["rev-parse", "HEAD"]);
        let installed_version = gitsemver::derive_version("go-gitsemver", root);

        std::fs::write(root.join("file.txt"), "second\n").unwrap();
        git_ok_with_identity(root, &["add", "."]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "feat: add a thing"]);

        let advisory = behind_the_tree_advisory(root, &installed_version, &installed_commit)
            .expect("a checkout genuinely ahead of the installed commit must yield an advisory");
        assert!(
            advisory.contains(&installed_version),
            "the advisory must name the installed version; got: {advisory}"
        );
        assert!(
            advisory.contains('1'),
            "the checkout is exactly one commit ahead; got: {advisory}"
        );
        assert!(
            advisory.contains("1.1.0"),
            "the feat: commit must bump the minor in the reported checkout version; got: \
             {advisory}"
        );
    }

    #[test]
    fn behind_the_tree_advisory_is_silent_when_the_checkout_has_not_moved() {
        if !tool_available("go-gitsemver", "version") {
            eprintln!("skipping: go-gitsemver not on PATH");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git_ok_with_identity(root, &["init", "-q"]);
        std::fs::write(
            root.join("go-gitsemver.yml"),
            "mode: Mainline\ntag-prefix: v\n",
        )
        .unwrap();
        git_ok_with_identity(root, &["add", "."]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "chore: initial"]);
        let installed_commit = git_out(root, &["rev-parse", "HEAD"]);
        let installed_version = gitsemver::derive_version("go-gitsemver", root);

        assert!(
            behind_the_tree_advisory(root, &installed_version, &installed_commit).is_none(),
            "the installed commit equals HEAD, so there is nothing to report"
        );
    }

    /// The settings advisories over the checkout's `.claude/settings.json`, by what it carries and
    /// whether the workflow declares the grep-guard: the missing-hooks warning names the guard
    /// only when declared, a guard the workflow does not declare is named stale, and a missing message
    /// hook is named on its own.
    #[test]
    fn session_hooks_advisory_reads_the_declared_grep_guard() {
        let missing_guarded = "warning: .claude/settings.json does not carry rigger's session \
             hooks (the SessionStart prime hook, the PreToolUse grep-guard and the status line), \
             so an interactive session in this checkout starts unprimed and without the \
             graph-first lookup guard. Run `rigger setup` to install them.";
        let missing = "warning: .claude/settings.json does not carry rigger's session hooks (the \
             SessionStart prime hook and the status line), so an interactive session in this \
             checkout starts unprimed. Run `rigger setup` to install them.";
        let stale = "warning: .claude/settings.json carries the PreToolUse grep-guard, which the \
             workflow does not declare (`defaults.grep_guard` is not true), so it still denies a \
             grep in an interactive session in this checkout. Run `rigger setup` to remove it.";
        let untold =
            "warning: .claude/settings.json does not carry rigger's message hook (`rigger \
             hook tell` before every tool call), so an interactive session in this checkout is not \
             given what the project's other orchestrators send with `rigger say`. Run `rigger \
             setup` to install it.";
        let told = |settings: Result<Vec<u8>, rigger::hooks::Error>| {
            rigger::hooks::install_tell_hook(&settings.unwrap()).unwrap()
        };
        let session = rigger::hooks::install_session_settings;
        let primed = told(session(b"", false));
        let guarded = told(session(b"", true));
        let guard_alone = told(rigger::hooks::install_grep_guard(b""));
        let not_told = session(b"", false).unwrap();
        let rows = [
            (None, true, vec![missing_guarded, untold]),
            (None, false, vec![missing, untold]),
            (Some(not_told.as_slice()), false, vec![untold]),
            (Some(primed.as_slice()), false, vec![]),
            (Some(primed.as_slice()), true, vec![missing_guarded]),
            (Some(guarded.as_slice()), true, vec![]),
            (Some(guarded.as_slice()), false, vec![stale]),
            (Some(guard_alone.as_slice()), false, vec![missing, stale]),
        ];
        for (settings, grep_guard, expected) in rows {
            let dir = tempfile::tempdir().unwrap();
            if let Some(settings) = settings {
                std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
                std::fs::write(dir.path().join(".claude/settings.json"), settings).unwrap();
            }
            assert_eq!(
                session_hooks_advisory(dir.path(), grep_guard),
                expected,
                "{:?} with grep_guard {grep_guard}",
                settings.map(String::from_utf8_lossy)
            );
        }
    }

    #[test]
    fn footprint_report_lines_reports_every_categorys_total_unconditionally() {
        let categories = vec![
            FootprintCategory {
                name: "store",
                total_bytes: 100,
                dead_bytes: 0,
                reclaim_hint: None,
                reclaimable: Vec::new(),
            },
            FootprintCategory {
                name: "shared build cache",
                total_bytes: 0,
                dead_bytes: 0,
                reclaim_hint: Some("rigger reset --build-cache"),
                reclaimable: Vec::new(),
            },
        ];
        let lines = footprint_report_lines(&categories);
        assert_eq!(
            lines,
            vec![
                "footprint: store 100B".to_string(),
                "footprint: shared build cache 0B".to_string(),
            ],
            "one line per category, including an EMPTY one - never conditional"
        );
    }

    // ---- `rigger validate` leaked-process advisory (spec 23, unit 2) ----------------

    #[test]
    fn leaked_process_advisories_name_a_process_rooted_under_the_scratch_root() {
        // spec 23 unit 2: a process whose cwd is under the scratch root is surfaced as a
        // warning-only advisory naming its pid and executable, never its arguments, which can
        // hold a secret, so a leaked build/tool is visible even when no
        // teardown is running. Consumes the SAME scan authority the teardown reap uses.
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("tmp");
        let inside = scratch.join("probe");
        std::fs::create_dir_all(&inside).unwrap();

        let mut child = Command::new("sleep")
            .arg("300")
            .current_dir(&inside)
            .spawn()
            .expect("spawn probe child");

        // Wait until the kernel reports the child rooted under the scratch root, its exec done
        // (until then it is still this test's own image), then capture.
        let mut advisories = Vec::new();
        for _ in 0..200 {
            let a = leaked_process_advisories(&scratch);
            if a.iter()
                .any(|line| line.contains(&format!("pid {}", child.id())))
                && !rigger::os_process::is_unexeced_fork_of(child.id(), std::process::id())
            {
                advisories = a;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        let named = format!(
            "pid {} ({}) - its cwd",
            child.id(),
            rigger::os_process::executable_name(child.id())
        );
        // Reap the fixture before asserting so a failed assert never leaks the sleeper.
        let _ = child.kill();
        let _ = child.wait();

        assert!(
            advisories.iter().any(|line| line.starts_with("warning:")
                && line.contains("scratch root")
                && line.contains(&named)),
            "a process rooted under the scratch root yields a warning-only advisory naming its \
             pid and executable, never its arguments ({named:?}); got: {advisories:?}"
        );
    }

    #[test]
    fn leaked_process_advisories_is_empty_when_no_process_is_rooted_under_the_scratch_root() {
        // None rooted under the scratch root: the advisory list is empty, so validate stays
        // silent about leaked processes.
        let dir = tempfile::tempdir().unwrap();
        let scratch = dir.path().join("tmp");
        std::fs::create_dir_all(&scratch).unwrap();
        assert!(
            leaked_process_advisories(&scratch).is_empty(),
            "an empty scratch root yields no leaked-process advisory"
        );
    }

    #[test]
    fn leaked_process_advisories_is_a_graceful_no_op_when_the_scratch_root_is_absent() {
        // Platform tolerance: an absent scratch root - the stand-in for an OS the process
        // interface cannot read, since the shared scanner answers empty in both cases - yields an
        // empty list and NEVER an error, so validate keeps working on any platform.
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("never-created");
        assert!(leaked_process_advisories(&absent).is_empty());
    }

    #[test]
    fn project_identity_reads_the_tracked_id_file_then_falls_back_to_the_basename() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // No project.id: identity is the legacy basename (unchanged pre-spec-09 behavior).
        let basename = root.file_name().unwrap().to_str().unwrap().to_string();
        assert_eq!(project_identity_at(root).unwrap(), basename);
        assert_eq!(legacy_identity_at(root).unwrap(), basename);

        // A tracked project.id, when present (and trimmed), IS the identity - it survives a
        // directory rename because it does not track the basename.
        std::fs::create_dir_all(root.join(RIGGER_DIR)).unwrap();
        std::fs::write(
            root.join(RIGGER_DIR).join(PROJECT_ID_FILE),
            "  durable-id-42 \n",
        )
        .unwrap();
        assert_eq!(project_identity_at(root).unwrap(), "durable-id-42");
        // The legacy resolver ignores the file, so the migration can still name the "before".
        assert_eq!(legacy_identity_at(root).unwrap(), basename);
        assert!(has_tracked_project_id(root).unwrap());

        // A blank id file is treated as absent (falls back), never an empty identity.
        std::fs::write(root.join(RIGGER_DIR).join(PROJECT_ID_FILE), "   \n").unwrap();
        assert_eq!(project_identity_at(root).unwrap(), basename);
        assert!(!has_tracked_project_id(root).unwrap());
    }

    // --- Spec 125 criterion 4: `rigger validate` reports the declared build environment and
    // the build budget. ---

    /// The report names each declared variable with its template, in name order, or says
    /// none is declared, then the build budget, `0` in words as unlimited.
    #[test]
    fn build_environment_report_names_each_declared_variable_then_the_budget() {
        // Each row: why, the declaration, `build.max_concurrent`, then the report's lines.
        type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], u32, &'a [&'a str]);
        let cases: [Case; 5] = [
            (
                "the criterion's declaration",
                &DECLARED_BJL,
                4,
                &[
                    "build env: B={build_cache}/x",
                    "build env: J={jobs}",
                    "build env: L=lit",
                    "build budget: 4",
                ],
            ),
            (
                "an empty template",
                &[("E", "")],
                1,
                &["build env: E=", "build budget: 1"],
            ),
            (
                "nothing declared",
                &[],
                8,
                &["build env: none declared", "build budget: 8"],
            ),
            (
                "an unlimited budget",
                &[],
                0,
                &["build env: none declared", "build budget: unlimited"],
            ),
            (
                "variables in name order",
                &[("Z", "1"), ("A", "2")],
                0,
                &[
                    "build env: A=2",
                    "build env: Z=1",
                    "build budget: unlimited",
                ],
            ),
        ];
        for (why, declared, max_concurrent, lines) in cases {
            let build = config::BuildConfig {
                max_concurrent,
                ..build_declaring(declared, 3)
            };
            assert_eq!(build_environment_report(&build), lines, "{why}");
        }
    }

    // --- Spec 113: `rigger validate` reports each declared gate's requirements from the
    // load's own resolution. ---

    /// A gate requiring nothing renders `requires nothing`.
    #[test]
    fn gate_requirement_lines_render_a_gate_requiring_nothing() {
        let gates = vec![GateRequirements {
            gate: "build".into(),
            requires: vec![],
        }];
        assert_eq!(
            gate_requirement_lines(&gates),
            vec!["gate build: requires nothing".to_string()]
        );
    }

    /// A gate requiring two executables renders each as `<name> at <path>`, joined by `, `,
    /// one line per gate in the gate-id order the resolution holds.
    #[test]
    fn gate_requirement_lines_render_each_resolved_entry_joined_in_gate_id_order() {
        let gates = vec![
            GateRequirements {
                gate: "build".into(),
                requires: vec![],
            },
            GateRequirements {
                gate: "sweep".into(),
                requires: vec![
                    ResolvedRequirement {
                        name: "sweeper".into(),
                        at: PathBuf::from("/home/u/.cargo/bin/sweeper"),
                    },
                    ResolvedRequirement {
                        name: "cargo-nextest".into(),
                        at: PathBuf::from("/usr/local/bin/cargo-nextest"),
                    },
                ],
            },
        ];
        assert_eq!(
            gate_requirement_lines(&gates),
            vec![
                "gate build: requires nothing".to_string(),
                "gate sweep: requires sweeper at /home/u/.cargo/bin/sweeper, \
                 cargo-nextest at /usr/local/bin/cargo-nextest"
                    .to_string(),
            ]
        );
    }

    /// A workflow declaring no gate prints no gate line.
    #[test]
    fn gate_requirement_lines_of_no_gates_is_empty() {
        assert_eq!(gate_requirement_lines(&[]), Vec::<String>::new());
    }

    // --- Spec 71, criterion 3: `rigger validate` detects a stream whose position order and
    // revision order disagree (the signature left by a write that lands in a compaction-
    // opened revision hole). ---

    // NOTE: `order_signatures` itself (the pure running-max-revision detector) and its own
    // boundary tests - including the duplicate-revision case - now live in
    // `src/watch.rs`'s own test module: it moved there (spec 69 u69c2 consolidation) to be the
    // ONE shared implementation `rigger watch`'s store-integrity signal also calls, rather
    // than a second parallel reimplementation. Only the advisory FORMATTING below (unique to
    // `rigger validate`) still belongs to this file.

    /// The advisory names the stream, the out-of-order row count, the affected position
    /// range, and the doc location the repair procedure lives at - an operator reading
    /// `rigger validate`'s stderr has everything needed to find and fix it, without validate
    /// performing any repair itself (report-only, like every other validate advisory).
    #[test]
    fn order_signature_advisories_names_the_stream_count_range_and_repair_doc() {
        let signatures = vec![watch::OrderSignature {
            stream: "run".to_string(),
            rows: 2,
            first_position: 5,
            last_position: 6,
        }];
        let advisories = order_signature_advisories(&signatures);
        assert_eq!(advisories.len(), 1);
        let a = &advisories[0];
        assert!(a.starts_with("warning:"), "advisory: {a}");
        assert!(
            a.contains("run") && a.contains('2') && a.contains('5') && a.contains('6'),
            "advisory names the stream, count, and position range: {a}"
        );
        assert!(
            a.contains(watch::ORDER_SIGNATURE_REPAIR_DOC_REF),
            "advisory names the repair doc location: {a}"
        );
    }

    /// A clean log's empty signature list draws no advisories at all.
    #[test]
    fn order_signature_advisories_is_empty_when_no_signatures_are_given() {
        assert!(order_signature_advisories(&[]).is_empty());
    }

    // --- Spec 61, DRIFT SEVERITY: `model_drift_advisory` words a snapshot-only drift (every
    // change a same-base date-suffix bump) as a non-urgent advisory, and a drift carrying at
    // least one real model-base change as today's mandate-style warning. The `--if-model-
    // changed` gate's matching skip-vs-run behavior is pinned end to end in
    // `tests/cli.rs`. ---

    fn drift_change(alias: &str, previous: &str, current: &str) -> metrics::ModelChange {
        metrics::ModelChange {
            alias: alias.to_string(),
            previous: previous.to_string(),
            current: current.to_string(),
        }
    }

    /// A snapshot-only drift (same base, a newer dated build) reads as a low-urgency
    /// advisory: no `warning:` prefix, no "re-point" language, and it still names the
    /// changed tier and both ids so an operator can see exactly what moved.
    #[test]
    fn model_drift_advisory_is_a_soft_note_for_snapshot_only_drift() {
        let drift = metrics::ModelDrift {
            previous_run: Some("r1".to_string()),
            current_run: Some("r2".to_string()),
            changes: vec![drift_change(
                "lens",
                "claude-sonnet-4-5-20250929",
                "claude-sonnet-4-5-20260210",
            )],
        };
        let msg = model_drift_advisory(&drift).expect("snapshot drift still draws an advisory");
        assert!(
            !msg.starts_with("warning:"),
            "a snapshot bump is not worded as a warning: {msg}"
        );
        assert!(
            !msg.to_lowercase().contains("re-point"),
            "a same-model snapshot bump is not a re-point: {msg}"
        );
        assert!(
            msg.contains("lens")
                && msg.contains("claude-sonnet-4-5-20250929")
                && msg.contains("claude-sonnet-4-5-20260210"),
            "the advisory still names the tier and both ids: {msg}"
        );
        assert!(
            msg.contains("rigger canary --if-model-changed"),
            "the advisory still points at the drift-gated canary: {msg}"
        );
    }

    /// A drift with at least one real model-base change keeps today's mandate-style
    /// `warning:` wording naming a re-point, even when it also happens to change dates.
    #[test]
    fn model_drift_advisory_stays_a_warning_when_any_change_is_a_real_model_repoint() {
        let drift = metrics::ModelDrift {
            previous_run: Some("r1".to_string()),
            current_run: Some("r2".to_string()),
            changes: vec![drift_change("opus", "claude-opus-4-1", "claude-opus-4-8")],
        };
        let msg = model_drift_advisory(&drift).expect("a repoint draws an advisory");
        assert!(
            msg.starts_with("warning:") && msg.to_lowercase().contains("re-point"),
            "a real model repoint keeps the mandate-style warning: {msg}"
        );
    }

    /// No drift at all draws no advisory, snapshot-only or otherwise.
    #[test]
    fn model_drift_advisory_is_none_when_nothing_changed() {
        assert!(model_drift_advisory(&metrics::ModelDrift::default()).is_none());
    }

    // --- Spec 68, VALIDATE ADVISORIES: the LOG BLOAT advisory's pure formatter ---

    #[test]
    fn bloat_advisory_is_none_for_a_count_holding_no_derived_event_and_names_any_other() {
        assert_eq!(
            [0, 7].map(bloat_advisory),
            [
                None,
                Some(
                    "warning: the event log still holds 7 derived event(s); run `rigger reset \
                     --derived` to delete them."
                        .to_string()
                ),
            ]
        );
    }

    /// Shared assertion for every `<x>_advisory_for` read-only gatherer's forbidden-side-effect
    /// contract: with NO store file at `<tempdir>/.rigger/<filename>` at all, `advisory_for` must
    /// return `None` BEFORE opening anything (opening would create the file - a read-only
    /// advisory's forbidden side effect), and the file must genuinely stay absent afterwards.
    fn assert_advisory_for_never_fabricates_a_missing_store(
        filename: &str,
        advisory_for: impl Fn(&str, &str) -> Option<String>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".rigger").join(filename);
        assert_eq!(
            advisory_for(path.to_str().unwrap(), "proj"),
            None,
            "no store yet is not evidence of anything to report"
        );
        assert!(
            !path.exists(),
            "a read-only advisory must never create the store it found absent"
        );
    }

    #[test]
    fn bloat_advisory_for_never_fabricates_a_store_that_does_not_exist() {
        assert_advisory_for_never_fabricates_a_missing_store("events.db", bloat_advisory_for);
    }
}
