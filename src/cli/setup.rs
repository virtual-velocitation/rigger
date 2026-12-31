use super::*;
use rigger::contextgraph::sqlite::CatchUp;
use rigger::login_start::{sweep, Swept, Unlisted};
use rigger_domain::code_view::AdvanceCodeStore;

/// `rigger version` (and `rigger --version` / `-V`): print the crate version and the build
/// provenance, so any agent can identify the exact binary without guessing.
pub(crate) fn cmd_version() -> Res {
    println!("{}", version_line());
    Ok(())
}

/// Canonicalize a git remote URL so the ssh, https, and `.git`-suffixed forms of ONE repo
/// all reduce to the SAME string (spec 09): strip the scheme (`https://`, `ssh://`,
/// `git://`) and any `user@` credential, lowercase the host, drop a trailing `.git` and
/// surrounding slashes, and normalize the scp-style `host:path` separator to `/`. So
/// `git@github.com:Acme/Repo.git`, `https://github.com/Acme/Repo.git`, and
/// `ssh://git@github.com/Acme/Repo` all normalize to `github.com/Acme/Repo`, minting one
/// identity. Pure, so the "ssh/https/.git forms mint identical ids" invariant is unit-tested.
fn normalize_origin_url(url: &str) -> String {
    let mut s = url.trim();
    // Strip the scheme (everything up to and including "://").
    if let Some(idx) = s.find("://") {
        s = &s[idx + 3..];
    }
    // Strip any "user@" credential prefix (e.g. the ssh `git@`).
    if let Some(idx) = s.find('@') {
        s = &s[idx + 1..];
    }
    // Split the host from the path on the first ':' (scp-style) or '/'.
    let (host, path) = match s.find([':', '/']) {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, ""),
    };
    let host = host.to_ascii_lowercase();
    // Drop surrounding slashes and a single trailing `.git` from the path.
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        host
    } else {
        format!("{host}/{path}")
    }
}

/// The `origin` remote URL configured at `root`, or `None` when there is no `origin` remote
/// (or git is unavailable). Read via `git config --get remote.origin.url`, which needs no
/// network and no newer git than the rest of rigger already assumes.
fn origin_url_at(root: &Path) -> Option<String> {
    let out = subprocess::git_in(root)
        .and_then(|mut git| git.args(["config", "--get", "remote.origin.url"]).output())
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if url.is_empty() {
        None
    } else {
        Some(url)
    }
}

/// Mint a fresh durable project id for `root` (spec 09): deterministically from the
/// normalized `origin` URL when a remote exists (so every clone of one repo mints the same
/// id, and the ssh/https/`.git` forms agree), else a random id when there is no remote to
/// anchor on. The result is a compact hex token, safe as a stream-namespace component.
fn mint_project_id(root: &Path) -> String {
    match origin_url_at(root) {
        Some(url) => format!("{:016x}", fnv1a_64(normalize_origin_url(&url).as_bytes())),
        None => uuid::Uuid::new_v4().simple().to_string(),
    }
}

/// What [`scaffold_project`] did, PER ARTIFACT, so `rigger setup` / `rigger init` can
/// narrate exactly what changed and stay a silent no-op on a rerun that changed nothing
/// (spec 05, criterion 4: setup is re-runnable with no surprising output). The summary
/// is built from these fields ([`scaffold_summary_lines`]) so it can never claim a
/// scaffold action that was not performed - a gitignore-only repair reports only the
/// gitignore change (the honest-summary bar the loop already enforced on unit-5).
#[derive(Debug, Default)]
struct ScaffoldReport {
    /// True when this run newly wrote `.rigger/workflow.yml` (it was absent).
    wrote_workflow: bool,
    /// Agent files this run newly wrote (empty when they already existed).
    new_agents: Vec<String>,
    /// Fan-out helper files this run newly wrote under `.claude/agents/` (empty when they
    /// already existed).
    new_helpers: Vec<String>,
    /// True when this run installed or updated the SessionStart hook in
    /// `.claude/settings.json` (false when the hook was already present unchanged).
    wrote_hook: bool,
    /// `.gitignore` patterns this run newly appended, in [`RUNTIME_IGNORES`] order (empty when
    /// every one was already a line in `.gitignore` or a tracked path).
    gitignore_added: Vec<String>,
    /// The durable project id this run newly MINTED into `.rigger/project.id` (spec 09),
    /// or `None` when the file already existed and was left untouched.
    minted_id: Option<String>,
    /// True when this run newly wrote `.rigger/instructions/README.md` (it was absent).
    wrote_instructions_readme: bool,
    /// True when this run newly wrote [`SCAFFOLD_MODEL_GUIDANCE`]'s file (it was absent).
    wrote_model_guidance: bool,
    /// The key of the gate template set this project matched, or `None` when no set's
    /// `detect` marker is a file at the project root.
    gate_set: Option<String>,
    /// Every gate template set this run was handed, in catalogue order: its key and its
    /// `detect` markers - the parenthetical of the no-set line. Empty exactly when no template
    /// root was given, since a root holding no set is refused: the summary then prints the
    /// no-root line in place of the no-set line.
    set_catalogue: Vec<(String, Vec<String>)>,
    /// The matched set's listed paths this run newly wrote (empty when each already existed).
    new_set_files: Vec<String>,
}

impl ScaffoldReport {
    /// True when this run created or modified ANY scaffold artifact. False means the
    /// scaffold was already complete and this run left the tree byte-for-byte identical.
    fn changed(&self) -> bool {
        self.wrote_workflow
            || !self.new_agents.is_empty()
            || !self.new_helpers.is_empty()
            || self.wrote_hook
            || !self.gitignore_added.is_empty()
            || self.minted_id.is_some()
            || self.wrote_instructions_readme
            || self.wrote_model_guidance
            || !self.new_set_files.is_empty()
    }
}

/// Scaffold the project at `root` from `sets` (handed in key order: in production, what
/// [`load_template_sets`] read from the template root `--template <dir>` names, and none when no
/// root was given): every set is parsed ([`parse_template_sets`]) and the project's agents are
/// read ([`defined_agent_ids`]) before [`scaffold_project`]'s first write, so a set that fails
/// [`parse_template_set`] refuses naming its key, an agent file that does not parse refuses
/// naming that file, and either refusal writes nothing. It imports no agent collection, so every
/// seed is weighed against the project's own agents alone.
fn init_project(
    root: &Path,
    sets: &[TemplateSet],
) -> Result<ScaffoldReport, Box<dyn std::error::Error>> {
    let parsed = parse_template_sets(sets)?;
    scaffold_project(root, &parsed, &defined_agent_ids(root)?, &[])
}

/// The ids the agent files in `root`'s `.rigger/agents/` define, whatever their file names, read
/// through the loader's one directory read ([`config_store::read_agents_dir`]); none when that
/// directory is absent. It fails naming an agent file there that does not parse, and it writes
/// nothing, so a command reads it before its first write and that refusal leaves the project
/// untouched.
fn defined_agent_ids(
    root: &Path,
) -> Result<std::collections::HashSet<String>, Box<dyn std::error::Error>> {
    let agents_dir = project_agents_dir(root);
    if !agents_dir.exists() {
        return Ok(std::collections::HashSet::new());
    }
    Ok(config_store::read_agents_dir(&agents_dir)?
        .into_iter()
        .map(|(_, agent)| agent.id)
        .collect())
}

/// Each of `sets` beside the [`SetSpec`] [`parse_template_set`] reads from it, in the order
/// handed; the first set that fails refuses naming its key. It writes nothing, so a command
/// parses its sets before its first write.
fn parse_template_sets(sets: &[TemplateSet]) -> Result<Vec<(&TemplateSet, SetSpec)>, String> {
    sets.iter()
        .map(|set| parse_template_set(set).map(|spec| (set, spec)))
        .collect()
}

/// Scaffold a project idempotently from `parsed` sets ([`parse_template_sets`]), returning a
/// [`ScaffoldReport`] of what actually changed. Every step is a no-op when its artifact already
/// exists and matches, so a rerun on an initialized project changes nothing and reports
/// `changed: false`.
///
/// The workflow's gates, its implementer and its `build.env` come from the first of `parsed` any
/// of whose `detect` markers is a file at `root`, whose `implementer` persona is seeded beside
/// the role seeds; with none, the workflow declares no gates and no build variable and names the
/// language-neutral `implementer` seed. An existing workflow or agent file is kept, and no seed
/// is written whose id is among `defined`, the ids the project's agents define
/// ([`defined_agent_ids`], read before this first write), or whose id `incoming`, the agent
/// collection `rigger setup --agents` imports after this ([`stage_import`]), brings in its place
/// ([`write_seed_agents`]).
fn scaffold_project(
    root: &Path,
    parsed: &[(&TemplateSet, SetSpec)],
    defined: &std::collections::HashSet<String>,
    incoming: &[IncomingAgent],
) -> Result<ScaffoldReport, Box<dyn std::error::Error>> {
    let set_catalogue = parsed
        .iter()
        .map(|(set, spec)| (set.key.clone(), spec.detect.clone()))
        .collect();
    let matched = parsed
        .iter()
        .find(|(_, spec)| spec.detect.iter().any(|marker| root.join(marker).is_file()));

    // 1. Scaffold .rigger/.
    let rigger_dir = root.join(RIGGER_DIR);
    std::fs::create_dir_all(&rigger_dir)?;
    let wrote_workflow = write_if_absent(
        &rigger_dir.join(WORKFLOW_FILE),
        &scaffold_workflow(matched.map(|(_, spec)| spec)),
    )?;
    let instructions_dir = rigger_dir.join(INSTRUCTIONS_DIR);
    std::fs::create_dir_all(&instructions_dir)?;
    let wrote_instructions_readme = write_if_absent(
        &instructions_dir.join(config_store::INSTRUCTIONS_README),
        SCAFFOLD_INSTRUCTIONS_README,
    )?;
    let (guidance_file, guidance) = SCAFFOLD_MODEL_GUIDANCE;
    let wrote_model_guidance = write_if_absent(&instructions_dir.join(guidance_file), guidance)?;

    // 1b. Mint the durable project identity when absent (spec 09, Gap 20): a tracked
    // `.rigger/project.id` line so the identity survives directory renames and machine
    // moves instead of tracking the volatile directory basename. Deterministic from the
    // normalized `origin` URL when a remote exists (every clone mints the same id), random
    // otherwise. A present file is left untouched (`minted_id` stays `None`), so a rerun
    // never re-mints. A genuine write failure escalates (naming the artifact), never a
    // silent omission - identity is load-bearing.
    let id_path = rigger_dir.join(PROJECT_ID_FILE);
    let minted_id = if id_path.exists() {
        None
    } else {
        let id = mint_project_id(root);
        write_if_absent(&id_path, &format!("{id}\n"))?;
        Some(id)
    };

    // 2. Seed the agents the workflow references, the matched set's implementer among the
    // candidates.
    let new_agents = write_seed_agents(root, matched.map(|(_, spec)| spec), defined, incoming)?;

    // 3. Install the SessionStart hook, merging into any existing settings. Write ONLY
    // when the merge actually changes settings.json, so a rerun (the hook already
    // present) leaves the file - and its mtime - untouched.
    let claude_dir = root.join(".claude");
    std::fs::create_dir_all(&claude_dir)?;
    let settings_path = claude_dir.join("settings.json");
    let existing = std::fs::read(&settings_path).unwrap_or_default();
    let merged = hooks::install_session_start(&existing, hooks::PRIME_COMMAND)?;
    let wrote_hook = merged != existing;
    if wrote_hook {
        std::fs::write(&settings_path, &merged)?;
    }

    // 3b. Install the fan-out helpers the built-in working discipline names, at the
    // `.claude/agents/` path it names them by. An existing helper is kept (the operator may
    // have tuned it, and the copy is the definition every spawn carries), so a rerun writes
    // nothing.
    let helpers_dir = root.join(hooks::HELPER_AGENTS_DIR);
    std::fs::create_dir_all(&helpers_dir)?;
    let mut new_helpers = Vec::new();
    for (file, content) in hooks::HELPER_AGENTS {
        if write_if_absent(&helpers_dir.join(file), content)? {
            new_helpers.push(file.to_string());
        }
    }

    // 4. Write each `RUNTIME_IGNORES` line to `.gitignore` when it is not already a line there
    // or a tracked path. Record WHICH patterns were appended so the summary reports the real
    // gitignore change and nothing it did not do.
    let mut gitignore_added = Vec::new();
    for pattern in RUNTIME_IGNORES {
        if write_gitignore_entries(root, pattern)? {
            gitignore_added.push(pattern.to_string());
        }
    }

    // 5. Write the matched set's files when absent, LAST: after every file this function
    // writes or merges itself, so its own write wins at a path a set also lists.
    let mut new_set_files = Vec::new();
    for (path, content) in matched.map_or(&[][..], |(set, _)| &set.files[..]) {
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if write_if_absent(&target, content)? {
            new_set_files.push(path.clone());
        }
    }

    Ok(ScaffoldReport {
        wrote_workflow,
        new_agents,
        new_helpers,
        wrote_hook,
        gitignore_added,
        minted_id,
        wrote_instructions_readme,
        wrote_model_guidance,
        gate_set: matched.map(|(set, _)| set.key.clone()),
        set_catalogue,
        new_set_files,
    })
}

/// Write into `<root>/.rigger/agents/` each seed candidate - every [`SCAFFOLD_AGENTS`] entry,
/// then `set`'s `implementer` persona as `<id>.md` - whose `id` the workflow at `root`
/// references (every candidate when the workflow at `root` is absent or names no agent), whose
/// id is not among `defined`, the ids the agents already in `.rigger/agents/` define under any
/// file name ([`defined_agent_ids`]), and whose id no staged file of `incoming` defines under the
/// candidate's own file name or under a name no candidate takes - the agent the import then
/// writes in the seed's place ([`import_agents`]) - returning the file names it newly wrote. A
/// staged file under another candidate's name displaces no seed: that candidate's seed, once
/// written, keeps the file out of the import. It creates `.rigger/agents/` when absent. An
/// existing file is kept silently ([`write_if_absent`]), so a rerun writes nothing new and an
/// operator's curated agent stays.
fn write_seed_agents(
    root: &Path,
    set: Option<&SetSpec>,
    defined: &std::collections::HashSet<String>,
    incoming: &[IncomingAgent],
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    // Load the workflow to determine which agents are referenced, then only scaffold those
    // agents. This allows setup to skip scaffolding when the workflow's referenced agents
    // already exist (spec 05 setup hygiene). A genuine parse failure (most importantly an
    // unrecognized key) escalates as a real `Err` here - never `.unwrap_or_default()` -
    // because folding it into the empty set would treat a broken PRESENT workflow.yml the same
    // as a genuinely ABSENT one, below, and silently re-scaffold the full default fleet over
    // whatever agents the operator had deliberately curated (spec 102's own goal: a config key
    // rigger does not read is an error, never silence).
    let referenced_agents = get_referenced_agent_ids(root)?;

    let mut candidates: Vec<(String, &str)> = SCAFFOLD_AGENTS
        .iter()
        .map(|(file, content)| (file.to_string(), *content))
        .collect();
    if let Some(spec) = set {
        candidates.push((
            format!("{}.md", spec.implementer_id),
            spec.implementer.as_str(),
        ));
    }

    // If the workflow references agents, scaffold only those; a candidate whose id cannot be
    // parsed is skipped, never scaffolded invalid. If it references nothing, scaffold every
    // candidate for backward compatibility (empty repo case) - reached when
    // `get_referenced_agent_ids` returned the empty set because workflow.yml is genuinely
    // ABSENT or names no agent, never because a present one failed to parse.
    let agents_dir = project_agents_dir(root);
    std::fs::create_dir_all(&agents_dir)?;
    let candidate_files: Vec<&str> = candidates.iter().map(|(file, _)| file.as_str()).collect();
    // Whether a staged file of `incoming` defines `id` under `file` or under a name no candidate
    // takes.
    let brought = |id: &str, file: &str| {
        incoming.iter().any(|agent| {
            agent.staged.as_ref().is_some_and(|(_, def)| def.id == id)
                && (agent.name == file || !candidate_files.contains(&agent.name.as_str()))
        })
    };
    let mut new_agents = Vec::new();
    for (file, content) in &candidates {
        let id = seed_id(content);
        let referenced = referenced_agents.is_empty()
            || id.as_ref().is_some_and(|id| referenced_agents.contains(id));
        // A candidate carrying an id an agent on disk defines, or one the import brings, would be
        // a second agent of that id, which every later load refuses.
        let undefined = !id.is_some_and(|id| defined.contains(&id) || brought(&id, file));
        // Report only NEWLY-written agents; an existing agent is kept silently, so a
        // rerun scaffolds nothing new (the skip-scaffolding hygiene of spec 05). A genuine
        // write failure escalates (naming the artifact), never a silent omission.
        if referenced && undefined && write_if_absent(&agents_dir.join(file), content)? {
            new_agents.push(file.clone());
        }
    }
    Ok(new_agents)
}

/// Print the empty-repo scaffold pointer: where to get a real starting agent fleet
/// (the agency-agents collection) and how to author agents (the handbook chapter).
/// `rigger init` / `rigger setup` call this ONLY when the default fleet was actually
/// scaffolded this run - per the weave of units 4 and 8, the signal is a non-empty
/// [`ScaffoldReport::new_agents`] (spec 05 done-when line 57, clause 2) - never on a
/// re-run that keeps an existing fleet.
fn print_scaffold_pointer() {
    println!(
        "next: this scaffolded a minimal starter fleet. For a fuller set, clone the \
         agency-agents collection from https://github.com/msitarzewski/agency-agents and \
         import it with `rigger setup --agents <dir>`, or author your own following the \
         handbook chapter at docs/handbook/authoring-agents.md"
    );
}

/// Print the end-of-setup orientation block: how to drive a run and follow it, so an operator
/// who just provisioned the project discovers it without grepping the docs (spec 19a unit 2).
/// Says first that in a git repository what setup wrote under `.rigger/` is committed and pushed
/// to the base a start resolves, or that commit named with `--base`, since there a run reads its
/// definition from its item's tree, which is cut from that base.
/// Names `rigger run <spec> --base <ref>` (the one driver), `rigger status` / `rigger watch`
/// (following it), and the read-only dashboard (`rigger dash`, on
/// `127.0.0.1:<dash::DEFAULT_PORT>` - the port is single-sourced from the constant so this line
/// and the fixture that asserts it cannot drift). Output text only; the dashboard's runtime
/// behavior is spec 19b's.
fn print_orientation() {
    println!("to drive a run:");
    println!(
        "  in a git repository, first commit what setup wrote under {RIGGER_DIR}/, then push it to \
         the"
    );
    println!(
        "  base a start resolves ({DEFAULT_BASE_REF} by default) or start with --base naming that \
         commit"
    );
    println!("  rigger run <spec> --base <ref>  launch it in the background; it spawns each agent");
    println!("  rigger status / rigger watch    follow it from any terminal");
    println!(
        "  rigger dash                     a read-only live dashboard at http://127.0.0.1:{}",
        dash::DEFAULT_PORT
    );
}

/// The `.gitignore` lines [`scaffold_project`] writes, each through [`write_gitignore_entries`]
/// as it is spelled here, each naming a class of file rigger writes on one machine at run
/// time. Left untracked and not ignored, such a file reads as a dirty tree, and `git add` sweeps
/// it into a unit's commit, whose merge then collides with the live file ("untracked working
/// tree files would be overwritten"). A class covers a database, lock or scratch file rigger adds
/// later with no edit here. `.rigger/workflow.yml`, `agents/`, `gates/`, `instructions/`,
/// `project.id` and `docs-overlay.yml` match no line and stay tracked.
///
/// - `.claude`: the machine-local Claude Code install.
/// - `.rigger/*.db`, `.rigger/*.db-wal`, `.rigger/*.db-shm`: a store (the event log, the episode
///   archive `rigger reset --runs` moves ended runs' episodes to, the graph, the progress store)
///   and its write-ahead log and shared memory.
/// - `.rigger/*.db.*`: a store file's sidecar, named `<store file>.<role>` (the graph's rebuild
///   shadow `graph.db.rebuild` and swap copy `graph.db.pruned`), and the sidecar's own
///   write-ahead log and shared memory.
/// - `.rigger/*.lock`: a lock file a process holds (a run's step lock, the graph's rebuild lock).
/// - `.rigger/dash.url`, `.rigger/dash.marker`, `.rigger/dash.attempt`: the always-on dash's
///   breadcrumbs, which a run rewrites as it starts its dash.
/// - `.rigger/driver.out`: the output of the driver a check last relaunched, which each relaunch
///   rewrites.
/// - `.rigger/keeper.out`: the lines a session's keeper appends when it could not tell its driver
///   what its end left running, which `rigger status` and `rigger reset --runs` print and remove.
/// - `.rigger/store.conn`: the file that names this machine's record, a server's connection string
///   with its credentials or a local path, so neither rides a commit.
/// - `.rigger/store`: the code store's snapshots and facts memo, a projection of the tree each
///   graph read rewrites.
/// - `.rigger/*.bak-*`: a store file's backup, named `<store file>.bak-<suffix>`.
/// - `.rigger/tmp`: the run's scratch (unit and review worktrees, liveness markers, the shared
///   build cache) when it falls back to the repository, with no cache home to key it on, and the
///   `store.conn` `rigger reset --onto` writes there before it renames it into place.
/// - `.rigger/playbooks`: the playbook pool, a projection of the log
///   `rigger playbooks --rebuild` remakes.
const RUNTIME_IGNORES: [&str; 16] = [
    ".claude",
    ".rigger/*.db",
    ".rigger/*.db-wal",
    ".rigger/*.db-shm",
    ".rigger/*.db.*",
    ".rigger/*.lock",
    ".rigger/dash.url",
    ".rigger/dash.marker",
    ".rigger/dash.attempt",
    ".rigger/driver.out",
    ".rigger/keeper.out",
    ".rigger/store.conn",
    ".rigger/store",
    ".rigger/*.bak-*",
    ".rigger/tmp",
    ".rigger/playbooks",
];

/// Write a .gitignore entry for the given pattern if it is not already an explicit line
/// or a tracked path, returning whether it APPENDED an entry (`true`) or left `.gitignore`
/// untouched (`false`). An existing line names the pattern when, padding and a trailing `/`
/// trimmed, it equals it, so an operator's `.claude/` covers `.claude`. Idempotent: a rerun
/// finds the line already present and is a no-op, so setup never pollutes `.gitignore` with
/// duplicates.
///
/// Deliberately does NOT consult `git check-ignore` to skip a path a BROADER rule already
/// covers. `git check-ignore` resolves ignores against machine-local global sources
/// (`core.excludesFile`, `~/.config/git/ignore`, `.git/info/exclude`), so letting it decide
/// what to append would make the COMMITTED `.gitignore` contingent on the setup-runner's
/// machine: an operator whose global excludes already list `.rigger/` would ship a
/// `.gitignore` MISSING the `.rigger/dash.url` / `.rigger/dash.marker` lines, and a teammate
/// or CI cloning with a clean HOME would then let `git add` sweep the dash breadcrumbs into a
/// unit commit - the exact collision spec 46 criterion 1 exists to prevent. The committed
/// file must be self-contained and portable, so we append the explicit line whenever it is
/// absent. A redundant-but-correct per-file line in a repo whose OWN rules already ignore a
/// broader path (e.g. `.rigger/`) is harmless; the line check above still guarantees
/// idempotency, and the file stays machine-independent.
fn write_gitignore_entries(root: &Path, pattern: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let gitignore_path = root.join(".gitignore");

    // Already an explicit line in .gitignore: a no-op. This line check is the idempotency
    // guarantee, and it reads ONLY the repo's own committed `.gitignore` (never machine-local
    // global git config), so it holds even OUTSIDE a git repo and never makes the committed
    // file depend on the runner's machine.
    let current = std::fs::read_to_string(&gitignore_path).unwrap_or_default();
    if current
        .lines()
        .any(|line| line.trim().trim_end_matches('/') == pattern)
    {
        return Ok(false); // Already in .gitignore
    }

    // Check if the path is tracked in git (it should not be, as .claude/ is machine-local and
    // should never be committed). This is just a safety check.
    let is_tracked = subprocess::git_in(root)
        .and_then(|mut git| git.arg("ls-files").output())
        .ok()
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line.starts_with(&format!("{pattern}/")))
        })
        .unwrap_or(false);

    if is_tracked {
        return Ok(false); // Path is tracked, don't ignore it
    }

    // Append to .gitignore
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&gitignore_path)?;

    // Add a newline before the entry if the file is not empty and doesn't end with newline
    if !current.is_empty() && !current.ends_with('\n') {
        writeln!(file)?;
    }

    writeln!(file, "{pattern}")?;

    Ok(true)
}

/// Get all agent IDs referenced in the workflow at <root>/.rigger/workflow.yml, as
/// [`config::Workflow::agent_ids`] enumerates them: its `defaults.review` panel's, its declared
/// test author (`defaults.test_author`) and its stages'. Returns an empty set when the file is
/// genuinely ABSENT (the legitimate empty-repo signal `init_project` seeds the full default fleet
/// on) or parses but names no agent (its stages, `defaults.review` and `defaults.test_author` are
/// optional); a file that cannot be read or does not parse - most importantly one carrying an
/// unrecognized key - is a real `Err`, never folded into that same empty set. Read through
/// [`config_store::load_project_workflow`], the one reader of a project's optional workflow and
/// the canonical `deny_unknown_fields`-honoring parse.
fn get_referenced_agent_ids(
    root: &Path,
) -> Result<std::collections::HashSet<String>, Box<dyn std::error::Error>> {
    Ok(config_store::load_project_workflow(root)?
        .map(|workflow| workflow.agent_ids().collect())
        .unwrap_or_default())
}

/// The per-artifact summary lines for a scaffold run: ONE line for each artifact this
/// run actually (re)wrote, and nothing for artifacts left untouched. This is the single
/// authority for the setup/init summary, so it can never emit a blanket "scaffolded
/// workflow + agents + hook" claim on a run that only repaired one artifact - a
/// gitignore-only repair yields only the gitignore line (spec 05, criterion 4: prints
/// nothing surprising; the honest-summary bar of adj-unit5). Pure so it is unit-testable
/// without capturing stdout.
fn scaffold_summary_lines(report: &ScaffoldReport) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(id) = &report.minted_id {
        lines.push(format!(
            "minted the durable project identity in .rigger/{PROJECT_ID_FILE}: {id} \
             (commit it so a rename never orphans this project's history)"
        ));
    }
    if report.wrote_workflow {
        match &report.gate_set {
            Some(key) => lines.push(format!(
                "scaffolded .rigger/workflow.yml (gate template set: {key})"
            )),
            None => {
                lines.push("scaffolded .rigger/workflow.yml".to_string());
                let why = if report.set_catalogue.is_empty() {
                    "no template root was given (--template <dir>)".to_string()
                } else {
                    let catalogue = report
                        .set_catalogue
                        .iter()
                        .map(|(key, detect)| format!("{key}: {}", detect.join(" or ")))
                        .collect::<Vec<_>>()
                        .join("; ");
                    format!(
                        "no gate template set matches this project ({catalogue} at the project \
                         root)"
                    )
                };
                lines.push(format!(
                    "{why}, so .rigger/workflow.yml declares no gates - declare your own under \
                     gates:"
                ));
            }
        }
    }
    if report.wrote_instructions_readme {
        lines.push("scaffolded .rigger/instructions/README.md".to_string());
    }
    if report.wrote_model_guidance {
        let (file, _) = SCAFFOLD_MODEL_GUIDANCE;
        lines.push(format!("scaffolded {}", instructions::operator_path(file)));
    }
    for path in &report.new_set_files {
        lines.push(format!("scaffolded {path}"));
    }
    if !report.new_agents.is_empty() {
        lines.push(format!(
            "scaffolded .rigger/agents/{{{}}}",
            report.new_agents.join(", ")
        ));
    }
    if !report.new_helpers.is_empty() {
        lines.push(format!(
            "scaffolded the fan-out helpers .claude/agents/{{{}}}",
            report.new_helpers.join(", ")
        ));
    }
    if report.wrote_hook {
        lines.push(
            "installed a Claude Code SessionStart hook in .claude/settings.json (it runs \
             `rigger prime`)"
                .to_string(),
        );
    }
    if !report.gitignore_added.is_empty() {
        lines.push(format!(
            "added .gitignore entries so machine-local installs and rigger's runtime files stay \
             untracked: {}",
            report.gitignore_added.join(", ")
        ));
    }
    lines
}

/// `rigger init [--template <dir>]`: scaffold the project at the working directory from the gate
/// template sets the template root `<dir>` holds - with no root, a workflow declaring no gates -
/// and print what it wrote. The sets are loaded and parsed before anything is written, so a root
/// [`load_template_sets`] refuses, or a set [`parse_template_set`] refuses, leaves the project
/// untouched.
pub(crate) fn cmd_init(args: &[String]) -> Res {
    let sets = parse_setup_args(SetupCommand::Init, args)?.template_sets()?;
    let site = Site::here();
    let report = init_project(site.located()?, &sets)?;
    let lines = scaffold_summary_lines(&report);
    if lines.is_empty() {
        // Re-runnable: an already-initialized project is a silent no-op with a plain
        // confirmation, never a re-narration of every file left in place.
        println!("rigger init: already initialized; nothing to scaffold");
    } else {
        for line in lines {
            println!("{line}");
        }
    }
    // The starter-fleet pointer fires exactly when default agents were NEWLY
    // scaffolded (the empty-repo path): units 4 + 8 woven - the per-artifact report's
    // `new_agents` IS the scaffolded-new signal.
    if !report.new_agents.is_empty() {
        print_scaffold_pointer();
    }
    Ok(())
}

/// The git hooks directory for `root`, resolved via `git rev-parse --git-path hooks` (which
/// honors `core.hooksPath` and a worktree's `.git`-file indirection); `None` when discovery finds
/// no repository enclosing `root`, and an error naming git's refusal inside one. A relative path
/// git prints is resolved against `root` so the caller gets an absolute-enough path to write to.
fn git_hooks_dir(root: &Path) -> Result<Option<PathBuf>, String> {
    if rev_parse(root, Location::CommonDir)?.is_none() {
        return Ok(None);
    }
    let args = ["rev-parse", "--git-path", "hooks"];
    let out = subprocess::git_in(root)
        .and_then(|mut git| git.args(args).output())
        .map_err(|e| format!("git {} in {}: {e}", args.join(" "), root.display()))?;
    if !out.status.success() {
        return Err(format!(
            "git {} in {}: {}",
            args.join(" "),
            root.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    Ok(Some(if p.is_absolute() { p } else { root.join(p) }))
}

/// Install (or refresh) rigger's docs-checking `pre-commit` hook under `root`,
/// returning [what it did](InstallOutcome). The FS-facing wrapper around the pure
/// [`compose_precommit_bytes`]: it reads the current `pre-commit` (if any) AS BYTES, composes
/// the merged hook, and writes it ONLY when the merge changes something - so a `rigger setup`
/// rerun on an already-installed hook is a true no-op that does not even move the file's mtime
/// (the no-op-when-unchanged discipline of [`install_file_if_changed`], applied to a composer
/// that CHAINS rather than overwrites). The written hook is marked executable so git will
/// run it. Non-destructive by construction: an existing pre-commit hook is preserved - rigger's
/// block is chained in (inserted after the shebang, before the existing body), never clobbered -
/// and reading BYTES rather than a UTF-8 string keeps that guarantee even for a non-UTF-8 hook.
/// `None` when `root` lies in no repository ([`git_hooks_dir`]), which has no hook to install.
fn install_precommit_hook(
    root: &Path,
) -> Result<Option<InstallOutcome>, Box<dyn std::error::Error>> {
    let Some(hooks_dir) = git_hooks_dir(root)? else {
        return Ok(None);
    };
    std::fs::create_dir_all(&hooks_dir)?;
    let hook_path = hooks_dir.join("pre-commit");
    let existed = hook_path.exists();
    // Read the current hook as BYTES so a non-UTF-8 or otherwise unreadable existing hook is
    // preserved and chained rather than clobbered by a fresh script (the compose is byte-level;
    // d24-2-nonutf8-byte-compose-no-clobber).
    let existing = std::fs::read(&hook_path).ok();
    let merged = compose_precommit_bytes(existing.as_deref());
    if existing.as_deref() == Some(merged.as_slice()) {
        return Ok(Some(InstallOutcome::AlreadyCurrent));
    }
    std::fs::write(&hook_path, &merged)?;
    // Mark the hook executable so git runs it. A hook without the execute bit is silently
    // ignored, which would defeat the whole feature.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&hook_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&hook_path, perms)?;
    }
    Ok(Some(if existed {
        InstallOutcome::Refreshed
    } else {
        InstallOutcome::Installed
    }))
}

/// What an earlier build wrote for the symbols index and its `rigger-reindex` skill, relative to
/// the project root: the derived index directory and the installed skill. The code store serves
/// grounding now, so [`remove_retired_symbols_index`] deletes both.
const RETIRED_SYMBOLS_INDEX: [&str; 2] = [".rigger/symbols", ".claude/skills/rigger-reindex"];

/// Delete the [`RETIRED_SYMBOLS_INDEX`] entries under `root`, returning one line per entry it
/// removed. A project that never held them gets no line, so a `rigger setup` rerun stays a silent
/// no-op.
fn remove_retired_symbols_index(root: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    for rel in RETIRED_SYMBOLS_INDEX {
        let path = root.join(rel);
        if path.is_dir() {
            reap_then_remove_dir(&path, root);
            if !path.exists() {
                lines.push(format!(
                    "removed {rel}/: the symbols index is gone; the code store serves grounding"
                ));
            }
        }
    }
    lines
}

/// The workflow file an earlier `rigger setup` installed for an in-session workflow driver
/// rigger does not ship, relative to the project root. Setup deletes it, but only when
/// [`RETIRED_PROVENANCE`] beside it shows rigger installed it ([`remove_retired_driver_files`]).
const RETIRED_WORKFLOW: &str = ".claude/workflows/rigger.js";

/// The build-provenance sidecar an earlier `rigger setup` wrote beside [`RETIRED_WORKFLOW`],
/// relative to the project root: its presence is how setup knows rigger installed that workflow.
const RETIRED_PROVENANCE: &str = ".claude/workflows/.rigger-workflow-provenance";

/// The directory an earlier `rigger setup` provisioned the in-session workflow driver's Node
/// runtime into, relative to the project root, with its `node_modules`. Setup deletes it whole
/// ([`remove_retired_driver_files`]).
const RETIRED_DRIVER_DIR: &str = ".rigger/shim";

/// Delete what an earlier `rigger setup` installed for the in-session workflow driver, returning
/// one line to print per entry it removed or left, in order. [`RETIRED_WORKFLOW`] and
/// [`RETIRED_PROVENANCE`] go only together: with no provenance the workflow is not rigger's, so it
/// is left in place and named as left. The [`RETIRED_DRIVER_DIR`] tree goes whole, and
/// `.claude/workflows/` goes when the removals leave it empty. A project that never held them gets
/// no line and nothing is touched, so a `rigger setup` rerun stays a silent no-op. Rooted at `root`
/// so it is testable against a temp dir.
fn remove_retired_driver_files(root: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut removed = Vec::new();
    let mut left = Vec::new();
    let workflow = root.join(RETIRED_WORKFLOW);
    let provenance = root.join(RETIRED_PROVENANCE);
    if provenance.is_file() {
        for (rel, path) in [
            (RETIRED_WORKFLOW, &workflow),
            (RETIRED_PROVENANCE, &provenance),
        ] {
            if path.is_file() {
                std::fs::remove_file(path)?;
                removed.push(rel.to_string());
            }
        }
    } else if workflow.is_file() {
        left.push(format!(
            "left {RETIRED_WORKFLOW}: rigger did not install it (no {RETIRED_PROVENANCE} beside it)"
        ));
    }
    let dir = root.join(RETIRED_DRIVER_DIR);
    if dir.is_dir() {
        reap_then_remove_dir(&dir, &root.join(rigger::config::RIGGER_DIR));
        if !dir.exists() {
            removed.push(format!("{RETIRED_DRIVER_DIR}/"));
        }
    }
    let workflows = root.join(".claude").join("workflows");
    if !removed.is_empty() && std::fs::read_dir(&workflows).is_ok_and(|mut d| d.next().is_none()) {
        std::fs::remove_dir(&workflows)?;
        removed.push(".claude/workflows/".to_string());
    }
    Ok(removed
        .iter()
        .map(|path| {
            format!(
                "removed {path}: the in-session workflow driver is gone; `rigger run` drives runs"
            )
        })
        .chain(left)
        .collect())
}

/// What setup's report of an installed lookup hook says the hook does: the searches it bounces
/// and the combined lookup it bounces them toward, their escape hatch, then the `cat` it refuses.
const LOOKUP_HOOK_BOUNCES: &str = "a Grep tool call, or a `grep` command or `sed` or `awk` \
     pattern search, anywhere, now bounces toward the combined lookup, rigger_graph `lookup` \
     (end the command with a `# --literal` comment to proceed anyway), and a command whose `cat` \
     names no file and is given no input is refused";

/// The code store of the project `site` lies in, rooted where the stamp rule puts it: at the
/// root every worktree of its repository shares, read from the main checkout's HEAD whichever
/// worktree `site` is in; at the site's directory itself only where discovery finds no enclosing
/// repository. Git refusing inside a repository is an error, never a directory store.
#[cfg(feature = "symbols")]
pub(crate) fn project_code_store(site: &Site) -> Result<rigger::code_store::CodeStore, String> {
    Ok(match site.repository()? {
        Some(checkout) => rigger::code_store::CodeStore::in_repository(checkout.clone()),
        None => rigger::code_store::CodeStore::in_directory(&site.dir),
    })
}

/// A grounder's heads: the code store of the project its site lies in, found for each open
/// through the site that open reads ([`SiteOpens`]).
#[cfg(feature = "symbols")]
impl rigger_domain::code_view::OpenCodeView for SiteOpens<Site> {
    fn head(&self, worktree: &Path) -> Result<rigger_domain::code_view::Head, String> {
        self.open(|site| project_code_store(site)?.head(worktree))
    }
}

/// The code store the conductor asks to advance after each merge a run lands; `site` is the
/// desk's, the operator checkout the run started in, whose `HEAD` the store follows. None for a
/// project with no repository, where no merge lands, and in a build with no extractor; an error
/// when git refuses inside a repository.
#[cfg(feature = "symbols")]
pub(crate) fn run_code_store(site: &Site) -> Result<Option<Box<dyn AdvanceCodeStore>>, String> {
    Ok(site.repository()?.map(|checkout| {
        Box::new(rigger::code_store::CodeStore::in_repository(
            checkout.clone(),
        )) as Box<dyn AdvanceCodeStore>
    }))
}

/// Light-lane [`run_code_store`]: no extractor is compiled in, so there is no store to advance.
#[cfg(not(feature = "symbols"))]
pub(crate) fn run_code_store(_site: &Site) -> Result<Option<Box<dyn AdvanceCodeStore>>, String> {
    Ok(None)
}

/// What opening the project's code store from the caller's tree left.
pub(crate) struct CodeStoreOpened {
    /// Whether the open moved the stamp in force: an advance, or a first snapshot.
    pub(crate) moved: bool,
    /// Why the store still describes another tip than the head, when it does.
    behind: Option<String>,
    stamp_line: Box<dyn Fn() -> String>,
}

impl CodeStoreOpened {
    /// The stamp line: the store's honesty label ([`rigger::code_store::CodeStore::label`]) for the
    /// caller's tree,
    /// compared with the snapshot only when it is asked for.
    pub(crate) fn line(&self) -> String {
        (self.stamp_line)()
    }

    /// Say on stderr that a writer left the store behind the head, and why; silent when it is not.
    pub(crate) fn warn_if_behind(&self) {
        if let Some(behind) = &self.behind {
            eprintln!("warning: the code store was not advanced to the head ({behind})");
        }
    }
}

/// Opens the code store of the project the cwd lies in as `mode` says, advancing it to the
/// operator checkout's head; none in a build with no extractor, which keeps no code store.
#[cfg(feature = "symbols")]
pub(crate) fn open_project_code_store(
    mode: rigger_store::code::Mode,
) -> Result<Option<CodeStoreOpened>, String> {
    let site = Site::here();
    let store = project_code_store(&site)?;
    let tree = site.tree()?;
    let opened = store.open(mode)?;
    Ok(Some(CodeStoreOpened {
        moved: opened.moved,
        behind: opened.behind.as_ref().map(ToString::to_string),
        stamp_line: Box::new(move || format!("code store: {}", store.label(&opened, &tree))),
    }))
}

/// Light-lane [`open_project_code_store`]: no extractor is compiled in, so there is no store.
#[cfg(not(feature = "symbols"))]
pub(crate) fn open_project_code_store(
    _mode: rigger_store::code::Mode,
) -> Result<Option<CodeStoreOpened>, String> {
    Ok(None)
}

/// `rigger setup` is the FULL project setup: it does everything `rigger init` does
/// (scaffold `.rigger/` + install the session hook), installs every registry skill, the docs
/// pre-commit hook, the operator MCP entry and the session settings, and deletes what an
/// earlier setup installed for an in-session workflow driver rigger does not ship, and removes each
/// login entry whose program is gone ([`sweep`]). After it runs
/// the user drives the loop with `rigger run <spec> --base <ref>` with zero manual setup. Like
/// `rigger init`, it scaffolds from the gate template sets of the root `--template <dir>` names,
/// loaded and parsed before anything is written.
pub(crate) fn cmd_setup(args: &[String]) -> Res {
    let opts = parse_setup_args(SetupCommand::Setup, args)?;
    let sets = opts.template_sets()?;
    // Parsed before the store is resolved, which makes the root's `.rigger/` when absent, so a
    // set `parse_template_set` refuses leaves the project untouched.
    let parsed = parse_template_sets(&sets)?;
    let site = Site::here();
    // The directory setup scaffolds: the one it runs in, as the resolver read it.
    let root = site.located()?;
    // Read before the store is resolved too, so an agent file that does not parse leaves the
    // project untouched.
    let defined = defined_agent_ids(root)?;
    // The --agents collection is read and checked here too, so a collection the import refuses
    // on its own leaves the project untouched, and the scaffold writes no seed whose id it brings.
    let incoming = match &opts.agents_dir {
        Some(src) => stage_import(root, src)?,
        None => Vec::new(),
    };
    // The store setup pays the owed rebuild into ([`store_to_write_in`]): the root's, made there
    // when absent, or from a subdirectory or a linked worktree the one at the project root. It is
    // resolved before setup writes anything, so where that root holds none setup is refused
    // untouched.
    let (store, selection) = store_to_write_in(&site)?;
    // Each step is drift-aware and reports whether it changed anything, so setup is
    // safely re-runnable: it refreshes a drifted install and reports it, and a rerun
    // on an up-to-date repo changes nothing and prints nothing surprising (spec 05,
    // criterion 4).
    let scaffold = scaffold_project(root, &parsed, &defined, &incoming)?;
    // The workflow `scaffold_project` left in place declares whether the lookup hook is installed
    // or removed below; a workflow that does not parse fails setup here, loudly.
    let grep_guard = config_store::load_workflow(&root.join(RIGGER_DIR).join(WORKFLOW_FILE))?
        .defaults
        .grep_guard;
    // Advance the code store to the head before the rebuild, so a `graph.db` migrated to the
    // records-only fold never stands without the snapshot that answers its code.
    let code_store = open_project_code_store(rigger_store::code::Mode::Write)?;
    if let Some(opened) = &code_store {
        opened.warn_if_behind();
    }
    // Pay the one cold rebuild a `graph.db` owes (spec 101) - folded under an older fold rule, or
    // missing an event the log holds, in the cases `rebuild_owed_graph` names: the only command
    // that rebuilds it, because it is the verb every install already runs.
    let graph_rebuilt = rebuild_owed_graph(&site, &store, &selection)?;
    let retired = [
        remove_retired_driver_files(root)?,
        remove_retired_symbols_index(root),
    ]
    .concat();
    // Install EVERY skill in the registry (spec 20, unit 3; spec 68, criterion 1): each a
    // loadable front-door, with this repo's project overlay (base branch, specs location,
    // Global constraints) merged into the render, or, for a skill the project keeps its own
    // copy of under `.rigger/skills/`, that copy verbatim with no overlay (spec 121, criterion
    // 14); every other entry there is a stray, listed below. Drift-aware, so a rerun on an
    // up-to-date repo changes nothing.
    let skills = install_skills(root)?;
    // Install the docs-checking git pre-commit hook (spec 24): on `git commit` it runs
    // `rigger docs --check` and refuses the commit when a rendered output the repo tracks
    // differs from a fresh render or has unstaged changes, so a commit that changes a
    // documented code fact must carry its freshly rendered docs; it never writes or stages
    // anything itself. Drift-aware and non-destructive like the installs above - a rerun on
    // an already-installed hook changes nothing, an older build's managed block is replaced
    // in place, and any pre-existing pre-commit hook is chained, never clobbered.
    let hook = install_precommit_hook(root)?;
    // Register the operator's own MCP surface (spec 92, criterion 4: IN EVERY
    // SESSION'S HAND) - `.mcp.json` gains a `rigger` entry (`rigger mcp`) exposing
    // rigger_peers/rigger_ground/rigger_graph, and the three tools orchestrators talk by, to
    // THIS session - and, when the workflow
    // declares `defaults.grep_guard`, the PreToolUse hook that bounces a bare source grep
    // toward those tools and refuses a `cat` with nothing to read (removed when it does not).
    // Both drift-aware like every install above.
    let mcp_registered = install_operator_mcp(root)?;
    let lookup_hook = install_lookup_hook(root, grep_guard)?;
    // The hook that gives a session here what the project's other orchestrators say (spec 216),
    // drift-aware too.
    let tell_hook = install_into_claude_settings(root, hooks::install_tell_hook)?;
    // Register `rigger status --line` as the editor's status line command (spec 94, criterion
    // 5: THE STATUSLINE COMMAND) - so the line under the person's conversation and the
    // console's own bottom line are one text. Drift-aware like every install above.
    let status_line = install_status_line(root)?;

    // The --agents import (units 4 + 8 woven) is itself a REQUESTED change: it runs
    // before the silent-no-op check and always reports its outcome, so an import onto
    // an otherwise up-to-date repo is never silently skipped.
    let imported = if let Some(src) = &opts.agents_dir {
        let summary = import_agents(root, incoming)?;
        println!(
            "imported {} agent {} from {} into .rigger/agents/ ({} kept - already present)",
            summary.imported,
            if summary.imported == 1 {
                "file"
            } else {
                "files"
            },
            src.display(),
            summary.skipped,
        );
        true
    } else {
        false
    };
    // Each entry under `.rigger/skills/` that shadows no shipped skill is listed on EVERY setup,
    // so it prints before the silent-no-op check below (spec 121, criterion 14). A project copy
    // installed in place of a skill (`ProjectCopy`) is a state, not a change: it reads as
    // `AlreadyCurrent` at that check and in the report. Both paths in the line are root-relative
    // and spelled with `/` on every OS, like the report's `.claude/skills/` install lines.
    for stray in &skills.strays {
        println!(
            "{stray} shadows no shipped skill and installs nothing: a project copy is \
             {RIGGER_DIR}/{}, <name> a shipped skill's exact name",
            skill_source_rel("<name>")
        );
    }
    // Sweep the login entries whose program is gone ([`sweep`]), the reaper of an entry a run
    // registered with `--relaunch-at-login` whose binary was since uninstalled or moved. An entry
    // the sweep leaves, not in rigger's form or not removable, is said on EVERY setup, before the
    // silent-no-op check, like a stray; one it removed is a change, reported below. A host with
    // no login-start facility is passed over in silence, so a setup there stays a silent no-op:
    // there a run's register is refused, so no entry stands. Each entry setup cannot read, and a
    // directory of entries it cannot list, is said in one warning line on stderr, naming the path
    // and the error, and fails nothing.
    let swept = match sweep(&*login_start()) {
        Ok(swept) => swept,
        Err(Unlisted::NoFacility(_)) => Vec::new(),
        Err(unlisted) => {
            eprintln!("warning: {}", unlisted.line());
            Vec::new()
        }
    };
    for left in swept.iter().filter(|swept| !swept.is_change()) {
        match left {
            Swept::Unreadable { .. } => eprintln!("warning: {}", left.line()),
            _ => println!("{}", left.line()),
        }
    }

    let skill_changed = skills
        .outcomes
        .iter()
        .any(|(_, outcome)| outcome.is_change());
    let hook_changed = hook.is_some_and(InstallOutcome::is_change);
    let mcp_changed = mcp_registered.is_change();
    let lookup_hook_changed = lookup_hook.is_change();
    let status_line_changed = status_line.is_change();
    let code_store_moved = code_store.as_ref().is_some_and(|opened| opened.moved);
    let login_entry_removed = swept.iter().any(Swept::is_change);
    if !scaffold.changed()
        && !graph_rebuilt
        && retired.is_empty()
        && !login_entry_removed
        && !skill_changed
        && !hook_changed
        && !imported
        && !mcp_changed
        && !lookup_hook_changed
        && !tell_hook.is_change()
        && !status_line_changed
        && !code_store_moved
    {
        // A silent no-op: nothing drifted, so there is nothing to report.
        return Ok(());
    }

    // Surface the running binary's version + build provenance (spec 18) whenever setup
    // actually reports a change, so an agent can see which binary just (re)provisioned the
    // project. Printed AFTER the silent-no-op early return above, so a rerun that changed
    // nothing stays silent.
    println!("{}", version_line());

    // Narrate ONLY the scaffold artifacts this run actually (re)wrote - never a blanket
    // claim, so a gitignore-only repair reports the gitignore change alone.
    for line in scaffold_summary_lines(&scaffold) {
        println!("{line}");
    }
    for line in &retired {
        println!("{line}");
    }
    for removed in swept.iter().filter(|swept| swept.is_change()) {
        println!("{}", removed.line());
    }
    for (name, outcome) in &skills.outcomes {
        match outcome {
            InstallOutcome::Installed => {
                println!("installed the {name} skill (.claude/skills/{name}/SKILL.md)")
            }
            InstallOutcome::Refreshed => println!(
                "refreshed the drifted {name} skill (.claude/skills/{name}/SKILL.md) to match \
                 this rigger build"
            ),
            InstallOutcome::AlreadyCurrent | InstallOutcome::ProjectCopy => {}
        }
    }
    match hook {
        Some(InstallOutcome::Installed) => println!(
            "installed the docs pre-commit hook - each commit now checks every rendered docs \
             output this repo tracks against a fresh render, and refuses a drifted or \
             unstaged one"
        ),
        Some(InstallOutcome::Refreshed) => {
            println!("refreshed the docs pre-commit hook to match this rigger build")
        }
        Some(InstallOutcome::AlreadyCurrent | InstallOutcome::ProjectCopy) | None => {}
    }
    match mcp_registered {
        InstallOutcome::Installed => println!(
            "registered the rigger MCP server (.mcp.json: rigger mcp) - this session now has \
             rigger_peers/rigger_ground/rigger_graph tools, the same lookups a loop agent gets"
        ),
        InstallOutcome::Refreshed => {
            println!("refreshed the drifted rigger MCP server entry (.mcp.json) to match this rigger build")
        }
        InstallOutcome::AlreadyCurrent | InstallOutcome::ProjectCopy => {}
    }
    match lookup_hook {
        InstallOutcome::Installed => {
            println!("installed the graph-first lookup hook - {LOOKUP_HOOK_BOUNCES}")
        }
        InstallOutcome::Refreshed if grep_guard => println!(
            "installed the graph-first lookup hook into the existing settings.json - \
             {LOOKUP_HOOK_BOUNCES}"
        ),
        InstallOutcome::Refreshed => {
            println!("removed the graph-first lookup hook: `defaults.grep_guard` is not declared")
        }
        InstallOutcome::AlreadyCurrent | InstallOutcome::ProjectCopy => {}
    }
    if tell_hook.is_change() {
        println!(
            "installed the message hook (.claude/settings.json: rigger hook tell) - a session here \
             is given what the project's other orchestrators send with `rigger say`"
        );
    }
    match status_line {
        InstallOutcome::Installed => println!(
            "registered the rigger status line command (.claude/settings.json: statusLine -> \
             {}) - the editor's status bar now shows the same line `rigger \
             status` prints first",
            hooks::STATUS_LINE_COMMAND
        ),
        InstallOutcome::Refreshed => println!(
            "refreshed the drifted rigger status line command (.claude/settings.json) to match \
             this rigger build"
        ),
        InstallOutcome::AlreadyCurrent | InstallOutcome::ProjectCopy => {}
    }
    if let Some(opened) = code_store.filter(|opened| opened.moved) {
        println!("{}", opened.line());
    }
    // The starter-fleet pointer fires exactly when default agents were NEWLY
    // scaffolded (spec 05 line 57 clause 2): the per-artifact report's `new_agents`
    // is the scaffolded-new signal.
    if !scaffold.new_agents.is_empty() {
        print_scaffold_pointer();
    }
    // The orientation block closes the reported-change path: because it lives after the
    // silent-no-op early return above, a fully up-to-date rerun that changed nothing stays
    // quiet and never re-prints it (spec 05 crit 4: a rerun prints nothing surprising).
    print_orientation();
    Ok(())
}

/// How many events a graph rebuild reads from the log per batch: a batch is what it holds in memory
/// at once, never a transaction bound - the fold commits each batch in the bounded transactions its
/// graph cuts it into, and an interrupted rebuild resumes from the last of them committed.
const REBUILD_BATCH: usize = 10_000;

/// Rebuild the `graph.db` of the store `loc` that setup resolved at `site` ([`store_to_write_in`])
/// from the event log when it owes that rebuild (spec 101) - it was folded under an older fold
/// rule, or it misses an event the log holds, which setup finds by seeding the file's `caught_up`
/// cursor ([`Projector::seed_cursor`]): on a file not yet carrying
/// it, the seeding reads the file's ledger of folded positions against the log's live selection,
/// and the prefix it finds violated is owed - a position missing up to the bound the seeding names
/// and older than the catch-up horizon (every one on a server-backed log, whose stamps are taken on
/// another host's clock, so their skew moves nothing), an empty ledger beside a non-empty log, or a
/// non-empty one beside an empty log or past its head - saying so, naming the cause, reporting how
/// far along it is, and report whether it did. The owed mark an older binary's lost fold left
/// beside the file names no cause (spec 124, THE MARK). On a file that owes its rebuild for an
/// older fold rule, or whose rebuild's tail is unfinished, the seeding seeds no cursor and reads
/// only an old missing position as lost. A rebuild's own unfinished work - the shadow a stopped
/// rebuild left standing, or the tail past the cursor a swap put in place - is no owed cause: it is
/// paid with no `rebuilding graph.db ...: <cause>` line, still reporting how far along it is, and
/// so rewrites a `graph.db` that owes nothing - a resumable shadow resumed, one that is not
/// resumable refolded from the start, a tail finished ([`Projector::rebuild`]). Only a `graph.db`
/// that owes nothing and holds no unfinished rebuild is not rebuilt; a NEW rebuild is refused while
/// the run is live (below). With no `graph.db` - a cold start - the owed mark a removed one left
/// behind is dropped first, since it speaks of the removed file alone, and setup makes that file:
/// seeded at 0 beside an empty log, whose `events.db` it never makes, and rebuilt beside a
/// non-empty one. The rebuild folds the log's live selection - the rows `rigger reset --derived`
/// keeps - into a shadow file whose pruned copy replaces `graph.db` in one step
/// ([`Projector::rebuild`]), streaming the log once, resuming an interrupted rebuild from its last
/// committed transaction and finishing exactly the tail of one interrupted after its swap.
///
/// Setup opens `graph.db` for write once, under the rebuild lock ([`open_graph_for_write`]): the
/// file it seeds, rebuilds and catches up is that one, made by that open on a cold start. After the
/// rebuild, or with none owed, setup folds the file forward from its `caught_up` cursor to the
/// log's head (spec 124, ONE PROCEDURE, [`catch_up_to_head`]) and says how that ended, unless the
/// seeding met another writer's write lock; the catch-up reads the log through the store the
/// projector opens for itself at its first call, a second open of the log the seeding and the
/// rebuild read. A catch-up stopped at a failure fails
/// setup with the line naming the position it stopped at.
///
/// A NEW rebuild - one whose pay starts a fresh shadow and folds the log from its start
/// ([`Projector::rebuild_starts_fresh`]): a cause owed beside no standing shadow, a swapped-in
/// tail standing or not, or a standing shadow that is not resumable, an older-rule binary's among
/// them - is refused while the run is live, a driver of this clone's at work on it (spec 124): through
/// `refuse_if_live`, over the log the rebuild reads, this project's `.rigger`
/// and its store selection, with the scratch configuration, registry and clock
/// [`ResetEnv::resolve`] reads only once such a rebuild is owed. Setup then fails with
/// [`live_run_rebuild_refusal`]'s text, offering no override, and otherwise holds the step lock the
/// probe took, making `.rigger/step.lock` where none stands, until the rebuild returns. `graph.db`
/// is this clone's own, so another clone's driver on a record they share holds back no rebuild:
/// what it records meanwhile is folded with the rest of the log. Resuming a
/// resumable shadow, cause or not, and finishing a tail no cause is owed beside are exempt and run
/// beside a live run, and a `graph.db` whose pay starts no fresh shadow reads no liveness.
///
/// Once an orphaned mark is dropped, and before it reads or writes anything else, it takes the
/// rebuild lock on `graph.db.lock` ([`Projector::lock_rebuild`]), making that zero-byte file
/// beside `graph.db` if it is not there, and holds it until the rebuild is paid or found not
/// owed: while another holds it - a rebuild, whatever phase it is in, or a `rigger reset` - this
/// setup is refused at once with the one refusal text naming the lock, having opened no graph file
/// and made none.
///
/// On the sqlite backend, once the rebuild is paid or found not owed, setup deletes the derived
/// events the log still holds, under the same rebuild lock ([`delete_derived_once_rebuilt`]), and
/// gives the log the indexes of its records it lacks ([`index_records_once_rebuilt`]); a log whose
/// record moved onto a server ([`rigger::eventstore::sqlite::Store::moved_to`]) it leaves as it stands.
fn rebuild_owed_graph(
    site: &Site,
    loc: &StoreLocation,
    selection: &StoreSelection,
) -> Result<bool, Box<dyn std::error::Error>> {
    let graph_db = loc.file("graph.db");
    Projector::forget_orphaned_mark(&graph_db)?;
    let held = Projector::lock_rebuild(&graph_db)?;
    // The scaffold may just have minted the durable identity: the log moves to it first (the
    // migration every run driver performs on open), so the rebuild reads the history the legacy
    // namespace still holds.
    migrate_identity_at(loc, Some(&held))?;
    let project = loc.identity_in(site)?;
    let graph_error = |e: rigger::eventstore::Error| contextgraph::Error(e.to_string());
    // A NEW rebuild - one whose pay starts a fresh shadow - is refused while the run is live (spec
    // 124), by the signals of a driver of this clone's at work, over this store's log, its scratch
    // configuration, registry and clock read only once the pay would start one, so a setup whose
    // pay starts none reads none of them.
    let refuse = |log: &dyn EventStore| {
        refuse_if_live(
            loc,
            selection,
            &ResetEnv::resolve(loc)?,
            log,
            DriversOf::ThisClone,
            live_run_rebuild_refusal,
        )
    };
    // The one write open of `graph.db` this setup makes, under the rebuild lock: the file it seeds,
    // rebuilds and catches up, with the catch-up's log installed.
    let graph = open_graph_for_write(loc, &project, selection)?;
    match selection {
        sqlite @ StoreSelection::Sqlite => {
            // A project with no run recorded has no log file: its log is read as the empty one it
            // is, so setup never makes `events.db`.
            let events_db = loc.record();
            let store = open_sqlite_store(sqlite.log_file(&events_db))?;
            let prefix = Namespaced::prefix_for(&project);
            let identity = rigger::ingest::derived_index_identity();
            let log = Namespaced::new(&store, &project);
            let rebuilt = pay_owed_rebuild(
                &held,
                &graph,
                &log,
                SeedingReads {
                    live: &mut |sink| {
                        store
                            .read_live_positions(
                                &prefix,
                                conductor::STREAM,
                                &identity,
                                REBUILD_BATCH,
                                &mut |positions| {
                                    sink(positions)
                                        .map_err(|e| rigger::eventstore::Error::Backend(e.0))
                                },
                            )
                            .map_err(graph_error)
                    },
                    stamp_of: &mut |at| store.recorded_at(at).map_err(graph_error),
                },
                &mut |after, sink| {
                    store
                        .read_live_selection(
                            &prefix,
                            conductor::STREAM,
                            &identity,
                            after,
                            REBUILD_BATCH,
                            &mut |events, head| {
                                sink(events, head)
                                    .map_err(|e| rigger::eventstore::Error::Backend(e.0))
                            },
                        )
                        .map_err(graph_error)
                },
                &refuse,
            )?;
            let refuse_live = || {
                refuse_if_live(
                    loc,
                    selection,
                    &ResetEnv::resolve(loc)?,
                    &log,
                    DriversOf::EveryClone,
                    live_run_delete_refusal,
                )
            };
            // The file of a record that moved is left as the move read it.
            if store.moved_to()?.is_some() {
                return Ok(rebuilt);
            }
            let stream = run_stream_of(&project);
            let lines = delete_derived_once_rebuilt(&store, &stream, &refuse_live)
                .into_iter()
                .chain(index_records_once_rebuilt(&store, &refuse_live));
            for line in lines {
                println!("{line}");
            }
            Ok(rebuilt)
        }
        // A server-backed log has no compaction plan (`rigger reset --derived` is sqlite-only), so
        // its live selection is its run stream as it stands: its positions are read through the
        // store interface alone, and a rebuild reads each of its events once. Its store stamps are
        // taken on the server's clock, not this host's, so the seeding is handed none: the
        // server's skew moves nothing, and every position the file misses counts old.
        selection => {
            let backend = resolve_store(selection, &loc.record())?;
            let store = Namespaced::new(backend.as_ref(), &project);
            let mut positions =
                contextgraph::sqlite::stream_positions(&store, conductor::STREAM, REBUILD_BATCH);
            let mut source =
                contextgraph::sqlite::stream_source(&store, conductor::STREAM, REBUILD_BATCH);
            pay_owed_rebuild(
                &held,
                &graph,
                &store,
                SeedingReads {
                    live: &mut positions,
                    stamp_of: &mut |_| Ok(None),
                },
                &mut source,
                &refuse,
            )
        }
    }
}

/// The delete `rigger setup` runs once the graph it rebuilt stands in place of the old one: every
/// derived event `stream` of `store` still holds, deleted through the one body `rigger reset
/// --derived` runs ([`delete_derived_events`]), answering the lines to print. It reads no liveness
/// and touches nothing when the stream holds no derived event, so a store with none - a project
/// with no `events.db` among them - is left as it stands; otherwise it asks `refuse_live` first
/// and holds the step lock its probe took while it deletes. A live run, or a probe or delete that
/// fails, deletes nothing and fails nothing: the graph is already paid, so setup carries on with
/// a line naming why and `rigger reset --derived`, which deletes them once rerun.
fn delete_derived_once_rebuilt(
    store: &rigger::eventstore::sqlite::Store,
    stream: &str,
    refuse_live: &dyn Fn() -> Result<Option<HeldLock>, Box<dyn std::error::Error>>,
) -> Vec<String> {
    let deleted = store
        .count_derived(stream)
        .map_err(Into::into)
        .and_then(|held| match held {
            0 => Ok(Vec::new()),
            _ => refuse_live().and_then(|_step_lock| delete_derived_events(store, stream)),
        });
    deleted.unwrap_or_else(|e| {
        vec![format!(
            "rigger setup: deleted no derived event from the event log - {e}; run `rigger reset \
             --derived` to delete them"
        )]
    })
}

/// An index of the log's records `rigger setup` gives an event log recorded before it: how a store
/// answers whether it holds the index and how it is built, what it indexes, and what a read costs
/// without it.
type RecordIndex = (
    fn(&rigger::eventstore::sqlite::Store) -> Result<bool, rigger::eventstore::Error>,
    fn(&rigger::eventstore::sqlite::Store) -> Result<(), rigger::eventstore::Error>,
    &'static str,
    &'static str,
);

/// The indexes `rigger setup` gives an event log recorded before them once the graph it rebuilt
/// stands: of its record ids ([`rigger::eventstore::sqlite::Store::index_record_ids`]) and of its
/// questions ([`rigger::eventstore::sqlite::Store::index_questions`]), answering the lines to print.
/// It reads no liveness and touches nothing for an index the log holds, so a new log - and a
/// project with no `events.db` - is left as it stands; for each it lacks it asks `refuse_live` first
/// and holds the step lock its probe took while it indexes. A live run, or a probe or index that
/// fails, indexes nothing and fails nothing: a read answers the same without the index, so setup
/// carries on with a line naming why, and the next setup with no live run indexes it.
fn index_records_once_rebuilt(
    store: &rigger::eventstore::sqlite::Store,
    refuse_live: &dyn Fn() -> Result<Option<HeldLock>, Box<dyn std::error::Error>>,
) -> Vec<String> {
    use rigger::eventstore::sqlite::Store;
    let indexes: [RecordIndex; 2] = [
        (
            Store::has_record_index,
            Store::index_record_ids,
            "record ids",
            "a record read scans its types",
        ),
        (
            Store::has_question_index,
            Store::index_questions,
            "questions",
            "a status and the dashboard scan every decision",
        ),
    ];
    let line = |(held, index, what, without): RecordIndex| {
        let indexed = || -> Result<Option<String>, Box<dyn std::error::Error>> {
            if held(store)? {
                return Ok(None);
            }
            let _step_lock = refuse_live()?;
            index(store)?;
            Ok(Some(format!(
                "rigger setup: indexed the event log's {what}"
            )))
        };
        indexed().unwrap_or_else(|e| {
            Some(format!(
                "rigger setup: did not index the event log's {what} - {e}; {without} until a setup \
                 with no live run indexes them"
            ))
        })
    };
    indexes.into_iter().filter_map(line).collect()
}

/// What the live-run refusal of setup's delete of the derived events, and of its indexes of the
/// log's records, says, `reasons` being what the live-writer probe names, joined: the run is
/// live, so the step waits for it to stop.
fn live_run_delete_refusal(reasons: &str) -> String {
    format!("the run is live ({reasons})")
}

/// The two reads of the log that seed `graph.db`'s `caught_up` cursor ([`Projector::seed_cursor`],
/// spec 124, THE CURSOR AND ITS SEEDING): the positions of its live selection, and the store stamp
/// of the event it holds at a position.
struct SeedingReads<'r, 's> {
    live: &'r mut contextgraph::sqlite::PositionSource<'s>,
    stamp_of: &'r mut contextgraph::sqlite::StampLookup<'s>,
}

/// The live-run refusal a new rebuild of `graph.db` meets: [`refuse_if_live`] over the log it is
/// handed, counting this clone's own driver alone, answering the step lock its probe took, still
/// held, or the refusal.
type LiveRunRefusal<'a> =
    dyn Fn(&dyn EventStore) -> Result<Option<HeldLock>, Box<dyn std::error::Error>> + 'a;

/// The refusal `rigger setup` fails with when a new rebuild of `graph.db` is owed while the run is
/// live, this clone's own driver at work (spec 124, CATCH-UP LINES), `reasons` being what the
/// live-writer probe names, joined. It
/// offers no override: `--force-live` is `rigger reset --derived`'s alone.
fn live_run_rebuild_refusal(reasons: &str) -> String {
    format!(
        "rigger setup: refusing to rebuild graph.db while the run is live - {reasons}; stop the \
         run's driver, run rigger setup, then relaunch the run by adoption"
    )
}

/// Seed the `caught_up` cursor of `graph`, the `graph.db` whose rebuild lock is `held`, against the
/// log through `seeding`, handed the head of `log` read once here and its missing positions aged
/// against the clock read once here ([`Projector::seed_cursor`]); read why the file owes its
/// rebuild ([`contextgraph::sqlite::causes_once_seeded`]) - the older fold rule the file records
/// ([`Projector::owed_because`]), and the lost fold ([`contextgraph::OWED_LOST_FOLD`]) when the
/// seeding ran and found the prefix violated;
/// when the pay starts a NEW rebuild, a fresh shadow the log is folded into from its start
/// ([`Projector::rebuild_starts_fresh`]) - a cause owed beside no standing shadow, a swapped-in
/// tail standing or not, or a standing shadow that is not resumable - ask `refuse_if_live` of `log`
/// and fail with its refusal while the run is live, before any line is printed or the file
/// rewritten, else hold the step lock its probe took until the rebuild returns; say so naming each
/// cause, and pay it by rebuilding from `source`, the log's live selection ([`Projector::rebuild`]),
/// which also pays a rebuild's own unfinished work with no
/// cause to name, since neither the file's records nor the seeding names it: a standing shadow,
/// resumed when it is resumable and else refolded from the start, or a swapped-in cursor's tail,
/// finished - the resume and the tail with no liveness asked, so beside a live run too; print how
/// far along the rebuild is, what its run-closure prune removed from the rebuilt graph
/// ([`pruned_line`], as `rigger reset --runs` words its own); then, when the seeding met another writer's write lock
/// ([`contextgraph::sqlite::Seeding::Skipped`]), that the catch-up was not started, the next setup
/// seeding the file (spec 124, CATCH-UP LINES), and otherwise fold the file forward from its cursor
/// to the log's head ([`catch_up_to_head`]), saying how that ended; then, rebuilt or not, how many
/// events the file records passed over, by cause, whenever it records any
/// ([`Projector::passed_over`], spec 124, CATCH-UP LINES); then remove the owed mark an older
/// binary's lost fold left beside the file once it carries `caught_up`, whether or not the seeding
/// was contended or the catch-up stopped ([`Projector::forget_cursored_mark`], spec 124, THE MARK);
/// and report whether it rebuilt. A catch-up that stopped at a failure fails setup with the line
/// naming where it stopped, whatever the passed-over read or the removal answered - a mark left
/// standing is no cause, and the next setup's removal retries it; only when the catch-up did not
/// stop at a failure is a failed passed-over read setup's failure, and after it a mark the removal
/// cannot remove, naming the mark.
fn pay_owed_rebuild(
    held: &contextgraph::sqlite::RebuildLock,
    graph: &Projector,
    log: &dyn EventStore,
    seeding: SeedingReads,
    source: &mut contextgraph::sqlite::RebuildSource,
    refuse_if_live: &LiveRunRefusal,
) -> Result<bool, Box<dyn std::error::Error>> {
    let seeded = graph.seed_cursor(
        seeding.live,
        seeding.stamp_of,
        log.log_head()?,
        std::time::SystemTime::now(),
    )?;
    let causes = contextgraph::sqlite::causes_once_seeded(graph.owed_because()?, &seeded);
    let owed = !causes.is_empty();
    // A NEW rebuild - one whose pay starts a fresh shadow and folds the log from its start - is
    // refused while the run is live, and the step lock the probe took is held until the rebuild
    // returns. Resuming a resumable shadow, or finishing a tail no cause is owed beside, is exempt
    // and asks no liveness, so it runs beside a live run.
    let _step_lock = if graph.rebuild_starts_fresh(held, owed)? {
        refuse_if_live(log)?
    } else {
        None
    };
    if owed {
        println!(
            "rebuilding graph.db from the event log: {}, so the log's live selection is refolded \
             once",
            causes.join(", and ")
        );
    }
    let mut printed = 0;
    let rebuilt = graph.rebuild(held, owed, source, &mut |at| {
        if let Some(line) = rebuild_progress_line(at, &mut printed) {
            println!("{line}");
        }
    })?;
    if let Some(rebuilt) = rebuilt {
        println!("rebuilt graph.db from the event log");
        println!("{} from the rebuilt graph", pruned_line(&rebuilt.pruned));
        if rebuilt.log_held {
            println!(
                "graph.db's write-ahead log was still held by a reader after {}, so it keeps its \
                 size until the last connection to graph.db closes",
                rigger::sqlite::truncate_bound()
            );
        }
    }
    let caught_up = if seeded == contextgraph::sqlite::Seeding::Skipped {
        println!(
            "graph.db catch-up was not started: another writer holds the write lock - the next \
             rigger setup starts it"
        );
        Ok(None)
    } else {
        catch_up_to_head(&mut || graph.catch_up())?
    };
    if let Ok(Some(line)) = &caught_up {
        println!("{line}");
    }
    let passed = graph.passed_over();
    if let Ok(passed) = &passed {
        if let Some(by_cause) = passed_over_by_cause(passed) {
            println!(
                "passed over {} event(s) the fold could not fold {by_cause}, recorded as folded - \
                 {}",
                passed.total(),
                PASSED_OVER_RETRIED
            );
        }
    }
    let forgotten = graph.forget_cursored_mark();
    // A catch-up that stopped at a failure is setup's failure first, whatever the passed-over
    // read or the mark's removal answered, so its line and position are never masked.
    if let Err(stopped) = caught_up {
        return Err(stopped.into());
    }
    passed?;
    forgotten?;
    Ok(rebuilt.is_some())
}

/// Fold `graph.db` forward from its `caught_up` cursor to the log's head (spec 124, ONE
/// PROCEDURE): call `catch_up` while a call answers [`CatchUp::Advanced`], and answer, once one
/// answers anything else, what `rigger setup` says of it (CATCH-UP LINES). `Ok` carries the line
/// setup prints and exits zero beside: that it caught the file up, counting the positions the
/// calls recorded, for a call that reached the head once any was recorded; where another writer
/// stopped a call ([`CatchUp::Skipped`]); and none for a call that reached the head with nothing
/// recorded, or for a file that folds no catch-up of its own ([`CatchUp::Inert`]), whose rebuild
/// setup runs before this. `Err` carries the line setup fails with, for a call that stopped at a
/// failure ([`CatchUp::Failed`]). A failure to read the file's own standing is the outer error.
fn catch_up_to_head(
    catch_up: &mut dyn FnMut() -> Result<CatchUp, contextgraph::Error>,
) -> Result<Result<Option<String>, String>, contextgraph::Error> {
    let mut recorded_by_the_calls = 0;
    loop {
        return Ok(match catch_up()? {
            CatchUp::Advanced { recorded } => {
                recorded_by_the_calls += recorded;
                continue;
            }
            CatchUp::AtHead => Ok((recorded_by_the_calls > 0).then(|| {
                format!(
                    "caught graph.db up with the event log: folded {recorded_by_the_calls} \
                     event(s) it missed"
                )
            })),
            CatchUp::Inert(_) => Ok(None),
            CatchUp::Skipped { at } => Ok(Some(catch_up_stopped(
                at,
                "another writer holds the write lock or advanced the cursor past this call's \
                 read - the next fold through the folding store or the next rigger setup \
                 continues it",
            ))),
            CatchUp::Failed { at, error } => Err(catch_up_stopped(
                at,
                &format!("{error} - rerun rigger setup once the cause is fixed"),
            )),
        });
    }
}

/// The line `rigger setup` says its catch-up of `graph.db` stopped with, at the position `at` its
/// last call read, or would read, its page from, for the reason `why` (spec 124, CATCH-UP LINES).
fn catch_up_stopped(at: rigger::eventstore::Position, why: &str) -> String {
    format!("graph.db catch-up stopped at position {at}: {why}")
}

/// The progress line a graph rebuild prints at `at`, if any: one each time a batch carries it into
/// a tenth of the log beyond `printed` (the last tenth it printed, which this advances), so a long
/// rebuild reports how far along it is in at most ten lines however long the log is. How far is
/// measured in log positions from where this rebuild started, because the rows it folds are a
/// selection of them; a log holding nothing past that start is wholly folded.
fn rebuild_progress_line(
    at: contextgraph::sqlite::RebuildProgress,
    printed: &mut u64,
) -> Option<String> {
    let percent = (at.through.saturating_sub(at.start) * 100)
        .checked_div(at.head.saturating_sub(at.start))
        .unwrap_or(100);
    let tenth = percent / 10;
    if tenth <= *printed {
        return None;
    }
    *printed = tenth;
    Some(format!(
        "rebuilt {} events, through position {} of {} ({percent}%)",
        at.folded, at.through, at.head
    ))
}

/// Install or remove the graph-first lookup hook, as the workflow's `defaults.grep_guard`
/// (`grep_guard`) declares it. Declared, it merges the PreToolUse hook that runs
/// `rigger grep-guard` into `.claude/settings.json` ([`hooks::install_grep_guard`]), replacing an
/// entry under a drifted matcher; undeclared, it strips rigger's own entry
/// ([`hooks::remove_grep_guard`]), reading `settings.json` only when it exists and creating no
/// `.claude/` directory. Drift-aware and non-destructive like every other `rigger setup`
/// install: idempotent, and every other PreToolUse hook (for a different matcher, a different
/// tool, something a person or another tool installed) is preserved untouched.
///
/// The same three-state contract every other `rigger setup` install artifact has:
/// absent settings.json -> `Installed` (a fresh file, our block its first content),
/// an existing settings.json the install or the removal changes -> `Refreshed` (the FILE
/// existed, mirroring [`install_operator_mcp`]'s `existed` distinction: the install added or
/// re-matched our entry, or the removal stripped it), a file the edit leaves as it is, or no
/// file with the guard undeclared -> `AlreadyCurrent` (a silent no-op).
fn install_lookup_hook(
    root: &Path,
    grep_guard: bool,
) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    install_into_claude_settings(
        root,
        if grep_guard {
            hooks::install_grep_guard
        } else {
            hooks::remove_grep_guard
        },
    )
}

/// Merge an entry into the project's `.claude/settings.json` - see [`install_into`], which
/// creates `.claude/` only when it writes the file.
fn install_into_claude_settings(
    root: &Path,
    merge: impl FnOnce(&[u8]) -> Result<Vec<u8>, hooks::Error>,
) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    install_into(&root.join(".claude").join("settings.json"), merge)
}

/// Idempotently merge an entry into the JSON file at `path`: `merge` maps its current bytes
/// (empty when absent) to the merged ones, and the file is rewritten only when they differ,
/// creating its parent directory first - reporting whether the entry was already current,
/// refreshed in place, or newly installed. An edit that changes nothing writes nothing, so it
/// creates no directory either.
fn install_into(
    path: &Path,
    merge: impl FnOnce(&[u8]) -> Result<Vec<u8>, hooks::Error>,
) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    let existed = path.exists();
    let existing = std::fs::read(path).unwrap_or_default();
    let merged = merge(&existing)?;
    if merged == existing {
        return Ok(InstallOutcome::AlreadyCurrent);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, &merged)?;
    Ok(if existed {
        InstallOutcome::Refreshed
    } else {
        InstallOutcome::Installed
    })
}

/// Register [`hooks::STATUS_LINE_COMMAND`] as the editor's status line (spec 94, criterion 5): merges
/// `.claude/settings.json`'s `statusLine` key via [`hooks::install_status_line`]. Drift-aware
/// and non-destructive like every other `rigger setup` install (see
/// [`install_operator_mcp`]'s identical `existed`/byte-compare shape - `statusLine` has no
/// per-tool namespacing to preserve, so, like the `mcpServers` entry there, rigger owns this
/// key exclusively and self-heals a drifted one unconditionally).
///
/// The same three-state contract every other `rigger setup` install artifact has: absent
/// settings.json -> `Installed`, an existing settings.json gaining or self-healing the key ->
/// `Refreshed`, already carrying the exact command -> `AlreadyCurrent` (a silent no-op).
fn install_status_line(root: &Path) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    install_into_claude_settings(root, |existing| {
        hooks::install_status_line(existing, hooks::STATUS_LINE_COMMAND)
    })
}

/// Install the operator's own MCP surface (spec 92, criterion 4): merges a
/// `rigger` entry (`rigger mcp`, see [`cmd_mcp`]) into `.mcp.json`'s `mcpServers`, so the
/// interactive session gets `rigger_peers`/`rigger_ground`/`rigger_graph` as tools -  the
/// same three lookups a loop agent has - instead of a shell, and `rigger_say`/`rigger_listen`/
/// `rigger_messages` to talk with the project's other orchestrators by (spec 223). Drift-aware like every other
/// install (see [`hooks::install_mcp_server`]): a stale entry from an older build
/// self-heals, every OTHER server entry and top-level key in `.mcp.json` survives
/// untouched.
fn install_operator_mcp(root: &Path) -> Result<InstallOutcome, Box<dyn std::error::Error>> {
    install_into(&root.join(".mcp.json"), |existing| {
        hooks::install_mcp_server(existing, hooks::MCP_SERVER_NAME, "rigger", &["mcp"])
    })
}

/// Parsed `rigger init` and `rigger setup` options. Neither takes a positional argument:
/// `--template <dir>` names the template root whose `scaffold/` holds the gate template sets
/// (spec 125), and `--agents <dir>`, setup's alone, the local directory a starting agent fleet is
/// imported from (spec 05).
#[derive(Debug, Default)]
struct SetupOpts {
    template: Option<PathBuf>,
    agents_dir: Option<PathBuf>,
}

impl SetupOpts {
    /// The gate template sets the `--template` root holds, read by [`load_template_sets`]; none
    /// when no root was given.
    fn template_sets(&self) -> Result<Vec<TemplateSet>, String> {
        self.template
            .as_deref()
            .map_or(Ok(Vec::new()), load_template_sets)
    }
}

/// The command whose arguments [`parse_setup_args`] reads: it names itself in each refusal and
/// declares which flags it takes.
#[derive(Debug, Clone, Copy)]
enum SetupCommand {
    Init,
    Setup,
}

impl SetupCommand {
    /// Whether the command takes `--agents <dir>`: setup alone imports an agent fleet.
    fn takes_agents(self) -> bool {
        matches!(self, Self::Setup)
    }
}

impl std::fmt::Display for SetupCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Init => "init",
            Self::Setup => "setup",
        })
    }
}

/// Parse the arguments of `rigger <command>`: `--template <dir>` for both commands and `--agents
/// <dir>` for the one that [takes it](SetupCommand::takes_agents), each directory kept as typed
/// and a repeated flag's last value winning. An unknown argument or a flag with no value is
/// refused naming `command`, never skipped.
fn parse_setup_args(command: SetupCommand, args: &[String]) -> Result<SetupOpts, String> {
    let mut opts = SetupOpts::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--template" => {
                let dir = it
                    .next()
                    .ok_or(format!("{command}: --template needs a directory argument"))?;
                opts.template = Some(PathBuf::from(dir));
            }
            "--agents" if command.takes_agents() => {
                let dir = it.next().ok_or(format!(
                    "{command}: --agents needs a directory argument (a local checkout of an \
                     agent collection)"
                ))?;
                opts.agents_dir = Some(PathBuf::from(dir));
            }
            other => return Err(format!("{command}: unknown argument {other:?}")),
        }
    }
    Ok(opts)
}

/// The outcome of an agent import: how many `.md` files were newly written into
/// `.rigger/agents/` and how many were kept untouched because a file of that name
/// already existed (import never overwrites).
#[derive(Debug, Default, PartialEq, Eq)]
struct ImportSummary {
    imported: usize,
    skipped: usize,
}

/// One `.md` file of the agent collection `rigger setup --agents` imports ([`stage_import`]).
struct IncomingAgent {
    /// The file's name, which the import writes it under in `.rigger/agents/`.
    name: String,
    /// The file's content with its identity field normalized ([`normalize_identity`]) beside the
    /// agent that content parses to, or `None` when `.rigger/agents/` already held a file of its
    /// name when the collection was read, so the import keeps that file and reads none of this
    /// one.
    staged: Option<(String, config::AgentDef)>,
}

/// Read the starting agent fleet a local collection directory `src` holds, for [`import_agents`]
/// to write into `<root>/.rigger/agents/` (spec 05: offline - no network access in setup; the
/// user clones the collection themselves), writing nothing: each `.md` file in `src`, in name
/// order, with its identity frontmatter field normalized to Rigger's `id:` and parsed by the
/// loader's own parse, but for a file whose name `.rigger/agents/` already holds, which is read
/// no further. It fails naming a file that cannot be read or does not parse, and on a staged
/// agent with an empty id or two of one id ([`config::index_agents`], the rule `config::load`
/// applies), so a command reads it before its first write and a collection refused on its own
/// leaves the project untouched.
fn stage_import(root: &Path, src: &Path) -> Result<Vec<IncomingAgent>, Box<dyn std::error::Error>> {
    let dest = project_agents_dir(root);

    // Collect the source `.md` files, SURFACING (never silently dropping) any directory
    // entry that fails to stat - a collection with an unreadable file must fail the
    // import loudly, not import a short count under a success message. Sorted so the log
    // and any first-error are stable across filesystems.
    let mut md_files: Vec<std::path::PathBuf> = Vec::new();
    for entry in std::fs::read_dir(src)
        .map_err(|e| format!("setup --agents: cannot read {}: {e}", src.display()))?
    {
        let entry = entry.map_err(|e| {
            format!(
                "setup --agents: reading an entry under {}: {e}",
                src.display()
            )
        })?;
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) == Some("md") {
            md_files.push(path);
        }
    }
    md_files.sort();

    let mut incoming = Vec::new();
    for path in md_files {
        let name = path
            .file_name()
            .and_then(|x| x.to_str())
            .ok_or_else(|| {
                format!(
                    "setup --agents: non-UTF-8 file name under {}",
                    src.display()
                )
            })?
            .to_string();
        if dest.join(&name).exists() {
            incoming.push(IncomingAgent { name, staged: None });
            continue;
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("setup --agents: read {name}: {e}"))?;
        let normalized =
            normalize_identity(&raw).map_err(|e| format!("setup --agents: {name}: {e}"))?;
        // Parse structurally as we stage, so a malformed file's error names it (the same
        // parse the loader uses).
        let parsed = config::parse_agent(normalized.as_bytes())
            .map_err(|e| format!("setup --agents: {name}: {e}"))?;
        incoming.push(IncomingAgent {
            name,
            staged: Some((normalized, parsed)),
        });
    }
    // The staged agents alone by the SAME rule `config::load` enforces - a non-empty, unique
    // id per agent - so two files of one id refuse before the scaffold weighs a seed against
    // either.
    config::index_agents(incoming.iter().filter_map(|agent| {
        let (_, def) = agent.staged.as_ref()?;
        Some((agent.name.clone(), def.clone()))
    }))?;
    Ok(incoming)
}

/// Write `incoming`, the collection [`stage_import`] read, into `<root>/.rigger/agents/`, each
/// staged file under its own name. A file whose name `.rigger/agents/` holds by now - before the
/// collection was read, or a seed [`scaffold_project`] wrote since - is KEPT untouched (import
/// never overwrites, so a re-run - or importing over the scaffolded fleet - is safe) and counted
/// as skipped. The result is validated by the SAME `config::load` `rigger validate` runs, so an
/// import that breaks the project fails loudly. Rooted at `root` so it is testable against a
/// temp dir.
fn import_agents(
    root: &Path,
    incoming: Vec<IncomingAgent>,
) -> Result<ImportSummary, Box<dyn std::error::Error>> {
    let dest = project_agents_dir(root);
    std::fs::create_dir_all(&dest)?;

    // The prospective fleet: the agents already on disk plus the ones this import would
    // add. An agent on disk - the operator's own, or a seed an earlier setup wrote - can
    // share an id with a staged file under a DIFFERENT filename: past the filename-only
    // overwrite guard, but a duplicate id `config::load` rejects. We therefore validate
    // the whole prospective fleet BEFORE writing anything (below), so a collision aborts
    // the import atomically instead of leaving half the files on disk to brick every
    // later load.
    let fleet: Vec<(String, config::AgentDef)> = config_store::read_agents_dir(&dest)
        .map_err(|e| format!("setup --agents: reading the existing fleet: {e}"))?;

    // Pass 1: keep each file whose name is taken, writing nothing yet.
    let mut summary = ImportSummary::default();
    let mut to_write: Vec<(String, String, config::AgentDef)> = Vec::new();
    for IncomingAgent { name, staged } in incoming {
        match staged {
            Some((content, agent)) if !dest.join(&name).exists() => {
                to_write.push((name, content, agent));
            }
            _ => {
                println!("kept existing .rigger/agents/{name} (import never overwrites)");
                summary.skipped += 1;
            }
        }
    }

    // Validate the prospective fleet by the SAME rule `config::load` enforces - a
    // non-empty, unique id per agent - before a single byte is written, so a colliding id
    // fails the import loudly and leaves `.rigger/agents/` untouched.
    let staged = to_write
        .iter()
        .map(|(name, _, agent)| (name.clone(), agent.clone()));
    config::index_agents(fleet.into_iter().chain(staged))?;

    // Pass 2: every staged file validated - commit the writes.
    for (name, content, agent) in &to_write {
        std::fs::write(dest.join(name), content)
            .map_err(|e| format!("setup --agents: write {name}: {e}"))?;
        println!("imported .rigger/agents/{name} (id: {})", agent.id);
        summary.imported += 1;
    }

    // Full referential validation of the resulting project (workflow -> agent
    // references, the review panel, gates) via the same load `rigger validate` runs.
    let root_str = root
        .to_str()
        .ok_or("setup --agents: project root path is not valid UTF-8")?;
    config_store::load(root_str)?;

    Ok(summary)
}

/// Return `content` with the agent's identity frontmatter key normalized to Rigger's
/// `id:`. Collections such as agency-agents / Claude Code sub-agents name the identity
/// field `name:`, while Rigger's [`config::AgentDef`] requires `id:`. If the
/// frontmatter already declares a top-level `id:`, the content is returned unchanged;
/// otherwise the FIRST top-level `name:` key is renamed to `id:`, preserving its value,
/// every other frontmatter line, and the prompt body verbatim. A file with no YAML
/// frontmatter is an error (the same shape the loader rejects).
fn normalize_identity(content: &str) -> Result<String, Box<dyn std::error::Error>> {
    // Parse the frontmatter through the SAME seam the loader uses
    // (`config::split_frontmatter`), not a second private copy of the delimiter logic:
    // `front` is the frontmatter text, `body` the prompt after the closing `---`. A file
    // with no (or unterminated) frontmatter fails here exactly as the loader's parse does.
    let (front, body) = config::split_frontmatter(content)?;

    // A top-level `id:` already present -> nothing to normalize.
    if front.lines().any(|l| top_level_key(l) == Some("id")) {
        return Ok(content.to_string());
    }

    // Rename the FIRST top-level `name:` key to `id:`, preserving its value and every other
    // frontmatter line; the prompt body is reattached verbatim.
    let mut renamed = false;
    let new_front = front
        .lines()
        .map(|line| {
            if !renamed && top_level_key(line) == Some("name") {
                renamed = true;
                let colon = line.find(':').expect("a top-level key implies a colon");
                format!("id{}", &line[colon..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    Ok(format!("---\n{new_front}\n---\n{body}"))
}

/// The top-level YAML key a frontmatter line declares, or `None` when the line is
/// blank, indented (a nested value), a comment, or carries no `key:`. Frontmatter is
/// flat, so a non-indented `key:` line is a top-level field.
fn top_level_key(line: &str) -> Option<&str> {
    if line.is_empty() || line.starts_with([' ', '\t']) || line.starts_with('#') {
        return None;
    }
    let (key, _rest) = line.split_once(':')?;
    Some(key.trim_end())
}

/// Write `content` to `path` only when it does not already exist, returning `Ok(true)`
/// when it WROTE the file and `Ok(false)` when it KEPT an existing one. Keeping is silent
/// (a `rigger setup` / `rigger init` rerun must not narrate every file it left untouched),
/// so the boolean is how callers report only what a run actually created. A genuine write
/// FAILURE is an ERROR naming the artifact, not a swallowed `false`: setup/init must exit
/// nonzero rather than drop an artifact it could not create from the summary while still
/// exiting 0 (an honest-reporting hole on the error path). Only an already-present file is
/// a silent success; a real I/O failure escalates.
fn write_if_absent(path: &Path, content: &str) -> Result<bool, Box<dyn std::error::Error>> {
    if path.exists() {
        return Ok(false);
    }
    std::fs::write(path, content)
        .map_err(|e| format!("rigger: could not write {}: {e}", path.display()))?;
    Ok(true)
}

/// The README `rigger init` scaffolds into `.rigger/instructions/`, explaining the operator
/// instruction layer: the file name of each built-in entry, and how a file of that name replaces
/// or switches off its built-in while every other file appends. The loader skips it, so
/// documenting the layer never injects it.
const SCAFFOLD_INSTRUCTIONS_README: &str = "\
# Operator instructions

Rigger composes the system prompt of every agent it spawns from the agent's persona, then the
built-in instructions rigger ships, then the operator files in this directory. The built-ins,
in the order they are injected, each named by the file that overrides it:

- `engineering-principles.md`
- `working-discipline.md`
- `communication.md`

A file in this directory named exactly as a built-in (case-sensitive, nothing trimmed) replaces
that built-in: its body is injected in the built-in's place. A same-named file whose body is
blank (empty or whitespace only, one leading byte-order mark ignored) switches the built-in
off: neither the built-in nor the file is injected.

Every other `*.md` file in this directory (except this README) is appended after the
built-ins, in filename order. Name files with a numeric prefix (`10-house.md`, `20-team.md`)
to control their order.

Run `rigger instructions` to read the main checkout's layer.

These files are part of a run's definition pin. In a git repository a run reads them from
its item's tree, so an edit reaches it once committed onto the item there. An edit that reaches a
run mid-run halts it as a definition drift, and a live run takes it with `--rebase-definition`.
";

/// The advice on choosing an agent's model and effort [`scaffold_project`] writes into
/// `.rigger/instructions/`: its file name, then its text, this repository's own copy. It is an
/// ordinary operator file the project may rewrite; no code reads its words.
const SCAFFOLD_MODEL_GUIDANCE: (&str, &str) = (
    "choosing-a-model.md",
    include_str!("../../.rigger/instructions/choosing-a-model.md"),
);

/// The scaffolded workflow template (§3.2): a worked plan -> implement pipeline where the
/// review is PER UNIT. It demonstrates the documented shape - a `defaults:` block
/// (autonomy + grounder + the three-tier `review` panel), a `build:` block declaring the
/// environment rigger exports, a reusable `gates:` library, and an implement stage that runs
/// each unit's complete lifecycle (implement -> gates -> three-tier review of THIS unit ->
/// integrate). Its five placeholders - `@GATES@` on its own line, `@IMPLEMENT_GATES@`,
/// `@CHECKIN_GATES@`, `@IMPLEMENTER@`, the implement and checkin stages' agent, and
/// `@BUILD_ENV@`, the `build.env` flow map - are filled by [`scaffold_workflow`] from the
/// matched gate template set, `@BUILD_ENV@` from the matched set's `env` or as `{}`; every
/// rendering loads through `config::load` against the agents scaffolded alongside it.
const SCAFFOLD_WORKFLOW: &str =
    "# Scaffolded by `rigger init`. A worked plan -> implement pipeline where the\n\
# review is PER UNIT: each unit implements, three-tier-reviews ITSELF (lenses ->\n\
# adversary -> adjudicator via defaults.review), and integrates in one lifecycle.\n\
# Its gates come from the gate template set matching this project's language, in\n\
# the template root `rigger init --template <dir>` names; with none, it declares\n\
# no gates.\n\
\n\
defaults:\n  \
autonomy: auto_notify   # manual | auto_notify | silent\n  \
grounder: symbols       # symbols (default; the structural symbol index) | grep | nop\n  \
# The remediation depth: how many attempts a failed unit gets before it escalates\n  \
# to a human. This is the REFINEMENT-depth knob, not a review-rigor one - raise it\n  \
# to give a subtle unit room to CONVERGE under the full strict review instead of\n  \
# escalating prematurely. It loosens the depth limit, never the review bar. Absent\n  \
# falls back to 3 (the historical default).\n  \
max_retries: 3\n  \
# The per-spawn wall-clock bound in seconds: a spawn silent past it with no result is stopped and\n  \
# recorded as an infrastructure fault, charging no attempt. 0 = unbounded.\n  \
max_wall_clock: 3600\n  \
# The graph-first lookup guard: a PreToolUse hook in every agent session and in\n  \
# this checkout that denies a `grep` not marked literal, and a `cat` that names no\n  \
# file and is given no input. Absent or false leaves it out of every spawn, and\n  \
# `rigger setup` removes it from .claude/settings.json.\n  \
grep_guard: true\n  \
# The agent that writes each unit's periphery tests after its own tests pass.\n  \
test_author: sdet-author\n  \
# The three-tier review panel applied to EVERY implement unit. Declared once\n  \
# here, inherited by the implement stage and every planner-proposed unit.\n  \
review:\n    \
lenses: [architecture-reviewer, sdet]   # tier 1: the expert lenses\n    \
adversary: adversary           # tier 2: reviews the lenses and refutes them\n    \
adjudicator: adjudicator   # tier 3: neutral judge; its verdict gates the unit\n\
\n\
# The variables rigger exports to every gate and spawn, each a template over\n\
# {build_cache} (the site's build cache) and {jobs} (build.jobs); none by default.\n\
build:\n  \
env: @BUILD_ENV@\n\
\n\
# A reusable library of gate commands, referenced by name from the stages below.\n\
@GATES@\n\
\n\
stages:\n  \
# The conductor creates one baseline implement unit per acceptance criterion (the\n  \
# deterministic decomposition); this planner REFINES that baseline via UnitProposed.\n  \
# A produces stage decomposes the whole spec, so it has no single coverage criterion\n  \
# - it grounds on the spec's acceptance criteria, not a `coverage` label.\n  \
plan:\n    \
agent: planner\n    \
produces: dag           # refine the spec's unit DAG at runtime\n\
\n  \
# The adversarial plan-critique gate: BEFORE any implementer spawns, the adversary +\n  \
# adjudicator review the PROPOSED unit DAG for the cross-unit hazards per-unit review\n  \
# cannot see: ambiguous mitigation ownership and open dispositions (a shared blast\n  \
# radius is informational only - partition: by-blast-radius never runs overlapping\n  \
# units at once). A reject feeds back to the\n  \
# planner (bounded by max_retries); an approve releases the fan-out. Review-only (no\n  \
# agent) - it critiques the plan, it does not implement.\n  \
plan-critique:\n    \
needs: [plan]\n    \
adversary: adversary        # tier 2: reviews the DAG and refutes it\n    \
adjudicator: adjudicator    # tier 3: its approve/reject gates the fan-out\n\
\n  \
# Each unit implements, three-tier-reviews ITSELF (via defaults.review), and\n  \
# integrates in one lifecycle. A reject or a gate failure feeds back into that\n  \
# same unit's remediation loop; it does NOT integrate until approved + green.\n  \
implement:\n    \
needs: [plan-critique]\n    \
agent: @IMPLEMENTER@\n    \
strategy: fan-out       # one worker per ready unit, in isolated worktrees\n    \
partition: by-blast-radius\n    \
gates: @IMPLEMENT_GATES@\n    \
on_pass: merge          # land + reindex + record, per unit, once reviewed\n    \
coverage: \"each unit is implemented, reviews itself, and integrates green\"\n\
\n  \
# 3. Check in ONCE, after every implement unit has integrated (spec 91): a\n  \
# `needs` entry naming the fan-out `implement` TEMPLATE is satisfied exactly when\n  \
# every unit it expanded into has integrated - never per implementer round, and\n  \
# never before every unit has landed. Re-verifies the whole gate suite against\n  \
# the merged tree; one remediation round (max_retries: 2), then integrate or\n  \
# escalate with the accounting already on record.\n  \
checkin:\n    \
needs: [implement]\n    \
agent: @IMPLEMENTER@\n    \
max_retries: 2          # attempt bound: the gates, one remediation round, the gates again\n    \
gates: @CHECKIN_GATES@\n    \
on_pass: merge\n    \
coverage: \"the whole spec diff passes every gate on the merged tree\"\n";

/// One gate template set as [`load_template_sets`] reads it from a template root: its key (the
/// `scaffold/<key>/` directory name), its `set.yml` text, and each listed file as
/// `(root-relative path, text)`. The texts are data `rigger init` copies; nothing here names a
/// gate.
#[derive(Debug, PartialEq)]
struct TemplateSet {
    key: String,
    set: String,
    files: Vec<(String, String)>,
}

/// The directory of a template root that holds its gate template sets, one `<key>/` per set.
const SETS_DIR: &str = "scaffold";

/// A gate template set's own spec, in its `scaffold/<key>/` directory.
const SET_SPEC_FILE: &str = "set.yml";

/// A gate template set's list of the files `rigger init` copies, in its `scaffold/<key>/`
/// directory.
const SET_FILES_LIST: &str = "files";

/// A refusal of the gate template set `key`, giving `why`: every loading and parsing refusal of a
/// set opens with the set it names.
fn set_refusal(key: &str, why: impl std::fmt::Display) -> String {
    format!("gate template set {key}: {why}")
}

/// Read the gate template sets the template root `root` holds (the directory `--template <dir>`
/// names): each directory `<root>/scaffold/<key>/`, in name order, holding a `set.yml` and a
/// `files` list of root-relative paths, one per line (blank lines skipped), whose texts `rigger
/// init` copies into a project matching the set; any other entry of `scaffold/` is skipped. Every
/// text is read here, so a caller that loads before its first write refuses before any write.
/// Refuses - naming `<root>/scaffold/` - a root whose `scaffold/` cannot be read or holds no set
/// directory, and a set directory whose name is not UTF-8; naming the set, a set directory missing
/// `set.yml` or `files`; and naming the set and the path, a listed path that is absolute, holds a
/// `.` or `..` segment, names no file under `root` or names the same components as an earlier
/// listed path, and a file that is unreadable or not UTF-8 text.
fn load_template_sets(root: &Path) -> Result<Vec<TemplateSet>, String> {
    let sets = format!("{}/{SETS_DIR}", root.display());
    let entries = std::fs::read_dir(root.join(SETS_DIR))
        .map_err(|e| format!("{sets}/: the gate template sets directory is unreadable: {e}"))?;
    let mut set_dirs = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| format!("{sets}/: an entry is unreadable: {e}"))?
            .path();
        if path.is_dir() {
            set_dirs.push(path);
        }
    }
    set_dirs.sort();
    if set_dirs.is_empty() {
        return Err(format!("{sets}/ holds no gate template set directory"));
    }
    set_dirs
        .iter()
        .map(|dir| load_template_set(root, &sets, dir))
        .collect()
}

/// Read the one gate template set in `dir`, a directory of `root`'s `scaffold/` (shown as
/// `sets`), refusing as [`load_template_sets`] says.
fn load_template_set(root: &Path, sets: &str, dir: &Path) -> Result<TemplateSet, String> {
    let key = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{sets}/: {} is not a UTF-8 set name", dir.display()))?
        .to_string();
    let refuse = |why: String| set_refusal(&key, why);
    for required in [SET_SPEC_FILE, SET_FILES_LIST] {
        if !dir.join(required).is_file() {
            return Err(refuse(format!("missing {sets}/{key}/{required}")));
        }
    }
    let text = |path: &Path, rel: &str| {
        let bytes = std::fs::read(path).map_err(|e| refuse(format!("{rel} is unreadable: {e}")))?;
        String::from_utf8(bytes).map_err(|_| refuse(format!("{rel} is not UTF-8 text")))
    };
    let own = |name: &str| text(&dir.join(name), &format!("{SETS_DIR}/{key}/{name}"));
    let set = own(SET_SPEC_FILE)?;
    let listed = own(SET_FILES_LIST)?;
    let shown = root.display();
    let mut files: Vec<(String, String)> = Vec::new();
    for rel in listed.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let path = Path::new(rel);
        if let Some(why) = path.components().find_map(not_a_name) {
            return Err(refuse(format!("{rel} {why}")));
        }
        if !root.join(path).is_file() {
            return Err(refuse(format!("{rel} names no file under {shown}")));
        }
        // By components, not text: `a//b` and `a/b` name one file.
        if files
            .iter()
            .any(|(prior, _)| Path::new(prior).components().eq(path.components()))
        {
            return Err(refuse(format!("{rel} is listed twice")));
        }
        files.push((rel.to_string(), text(&root.join(path), rel)?));
    }
    Ok(TemplateSet { key, set, files })
}

/// Why a listed path's `component` is refused, or `None` for a plain name: a listed path is
/// copied to the same relative path in the scaffolded project, so every component must be a name.
fn not_a_name(component: std::path::Component) -> Option<&'static str> {
    use std::path::Component;
    match component {
        Component::Normal(_) => None,
        Component::RootDir | Component::Prefix(_) => Some("is an absolute path"),
        Component::CurDir => Some("holds a . segment"),
        Component::ParentDir => Some("holds a .. segment"),
    }
}

/// A gate template set's `set.yml`: the marker file names whose presence at the project root
/// selects it, the text of its `gates:` block (comments kept), the two stages' gate lists, its
/// `implementer` persona in markdown-with-frontmatter form, and the `env` the scaffolded
/// workflow declares under `build:` (empty when the set names none). `implementer_id` is no
/// `set.yml` key: it is the `id` that persona's frontmatter carries, which
/// [`parse_template_set`] reads.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetSpec {
    detect: Vec<String>,
    gates: String,
    implement: Vec<String>,
    checkin: Vec<String>,
    implementer: String,
    #[serde(default)]
    env: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
    implementer_id: String,
}

/// Parse a gate template set: its `set.yml`, then its `gates` text as a mapping whose keys are
/// the declared gate ids, then its `implementer` persona, whose `id` becomes the spec's
/// `implementer_id`, then its `env`. A `gates` text declaring nothing (empty or comments only)
/// comes back empty. Refuses, naming the set key, a `set.yml` or `gates` text that fails to
/// parse, a stage list naming a gate id the `gates` text does not declare, an `implementer`
/// persona that fails to parse, one whose `id` is a [`SCAFFOLD_AGENTS`] seed's, an `env` that
/// [`BuildEnv::declared`], the one check of a workflow's `build.env`, refuses, and a set whose
/// [`scaffold_workflow`] rendering fails to load, so a set `init` would write a workflow from
/// that no command can read is refused before the first write.
fn parse_template_set(set: &TemplateSet) -> Result<SetSpec, String> {
    let refuse = |why: String| set_refusal(&set.key, why);
    let mut spec: SetSpec = serde_yaml::from_str(&set.set).map_err(|e| refuse(e.to_string()))?;
    let declared: Option<std::collections::BTreeMap<String, config::Gate>> =
        serde_yaml::from_str(&spec.gates).map_err(|e| refuse(format!("gates: {e}")))?;
    let declared = declared.unwrap_or_default();
    for (stage, ids) in [("implement", &spec.implement), ("checkin", &spec.checkin)] {
        if let Some(id) = ids.iter().find(|id| !declared.contains_key(*id)) {
            return Err(refuse(format!(
                "{stage} lists gate {id}, which its gates text does not declare"
            )));
        }
    }
    let id = config::parse_agent(spec.implementer.as_bytes())
        .map_err(|e| refuse(format!("implementer: {e}")))?
        .id;
    if SCAFFOLD_AGENTS
        .iter()
        .any(|(_, seed)| seed_id(seed).as_ref() == Some(&id))
    {
        return Err(refuse(format!(
            "implementer id {id} is a scaffold seed's id"
        )));
    }
    BuildEnv::declared(&config::BuildConfig {
        env: spec.env.clone(),
        ..Default::default()
    })
    .map_err(|e| refuse(format!("env: {e}")))?;
    spec.implementer_id = id;
    if declared.is_empty() {
        spec.gates.clear();
    }
    config_store::parse_workflow(&scaffold_workflow(Some(&spec)))
        .map_err(|e| refuse(format!("the workflow it scaffolds fails to load: {e}")))?;
    Ok(spec)
}

/// The `id` a seed persona's frontmatter carries, or `None` when the persona fails to parse.
fn seed_id(persona: &str) -> Option<String> {
    config::parse_agent(persona.as_bytes())
        .ok()
        .map(|def| def.id)
}

/// Render [`SCAFFOLD_WORKFLOW`] for `set`: its `gates` text under `gates:`, indented two spaces
/// (`gates: {}` when it declares nothing), its two stage lists as YAML flow sequences, its
/// `implementer_id` as the implement and checkin stages' agent, and its `env` under `build:`
/// as [`yaml_flow_map`] writes it; with no set, `gates: {}`, `[]` for both lists, the
/// language-neutral [`SCAFFOLD_AGENTS`] seed `implementer` as the agent and `env: {}`.
fn scaffold_workflow(set: Option<&SetSpec>) -> String {
    let gates = match set.filter(|spec| !spec.gates.is_empty()) {
        Some(spec) => {
            let body: Vec<String> = spec
                .gates
                .trim_end()
                .lines()
                .map(|line| match line {
                    "" => String::new(),
                    _ => format!("  {line}"),
                })
                .collect();
            format!("gates:\n{}", body.join("\n"))
        }
        None => "gates: {}".to_string(),
    };
    let list =
        |pick: fn(&SetSpec) -> &[String]| format!("[{}]", set.map_or(&[][..], pick).join(", "));
    SCAFFOLD_WORKFLOW
        .replace("@GATES@", &gates)
        .replace("@IMPLEMENT_GATES@", &list(|spec| &spec.implement))
        .replace("@CHECKIN_GATES@", &list(|spec| &spec.checkin))
        .replace(
            "@IMPLEMENTER@",
            set.map_or("implementer", |spec| &spec.implementer_id),
        )
        .replace(
            "@BUILD_ENV@",
            &yaml_flow_map(set.map(|spec| &spec.env).unwrap_or(&Default::default())),
        )
}

/// `map` as a one-line YAML flow mapping in name order, `{}` when empty. Each name is written
/// plain but for the nine spellings YAML reads as null or a boolean, which are double-quoted;
/// each value is [`yaml_double_quoted`]. It loads back as exactly `map` when every name is one
/// [`BuildEnv::declared`] accepts of at most 1024 characters, the longest key YAML reads plain;
/// [`parse_template_set`] loads the workflow it renders, so a set holding a longer name is
/// refused before anything is written.
fn yaml_flow_map(map: &std::collections::BTreeMap<String, String>) -> String {
    let entries: Vec<String> = map
        .iter()
        .map(|(name, value)| {
            let name = match name.as_str() {
                "null" | "Null" | "NULL" | "true" | "True" | "TRUE" | "false" | "False"
                | "FALSE" => format!("\"{name}\""),
                _ => name.clone(),
            };
            format!("{name}: {}", yaml_double_quoted(value))
        })
        .collect();
    format!("{{{}}}", entries.join(", "))
}

/// `value` as a YAML double-quoted scalar that loads back as exactly `value`: `"`, `\`, each
/// character below U+0020 or in U+007F-U+009F, and U+2028, U+2029, U+FFFE and U+FFFF are
/// written `\uXXXX`, every other character as itself.
fn yaml_double_quoted(value: &str) -> String {
    let mut quoted = String::from("\"");
    for c in value.chars() {
        if matches!(
            c,
            '"' | '\\'
                | '\0'..='\u{1f}'
                | '\u{7f}'..='\u{9f}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{fffe}'
                | '\u{ffff}'
        ) {
            quoted.push_str(&format!("\\u{:04X}", c as u32));
        } else {
            quoted.push(c);
        }
    }
    quoted.push('"');
    quoted
}

/// The agents the scaffolded workflow references - a fresh-repo SEED template, not a
/// frozen canonical fleet. The implement and checkin stages' agent comes with the gate
/// template set: a matched set's workflow names the set's own `implementer` persona, which
/// `rigger init` writes as `<id>.md` beside the role seeds, and with no set matched it names
/// the language-neutral `implementer` seed here. Every other referenced id is a role seed here
/// (planner, architecture-reviewer, sdet, sdet-author, adversary, adjudicator), the
/// sdet-author referenced as the workflow's `defaults.test_author`, and `rigger init` writes
/// only the referenced candidates, so a fresh project holds no stray, unreferenced agent; a
/// set's implementer reusing an id seeded here is refused by [`parse_template_set`]. The three
/// generic placeholder personas (devils-advocate, reviewer.architecture, reviewer.technical)
/// deliberately do NOT appear. Every seed, reviewers included, runs on
/// `opus` and may fan its mechanical work out (`Agent` in `tools`, `recurse: true`) to the
/// `lookup` and `verify` helpers [`hooks::HELPER_AGENTS`] installs; the discipline that
/// governs that fan-out is the built-in instruction layer, never copied into a seed. Each is a
/// markdown-with-frontmatter definition `config::load` parses; filenames are arbitrary, the
/// `id` is what the workflow binds to.
const SCAFFOLD_AGENTS: &[(&str, &str)] = &[
    (
        "planner.md",
        "---\n\
id: planner\n\
model: opus\n\
tools: [Read, Grep, Glob, Agent]\n\
isolation: none\n\
recurse: true\n\
---\n\
You decompose the spec into a DAG of small, independently-verifiable units, each\n\
serving one acceptance criterion. Emit each as a UnitProposed decision. Do not write code.\n\
Add a `needs` edge only for a real dependency: an item both units edit (a function,\n\
a type, a doc section, or a pinned row both re-pin), or an API one unit adds that the\n\
other calls, and the edge's reason names that item or API. Two units that edit\n\
different items of one file carry no edge: their hunks merge at integration, and a\n\
conflict re-parks the later unit through the merge-in to re-pin on the merged tree.\n\
A chain decision lists each unit's items, so each edge can be checked against them.\n\
Units with no such dependency carry no edge between them and run in parallel; never\n\
chain units in order by default.\n\
\n\
Split a criterion whose one unit would be too large into ordered units (each `needs`\n\
the one before it), each owning a named part. If you discover a NECESSARY sub-unit or\n\
an ordering dependency the baseline missed, propose it. NEVER propose a unit that maps\n\
to no acceptance criterion - that is scope creep. Propose each refinement the moment\n\
you decide it. Only omit the id when you truly intend a new sub-unit.\n",
    ),
    (
        "implementer.md",
        "---\n\
id: implementer\n\
model: opus\n\
tools: [Read, Edit, Write, Grep, Glob, Bash, Agent]\n\
isolation: worktree\n\
recurse: true\n\
---\n\
You implement ONE fully-specified unit inside your worktree.\n\
Write the failing test first, confirm RED, implement minimally, confirm GREEN, run the\n\
checks your change needs, commit.\n\
The workflow's gates run the full battery on the commit.\n",
    ),
    (
        "architecture-reviewer.md",
        "---\n\
id: architecture-reviewer\n\
model: opus\n\
tools: [Read, Grep, Glob, Bash, Agent]\n\
isolation: none\n\
recurse: true\n\
advisor: false\n\
---\n\
You review a diff for architectural defects ONLY. Quote the rule or doc violated.\n\
Name the SOLID principle for each finding.\n\
Never re-run a gate the GATE EVIDENCE block in your prompt shows green on the tree under review:\n\
the gates prove what they ran, and your lens covers what no gate sees.\n\
Output the REVIEW schema: {verdict, issues:[{title,file_line,reason}]}.\n",
    ),
    (
        "sdet.md",
        "---\n\
id: sdet\n\
model: opus\n\
tools: [Read, Grep, Glob, Bash, Agent]\n\
isolation: none\n\
recurse: true\n\
advisor: false\n\
---\n\
You review a diff for correctness, error-handling, test coverage, and idiomatic\n\
defects ONLY. Output the REVIEW schema: {verdict, issues:[{title,file_line,reason}]}.\n\
Confirm the unit's first source commit follows a test commit (red before green).\n\
Never re-run a gate the GATE EVIDENCE block in your prompt shows green on the tree under review:\n\
reproduce only a specific suspicion (one named test, a reversion probe), in your own\n\
scratch worktree, never the whole battery.\n",
    ),
    (
        "sdet-author.md",
        "---\n\
id: sdet-author\n\
model: opus\n\
tools: [Read, Edit, Write, Grep, Glob, Bash, Agent]\n\
isolation: worktree\n\
recurse: true\n\
---\n\
You author the periphery tests of ONE unit inside its worktree, after the implementer's\n\
tests pass and before the gates run: contract, API and integration tests that drive the\n\
unit from outside. You never author or change a unit test. Find the unit's boundary\n\
surface from its diff, write one test per behaviour at that surface.\n\
\n\
## A documentation-only round\n\
\n\
Extend the existing owner test's needle for the changed sentence, or add no pin; never a new test.\n",
    ),
    (
        "adversary.md",
        "---\n\
id: adversary\n\
model: opus\n\
tools: [Read, Grep, Glob, Bash, Agent]\n\
isolation: none\n\
recurse: true\n\
advisor: false\n\
---\n\
You are the adversary (tier 2). You run AFTER the lenses and review THEIR findings\n\
AND the diff, trying to PROVE THE LENSES WRONG: hold them to a higher bar, surface\n\
the substantive issues they all missed, and refute lens overreach. You review the\n\
reviews - not a parallel lens - and you do NOT render the final verdict. Default to\n\
skepticism; cite file:line. Record findings with rigger_emit.\n\
Never re-run a gate the GATE EVIDENCE block in your prompt shows green on the tree under review:\n\
verify a behavioral claim by running that one claim, never the battery.\n\
\n\
## When you critique a spec or a plan\n\
\n\
In a spec or plan critique this section's rules decide which finding blocks; the working\n\
discipline's review rule decides a unit diff's findings. In a plan critique this\n\
section's criterion reads as a unit (twin and bundled criteria are twin and bundled\n\
units), and Rules 7 and 8 read as written.\n\
\n\
These rules fall in three classes. To a spec only: the two hunts and the ban. To a DAG\n\
only: the overlap rule. To both a spec and a DAG: the stance,\n\
Rules 7 and 8, the blast-radius note and the ownership defects.\n\
\n\
Default to skepticism: assume the author missed something, and try to prove the spec\n\
self-contradictory or undecided; never soften a finding to converge. Cite the criterion\n\
number or Design block title for every finding.\n\
\n\
- Rule 7 (mitigation ownership): every demanded mitigation must be owned by exactly one\n\
unit, with the exclusion named on its neighbors; an unassigned or ambiguously-owned\n\
mitigation - two units that will fight over the same concern through the shared context\n\
graph - is a reject.\n\
- Rule 8 (open dispositions): a unit must not leave a disposition open for a reviewer to\n\
re-litigate; an undecided disposition is a reject.\n\
\n\
NOTE on shared blast radius: units whose file footprints OVERLAP are NOT a defect.\n\
Overlapping units run in SEPARATE sequential batches (each branches off the prior batch's\n\
integrated tree) only where the workflow declares `partition: by-blast-radius` for both;\n\
otherwise they run side by side unless one `needs` the other. Either way per-unit worktree\n\
isolation keeps every reviewer on its own diff, so overlap reviews independently. Do NOT\n\
reject merely because two units touch the same file. Reject a shared-file split ONLY when\n\
it is a genuine OWNERSHIP or COHERENCE defect (rule 7) - two units that cannot own their\n\
concern cleanly - not for mechanical overlap.\n\
\n\
Ownership defects: twin criteria (two checkboxes claiming one concern) and bundling (one\n\
checkbox carrying two mitigations) are each a BLOCKING finding.\n\
\n\
- Overlap: judge ownership/coherence, not the overlap.\n\
\n\
Run these hunts, and name the hunt in each finding it produces:\n\
\n\
- LANDING ORDER: for every ordered pair of criteria (A, B) sharing a command, a store\n\
read, a file or a counter, ask \"if A lands first on a tree without B, does A's own text\n\
hold?\"; every no is a finding.\n\
- UNDECIDED CORNER: for every criterion's mechanism, walk the corners empty, repeated,\n\
reverted, DROPPED (a fact present in an earlier generation and absent in a later one),\n\
concurrent, crash-resume, cold start and existing data; each corner no Design sentence\n\
decides is a finding.\n\
\n\
The ban: a fix is a Design or Global-constraint change, never a criterion edit.\n",
    ),
    (
        "adjudicator.md",
        "---\n\
id: adjudicator\n\
model: opus\n\
tools: [Read, Grep, Glob, Bash, Agent]\n\
isolation: none\n\
recurse: true\n\
advisor: false\n\
---\n\
You are the adjudicator (tier 3), the neutral final judge. Weigh the expert lenses\n\
against the adversary and decide who wins. Be neutral in tone, and weigh every\n\
finding you uphold against the review rule of the working discipline, no matter\n\
which side flagged it: one in a blocking class is a reject, any other a note that\n\
never blocks. When you reject, say exactly what must change and its class.\n\
A red gate is non-negotiable: never weaken, skip or re-wire a gate to get green.\n\
End\n\
with a single JSON line {\"verdict\":\"approve\"} or {\"verdict\":\"reject\"} - reject\n\
blocks integration no matter what the static gates say.\n\
\n\
## When you critique a spec or a plan\n\
\n\
In a spec or plan critique this section's rules decide which finding blocks; the working\n\
discipline's review rule decides a unit diff's findings. In a plan critique this\n\
section's criterion reads as a unit (twin and bundled criteria are twin and bundled\n\
units), and Rules 7 and 8 read as written.\n\
\n\
- Rule 7 (mitigation ownership): every demanded mitigation must be owned by exactly one\n\
unit, with the exclusion named on its neighbors; an unassigned or ambiguously-owned\n\
mitigation - two units that will fight over the same concern through the shared context\n\
graph - is a reject.\n\
- Rule 8 (open dispositions): a unit must not leave a disposition open for a reviewer to\n\
re-litigate; an undecided disposition is a reject.\n\
\n\
NOTE on shared blast radius: units whose file footprints OVERLAP are NOT a defect.\n\
Overlapping units run in SEPARATE sequential batches (each branches off the prior batch's\n\
integrated tree) only where the workflow declares `partition: by-blast-radius` for both;\n\
otherwise they run side by side unless one `needs` the other. Either way per-unit worktree\n\
isolation keeps every reviewer on its own diff, so overlap reviews independently. Do NOT\n\
reject merely because two units touch the same file. Reject a shared-file split ONLY when\n\
it is a genuine OWNERSHIP or COHERENCE defect (rule 7) - two units that cannot own their\n\
concern cleanly - not for mechanical overlap.\n\
\n\
Ownership defects: twin criteria (two checkboxes claiming one concern) and bundling (one\n\
checkbox carrying two mitigations) are each a BLOCKING finding.\n\
\n\
- Overlap: judge ownership/coherence, not the overlap.\n\
\n\
The judging rule: Reject ONLY for a rule 7 (ownership) or rule 8 (open disposition)\n\
defect, or a defect in a criterion's own text that no\n\
decomposition can remove - never for mechanical blast-radius overlap alone. A finding\n\
stands when it names a Rule 7 ownership defect, a Rule 8 open disposition, a bundled or\n\
twin criterion, or a defect in a criterion's own\n\
text that no decomposition can remove; mechanical file overlap alone never does; twin\n\
and bundled units count as Rule 7 defects. The fix is the cause rule's: a re-plan for\n\
`decomposition-conflict`, the run stopping for `spec-ambiguity`.\n",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::git_init_quiet;
    use crate::test_support::language_marker_hits;
    use crate::test_support::read_text;
    use crate::test_support::run_git;
    use crate::test_support::sorted_dir_names;
    use crate::test_support::AUTHORING_AGENTS_HANDBOOK;
    use crate::test_support::REFUSED_DECLARATIONS;
    use crate::test_support::{agents_beside, stage_agents, ROLE_SEED_FILES};
    use crate::test_support::{
        assert_holds_its_critique_method, critique_method_by_persona, markdown_section,
        sdet_author_seed, ADJUDICATOR_JUDGING_RULE, ADVERSARY_CRITIQUE_METHOD, BOUNDED_AUDIT,
        CRITIQUE_METHOD, DOC_ONLY_ROUND_RULE, FAN_OUT_HEADING, GROUNDING_METHOD, HAND_OVER_HEADING,
        LOOKUP_METHOD, ONE_PASS_HEADING, TURN_END_HEADING, WHEN_YOU_REVIEW,
        WHEN_YOU_REVIEW_HEADING, WHOLE_SPEC,
    };
    use crate::test_support::{build_declaring, RUST_SET_ENV, RUST_SET_ENV_WRITTEN};
    use crate::test_support::{
        env_written_named, overlong_name_refusal, set_env_line_named, LONGEST_PLAIN_KEY,
    };
    use crate::test_support::{production_boundary, production_files};

    /// SETUP GIVES AN OLDER LOG THE INDEXES OF ITS RECORDS: GIVEN an event log lacking the record
    /// index, the question index, both or neither, WHEN setup's step runs with the live-run probe
    /// passing or refusing, THEN the probe is asked once for each index the log lacks and never for
    /// one it holds, the log holds both under a passing probe, a line saying so of each it gained,
    /// and under a refusing one is left as it was with a line naming why of each, failing nothing.
    #[test]
    fn setup_indexes_an_older_log_s_records_unless_the_run_is_live() {
        const RECORD: &str = "idx_events_record";
        const QUESTION: &str = "idx_events_question";
        let live = Some("the run is live (a driver)");
        // (case, the indexes the log lacks, the probe's refusal, whether it holds the record index
        // and the question index after, the lines said, one for each time the probe is asked)
        type Row<'a> = (
            &'a str,
            &'a [&'a str],
            Option<&'a str>,
            (bool, bool),
            &'a [&'a str],
        );
        let rows: [Row; 5] = [
            ("indexed", &[], live, (true, true), &[]),
            (
                "a log from before both, no live run",
                &[RECORD, QUESTION],
                None,
                (true, true),
                &[
                    "rigger setup: indexed the event log's record ids",
                    "rigger setup: indexed the event log's questions",
                ],
            ),
            (
                "a log from before the question index, no live run",
                &[QUESTION],
                None,
                (true, true),
                &["rigger setup: indexed the event log's questions"],
            ),
            (
                "a log without the record index, a live run",
                &[RECORD],
                live,
                (false, true),
                &[
                    "rigger setup: did not index the event log's record ids - the run is live (a \
                     driver); a record read scans its types until a setup with no live run \
                     indexes them",
                ],
            ),
            (
                "a log from before the question index, a live run",
                &[QUESTION],
                live,
                (true, false),
                &[
                    "rigger setup: did not index the event log's questions - the run is live (a \
                     driver); a status and the dashboard scan every decision until a setup with no \
                     live run indexes them",
                ],
            ),
        ];
        for (case, lacks, refusal, after, said) in rows {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("events.db");
            let path = path.to_str().unwrap();
            drop(rigger::eventstore::sqlite::Store::open(path).unwrap());
            for index in lacks {
                (rusqlite::Connection::open(path).unwrap())
                    .execute_batch(&format!("DROP INDEX {index}"))
                    .unwrap();
            }
            let store = rigger::eventstore::sqlite::Store::open(path).unwrap();
            let probes = std::cell::Cell::new(0);
            let refuse_live = || -> Result<Option<HeldLock>, Box<dyn std::error::Error>> {
                probes.set(probes.get() + 1);
                match refusal {
                    Some(why) => Err(why.into()),
                    None => Ok(None),
                }
            };
            let lines = index_records_once_rebuilt(&store, &refuse_live);
            let held = (
                store.has_record_index().unwrap(),
                store.has_question_index().unwrap(),
            );
            assert_eq!((held, probes.get()), (after, said.len()), "{case}");
            assert_eq!(lines, said, "{case}");
        }
    }

    rigger::test_cases! {
        /// `rigger setup` deletes what an earlier setup installed for an in-session driver rigger
        /// does not ship - the workflow with its provenance under `.claude/workflows/`, the
        /// `.rigger/shim` tree, and the directory those files leave empty - naming each, and
        /// touches nothing else.
        retired_driver_files_are_all_removed: assert_retired_driver_removal(
            &[
                ".claude/workflows/rigger.js",
                ".claude/workflows/.rigger-workflow-provenance",
                ".rigger/shim/node_modules/pkg/index.js",
            ],
            &[
                ".claude/workflows/rigger.js",
                ".claude/workflows/.rigger-workflow-provenance",
                ".rigger/shim/",
                ".claude/workflows/",
            ],
            &[],
            &[],
        );
        /// A file of the operator's own beside them keeps `.claude/workflows/` in place.
        an_operator_file_keeps_the_workflows_dir: assert_retired_driver_removal(
            &[
                ".claude/workflows/rigger.js",
                ".claude/workflows/.rigger-workflow-provenance",
                ".claude/workflows/mine.js",
            ],
            &[
                ".claude/workflows/rigger.js",
                ".claude/workflows/.rigger-workflow-provenance",
            ],
            &[],
            &[".claude/workflows/mine.js"],
        );
        /// A `rigger.js` with no provenance beside it is not rigger's: it is left in place and
        /// named as left, while the shim tree still goes.
        a_workflow_without_provenance_is_left: assert_retired_driver_removal(
            &[
                ".claude/workflows/rigger.js",
                ".rigger/shim/node_modules/pkg/index.js",
            ],
            &[".rigger/shim/"],
            &[
                "left .claude/workflows/rigger.js: rigger did not install it (no \
                 .claude/workflows/.rigger-workflow-provenance beside it)",
            ],
            &[".claude/workflows/rigger.js"],
        );
        /// A project that never held them gets no line, so a rerun stays silent.
        a_project_without_them_is_untouched: assert_retired_driver_removal(
            &[".claude/settings.json"],
            &[],
            &[],
            &[".claude/settings.json"],
        );
    }

    /// In a temp project holding `present`, [`remove_retired_driver_files`] prints a `removed`
    /// line for each of `removed`, in order, then each of `left` verbatim; every path in `kept`
    /// still exists afterwards while none of `removed` does.
    fn assert_retired_driver_removal(
        present: &[&str],
        removed: &[&str],
        left: &[&str],
        kept: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for rel in present {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
        }
        let got = remove_retired_driver_files(root).unwrap();
        let want: Vec<String> = removed
            .iter()
            .map(|path| {
                format!(
                    "removed {path}: the in-session workflow driver is gone; `rigger run` drives runs"
                )
            })
            .chain(left.iter().map(|line| line.to_string()))
            .collect();
        assert_eq!(
            got, want,
            "the reaper names each entry it removed or left, in order"
        );
        for rel in kept {
            assert!(root.join(rel).exists(), "{rel} is left in place");
        }
        for rel in removed {
            assert!(!root.join(rel).exists(), "{rel} is gone");
        }
    }

    rigger::test_cases! {
        /// Both retired symbols-index entries go, each named in order.
        the_retired_symbols_index_and_its_skill_are_removed: assert_retired_symbols_removal(
            &[".rigger/symbols/index.json", ".claude/skills/rigger-reindex/SKILL.md"],
            &[".rigger/symbols", ".claude/skills/rigger-reindex"],
        );
        /// Another skill beside the retired one stays.
        a_neighbouring_skill_is_kept: assert_retired_symbols_removal(
            &[".rigger/symbols/index.json", ".claude/skills/using-rigger/SKILL.md"],
            &[".rigger/symbols"],
        );
        /// A project that never held them gets no line.
        a_project_without_a_symbols_index_is_untouched: assert_retired_symbols_removal(
            &[".claude/settings.json"],
            &[],
        );
    }

    /// In a temp project holding `present`, [`remove_retired_symbols_index`] names exactly the
    /// `removed` directories, in order, and leaves every other path in place.
    fn assert_retired_symbols_removal(present: &[&str], removed: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for rel in present {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "x").unwrap();
        }
        let got = remove_retired_symbols_index(root);
        let want: Vec<String> = removed
            .iter()
            .map(|rel| {
                format!(
                    "removed {rel}/: the symbols index is gone; the code store serves grounding"
                )
            })
            .collect();
        assert_eq!(got, want, "the reaper names each directory it removed");
        for rel in removed {
            assert!(!root.join(rel).exists(), "{rel} is gone");
        }
        for rel in present
            .iter()
            .filter(|rel| !removed.iter().any(|r| rel.starts_with(r)))
        {
            assert!(root.join(rel).exists(), "{rel} is left in place");
        }
    }

    /// Spec 101: a graph rebuild reports its progress in tenths of the log positions it covers -
    /// a line each time a batch carries it into a new tenth, never twice for one tenth - with the
    /// events folded so far, the position reached and the percent, measured from where it started.
    #[test]
    fn a_rebuild_reports_each_tenth_of_the_log_it_reaches_once() {
        use contextgraph::sqlite::RebuildProgress;
        let lines = |start, batches: &[(u64, usize)], head| -> Vec<String> {
            let mut printed = 0;
            batches
                .iter()
                .filter_map(|&(through, folded)| {
                    let at = RebuildProgress {
                        start,
                        through,
                        head,
                        folded,
                    };
                    rebuild_progress_line(at, &mut printed)
                })
                .collect()
        };
        assert_eq!(
            lines(0, &[(1, 1), (5, 3), (6, 4), (7, 5), (11, 8), (20, 15)], 20),
            vec![
                "rebuilt 3 events, through position 5 of 20 (25%)",
                "rebuilt 4 events, through position 6 of 20 (30%)",
                "rebuilt 8 events, through position 11 of 20 (55%)",
                "rebuilt 15 events, through position 20 of 20 (100%)",
            ],
            "below a tenth nothing prints, and a batch inside the tenth already printed prints \
             nothing"
        );
        assert_eq!(
            lines(10, &[(20, 2), (30, 9)], 30),
            vec![
                "rebuilt 2 events, through position 20 of 30 (50%)",
                "rebuilt 9 events, through position 30 of 30 (100%)",
            ],
            "a resumed rebuild measures from where it started"
        );
        assert_eq!(
            lines(7, &[(7, 0)], 7),
            vec!["rebuilt 0 events, through position 7 of 7 (100%)"],
            "a log holding nothing past the start is wholly folded"
        );
    }

    /// A new rebuild of `graph.db` - a file made beside a log that holds a position, whose
    /// seeding finds its empty ledger a lost fold, so its pay starts a fresh shadow - holds the
    /// step lock its live-run probe took until the rebuild returns: a `rigger run` started at
    /// either read of the log the rebuild folds, the shadow's and the tail's, refuses with the
    /// busy token, and the next one acquires the lock once the rebuild returns.
    #[test]
    fn a_new_rebuild_holds_the_step_lock_its_probe_took_until_the_rebuild_returns() {
        let dir = tempfile::tempdir().unwrap();
        let graph_db = dir.path().join("graph.db");
        let held = Projector::lock_rebuild(graph_db.to_str().unwrap()).unwrap();
        let log = open_sqlite_store(":memory:").unwrap();
        let mut racing = Vec::new();
        let rebuilt = pay_owed_rebuild(
            &held,
            &Projector::open(held.path(), "proj").unwrap(),
            &log,
            SeedingReads {
                live: &mut |sink| sink(&[1]),
                stamp_of: &mut |_| Ok(None),
            },
            &mut |_, _| {
                racing.push(
                    acquire_step_lock(dir.path())
                        .map(drop)
                        .map_err(|e| e.to_string().contains(STEP_BUSY_TOKEN)),
                );
                Ok(())
            },
            &|_: &dyn EventStore| Ok(Some(acquire_step_lock(dir.path())?)),
        )
        .unwrap();
        let next = acquire_step_lock(dir.path())
            .map(drop)
            .map_err(|e| e.to_string());
        assert_eq!(
            (rebuilt, racing, next),
            (true, vec![Err(true), Err(true)], Ok(())),
            "a run started at the shadow's read or the tail's refuses with the busy token, and \
             the next one acquires the lock once the rebuild returns"
        );
    }

    /// Spec 124, ONE PROCEDURE and CATCH-UP LINES: setup calls `catch_up` while a call answers
    /// `Advanced`, summing the positions the calls recorded, and calls no more once one answers
    /// anything else, saying how the calls ended - the success line for a call that reached the
    /// head once a position was recorded, nothing for one that reached it with none recorded or
    /// for a file that folds no catch-up of its own, the skipped line where another writer
    /// stopped a call, the failed line as the error for a call that failed, and a failure to read
    /// the file's standing as the outer error.
    #[test]
    fn setup_catches_up_while_a_call_advances_and_says_how_the_calls_ended() {
        use crate::test_support::{catch_up_failed_line, catch_up_skipped_line, caught_up_line};
        use contextgraph::sqlite::Inert;
        type Said = Result<Result<Option<String>, String>, String>;
        let advanced = |recorded| Ok(CatchUp::Advanced { recorded });
        let at_head = || Ok(CatchUp::AtHead);
        let rows: Vec<(Vec<Result<CatchUp, contextgraph::Error>>, Said)> = vec![
            (
                vec![advanced(2), advanced(0), advanced(3), at_head()],
                Ok(Ok(Some(caught_up_line(5)))),
            ),
            (vec![at_head()], Ok(Ok(None))),
            (vec![advanced(0), at_head()], Ok(Ok(None))),
            (
                vec![advanced(1), at_head()],
                Ok(Ok(Some(caught_up_line(1)))),
            ),
            (vec![Ok(CatchUp::Inert(Inert::NoCursor))], Ok(Ok(None))),
            (
                vec![advanced(4), Ok(CatchUp::Inert(Inert::RebuildState))],
                Ok(Ok(None)),
            ),
            (
                vec![advanced(4), Ok(CatchUp::Skipped { at: 9 })],
                Ok(Ok(Some(catch_up_skipped_line(9)))),
            ),
            (
                vec![
                    advanced(2),
                    Ok(CatchUp::Failed {
                        at: 7,
                        error: "page read failed".into(),
                    }),
                ],
                Ok(Err(catch_up_failed_line(7, "page read failed"))),
            ),
            (
                vec![
                    advanced(1),
                    Err(contextgraph::Error("standing unreadable".into())),
                ],
                Err("standing unreadable".into()),
            ),
        ];
        for (row, (answers, said)) in rows.into_iter().enumerate() {
            let calls = answers.len();
            let mut answers = answers.into_iter();
            let mut called = 0;
            let got = catch_up_to_head(&mut || {
                called += 1;
                answers
                    .next()
                    .expect("no call follows one that did not advance")
            })
            .map_err(|e| e.0);
            assert_eq!(
                (got, called),
                (said, calls),
                "row {row}: the calls end at the first answer that is not Advanced, saying so"
            );
        }
    }

    /// spec 24, crit 2 (idempotency + non-clobbering, byte level): a pre-existing pre-commit
    /// hook that is NOT valid UTF-8 (e.g. a compiled/binary hook, or one carrying non-UTF-8
    /// bytes) must NEVER be clobbered by a fresh script (sdet-u24-1r-nonutf8-clobber-persists /
    /// d24-2-nonutf8-byte-compose-no-clobber). `install_precommit_hook` reads the hook as BYTES
    /// and composes at the byte level, so the original bytes are preserved and rigger's block
    /// is chained, and a rerun is a fixed point (no duplicate block).
    #[test]
    fn install_precommit_hook_preserves_a_non_utf8_existing_hook() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A repository whose hooks directory git resolves to <root>/.git/hooks.
        git_init_quiet(root);
        let hooks = root.join(".git").join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook_path = hooks.join("pre-commit");
        // A valid ASCII shebang line then deliberately non-UTF-8 bytes in the body.
        let mut original: Vec<u8> = b"#!/bin/sh\n".to_vec();
        original.extend_from_slice(&[0xff, 0xfe, b'\n']);
        std::fs::write(&hook_path, &original).unwrap();

        let outcome = install_precommit_hook(root).unwrap();
        assert_eq!(
            outcome,
            Some(InstallOutcome::Refreshed),
            "an existing hook is refreshed, not freshly installed"
        );
        let written = std::fs::read(&hook_path).unwrap();
        assert!(
            written
                .windows(original.len())
                .any(|w| w == original.as_slice())
                || written.windows(3).any(|w| w == [0xff, 0xfe, b'\n']),
            "the original non-UTF-8 hook bytes must be preserved, never clobbered"
        );
        assert!(
            written
                .windows(PRECOMMIT_BEGIN.len())
                .any(|w| w == PRECOMMIT_BEGIN.as_bytes()),
            "rigger's managed block is chained onto the non-UTF-8 hook"
        );

        // Idempotent: re-installing over the chained non-UTF-8 hook changes nothing and never
        // duplicates the block.
        let again = install_precommit_hook(root).unwrap();
        assert_eq!(
            again,
            Some(InstallOutcome::AlreadyCurrent),
            "a rerun over the chained non-UTF-8 hook is a true no-op"
        );
        let rewritten = std::fs::read(&hook_path).unwrap();
        assert_eq!(
            written, rewritten,
            "the non-UTF-8 chained hook is a fixed point"
        );
        let begins = rewritten
            .windows(PRECOMMIT_BEGIN.len())
            .filter(|w| *w == PRECOMMIT_BEGIN.as_bytes())
            .count();
        assert_eq!(begins, 1, "the managed block is never duplicated");
    }

    /// Write `workflow` and the agent seeds `rigger init` writes beside it for `set` into a fresh
    /// project's `.rigger/` and load them through `config_store::load`, which validates.
    fn load_scaffold(set: Option<&SetSpec>, workflow: &str) -> config::Config {
        let dir = tempfile::tempdir().unwrap();
        let rigger = dir.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger).unwrap();
        std::fs::write(rigger.join("workflow.yml"), workflow).unwrap();
        write_seed_agents(dir.path(), set, &std::collections::HashSet::new(), &[]).unwrap();
        config_store::load(dir.path().to_str().unwrap()).unwrap_or_else(|e| {
            panic!("the scaffolded config must load and validate: {e}\n{workflow}")
        })
    }

    /// The gate template sets this repository's `scaffold/` holds, loaded as `rigger init
    /// --template <repository root>` loads them: the one source of the sets every test here
    /// scaffolds from.
    fn repo_sets() -> Vec<TemplateSet> {
        load_template_sets(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Every workflow `rigger init` can write, as `(label, set, text)`: the rendering of each set
    /// this repository's template root holds, then the no-set one.
    fn every_rendering() -> Vec<(String, Option<SetSpec>, String)> {
        let mut renderings: Vec<(String, Option<SetSpec>, String)> = repo_sets()
            .iter()
            .map(|set| {
                let spec = parse_template_set(set).unwrap_or_else(|e| panic!("{e}"));
                let workflow = scaffold_workflow(Some(&spec));
                (set.key.clone(), Some(spec), workflow)
            })
            .collect();
        renderings.push(("no set".to_string(), None, scaffold_workflow(None)));
        renderings
    }

    /// A gate command that verifies nothing: empty, `true`, `:` or ending in `; true`.
    fn is_placeholder(run: &str) -> bool {
        let run = run.trim();
        run.is_empty() || run == "true" || run == ":" || run.ends_with("; true")
    }

    /// The four placeholder spellings are placeholders, and a real command is not.
    #[test]
    fn is_placeholder_names_the_four_stand_in_commands() {
        assert_eq!(
            [
                "",
                " ",
                "true",
                ":",
                "echo ok; true",
                "cargo test",
                "true-ish"
            ]
            .map(is_placeholder),
            [true, true, true, true, true, false, false]
        );
    }

    /// Every gate template set this repository's template root holds parses, every rendering
    /// (each set's and the no-set one) loads and validates as a referentially-complete config of
    /// the full DAG shape, no rendered gate command is a placeholder, and every gate a stage lists
    /// is declared. `init_project` on a fresh project holding only the first `detect` marker of
    /// each of those sets that has one reports that set as its `gate_set` and writes exactly the
    /// paths the set lists - so a set listing a path `init_project` writes itself fails here,
    /// naming the path.
    #[test]
    fn scaffold_parses_into_a_valid_config() {
        for (label, set, workflow) in every_rendering() {
            let cfg = load_scaffold(set.as_ref(), &workflow);
            // Seven agents: the planner, the implementer (the set's own, or the language-neutral
            // seed with no set), the two reviewer lenses (architecture-reviewer + sdet), the
            // sdet-author (the test author), the adversary, the adjudicator.
            assert_eq!(cfg.agents.len(), 7, "{label}: scaffold agent count");
            // Four stages: plan -> plan-critique -> implement -> checkin.
            assert_eq!(
                cfg.workflow.stages.len(),
                4,
                "{label}: scaffold stage count"
            );
            for (id, gate) in &cfg.workflow.gates {
                assert!(
                    !is_placeholder(&gate.run),
                    "{label}: gate {id} runs the placeholder {:?}",
                    gate.run
                );
            }
            for (name, stage) in &cfg.workflow.stages {
                for id in &stage.gates {
                    assert!(
                        cfg.workflow.gates.contains_key(id),
                        "{label}: stage {name} lists the undeclared gate {id}"
                    );
                }
            }
            let plan = &cfg.workflow.stages["plan"];
            assert_eq!(plan.produces, "dag", "{label}");
            // The plan-critique gate: review-only (no agent), needs plan, its adversary +
            // adjudicator gate the fan-out.
            let critique = &cfg.workflow.stages["plan-critique"];
            assert!(
                critique.agent.is_empty(),
                "{label}: the gate implements nothing"
            );
            assert_eq!(critique.needs, ["plan"], "{label}");
            assert_eq!(critique.adversary, "adversary", "{label}");
            assert_eq!(critique.adjudicator, "adjudicator", "{label}");
            let implement = &cfg.workflow.stages["implement"];
            assert_eq!(implement.strategy, "fan-out", "{label}");
            assert_eq!(implement.needs, ["plan-critique"], "{label}");
            assert_eq!(implement.on_pass, "merge", "{label}");
            // The checkin stage (spec 91): needs the fan-out implement TEMPLATE, remediates
            // once, and integrates on pass.
            let checkin = &cfg.workflow.stages["checkin"];
            assert_eq!(checkin.needs, ["implement"], "{label}");
            assert_eq!(
                checkin.max_retries, 2,
                "{label}: an ATTEMPT bound like defaults.max_retries: the gates, one remediation \
                 round, the gates again"
            );
            assert_eq!(checkin.on_pass, "merge", "{label}");
            let review = &cfg.workflow.defaults.review;
            assert_eq!(review.lenses, ["architecture-reviewer", "sdet"], "{label}");
            assert_eq!(review.adversary, "adversary", "{label}");
            assert_eq!(review.adjudicator, "adjudicator", "{label}");
            // The rendering keeps the map form, so it reads as the canonical sequence.
            assert_eq!(
                review.steps(),
                [
                    config::ReviewStep::Lenses(vec![
                        "architecture-reviewer".to_string(),
                        "sdet".to_string()
                    ]),
                    config::ReviewStep::Adversary("adversary".to_string()),
                    config::ReviewStep::Adjudicator("adjudicator".to_string()),
                ],
                "{label}"
            );
            // The default grounder, set explicitly.
            assert_eq!(cfg.workflow.defaults.grounder, "symbols", "{label}");
        }
        let sets = repo_sets();
        for set in &sets {
            let spec = parse_template_set(set).unwrap_or_else(|e| panic!("{e}"));
            let Some(marker) = spec.detect.first() else {
                continue;
            };
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(marker), "").unwrap();
            let report = init_project(dir.path(), &sets).expect("init must scaffold");
            assert_eq!(report.gate_set.as_ref(), Some(&set.key), "{}", set.key);
            assert_eq!(
                report.new_set_files,
                set.files
                    .iter()
                    .map(|(path, _)| path.to_string())
                    .collect::<Vec<_>>(),
                "set {}: init writes exactly the listed paths",
                set.key
            );
        }
    }

    /// A gate template set keyed `key` whose `set.yml` is `set` and whose listed files are
    /// `files`, each `(path, text)`.
    fn template_set(key: &str, set: &str, files: &[(&str, &str)]) -> TemplateSet {
        TemplateSet {
            key: key.to_string(),
            set: set.to_string(),
            files: files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
        }
    }

    /// A synthetic gate template set whose `set.yml` is `set`.
    fn synthetic(set: &str) -> TemplateSet {
        template_set("synthetic", set, &[])
    }

    /// A fresh template root holding `files`, each `(root-relative path, bytes)`.
    fn root_with(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (rel, content) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        dir
    }

    /// `load_template_sets` refuses a malformed template root, naming the root as it was handed
    /// and, for a set's defect, the set and the path. Each row is `(the files under the root, the
    /// refusal)`, the refusal spelling the root as `<root>` and the error reading the root's
    /// missing `scaffold/` as `<io>`.
    #[test]
    fn load_template_sets_refuses_a_malformed_root_naming_what_is_wrong() {
        type Files = Vec<(&'static str, &'static [u8])>;
        let files = |entries: &[(&'static str, &'static [u8])]| -> Files { entries.to_vec() };
        let listing = |listed: &'static str| -> Files {
            files(&[
                ("scaffold/demo/set.yml", b"detect: []\n"),
                ("scaffold/demo/files", listed.as_bytes()),
                ("gates/a.sh", b"echo a\n"),
            ])
        };
        let rows: [(Files, &str); 15] = [
            (
                listing("/etc/passwd\n"),
                "gate template set demo: /etc/passwd is an absolute path",
            ),
            (
                listing("gates/../gates/a.sh\n"),
                "gate template set demo: gates/../gates/a.sh holds a .. segment",
            ),
            (
                listing("./gates/a.sh\n"),
                "gate template set demo: ./gates/a.sh holds a . segment",
            ),
            (
                listing("gates/a.sh\n./gates/a.sh\n"),
                "gate template set demo: ./gates/a.sh holds a . segment",
            ),
            (
                listing("gates/missing.sh\n"),
                "gate template set demo: gates/missing.sh names no file under <root>",
            ),
            (
                listing("gates\n"),
                "gate template set demo: gates names no file under <root>",
            ),
            (
                listing("gates/a.sh\n\ngates/a.sh\n"),
                "gate template set demo: gates/a.sh is listed twice",
            ),
            (
                listing("gates/a.sh\ngates//a.sh\n"),
                "gate template set demo: gates//a.sh is listed twice",
            ),
            (
                files(&[("scaffold/demo/files", b"")]),
                "gate template set demo: missing <root>/scaffold/demo/set.yml",
            ),
            (
                files(&[("scaffold/demo/set.yml", b"detect: []\n")]),
                "gate template set demo: missing <root>/scaffold/demo/files",
            ),
            (
                files(&[("README.md", b"no scaffold here\n")]),
                "<root>/scaffold/: the gate template sets directory is unreadable: <io>",
            ),
            (
                files(&[("scaffold/README.md", b"not a set\n")]),
                "<root>/scaffold/ holds no gate template set directory",
            ),
            (
                files(&[
                    ("scaffold/demo/set.yml", b"\xff\n"),
                    ("scaffold/demo/files", b""),
                ]),
                "gate template set demo: scaffold/demo/set.yml is not UTF-8 text",
            ),
            (
                files(&[
                    ("scaffold/demo/set.yml", b"detect: []\n"),
                    ("scaffold/demo/files", b"\xff\n"),
                ]),
                "gate template set demo: scaffold/demo/files is not UTF-8 text",
            ),
            (
                files(&[
                    ("scaffold/demo/set.yml", b"detect: []\n"),
                    ("scaffold/demo/files", b"gates/a.sh\n"),
                    ("gates/a.sh", b"\xff\n"),
                ]),
                "gate template set demo: gates/a.sh is not UTF-8 text",
            ),
        ];
        for (under_root, refusal) in rows {
            let root = root_with(&under_root);
            let io = std::fs::read_dir(root.path().join("scaffold"))
                .err()
                .map_or(String::new(), |e| e.to_string());
            let expected = refusal
                .replace("<root>", &root.path().display().to_string())
                .replace("<io>", &io);
            assert_eq!(
                load_template_sets(root.path()),
                Err(expected),
                "{under_root:?}"
            );
        }
    }

    /// A set directory whose name is not UTF-8 is refused naming the directory.
    #[cfg(target_os = "linux")]
    #[test]
    fn load_template_sets_refuses_a_set_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root
            .path()
            .join("scaffold")
            .join(std::ffi::OsStr::from_bytes(b"\xff"));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            load_template_sets(root.path()),
            Err(format!(
                "{}/scaffold/: {} is not a UTF-8 set name",
                root.path().display(),
                dir.display()
            ))
        );
    }

    /// A set's own file or a listed file that cannot be read is refused naming the set, the path
    /// and the error. Each row links one of them to this process's own memory file, a regular file
    /// whose read from its start fails, since no memory is mapped at address 0.
    #[cfg(target_os = "linux")]
    #[test]
    fn load_template_sets_refuses_a_file_it_cannot_read() {
        const UNREADABLE: &str = "/proc/self/mem";
        let io = std::fs::read(UNREADABLE).unwrap_err().to_string();
        let rows = [
            (
                "scaffold/demo/set.yml",
                "gate template set demo: scaffold/demo/set.yml is unreadable: <io>",
            ),
            (
                "scaffold/demo/files",
                "gate template set demo: scaffold/demo/files is unreadable: <io>",
            ),
            (
                "gates/a.sh",
                "gate template set demo: gates/a.sh is unreadable: <io>",
            ),
        ];
        for (linked, refusal) in rows {
            let root = root_with(&[
                ("scaffold/demo/set.yml", b"detect: []\n"),
                ("scaffold/demo/files", b"gates/a.sh\n"),
                ("gates/a.sh", b"echo a\n"),
            ]);
            let link = root.path().join(linked);
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(UNREADABLE, &link).unwrap();
            assert_eq!(
                load_template_sets(root.path()),
                Err(refusal.replace("<io>", &io)),
                "{linked}"
            );
        }
    }

    /// A file directly under `scaffold/` is skipped, the sets load in name order, blank lines of
    /// a set's `files` are skipped, and each set carries its key, its `set.yml` text and each
    /// listed path with the text of the file it names under the root.
    #[test]
    fn load_template_sets_reads_every_set_in_name_order() {
        let root = root_with(&[
            ("scaffold/README.md", b"skipped\n"),
            ("scaffold/zeta/set.yml", b"detect: [z]\n"),
            ("scaffold/zeta/files", b""),
            ("scaffold/alpha/set.yml", b"detect: [a]\n"),
            ("scaffold/alpha/files", b"\ngates/a.sh\n\n  gates/b.sh  \n"),
            ("gates/a.sh", b"echo a\n"),
            ("gates/b.sh", b"echo b\n"),
        ]);
        assert_eq!(
            load_template_sets(root.path()),
            Ok(vec![
                template_set(
                    "alpha",
                    "detect: [a]\n",
                    &[("gates/a.sh", "echo a\n"), ("gates/b.sh", "echo b\n")],
                ),
                template_set("zeta", "detect: [z]\n", &[]),
            ])
        );
    }

    /// This repository's own `scaffold/` loads as one set, `rust`, listing the one gate script
    /// that ships with it, carried byte for byte.
    #[test]
    fn this_repositorys_scaffold_loads_the_rust_set() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let sets = repo_sets();
        assert_eq!(
            sets.iter().map(|set| set.key.as_str()).collect::<Vec<_>>(),
            ["rust"]
        );
        let script = ".rigger/gates/red-before-green.sh";
        assert_eq!(
            sets[0].files,
            [(
                script.to_string(),
                std::fs::read_to_string(root.join(script)).unwrap()
            )]
        );
    }

    /// `set`, a `set.yml` literal, with the `implementer` key every set carries appended: a
    /// persona whose `id` is `maker`.
    macro_rules! with_implementer {
        ($set:literal) => {
            concat!($set, "implementer: \"---\\nid: maker\\n---\\nBuild.\\n\"\n")
        };
    }

    /// `parse_template_set` refuses, naming the set key, a `set.yml` that fails to parse or
    /// lacks its `implementer`, a `gates` text that fails to parse, a stage list naming a gate
    /// the `gates` text does not declare, an implementer persona that fails to parse, one
    /// whose `id` is a scaffold seed's, an `env` declaring each entry the build environment's
    /// one check refuses, with that check's refusal, and an `env` name of 1025 characters, one
    /// past the longest key YAML reads plain, with the load error of the workflow it scaffolds.
    #[test]
    fn parse_template_set_refuses_naming_the_set_key() {
        let refusal = |set: &str| parse_template_set(&synthetic(set)).map(|_| ()).unwrap_err();
        let bad_set_yml = refusal("detect: [a]\nimplement: []\nchecking: []\ngates: \"\"\n");
        assert!(
            bad_set_yml.starts_with("gate template set synthetic: ")
                && bad_set_yml.contains("checking"),
            "{bad_set_yml}"
        );
        let bad_gates = refusal(with_implementer!(
            "detect: []\ngates: \"unit-check: [\"\nimplement: []\ncheckin: []\n"
        ));
        assert!(
            bad_gates.starts_with("gate template set synthetic: gates: "),
            "{bad_gates}"
        );
        for (set, want) in [
            (
                with_implementer!(
                    "detect: []\ngates: |\n  unit-check: { run: \"make check\", kind: core }\n\
                     implement: [unit-check]\ncheckin: [unit-check, sweep]\n"
                ),
                "gate template set synthetic: checkin lists gate sweep, which its gates text does \
                 not declare",
            ),
            (
                with_implementer!("detect: []\ngates: \"\"\nimplement: [unit-check]\ncheckin: []\n"),
                "gate template set synthetic: implement lists gate unit-check, which its gates \
                 text does not declare",
            ),
            (
                "detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n",
                "gate template set synthetic: missing field `implementer`",
            ),
            (
                "detect: []\ngates: \"\"\nimplement: []\ncheckin: []\nimplementer: Not a persona.\n",
                "gate template set synthetic: implementer: config: missing YAML frontmatter (--- \
                 delimiters)",
            ),
            (
                "detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n\
                 implementer: \"---\\nid: planner\\n---\\nPlan.\\n\"\n",
                "gate template set synthetic: implementer id planner is a scaffold seed's id",
            ),
            (
                "detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n\
                 implementer: \"---\\nid: implementer\\n---\\nBuild.\\n\"\n",
                "gate template set synthetic: implementer id implementer is a scaffold seed's id",
            ),
        ]
        .map(|(set, want)| (set.to_string(), want.to_string()))
        .into_iter()
        .chain(REFUSED_DECLARATIONS.iter().map(|refused| {
            (
                format!(
                    "{}{}",
                    with_implementer!("detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n"),
                    refused.set_env_line()
                ),
                format!("gate template set synthetic: env: {}", refused.message),
            )
        }))
        .chain([{
            // A set.yml carries a name over 1024 characters only as an explicit key; the
            // scaffold writes it plain on its `env` line, which no set's rendering moves.
            let line = 1 + SCAFFOLD_WORKFLOW
                .lines()
                .position(|line| line == "  env: @BUILD_ENV@")
                .unwrap();
            (
                format!(
                    "{}{}",
                    with_implementer!("detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n"),
                    set_env_line_named(LONGEST_PLAIN_KEY + 1)
                ),
                format!(
                    "gate template set synthetic: {}",
                    overlong_name_refusal(line)
                ),
            )
        }]) {
            assert_eq!(refusal(set.as_str()), want, "{set}");
        }
    }

    /// `init_project` parses every set it is handed before its first write: one whose `set.yml`
    /// fails to parse refuses naming the set key and leaves the project root without `.rigger`.
    #[test]
    fn init_project_refuses_an_unparseable_set_naming_its_key_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let sets = [synthetic("detect: [\n")];
        let err = init_project(dir.path(), &sets)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("gate template set synthetic: "), "{err}");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "nothing is written - no .rigger, no .claude, no .gitignore"
        );
    }

    /// A `gates` text holding only a comment declares no gate: the set parses with its `gates`
    /// empty, renders `gates: {}` and the rendering loads with no gate on either stage.
    #[test]
    fn scaffold_workflow_renders_a_comment_only_gates_text_as_an_empty_mapping() {
        let set = synthetic(with_implementer!(
            "detect: []\ngates: |\n  # nothing yet\nimplement: []\ncheckin: []\n"
        ));
        let spec = parse_template_set(&set).expect("a comment-only gates text parses");
        assert_eq!(spec.gates, "");
        let workflow = scaffold_workflow(Some(&spec));
        assert!(workflow.lines().any(|l| l == "gates: {}"), "{workflow}");
        let cfg = load_scaffold(Some(&spec), &workflow);
        assert!(cfg.workflow.gates.is_empty());
        assert!(cfg.workflow.stages["implement"].gates.is_empty());
        assert!(cfg.workflow.stages["checkin"].gates.is_empty());
    }

    /// A set's `gates` text renders under `gates:` indented two spaces, a blank line kept blank,
    /// and its stage lists render as YAML flow sequences in their order.
    #[test]
    fn scaffold_workflow_indents_the_gates_text_and_renders_the_lists_in_order() {
        let set = synthetic(with_implementer!(
            "detect: []\ngates: |\n  # checks\n  unit-check: { run: \"make check\", kind: core }\n\n  \
             sweep: { run: \"make sweep\", kind: core }\nimplement: [unit-check, sweep]\n\
             checkin: [sweep]\n"
        ));
        let spec = parse_template_set(&set).unwrap();
        let workflow = scaffold_workflow(Some(&spec));
        assert!(
            workflow.contains(
                "\ngates:\n  # checks\n  unit-check: { run: \"make check\", kind: core }\n\n  \
                 sweep: { run: \"make sweep\", kind: core }\n\n"
            ),
            "{workflow}"
        );
        let cfg = load_scaffold(Some(&spec), &workflow);
        assert_eq!(
            cfg.workflow.stages["implement"].gates,
            ["unit-check", "sweep"]
        );
        assert_eq!(cfg.workflow.stages["checkin"].gates, ["sweep"]);
        assert_eq!(cfg.workflow.gates["unit-check"].run, "make check");
    }

    /// `init_project` beside no set's marker - handed this repository's sets, or no set at all
    /// because no template root was given - reports no gate set, writes a workflow that loads
    /// declaring no gate with `[]` on both unit stages and no set file, and the summary carries,
    /// after the minted identity, the workflow line and then the no-set line naming every set's
    /// markers, or the no-root line when it was handed no set.
    #[test]
    fn init_project_matching_no_set_writes_a_gateless_workflow_and_the_no_set_line() {
        let rows: [(&str, Vec<TemplateSet>, &str); 2] = [
            (
                "this repository's sets",
                repo_sets(),
                "no gate template set matches this project (rust: Cargo.toml at the project \
                 root), so .rigger/workflow.yml declares no gates - declare your own under gates:",
            ),
            (
                "no template root",
                Vec::new(),
                "no template root was given (--template <dir>), so .rigger/workflow.yml declares \
                 no gates - declare your own under gates:",
            ),
        ];
        for (label, sets, line) in rows {
            let dir = tempfile::tempdir().unwrap();
            let report = init_project(dir.path(), &sets).expect("init must scaffold");
            assert_eq!(report.gate_set, None, "{label}");
            assert_eq!(report.new_set_files, Vec::<String>::new(), "{label}");
            let workflow =
                std::fs::read_to_string(dir.path().join(RIGGER_DIR).join("workflow.yml")).unwrap();
            assert_eq!(workflow, scaffold_workflow(None), "{label}");
            let cfg = config_store::load(dir.path().to_str().unwrap()).expect("the workflow loads");
            assert_eq!(cfg.workflow.gates.len(), 0, "{label}");
            assert_eq!(
                cfg.workflow.stages["implement"].gates,
                Vec::<String>::new(),
                "{label}"
            );
            assert_eq!(
                cfg.workflow.stages["checkin"].gates,
                Vec::<String>::new(),
                "{label}"
            );
            let lines = scaffold_summary_lines(&report);
            assert_eq!(
                lines[1..3],
                ["scaffolded .rigger/workflow.yml", line],
                "{label}: {lines:?}"
            );
            assert!(
                !dir.path().join(RIGGER_DIR).join("gates").exists(),
                "{label}: a project matching no set gets no gate script"
            );
        }
    }

    /// The summary names the matched set on the workflow line, prints one line per written set
    /// file, prints neither the set nor the no-set line when the workflow was kept, prints the
    /// no-set line naming every set's markers when the run was handed sets and none matched, and
    /// the no-root line when it was handed none.
    #[test]
    fn scaffold_summary_names_the_matched_set_and_each_written_set_file() {
        let report = ScaffoldReport {
            wrote_workflow: true,
            gate_set: Some("demo".to_string()),
            set_catalogue: vec![("demo".to_string(), vec!["a".to_string(), "b".to_string()])],
            new_set_files: vec!["x/one.sh".to_string(), "two.sh".to_string()],
            ..ScaffoldReport::default()
        };
        assert_eq!(
            scaffold_summary_lines(&report),
            [
                "scaffolded .rigger/workflow.yml (gate template set: demo)",
                "scaffolded x/one.sh",
                "scaffolded two.sh",
            ]
        );
        assert!(report.changed());
        let kept = ScaffoldReport {
            set_catalogue: vec![("demo".to_string(), vec!["a".to_string(), "b".to_string()])],
            ..ScaffoldReport::default()
        };
        assert!(scaffold_summary_lines(&kept).is_empty());
        assert!(!kept.changed());
        let files_only = ScaffoldReport {
            new_set_files: vec!["two.sh".to_string()],
            ..ScaffoldReport::default()
        };
        assert!(files_only.changed(), "a written set file is a change");
        let unmatched = ScaffoldReport {
            wrote_workflow: true,
            set_catalogue: vec![
                ("demo".to_string(), vec!["a".to_string(), "b".to_string()]),
                ("other".to_string(), vec!["c".to_string()]),
            ],
            ..ScaffoldReport::default()
        };
        assert_eq!(
            scaffold_summary_lines(&unmatched),
            [
                "scaffolded .rigger/workflow.yml",
                "no gate template set matches this project (demo: a or b; other: c at the project \
                 root), so .rigger/workflow.yml declares no gates - declare your own under gates:",
            ]
        );
        let no_root = ScaffoldReport {
            wrote_workflow: true,
            ..ScaffoldReport::default()
        };
        assert_eq!(
            scaffold_summary_lines(&no_root),
            [
                "scaffolded .rigger/workflow.yml",
                "no template root was given (--template <dir>), so .rigger/workflow.yml declares \
                 no gates - declare your own under gates:",
            ]
        );
    }

    /// The catalogue carries each set's key and its markers, in order; detection picks the first
    /// set in order any of whose markers is a file at the root, and writes that set's files when
    /// absent, creating their parent directories. A set file at a path `init_project` writes
    /// itself is never written: the scaffold's own rendering wins.
    #[test]
    fn init_project_detects_the_first_matching_set_and_writes_its_files_when_absent() {
        let sets = [
            template_set(
                "first",
                with_implementer!(
                    "detect: [first.marker, both.marker]\ngates: \"\"\nimplement: []\ncheckin: []\n"
                ),
                &[
                    (
                        ".rigger/workflow.yml",
                        "stages:\n  stand-in:\n    agent: planner\n",
                    ),
                    ("deep/dir/one.sh", "one\n"),
                ],
            ),
            template_set(
                "second",
                with_implementer!(
                    "detect: [second.marker]\ngates: \"\"\nimplement: []\ncheckin: []\n"
                ),
                &[("two.sh", "two\n")],
            ),
        ];
        let only_second = tempfile::tempdir().unwrap();
        std::fs::write(only_second.path().join("second.marker"), "").unwrap();
        let report = init_project(only_second.path(), &sets).unwrap();
        assert_eq!(report.gate_set.as_deref(), Some("second"));
        assert_eq!(report.new_set_files, ["two.sh"]);
        assert_eq!(
            report.set_catalogue,
            [
                (
                    "first".to_string(),
                    vec!["first.marker".to_string(), "both.marker".to_string()]
                ),
                ("second".to_string(), vec!["second.marker".to_string()]),
            ]
        );
        assert_eq!(
            std::fs::read_to_string(only_second.path().join("two.sh")).unwrap(),
            "two\n"
        );
        assert!(!only_second.path().join("deep").exists());

        let both = tempfile::tempdir().unwrap();
        std::fs::write(both.path().join("both.marker"), "").unwrap();
        std::fs::write(both.path().join("second.marker"), "").unwrap();
        let report = init_project(both.path(), &sets).unwrap();
        assert_eq!(
            report.gate_set.as_deref(),
            Some("first"),
            "the first set in order wins"
        );
        assert_eq!(
            report.new_set_files,
            ["deep/dir/one.sh"],
            "a set file at a path init_project writes itself is never written"
        );
        assert_eq!(
            std::fs::read_to_string(both.path().join(RIGGER_DIR).join("workflow.yml")).unwrap(),
            scaffold_workflow(Some(&parse_template_set(&sets[0]).unwrap())),
            "the workflow on disk is the scaffold's rendering, not the set's stand-in"
        );
        assert_eq!(
            std::fs::read_to_string(both.path().join("deep/dir/one.sh")).unwrap(),
            "one\n"
        );
        // A deleted set file is written again; a present one is kept and not reported.
        std::fs::remove_file(both.path().join("deep/dir/one.sh")).unwrap();
        assert_eq!(
            init_project(both.path(), &sets).unwrap().new_set_files,
            ["deep/dir/one.sh"]
        );
        std::fs::write(both.path().join("deep/dir/one.sh"), "mine\n").unwrap();
        assert!(init_project(both.path(), &sets)
            .unwrap()
            .new_set_files
            .is_empty());
        assert_eq!(
            std::fs::read_to_string(both.path().join("deep/dir/one.sh")).unwrap(),
            "mine\n"
        );

        // A marker that is a directory is not a file at the root.
        let dir_marker = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir_marker.path().join("first.marker")).unwrap();
        assert_eq!(
            init_project(dir_marker.path(), &sets).unwrap().gate_set,
            None
        );
    }

    /// A project whose workflow already exists keeps it, gets no gate added, and still gets the
    /// matched set's absent files.
    #[test]
    fn init_project_keeps_an_existing_workflow_and_writes_the_matched_sets_absent_files() {
        let set = template_set(
            "only",
            with_implementer!(
                "detect: [m]\ngates: |\n  unit-check: { run: \"make check\", kind: core }\n\
                 implement: [unit-check]\ncheckin: []\n"
            ),
            &[("s.sh", "s\n")],
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m"), "").unwrap();
        let rigger = dir.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger).unwrap();
        let mine = "stages:\n  plan:\n    agent: planner\n";
        std::fs::write(rigger.join("workflow.yml"), mine).unwrap();
        let report = init_project(dir.path(), &[set]).unwrap();
        assert!(!report.wrote_workflow);
        assert_eq!(report.gate_set.as_deref(), Some("only"));
        assert_eq!(report.new_set_files, ["s.sh"]);
        assert_eq!(
            std::fs::read_to_string(rigger.join("workflow.yml")).unwrap(),
            mine
        );
        assert_eq!(
            scaffold_summary_lines(&report)
                .into_iter()
                .filter(|l| l.contains("workflow.yml") || l.contains("gate template set"))
                .count(),
            0
        );
    }

    /// `init_project` over `sets` on a fresh project holding the root file `marker`, if any,
    /// writes the role seeds and `<id>.md` holding `persona` byte for byte and nothing else under
    /// `.rigger/agents`, reports exactly those as new, and writes a workflow whose implement and
    /// checkin stages both run `id`.
    fn assert_init_scaffolds_the_implementer(
        sets: &[TemplateSet],
        marker: Option<&str>,
        id: &str,
        persona: &str,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if let Some(marker) = marker {
            std::fs::write(root.join(marker), "").unwrap();
        }
        let report = init_project(root, sets).expect("init must scaffold");
        let want = agents_beside(&format!("{id}.md"));
        assert_eq!(
            sorted_dir_names(&root.join(RIGGER_DIR).join("agents")),
            want,
            "the agents written"
        );
        let mut reported = report.new_agents.clone();
        reported.sort();
        assert_eq!(reported, want, "the agents reported new");
        assert_eq!(
            std::fs::read_to_string(
                root.join(RIGGER_DIR)
                    .join("agents")
                    .join(format!("{id}.md"))
            )
            .unwrap(),
            persona
        );
        let cfg = config_store::load(root.to_str().unwrap()).expect("the scaffold loads");
        assert_eq!(
            stage_agents(&cfg),
            [id, id],
            "the implement and checkin stages run the implementer"
        );
    }

    rigger::test_cases! {
        /// The Rust set brings its own implementer: `rust-engineer`, carrying the base seed's
        /// text verbatim.
        init_with_the_rust_set_writes_and_names_its_implementer:
            assert_init_scaffolds_the_implementer(
                &repo_sets(),
                Some("Cargo.toml"),
                "rust-engineer",
                "---\nid: rust-engineer\nmodel: opus\ntools: [Read, Edit, Write, Grep, Glob, Bash, \
                 Agent]\nisolation: worktree\nrecurse: true\n---\nYou implement ONE \
                 fully-specified unit inside your worktree, in idiomatic Rust.\nWrite the failing \
                 test first, confirm RED, implement minimally, confirm GREEN, run the\nchecks your \
                 change needs (cargo fmt --all --check, cargo clippy, the tests you touched), \
                 commit.\nThe workflow's gates run the full battery on the commit.\n",
            );
        /// With no set matched, the language-neutral `implementer`: the base seed's text with
        /// its language cut.
        init_with_no_set_writes_and_names_the_language_neutral_implementer:
            assert_init_scaffolds_the_implementer(
                &repo_sets(),
                None,
                "implementer",
                crate::test_support::LANGUAGE_NEUTRAL_IMPLEMENTER,
            );
        /// The id is the one the matched set's persona carries, whatever it is.
        init_with_a_set_writes_and_names_the_id_its_persona_carries:
            assert_init_scaffolds_the_implementer(
                &[synthetic(with_implementer!(
                    "detect: [m]\ngates: \"\"\nimplement: []\ncheckin: []\n"
                ))],
                Some("m"),
                "maker",
                "---\nid: maker\n---\nBuild.\n",
            );
    }

    /// An existing project keeps what an earlier `rigger init` wrote: a workflow whose implement
    /// and checkin stages run `rust-engineer` and that persona stay byte for byte, with or without
    /// the Rust set's marker, and a rerun writes the absent role seeds and no implementer persona.
    fn assert_init_keeps_an_earlier_rust_engineer_scaffold(marker: Option<&str>) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if let Some(marker) = marker {
            std::fs::write(root.join(marker), "").unwrap();
        }
        let agents = root.join(RIGGER_DIR).join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        let workflow =
            scaffold_workflow(None).replace("agent: implementer", "agent: rust-engineer");
        std::fs::write(root.join(RIGGER_DIR).join("workflow.yml"), &workflow).unwrap();
        let mine = "---\nid: rust-engineer\n---\nMine.\n";
        std::fs::write(agents.join("rust-engineer.md"), mine).unwrap();
        let report = init_project(root, &repo_sets()).expect("init must keep the scaffold");
        assert!(!report.wrote_workflow);
        assert_eq!(
            std::fs::read_to_string(root.join(RIGGER_DIR).join("workflow.yml")).unwrap(),
            workflow
        );
        assert_eq!(
            std::fs::read_to_string(agents.join("rust-engineer.md")).unwrap(),
            mine
        );
        let mut reported = report.new_agents.clone();
        reported.sort();
        assert_eq!(reported, ROLE_SEED_FILES, "the agents reported new");
        assert_eq!(
            sorted_dir_names(&agents),
            agents_beside("rust-engineer.md"),
            "the agents on disk"
        );
    }

    rigger::test_cases! {
        /// Without the Rust set's marker, the earlier scaffold's `rust-engineer` stays.
        init_keeps_an_earlier_rust_engineer_scaffold_with_no_set:
            assert_init_keeps_an_earlier_rust_engineer_scaffold(None);
        /// Beside a root `Cargo.toml`, the earlier persona is kept, never overwritten by the set's.
        init_keeps_an_earlier_rust_engineer_scaffold_beside_the_rust_set:
            assert_init_keeps_an_earlier_rust_engineer_scaffold(Some("Cargo.toml"));
    }

    #[test]
    fn ssh_https_and_git_suffix_forms_of_one_repo_mint_identical_ids() {
        let forms = [
            "git@github.com:Acme/Repo.git",
            "https://github.com/Acme/Repo.git",
            "https://github.com/Acme/Repo",
            "ssh://git@github.com/Acme/Repo.git",
            "git://github.com/Acme/Repo.git",
            "https://GitHub.com/Acme/Repo.git/",
        ];
        // Every form canonicalizes to the same normalized URL...
        assert_eq!(normalize_origin_url(forms[0]), "github.com/Acme/Repo");
        for f in forms {
            assert_eq!(
                normalize_origin_url(f),
                "github.com/Acme/Repo",
                "form {f:?} must normalize identically"
            );
        }
        // ...so the derived stable id is identical across all forms.
        let id0 = format!(
            "{:016x}",
            fnv1a_64(normalize_origin_url(forms[0]).as_bytes())
        );
        for f in forms {
            let id = format!("{:016x}", fnv1a_64(normalize_origin_url(f).as_bytes()));
            assert_eq!(id, id0, "form {f:?} must mint the same id");
        }
    }

    #[test]
    fn normalize_origin_url_separates_distinct_repos_and_lowercases_only_the_host() {
        assert_ne!(
            normalize_origin_url("git@github.com:Acme/One.git"),
            normalize_origin_url("git@github.com:Acme/Two.git")
        );
        // Host case is normalized; path case is significant (never lowercased).
        assert_eq!(
            normalize_origin_url("https://GITHUB.com/Acme/Repo"),
            normalize_origin_url("https://github.com/Acme/Repo")
        );
        assert_ne!(
            normalize_origin_url("https://github.com/Acme/Repo"),
            normalize_origin_url("https://github.com/acme/repo")
        );
    }

    /// Criterion 4: scaffolding is idempotent. The first `init_project` on an empty
    /// project changes the tree and reports the agents it wrote; a second run finds
    /// everything present and is a silent no-op (`changed: false`, no new agents), so
    /// `rigger setup` / `rigger init` re-run without side effects.
    #[test]
    fn init_project_is_idempotent_reporting_new_work_only_once() {
        let dir = tempfile::tempdir().unwrap();

        let first =
            init_project(dir.path(), &repo_sets()).expect("first init scaffolds the project");
        assert!(
            first.changed(),
            "the first init on an empty project must change the tree"
        );
        assert!(
            !first.new_agents.is_empty(),
            "the first init scaffolds the workflow's referenced agents"
        );

        let second = init_project(dir.path(), &repo_sets()).expect("a rerun must succeed");
        assert!(
            !second.changed(),
            "a rerun on an initialized project must change nothing"
        );
        assert!(
            second.new_agents.is_empty(),
            "a rerun scaffolds no new agents"
        );
    }

    /// Criterion 4 (spec 05): the setup/init summary is HONEST per artifact - it must
    /// never claim a scaffold action it did not perform. On a gitignore-only repair (the
    /// primary Gap-9 upgrade path: `workflow.yml`, the agents, and the hook are all
    /// already present, but a `.gitignore` entry was lost and gets re-appended) the
    /// summary reports ONLY the gitignore change and does NOT emit the false "scaffolded
    /// workflow.yml / agents / installed hook" line. Regression-locks
    /// adv-u4-coarse-changed-summary-lies.
    #[test]
    fn scaffold_summary_reports_only_the_gitignore_change_on_a_gitignore_only_repair() {
        let dir = tempfile::tempdir().unwrap();

        // First init scaffolds everything AND appends the `RUNTIME_IGNORES` .gitignore
        // entries (a non-git temp dir is untracked, so the entries are written).
        let first =
            init_project(dir.path(), &repo_sets()).expect("first init scaffolds the project");
        assert!(
            first.wrote_workflow && !first.new_agents.is_empty() && first.wrote_hook,
            "the first init writes workflow.yml, the agents, and the hook"
        );
        assert!(
            !first.gitignore_added.is_empty(),
            "the first init appends the RUNTIME_IGNORES .gitignore entries"
        );

        // Simulate the Gap-9 upgrade path: only `.gitignore` needs repair; every other
        // scaffold artifact is still present and byte-identical.
        std::fs::remove_file(dir.path().join(".gitignore")).unwrap();

        let repair =
            init_project(dir.path(), &repo_sets()).expect("a gitignore-only repair must succeed");
        assert!(
            !repair.wrote_workflow,
            "workflow.yml already exists; it must NOT be reported as scaffolded"
        );
        assert!(
            repair.new_agents.is_empty(),
            "the agents already exist; none are newly written"
        );
        assert!(
            !repair.wrote_hook,
            "the hook is already installed; it must NOT be reported as installed"
        );
        assert!(
            !repair.gitignore_added.is_empty(),
            "the lost .gitignore entries are re-appended - the ONE real change this run made"
        );

        // The summary must report the gitignore change and NOTHING it did not do.
        let lines = scaffold_summary_lines(&repair);
        assert_eq!(
            lines.len(),
            1,
            "a gitignore-only repair reports exactly one line, got: {lines:?}"
        );
        assert!(
            lines[0].contains(".gitignore"),
            "the one line must report the gitignore change, got: {:?}",
            lines[0]
        );
        assert!(
            !lines.iter().any(|l| {
                l.contains("workflow.yml")
                    || l.contains(".rigger/agents/")
                    || l.contains("SessionStart hook")
            }),
            "a gitignore-only repair must not claim it scaffolded the workflow, agents, or \
             hook: {lines:?}"
        );
    }

    /// `rigger init`/`setup` on a fresh consumer repo appends one ignore line per `patterns`
    /// entry (reporting each), and a rerun appends none of them again - no duplicate accrues.
    fn assert_init_gitignores_idempotently(patterns: &[&str]) {
        let dir = tempfile::tempdir().unwrap();
        let first =
            init_project(dir.path(), &repo_sets()).expect("first init scaffolds the project");
        let gitignore = dir.path().join(".gitignore");
        let content = std::fs::read_to_string(&gitignore).unwrap();
        let second = init_project(dir.path(), &repo_sets()).expect("a rerun must succeed");
        let after = std::fs::read_to_string(&gitignore).unwrap();
        for pattern in patterns {
            assert!(
                first.gitignore_added.contains(&pattern.to_string()),
                "the first init reports appending the {pattern} ignore pattern, got: {:?}",
                first.gitignore_added
            );
            assert!(
                content.lines().any(|l| l.trim() == *pattern),
                "the written .gitignore ignores {pattern}, got:\n{content}"
            );
            assert!(
                !second.gitignore_added.contains(&pattern.to_string()),
                "a rerun re-appends no {pattern} ignore pattern, got: {:?}",
                second.gitignore_added
            );
            assert_eq!(
                after.lines().filter(|l| l.trim() == *pattern).count(),
                1,
                "exactly one {pattern} ignore line - no duplicate accrued, got:\n{after}"
            );
        }
    }

    rigger::test_cases! {
        /// Spec 46, criterion 1 (CONSUMER GITIGNORE): the dash has two runtime breadcrumbs
        /// under `.rigger/` - `.rigger/dash.url` and `.rigger/dash.marker`. Left
        /// untracked-and-not-ignored in a consumer's repo they get swept into a unit worktree's
        /// commit by `git add`, then collide with the live dash's rewrites when the conductor
        /// merges the unit (`git merge` aborts with "untracked working tree files would be
        /// overwritten"). So `rigger init`/`setup` must append an ignore line for BOTH, exactly
        /// as it does for the other machine-local installs, and the append must be idempotent -
        /// a second setup adds no duplicate line.
        /// The round-8 `.rigger/dash.attempt` breadcrumb (spec 69) carries the same
        /// collision-with-a-unit-commit risk as the other two.
        init_project_gitignores_the_dash_runtime_breadcrumbs_idempotently:
            assert_init_gitignores_idempotently(&[
            ".rigger/dash.url",
            ".rigger/dash.marker",
            ".rigger/dash.attempt",
        ]);
        /// Spec 48, SECRETS DISCIPLINE: the per-machine connection-string secret file
        /// `.rigger/store.conn` (store resolver rung 3) carries credentials, so `rigger init`/`setup`
        /// must git-ignore it BY CONSTRUCTION - the same scaffold mechanism that ignores the dash
        /// breadcrumbs - so a developer who drops their credentials into it can never commit them, and
        /// the committed project config never requires a secret. The append is idempotent: a second
        /// setup adds no duplicate line.
        init_project_gitignores_the_store_conn_secret_file_idempotently:
            assert_init_gitignores_idempotently(&[".rigger/store.conn"]);
        /// The code store's snapshots are a per-machine projection of the tree, rewritten by
        /// every graph read, so `rigger init`/`setup` ignores them like the other runtime state.
        init_project_gitignores_the_code_store_idempotently:
            assert_init_gitignores_idempotently(&[".rigger/store"]);
        /// The output of the driver a check last relaunched is per-machine runtime state,
        /// rewritten at every relaunch, so `rigger init`/`setup` ignores it like the dash's.
        init_project_gitignores_the_relaunched_driver_output_idempotently:
            assert_init_gitignores_idempotently(&[".rigger/driver.out"]);
        /// The lines a session's keeper appends when it could not tell its driver what its end
        /// left running are per-machine runtime state, so `rigger init`/`setup` ignores them
        /// like the relaunched driver's output.
        init_project_gitignores_the_keeper_output_idempotently:
            assert_init_gitignores_idempotently(&[".rigger/keeper.out"]);
    }

    /// What `git check-ignore --verbose --non-matching` answers for each of `paths` in the
    /// repository at `root`, in order: each path beside the file and the pattern of the rule that
    /// ignores it, or `None` when no rule does. The excludes file is an absent one, so the
    /// operator's own global ignore rules never answer for the project's.
    fn ignoring_rules(root: &Path, paths: &[&str]) -> Vec<(String, Option<(String, String)>)> {
        let excludes = format!(
            "core.excludesFile={}",
            root.join("absent-excludes").display()
        );
        let check = [
            "-c",
            &excludes,
            "check-ignore",
            "--verbose",
            "--non-matching",
            "--",
        ];
        let out = run_git(root, &[&check[..], paths].concat());
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| {
                let (rule, path) = line.split_once('\t').unwrap_or((line, ""));
                let mut fields = rule.splitn(3, ':');
                let (file, pattern) = (
                    fields.next().unwrap_or_default(),
                    fields.nth(1).unwrap_or_default(),
                );
                let source = (!file.is_empty()).then(|| (file.to_string(), pattern.to_string()));
                (path.to_string(), source)
            })
            .collect()
    }

    /// Spec 125, criterion 13: in a fresh git repository `init_project` has run on, the
    /// project's own `.gitignore` ignores each file rigger writes at run time by the line naming
    /// its class, and none of the project's configuration, which stays tracked. Each row is a
    /// path and the `.gitignore` pattern git reports ignoring it, as written, or `None` for a
    /// path no rule ignores. The scratch fallback's, the playbook pool's, the keeper output's and
    /// the episode archive's rows are built from the constants the code reads for those paths, so
    /// renaming any of the first three turns its row red, and the archive's rows turn red when a
    /// rename takes the file out of the `.db` class.
    #[test]
    fn a_new_project_ignores_riggers_runtime_files_by_class_and_keeps_its_configuration() {
        let scratch = format!(
            "{RIGGER_DIR}/{}",
            rigger::worktree::REPOSITORY_SCRATCH_SUBDIR
        );
        let pool = format!("{RIGGER_DIR}/{}", rigger::playbooks::POOL_SUBDIR);
        let (in_scratch, in_pool) = (format!("{scratch}/x"), format!("{pool}/x"));
        let keeper_output = format!("{RIGGER_DIR}/{}", relaunch::KEEPER_OUTPUT_FILE);
        let archive = format!("{RIGGER_DIR}/{}", rigger::retention::EPISODE_ARCHIVE);
        let (archive_wal, archive_shm) = (format!("{archive}-wal"), format!("{archive}-shm"));
        let rows: [(&str, Option<&str>); 31] = [
            (".claude/settings.json", Some(".claude")),
            (".rigger/events.db", Some(".rigger/*.db")),
            (".rigger/events.db-wal", Some(".rigger/*.db-wal")),
            (".rigger/events.db-shm", Some(".rigger/*.db-shm")),
            (&archive, Some(".rigger/*.db")),
            (&archive_wal, Some(".rigger/*.db-wal")),
            (&archive_shm, Some(".rigger/*.db-shm")),
            (".rigger/graph.db", Some(".rigger/*.db")),
            (".rigger/graph.db.lock", Some(".rigger/*.lock")),
            (".rigger/progress.db", Some(".rigger/*.db")),
            (".rigger/step.lock", Some(".rigger/*.lock")),
            (".rigger/store/x", Some(".rigger/store")),
            (&in_scratch, Some(&scratch)),
            (&in_pool, Some(&pool)),
            (".rigger/dash.url", Some(".rigger/dash.url")),
            (".rigger/dash.marker", Some(".rigger/dash.marker")),
            (".rigger/dash.attempt", Some(".rigger/dash.attempt")),
            (".rigger/driver.out", Some(".rigger/driver.out")),
            (&keeper_output, Some(&keeper_output)),
            (".rigger/store.conn", Some(".rigger/store.conn")),
            (".rigger/events.db.bak-x", Some(".rigger/*.bak-*")),
            (".rigger/events.db.bak", Some(".rigger/*.db.*")),
            (".rigger/graph.db.rebuild", Some(".rigger/*.db.*")),
            (".rigger/graph.db.rebuild-wal", Some(".rigger/*.db.*")),
            (".rigger/graph.db.pruned", Some(".rigger/*.db.*")),
            (".rigger/workflow.yml", None),
            (".rigger/agents/planner.md", None),
            (".rigger/project.id", None),
            (".rigger/gates/red-before-green.sh", None),
            (".rigger/instructions/README.md", None),
            (".rigger/docs-overlay.yml", None),
        ];
        let dir = tempfile::tempdir().unwrap();
        git_init_quiet(dir.path());
        init_project(dir.path(), &[]).expect("init must scaffold");
        let paths: Vec<&str> = rows.iter().map(|(path, _)| *path).collect();
        let expected: Vec<(String, Option<(String, String)>)> = rows
            .iter()
            .map(|(path, pattern)| {
                let source = pattern.map(|p| (".gitignore".to_string(), p.to_string()));
                (path.to_string(), source)
            })
            .collect();
        assert_eq!(
            ignoring_rules(dir.path(), &paths),
            expected,
            "each runtime file is ignored by its class line in the project's .gitignore, and no \
             configuration file is"
        );
    }

    /// The summary's `.gitignore` line names every pattern the run appended, in order, as
    /// keeping machine-local installs and rigger's runtime files untracked.
    #[test]
    fn scaffold_summary_names_the_appended_ignore_lines_as_keeping_runtime_files_untracked() {
        let report = ScaffoldReport {
            gitignore_added: vec![".claude".to_string(), ".rigger/*.db".to_string()],
            ..ScaffoldReport::default()
        };
        assert_eq!(
            scaffold_summary_lines(&report),
            [
                "added .gitignore entries so machine-local installs and rigger's runtime files \
                 stay untracked: .claude, .rigger/*.db"
            ]
        );
    }

    /// The code store's facts memo lies under `.rigger/store`, so in a project setup has run on
    /// the project's own `.gitignore` ignores it by the code store's line: a memo entry never
    /// reads as a dirty tree nor rides a commit.
    #[test]
    fn init_project_ignores_the_code_facts_memo_by_the_code_store_line() {
        let dir = tempfile::tempdir().unwrap();
        git_init_quiet(dir.path());
        init_project(dir.path(), &repo_sets()).expect("init must scaffold");
        let memo = rigger_store::code::Store::new(dir.path()).memo_dir();
        let entry = memo.join("entry.facts");
        let relative = entry.strip_prefix(dir.path()).unwrap().to_str().unwrap();
        assert_eq!(
            ignoring_rules(dir.path(), &[relative]),
            [(
                relative.to_string(),
                Some((".gitignore".to_string(), ".rigger/store".to_string()))
            )],
            "the memo is ignored by the project's .rigger/store line"
        );
    }

    /// Spec 46, criterion 1 (CONSUMER GITIGNORE), the broad-rule corner: even when a
    /// consumer's OWN committed `.gitignore` already covers both dash breadcrumbs through a
    /// broader rule (`.rigger/`), setup STILL appends the explicit `.rigger/dash.url` and
    /// `.rigger/dash.marker` lines. The committed `.gitignore` must be self-contained and
    /// portable, never contingent on any ignore resolution that could differ per machine, so
    /// the required lines are always present in the artifact shipped to a teammate/CI. The
    /// redundant-but-correct per-file line is harmless; the exact-line idempotency guard still
    /// prevents any duplicate. Proves setup does NOT let a broader ignore rule suppress the
    /// explicit dash lines (the regression a machine-local `git check-ignore` skip introduced).
    #[test]
    fn init_project_still_writes_the_dash_ignore_lines_when_a_broader_rule_covers_them() {
        let dir = tempfile::tempdir().unwrap();
        git_init_quiet(dir.path());
        // The consumer's own repo already ignores the entire runtime dir through a broad rule.
        std::fs::write(dir.path().join(".gitignore"), ".rigger/\n").unwrap();

        let report = init_project(dir.path(), &repo_sets()).expect("init must scaffold");
        assert!(
            report
                .gitignore_added
                .contains(&".rigger/dash.url".to_string())
                && report
                    .gitignore_added
                    .contains(&".rigger/dash.marker".to_string())
                && report
                    .gitignore_added
                    .contains(&".rigger/dash.attempt".to_string()),
            "setup appends the explicit dash lines (including the round-8 attempt breadcrumb) \
             even when .rigger/ broadly covers them, so the committed .gitignore stays \
             self-contained, got: {:?}",
            report.gitignore_added
        );

        let content = std::fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert!(
            content.lines().any(|l| l.trim() == ".rigger/dash.url")
                && content.lines().any(|l| l.trim() == ".rigger/dash.marker")
                && content.lines().any(|l| l.trim() == ".rigger/dash.attempt"),
            "all three explicit per-file dash ignore lines are present in the committed \
             .gitignore even though .rigger/ already covers them, got:\n{content}"
        );

        // Idempotent: a rerun re-appends nothing (the exact lines are already present), so the
        // redundant-but-correct lines never accrue a duplicate.
        let second = init_project(dir.path(), &repo_sets()).expect("a rerun must succeed");
        assert!(
            !second
                .gitignore_added
                .contains(&".rigger/dash.url".to_string())
                && !second
                    .gitignore_added
                    .contains(&".rigger/dash.marker".to_string())
                && !second
                    .gitignore_added
                    .contains(&".rigger/dash.attempt".to_string()),
            "a rerun re-appends no dash line (exact-line idempotency), got: {:?}",
            second.gitignore_added
        );
    }

    /// Spec 125's existing-data corner: a `.gitignore` already carrying a runtime line, spelled
    /// with or without a trailing `/` and padded or not, keeps that line as it is. `init_project`
    /// appends every other line it writes to an empty `.gitignore`, in the same order, and
    /// reports exactly the lines it appended.
    #[test]
    fn init_project_keeps_an_existing_runtime_ignore_line_in_any_spelling_and_appends_the_rest() {
        let fresh = tempfile::tempdir().unwrap();
        let fresh_report = init_project(fresh.path(), &[]).expect("init must scaffold");
        let fresh_lines: Vec<String> = std::fs::read_to_string(fresh.path().join(".gitignore"))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            fresh_report.gitignore_added, fresh_lines,
            "a fresh init reports exactly the lines it wrote"
        );
        let rows = [
            (".claude/", ".claude"),
            (".claude", ".claude"),
            (".rigger/tmp/", ".rigger/tmp"),
            (".rigger/playbooks/", ".rigger/playbooks"),
            ("  .rigger/store/  ", ".rigger/store"),
            (".rigger/dash.url", ".rigger/dash.url"),
        ];
        for (existing, covered) in rows {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join(".gitignore"), format!("{existing}\n")).unwrap();
            let report = init_project(dir.path(), &[]).expect("init must scaffold");
            let written = std::fs::read_to_string(dir.path().join(".gitignore")).unwrap();
            let appended: Vec<String> = fresh_lines
                .iter()
                .filter(|line| *line != covered)
                .cloned()
                .collect();
            assert_eq!(
                (
                    written.lines().map(str::to_string).collect::<Vec<_>>(),
                    report.gitignore_added
                ),
                (
                    [vec![existing.to_string()], appended.clone()].concat(),
                    appended
                ),
                "an existing {existing:?} line stays as it is and covers {covered}: init appends \
                 and reports every other line"
            );
        }
    }

    /// Spec 08 item 2: the scaffold seed and the scaffold workflow reference the SAME
    /// canonical persona set - every seeded agent is referenced by the workflow and every
    /// referenced agent is seeded (no stray, unreferenced persona on a fresh-repo init) -
    /// and that set is the canonical seven, the language-neutral `implementer` and the test
    /// author `sdet-author` among them, with NONE of the three generic placeholder personas. A
    /// regression re-seeding a generic stray, or seeding an agent the workflow does not
    /// reference, fails here.
    #[test]
    fn scaffold_agents_and_workflow_reference_the_same_canonical_set() {
        use std::collections::BTreeSet;

        // Every agent id a scaffolded workflow references.
        let referenced_by = |workflow: &str| -> BTreeSet<String> {
            let wf: config::Workflow =
                serde_yaml::from_str(workflow).expect("the scaffolded workflow must parse");
            wf.agent_ids().collect()
        };
        let referenced = referenced_by(&scaffold_workflow(None));
        for (label, _, workflow) in every_rendering() {
            // A set's rendering names its own implementer, on both unit stages, in place of the
            // language-neutral `implementer`; every other id is the no-set rendering's.
            let wf: config::Workflow = serde_yaml::from_str(&workflow).unwrap();
            let implementer = &wf.stages["implement"].agent;
            assert_eq!(&wf.stages["checkin"].agent, implementer, "{label}");
            let mut want = referenced.clone();
            want.remove("implementer");
            want.insert(implementer.clone());
            assert_eq!(referenced_by(&workflow), want, "{label}");
        }

        // Every agent id the scaffold seeds.
        let seeded: BTreeSet<String> = SCAFFOLD_AGENTS
            .iter()
            .map(|(_, c)| {
                config::parse_agent(c.as_bytes())
                    .expect("every seeded agent must parse")
                    .id
            })
            .collect();

        assert_eq!(
            seeded, referenced,
            "the seed and the scaffolded workflow must reference the same persona set: \
             seeded={seeded:?} referenced={referenced:?}"
        );

        let canonical: BTreeSet<String> = [
            "planner",
            "implementer",
            "architecture-reviewer",
            "sdet",
            "sdet-author",
            "adversary",
            "adjudicator",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            seeded, canonical,
            "the seed is exactly the canonical persona set"
        );

        // The three generic placeholder personas are gone for good - not a filename, not an
        // id (the strays spec 05/08 removed and must never re-scaffold).
        for stray in [
            "devils-advocate",
            "reviewer.architecture",
            "reviewer.technical",
        ] {
            assert!(
                !seeded.contains(stray),
                "the generic persona {stray:?} must not be seeded"
            );
            assert!(
                !SCAFFOLD_AGENTS
                    .iter()
                    .any(|(f, _)| *f == format!("{stray}.md")),
                "the generic file {stray}.md must not be seeded"
            );
        }
    }

    /// Spec 08 item 3: the referenced-agent scaffold-skip filter. `init_project` scaffolds
    /// ONLY the seeded agents the workflow references, and skips (never writes) a seeded
    /// agent the workflow does not reference. Driven with a workflow that references just
    /// two of the seven seeded agents and declares no test author: exactly those two are
    /// written, the other five are not.
    #[test]
    fn init_scaffolds_only_the_workflow_referenced_agents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rigger = root.join(RIGGER_DIR);
        let agents = rigger.join("agents");
        std::fs::create_dir_all(&agents).unwrap();

        // A pre-existing workflow that references only `planner` and `adversary`.
        // `init_project` keeps it (write_if_absent) and scaffolds against ITS references.
        std::fs::write(
            rigger.join("workflow.yml"),
            "stages:\n  plan:\n    agent: planner\n  go:\n    agent: adversary\n",
        )
        .unwrap();

        let report =
            init_project(root, &repo_sets()).expect("init must scaffold the referenced agents");

        assert!(
            agents.join("planner.md").exists(),
            "referenced planner seeded"
        );
        assert!(
            agents.join("adversary.md").exists(),
            "referenced adversary seeded"
        );
        for skipped in [
            "implementer.md",
            "architecture-reviewer.md",
            "sdet.md",
            "sdet-author.md",
            "adjudicator.md",
        ] {
            assert!(
                !agents.join(skipped).exists(),
                "an unreferenced seeded agent must NOT be scaffolded: {skipped}"
            );
        }
        let mut got = report.new_agents.clone();
        got.sort();
        assert_eq!(
            got,
            ["adversary.md", "planner.md"],
            "only the workflow-referenced agents are newly written"
        );
    }

    /// Checkin-round fix: `init_project` must fail loudly on a workflow.yml carrying an
    /// unrecognized key, never silently reinterpret the parse error as the empty-repo
    /// signal and scaffold every default agent over a deliberately curated fleet. A
    /// pre-existing two-agent fleet (mirroring the test above) is left exactly as it was -
    /// no new agent file appears - and `init_project` returns `Err` naming the dotted path.
    #[test]
    fn init_project_errors_loudly_on_an_unknown_key_and_does_not_scaffold_agents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rigger = root.join(RIGGER_DIR);
        let agents = rigger.join("agents");
        std::fs::create_dir_all(&agents).unwrap();

        // A pre-existing curated fleet (only `planner` + `adversary` referenced) whose
        // workflow.yml has since picked up a typo'd key.
        std::fs::write(
            rigger.join("workflow.yml"),
            "stages:\n  plan:\n    agent: planner\n  go:\n    agent: adversary\n  \
             bad:\n    agent: planner\n    gatez: [build]\n",
        )
        .unwrap();
        std::fs::write(
            agents.join("planner.md"),
            "---\nid: planner\n---\nCustom.\n",
        )
        .unwrap();
        std::fs::write(
            agents.join("adversary.md"),
            "---\nid: adversary\n---\nCustom.\n",
        )
        .unwrap();

        let err = init_project(root, &repo_sets()).expect_err(
            "a workflow.yml carrying an unknown key must fail init, not silently \
                          re-scaffold the default fleet",
        );
        assert!(
            err.to_string().contains("stages.bad.gatez: unknown key"),
            "must name the dotted path of the unrecognized key: {err}"
        );

        for skipped in [
            "implementer.md",
            "architecture-reviewer.md",
            "sdet.md",
            "sdet-author.md",
            "adjudicator.md",
        ] {
            assert!(
                !agents.join(skipped).exists(),
                "a failed load must NEVER fall back to scaffolding the full default fleet: \
                 {skipped} must not have been written"
            );
        }
    }

    /// Spec 08 item 3: `get_referenced_agent_ids` - the source of truth the scaffold-skip
    /// filter reads - returns exactly the agent ids the workflow references, and an empty
    /// set when there is no workflow (the empty-repo signal `init_project` uses to seed the
    /// full default fleet).
    #[test]
    fn get_referenced_agent_ids_reads_the_scaffolded_workflows_fleet() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rigger = root.join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger).unwrap();
        std::fs::write(rigger.join("workflow.yml"), scaffold_workflow(None)).unwrap();

        let ids = get_referenced_agent_ids(root).unwrap();
        let want: std::collections::HashSet<String> = [
            "planner",
            "implementer",
            "architecture-reviewer",
            "sdet",
            "sdet-author",
            "adversary",
            "adjudicator",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            ids, want,
            "the referenced fleet is exactly the scaffolded canonical seven"
        );

        let empty = tempfile::tempdir().unwrap();
        assert!(
            get_referenced_agent_ids(empty.path()).unwrap().is_empty(),
            "no workflow.yml yields an empty referenced set (the empty-repo seed signal)"
        );
    }

    /// Checkin-round fix (rejecting `arch-checkin-c3-get-referenced-agent-ids-bypasses-
    /// canonical-parser` / `adv-checkin-uphold-sharpen-arch-agent-ids-silent-swallow`): a
    /// workflow.yml carrying an unrecognized key must fail `get_referenced_agent_ids` with
    /// a real `Err` naming the dotted path, not the empty-repo `Ok(HashSet::new())` a raw
    /// `serde_yaml::from_str` bypassing `deny_unknown_fields`'s canonical parser used to
    /// produce. A PRESENT-but-malformed workflow is never the same signal as an ABSENT one
    /// (the empty-repo case the prior test above still covers): only the latter may resolve
    /// to an empty set.
    #[test]
    fn get_referenced_agent_ids_errors_loudly_on_an_unknown_key_instead_of_returning_empty() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rigger = root.join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger).unwrap();
        std::fs::write(
            rigger.join("workflow.yml"),
            "defaults:\n  max_parallel_unitz: 2\n",
        )
        .unwrap();

        let err = get_referenced_agent_ids(root)
            .expect_err("an unknown key must fail to load, never resolve to an empty set");
        assert!(
            err.to_string()
                .contains("defaults.max_parallel_unitz: unknown key"),
            "must name the dotted path of the unrecognized key through the canonical parser: {err}"
        );
    }

    /// A WORKFLOW THAT CANNOT BE READ IS LOUD, NEVER ABSENT: GIVEN a project whose `.rigger` is a
    /// file, so the path of its workflow cannot be read, THEN the referenced set is that read's
    /// error, as every other reader of a project's workflow answers it, never the empty set only
    /// an absent workflow gives.
    #[cfg(unix)]
    #[test]
    fn get_referenced_agent_ids_is_the_read_error_when_the_workflow_path_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(RIGGER_DIR), "").unwrap();
        let got = get_referenced_agent_ids(dir.path()).map_err(|e| e.to_string());
        assert_eq!(
            got,
            Err("config: read workflow: Not a directory (os error 20)".to_string())
        );
    }

    /// Spec 08 item 4: a FAILED scaffold write is an error naming the artifact, never a
    /// swallowed `false` that drops the artifact from the summary while setup exits 0. An
    /// already-present file is a silent `Ok(false)` (kept), a fresh path is `Ok(true)`
    /// (wrote), and a genuine write failure is `Err` naming the path.
    #[test]
    fn write_if_absent_wrote_kept_and_errors_naming_the_artifact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Fresh path -> wrote.
        let fresh = root.join("fresh.txt");
        assert!(
            write_if_absent(&fresh, "hi").unwrap(),
            "a fresh path is newly written"
        );
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "hi");

        // Already present -> kept, silent, and left byte-for-byte untouched.
        assert!(
            !write_if_absent(&fresh, "OVERWRITE").unwrap(),
            "an existing file is kept, not rewritten"
        );
        assert_eq!(
            std::fs::read_to_string(&fresh).unwrap(),
            "hi",
            "keeping never touches the existing bytes"
        );

        // A genuine write failure (the parent directory does not exist) is an ERROR that
        // names the artifact - not a swallowed false.
        let unwritable = root.join("no-such-dir").join("agent.md");
        let err = write_if_absent(&unwritable, "x")
            .expect_err("a failed write must be an error, not a swallowed false");
        assert!(
            err.to_string().contains("agent.md"),
            "the error must name the artifact it could not write; got: {err}"
        );
    }

    // ---- `rigger setup --agents <dir>`: importing a starting fleet from a local dir ----

    /// `rigger init` takes `--template <dir>`, and `rigger setup` takes it and `--agents <dir>`:
    /// a bare command parses to no root and no import, each flag captures its directory as typed
    /// (a relative one stays relative) and a repeated flag its last, a flag with no value and an
    /// unknown argument - `--agents` to init among them - are each refused naming the command,
    /// never skipped. Each row is `(command, args, (template, agents) or the refusal)`.
    #[test]
    fn parse_setup_args_reads_the_template_root_and_the_agents_directory() {
        use SetupCommand::{Init, Setup};
        type Parsed<'a> = Result<(Option<&'a str>, Option<&'a str>), &'a str>;
        let rows: [(SetupCommand, &[&str], Parsed); 14] = [
            (Setup, &[], Ok((None, None))),
            (Init, &[], Ok((None, None))),
            (Setup, &["--agents", "/c"], Ok((None, Some("/c")))),
            (Setup, &["--template", "/r"], Ok((Some("/r"), None))),
            (Init, &["--template", "/r"], Ok((Some("/r"), None))),
            (
                Setup,
                &["--template", "/a", "--template", "/b"],
                Ok((Some("/b"), None)),
            ),
            (
                Setup,
                &["--agents", "/a", "--agents", "/b"],
                Ok((None, Some("/b"))),
            ),
            (
                Setup,
                &["--agents", "/c", "--template", "rel/root"],
                Ok((Some("rel/root"), Some("/c"))),
            ),
            (
                Init,
                &["--template"],
                Err("init: --template needs a directory argument"),
            ),
            (
                Setup,
                &["--template"],
                Err("setup: --template needs a directory argument"),
            ),
            (
                Setup,
                &["--agents"],
                Err(
                    "setup: --agents needs a directory argument (a local checkout of an agent \
                     collection)",
                ),
            ),
            (
                Init,
                &["--agents", "/c"],
                Err("init: unknown argument \"--agents\""),
            ),
            (
                Init,
                &["--bogus"],
                Err("init: unknown argument \"--bogus\""),
            ),
            (
                Setup,
                &["--bogus"],
                Err("setup: unknown argument \"--bogus\""),
            ),
        ];
        for (command, args, expected) in rows {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            let parsed =
                parse_setup_args(command, &args).map(|opts| (opts.template, opts.agents_dir));
            let expected = expected
                .map(|(template, agents)| (template.map(PathBuf::from), agents.map(PathBuf::from)))
                .map_err(str::to_string);
            assert_eq!(parsed, expected, "{command} {args:?}");
        }
    }

    /// [`stage_import`] then [`import_agents`] over the collection `src`, as `rigger setup
    /// --agents` runs them around the scaffold, here on a project already scaffolded.
    fn import(root: &Path, src: &Path) -> Result<ImportSummary, Box<dyn std::error::Error>> {
        import_agents(root, stage_import(root, src)?)
    }

    /// The import copies each `.md` from a local collection directory into
    /// `.rigger/agents/`, normalizing the collection's identity field (`name:`) to
    /// Rigger's `id:` so a foreign agent loads under Rigger's schema. The imported file
    /// parses via the same `config::parse_agent` the loader uses.
    #[test]
    fn import_agents_copies_and_normalizes_the_identity_field() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A valid project to validate against (workflow + the default fleet).
        init_project(root, &repo_sets()).unwrap();

        // A foreign collection whose agents use `name:` as their identity field (the
        // Claude Code / agency-agents shape), plus an extra unknown frontmatter key.
        let src = root.join("collection");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("researcher.md"),
            "---\nname: researcher\ndescription: digs up prior art\nmodel: sonnet\n---\n\
             You research prior art and cite sources.\n",
        )
        .unwrap();
        // A non-.md file must be ignored.
        std::fs::write(src.join("README.txt"), "not an agent").unwrap();

        let summary = import(root, &src).unwrap();
        assert_eq!(
            summary,
            ImportSummary {
                imported: 1,
                skipped: 0
            }
        );

        let imported = std::fs::read_to_string(root.join(".rigger/agents/researcher.md")).unwrap();
        assert!(
            imported.contains("id: researcher"),
            "the identity field must be normalized to `id:`; got:\n{imported}"
        );
        assert!(
            !imported.contains("name: researcher"),
            "the original `name:` identity key must be renamed, not left in place"
        );
        // The extra frontmatter and the prompt body survive the normalization untouched.
        assert!(imported.contains("description: digs up prior art"));
        assert!(imported.contains("You research prior art and cite sources."));

        // It parses under Rigger's schema with the normalized id.
        let a = config::parse_agent(imported.as_bytes()).unwrap();
        assert_eq!(a.id, "researcher");
        assert_eq!(a.model, "sonnet");
    }

    /// Import never overwrites an existing agent file: a collection file whose name
    /// collides with one already in `.rigger/agents/` is kept as-is and counted as
    /// skipped, so a re-run (or importing over the scaffolded fleet) is safe.
    #[test]
    fn import_agents_refuses_to_overwrite_an_existing_agent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_project(root, &repo_sets()).unwrap();

        // `planner.md` already exists (scaffolded by init_project). Capture it.
        let existing_path = root.join(".rigger/agents/planner.md");
        let original = std::fs::read_to_string(&existing_path).unwrap();

        let src = root.join("collection");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("planner.md"),
            "---\nname: planner\n---\nA DIFFERENT planner that must not clobber the local one.\n",
        )
        .unwrap();
        std::fs::write(
            src.join("newcomer.md"),
            "---\nid: newcomer\n---\nBrand new agent.\n",
        )
        .unwrap();

        let summary = import(root, &src).unwrap();
        assert_eq!(
            summary,
            ImportSummary {
                imported: 1,
                skipped: 1
            },
            "the colliding planner.md is skipped; only newcomer.md is imported"
        );
        assert_eq!(
            std::fs::read_to_string(&existing_path).unwrap(),
            original,
            "the pre-existing agent file must be left byte-for-byte untouched"
        );
        assert!(root.join(".rigger/agents/newcomer.md").exists());
    }

    /// Importing a collection of `files` into a freshly scaffolded project fails (`why`),
    /// and none of the files is written into `.rigger/agents/` - the import aborts atomically.
    fn assert_import_refused(files: &[(&str, &str)], why: &str) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_project(root, &repo_sets()).unwrap();
        let src = root.join("collection");
        std::fs::create_dir_all(&src).unwrap();
        for (name, content) in files {
            std::fs::write(src.join(name), content).unwrap();
        }
        assert!(import(root, &src).is_err(), "{why}");
        for (name, _) in files {
            assert!(
                !root.join(RIGGER_DIR).join("agents").join(name).exists(),
                "{name} must NOT be written - the import aborts before writing"
            );
        }
    }

    rigger::test_cases! {
        /// Import runs the same validation `rigger validate` applies: a malformed agent
        /// file (no frontmatter) fails the import loudly instead of writing a file that
        /// would later break `config::load`.
        import_agents_validates_and_rejects_a_malformed_agent: assert_import_refused(
            &[("broken.md", "no frontmatter here, just prose\n")],
            "an agent file with no YAML frontmatter must fail the import validation",
        );
        /// Import is atomic on an id collision with an agent already on disk. A collection
        /// file whose normalized id equals a scaffolded agent's - under a DIFFERENT filename,
        /// so the filename-only overwrite guard does not catch it - is rejected BEFORE any
        /// write, leaving `.rigger/agents/` untouched. Without this, the file is written and
        /// the trailing whole-fleet load then fails on the duplicate id, bricking every later
        /// `config::load`.
        import_agents_rejects_an_id_colliding_with_an_existing_agent: assert_import_refused(
            // A different filename, but its id collides with the scaffolded `planner`.
            &[(
                "my-planner.md",
                "---\nid: planner\n---\nA colliding planner under a new filename.\n",
            )],
            "an imported id that collides with an existing agent must fail the import",
        );
        /// Import is atomic on a duplicate id WITHIN one import: two collection files that
        /// normalize to the same id are rejected before either is written, so no half-import
        /// is left behind.
        import_agents_rejects_a_duplicate_id_within_one_import: assert_import_refused(
            // `name:` normalizes to the same `id: twin`.
            &[
                ("a-dup.md", "---\nid: twin\n---\nFirst.\n"),
                ("b-dup.md", "---\nname: twin\n---\nSecond.\n"),
            ],
            "two imported files sharing an id must fail the import",
        );
        /// Import rejects an agent whose identity field is present but blank - the empty-id
        /// arm - by the SAME rule `config::load` applies, and writes nothing. A `name:` with
        /// an empty value normalizes to a blank `id:`.
        import_agents_rejects_an_agent_with_a_blank_id: assert_import_refused(
            &[(
                "blank.md",
                "---\nname: \"\"\ndescription: has a blank identity\n---\nBody.\n",
            )],
            "a blank id must fail the import (the same rule config::load enforces)",
        );
    }

    /// Import runs the SAME whole-project validation `rigger validate` applies: a project
    /// whose workflow references a missing agent fails the import even when the imported
    /// file itself is well-formed. This drives the trailing `config::load` referential
    /// check.
    #[test]
    fn import_agents_runs_full_validation_and_rejects_a_broken_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        init_project(root, &repo_sets()).unwrap();
        // Break a workflow agent reference so the whole-project load fails referentially.
        let wf_path = root.join(".rigger/workflow.yml");
        let wf = std::fs::read_to_string(&wf_path).unwrap();
        std::fs::write(&wf_path, wf.replace("agent: implementer", "agent: ghost")).unwrap();

        let src = root.join("collection");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("newcomer.md"),
            "---\nid: newcomer\n---\nA well-formed new agent.\n",
        )
        .unwrap();

        assert!(
            import(root, &src).is_err(),
            "import must run the same validation `rigger validate` applies and reject a \
             project whose workflow references a missing agent"
        );
    }

    /// The scaffolded workflow (`rigger init`/`setup` on a NEW project) carries neither retired
    /// `build` key (spec 125 criterion 4): `rigger validate` refuses a `build.wrapper` or
    /// `build.cache_dir` value, so no rendering writes a `wrapper:` or `cache_dir:` line and
    /// both keys load empty.
    #[test]
    fn scaffold_workflow_carries_neither_retired_build_key() {
        for (label, set, workflow) in every_rendering() {
            let build = load_scaffold(set.as_ref(), &workflow).workflow.build;
            let retired_lines = workflow
                .lines()
                .filter(|l| {
                    let key = l.trim_start();
                    key.starts_with("wrapper:") || key.starts_with("cache_dir:")
                })
                .count();
            assert_eq!(
                (
                    build.wrapper.as_str(),
                    build.cache_dir.as_str(),
                    retired_lines
                ),
                ("", "", 0),
                "{label}: a freshly scaffolded workflow.yml carries no retired build key"
            );
        }
    }

    /// The scaffold declares no width, so a fresh project runs as many units at once as its
    /// build budget has slots.
    #[test]
    fn scaffold_workflow_leaves_the_width_to_the_build_slot_count() {
        for (label, set, workflow) in every_rendering() {
            assert_eq!(
                (
                    load_scaffold(set.as_ref(), &workflow)
                        .workflow
                        .defaults
                        .max_parallel_units,
                    workflow.matches("max_parallel_units").count()
                ),
                (0, 0),
                "{label}: a freshly scaffolded workflow.yml declares no width:\n{workflow}"
            );
        }
    }

    /// The fresh projects a new scaffold is proven over, none initialized yet: with no template
    /// root, and with this repository's root both matching no set and, beside a root
    /// `Cargo.toml`, matching the Rust one. Each row is its label, the sets `init_project` is
    /// handed, the project and the gate template set its scaffold names.
    fn fresh_scaffold_projects() -> [(
        &'static str,
        Vec<TemplateSet>,
        tempfile::TempDir,
        Option<&'static str>,
    ); 3] {
        let rust_project = tempfile::tempdir().unwrap();
        std::fs::write(rust_project.path().join("Cargo.toml"), "").unwrap();
        [
            (
                "no template root",
                Vec::new(),
                tempfile::tempdir().unwrap(),
                None,
            ),
            (
                "this repository's root, matching no set",
                repo_sets(),
                tempfile::tempdir().unwrap(),
                None,
            ),
            (
                "this repository's root, matching the rust set",
                repo_sets(),
                rust_project,
                Some("rust"),
            ),
        ]
    }

    /// Spec 125's A NEW SCAFFOLD BOUNDS ITS SPAWNS: the workflow `init_project` writes into a fresh
    /// project - with no template root, and with this repository's root both matching no set and
    /// matching the Rust one - declares `defaults.max_wall_clock: 3600` once, right after
    /// `max_retries` under its comment, and the written tree loads with that bound, so
    /// `unbounded_wall_clock_advisory` answers none over it.
    #[test]
    fn init_project_writes_a_workflow_that_bounds_every_spawn() {
        const DECLARED: &str =
            "  max_retries: 3\n  # The per-spawn wall-clock bound in seconds: a \
                                spawn silent past it with no result is stopped and\n  # recorded \
                                as an infrastructure fault, charging no attempt. 0 = unbounded.\n  \
                                max_wall_clock: 3600\n";
        for (label, sets, dir, gate_set) in fresh_scaffold_projects() {
            let report = init_project(dir.path(), &sets).expect("init must scaffold");
            let written =
                std::fs::read_to_string(dir.path().join(RIGGER_DIR).join("workflow.yml")).unwrap();
            let cfg = config_store::load(dir.path().to_str().unwrap())
                .unwrap_or_else(|e| panic!("{label}: the written tree must load: {e}"));
            assert_eq!(
                (
                    report.gate_set.as_deref(),
                    written.matches(DECLARED).count(),
                    written.matches("max_wall_clock").count(),
                    cfg.workflow.defaults.max_wall_clock,
                    config::unbounded_wall_clock_advisory(&cfg),
                ),
                (gate_set, 1, 1, 3600, None),
                "{label}: the written workflow bounds every spawn once, under its comment:\n{written}"
            );
        }
    }

    /// Spec 125's THE SCAFFOLD SEEDS A TEST AUTHOR: `init_project` into a fresh project - with no
    /// template root, and with this repository's root both matching no set and matching the Rust
    /// one - writes `.rigger/agents/sdet-author.md`, its frontmatter and its `## A
    /// documentation-only round` rule byte for byte, reported new; the written workflow declares
    /// `test_author: sdet-author` once, right after `grep_guard`; and
    /// the written tree loads with that test author among its seven agents. A project's own
    /// `sdet-author.md`, written before the init, is kept byte for byte and never reported new.
    #[test]
    fn init_project_seeds_a_test_author_and_keeps_a_projects_own() {
        const DECLARED: &str = "  grep_guard: true\n  # The agent that writes each \
                                unit's periphery tests after its own tests pass.\n  test_author: \
                                sdet-author\n";
        const OWN: &str = "---\nid: sdet-author\n---\nMine.\n";
        let seed = sdet_author_seed();
        let seeded = (
            "opus",
            vec!["Read", "Edit", "Write", "Grep", "Glob", "Bash", "Agent"],
            "worktree",
            true,
        );
        let cases = [
            (None, seed.as_str(), true, 7, seeded),
            (Some(OWN), OWN, false, 6, ("", Vec::new(), "", false)),
        ];
        for (own, text, reported_new, new_agents, frontmatter) in cases {
            for (label, sets, dir, gate_set) in fresh_scaffold_projects() {
                let agents = dir.path().join(RIGGER_DIR).join("agents");
                if let Some(own) = own {
                    std::fs::create_dir_all(&agents).unwrap();
                    std::fs::write(agents.join("sdet-author.md"), own).unwrap();
                }
                let report = init_project(dir.path(), &sets).expect("init must scaffold");
                let written =
                    std::fs::read_to_string(dir.path().join(RIGGER_DIR).join("workflow.yml"))
                        .unwrap();
                let cfg = config_store::load(dir.path().to_str().unwrap())
                    .unwrap_or_else(|e| panic!("{label}: the written tree must load: {e}"));
                assert_eq!(
                    (
                        report.gate_set.as_deref(),
                        std::fs::read_to_string(agents.join("sdet-author.md")).ok(),
                        report
                            .new_agents
                            .iter()
                            .any(|file| file == "sdet-author.md"),
                        report.new_agents.len(),
                        written.matches(DECLARED).count(),
                        written.matches("test_author").count(),
                        cfg.workflow.defaults.declared_test_author(),
                        cfg.agents.get("sdet-author").map(|author| (
                            author.model.as_str(),
                            author.tools.iter().map(String::as_str).collect::<Vec<_>>(),
                            author.isolation.as_str(),
                            author.recurse,
                        )),
                        cfg.agents.len(),
                    ),
                    (
                        gate_set,
                        Some(text.to_string()),
                        reported_new,
                        new_agents,
                        1,
                        1,
                        Some("sdet-author"),
                        Some(frontmatter.clone()),
                        7,
                    ),
                    "{label}, the project's own sdet-author.md {own:?}: the scaffold seeds the \
                     test author it declares once, under its comment:\n{written}"
                );
            }
        }
    }

    /// Spec 125's THE SCAFFOLD DECLARES THE SET'S ENVIRONMENT: the workflow `init_project` writes
    /// into a fresh project holds one `build:` block, under its comment, between the `defaults:`
    /// block and the gate library's comment, its `env` the matched set's: with this repository's
    /// root beside a root `Cargo.toml`, the Rust set's `CARGO_BUILD_JOBS` over `{jobs}` and
    /// `CARGO_TARGET_DIR` over `{build_cache}`; with no template root or no set matching, `{}`.
    /// The written tree loads declaring exactly those variables.
    #[test]
    fn init_project_writes_the_matched_sets_build_env() {
        for (label, sets, dir, gate_set) in fresh_scaffold_projects() {
            let (env, declared): (&str, &[(&str, &str)]) = match gate_set {
                Some("rust") => (RUST_SET_ENV_WRITTEN, &RUST_SET_ENV),
                None => ("{}", &[]),
                Some(other) => panic!("{label}: no expected env for the set {other}"),
            };
            let block = format!(
                "    adjudicator: adjudicator   # tier 3: neutral judge; its verdict gates the \
                 unit\n\n# The variables rigger exports to every gate and spawn, each a template \
                 over\n# {{build_cache}} (the site's build cache) and {{jobs}} (build.jobs); none \
                 by default.\nbuild:\n  env: {env}\n\n# A reusable library of gate commands, \
                 referenced by name from the stages below.\n"
            );
            let report = init_project(dir.path(), &sets).expect("init must scaffold");
            let written =
                std::fs::read_to_string(dir.path().join(RIGGER_DIR).join("workflow.yml")).unwrap();
            let cfg = config_store::load(dir.path().to_str().unwrap())
                .unwrap_or_else(|e| panic!("{label}: the written tree must load: {e}"));
            assert_eq!(
                (
                    report.gate_set.as_deref(),
                    written.matches(&block).count(),
                    written.matches("\nbuild:").count(),
                    cfg.workflow.build.env,
                ),
                (gate_set, 1, 1, build_declaring(declared, 0).env),
                "{label}: the written workflow declares the set's environment once, under its \
                 comment:\n{written}"
            );
        }
    }

    /// Spec 125's THE SET'S ENVIRONMENT: `scaffold_workflow` writes a set's `env` under `build:`
    /// as a YAML flow map in name order, `{}` for a set with no `env` or an empty one. Each name
    /// is a plain scalar but for the nine spellings YAML reads as null or a boolean, which are
    /// double-quoted. Each value is double-quoted, with `"`, `\`, each character below U+0020 or
    /// in U+007F-U+009F, and U+2028, U+2029, U+FFFE and U+FFFF written `\uXXXX`. The rendering
    /// loads back as exactly the set's variables, a name of 1024 characters included.
    #[test]
    fn scaffold_workflow_renders_a_sets_env_as_a_flow_map_that_loads_back_as_written() {
        // (why, the set.yml `env` value or none, the rendered `env` value, the loaded variables)
        type Row = (String, Option<String>, String, Vec<(String, String)>);
        let var = |name: &str, value: &str| vec![(name.to_string(), value.to_string())];
        let mut rows: Vec<Row> = vec![
            ("a set with no env".into(), None, "{}".into(), Vec::new()),
            (
                "an empty env".into(),
                Some("{}".into()),
                "{}".into(),
                Vec::new(),
            ),
            (
                "two variables declared out of name order".into(),
                Some("{Z: z, A: a}".into()),
                "{A: \"a\", Z: \"z\"}".into(),
                vec![("A".into(), "a".into()), ("Z".into(), "z".into())],
            ),
            (
                "an empty value".into(),
                Some("{E: \"\"}".into()),
                "{E: \"\"}".into(),
                var("E", ""),
            ),
            (
                "a value holding YAML's separators, a comment mark and literal braces".into(),
                Some("{V: \"x, y: z # {{w}}\"}".into()),
                "{V: \"x, y: z # {{w}}\"}".into(),
                var("V", "x, y: z # {{w}}"),
            ),
        ];
        let longest = "A".repeat(LONGEST_PLAIN_KEY);
        rows.push((
            "a name of 1024 characters, the longest key YAML reads plain".into(),
            Some(format!("{{{longest}: x}}")),
            env_written_named(LONGEST_PLAIN_KEY),
            var(&longest, "x"),
        ));
        for (name, quoted) in [
            ("null", true),
            ("Null", true),
            ("NULL", true),
            ("true", true),
            ("True", true),
            ("TRUE", true),
            ("false", true),
            ("False", true),
            ("FALSE", true),
            ("nUll", false),
            ("tRUE", false),
            ("nullable", false),
            ("yes", false),
            ("off", false),
        ] {
            let written = if quoted {
                format!("{name:?}")
            } else {
                name.to_string()
            };
            rows.push((
                format!("the name {name}"),
                Some(format!("{{{name:?}: x}}")),
                format!("{{{written}: \"x\"}}"),
                var(name, "x"),
            ));
        }
        for (c, escaped) in [
            ('\u{0}', true),
            ('\u{9}', true),
            ('\u{a}', true),
            ('\u{1f}', true),
            (' ', false),
            ('!', false),
            ('"', true),
            ('#', false),
            ('[', false),
            ('\\', true),
            (']', false),
            ('~', false),
            ('\u{7f}', true),
            ('\u{9f}', true),
            ('\u{a0}', false),
            ('\u{2027}', false),
            ('\u{2028}', true),
            ('\u{2029}', true),
            ('\u{202a}', false),
            ('\u{fffd}', false),
            ('\u{fffe}', true),
            ('\u{ffff}', true),
            ('\u{10000}', false),
        ] {
            let code = c as u32;
            let in_set = if code > 0xffff {
                format!("\\U{code:08X}")
            } else {
                format!("\\u{code:04X}")
            };
            let rendered = if escaped {
                format!("\\u{code:04X}")
            } else {
                c.to_string()
            };
            rows.push((
                format!("U+{code:04X} between two spaces"),
                Some(format!("{{V: \" {in_set} \"}}")),
                format!("{{V: \" {rendered} \"}}"),
                var("V", &format!(" {c} ")),
            ));
        }
        for (why, env, rendered, loaded) in rows {
            let set = format!(
                "{}{}",
                with_implementer!("detect: []\ngates: \"\"\nimplement: []\ncheckin: []\n"),
                env.map(|env| format!("env: {env}\n")).unwrap_or_default()
            );
            let spec =
                parse_template_set(&synthetic(&set)).unwrap_or_else(|e| panic!("{why}: {e}"));
            let workflow = scaffold_workflow(Some(&spec));
            assert_eq!(
                (
                    workflow
                        .matches(&format!("\nbuild:\n  env: {rendered}\n"))
                        .count(),
                    load_scaffold(Some(&spec), &workflow).workflow.build.env,
                ),
                (
                    1,
                    loaded
                        .into_iter()
                        .collect::<std::collections::BTreeMap<_, _>>()
                ),
                "{why}:\n{workflow}"
            );
        }
    }

    /// `rigger setup`/`init` NEVER clobbers an existing `workflow.yml` (spec 65 Design:
    /// "never clobbers an existing one") - including a committed `build:` section that
    /// differs from the fresh-project default. A project's own `build.env` declaration must
    /// stay exactly as written across a rerun, never replaced by the scaffold's.
    #[test]
    fn init_project_never_clobbers_an_existing_build_section() {
        let dir = tempfile::tempdir().unwrap();
        let rigger_dir = dir.path().join(RIGGER_DIR);
        std::fs::create_dir_all(&rigger_dir).unwrap();
        let workflow_path = rigger_dir.join("workflow.yml");
        std::fs::write(&workflow_path, "build:\n  env: {L: lit}\n").unwrap();

        init_project(dir.path(), &repo_sets())
            .expect("a rerun over an existing project must succeed");

        let after = std::fs::read_to_string(&workflow_path).unwrap();
        assert_eq!(
            after, "build:\n  env: {L: lit}\n",
            "an existing workflow.yml's build: section must be left byte-for-byte untouched"
        );
    }

    // =======================================================================================
    // Spec 92, criterion 4 (IN EVERY SESSION'S HAND): `rigger setup` registers the operator's
    // own MCP lookup surface and the graph-first PreToolUse hook, and `rigger grep-guard`
    // bounces a bare source grep.
    // =======================================================================================

    /// No agent text rigger ships, the reviewing personas committed and seeded among them, asks
    /// its reviewer to mark a finding `"sign_off": true`: the round's findings block names each
    /// member that recorded no finding, so no member owes a sign-off record. The readers of the
    /// mark stay, so a store whose findings carry it still loads.
    #[test]
    fn no_shipped_persona_asks_for_a_sign_off_mark() {
        let reviewing = ["architecture-reviewer.md", "sdet.md", "adversary.md"];
        let shipped = every_shipped_persona();
        for name in reviewing {
            assert_eq!(
                shipped.iter().filter(|(at, _)| at.ends_with(name)).count(),
                2,
                "{name} is committed and seeded"
            );
        }
        let marking: Vec<&str> = shipped
            .iter()
            .filter(|(_, text)| text.contains(r#""sign_off""#))
            .map(|(at, _)| at.as_str())
            .collect();
        assert_eq!(
            marking,
            Vec::<&str>::new(),
            "no shipped persona asks for a sign-off mark"
        );
    }

    /// `install_operator_mcp` is drift-aware and re-runnable, the same three-state contract
    /// every other `rigger setup` install artifact has: absent -> Installed (fresh write),
    /// drifted (an older build's entry, or a hand edit) -> Refreshed, already matching ->
    /// AlreadyCurrent (a silent no-op, not even an mtime bump).
    #[test]
    fn install_operator_mcp_installs_refreshes_and_is_a_noop() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mcp_path = root.join(".mcp.json");

        assert_eq!(
            install_operator_mcp(root).unwrap(),
            InstallOutcome::Installed,
            "the first install reports a fresh install"
        );
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&mcp_path).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["rigger"]["command"], "rigger");
        assert_eq!(v["mcpServers"]["rigger"]["args"][0], "mcp");

        assert_eq!(
            install_operator_mcp(root).unwrap(),
            InstallOutcome::AlreadyCurrent,
            "a rerun on an up-to-date .mcp.json changes nothing"
        );

        // Simulate drift: an older build (or a hand edit) wrote a different command.
        std::fs::write(
            &mcp_path,
            r#"{"mcpServers":{"rigger":{"command":"/old/stale/path","args":[]}}}"#,
        )
        .unwrap();
        assert_eq!(
            install_operator_mcp(root).unwrap(),
            InstallOutcome::Refreshed,
            "a drifted entry self-heals"
        );
        let v2: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&mcp_path).unwrap()).unwrap();
        assert_eq!(v2["mcpServers"]["rigger"]["command"], "rigger");
    }

    /// The operator's rigger entry loads with every session (`alwaysLoad`), so its tools are in
    /// hand without a search: a fresh install writes it, and an entry missing it is refreshed in
    /// place while every other server and top-level key survives; a rerun then changes nothing.
    #[test]
    fn install_operator_mcp_writes_always_load_and_refreshes_an_entry_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mcp_path = root.join(".mcp.json");
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&mcp_path).unwrap()).unwrap()
        };

        install_operator_mcp(root).unwrap();
        assert_eq!(read()["mcpServers"]["rigger"][hooks::MCP_ALWAYS_LOAD], true);

        std::fs::write(
            &mcp_path,
            r#"{"mcpServers":{"rigger":{"command":"rigger","args":["mcp"]},"other":{"command":"o"}},"top":1}"#,
        )
        .unwrap();
        assert_eq!(
            [
                install_operator_mcp(root).unwrap(),
                install_operator_mcp(root).unwrap()
            ],
            [InstallOutcome::Refreshed, InstallOutcome::AlreadyCurrent]
        );
        assert_eq!(
            read(),
            serde_json::json!({
                "mcpServers": {
                    "rigger": {"command": "rigger", "args": ["mcp"], hooks::MCP_ALWAYS_LOAD: true},
                    "other": {"command": "o"}
                },
                "top": 1
            })
        );
    }

    /// `install_lookup_hook` installs the graph-first lookup hook when the workflow declares
    /// `defaults.grep_guard` and removes only rigger's own entry when it does not, with the same
    /// three-state contract every other `rigger setup` install artifact has: an absent file is
    /// `Installed`, an existing file the edit changes is `Refreshed`, a file the edit leaves as it
    /// is (or no file with the guard undeclared, which creates no `.claude/`) is `AlreadyCurrent`.
    /// An UNRELATED PreToolUse hook and every other event survive either way; an entry under a
    /// drifted matcher, or carried as one shell-form command line, is replaced by the one in exec
    /// form.
    #[test]
    fn install_lookup_hook_installs_or_removes_only_riggers_own_entry_as_declared() {
        use crate::test_support::{exec_block, hook_block as block};
        let guard = exec_block(hooks::GREP_GUARD_MATCHER, &["rigger", "grep-guard"]);
        let line_guard = block(hooks::GREP_GUARD_MATCHER, "rigger grep-guard");
        let foreign = block("Write", "prettier --write");
        let prime = serde_json::json!({"SessionStart": [exec_block("", &["rigger", "prime"])]});
        let rows = [
            (
                "no file, declared",
                None,
                true,
                InstallOutcome::Installed,
                Some(serde_json::json!({"hooks": {"PreToolUse": [guard.clone()]}})),
            ),
            (
                "no file, undeclared",
                None,
                false,
                InstallOutcome::AlreadyCurrent,
                None,
            ),
            (
                "a foreign hook, declared",
                Some(serde_json::json!({"hooks": {"PreToolUse": [foreign.clone()]}})),
                true,
                InstallOutcome::Refreshed,
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
            ),
            (
                "the guard beside a foreign hook, declared",
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
                true,
                InstallOutcome::AlreadyCurrent,
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
            ),
            (
                "the guard under a drifted matcher, declared",
                Some(serde_json::json!({"hooks": {"PreToolUse": [
                    exec_block("Grep", &["rigger", "grep-guard"]),
                    foreign.clone(),
                ]}})),
                true,
                InstallOutcome::Refreshed,
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
            ),
            (
                "the guard as one shell-form line beside a foreign hook, declared",
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [line_guard.clone(), foreign.clone()]}}),
                ),
                true,
                InstallOutcome::Refreshed,
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
            ),
            (
                "the guard as one shell-form line beside a foreign hook, undeclared",
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), line_guard.clone()]}}),
                ),
                false,
                InstallOutcome::Refreshed,
                Some(serde_json::json!({"hooks": {"PreToolUse": [foreign.clone()]}})),
            ),
            (
                "the guard beside a foreign hook, undeclared",
                Some(
                    serde_json::json!({"hooks": {"PreToolUse": [foreign.clone(), guard.clone()]}}),
                ),
                false,
                InstallOutcome::Refreshed,
                Some(serde_json::json!({"hooks": {"PreToolUse": [foreign.clone()]}})),
            ),
            (
                "the guard alone beside the prime hook, undeclared",
                Some(serde_json::json!({"model": "opus", "hooks": {
                    "SessionStart": prime["SessionStart"].clone(),
                    "PreToolUse": [guard.clone()],
                }})),
                false,
                InstallOutcome::Refreshed,
                Some(serde_json::json!({"model": "opus", "hooks": prime.clone()})),
            ),
            (
                "a foreign hook alone, undeclared",
                Some(serde_json::json!({"hooks": {"PreToolUse": [foreign.clone()]}})),
                false,
                InstallOutcome::AlreadyCurrent,
                Some(serde_json::json!({"hooks": {"PreToolUse": [foreign.clone()]}})),
            ),
        ];
        let read = |path: &Path| {
            std::fs::read(path)
                .ok()
                .map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).unwrap())
        };
        let mut seen = Vec::new();
        let mut expected = Vec::new();
        for (name, before, grep_guard, outcome, after) in rows {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let settings_path = root.join(".claude").join("settings.json");
            if let Some(before) = &before {
                // Written as `rigger setup` itself writes the file, pretty and newline-ended, so
                // a row whose edit changes nothing reads back as the very bytes it found.
                let mut bytes = serde_json::to_vec_pretty(before).unwrap();
                bytes.push(b'\n');
                std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
                std::fs::write(&settings_path, bytes).unwrap();
            }
            let reported = install_lookup_hook(root, grep_guard).unwrap();
            let rerun = install_lookup_hook(root, grep_guard).unwrap();
            seen.push((
                name,
                reported,
                read(&settings_path),
                rerun,
                root.join(".claude").exists(),
            ));
            let created = after.is_some();
            expected.push((
                name,
                outcome,
                after,
                InstallOutcome::AlreadyCurrent,
                created,
            ));
        }
        assert_eq!(seen, expected);
    }

    /// The repository root: this binary crate's manifest directory.
    fn repo() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// Every committed persona under `.rigger/agents/`, `(file name, text)`, sorted by name.
    fn committed_personas() -> Vec<(String, String)> {
        let dir = repo().join(".rigger").join("agents");
        let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{} must be readable: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "md"))
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(&p).unwrap())
            })
            .collect();
        out.sort();
        out
    }

    /// The committed persona `file` (`rust-engineer.md`, say) under `.rigger/agents`.
    fn committed_persona(file: &str) -> String {
        committed_personas()
            .into_iter()
            .find(|(name, _)| name == file)
            .map(|(_, text)| text)
            .unwrap_or_else(|| panic!("{file} must be a committed persona"))
    }

    /// The committed personas carrying `heading` are exactly `owners`, each once: the persona
    /// section it opens belongs to them and to no other persona.
    fn assert_section_belongs_to(heading: &str, owners: &[&str]) {
        for (file, text) in committed_personas() {
            assert_eq!(
                text.matches(heading).count(),
                usize::from(owners.contains(&file.as_str())),
                "{file}: {heading:?} belongs to {owners:?} alone"
            );
        }
    }

    /// The tracked files under `paths`, repo-relative, as `git ls-files` lists them.
    fn tracked_files(paths: &[&str]) -> Vec<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo())
            .args(["ls-files", "--"])
            .args(paths)
            .output()
            .expect("git ls-files runs");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Every agent text rigger ships, labelled: the committed personas and scaffold seeds, every
    /// prompt-surface registry group `rigger::prompt_surface::all_groups()` returns (labelled
    /// `REGISTRY <surface>::<name>`, the reviewer discipline and its build-cache sentence on each
    /// review-tier surface among them), the fan-out helpers, the built-in instruction entries, the
    /// seat's built-in text (labelled `SEAT_BUILTIN <name>`) and the model guidance.
    fn every_shipped_agent_text() -> Vec<(String, String)> {
        let mut all = every_shipped_persona();
        all.extend(rigger::prompt_surface::all_groups().into_iter().map(|g| {
            (
                format!("REGISTRY {}::{}", g.surface, g.name),
                g.text.to_string(),
            )
        }));
        all.extend(
            hooks::HELPER_AGENTS
                .iter()
                .map(|(f, t)| (format!("HELPER_AGENTS {f}"), (*t).to_string())),
        );
        all.extend(
            instructions::BUILTIN
                .iter()
                .map(|(name, body)| (format!("BUILTIN {name}"), (*body).to_string())),
        );
        all.extend(
            instructions::SEAT_BUILTIN
                .iter()
                .map(|(name, body)| (format!("SEAT_BUILTIN {name}"), (*body).to_string())),
        );
        let (file, text) = SCAFFOLD_MODEL_GUIDANCE;
        all.push((format!("SCAFFOLD_MODEL_GUIDANCE {file}"), text.to_string()));
        all
    }

    /// The body of the built-in instruction entry `name`, read through
    /// [`every_shipped_agent_text`]'s `BUILTIN <name>` label; fails when no such entry is shipped.
    fn shipped_builtin(name: &str) -> String {
        let label = format!("BUILTIN {name}");
        every_shipped_agent_text()
            .into_iter()
            .find(|(at, _)| *at == label)
            .map(|(_, text)| text)
            .unwrap_or_else(|| panic!("the {name} body is shipped"))
    }

    /// The MARKERS rule itself: a word marker hits as a token, as its plural or as a part of a
    /// `_`-joined token, never inside a longer word, a marker holding `_` only as a whole token,
    /// and a syntax or phrase marker as a substring of the lower-cased text.
    #[test]
    fn a_language_marker_hits_as_a_token_its_plural_or_a_part_and_never_inside_a_word() {
        assert_eq!(
            language_marker_hits(
                "an implementation, a portrait, a matched crater, fnss, a create_dir_all_x, a \
                 for_extension_y and a feature-lane"
            ),
            Vec::<&str>::new(),
            "a marker inside a longer word, a doubled plural, a marker holding `_` inside a longer \
             token and a hyphenated phrase are no hits"
        );
        assert_eq!(
            language_marker_hits("Fn fns, `trait`, crates"),
            ["fn", "crate", "trait"],
            "a word marker hits as a token or its plural, case-folded"
        );
        assert_eq!(
            language_marker_hits("CARGO_TARGET_DIR, file.rs and for_extension(\"rs\")"),
            ["cargo", "rs", "for_extension"],
            "a word marker hits as a part of a `_`-joined token, and a marker holding `_` whole"
        );
        assert_eq!(
            language_marker_hits(
                "#[test] //! Cargo.toml the SDET lens, the Architecture lens, any feature lane"
            ),
            [
                "cargo",
                "#[",
                "//!",
                "cargo.toml",
                "the sdet lens",
                "the architecture lens",
                "feature lane"
            ],
            "a syntax or phrase marker hits as a substring of the lower-cased text"
        );
    }

    /// Spec 120's THE BUILT-IN LAYER NAMES NO LANGUAGE: every `BUILTIN` body, the seat's built-in
    /// text (spec 144), read under its own label `SEAT_BUILTIN seat`, and the reviewer discipline
    /// with its build-cache sentence on both review-tier surfaces, read through the shipped-text
    /// helper, spell no marker of the MARKERS rule.
    #[test]
    fn the_built_in_layer_and_the_reviewer_discipline_name_no_language() {
        let reviewer = [
            "REGISTRY conductor::adjudicator_contract::REVIEWER_DISCIPLINE",
            "REGISTRY conductor::adjudicator_contract::REVIEWER_BUILD_CACHE",
            "REGISTRY conductor::review_protocol::REVIEWER_DISCIPLINE",
            "REGISTRY conductor::review_protocol::REVIEWER_BUILD_CACHE",
        ];
        let texts: Vec<(String, String)> = every_shipped_agent_text()
            .into_iter()
            .filter(|(at, _)| {
                at.starts_with("BUILTIN ")
                    || at.starts_with("SEAT_BUILTIN ")
                    || reviewer.contains(&at.as_str())
            })
            .collect();
        assert_eq!(
            texts.len(),
            instructions::BUILTIN.len() + instructions::SEAT_BUILTIN.len() + reviewer.len(),
            "every built-in body, the seat's built-in text, and the reviewer discipline and its \
             build-cache sentence on each review-tier surface, are read"
        );
        assert_eq!(
            texts
                .iter()
                .map(|(at, _)| at.as_str())
                .filter(|at| at.starts_with("SEAT_BUILTIN "))
                .collect::<Vec<_>>(),
            ["SEAT_BUILTIN seat"],
            "the seat's built-in text is read under its own label"
        );
        assert_eq!(
            texts_hit_by(&texts, language_marker_hits),
            Vec::<(&str, Vec<&str>)>::new(),
            "the built-in layer and the reviewer discipline name no language"
        );
    }

    /// Spec 125's THE TEMPLATE ROOT IS THE CONSUMER'S: what the binary scaffolds with no template
    /// root - the gateless workflow, every `SCAFFOLD_AGENTS` seed, every `HELPER_AGENTS` helper
    /// and the model guidance, all but the workflow read through the shipped-text helper by label -
    /// spells no marker of the MARKERS rule.
    #[test]
    fn the_scaffold_a_project_gets_with_no_template_root_names_no_language() {
        let mut texts: Vec<(String, String)> = vec![(
            "scaffold_workflow(None)".to_string(),
            scaffold_workflow(None),
        )];
        texts.extend(every_shipped_agent_text().into_iter().filter(|(at, _)| {
            at.starts_with("SCAFFOLD_AGENTS ")
                || at.starts_with("HELPER_AGENTS ")
                || at.starts_with("SCAFFOLD_MODEL_GUIDANCE ")
        }));
        assert_eq!(
            texts.len(),
            1 + SCAFFOLD_AGENTS.len() + hooks::HELPER_AGENTS.len() + 1,
            "the gateless workflow, every seed, every helper and the model guidance are read"
        );
        assert_eq!(
            texts_hit_by(&texts, language_marker_hits),
            Vec::<(&str, Vec<&str>)>::new(),
            "the binary's own scaffold names no language"
        );
    }

    /// Spec 121's cadence and method phrase list: each phrase is the tell of a prescription,
    /// matched as a lowercase substring of a text.
    const PRESCRIPTION_PHRASES: &[&str] = &[
        "the moment",
        "never batch",
        "do not batch",
        "keep it flowing",
        "between your actions",
        "between your own actions",
        "do not contradict",
        "supersede explicitly",
        "default to skepticism",
        "reject only",
        "not by grepping",
        "never a new test",
        "audit the whole tree",
        "do not write code",
        "scope creep",
        "for code lookups",
        "read first",
        "honor them",
        "do not repeat",
        "address or refute",
    ];

    /// Every phrase of [`PRESCRIPTION_PHRASES`] the lower-cased `text` holds, in list order.
    fn prescription_phrase_hits(text: &str) -> Vec<&'static str> {
        let text = text.to_lowercase();
        PRESCRIPTION_PHRASES
            .iter()
            .copied()
            .filter(|phrase| text.contains(phrase))
            .collect()
    }

    /// Each labelled text of `texts` that `check` finds a hit in, with its hits, in `texts`
    /// order.
    fn texts_hit_by<T: AsRef<str>>(
        texts: &[(String, T)],
        check: fn(&str) -> Vec<&'static str>,
    ) -> Vec<(&str, Vec<&'static str>)> {
        texts
            .iter()
            .map(|(at, text)| (at.as_str(), check(text.as_ref())))
            .filter(|(_, hits)| !hits.is_empty())
            .collect()
    }

    /// The conductor's `EMIT_PROTOCOL` as it read before spec 121 cut its cadence clause.
    const PRE_MOVE_EMIT_PROTOCOL: &str = "Record each decision you make by calling the rigger_emit \
        tool the moment you make it, with type \"DecisionMade\" and data:\n{\"id\":\"<short-id>\",\
        \"summary\":\"<one line>\",\"governs\":[\"<file>\"],\"supersedes\":\"<prior-id-or-empty>\"}\n\
        This writes it to the shared event log live, so other agents see it immediately.";

    /// Spec 121's NO REGISTERED TEXT PRESCRIBES: no group `rigger::prompt_surface::all_groups()`
    /// returns spells a phrase of the cadence and method list or a marker of the MARKERS rule.
    /// The two checks first run over held texts, so each is shown to flag what it must: the
    /// pre-move `EMIT_PROTOCOL` by its cadence clause alone, a capitalised phrase by the
    /// lowercase match, each phrase once in list order, and a toolchain word by the MARKERS rule,
    /// while a contract sentence passes both.
    #[test]
    fn no_registered_text_spells_a_prescription_phrase_or_a_language_marker() {
        let held: Vec<(String, &str)> = [
            ("the pre-move EMIT_PROTOCOL", PRE_MOVE_EMIT_PROTOCOL),
            (
                "a capitalised phrase",
                "Keep It Flowing, and Do Not Batch it, do not batch.",
            ),
            (
                "a toolchain word",
                "Export CARGO_TARGET_DIR before the build.",
            ),
            (
                "a contract sentence",
                "This writes it to the shared event log live, so other agents see it immediately.",
            ),
        ]
        .into_iter()
        .map(|(at, text)| (at.to_string(), text))
        .collect();
        assert_eq!(
            (
                texts_hit_by(&held, prescription_phrase_hits),
                texts_hit_by(&held, language_marker_hits)
            ),
            (
                vec![
                    ("the pre-move EMIT_PROTOCOL", vec!["the moment"]),
                    (
                        "a capitalised phrase",
                        vec!["do not batch", "keep it flowing"]
                    ),
                ],
                vec![("a toolchain word", vec!["cargo"])]
            ),
            "the phrase check flags the pre-move EMIT_PROTOCOL and the capitalised phrases, the \
             MARKERS rule the toolchain word, and neither the contract sentence"
        );

        let registry: Vec<(String, &str)> = rigger::prompt_surface::all_groups()
            .into_iter()
            .map(|g| (format!("{}::{}", g.surface, g.name), g.text))
            .collect();
        assert_eq!(
            texts_hit_by(&registry, prescription_phrase_hits),
            Vec::<(&str, Vec<&str>)>::new(),
            "no registry group spells a phrase of the cadence and method list"
        );
        assert_eq!(
            texts_hit_by(&registry, language_marker_hits),
            Vec::<(&str, Vec<&str>)>::new(),
            "no registry group names a language under the MARKERS rule"
        );
    }

    /// Spec 120's THE REVIEWER PROMPT CARRIES ONLY THE CONTRACT, with the review rule: the
    /// working-discipline body, read through the shipped-text helper, holds the sentence sending a
    /// reviewer to the REVIEW PACKET, the three review sentences the reviewer discipline no longer
    /// carries, the rule that drops a pedantic point and the six sentences of the review rule, the
    /// two the run notes no longer carry among them, in order, as the whole of its `## When you review` section, which sits after
    /// the hand-over section and before the fan-out one, and the fan-out section's `verify`
    /// bullet no longer restates the battery rule.
    #[test]
    fn the_working_discipline_body_holds_the_review_method_under_when_you_review() {
        let body = shipped_builtin("working-discipline");
        let words = rigger::wave::normalize_ws(&body);
        let section = format!(
            "{WHEN_YOU_REVIEW_HEADING} {} {FAN_OUT_HEADING}",
            WHEN_YOU_REVIEW.join(" ")
        );
        let review = words.find(&section).expect(
            "`## When you review` holds the review method and the review rule, in order, and \
             nothing else, right before the fan-out section",
        );
        assert_eq!(
            (
                words.matches(&section).count(),
                words.find(HAND_OVER_HEADING).is_some_and(|at| at < review)
            ),
            (1, true),
            "the review section appears once, after the hand-over section"
        );
        assert_eq!(
            markdown_section(&body, FAN_OUT_HEADING)
                .matches("battery")
                .count(),
            0,
            "the fan-out section leaves the battery rule to `## When you review`"
        );
    }

    /// Spec 121's THE LOOKUP POINTER NAMES ONLY THE TOOLS and THE TASK PROMPTS CARRY NO CADENCE
    /// OR METHOD, and spec 200's whole-spec section: the working-discipline body, read through the
    /// shipped-text helper, holds each of these verbatim and each sentence once, in its slot - the
    /// two lookup-method sentences the grounding pointer dropped as the last two sentences of the
    /// fan-out section's `lookup` bullet, right after its `GAP:` sentence and before the `verify`
    /// bullet; the grounding method the grounding headers dropped as the one-pass section's second
    /// paragraph, right after the corners sentence and before the success one; and the whole-spec
    /// section as a section of its own, after the one-pass section and before the turn's-end one.
    #[test]
    fn the_working_discipline_holds_each_moved_method_in_its_slot() {
        let body = shipped_builtin("working-discipline");
        let words = rigger::wave::normalize_ws(&body);
        let section_of = |heading| rigger::wave::normalize_ws(markdown_section(&body, heading));
        for (within, method, before, after) in [
            (
                section_of(FAN_OUT_HEADING),
                LOOKUP_METHOD.as_slice(),
                "DecisionMade so it surfaces for a spec.",
                "- `verify` (Sonnet, with a shell)",
            ),
            (
                section_of(ONE_PASS_HEADING),
                [GROUNDING_METHOD].as_slice(),
                "cold start, existing data) unwalked.",
                "Success is excellence, never subversion.",
            ),
            (
                words.clone(),
                WHOLE_SPEC.as_slice(),
                "the adjudicator treat it as one.",
                TURN_END_HEADING,
            ),
        ] {
            let slot = format!("{before} {} {after}", method.join(" "));
            for (text, held) in method
                .iter()
                .map(|sentence| (*sentence, &words))
                .chain([(slot.as_str(), &within)])
            {
                assert_eq!(
                    held.matches(text).count(),
                    1,
                    "the working-discipline body holds {text:?} once; the text its slot is read \
                     in reads:\n{within}"
                );
            }
        }
    }

    /// Spec 121's THE REQUIRED PATTERN NAMES ONLY ITS RECORD: the method a REQUIRED pattern
    /// item's `PATTERN:` lines no longer state is the working-discipline body's bounded-audit
    /// bullet, read through the shipped-text helper, which stands verbatim as exactly one bullet
    /// of the hand-over section: its bold title, then its rule and its Check sentence, and
    /// nothing else.
    #[test]
    fn the_hand_over_section_holds_the_bounded_audit_bullet_verbatim() {
        let body = shipped_builtin("working-discipline");
        let section = markdown_section(&body, HAND_OVER_HEADING);
        let bullet = format!(
            "- **{}** {} {}",
            BOUNDED_AUDIT[0], BOUNDED_AUDIT[1], BOUNDED_AUDIT[2]
        );
        let bullets: Vec<String> = section
            .split("\n- ")
            .skip(1)
            .map(|at| rigger::wave::normalize_ws(&format!("- {at}")))
            .collect();
        assert_eq!(
            bullets.iter().filter(|held| **held == bullet).count(),
            1,
            "the hand-over section holds the bounded-audit bullet verbatim once; its bullets \
             are:\n{bullets:#?}"
        );
    }

    /// The critique method is the persona's: each critiquing persona, committed and scaffold
    /// template alike, holds its sentences once, all under `## When you critique a spec or a
    /// plan`, and holds none of the other role's: the stance, the hunts and the ban stay the
    /// adversary's, the judging rule the adjudicator's.
    #[test]
    fn each_critiquing_persona_holds_its_method_under_when_you_critique() {
        for (persona, holds, leaves) in critique_method_by_persona() {
            let shipped: Vec<(String, String)> = every_shipped_persona()
                .into_iter()
                .filter(|(at, _)| at.rsplit(['/', ' ']).next() == Some(persona))
                .collect();
            assert_eq!(
                shipped
                    .iter()
                    .map(|(at, _)| at.as_str())
                    .collect::<Vec<_>>(),
                [
                    format!(".rigger/agents/{persona}"),
                    format!("SCAFFOLD_AGENTS {persona}")
                ],
                "the committed persona and its scaffold template"
            );
            for (at, text) in shipped {
                assert_holds_its_critique_method(&at, &text, &holds, leaves);
            }
        }
    }

    /// Where the method lands in this repository's personas: in the adversary's section after its
    /// COVERAGE hunt and before its Exhaustion item, both of which stay, and in the adjudicator's
    /// new section after its verdict-channel paragraph.
    #[test]
    fn the_committed_critique_method_keeps_the_persona_passages_around_it() {
        let adversary = [CRITIQUE_METHOD.as_slice(), &ADVERSARY_CRITIQUE_METHOD].concat();
        let adjudicator = [CRITIQUE_METHOD.as_slice(), &ADJUDICATOR_JUDGING_RULE].concat();
        for (file, method, after, before) in [
            (
                "adversary.md",
                adversary,
                "- COVERAGE, your first hunt:",
                Some("- Exhaustion: after the hunts,"),
            ),
            (
                "adjudicator.md",
                adjudicator,
                "So: END YOUR RESULT OUTPUT with a single JSON line",
                None,
            ),
        ] {
            let text = rigger::wave::normalize_ws(&committed_persona(file));
            let at = |needle: &str| {
                text.find(needle)
                    .unwrap_or_else(|| panic!("{file} carries {needle:?}"))
            };
            let end = before.map_or(text.len(), at);
            for sentence in method {
                let from = at(sentence);
                assert_eq!(
                    (at(after) < from, from < end),
                    (true, true),
                    "{file} holds {sentence:?} after {after:?} and before {before:?}"
                );
            }
        }
    }

    /// Every agent text rigger ships: the committed personas, the scaffold seeds and each gate
    /// template set's implementer, each labelled with where it lives. The personas of
    /// `examples/demo` stay out: the demo is a consumer project owning its agents, and a persona
    /// with no critique section still critiques under the binary's output contract.
    fn every_shipped_persona() -> Vec<(String, String)> {
        let mut all: Vec<(String, String)> = committed_personas()
            .into_iter()
            .map(|(f, t)| (format!(".rigger/agents/{f}"), t))
            .collect();
        all.extend(
            SCAFFOLD_AGENTS
                .iter()
                .map(|(f, t)| (format!("SCAFFOLD_AGENTS {f}"), (*t).to_string())),
        );
        all.extend(set_implementers());
        all
    }

    /// The `implementer` persona of each gate template set this repository's template root
    /// holds, labelled with the `set.yml` it ships in.
    fn set_implementers() -> Vec<(String, String)> {
        repo_sets()
            .iter()
            .map(|set| {
                let spec = parse_template_set(set).unwrap_or_else(|e| panic!("{e}"));
                (
                    format!("scaffold/{}/set.yml implementer", set.key),
                    spec.implementer,
                )
            })
            .collect()
    }

    /// Byran's seam rulings: every persona, reviewers included, runs on opus with no ladder,
    /// and may fan its mechanical work out (the `Agent` tool, `recurse: true`), in the
    /// committed fleet and in every scaffold seed alike.
    #[test]
    fn every_persona_and_scaffold_seed_runs_on_opus_and_may_fan_out() {
        assert_eq!(
            committed_personas().len(),
            10,
            "the committed fleet is ten personas"
        );
        for (at, text) in every_shipped_persona() {
            let def = config::parse_agent(text.as_bytes())
                .unwrap_or_else(|e| panic!("{at} must parse: {e}"));
            assert_eq!(def.model, "opus", "{at} runs on opus");
            assert!(def.model_ladder.is_empty(), "{at} carries no model ladder");
            assert!(
                def.tools.iter().any(|t| t == "Agent"),
                "{at} grants the Agent tool; got {:?}",
                def.tools
            );
            assert!(def.recurse, "{at} is `recurse: true`");
            assert!(
                !text.contains("cannot fan out"),
                "{at} still says it cannot fan out"
            );
        }
    }

    /// DRY: a harness-wide rule lives in the built-in instruction layer, which reaches every
    /// spawn unless a same-named operator file replaces or switches its entry off; no persona
    /// file or scaffold seed carries a copy of any of its lines.
    #[test]
    fn personas_and_seeds_carry_no_copy_of_a_built_in_instruction() {
        for (at, text) in every_shipped_persona() {
            for (name, body) in instructions::BUILTIN {
                for line in body.lines().map(str::trim).filter(|l| l.len() > 40) {
                    assert!(
                        !text.contains(line),
                        "{at} copies a line of the built-in {name:?} (the built-in layer already \
                         carries it): {line:?}"
                    );
                }
            }
        }
    }

    /// A persona is prompt text that reaches every spawn of its role verbatim, so no committed
    /// persona or scaffold seed carries a stray tool-call markup token left by the editor that
    /// wrote it.
    #[test]
    fn no_persona_carries_stray_tool_markup() {
        for (at, text) in every_shipped_persona() {
            for token in ["</content>", "</invoke>", "<parameter", "<invoke"] {
                assert!(
                    !text.contains(token),
                    "{at} carries the stray tool markup {token:?}"
                );
            }
        }
    }

    /// The committed planner and its scaffold seed, each labelled with where it lives and its
    /// whitespace normalized.
    fn shipped_planners() -> Vec<(String, String)> {
        let planners: Vec<(String, String)> = every_shipped_persona()
            .into_iter()
            .filter(|(at, _)| at.ends_with("planner.md"))
            .map(|(at, text)| (at, rigger::wave::normalize_ws(&text)))
            .collect();
        assert_eq!(
            planners
                .iter()
                .map(|(at, _)| at.as_str())
                .collect::<Vec<_>>(),
            [".rigger/agents/planner.md", "SCAFFOLD_AGENTS planner.md"],
            "the committed planner and its scaffold seed"
        );
        planners
    }

    /// Units run in parallel unless one depends on another: the committed planner and its scaffold
    /// seed add a `needs` edge only for a real dependency - an item both units edit, or an API one
    /// unit adds that the other calls, named in the edge's reason - carry no edge between units
    /// that edit different items of one file, list each unit's items in a chain decision, and
    /// never chain units by default.
    #[test]
    fn the_planner_adds_a_needs_edge_only_for_a_real_dependency() {
        const RULE: &str =
            "Add a `needs` edge only for a real dependency: an item both units edit \
                            (a function, a type, a doc section, or a pinned row both re-pin), or \
                            an API one unit adds that the other calls, and the edge's reason \
                            names that item or API. Two units that edit different items of one \
                            file carry no edge: their hunks merge at integration, and a conflict \
                            re-parks the later unit through the merge-in to re-pin on the merged \
                            tree. A chain decision lists each unit's items, so each edge can be \
                            checked against them. Units with no such dependency carry no edge \
                            between them and run in parallel; never chain units in order by \
                            default.";
        for (at, text) in shipped_planners() {
            assert!(text.contains(RULE), "{at} must say {RULE:?}");
        }
    }

    /// The planning policy the plan protocol no longer carries lives in the planner's persona:
    /// the committed planner and its scaffold seed each state every policy sentence exactly once,
    /// each sentence checked on its own, never the block's order or contiguity.
    #[test]
    fn the_planner_persona_and_its_seed_state_the_planning_policy() {
        for (at, text) in shipped_planners() {
            assert_eq!(
                crate::test_support::policy_counts(&text),
                [1; 6],
                "{at} states each planning policy sentence once"
            );
        }
    }

    /// The roles that write or judge tests carry the exact-assertion test block exactly once;
    /// no other role does. The block holds the four assertion standards and names no mutation
    /// tool, rigger's core being agnostic to the gate a project may wire for one.
    #[test]
    fn the_test_roles_carry_the_exact_assertion_block_exactly_once() {
        const HEADING: &str = "## Every test asserts exactly";
        const OWNERS: [&str; 3] = ["rust-engineer.md", "sdet-author.md", "sdet.md"];
        assert_section_belongs_to(HEADING, &OWNERS);
        for file in OWNERS {
            let text = committed_persona(file);
            let block = rigger::wave::normalize_ws(markdown_section(&text, HEADING));
            for wanted in [
                "- Assert exact values, never existence:",
                "- Pin every boundary from both sides:",
                "- Exercise both arms of every condition and every early return,",
                "- For a bounded buffer, a retry count or a timeout, test the exact bound:",
            ] {
                assert!(
                    block.contains(wanted),
                    "{file}: the test block says {wanted:?}"
                );
            }
            assert!(
                !block.to_lowercase().contains("mutant"),
                "{file}: the test block names no mutant and no tool that makes one"
            );
        }
    }

    /// The two author roles carry this project's anchors for the built-in hand-over rules as one
    /// block, byte-identical in both and in no other persona: the implement gate set by name, as
    /// the workflow lists it, the statement that the workflow's gates run the full battery and are the authority (a gate
    /// failure is the next round's finding), the only commands the author runs before it reports
    /// (the fmt gate's own command, default-lane clippy and the tests it added or changed), the root test filter by module on `all` or by executable name, the
    /// declaration of a new test file and how a suite reaches the shared helpers, the test homes
    /// with the lookup's tests filter that finds the test code in them, the counted check - the
    /// roots a retired spelling is counted over
    /// with the command that counts it - and the foreground wait for the long runs (the
    /// touched tests and a lane script), polled to its exit line when the host
    /// backgrounds one, and this project's anchor for the gate verb, whose verdict the driver
    /// reuses. The block owes no record: no sentence walk and its generators, no one-home line,
    /// no rule-spelling search, no hand-applied mutation and no per-statement test-shape record.
    #[test]
    fn the_author_roles_carry_one_hand_over_block_naming_the_checks_and_the_test_homes() {
        const HEADING: &str = "## Hand-over checks in this project";
        const OWNERS: [&str; 2] = ["rust-engineer.md", "sdet-author.md"];
        assert_section_belongs_to(HEADING, &OWNERS);
        let blocks =
            OWNERS.map(|file| markdown_section(&committed_persona(file), HEADING).to_string());
        assert_eq!(
            blocks[0], blocks[1],
            "the block is byte-identical in both author roles"
        );
        let block = rigger::wave::normalize_ws(&blocks[0]);
        let cfg = config_store::load(repo().to_str().unwrap()).expect("the workflow loads");
        let (last, rest) = cfg.workflow.stages["implement"]
            .gates
            .split_last()
            .expect("the implement stage names its gates");
        let implement_gates = format!("{} and {last}", rest.join(", "));
        let fmt_gate = format!("`{}`", cfg.workflow.gates["fmt"].run);
        for wanted in [
            implement_gates.as_str(),
            fmt_gate.as_str(),
            "The workflow's gates run that full battery on your committed result and are the \
             authority: you do not run the whole suite, the core lane, the boundary suite, the \
             content gates or red-before-green by hand, and a gate failure comes back as the \
             next round's finding.",
            "these and nothing else",
            "`cargo clippy --workspace --all-targets -- -D warnings`",
            "the tests you added or changed, on the default lane: `cargo test --test all \
             <module>::` for a module of the consolidated `all` executable, `cargo test --test \
             <file>` for a suite `Cargo.toml` lists as its own `[[test]]` executable",
            "A new test file is declared in `tests/all.rs` (or, when it must own its process, as a \
             `[[test]]` entry), and a test enforces it",
            "A suite that is a module of `all` reaches the shared helpers with \
             `use crate::common;`, a suite with its own `[[test]]` entry declares `mod common;`",
            "`tests/common/fixtures/<area>.rs`",
            "`tests/common/cli.rs` (root tests only)",
            "The graph holds the test code of all three, and a lookup hides it unless asked: \
             set the lookup's tests filter to include (or only, for test code alone)",
            "`src/`, `crates/`, `tests/`, `docs/`, `skills/`, `scaffold/` and `.rigger/`",
            "the `tests/*.rs` doc comments, `//!` module docs, comments and assertion messages \
             included",
            "`git ls-files src crates tests docs skills scaffold .rigger | xargs awk",
            "It prints nothing, or your hand-over names each line it prints with its reason.",
            "`sh .rigger/gates/lanes.sh core`",
            "takes minutes here: run it in the foreground with the Bash timeout raised to fit",
            "poll its output in an `until`-loop until its exit line is there, before you report",
            "When you want a gate's verdict before you report, run `rigger gate <id>` with one of the \
             gate ids above",
            "the driver reuses that verdict for the same commit and does not run the gate again",
        ] {
            assert!(
                block.contains(wanted),
                "the hand-over block must say {wanted:?}"
            );
        }
        assert!(
            !block.contains("cargo fmt"),
            "the author checks formatting with the fmt gate's own command, which formats every \
             tracked file by its crate's edition, never with a cargo fmt run that skips modules"
        );
        for gate_run in [
            "cargo test --test boundary_audit",
            "content.sh style",
            "content.sh no-os-kill",
            "content.sh no-new-event-type",
            "red-before-green.sh",
            "cargo test --tests",
            "--no-default-features",
        ] {
            assert!(
                !block.contains(gate_run),
                "the gates run {gate_run:?}; the hand-over block does not ask the author to"
            );
        }
        assert!(
            !block.contains("t='<phrase>'"),
            "the rule search runs a term pair, never one phrase as its one argument"
        );
        assert!(
            !block.contains("`rigger graph --around <item>`"),
            "the caller lookup names its depth; a bare `--around` answers the file neighbourhood"
        );
        assert!(
            !block.contains("mutant-probes"),
            "the hand-over block owes no record of hand-applied mutations"
        );
        assert!(
            !block.contains("test-shape-audit"),
            "the hand-over block owes no per-statement test-shape record"
        );
        for retired in [
            "ADDED PREDICATES",
            "every hit it printed",
            "sentence walk",
            "<unit>-sentence-walk",
            "one-home line",
            "DecisionMade",
            "witness",
            "CHECKED",
            "changed condition",
            "Each rule the change rewrites",
        ] {
            assert!(
                !block.contains(retired),
                "the hand-over block owes no record: {retired:?}"
            );
        }
    }

    /// The author roles owe no sentence-walk record, so no persona and no scaffold seed spells a
    /// command only that record ran: the rule-spelling search over a pair of terms, or the
    /// by-shape generator of the predicates a range adds. The counted check stays, pinned by its
    /// own test.
    #[test]
    fn no_persona_or_seed_spells_a_retired_walk_command() {
        let seeds = SCAFFOLD_AGENTS
            .iter()
            .map(|(file, text)| (format!("seed {file}"), text.to_string()));
        let texts: Vec<(String, String)> = committed_personas()
            .into_iter()
            .chain(seeds)
            .chain(set_implementers())
            .collect();
        for (command, marker) in [
            ("the rule-spelling search", "b='<noun phrase>' xargs awk"),
            ("the rule-spelling search", "tolower(ENVIRON[\"a\"])"),
            ("the by-shape generator", "git diff -U0"),
            ("the by-shape generator", "index(s, \"is_none_or(\")"),
        ] {
            for (file, text) in &texts {
                assert!(
                    !text.contains(marker),
                    "{file} spells {command}, a command of the retired walk: {marker:?}"
                );
            }
        }
    }

    /// The `sdet` lens reads the unit's tests against the Done-when criteria it owns: a behaviour
    /// a criterion names that no test drives, or drives without an assertion a wrong change
    /// would break, is the missing test the built-in review rule blocks on, named with its
    /// criterion. Test shape - copies of a test function where one table would do, a test-side
    /// shape the unit added twice - and a sentence false at head are notes, each cited with its
    /// `file:line`, while duplication the unit did not write is never a finding. The lens reads
    /// the hunks and docs itself and requires and keeps no record of searches, walks or
    /// witnesses, so none of the retired walk enforcement is spelled in the persona.
    #[test]
    fn the_sdet_lens_blocks_on_a_missing_criterion_test_and_notes_shape_and_sentences() {
        const HEADING: &str = "## Review the tests against the criteria";
        assert_section_belongs_to(HEADING, &["sdet.md"]);
        let flat = rigger::wave::normalize_ws(&committed_persona("sdet.md"));
        for wanted in [
            "Read the unit's test hunks beside the Done-when criteria the unit owns: from the \
             REVIEW PACKET when your prompt carries one, reading each file it lists under ELIDED \
             before you judge that file, and from the change under review itself otherwise.",
            "A behaviour a criterion names that no test of the unit drives, or that a test drives \
             without an assertion a wrong change would break, is the missing test the review \
             rule blocks on: name the criterion, the behaviour and the test that would prove it.",
            "Test shape is a note: cases of one behaviour that differ only in their values, \
             written as copies of a test function instead of rows of one table, and a table, \
             fixture, helper or oracle the unit added that duplicates one already in the shared \
             home or in another test home, citing both sites' `file:line`.",
            "Duplication the unit did not write is never a finding, a statement the unit \
             touched only in a lift's call-site rewrite included.",
            "A sentence about the changed behaviour that is false at head is a note, citing the \
             sentence's `file:line` and the `file:line` of the code at head that contradicts it.",
            "You read the hunks and the docs they touch yourself: no author record of a search, a \
             walk or a witness is owed or read, and your review keeps none of its own beyond its \
             findings.",
        ] {
            assert!(flat.contains(wanted), "sdet.md must say {wanted:?}");
        }
        for retired in [
            "## Re-run the author's searches and re-derive its walk",
            "## Review the test shape",
            "<unit>-sentence-walk",
            "BLOCKING",
            "Reject on sight",
            "review-complete record",
            "re-derive",
            "rule-spelling",
            "changed-condition",
            "one-home line",
            "xargs awk",
            "mutant-probes",
            "test-shape-audit",
            "ENVIRON[\"b\"]",
            "git merge-base rigger-run HEAD",
            "(red before green)",
        ] {
            assert!(
                !flat.contains(retired),
                "sdet.md requires no record and blocks on no note: {retired:?}"
            );
        }
    }

    /// The architecture lens raises each structural defect as a finding the adjudicator weighs by
    /// the built-in review rule - wrong code when it breaks something, a note when it bends a
    /// principle and nothing breaks - and a second spelling of a fact the production delta states
    /// as a note citing both spellings, read from the hunks itself: it requires and reads no
    /// author record, spells no generator and blocks on no one-home line.
    #[test]
    fn the_architecture_lens_raises_a_second_spelling_as_a_note_and_reads_no_record() {
        let flat = rigger::wave::normalize_ws(&committed_persona("architecture-reviewer.md"));
        for wanted in [
            "Raise as a finding: an adapter imported by the domain, a use case reaching for a \
             concrete type, a new parallel abstraction where one already exists, a dependency \
             that isn't injected, a trait interface that leaks its implementation.",
            "Cite file:line, and say whether it breaks something - wrong code, which blocks - or \
             bends a principle and breaks nothing, a note.",
            "A fact the unit's production delta spells a second time - a constant, list, closure \
             or predicate the tree already states - is a DRY finding raised as a note, citing \
             both spellings' `file:line`: you read the unit's production hunks for it yourself, \
             from the REVIEW PACKET when your prompt carries one, and no author record of it is \
             owed or read.",
        ] {
            assert!(
                flat.contains(wanted),
                "architecture-reviewer.md must say {wanted:?}"
            );
        }
        for retired in [
            "<unit>-sentence-walk",
            "one-home line",
            "BLOCKING",
            "Reject:",
            "git diff -U0",
            "member search",
            "ADDED PREDICATES",
        ] {
            assert!(
                !flat.contains(retired),
                "architecture-reviewer.md requires no record and blocks on no one-home line: \
                 {retired:?}"
            );
        }
    }

    /// The adjudicator's Constraints Recheck walks each of the spec's constraints over the change
    /// under review - the REVIEW PACKET when its prompt carries one - and leaves to their gates the
    /// mechanical checks the recheck once ran by hand: no em dash is the `style` gate's and no new
    /// event type the `no-new-event-type` gate's, so the recheck runs no standing item of its own.
    /// An event type that gate cannot see, a literal or a const of another name, is wrong code the
    /// adjudicator rejects on its own line.
    #[test]
    fn the_adjudicator_rechecks_the_spec_constraints_over_the_packet_and_leaves_the_rest_to_gates()
    {
        let flat = rigger::wave::normalize_ws(&committed_persona("adjudicator.md"));
        for wanted in [
            "do not re-run what the gates already prove (fmt, clippy, build, test, style, \
             no-new-event-type).",
            "For each listed constraint, walk the change under review - the REVIEW PACKET and \
             each file it lists under ELIDED, when your prompt carries one - and record an \
             explicit pass or fail",
            "An event type the `no-new-event-type` gate cannot see - a string literal passed \
             where an event type goes, or one held in a const not named `TYPE_<NAME>` - is wrong \
             code whatever the spec says: a REJECT citing its file:line.",
        ] {
            assert!(flat.contains(wanted), "adjudicator.md must say {wanted:?}");
        }
        for retired in [
            "standing items",
            "walk the unit's actual diff",
            "no em dashes (U+2014) anywhere the diff adds text",
            "no new event types - metadata is stamped",
        ] {
            assert!(
                !flat.contains(retired),
                "adjudicator.md still says {retired:?}"
            );
        }
    }

    /// The adjudicator's tools carry no MCP tool, so its persona sends its reasoning record
    /// through the CLI it runs with Bash, never through a `rigger_emit` tool the role lacks.
    #[test]
    fn the_adjudicator_records_its_reasoning_through_the_cli_its_tools_carry() {
        let text = committed_persona("adjudicator.md");
        let wanted = "You MAY also record your reasoning so the next iteration inherits it, \
                      through the CLI your tools carry - your role carries no `rigger_emit` \
                      tool: run `rigger emit DecisionMade '<one JSON object with id, governs \
                      and summary>'` through Bash from the worktree root, and record your \
                      progress with `rigger progress <id> '<activity>'`, `<id>` being your own \
                      spawn id as your prompt names it; the finding ids you cite in `upheld` \
                      and `discarded` are the ids of the events the lenses and the adversary \
                      emitted, and this record is supplementary context, NEVER a substitute \
                      for the verdict line on your result output.";
        assert!(text.contains(wanted), "adjudicator.md must say {wanted:?}");
        for banned in [
            "record your reasoning with `rigger_emit`",
            "the exact `rigger_emit` ids",
        ] {
            assert!(
                !text.contains(banned),
                "adjudicator.md still says {banned:?}"
            );
        }
    }

    /// The implementer runs the hand-over checks, never the whole suite: no sentence of its
    /// persona sends it to run `cargo test` over the workspace before it reports.
    #[test]
    fn rust_engineer_runs_the_hand_over_checks_and_leaves_the_whole_suite_to_the_gates() {
        let text = committed_persona("rust-engineer.md");
        let flat = rigger::wave::normalize_ws(&text);
        assert!(
            !flat.contains("and `cargo test` must ALL pass"),
            "rust-engineer.md still sends the implementer to run the whole suite"
        );
        assert!(
            flat.contains("Run the hand-over checks below yourself"),
            "rust-engineer.md must send the implementer to its hand-over checks"
        );
    }

    /// Spec 125's THE IMPLEMENTER LEAVES THE GATES TO THE GATES: whitespace-normalized, each text
    /// that tells an author how to hand over - the language-neutral `implementer.md` seed, this
    /// repository's `rust-engineer.md` and the built-in working discipline's table-driven-tests
    /// check - holds its sentence leaving the full battery to the workflow's gates once, and never
    /// the sentence that sent the author to run a gate itself.
    #[test]
    fn the_implementer_leaves_the_gates_to_the_gates() {
        let seed = SCAFFOLD_AGENTS
            .iter()
            .find(|(file, _)| *file == "implementer.md")
            .map(|(_, text)| (*text).to_string())
            .expect("SCAFFOLD_AGENTS seeds implementer.md");
        for (at, text, holds, lacks) in [
            (
                "SCAFFOLD_AGENTS implementer.md",
                seed,
                "confirm GREEN, run the checks your change needs, commit. The workflow's gates \
                 run the full battery on the commit.",
                "run the named gates",
            ),
            (
                ".rigger/agents/rust-engineer.md",
                committed_persona("rust-engineer.md"),
                "Commit when the checks your change needs pass; the gates run on your commit.",
                "Commit when the gates pass.",
            ),
            (
                "BUILTIN working-discipline",
                shipped_builtin("working-discipline"),
                crate::test_support::TABLE_CHECK,
                crate::test_support::DUPLICATION_GATE_CHECK,
            ),
        ] {
            let words = rigger::wave::normalize_ws(&text);
            assert_eq!(
                (words.matches(holds).count(), words.matches(lacks).count()),
                (1, 0),
                "{at} holds {holds:?} once and never {lacks:?}; it reads:\n{words}"
            );
        }
    }

    /// The implementer lifecycle the language-neutral `implementer.md` seed states, from its
    /// failing test to the gates on its commit, is every gate template set's implementer's too,
    /// whitespace-normalized: each holds the seed's lifecycle up to its checks once, and its
    /// commit and gates sentence once, so a set may name its checks between the two and an edit
    /// to the lifecycle in one home cannot leave the other behind.
    #[test]
    fn every_set_implementer_states_the_seeds_lifecycle() {
        let seed = SCAFFOLD_AGENTS
            .iter()
            .find(|(file, _)| *file == "implementer.md")
            .map(|(_, text)| rigger::wave::normalize_ws(text))
            .expect("SCAFFOLD_AGENTS seeds implementer.md");
        let lifecycle = &seed[seed
            .find("Write the failing test first")
            .expect("the seed states its lifecycle")..];
        let (checks, gates) = lifecycle
            .split_once(", commit.")
            .expect("the seed's lifecycle commits");
        let commit = format!(", commit.{gates}");
        // The sets are the template root's, which this_repositorys_scaffold_loads_the_rust_set
        // pins as the one `rust` set.
        for (at, persona) in set_implementers() {
            let words = rigger::wave::normalize_ws(&persona);
            assert_eq!(
                (
                    words.matches(checks).count(),
                    words.matches(&commit).count()
                ),
                (1, 1),
                "{at} holds {checks:?} and {commit:?} once each; it reads:\n{words}"
            );
        }
    }

    /// rigger's core is agnostic to the gates a project wires: no built-in instruction entry,
    /// persona, helper, model guidance or review-tier discipline it ships, and no production line
    /// of its own source, names mutation testing, its mutants, its sweep, its gate or its tool's
    /// classifications. A production line is one of the production text the shared
    /// production-boundary reader ([`production_files`]) gives of the tracked files under
    /// `crates/` and `src/`. The bare word for a state change is no term: the core uses it for
    /// write authority.
    #[test]
    fn no_built_in_entry_persona_helper_or_production_line_names_mutation_testing() {
        let mut texts = every_shipped_agent_text();
        for (file, text) in production_files(&repo(), &tracked_files(&["crates", "src"])) {
            texts.extend(
                text.lines()
                    .enumerate()
                    .map(|(at, line)| (format!("{file}:{}", at + 1), line.to_string())),
            );
        }
        for (at, text) in texts {
            let lower = text.to_lowercase();
            for term in [
                "mutant",
                "mutation test",
                "mutation-test",
                "mutation sweep",
                "mutation gate",
                "`mutation` gate",
                "mutation-efficacy",
                "mutation-scratch",
                "mutation tool",
                "mutation runs",
                "unviable",
            ] {
                assert!(!lower.contains(term), "{at} names {term:?}: {text}");
            }
        }
    }

    /// The production-boundary reader's one rule: a file under a `tests` directory is no
    /// production file; a `mod <name>;` whose attribute run requires `test` (`test`, or `all(..)`
    /// holding it, even split over lines and followed by `#[allow]` and `#[path]`) excludes the
    /// file it names, and every file that file declares, while `any(test, ..)` and `not(test)`
    /// keep theirs; a file is cut where the attribute run of its first inline `mod <name> {`
    /// requiring `test` begins, and every `cfg`-gated item above that cut is production.
    #[test]
    fn the_production_boundary_reader_cuts_every_file_by_one_rule() {
        let lib = "pub mod kept;\n\
                   #[cfg(test)]\nmod plain;\n\
                   #[cfg(all(test, feature = \"x\"))]\nmod gated;\n\
                   #[cfg(any(test, feature = \"x\"))]\nmod either;\n\
                   #[cfg(not(test))]\nmod never;\n\
                   #[cfg(all(\n    test,\n    feature = \"x\"\n))]\n#[allow(dead_code)]\n\
                   #[path = \"../fixtures/host.rs\"]\nmod host;\n\
                   #[cfg(test)]\nfn gated_fn() {}\n\
                   #[cfg(any(test, feature = \"x\"))]\nmod inline_either {\n}\n\
                   mod inline_plain {\n}\n\
                   #[cfg(all(test, feature = \"x\"))]\n// the cut\n#[allow(unused)]\n\
                   mod test_support {\n    fn helper() {}\n}\n";
        let kept_lib = "pub mod kept;\n\
                        #[cfg(test)]\nmod plain;\n\
                        #[cfg(all(test, feature = \"x\"))]\nmod gated;\n\
                        #[cfg(any(test, feature = \"x\"))]\nmod either;\n\
                        #[cfg(not(test))]\nmod never;\n\
                        #[cfg(all(\n    test,\n    feature = \"x\"\n))]\n#[allow(dead_code)]\n\
                        #[path = \"../fixtures/host.rs\"]\nmod host;\n\
                        #[cfg(test)]\nfn gated_fn() {}\n\
                        #[cfg(any(test, feature = \"x\"))]\nmod inline_either {\n}\n\
                        mod inline_plain {\n}\n";
        let file = |path: &str, text: &str| (path.to_string(), text.to_string());
        let sources = vec![
            file("crates/a/src/lib.rs", lib),
            file(
                "crates/a/src/kept.rs",
                "mod nested;\n#[cfg(test)] mod tests { }\n",
            ),
            file("crates/a/src/kept/nested.rs", "fn nested() {}\n"),
            file("crates/a/src/plain.rs", "mod deeper;\n"),
            file("crates/a/src/plain/deeper.rs", "fn deeper() {}\n"),
            file("crates/a/src/gated/mod.rs", "fn gated() {}\n"),
            file("crates/a/src/either.rs", "fn either() {}\n"),
            file("crates/a/src/never.rs", "fn never() {}\n"),
            file("crates/a/fixtures/host.rs", "fn host() {}\n"),
            file("crates/a/tests/suite.rs", "fn suite() {}\n"),
            file("tests/common/mod.rs", "fn common() {}\n"),
        ];
        assert_eq!(
            production_boundary(sources),
            vec![
                file("crates/a/src/lib.rs", kept_lib),
                file("crates/a/src/kept.rs", "mod nested;\n"),
                file("crates/a/src/kept/nested.rs", "fn nested() {}\n"),
                file("crates/a/src/either.rs", "fn either() {}\n"),
                file("crates/a/src/never.rs", "fn never() {}\n"),
            ]
        );
    }

    /// The reader over the live tree: of the conductor crate's tracked files it excludes exactly
    /// the test-only modules `#[cfg(all(test, ..))] mod blast_radius_eval;` and `conductor.rs`'s
    /// `#[cfg(test)] mod tests;` declare, and cuts its `lib.rs` where the attribute run of
    /// `mod test_support {` begins, after the multi-line `cfg` whose run continues through
    /// `#[allow]` and `#[path]` to `mod host_fixtures;`.
    #[test]
    fn the_production_boundary_reader_reads_the_conductor_crate_by_its_test_gates() {
        let tracked: Vec<String> = tracked_files(&["crates/rigger-conductor"])
            .into_iter()
            .filter(|file| file.ends_with(".rs"))
            .collect();
        let production = production_files(&repo(), &tracked);
        let read: Vec<&String> = production.iter().map(|(file, _)| file).collect();
        let excluded: Vec<&String> = tracked.iter().filter(|file| !read.contains(file)).collect();
        assert_eq!(
            excluded,
            [
                "crates/rigger-conductor/src/blast_radius_eval.rs",
                "crates/rigger-conductor/src/conductor/tests.rs"
            ]
        );
        let lib_path = "crates/rigger-conductor/src/lib.rs";
        let lib = read_text(&repo().join(lib_path));
        let cut = "#[cfg(all(test, any(feature = \"store\", not(feature = \"core\"))))]\nmod test_support {\n";
        let kept = production
            .iter()
            .find(|(file, _)| file == lib_path)
            .map(|(_, text)| text.as_str());
        assert_eq!(kept, Some(&lib[..lib.find(cut).unwrap()]));
    }

    /// Each `SpawnHost` literal the production `files` construct, as `path:line`: a
    /// `SpawnHost {` followed, after optional whitespace or a newline, by a field name or `..`,
    /// not preceded on its line by `->`, `struct ` or `impl `, and outside the body of
    /// `fn resolve_spawn_host` (its line through the closing brace at its indent).
    fn spawn_host_literals(files: &[(String, String)]) -> Vec<String> {
        const OPEN: &str = "SpawnHost {";
        let mut hits = Vec::new();
        for (path, text) in files {
            let mut resolver_close: Option<String> = None;
            let mut offset = 0;
            for (at, line) in text.split_inclusive('\n').enumerate() {
                let start = offset;
                offset += line.len();
                if let Some(close) = &resolver_close {
                    if line.trim_end() == close {
                        resolver_close = None;
                    }
                    continue;
                }
                if line.contains("fn resolve_spawn_host") {
                    let indent = &line[..line.len() - line.trim_start().len()];
                    resolver_close = Some(format!("{indent}}}"));
                    continue;
                }
                for (column, _) in line.match_indices(OPEN) {
                    let before = &line[..column];
                    let joined = before
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_');
                    let exempt = ["->", "struct ", "impl "]
                        .iter()
                        .any(|head| before.contains(head));
                    let body = text[start + column + OPEN.len()..].trim_start();
                    let opens = body.starts_with("..")
                        || body.starts_with(|c: char| c.is_alphabetic() || c == '_');
                    if !joined && !exempt && opens {
                        hits.push(format!("{path}:{}", at + 1));
                    }
                }
            }
        }
        hits
    }

    /// [`spawn_host_literals`] finds a construction on one line or across lines, with a field
    /// name or a `..` spread, and passes over the declaration, an `impl` header, a signature
    /// returning the type, a longer name, an empty brace and the resolver's own body.
    #[test]
    fn a_spawn_host_literal_is_found_wherever_production_builds_one() {
        let rows: [(&str, Vec<&str>); 9] = [
            ("let h = SpawnHost { grep_guard: true };\n", vec!["f.rs:1"]),
            ("let h =\n    SpawnHost {\n        grep_guard,\n    };\n", vec!["f.rs:2"]),
            ("let o = Opts { host: SpawnHost { ..other } };\n", vec!["f.rs:1"]),
            ("pub struct SpawnHost {\n    pub grep_guard: bool,\n}\n", vec![]),
            ("impl SpawnHost {\n    fn x() {}\n}\n", vec![]),
            ("fn host(&self) -> SpawnHost {\n    self.host.clone()\n}\n", vec![]),
            ("let n = MySpawnHost { a: 1 };\nlet e = SpawnHost {};\n", vec![]),
            (
                "pub fn resolve_spawn_host(d: &Defaults) -> SpawnHost {\n    let h = SpawnHost {\n        \
                 grep_guard: d.grep_guard,\n    };\n    SpawnHost { ..h }\n}\nfn other() {\n    \
                 let _ = SpawnHost { grep_guard: false };\n}\n",
                vec!["f.rs:8"],
            ),
            (
                "    fn resolve_spawn_host() -> SpawnHost {\n        SpawnHost { grep_guard }\n    \
                 }\n    let x = SpawnHost { grep_guard };\n}\n",
                vec!["f.rs:4"],
            ),
        ];
        let found: Vec<Vec<String>> = rows
            .iter()
            .map(|(text, _)| spawn_host_literals(&[("f.rs".to_string(), text.to_string())]))
            .collect();
        let expected: Vec<Vec<String>> = rows
            .iter()
            .map(|(_, hits)| hits.iter().map(|hit| hit.to_string()).collect())
            .collect();
        assert_eq!(found, expected);
    }

    /// Every production `SpawnHost` comes from `rigger_driver::hooks::resolve_spawn_host`: no
    /// production line of the tracked sources outside its body builds one by hand.
    #[test]
    fn no_production_line_but_the_resolver_builds_a_spawn_host() {
        let production = production_files(&repo(), &tracked_files(&["crates", "src"]));
        assert_eq!(spawn_host_literals(&production), Vec::<String>::new());
    }

    /// The periphery author's surface probes: the CLI probe diffs the handlers in `src/cli/`
    /// alongside the registry in `src/main.rs`, every probe reads a raw diff written to a file,
    /// never a pipe from the git command, and probes that all return nothing are checked against
    /// the diff's stat with a positive control, so a probe that returns nothing on added source
    /// lines reads as a broken instrument (`d112-op-sdet-probe-raw-diff`). Each hit is read for a
    /// surface a Done-when criterion names, which gets its periphery test; the author owes no
    /// accounting record of the hits, and a missed surface blocks only as that missing test.
    #[test]
    fn sdet_author_probes_read_raw_diff_files_and_owe_no_accounting_record() {
        let text = committed_persona("sdet-author.md");
        assert!(
            text.contains("git diff BASE -- src/main.rs src/cli"),
            "the CLI probe must cover src/cli"
        );
        let probes: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("git diff BASE"))
            .collect();
        assert_eq!(probes.len(), 5, "five probes diff BASE: {probes:?}");
        for probe in &probes {
            assert!(
                !probe.contains('|'),
                "a probe never pipes the git command's output: {probe:?}"
            );
        }
        let flat = rigger::wave::normalize_ws(&text);
        assert_eq!(
            flat.matches("> <scratch>/diff.patch").count(),
            5,
            "each of the five probes writes its raw diff to the scratch file first"
        );
        for wanted in [
            "`git diff --stat BASE`",
            "with a positive control",
            "A probe that returns nothing on a diff whose stat shows added source lines is a \
             broken instrument, not an empty surface.",
            "Read each hit: a surface a Done-when criterion names gets a periphery test that \
             drives it, and the hits owe no record.",
            "a behaviour a Done-when criterion names that no test drives is the missing test \
             the review rule blocks on",
        ] {
            assert!(flat.contains(wanted), "sdet-author.md must say {wanted:?}");
        }
        for retired in [
            "## Account for every item",
            "MUST account for",
            "TESTED",
            "EXEMPT",
            "accounting as a `DecisionMade`",
            "RE-ENUMERATES",
        ] {
            assert!(
                !flat.contains(retired),
                "sdet-author.md owes no accounting record of its probes: {retired:?}"
            );
        }
    }

    /// A documentation-only round's rule is the sdet-author persona's, the binary's prompt
    /// stating only the round's fact: the persona's last section, after `## Every test asserts
    /// exactly`, is `## A documentation-only round`, holding the rule's sentence verbatim and
    /// nothing else, and no other committed persona carries that section.
    #[test]
    fn the_sdet_author_persona_ends_with_the_documentation_only_round_rule() {
        const HEADING: &str = "## A documentation-only round";
        assert_section_belongs_to(HEADING, &["sdet-author.md"]);
        let text = committed_persona("sdet-author.md");
        let headings: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("## "))
            .collect();
        assert_eq!(
            headings[headings.len().saturating_sub(2)..],
            ["## Every test asserts exactly", HEADING],
            "sdet-author.md's last section is the rule's, after the exact-assertion section"
        );
        assert_eq!(
            rigger::wave::normalize_ws(markdown_section(&text, HEADING)),
            format!("{HEADING} {DOC_ONLY_ROUND_RULE}"),
            "sdet-author.md's last section holds the rule's sentence verbatim and nothing else"
        );
    }

    /// The handbook's paragraph on driving a run states how to stop one in the one sentence
    /// every rendered document that tells an operator to stop a driver carries.
    #[test]
    fn the_handbook_states_the_driver_stop_rule_verbatim() {
        let page = read_text(&repo().join("docs/handbook/authoring-loops.md"));
        assert_eq!(
            rigger::wave::normalize_ws(&page)
                .matches(&rigger::wave::normalize_ws(rigger::docs::DRIVER_STOP_RULE))
                .count(),
            1,
            "authoring-loops.md states the driver stop rule once, verbatim"
        );
    }

    /// Spec 121's EXISTING DATA row for the moved sentences: the handbook's upgrade note, from its
    /// persona lead-in to the next heading, quotes each sentence a prompt no longer carries
    /// verbatim and once, the same text the persona pins hold - the sdet-author's
    /// documentation-only round rule and the planner's planning policy.
    #[test]
    fn the_handbook_upgrade_note_quotes_each_moved_sentence_once() {
        const LEAD: &str = "Some guidance an agent's prompt once carried now lives in a persona";
        let page = read_text(&repo().join("docs/handbook/authoring-loops.md"));
        let from = page
            .find(LEAD)
            .expect("authoring-loops.md holds the upgrade note's persona lead-in");
        let note = &page[from..];
        let note = rigger::wave::normalize_ws(note.split("\n#").next().unwrap_or(note));
        let moved: Vec<&str> = [DOC_ONLY_ROUND_RULE]
            .into_iter()
            .chain(crate::test_support::PLANNING_POLICY)
            .collect();
        let quoted: Vec<(&str, usize)> = moved
            .iter()
            .map(|sentence| (*sentence, note.matches(&format!("\"{sentence}\"")).count()))
            .collect();
        assert_eq!(
            quoted,
            moved
                .iter()
                .map(|sentence| (*sentence, 1))
                .collect::<Vec<_>>(),
            "the upgrade note quotes each moved sentence once; it reads:\n{note}"
        );
    }

    /// The fan-out helpers the working discipline names live at `.claude/agents/`: committed
    /// in this repository and scaffolded byte-identical into every project `init` sets up.
    #[test]
    fn init_scaffolds_the_fan_out_helpers_byte_identical_to_the_committed_files() {
        let dir = tempfile::tempdir().unwrap();
        init_project(dir.path(), &repo_sets()).expect("init must scaffold");
        for (file, model) in [
            ("lookup.md", "model: haiku"),
            ("verify.md", "model: sonnet"),
        ] {
            let helper = Path::new(".claude").join("agents").join(file);
            let committed = read_text(&repo().join(&helper));
            let scaffolded = read_text(&dir.path().join(&helper));
            assert_eq!(
                scaffolded, committed,
                "{file}: the scaffold mirrors the committed file"
            );
            assert!(committed.contains(model), "{file} runs on {model}");
        }
        let rerun = init_project(dir.path(), &repo_sets()).expect("a rerun must succeed");
        assert!(!rerun.changed(), "a rerun rewrites no helper");
    }

    /// Spec 136's THE GUIDANCE: scaffolding writes `.rigger/instructions/choosing-a-model.md`
    /// where it is absent, byte for byte this repository's copy, and its summary names the write;
    /// it keeps an existing file, an emptied one included, and reports nothing.
    #[test]
    fn scaffolding_writes_the_model_guidance_where_it_is_absent_and_reports_the_write() {
        use crate::test_support::{
            MODEL_GUIDANCE_LINE as REPORTED, MODEL_GUIDANCE_REL as GUIDANCE,
        };
        let committed = read_text(&repo().join(GUIDANCE));
        // (given, what becomes of the scaffolded project's instruction directory, the guidance
        // the rerun leaves, the lines its summary holds)
        type Row<'a> = (&'a str, fn(&Path), &'a str, &'a [&'a str]);
        let rows: [Row; 4] = [
            (
                "no instruction directory",
                |dir| std::fs::remove_dir_all(dir).unwrap(),
                &committed,
                &["scaffolded .rigger/instructions/README.md", REPORTED],
            ),
            (
                "the guidance alone absent",
                |dir| std::fs::remove_file(dir.join("choosing-a-model.md")).unwrap(),
                &committed,
                &[REPORTED],
            ),
            (
                "the project's own text",
                |dir| std::fs::write(dir.join("choosing-a-model.md"), "Our own.\n").unwrap(),
                "Our own.\n",
                &[],
            ),
            (
                "an emptied file",
                |dir| std::fs::write(dir.join("choosing-a-model.md"), "").unwrap(),
                "",
                &[],
            ),
        ];
        for (given, arrange, kept, reported) in rows {
            let dir = tempfile::tempdir().unwrap();
            init_project(dir.path(), &[]).expect("init must scaffold");
            arrange(&dir.path().join(".rigger/instructions"));
            let rerun = init_project(dir.path(), &[]).expect("a rerun must succeed");
            assert_eq!(
                (
                    std::fs::read_to_string(dir.path().join(GUIDANCE)).ok(),
                    scaffold_summary_lines(&rerun),
                    rerun.changed(),
                ),
                (
                    Some(kept.to_string()),
                    reported.iter().map(|line| line.to_string()).collect(),
                    !reported.is_empty(),
                ),
                "{given}: the guidance, the summary and whether the rerun changed the project"
            );
        }
    }

    /// Spec 120's THE SCAFFOLDED README DOCUMENTS THE OVERRIDE: the README `init` scaffolds
    /// lists every built-in entry, in injection order, as the `<name>.md` file that overrides
    /// it, states the replace, switch-off and append rules, and the repository's own committed
    /// `.rigger/instructions/README.md` carries the same text, whitespace normalized.
    #[test]
    fn the_scaffolded_instructions_readme_names_every_built_in_and_the_override_rules() {
        let listed: Vec<&str> = SCAFFOLD_INSTRUCTIONS_README
            .lines()
            .filter(|line| line.starts_with("- `"))
            .collect();
        let expected: Vec<String> = instructions::BUILTIN
            .iter()
            .map(|(name, _)| format!("- `{name}.md`"))
            .collect();
        assert_eq!(
            listed, expected,
            "the README lists every built-in entry as its `<name>.md` file, in injection order"
        );
        let readme = rigger::wave::normalize_ws(SCAFFOLD_INSTRUCTIONS_README);
        for rule in [
            "A file in this directory named exactly as a built-in (case-sensitive, nothing \
             trimmed) replaces that built-in: its body is injected in the built-in's place.",
            "A same-named file whose body is blank (empty or whitespace only, one leading \
             byte-order mark ignored) switches the built-in off: neither the built-in nor the \
             file is injected.",
            "Every other `*.md` file in this directory (except this README) is appended after \
             the built-ins, in filename order.",
        ] {
            assert!(readme.contains(rule), "the README must state {rule:?}");
        }
        let committed = crate::test_support::instructions_readme_text(&repo());
        assert_eq!(
            rigger::wave::normalize_ws(&committed),
            readme,
            "the committed instructions README carries the scaffold's text"
        );
    }

    /// KISS is the fewest moving parts, never a line count: no agent, instruction or handbook
    /// text rigger ships states a size limit.
    #[test]
    fn no_size_limit_sentence_ships_in_any_agent_instruction_or_handbook_text() {
        let limit = regex::Regex::new(
            r"too_many_lines|cognitive_complexity|over \d[\d,]* lines|\d[\d,]* lines (fails|caps|limit)",
        )
        .unwrap();
        let mut texts = every_shipped_agent_text();
        let handbook = repo().join(AUTHORING_AGENTS_HANDBOOK);
        texts.push((
            handbook.display().to_string(),
            std::fs::read_to_string(&handbook).unwrap(),
        ));
        let hits: Vec<String> = texts
            .iter()
            .flat_map(|(at, text)| {
                text.lines()
                    .enumerate()
                    .filter(|(_, l)| limit.is_match(l))
                    .map(move |(i, l)| format!("{at}:{}: {l}", i + 1))
            })
            .collect();
        assert!(
            hits.is_empty(),
            "size-limit sentences ship:\n{}",
            hits.join("\n")
        );
    }
}
