//! The disk-touching half of [`crate::config`] (spec 93, criterion 1): loading agent
//! definitions and the workflow from `.rigger/`, and [`Config::validate`] (which also
//! checks the declared build environment and resolves every declared gate's `requires` on
//! `PATH` via [`crate::gate`]). See
//! `config.rs`'s own doc for the split rationale (mirrors [`crate::spawn`]/
//! [`crate::spawn_store`]) - the plain value types and the pure parsing/lint functions
//! stay there, always compiled, because [`Config`] and friends are part of the declared
//! `core` surface (spec 93 Design: "config (parsing)").
//!
//! `config::load` and friends are unaffected by this split; only the module a caller
//! names changed, from `config::X` to `config_store::X`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::config::{
    check_agent_id, err, find_cycle, index_agents, parse_agent, parse_yaml_naming_unknown_keys,
    resolve_wall_clocks, AgentDef, Config, Defaults, Error, StoreConfig, Workflow,
    INSTRUCTIONS_DIR, RIGGER_DIR, WORKFLOW_FILE,
};
use crate::gate::GateRequirements;
use crate::instructions::Instruction;
use rigger_domain::agent::HelperCopy;
use rigger_domain::playbooks::fnv1a_64;
use rigger_domain::wave::meets_without_a_builder;
// The rest of `config`'s pure surface this file's own PRODUCTION code never touches, but its
// moved test module (spec 93, criterion 1 - see this file's own doc) does: Duration for a
// backoff fixture, `failure` for classify() round-trips, and the lint/validate helpers'
// remaining fixture types. Gated so the plain (non-test) library build never carries an
// unused-import warning for a name only a test uses.
#[cfg(test)]
use crate::config::{
    lint_gating_verdict_lines, literal_is_emit_payload, puts_verdict_on_result_channel,
    unbounded_wall_clock_advisory, Gate, ReviewDepth, ReviewPanel, ReviewStep, Stage,
};
#[cfg(test)]
use crate::failure;
#[cfg(test)]
use std::time::Duration;

/// Why the `build.wrapper` and `build.cache_dir` keys are retired, and what replaces them.
const BUILD_KEY_RETIRED_WHY: &str = "rigger exports only what `build.env` declares; declare \
     there each variable your builds need (your build cache over `{build_cache}`, your job count \
     over `{jobs}`)";

/// Refuse a RETIRED workflow key that still carries a value: a key nothing reads any more
/// fails loudly, naming the key, why it was retired and the line to delete, rather than
/// silently no-op'ing a setting the operator believes is still wired. An absent key passes.
fn reject_retired_key(value: &str, key: &str, line: &str, why: &str) -> Result<(), Error> {
    if value.trim().is_empty() {
        return Ok(());
    }
    Err(err(format!(
        "the workflow key `{key}` is retired ({why}): delete {line} from your workflow.yml \
         (config key: {key})"
    )))
}

/// Load reads agent definitions from <dir>/.rigger/agents/*.md and the workflow
/// from <dir>/.rigger/workflow.yml, then validates referential and structural
/// integrity - [`load_with_gate_requirements`]'s config, for every caller that needs no
/// gate requirement report.
pub fn load(dir: &str) -> Result<Config, Error> {
    Ok(load_with_gate_requirements(dir)?.config)
}

/// A validated configuration beside the gate requirements its validation resolved: the one
/// resolution a load makes, so a reader of the list never resolves a second time.
#[derive(Debug)]
pub struct LoadedConfig {
    pub config: Config,
    pub gate_requirements: Vec<GateRequirements>,
}

/// The validating load (see [`load`]) that also returns what [`Config::validate`] resolved for
/// every declared gate's `requires` - `rigger validate` reports from it.
pub fn load_with_gate_requirements(dir: &str) -> Result<LoadedConfig, Error> {
    let base = Path::new(dir).join(RIGGER_DIR);
    let mut agents = load_agents(&base.join("agents"))?;
    let workflow = load_workflow(&base.join(WORKFLOW_FILE))?;
    resolve_wall_clocks(&mut agents, &workflow.defaults);
    let instructions = load_instructions(Path::new(dir))?;
    let cfg = Config {
        agents,
        workflow,
        instructions,
        dir: dir.to_string(),
    };
    let gate_requirements = cfg.validate()?;
    Ok(LoadedConfig {
        config: cfg,
        gate_requirements,
    })
}

/// Read the operator instruction layer: [`load_layer_dir`] over `<dir>/.rigger/instructions`.
/// The seat (`.rigger/seat/`) is a separate layer this never reads.
pub fn load_instructions(dir: &Path) -> Result<Vec<Instruction>, Error> {
    load_layer_dir(&dir.join(RIGGER_DIR).join(INSTRUCTIONS_DIR))
}

/// Read one text layer's directory, the instruction layer's or the seat's: every
/// `<layer_dir>/*.md` in filename order, each named by its file stem. The directory's own
/// [`INSTRUCTIONS_README`] documents the layer and is not part of it, and a file that is not
/// `.md` is not either. An absent directory is an empty layer; any other read failure is an
/// error naming the path, never a silently thinner layer.
pub fn load_layer_dir(layer_dir: &Path) -> Result<Vec<Instruction>, Error> {
    let entries = match std::fs::read_dir(layer_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(err(format!("read {}: {e}", layer_dir.display()))),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|e| err(format!("read {}: {e}", layer_dir.display())))?
            .path();
        let is_md = path.extension().and_then(|x| x.to_str()) == Some("md");
        if is_md && path.file_name().and_then(|x| x.to_str()) != Some(INSTRUCTIONS_README) {
            files.push(path);
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let body = std::fs::read_to_string(&path)
                .map_err(|e| err(format!("read {}: {e}", path.display())))?;
            let name = path
                .file_stem()
                .and_then(|x| x.to_str())
                .unwrap_or_default()
                .to_string();
            Ok(Instruction { name, body })
        })
        .collect()
}

/// The file that documents a layer directory, `.rigger/instructions/` (scaffolded by
/// `rigger init`) or `.rigger/seat/`; it describes its layer and is never itself part of it.
pub const INSTRUCTIONS_README: &str = "README.md";

/// Canonicalize definition text for hashing (spec 13, unit 1): normalize CRLF -> LF and
/// strip trailing whitespace from each line, so a checkout's line-ending or trailing-space
/// noise never reads as a definition change while any real edit does.
fn canonical_definition_text(s: &str) -> String {
    s.replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The definition hash a run PINS (spec 13, unit 1): a stable FNV-1a digest over the on-disk
/// definition of the project at `dir` - the `.rigger/workflow.yml`, the FULL agent-prompt set
/// (every `.rigger/agents/*.md`, which carries each agent's prompt and frontmatter), the
/// operator's copy of each fan-out helper among `helpers` (the ones the spawn host found present,
/// tagged by file name in helper order; an absent helper folds nothing) and the operator
/// instruction layer (every `.rigger/instructions/*.md`, absent means empty) - canonicalized
/// ([`canonical_definition_text`]) and folded in sorted-filename order. So the same definition
/// hashes identically across machines and checkouts (the [`fnv1a_64`] idiom is fixed-seed and
/// build-stable), while ANY content change - a mid-campaign prompt edit above all - changes it.
///
/// This is the hash a run pins at start and every relaunch of a live run re-checks, and the one a
/// run re-pins to when its own landing moves the definition its checkout holds. Hashing the
/// on-disk files directly (not the parsed `Config`) is faithful to the design's "workflow.yml +
/// the full agent-prompt set" and conservative: it needs no serialization of the config and errs
/// toward halting, and the `--rebase-definition` escape makes an intended edit a one-flag
/// continue.
pub fn definition_hash(dir: &str, helpers: &[HelperCopy]) -> Result<String, Error> {
    let base = Path::new(dir).join(RIGGER_DIR);
    let mut buf = String::new();
    // workflow.yml first, tagged so an (impossible-here) empty agents set is still distinct
    // from an empty workflow.
    let workflow = std::fs::read_to_string(base.join(WORKFLOW_FILE)).map_err(|e| {
        err(format!(
            "definition hash: read {RIGGER_DIR}/{WORKFLOW_FILE}: {e}"
        ))
    })?;
    push_definition_section(&mut buf, WORKFLOW_FILE, &workflow);
    // Every agent definition, folded in sorted-filename order so the hash is independent of
    // directory iteration order.
    let agents_dir = base.join("agents");
    let read_dir_error = |e: std::io::Error| {
        err(format!(
            "definition hash: read {}: {e}",
            agents_dir.display()
        ))
    };
    let mut agents: Vec<(String, String)> = Vec::new();
    for entry in std::fs::read_dir(&agents_dir).map_err(read_dir_error)? {
        let path = entry.map_err(read_dir_error)?.path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or_default()
            .to_string();
        let content = std::fs::read_to_string(&path)
            .map_err(|e| err(format!("definition hash: read {}: {e}", path.display())))?;
        agents.push((name, content));
    }
    agents.sort();
    for (name, content) in agents {
        push_definition_section(&mut buf, &format!("agent:{name}"), &content);
    }
    for helper in helpers.iter().filter(|h| h.present) {
        push_definition_section(&mut buf, &format!("helper:{}", helper.name), &helper.text);
    }
    // The operator instruction layer, through the ONE loader that decides which files are
    // instructions (filename order); an absent directory contributes nothing.
    for ins in
        load_instructions(Path::new(dir)).map_err(|e| err(format!("definition hash: {e}")))?
    {
        push_definition_section(&mut buf, &format!("instruction:{}.md", ins.name), &ins.body);
    }
    Ok(format!("{:016x}", fnv1a_64(buf.as_bytes())))
}

/// Fold one tagged, canonicalized definition file into the [`definition_hash`] buffer: the one
/// section shape, so a test that rebuilds an expected hash folds exactly what the hash folds.
pub fn push_definition_section(buf: &mut String, tag: &str, content: &str) {
    buf.push_str(tag);
    buf.push('\n');
    buf.push_str(&canonical_definition_text(content));
    buf.push('\n');
}

fn load_agents(dir: &Path) -> Result<BTreeMap<String, AgentDef>, Error> {
    index_agents(read_agents_dir(dir)?)
}

/// Read every `<dir>/*.md` agent definition into `(filename, AgentDef)` pairs, parsing
/// each through [`parse_agent`]. This is the ONE directory-read-and-parse loop: [`load`]
/// calls it then [`index_agents`]; a caller assembling a prospective fleet (e.g. `rigger
/// setup --agents`) calls it to enumerate the agents already on disk, then indexes that
/// list combined with its own additions - so both enumerate existing agents through the
/// same seam rather than re-implementing (and drifting from) the loop. Returns the pairs
/// UN-indexed so the caller controls when the fleet-wide id invariant is enforced.
pub fn read_agents_dir(dir: &Path) -> Result<Vec<(String, AgentDef)>, Error> {
    let entries = std::fs::read_dir(dir).map_err(|e| err(format!("read agents dir: {e}")))?;
    let mut parsed = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| err(e.to_string()))?.path();
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|x| x.to_str())
            .unwrap_or("?")
            .to_string();
        let b = std::fs::read(&path).map_err(|e| err(format!("read {name}: {e}")))?;
        let a = parse_agent(&b).map_err(|e| err(format!("{name}: {e}")))?;
        parsed.push((name, a));
    }
    Ok(parsed)
}

/// Parse the workflow definition at `path` (no agents-dir read, no referential validation) -
/// `pub` (widened from `pub(crate)` at spec 92 criterion 2, checkin round) so this is the ONE
/// canonical, `deny_unknown_fields`-honoring workflow parser every caller across BOTH crates
/// routes through, never a second ad hoc `yaml_serde::from_str::<Workflow>` reimplementing it.
/// Originally exposed to the workflow-DEFINITION graph indexer (`grounder::workflowdef`,
/// same crate) so it can read stages/gates/agents straight off `.rigger/workflow.yml` without
/// depending on the agents directory being valid, mirroring the reasoning [`read_store_config`]
/// below already established for the lightweight `store:`-only probe: indexing what the
/// definition NAMES must not fail because an unrelated agent frontmatter file is malformed.
/// A project whose workflow may be absent reads it through [`load_project_workflow`] instead.
/// [`load`] above stays the FULL, validating entry every run-starting path uses.
pub fn load_workflow(path: &Path) -> Result<Workflow, Error> {
    let b = std::fs::read_to_string(path).map_err(|e| read_refused("workflow", e))?;
    parse_workflow(&b)
}

/// The workflow of the project at `root`, `<root>/.rigger/workflow.yml` parsed by
/// [`parse_workflow`] as [`load_workflow`] parses it: none when the project has no workflow, the
/// signal `rigger init` seeds a fresh project on and a project declaring no extractor reads as.
/// A file that cannot be read or does not parse is the refusal [`load_workflow`] gives, never
/// the none an absent file gives, so a typo'd key or an unreadable `.rigger` never reads as a
/// project that declares nothing.
pub fn load_project_workflow(root: &Path) -> Result<Option<Workflow>, Error> {
    workflow_text(&root.join(RIGGER_DIR), "workflow")?
        .map(|body| parse_workflow(&body))
        .transpose()
}

/// The text of `<rigger_dir>/workflow.yml`: none when there is no such file, and every other read
/// failure (a permission or IO fault, a `.rigger` that is no directory) refused as
/// [`read_refused`] says it, naming `label`, never collapsed into the none an absent file gives.
fn workflow_text(rigger_dir: &Path, label: &str) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(rigger_dir.join(WORKFLOW_FILE)) {
        Ok(body) => Ok(Some(body)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(read_refused(label, e)),
    }
}

/// The refusal of a workflow read that failed with `e`, naming what was read as `label`.
fn read_refused(label: &str, e: std::io::Error) -> Error {
    err(format!("read {label}: {e}"))
}

/// The parse [`load_workflow`] applies to a workflow definition's text `body` (spec 107): the
/// unknown-key-naming YAML parse, then every stage named after its key. It reads no file, so the
/// same text yields the same workflow wherever the text came from.
pub fn parse_workflow(body: &str) -> Result<Workflow, Error> {
    let mut wf: Workflow = parse_yaml_naming_unknown_keys(body)
        .map_err(|msg| err(format!("parse workflow: {msg}")))?;
    let names: Vec<String> = wf.stages.keys().cloned().collect();
    for name in names {
        if let Some(st) = wf.stages.get_mut(&name) {
            st.name = name;
        }
    }
    Ok(wf)
}

/// Read ONLY the `store:` selection from `<rigger_dir>/workflow.yml` (§48 rung 4), tolerating an
/// absent file - a project that pins nothing - by returning the default ([`StoreConfig::default`],
/// "no opinion", so the store resolver falls through to its next rung). This is the LIGHTWEIGHT
/// probe the store resolver's project-config rung uses: it deliberately parses only the `store:`
/// key through a throwaway struct, ignoring the rest of the workflow (stages, gates, agents), so a
/// bare courier's store resolution never depends on - or fails on - a workflow concern the courier
/// has no need for. A syntactically malformed workflow.yml still surfaces as a clear parse error
/// (the same class `load_workflow` reports), and a PRESENT-but-unreadable file (a permission or IO
/// fault, distinct from a genuinely absent one) surfaces LOUDLY too - never a silent wrong-store
/// fallback that would misfile a bare courier's self-report off the store the conductor reads.
///
/// Anchored at the `.rigger` directory (not the project root) so the store resolver, which already
/// resolves that directory once at the owning repo root, passes it straight through.
pub fn read_store_config(rigger_dir: &Path) -> Result<StoreConfig, Error> {
    #[derive(Deserialize, Default)]
    struct Probe {
        #[serde(default)]
        store: StoreConfig,
    }
    let probe: Probe = read_workflow_probe(rigger_dir, "store config")?;
    Ok(probe.store)
}

/// THE LIGHTWEIGHT WORKFLOW PROBE: parse `<rigger_dir>/workflow.yml` into the throwaway probe
/// struct `P` (which names only the keys its caller needs), naming the probe `label` in any
/// error. An ABSENT file is "no opinion" - the project pins nothing, so it resolves to
/// `P::default()` and the caller falls through to its next rung. Any OTHER IO error (a
/// PRESENT-but-unreadable file: a permission or IO fault) surfaces LOUDLY, never collapsing into
/// the same default an absent file returns - a silent wrong-store fallback off an unreadable
/// config is the exact fracture the store rung guards against.
fn read_workflow_probe<P>(rigger_dir: &Path, label: &str) -> Result<P, Error>
where
    P: serde::de::DeserializeOwned + Default,
{
    let Some(body) = workflow_text(rigger_dir, label)? else {
        return Ok(P::default());
    };
    parse_yaml_naming_unknown_keys(&body).map_err(|msg| err(format!("parse {label}: {msg}")))
}

/// Read ONLY `defaults.workdir` from `<rigger_dir>/workflow.yml` (spec 77 criterion 5,
/// BOUNDED SHARED CACHE), tolerating an absent file exactly like [`read_store_config`]'s own
/// NotFound-vs-other split - a project that pins nothing resolves to `""` (the scratch-root
/// resolver's own default rung, `<repo>/.rigger/tmp`). This is the LIGHTWEIGHT probe `rigger
/// reset --build-cache` resolves the scratch root through: it is a pure filesystem reclaim
/// with no store-mutation implication, and must not additionally require a fully loadable
/// agent fleet ([`load`]'s `load_agents`) or a passing [`Config::validate`] just to learn one
/// string field - a workflow.yml whose `stages:`/`agents:` reference something absent from
/// disk (or simply has no `agents/` dir at all) must not stop an operator from reclaiming
/// disk space.
///
/// Anchored at the `.rigger` directory, matching [`read_store_config`]'s own convention -
/// a caller that already resolved the store dir passes it straight through.
pub fn read_scratch_workdir(rigger_dir: &Path) -> Result<String, Error> {
    Ok(read_scratch_defaults(rigger_dir)?.workdir)
}

/// Read the FULL `defaults:` block from `<rigger_dir>/workflow.yml` (spec 83 criterion 2,
/// round 2) - the single lightweight parse [`read_scratch_workdir`] delegates to, so a
/// caller that also needs a second `defaults.*` field (e.g. `defaults.max_retries`) reads
/// it through the SAME probe rather than a second, independently-maintained copy. Tolerates
/// an absent file exactly like [`read_store_config`]'s own NotFound-vs-other split: an
/// absent file resolves to `Defaults::default()` ("no opinion"), never a silent swallow of a
/// genuinely unreadable one.
///
/// Requires neither a loadable `.rigger/agents/` fleet nor a passing [`Config::validate`] -
/// unlike [`load`], which fails outright whenever either is unsatisfied (e.g. a declared
/// gate whose `requires` names an executable off PATH, or simply no `agents/` dir at all),
/// so this read never checks a gate requirement. A caller reading only a `defaults.*` field
/// must never inherit that unrelated failure by routing through the full loader and
/// `.unwrap_or_default()`-ing past
/// it - doing so silently zeroes the field it actually wanted alongside the one that failed
/// (spec 83's own round-2 reject: `rigger status`/`rigger watch` silently lost a configured
/// `defaults.workdir` this way whenever `Config::validate` failed for an unrelated reason).
///
/// Anchored at the `.rigger` directory, matching [`read_store_config`]'s own convention.
pub fn read_scratch_defaults(rigger_dir: &Path) -> Result<Defaults, Error> {
    #[derive(Deserialize, Default)]
    struct Probe {
        #[serde(default)]
        defaults: Defaults,
    }
    let probe: Probe = read_workflow_probe(rigger_dir, "workflow")?;
    Ok(probe.defaults)
}

impl Config {
    /// Validate checks that every agent id, review step sequence and declared extractor is well
    /// formed, every reference resolves and the stage graph is acyclic, then, last, resolves every declared
    /// gate's `requires` on `PATH` and answers that resolution.
    pub fn validate(&self) -> Result<Vec<GateRequirements>, Error> {
        let wf = &self.workflow;
        // The declared build environment: a `build.env` entry the one check refuses (a bad
        // name, a name rigger sets itself, an unknown placeholder, a stray brace) is a
        // run-start config error naming the variable. This is the ONE check
        // `crate::conductor`'s build-environment authority runs too - never a second,
        // independently re-derived one.
        crate::gate::BuildEnv::declared(&wf.build).map_err(err)?;
        // The top-level workflow `name` key is retired: nothing ever read it, so a workflow that
        // still sets it fails loudly at the exact line to delete rather than carrying a setting
        // the operator believes does something.
        reject_retired_key(&wf.name, "name", "the `name:` line", "nothing reads it")?;
        // The `build.wrapper` and `build.cache_dir` keys are retired too: rigger resolves no
        // compilation-cache wrapper and exports no cache directory of its own.
        reject_retired_key(
            &wf.build.wrapper,
            "build.wrapper",
            "the `wrapper:` line under `build:`",
            BUILD_KEY_RETIRED_WHY,
        )?;
        reject_retired_key(
            &wf.build.cache_dir,
            "build.cache_dir",
            "the `cache_dir:` line under `build:`",
            BUILD_KEY_RETIRED_WHY,
        )?;
        // `defaults.budget` is retired: agent work is bounded where it is spent, so any value,
        // `0` included, is refused at the line to delete.
        reject_retired_key(
            &wf.defaults
                .budget
                .map(|n| n.to_string())
                .unwrap_or_default(),
            "defaults.budget",
            "the `budget:` line under `defaults:`",
            "agent work is bounded by `max_retries` and the failure taxonomy's per-class retry \
             limits",
        )?;
        // `defaults.max_unit_added_lines` is retired: unit size follows from one criterion per
        // unit, so no line count caps it and any value is refused at the line to delete.
        reject_retired_key(
            &wf.defaults
                .max_unit_added_lines
                .map(|n| n.to_string())
                .unwrap_or_default(),
            "defaults.max_unit_added_lines",
            "the `max_unit_added_lines:` line under `defaults:`",
            "unit size follows from one criterion per unit",
        )?;
        for id in self.agents.keys() {
            check_agent_id(id).map_err(|m| err(format!("agents {m}")))?;
        }
        // The default review panel (applied to every unit) must declare a well-formed step
        // sequence, reference real agents, including its light-tier roster, and carry a
        // structurally sound depth policy (a configured light tier names an adjudicator step).
        // The declared test author (`defaults.test_author`, spec 121) must name a real agent too
        // when set: the build seam spawns exactly the agent it names, so an id no agent defines
        // is refused here, before any run reaches the seam.
        wf.defaults
            .review
            .validate_steps()
            .map_err(|m| err(format!("defaults.{m}")))?;
        for (key, aid) in wf.defaults.agent_references() {
            if !self.agents.contains_key(&aid) {
                return Err(err(format!(
                    "defaults.{key} references unknown agent {aid:?}"
                )));
            }
        }
        wf.defaults
            .review
            .validate_depth()
            .map_err(|m| err(format!("defaults.{m}")))?;
        for (name, st) in &wf.stages {
            for need in &st.needs {
                if !wf.stages.contains_key(need) {
                    return Err(err(format!("stage {name:?} needs unknown stage {need:?}")));
                }
            }
            st.validate_agent_ids()
                .map_err(|m| err(format!("stage {name:?} {m}")))?;
            st.review
                .validate_steps()
                .map_err(|m| err(format!("stage {name:?} {m}")))?;
            if meets_without_a_builder(wf, name, st) {
                return Err(err(format!(
                    "stage {name:?} is reviewed in a meeting and has no builder: the agent that \
                     built a piece answers its reviewers there"
                )));
            }
            for aid in st.agent_ids() {
                if !self.agents.contains_key(&aid) {
                    return Err(err(format!(
                        "stage {name:?} references unknown agent {aid:?}"
                    )));
                }
            }
            for g in &st.gates {
                if !wf.gates.contains_key(g) {
                    return Err(err(format!("stage {name:?} references unknown gate {g:?}")));
                }
            }
            // A per-stage `review` override that declares a depth policy must satisfy the
            // same light-tier-names-an-adjudicator-step invariant as the default panel.
            st.review
                .validate_depth()
                .map_err(|m| err(format!("stage {name:?} {m}")))?;
        }
        if let Some(cyc) = find_cycle(&wf.stages) {
            return Err(err(format!(
                "workflow has a dependency cycle involving stage {cyc:?}"
            )));
        }
        // Fail fast on a misauthored failure rule (an unknown class, an uncompilable
        // output_regex) at load rather than at the first classification, through the
        // SAME conversion the conductor uses.
        wf.failure_taxonomy()?;
        // The declared extractors (spec 125), through the one check the code store reads them by.
        crate::config::check_extractors(&wf.extractors).map_err(err)?;
        // Last, after every other refusal (spec 113): every declared gate's `requires`,
        // whether or not a stage lists the gate - a declared gate is a gate the operator
        // wired, so its missing tool refuses here rather than failing the gate mid-run.
        crate::gate::resolve_requirements_on_path(&wf.gates).map_err(|e| err(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::agent as agent_def;
    use crate::test_support::agent_with_prompt;
    use crate::test_support::{
        adversary_first_steps, cfg_for, declaring, lenses, light_of, panel_rule_refusals,
        repeated_kind_lists, separator_refusal, PanelRead, ADVERSARY_FIRST_LIST, EMIT_ONLY,
        GHOST_TEST_AUTHOR_REFUSAL, LIGHT_PANEL_FORMS, NO_FULL_ADJUDICATOR_STEP,
        NO_LIGHT_ADJUDICATOR_STEP, PANEL_AGENTS, PANEL_SCOPES,
    };
    use crate::test_support::{
        build_block_declaring, build_declaring, wall_clock_advisory_naming, DECLARED_BJL,
        REFUSED_DECLARATIONS, RETIRED_BUILD_KEYS,
    };
    use crate::test_support::{instructions_dir, seat_dir};

    // ---- instruction injection: the operator layer loader ----

    #[test]
    fn load_instructions_is_empty_when_the_directory_is_absent() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            load_instructions(tmp.path()).expect("an absent directory is not an error"),
            Vec::new()
        );
    }

    #[test]
    fn load_instructions_reads_md_files_in_filename_order_named_by_stem() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let d = instructions_dir(tmp.path());
        std::fs::write(d.join("20-team.md"), "Team rule.\n").unwrap();
        std::fs::write(d.join("10-house.md"), "House rule.\n").unwrap();
        let got = load_instructions(tmp.path()).expect("load");
        assert_eq!(
            got,
            vec![
                Instruction {
                    name: "10-house".into(),
                    body: "House rule.\n".into()
                },
                Instruction {
                    name: "20-team".into(),
                    body: "Team rule.\n".into()
                },
            ]
        );
    }

    #[test]
    fn load_instructions_ignores_non_md_files_and_the_directory_readme() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let d = instructions_dir(tmp.path());
        std::fs::write(d.join("notes.txt"), "not an instruction").unwrap();
        std::fs::write(d.join("README.md"), "what this directory is").unwrap();
        std::fs::write(d.join("10-house.md"), "House rule.").unwrap();
        let names: Vec<String> = load_instructions(tmp.path())
            .expect("load")
            .into_iter()
            .map(|i| i.name)
            .collect();
        assert_eq!(names, vec!["10-house".to_string()]);
    }

    #[test]
    fn load_instructions_errors_naming_the_path_when_it_is_not_a_directory() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(tmp.path().join(".rigger")).unwrap();
        std::fs::write(tmp.path().join(".rigger").join("instructions"), "a file").unwrap();
        let msg = load_instructions(tmp.path()).unwrap_err().to_string();
        assert!(
            msg.contains("instructions"),
            "the error must name the path it could not read; got: {msg}"
        );
    }

    // ---- the seat layer: its own directory, outside the definition pin ----

    #[test]
    fn load_layer_dir_reads_a_layer_directory_or_errors_naming_what_it_could_not_read() {
        type Setup = fn(&Path);
        // The files read, or the entry of the seat directory the error names (`None` for the
        // directory itself).
        type Layer = Result<Vec<(&'static str, &'static str)>, Option<&'static str>>;
        let rows: [(&str, Setup, Layer); 4] = [
            (
                "seat.md, 10-a.md, README.md and notes.txt: the md files but README, by filename",
                |seat| {
                    let seat = crate::test_support::created_dir(seat.to_path_buf());
                    std::fs::write(seat.join("seat.md"), "Seat brief.\n").unwrap();
                    std::fs::write(seat.join("10-a.md"), "Lanes.\n").unwrap();
                    std::fs::write(seat.join("README.md"), "what this directory is").unwrap();
                    std::fs::write(seat.join("notes.txt"), "not seat text").unwrap();
                },
                Ok(vec![("10-a", "Lanes.\n"), ("seat", "Seat brief.\n")]),
            ),
            ("no directory: an empty list", |_| {}, Ok(Vec::new())),
            (
                ".rigger/seat written as a file: an error holding that path",
                |seat| {
                    crate::test_support::created_dir(seat.parent().unwrap().to_path_buf());
                    std::fs::write(seat, "a file").unwrap();
                },
                Err(None),
            ),
            (
                "x.md a directory beside a readable 10-a.md: an error holding x.md's path",
                |seat| {
                    let seat = crate::test_support::created_dir(seat.to_path_buf());
                    std::fs::write(seat.join("10-a.md"), "Lanes.\n").unwrap();
                    crate::test_support::created_dir(seat.join("x.md"));
                },
                Err(Some("x.md")),
            ),
        ];
        for (why, setup, want) in rows {
            let tmp = tempfile::tempdir().expect("tempdir");
            let seat = seat_dir(tmp.path());
            setup(&seat);
            // An error is pinned up to the path as the OS displays it; the OS's own words follow.
            let want = want
                .map(|files| {
                    files
                        .into_iter()
                        .map(|(name, body)| (name.to_string(), body.to_string()))
                        .collect::<Vec<_>>()
                })
                .map_err(|entry| {
                    let named = entry.map_or(seat.clone(), |entry| seat.join(entry));
                    format!("config: read {}: ", named.display())
                });
            let got = load_layer_dir(&seat)
                .map(|layer| {
                    layer
                        .into_iter()
                        .map(|i| (i.name, i.body))
                        .collect::<Vec<_>>()
                })
                .map_err(|e| match (e.to_string(), &want) {
                    (msg, Err(prefix)) if msg.starts_with(prefix.as_str()) => prefix.clone(),
                    (msg, _) => msg,
                });
            assert_eq!(got, want, "{why}");
        }
    }

    #[test]
    fn seat_files_stay_outside_the_definition_pin_and_an_instruction_named_seat_is_read() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let rigger = crate::test_support::created_dir(tmp.path().join(RIGGER_DIR));
        crate::test_support::created_dir(rigger.join("agents"));
        std::fs::write(rigger.join(WORKFLOW_FILE), "dash: on\n").unwrap();
        let dir = tmp.path().to_str().unwrap();
        let before = definition_hash(dir, &[]).expect("hash before the seat files");
        let seat = crate::test_support::created_dir(seat_dir(tmp.path()));
        std::fs::write(seat.join("seat.md"), "Seat brief.\n").unwrap();
        std::fs::write(seat.join("10-a.md"), "Lanes.\n").unwrap();
        assert_eq!(
            definition_hash(dir, &[]).expect("hash after the seat files"),
            before,
            "seat files are outside the definition pin"
        );
        std::fs::write(
            instructions_dir(tmp.path()).join("seat.md"),
            "An instruction named seat.\n",
        )
        .unwrap();
        assert_eq!(
            load_instructions(tmp.path()).expect("load"),
            vec![Instruction {
                name: "seat".into(),
                body: "An instruction named seat.\n".into()
            }],
            "instructions/seat.md is an ordinary instruction, and the seat directory is not read"
        );
    }

    #[test]
    fn load_carries_the_operator_instructions_on_the_config() {
        fn copy_tree(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap() {
                let p = e.unwrap().path();
                let dest = to.join(p.file_name().unwrap());
                if p.is_dir() {
                    copy_tree(&p, &dest);
                } else {
                    std::fs::copy(&p, &dest).unwrap();
                }
            }
        }
        let tmp = tempfile::tempdir().expect("tempdir");
        copy_tree(
            Path::new("../../examples/demo/.rigger"),
            &tmp.path().join(".rigger"),
        );
        std::fs::write(
            instructions_dir(tmp.path()).join("10-house.md"),
            "House rule.",
        )
        .unwrap();
        let cfg = load(tmp.path().to_str().unwrap()).expect("the demo definition loads");
        assert_eq!(
            cfg.instructions,
            vec![Instruction {
                name: "10-house".into(),
                body: "House rule.".into()
            }]
        );
    }

    // ---- spec 18, unit 1: gating-persona verdict-line static lint ----

    /// A config whose default review panel gates on an adjudicator carrying `prompt`.
    fn config_with_default_adjudicator(prompt: &str) -> Config {
        let mut cfg = Config::default();
        cfg.agents
            .insert("adj".into(), agent_with_prompt("adj", prompt));
        cfg.workflow.defaults.review.adjudicator = "adj".into();
        cfg
    }

    /// The compliant twin of [`EMIT_ONLY`]: it still records reasoning via `rigger_emit` but
    /// ENDS ITS OUTPUT with the verdict line the integration gate actually reads.
    const RESULT_LINE: &str = "You are the Adjudicator. Weigh the lenses against the adversary \
        and decide. Record your reasoning via the rigger_emit tool as you go. End your output \
        with a single line: {\"verdict\":\"approve\"} to approve or {\"verdict\":\"reject\"} to \
        reject.";

    #[test]
    fn verdict_line_matcher_flags_emit_only_and_passes_a_result_line_prompt() {
        assert!(
            !puts_verdict_on_result_channel(EMIT_ONLY),
            "a persona that records the verdict ONLY via rigger_emit puts no verdict on the \
             result channel"
        );
        assert!(
            puts_verdict_on_result_channel(RESULT_LINE),
            "a persona that ends its output with the verdict line is compliant (even though it \
             also emits reasoning)"
        );
    }

    #[test]
    fn verdict_line_matcher_never_flags_a_prompt_that_puts_the_verdict_on_the_result() {
        // A standalone JSON example with no emit instruction near it is on the result channel.
        assert!(puts_verdict_on_result_channel(
            "Decide, then write {\"verdict\":\"approve\"} and stop."
        ));
        // A prompt with no verdict literal at all is not flagged: there is no literal to judge,
        // and the lint trades that false negative away to never false-positive a compliant one.
        assert!(puts_verdict_on_result_channel(
            "Adjudicate the unit and record your decision."
        ));
    }

    /// spec 18, unit 1 hard promise (Design L32 / done-when L111): the lint may have false
    /// NEGATIVES but never a false POSITIVE - a persona that DOES present the verdict as its
    /// output must never be flagged. This pins that promise against the exact class the
    /// heuristic used to break on: a COMPLIANT verdict-line clause that happens to use words
    /// outside the output whitelist, while an UNRELATED `rigger_emit` instruction sits in a
    /// neighbouring sentence (rigger's own communication discipline puts one in every gating
    /// persona). Each of these presents `{"verdict"...}` AS OUTPUT and must pass.
    #[test]
    fn verdict_line_lint_never_false_positives_a_compliant_but_non_whitelisted_persona() {
        // Every string below is emit-adjacent (a `rigger_emit` / emit instruction is nearby,
        // as the discipline requires) yet presents the verdict literal as its OUTPUT, using
        // vocabulary the fixed output whitelist does not contain (finish/answer/closing/write).
        let compliant = [
            "Emit your reasoning as you go via rigger_emit. Then write your verdict as the \
             closing JSON: {\"verdict\":\"approve\"}",
            "Your verdict is the JSON {\"verdict\":\"approve\"}; also emit a DecisionMade as you \
             go.",
            "Weigh the lenses, record notes via rigger_emit. Finish with the JSON \
             {\"verdict\":\"approve\"}.",
            "Record your reasoning via rigger_emit. Your closing JSON must be \
             {\"verdict\":\"approve\"}.",
            "Emit each decision via rigger_emit. Write {\"verdict\":\"approve\"} as the closing \
             token.",
            "Deliberate and emit your reasoning via rigger_emit. Your answer is \
             {\"verdict\":\"approve\"}.",
        ];
        for prompt in compliant {
            assert!(
                puts_verdict_on_result_channel(prompt),
                "a persona that presents the verdict AS OUTPUT must never be flagged, even when \
                 an emit instruction sits in a neighbouring sentence and the verdict clause \
                 avoids the output whitelist:\n{prompt}"
            );
        }
        // The stall this lint targets is unchanged: a verdict literal that is genuinely the
        // payload of an emit call in its OWN clause, with no output cue, stays flagged.
        assert!(
            !puts_verdict_on_result_channel(EMIT_ONLY),
            "a persona whose verdict literal is the rigger_emit payload in its own clause is \
             still the stall this lint refuses"
        );
    }

    /// Every `compliant` prompt puts its verdict on the result channel (`compliant_why`), and
    /// every `stalls` prompt - the teeth - does not (`stall_why`).
    fn assert_verdict_channel(
        compliant: &[&str],
        compliant_why: &str,
        stalls: &[&str],
        stall_why: &str,
    ) {
        for prompt in compliant {
            assert!(
                puts_verdict_on_result_channel(prompt),
                "{compliant_why}:\n{prompt}"
            );
        }
        for stall in stalls {
            assert!(
                !puts_verdict_on_result_channel(stall),
                "{stall_why}:\n{stall}"
            );
        }
    }

    crate::test_cases! {
        /// spec 18 unit 1's hard promise, pinned against the RESIDUAL false-positive class the
        /// prior fix left reachable (adj-u18-1 REJECT /
        /// adv-u18-1-residual-false-positive-same-clause-emit): an unrelated emit instruction
        /// sharing the SAME sentence as a verdict-output clause must NOT bind the literal. The
        /// earlier "any emit word in the clause" rule flagged these because an emit word
        /// (governing a DIFFERENT target - a DecisionMade, reasoning) sat in the clause with no
        /// whitelisted output cue; each nonetheless presents `{"verdict"...}` AS the verdict
        /// output and must PASS. None of these strings hit [`OUTPUT_CUES`], so they pin the
        /// emit-payload binding itself, not the whitelist. Compliance must NOT flip on clause
        /// order. Teeth preserved even IN-sentence: when the emit verb GENUINELY serializes the
        /// verdict as its `data` payload (not an unrelated target), it is still the stall -
        /// regardless of a determiner-`verdict` phrase, because the span to the literal carries
        /// the payload marker.
        verdict_line_lint_passes_an_unrelated_same_sentence_emit_before_a_verdict_output_clause:
            assert_verdict_channel(
                &[
                    // The exact string the adjudicator's directive named: an unrelated `emit a
                    // DecisionMade` instruction precedes a non-whitelisted verdict-output clause.
                    "You must emit a DecisionMade for each call and your verdict must be \
                     {\"verdict\":\"approve\"}.",
                    // Emit-clause first, verdict-output clause second, one sentence (no cue word).
                    "Emit each decision via rigger_emit, then your verdict is the JSON \
                     {\"verdict\":\"approve\"}.",
                    "Having emitted your reasoning, your verdict {\"verdict\":\"approve\"} governs.",
                    // The ORDER-FLIP of a previously-blessed string: verdict-first passed before;
                    // the emit-first reordering must pass too - compliance cannot flip on order.
                    "Also emit a DecisionMade as you go and your verdict is the JSON \
                     {\"verdict\":\"approve\"}.",
                    "Record each DecisionMade via rigger_emit as you go, and your verdict is \
                     {\"verdict\":\"approve\"}.",
                    "After you emit your DecisionMade events, your verdict is \
                     {\"verdict\":\"approve\"}.",
                    "Deliver two things: reasoning emitted via rigger_emit, and the verdict \
                     {\"verdict\":\"approve\"}.",
                ],
                "an unrelated emit instruction in the same sentence must not bind a verdict \
                 that is independently presented as output",
                &[
                    "Emit a note, then rigger_emit your verdict as data {\"verdict\":\"approve\"}.",
                    "Record notes and rigger_emit the verdict with data {\"verdict\":\"approve\"}.",
                ],
                "a verdict serialized as the emit `data` payload is still the stall",
            );
        /// spec 18 unit 1's hard promise, pinned against the PAYLOAD-SLOT residual
        /// false-positive class (adj-u18-1rr REJECT /
        /// adv-u18-1rr-residual-fp-defeats-your-verdict-escape): an explicit
        /// determiner-`verdict` presentation ("your verdict ... is {..}") is on the result
        /// channel even when a payload-slot noun sits in the span but does NOT abut the
        /// literal. The prior rule treated ANY payload-slot word in the span as defeating the
        /// presentation, so it flagged these clearly-compliant personas; only a payload word
        /// IMMEDIATELY abutting the literal ("as data {..}") marks it as the serialized emit
        /// data. None of these strings carries an output-cue word, and each shares its sentence
        /// with an unrelated emit instruction, so they pin the determiner-verdict escape against
        /// a payload noun in the span - not the output whitelist. Teeth: when the payload word
        /// IMMEDIATELY abuts the literal after an emit, the verdict IS the serialized emit data
        /// - still the stall, even behind a determiner-`verdict` phrase.
        verdict_line_lint_passes_a_determiner_verdict_when_a_payload_noun_sits_in_the_span:
            assert_verdict_channel(
                &[
                    // A dropped ambiguous common noun ("value"/"object") after the verdict subject.
                    "Emit each decision via rigger_emit and your verdict value is \
                     {\"verdict\":\"approve\"}.",
                    "Emit each decision via rigger_emit and your verdict object is \
                     {\"verdict\":\"approve\"}.",
                    // A KEPT emit-API token ("payload"/"data") that does NOT abut the literal -
                    // descriptive here, not the serialized argument, so the presentation stands.
                    "Emit each decision via rigger_emit and the verdict payload is \
                     {\"verdict\":\"approve\"}.",
                    "Record notes via rigger_emit as you go, and your verdict data is \
                     {\"verdict\":\"approve\"}.",
                ],
                "a determiner-verdict presentation is on the result channel even when a payload \
                 noun sits in its span but does not abut the literal",
                &[
                    "Emit a note, then rigger_emit your verdict as data {\"verdict\":\"approve\"}.",
                    "Record decisions, then rigger_emit the verdict payload \
                     {\"verdict\":\"approve\"}.",
                ],
                "a verdict literal a payload word directly introduces is the serialized emit \
                 data - still the stall",
            );
        /// spec 18 unit 1's hard promise, pinned against the UNRELATED-EMIT-EXAMPLE-BRACE
        /// false-positive class (adj-u18-1r3 REJECT, FP#1): an explicit determiner-`verdict`
        /// presentation ("your verdict is {..}") is on the result channel even when an
        /// UNRELATED emit-payload EXAMPLE brace ("... data {id} ...") shares its clause EARLIER,
        /// before the `verdict` word. The prior rule scanned EVERY brace in the clause, so a
        /// different literal's `data {id}` example short-circuited the determiner-verdict escape
        /// to a false flag - it fired on the EXACT wording rigger's own communication
        /// discipline mandates of every gating persona. The fix scopes the emit-payload test to
        /// the SPAN from the `verdict` word to the trailing literal, so an example brace before
        /// the presentation no longer defeats it. None of these strings carries an output cue,
        /// and each shares its sentence with a genuine `rigger_emit ... data {id}` example.
        /// Teeth preserved: when the payload word abuts the TRAILING verdict literal itself (in
        /// the presentation span), it IS the serialized emit data - still the stall, even behind
        /// a determiner-`verdict` phrase and even with an unrelated example brace elsewhere.
        verdict_line_lint_passes_a_determiner_verdict_when_an_unrelated_emit_example_brace_precedes_it:
            assert_verdict_channel(
                &[
                    // A/B delta of the reject: only difference from a passing twin is an inline
                    // `data {id}` example after the emit token; the escape must survive it.
                    "Record each decision via rigger_emit with data {id}, and your verdict is \
                     {\"verdict\":\"approve\"}.",
                    // The A-side twin (no example brace) - a control that must also pass.
                    "Record each decision via rigger_emit with a DecisionMade payload, and your \
                     verdict is {\"verdict\":\"approve\"}.",
                    // The EXACT rigger DecisionMade-discipline wording mandated of every gating
                    // persona: an emit-payload example `data {id,summary}` precedes the
                    // determiner-verdict presentation.
                    "Record every decision via rigger_emit with type DecisionMade and data \
                     {id,summary}, then your verdict is {\"verdict\":\"approve\"}.",
                    // The example brace can even be a `{id}` immediately after `rigger_emit`;
                    // still unrelated to the trailing determiner-verdict literal.
                    "Emit each decision as rigger_emit {id}, and your verdict is \
                     {\"verdict\":\"approve\"}.",
                ],
                "an unrelated emit-payload EXAMPLE brace earlier in the clause must not defeat a \
                 determiner-verdict presentation of the trailing literal",
                &[
                    "Record notes via rigger_emit {id}, then rigger_emit your verdict as data \
                     {\"verdict\":\"approve\"}.",
                    "Emit a note with data {id}, then rigger_emit the verdict with data \
                     {\"verdict\":\"approve\"}.",
                ],
                "a verdict literal a payload word directly introduces IN the presentation span \
                 is the serialized emit data - still the stall",
            );
    }

    /// spec 18 unit 1 residual class (adj-u18-1rr): a natural output verb OUTSIDE the fixed output
    /// whitelist ("report"/"deliver"/"send"), whose object is a dropped ambiguous common noun
    /// ("the value {..}"/"the object {..}"), presents the verdict as output and must PASS. Each
    /// string reaches the final emit-payload test (signal d: an emit instruction in the clause, no
    /// output cue, no determiner-verdict) and passes ONLY because the literal is NOT the serialized
    /// emit data. This pins the `literal_is_emit_payload == false` direction directly (mutation gap
    /// adv/sdet-u18-1r-emit-payload-narrowing-unpinned): forcing it TRUE turns every line RED.
    #[test]
    fn verdict_line_lint_passes_a_natural_output_verb_only_via_the_literal_not_being_emit_payload()
    {
        let compliant = [
            "Emit your reasoning via rigger_emit, then report the value {\"verdict\":\"approve\"}.",
            "Emit your reasoning via rigger_emit, then deliver the object {\"verdict\":\"approve\"}.",
            "Emit your reasoning via rigger_emit, then send the value {\"verdict\":\"approve\"}.",
            // A KEPT emit-API token ("data") in the clause but not abutting the literal.
            "Emit your reasoning as structured data via rigger_emit, then {\"verdict\":\"approve\"}.",
        ];
        for prompt in compliant {
            assert!(
                puts_verdict_on_result_channel(prompt),
                "a natural output verb outside the whitelist, whose object is not an emit \
                 payload-slot word abutting the literal, presents the verdict as output - it must \
                 PASS:\n{prompt}"
            );
        }
    }

    /// Direct pin on the emit-payload recognizer (mutation gap adv/sdet-u18-1r-emit-payload-
    /// narrowing-unpinned): the literal is the serialized emit data ONLY when a payload-slot word
    /// (or the emit verb) IMMEDIATELY abuts it, never when a payload noun sits earlier in the
    /// clause. This pins BOTH directions - mutating `literal_is_emit_payload` to a constant turns
    /// one arm RED. The argument is the lowercased introducing clause, which ends at the `{` of the
    /// literal (see [`introducing_clause`]).
    #[test]
    fn literal_is_emit_payload_binds_only_an_abutting_payload_or_emit_word() {
        // Abutting payload word after an emit -> genuinely the serialized emit data.
        assert!(literal_is_emit_payload(
            "record notes and rigger_emit the verdict with data {"
        ));
        // Bare emit abutting the literal -> the emit verb directly introduces it.
        assert!(literal_is_emit_payload("record notes, then rigger_emit {"));
        // Payload word present but NOT abutting the literal ("value is {") -> not the emit data.
        assert!(!literal_is_emit_payload(
            "emit each decision via rigger_emit and your verdict value is {"
        ));
        // A dropped common noun abutting the literal -> not a payload slot at all.
        assert!(!literal_is_emit_payload(
            "emit your reasoning via rigger_emit, then report the value {"
        ));
        // No emit instruction in the clause -> never the emit data, even with an abutting payload.
        assert!(!literal_is_emit_payload("here is the data {"));

        // Alternation continuation: the trailing literal abuts a connective (`or`) but an earlier
        // `{"verdict"` sibling IS payload-bound (`data {"verdict":"approve"}`), so it is the emit's
        // other serialized alternative - still the payload. This pins
        // `trailing_literal_is_payload_alternation`: neutralizing it turns the EMIT_ONLY alternation
        // GREEN (a false negative the reject demanded stay FLAGGED).
        assert!(literal_is_emit_payload(
            "rigger_emit with data {\"verdict\":\"approve\"} to approve or {"
        ));
        // But a connective-joined trailing literal whose earlier sibling is an UNRELATED example
        // brace (`data {id}`, not a `{"verdict"` literal) is NOT an alternation - biases to PASS.
        assert!(!literal_is_emit_payload("rigger_emit with data {id} or {"));
        // A connective with no payload-bound `{"verdict"` sibling at all is not an alternation.
        assert!(!literal_is_emit_payload(
            "emit each decision via rigger_emit, then finish with a or {"
        ));
    }

    #[test]
    fn lint_hard_errors_on_an_emit_only_gating_adjudicator_naming_the_fix() {
        let cfg = config_with_default_adjudicator(EMIT_ONLY);
        let msg = lint_gating_verdict_lines(&cfg).unwrap_err().to_string();
        assert!(msg.contains("\"adj\""), "names the offending agent: {msg}");
        assert!(
            msg.contains("gating role") && msg.contains("verdict line"),
            "names the defect: {msg}"
        );
        assert!(
            msg.contains("rigger_emit will never gate"),
            "names why an emit-only verdict never gates: {msg}"
        );
    }

    #[test]
    fn lint_passes_a_gating_adjudicator_that_ends_with_the_verdict_line() {
        let cfg = config_with_default_adjudicator(RESULT_LINE);
        assert!(lint_gating_verdict_lines(&cfg).is_ok());
    }

    #[test]
    fn the_verdict_line_lint_ignores_non_gating_roles() {
        // Only the adjudicator's result-channel verdict gates integration; an emit-only lens or
        // adversary is not a gating role, so the lint leaves it alone.
        let mut cfg = Config::default();
        cfg.agents
            .insert("adj".into(), agent_with_prompt("adj", RESULT_LINE));
        cfg.agents
            .insert("adv".into(), agent_with_prompt("adv", EMIT_ONLY));
        cfg.agents
            .insert("lens".into(), agent_with_prompt("lens", EMIT_ONLY));
        cfg.workflow.defaults.review.adjudicator = "adj".into();
        cfg.workflow.defaults.review.adversary = "adv".into();
        cfg.workflow.defaults.review.lenses = vec!["lens".into()];
        assert!(
            lint_gating_verdict_lines(&cfg).is_ok(),
            "a compliant adjudicator passes even when the adversary/lens personas are emit-only"
        );
    }

    #[test]
    fn the_verdict_line_lint_reaches_the_light_tier_adjudicator() {
        let mut cfg = Config::default();
        cfg.agents
            .insert("full".into(), agent_with_prompt("full", RESULT_LINE));
        cfg.agents
            .insert("light".into(), agent_with_prompt("light", EMIT_ONLY));
        cfg.workflow.defaults.review.adjudicator = "full".into();
        let mut depth = ReviewDepth::default();
        depth.light.adjudicator = "light".into();
        cfg.workflow.defaults.review.tiers = Some(Box::new(depth));
        let msg = lint_gating_verdict_lines(&cfg).unwrap_err().to_string();
        assert!(
            msg.contains("\"light\""),
            "the light-tier adjudicator is a gating role too: {msg}"
        );
    }

    #[test]
    fn the_verdict_line_lint_reaches_a_standalone_stage_adjudicator_that_is_not_a_critique_gate() {
        // A stage's own `adjudicator` renders a gating verdict, so its persona is linted like a
        // review-panel adjudicator. This stage is NOT the conductor-injected plan-critique gate
        // (there is no producer stage for it to `needs`, and `build_dag_critique_prompt` only
        // injects the verdict line for that gate), so its persona must carry the verdict line
        // itself and an emit-only one is flagged. The excluded critique-gate case is pinned
        // separately by `the_verdict_line_lint_excludes_the_conductor_injected_plan_critique_gate`.
        let mut cfg = Config::default();
        cfg.agents
            .insert("critic".into(), agent_with_prompt("critic", EMIT_ONLY));
        let st = Stage {
            adjudicator: "critic".into(),
            ..Default::default()
        };
        cfg.workflow.stages.insert("decision-gate".into(), st);
        let msg = lint_gating_verdict_lines(&cfg).unwrap_err().to_string();
        assert!(
            msg.contains("\"critic\""),
            "a standalone stage adjudicator that is not the injected critique gate is linted: {msg}"
        );
    }

    /// spec 18 unit 1's hard promise, pinned against the PLAN-CRITIQUE false-positive class
    /// (adj-u18-1r3 REJECT, FP#2): the conductor builds the plan-critique / DAG-critique gate
    /// adjudicator's prompt via `build_dag_critique_prompt`, which ALWAYS appends the result-channel
    /// verdict line ("Render your final verdict as a JSON line: {..}"). So that gate's persona need
    /// NOT carry the verdict line, and linting an emit-only DAG-critique adjudicator is a false
    /// positive that would REFUSE a legitimate run (unit 2 escalates the lint to a run-start
    /// refusal). `gating_agent_ids` excludes the critique-gate stage's standalone adjudicator; the
    /// per-unit review adjudicator (whose `build_prompt` injects nothing) stays linted.
    #[test]
    fn the_verdict_line_lint_excludes_the_conductor_injected_plan_critique_gate() {
        // A DEDICATED emit-only DAG-critique adjudicator, used ONLY at the plan-critique gate: the
        // conductor injects its verdict line, so it must NOT be flagged.
        let mut cfg = Config::default();
        cfg.agents
            .insert("planner".into(), agent_with_prompt("planner", RESULT_LINE));
        cfg.agents.insert(
            "dag-critic".into(),
            agent_with_prompt("dag-critic", EMIT_ONLY),
        );
        cfg.agents
            .insert("adj".into(), agent_with_prompt("adj", RESULT_LINE));
        // The producer stage (a planner that `produces` a DAG).
        let plan = Stage {
            agent: "planner".into(),
            produces: "dag".into(),
            ..Default::default()
        };
        cfg.workflow.stages.insert("plan".into(), plan);
        // The plan-critique gate: review-only (no `agent`), carries an adjudicator, needs the
        // producer - exactly `conductor::critique_gate_name`'s recognition.
        let gate = Stage {
            adjudicator: "dag-critic".into(),
            needs: vec!["plan".into()],
            ..Default::default()
        };
        cfg.workflow.stages.insert("plan-critique".into(), gate);
        // A compliant per-unit review adjudicator so the config is otherwise clean.
        cfg.workflow.defaults.review.adjudicator = "adj".into();
        assert!(
            lint_gating_verdict_lines(&cfg).is_ok(),
            "the conductor-injected plan-critique gate adjudicator must not be flagged for an \
             emit-only persona: {:?}",
            lint_gating_verdict_lines(&cfg)
        );

        // But if that SAME emit-only persona ALSO serves the per-unit review adjudicator (whose
        // build_prompt injects no verdict line), it is a real stall and stays flagged - the
        // exclusion is scoped to the critique-gate role, not the agent id everywhere.
        let mut cfg2 = cfg.clone();
        cfg2.workflow.defaults.review.adjudicator = "dag-critic".into();
        let msg = lint_gating_verdict_lines(&cfg2).unwrap_err().to_string();
        assert!(
            msg.contains("\"dag-critic\""),
            "an emit-only adjudicator that also gates per-unit review (build_prompt injects \
             nothing) is still flagged: {msg}"
        );
    }

    #[test]
    fn the_verdict_line_lint_reaches_a_stage_review_override_adjudicator() {
        // A per-stage `review:` override names its OWN adjudicator, a gating role spec 18
        // enumerates; the lint reaches it through `st.review.gating_agent_ids()`. This pins the
        // stage-review collection line directly (the standalone-adjudicator test above exercises a
        // different field), so dropping it can no longer ship green.
        let mut cfg = Config::default();
        cfg.agents
            .insert("sjudge".into(), agent_with_prompt("sjudge", EMIT_ONLY));
        let mut st = Stage::default();
        st.review.adjudicator = "sjudge".into();
        cfg.workflow.stages.insert("implement".into(), st);
        let msg = lint_gating_verdict_lines(&cfg).unwrap_err().to_string();
        assert!(
            msg.contains("\"sjudge\""),
            "a stage review-override adjudicator is a gating role too: {msg}"
        );
    }

    #[test]
    fn parses_agent_frontmatter_and_body() {
        let b = b"---\nid: builder\nmodel: sonnet\ntools: [Read, Edit]\n---\nYou are a builder.\n";
        let a = parse_agent(b).unwrap();
        assert_eq!(a.id, "builder");
        assert_eq!(a.model, "sonnet");
        assert_eq!(a.tools, ["Read", "Edit"]);
        assert_eq!(a.prompt, "You are a builder.");
    }

    #[test]
    fn rejects_missing_frontmatter() {
        assert!(parse_agent(b"no frontmatter here").is_err());
    }

    /// Spec 102, criterion 3 (AN UNKNOWN KEY IS NAMED) scopes "every config level" to the
    /// internal `workflow.yml` schema tree - `AgentDef` deliberately stays permissive of an
    /// unmodeled frontmatter field, since `rigger setup --agents` imports whole foreign
    /// agent collections (the Claude Code / agency-agents shape) carrying fields Rigger
    /// never models at all (`description`, ...). A regression guard: this must keep
    /// parsing, not start rejecting `description` the way a `workflow.yml` field would.
    #[test]
    fn parse_agent_tolerates_an_unmodeled_frontmatter_key() {
        let b = b"---\nid: researcher\ndescription: digs up prior art\n---\nBody.\n";
        let a = parse_agent(b).expect(
            "AgentDef must stay permissive of unmodeled frontmatter fields (foreign agent \
             collections import through this same parse)",
        );
        assert_eq!(a.id, "researcher");
    }

    /// Spec 102's amended Design (THE DOTTED PATH IS TRACKED STRUCTURALLY) names the config
    /// parse sites as "the workflow file and the agent frontmatter": `parse_agent` is wired
    /// through the SAME [`crate::config::parse_yaml_naming_unknown_keys`] as `load_workflow`,
    /// not a second, independently-maintained `yaml_serde::from_str` call. `AgentDef` stays
    /// permissive of unknown keys (the test above), so this cannot pin an unknown-key
    /// rejection here - it pins the OTHER half of the Design clause instead: a genuine parse
    /// error (a type mismatch) still surfaces `yaml_serde`'s own message unchanged, proving
    /// the shared function's passthrough branch, not a divergent one, is what runs here.
    #[test]
    fn parse_agent_routes_a_type_mismatch_through_the_shared_structural_parser() {
        let b = b"---\nid: builder\nrecurse: not-a-bool\n---\nBody.\n";
        let raw = yaml_serde::from_str::<AgentDef>("id: builder\nrecurse: not-a-bool\n")
            .expect_err("must fail to parse")
            .to_string();
        let msg = parse_agent(b).expect_err("a bool field given a string must fail to parse");
        assert!(
            msg.to_string().contains(&raw),
            "a genuine type mismatch in agent frontmatter must still surface yaml_serde's own \
             message unchanged, exactly as the shared parser's passthrough branch does for \
             workflow.yml: {msg}"
        );
    }

    /// The structural parser (spec 102, criterion 3): [`serde_path_to_error`] tracks the
    /// dotted path from the ACTUAL field/key accesses the deserializer performs, so
    /// [`parse_yaml_naming_unknown_keys`] never has to search the rendered error text for
    /// it. A nested violation names `parent.field`; a root-level violation (no parent
    /// path) names the bare field; anything that is not this error shape (a type mismatch
    /// here) passes through with `yaml_serde`'s own message unchanged.
    #[test]
    fn parse_yaml_naming_unknown_keys_recomposes_the_nested_path_and_passes_through_other_errors() {
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Inner {
            #[serde(default)]
            #[allow(dead_code)]
            known: String,
        }
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Outer {
            #[serde(default)]
            #[allow(dead_code)]
            inner: Inner,
        }

        let nested_err =
            crate::config::parse_yaml_naming_unknown_keys::<Outer>("inner:\n  knwon: x\n")
                .expect_err("must fail to parse");
        assert_eq!(
            nested_err, "inner.knwon: unknown key, expected `known` at line 2 column 3",
            "a nested unknown field recomposes the tracked path and the leaf field name into \
             one dotted token"
        );

        let root_err = crate::config::parse_yaml_naming_unknown_keys::<Outer>("bogus: 1\n")
            .expect_err("must fail to parse");
        assert_eq!(
            root_err, "bogus: unknown key, expected `inner`",
            "a root-level unknown field (no parent path) names the bare field"
        );

        #[derive(Debug, serde::Deserialize)]
        #[allow(dead_code)]
        struct TypeMismatch {
            n: u32,
        }
        let raw_type_err = yaml_serde::from_str::<TypeMismatch>("n: not-a-number\n")
            .expect_err("must fail to parse")
            .to_string();
        let type_err =
            crate::config::parse_yaml_naming_unknown_keys::<TypeMismatch>("n: not-a-number\n")
                .expect_err("must fail to parse");
        assert_eq!(
            type_err, raw_type_err,
            "a non-unknown-field error (a type mismatch here) passes through unchanged"
        );

        // adv-u102c3-dotted-unknown-key-corrupts-type-mismatch-errors: a type mismatch whose
        // own invalid-value TEXT happens to echo the unknown-field marker wording must still
        // pass through with yaml_serde's raw message, never be corrupted into a fabricated
        // unknown-key report. The structural path for this input is the KNOWN field `n`, not
        // an unknown one, so the exact-prefix check below never even considers the marker text
        // the value happens to contain.
        let body = "n: unknown field `evil`, expected `n`\n";
        let raw_embedded_err = yaml_serde::from_str::<TypeMismatch>(body)
            .expect_err("must fail to parse")
            .to_string();
        let type_err_with_embedded_marker =
            crate::config::parse_yaml_naming_unknown_keys::<TypeMismatch>(body)
                .expect_err("must fail to parse");
        assert_eq!(
            type_err_with_embedded_marker, raw_embedded_err,
            "a type-mismatch error whose own invalid-value text echoes the unknown-field \
             marker wording must still pass through unchanged, never be mistaken for a real \
             unknown-key violation"
        );

        // adv-u102c3-dotted-unknown-key-truncates-backtick-in-key-name: an unknown field whose
        // own name contains a backtick must be named in full - the tracker captures the exact
        // key text it read, never a text-search substring of it.
        let backtick_field_err =
            crate::config::parse_yaml_naming_unknown_keys::<Outer>("weird`field: 1\n")
                .expect_err("must fail to parse");
        assert_eq!(
            backtick_field_err, "weird`field: unknown key, expected `inner`",
            "a field name that itself contains a backtick is named in full"
        );

        // adv-u102c3-r2-terminator-embedded-in-field-name-still-truncates: an unknown field
        // whose own name contains the exact backtick-comma-space run `serde`'s own trailer
        // uses defeated a text search anchored on that run. The tracker never searches the
        // rendered trailer at all, so this is named in full regardless.
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ManyFields {
            #[serde(default)]
            #[allow(dead_code)]
            a: String,
            #[serde(default)]
            #[allow(dead_code)]
            b: String,
            #[serde(default)]
            #[allow(dead_code)]
            c: String,
        }
        let terminator_embedded_err =
            crate::config::parse_yaml_naming_unknown_keys::<ManyFields>("\"z`, y\": 1\n")
                .expect_err("must fail to parse");
        assert_eq!(
            terminator_embedded_err, "z`, y: unknown key, expected one of `a`, `b`, `c`",
            "a field name that itself embeds the backtick-comma-space terminator is recovered \
             in full: {terminator_embedded_err}"
        );

        // A field name that embeds the marker text itself, at the document root, must not
        // confuse the path/marker recovery into inventing a bogus non-root path.
        let marker_embedded_at_root_err =
            crate::config::parse_yaml_naming_unknown_keys::<ManyFields>(
                "\"evil: unknown field `x\": 1\n",
            )
            .expect_err("must fail to parse");
        assert_eq!(
            marker_embedded_at_root_err,
            "evil: unknown field `x: unknown key, expected one of `a`, `b`, `c`",
            "a root-level field name that embeds marker-shaped text is still named in full, \
             not mistaken for a nested path: {marker_embedded_at_root_err}"
        );

        // op-102-c3-dotted-path-structural-tracker: the case that DEFEATED every text-search
        // round (an unknown key whose own name echoes the reformatter's own path/marker
        // boundary, genuinely ambiguous to any scan) is no longer ambiguous at all once the
        // path comes from the tracker: the final segment IS the literal key that was read,
        // regardless of what text it contains.
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct BoundaryOuter {
            #[serde(default)]
            #[allow(dead_code)]
            inner: ManyFields,
        }
        let boundary_echoing_err = crate::config::parse_yaml_naming_unknown_keys::<BoundaryOuter>(
            "inner:\n  \"a: unknown field `b\": 1\n",
        )
        .expect_err("must fail to parse");
        assert_eq!(
            boundary_echoing_err, "inner.a: unknown field `b: unknown key, expected one of `a`, `b`, `c` at line 2 column 3",
            "a key that echoes the reformatter's own path/marker boundary text is still named \
             in full, structurally, never declined: {boundary_echoing_err}"
        );
    }

    /// A `deny_unknown_fields` stage probe with one known `agent` field, keyed by name under a
    /// `stages:` map ([`WithStages`]) - the shape where a stage name's own text lands in the
    /// reported path as a MAP KEY, not a struct field name.
    #[derive(Debug, Default, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ProbeStage {
        #[serde(default)]
        #[allow(dead_code)]
        agent: String,
    }

    #[derive(Debug, Default, serde::Deserialize)]
    struct WithStages {
        #[serde(default)]
        #[allow(dead_code)]
        stages: BTreeMap<String, ProbeStage>,
    }

    /// The rendered error of parsing `yaml` into `T`, which must fail.
    fn unknown_key_err<T: serde::de::DeserializeOwned + std::fmt::Debug>(yaml: &str) -> String {
        crate::config::parse_yaml_naming_unknown_keys::<T>(yaml).expect_err("must fail to parse")
    }

    /// Two cases where the offending key or a path segment is sourced from arbitrary
    /// operator-writable YAML text (a MAP KEY, unlike a plain struct field name) that echoes
    /// text a naive path/marker split would anchor on - the tracker composes the path from
    /// the actual map-key accesses instead, so both are recovered correctly with no split at
    /// all:
    /// - sdet-u102c3-colon-in-map-key-path-defeats-reformat: a `stages:` map key carrying its
    ///   own `": "`.
    /// - the round-3 case that made every text-search reformatter decline to guess (spec 102
    ///   Design amendment, THE DOTTED PATH IS TRACKED STRUCTURALLY): an unknown key literally
    ///   named `` `z: unknown field `y` `` under `defaults:`-shaped nesting, which makes the
    ///   marker text appear twice in the rendered message.
    #[test]
    fn parse_yaml_naming_unknown_keys_recomposes_paths_through_colon_and_marker_bearing_map_keys() {
        let map_key_err = unknown_key_err::<WithStages>("stages:\n  \"foo: bar\":\n    gatez: x\n");
        assert_eq!(
            map_key_err, "stages.foo: bar.gatez: unknown key, expected `agent` at line 3 column 5",
            "a map-key path segment containing its own ': ' is recovered in full: {map_key_err}"
        );

        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Defaults {
            #[serde(default)]
            #[allow(dead_code)]
            autonomy: String,
        }
        #[derive(Debug, Default, serde::Deserialize)]
        struct Workflow {
            #[serde(default)]
            #[allow(dead_code)]
            defaults: Defaults,
        }
        let boundary_err = unknown_key_err::<Workflow>("defaults:\n  \"z: unknown field `y\": 1\n");
        assert_eq!(
            boundary_err,
            "defaults.z: unknown field `y: unknown key, expected `autonomy` at line 2 column 3",
            "the dotted path is named even when the key itself echoes the path/marker \
             boundary text: {boundary_err}"
        );
    }

    /// adj-u102c3-r4-verdict-reject-path-composition-bugs /
    /// sdet-u102c3-r4-seq-index-in-parent-defeats-classification: round 4's `parent` was
    /// built with an unconditional `.join(".")` over pre-stringified segments, which puts a
    /// `.` before a `Segment::Seq` index - `yaml_serde`'s own rendering (and the tracker's
    /// own `Path::Display` for the FULL path, already relied on one line above) never does.
    /// An unknown field inside a `Vec<T>` element therefore made `expected_prefix` diverge
    /// from `inner_msg`, so the classification's `starts_with` check silently failed for a
    /// GENUINE unknown-key violation and the function fell through to the raw message - on
    /// production schema (`defaults.failure_rules: Vec<FailureRuleDef>`), with an ordinary
    /// typo, no adversarial input at all.
    #[test]
    fn parse_yaml_naming_unknown_keys_recomposes_the_path_past_a_seq_index() {
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Elem {
            #[serde(default)]
            #[allow(dead_code)]
            known: u32,
        }
        #[derive(Debug, Default, serde::Deserialize)]
        struct WithSeq {
            #[serde(default)]
            #[allow(dead_code)]
            items: Vec<Elem>,
        }
        let seq_err = crate::config::parse_yaml_naming_unknown_keys::<WithSeq>(
            "items:\n  - known: 1\n  - bogus: 2\n",
        )
        .expect_err("must fail to parse");
        assert_eq!(
            seq_err, "items[1].bogus: unknown key, expected `known` at line 3 column 5",
            "an unknown field inside a Vec<T> element names the dotted path with NO \
             separator before the [N] index, matching yaml_serde's own rendering: {seq_err}"
        );
    }

    /// sdet-u102c3-r4-dot-in-map-key-recomposes-ambiguous-path: an unescaped join makes a
    /// map key that literally contains "." (a stage name, e.g. - already legal, no
    /// character restriction) recompose into a dotted path structurally indistinguishable
    /// from genuine nesting: a stage "foo.bar" with a plain unknown field, and a stage "foo"
    /// with a nested substructure "bar" holding the SAME unknown field, would both render
    /// the byte-identical "stages.foo.bar.<field>" text under an unconditional join.
    /// Backslash-escaping a literal "." (and the escape character itself) inside a
    /// Map/Enum key's own text resolves that: only an UN-escaped "." is ever a real
    /// separator, so the two cases below are now textually distinct.
    #[test]
    fn parse_yaml_naming_unknown_keys_escapes_a_literal_dot_inside_a_map_key() {
        let dotted_key_err =
            unknown_key_err::<WithStages>("stages:\n  \"foo.bar\":\n    bogus_field: 1\n");
        assert_eq!(
            dotted_key_err,
            "stages.foo\\.bar.bogus_field: unknown key, expected `agent` at line 3 column 5",
            "a literal '.' inside a single map key is backslash-escaped so it cannot read as \
             a separator between two segments: {dotted_key_err}"
        );

        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Nested {
            #[serde(default)]
            #[allow(dead_code)]
            known: String,
        }
        #[derive(Debug, Default, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StageWithNested {
            #[serde(default)]
            #[allow(dead_code)]
            bar: Nested,
        }
        #[derive(Debug, Default, serde::Deserialize)]
        struct WithNestedStages {
            #[serde(default)]
            #[allow(dead_code)]
            stages: BTreeMap<String, StageWithNested>,
        }
        let genuinely_nested_err = unknown_key_err::<WithNestedStages>(
            "stages:\n  foo:\n    bar:\n      bogus_field: 1\n",
        );
        assert_eq!(
            genuinely_nested_err,
            "stages.foo.bar.bogus_field: unknown key, expected `known` at line 4 column 7",
            "true nesting (a stage \"foo\" containing substructure \"bar\") has no embedded \
             dot to escape, so it stays plain-dotted: {genuinely_nested_err}"
        );
        assert_ne!(
            dotted_key_err, genuinely_nested_err,
            "a stage literally named 'foo.bar' must render differently from a stage 'foo' \
             nested under 'bar' - an unconditional join made these byte-identical"
        );
    }

    #[test]
    fn model_ladder_parses_from_frontmatter() {
        // Agent frontmatter accepts a `model_ladder` list (spec 10 unit 4): the cheap-first
        // cascade the agent escalates through under remediation.
        let b = b"---\nid: worker\nmodel_ladder: [haiku, sonnet, opus]\n---\nImplement.\n";
        let a = parse_agent(b).unwrap();
        assert_eq!(a.id, "worker");
        assert_eq!(a.model_ladder, ["haiku", "sonnet", "opus"]);
        // Absent a `model:` line, the single-model field stays empty (the ladder is authority).
        assert_eq!(a.model, "");
    }

    #[test]
    fn model_for_attempt_advances_one_rung_per_attempt_and_clamps_at_the_last() {
        // A unit's first attempt resolves the first rung and each remediation attempt advances
        // one rung, CLAMPED at the last once exhausted (spec 10 unit 4).
        let a = AgentDef {
            id: "worker".into(),
            model_ladder: vec!["haiku".into(), "sonnet".into(), "opus".into()],
            ..Default::default()
        };
        assert_eq!(a.model_for_attempt(0), "haiku", "attempt 0 -> rung 0");
        assert_eq!(a.model_for_attempt(1), "sonnet", "attempt 1 -> rung 1");
        assert_eq!(a.model_for_attempt(2), "opus", "attempt 2 -> rung 2 (last)");
        assert_eq!(
            a.model_for_attempt(3),
            "opus",
            "past the end clamps at the last rung"
        );
        assert_eq!(
            a.model_for_attempt(99),
            "opus",
            "far past the end still clamps"
        );
    }

    #[test]
    fn a_single_model_is_a_one_rung_ladder_used_on_every_attempt() {
        // With no ladder, the single `model` alias is returned on every attempt - so an agent
        // that only sets `model` behaves EXACTLY as before the cascade existed (back-compat).
        let one = AgentDef {
            id: "worker".into(),
            model: "sonnet".into(),
            ..Default::default()
        };
        for attempt in [0, 1, 5, 42] {
            assert_eq!(
                one.model_for_attempt(attempt),
                "sonnet",
                "a lone model: does not ladder - attempt {attempt} still resolves it"
            );
        }
        // Neither declared: empty (the driver's default model is inherited), on every attempt.
        let none = AgentDef {
            id: "worker".into(),
            ..Default::default()
        };
        assert_eq!(none.model_for_attempt(0), "");
        assert_eq!(none.model_for_attempt(3), "");
    }

    #[test]
    fn a_declared_ladder_takes_precedence_over_a_lone_model() {
        // When both are set the ladder is authority and `model` is ignored, so the resolved
        // rung is never silently overridden by the shorthand field.
        let a = AgentDef {
            id: "worker".into(),
            model: "haiku".into(),
            model_ladder: vec!["sonnet".into(), "opus".into()],
            ..Default::default()
        };
        assert_eq!(a.model_for_attempt(0), "sonnet");
        assert_eq!(a.model_for_attempt(1), "opus");
    }

    #[test]
    fn parses_agent_max_wall_clock_and_defaults_to_none_when_absent() {
        let with = parse_agent(b"---\nid: slow\nmax_wall_clock: 1800\n---\nbody\n").unwrap();
        assert_eq!(
            with.max_wall_clock,
            Some(1800),
            "an explicit per-role max_wall_clock parses through"
        );
        let without = parse_agent(b"---\nid: plain\n---\nbody\n").unwrap();
        assert_eq!(
            without.max_wall_clock, None,
            "an absent max_wall_clock is None (inherits the workflow default)"
        );
    }

    /// Parsing `yaml` as a [`Workflow`] yields `expected` for the `field` it reads.
    fn assert_parsed<T: PartialEq + std::fmt::Debug>(
        yaml: &str,
        field: impl Fn(&Workflow) -> T,
        expected: T,
        why: &str,
    ) {
        let wf: Workflow = yaml_serde::from_str(yaml).unwrap();
        assert_eq!(field(&wf), expected, "{why}");
    }

    crate::test_cases! {
        defaults_max_wall_clock_parses_and_is_zero_when_absent: {
            assert_parsed(
                "defaults:\n  max_wall_clock: 600\n",
                |w| w.defaults.max_wall_clock,
                600,
                "an explicit defaults.max_wall_clock parses through",
            );
            assert_parsed(
                "{}",
                |w| w.defaults.max_wall_clock,
                0,
                "an absent default is 0 (unbounded - liveness timeouts are opt-in)",
            );
        };
        /// The remediation-depth knob parses from `defaults.max_retries` and is 0 when omitted
        /// - the sentinel the conductor reads as "fall back to the historical default of 3", so
        /// an un-set workflow is exactly back-compatible.
        max_retries_parses_from_defaults_and_defaults_to_zero_when_absent: {
            assert_parsed(
                "defaults:\n  max_retries: 6\n",
                |w| w.defaults.max_retries,
                6,
                "an explicit defaults.max_retries must parse through",
            );
            assert_parsed(
                "defaults:\n  speculation_width: 2\n",
                |w| w.defaults.max_retries,
                0,
                "an absent defaults.max_retries must default to 0 (the fall-back-to-3 sentinel)",
            );
        };
        /// Spec 138 THE AGE BOUND: `defaults.obligation_age_bound` parses as integer seconds and
        /// is 0 when absent, and `obligations::bound` reads absent and 0 as no bound and `n` as
        /// `n` seconds.
        obligation_age_bound_parses_and_bound_reads_absent_and_zero_as_no_bound: {
            // (the case, the workflow YAML, the parsed key, the bound)
            let cases = [
                ("an absent key", "{}", 0, None),
                ("0", "defaults:\n  obligation_age_bound: 0\n", 0, None),
                (
                    "1",
                    "defaults:\n  obligation_age_bound: 1\n",
                    1,
                    Some(std::time::Duration::from_secs(1)),
                ),
                (
                    "3600",
                    "defaults:\n  obligation_age_bound: 3600\n",
                    3600,
                    Some(std::time::Duration::from_secs(3600)),
                ),
            ];
            for (case, yaml, key, bound) in cases {
                assert_parsed(
                    yaml,
                    |w| {
                        (
                            w.defaults.obligation_age_bound,
                            rigger_domain::obligations::bound(&w.defaults),
                        )
                    },
                    (key, bound),
                    case,
                );
            }
        };
        /// `build.wrapper` / `build.cache_dir` are retired keys no run reads, kept as fields so a
        /// workflow still carrying them parses and `Config::validate` refuses a non-empty value
        /// naming the line to delete. An omitted `build:` section (the common case)
        /// parses to the defaults - empty wrapper, empty cache_dir - and an explicit value parses
        /// through.
        build_config_parses_wrapper_and_cache_dir_and_defaults_when_omitted: {
            let wrapper_and_cache =
                |w: &Workflow| (w.build.wrapper.clone(), w.build.cache_dir.clone());
            assert_parsed(
                "{}",
                wrapper_and_cache,
                (String::new(), String::new()),
                "an omitted build: section defaults empty",
            );
            assert_parsed(
                "build:\n  wrapper: sccache\n  cache_dir: /shared/cache\n",
                wrapper_and_cache,
                ("sccache".to_string(), "/shared/cache".to_string()),
                "an explicit wrapper and cache_dir parse through",
            );
        };
        /// Spec 65 unit 4 (JOBS CAP): `build.jobs` is the config plumbing the `{jobs}`
        /// placeholder of a declared `build.env` reads ([`crate::gate::BuildEnv::declared`]).
        /// Omitted (the common case)
        /// parses to `0` - unset, matching this config's own zero-as-unset convention
        /// (`max_retries`, `speculation_width`) - so a pre-existing workflow with no
        /// opinion on `build.jobs` is byte-for-byte back-compatible. An explicit positive value
        /// parses through untouched, and jobs is independent of wrapper - both may be set
        /// together without either suppressing the other's parse.
        build_config_parses_jobs_and_defaults_to_zero_when_omitted: {
            assert_parsed(
                "{}",
                |w| w.build.jobs,
                0,
                "an omitted build: section defaults jobs to 0 (unset)",
            );
            assert_parsed("build:\n  jobs: 4\n", |w| w.build.jobs, 4, "explicit jobs");
            assert_parsed(
                "build:\n  wrapper: sccache\n  jobs: 8\n",
                |w| (w.build.wrapper.clone(), w.build.jobs),
                ("sccache".to_string(), 8),
                "jobs and wrapper parse together",
            );
        };
        /// Spec 65: `build.max_concurrent` is the machine-wide build budget's config plumbing
        /// ([`crate::budget::BuildBudget`] is the resolver that reads it). Omitted resolves to
        /// the documented default of 4 - NOT to a bare `u32::default()` of 0, which the `0`
        /// value is separately reserved to mean unlimited: an explicit `max_concurrent: 0` must parse distinctly from an absent
        /// key.
        build_config_parses_max_concurrent_defaulting_to_four_when_omitted: {
            assert_parsed(
                "{}",
                |w| w.build.max_concurrent,
                4,
                "an omitted build: section defaults max_concurrent to 4",
            );
            assert_parsed(
                "build:\n  max_concurrent: 9\n",
                |w| w.build.max_concurrent,
                9,
                "explicit max_concurrent",
            );
            assert_parsed(
                "build:\n  max_concurrent: 0\n",
                |w| w.build.max_concurrent,
                0,
                "an EXPLICIT 0 must parse as 0 (unlimited), distinct from the omitted default",
            );
        };
    }

    /// Loading `yaml` as a workflow fails with an error naming `dotted: unknown key`; `why` is
    /// the assertion's own reason.
    fn assert_load_workflow_names_the_unknown_key(yaml: &str, dotted: &str, why: &str) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("workflow.yml");
        std::fs::write(&path, yaml).expect("write workflow.yml");

        let msg = load_workflow(&path).unwrap_err().to_string();
        assert!(
            msg.contains(&format!("{dotted}: unknown key")),
            "{why}: {msg}"
        );
    }

    crate::test_cases! {
        /// Spec 102, criterion 3 (AN UNKNOWN KEY IS NAMED), the spec's own worked example:
        /// `defaults.max_parallel_unitz` (a typo of a real-world field this repo's own
        /// `.rigger/workflow.yml` once carried silently dead) fails naming that dotted path -
        /// this criterion OWNS unknown-key rejection at every config level, proven here at the
        /// `load_workflow` level [`load`] itself calls, and at the CLI level (`rigger validate`)
        /// in `tests/config_unknown_key_dotted_path_periphery.rs` - both read through this same
        /// function, so their text is identical by construction, not by convention.
        load_workflow_rejects_an_unknown_key_under_defaults_naming_its_dotted_path: assert_load_workflow_names_the_unknown_key(
            "defaults:\n  autonomy: auto_notify\n  max_parallel_unitz: 2\n",
            "defaults.max_parallel_unitz",
            "must name the dotted path of the unrecognized key",
        );
        /// The same rejection reached through a nested map key (`stages.<name>.<field>`), proving
        /// the dotted path composes correctly past a `BTreeMap` level too, not just a plain
        /// struct-in-struct nesting.
        load_workflow_rejects_an_unknown_key_under_a_named_stage_naming_its_dotted_path: assert_load_workflow_names_the_unknown_key(
            "stages:\n  implement:\n    agent: rust-engineer\n    gatez: [build]\n",
            "stages.implement.gatez",
            "must name the dotted path through the stage's own map key",
        );
    }

    #[test]
    fn resolve_wall_clocks_folds_the_default_only_onto_unset_agents() {
        let mut agents = BTreeMap::new();
        agents.insert(
            "unset".to_string(),
            AgentDef {
                id: "unset".into(),
                max_wall_clock: None,
                ..Default::default()
            },
        );
        agents.insert(
            "override".to_string(),
            AgentDef {
                id: "override".into(),
                max_wall_clock: Some(60),
                ..Default::default()
            },
        );
        let defaults = Defaults {
            max_wall_clock: 900,
            ..Default::default()
        };
        resolve_wall_clocks(&mut agents, &defaults);
        assert_eq!(
            agents["unset"].max_wall_clock,
            Some(900),
            "an unset agent inherits the workflow default"
        );
        assert_eq!(
            agents["override"].max_wall_clock,
            Some(60),
            "an agent's own per-role value overrides the default"
        );
    }

    #[test]
    fn resolve_wall_clocks_leaves_agents_unbounded_under_a_zero_default() {
        let mut agents = BTreeMap::new();
        agents.insert(
            "a".to_string(),
            AgentDef {
                id: "a".into(),
                max_wall_clock: None,
                ..Default::default()
            },
        );
        resolve_wall_clocks(&mut agents, &Defaults::default());
        assert_eq!(
            agents["a"].max_wall_clock, None,
            "a zero (absent) default leaves an unset agent unbounded, back-compatible"
        );
    }

    // ---- spec 19c, unit 3: `rigger validate` warns on an unbounded default ----

    /// The advisory names the gating adjudicator exactly when its bound resolves to `0`: its own
    /// `max_wall_clock`, or the workflow default when it sets none. Each row is the default, the
    /// adjudicator's own bound and whether it is named.
    #[test]
    fn unbounded_wall_clock_advisory_names_a_gating_role_whose_bound_resolves_to_zero() {
        let rows: [(u64, Option<u64>, bool); 8] = [
            (0, None, true),
            (0, Some(0), true),
            (3600, Some(0), true),
            (1, None, false),
            (600, None, false),
            (0, Some(1), false),
            (0, Some(300), false),
            (3600, Some(1), false),
        ];
        for (default, own, named) in rows {
            let mut cfg = config_with_default_adjudicator(RESULT_LINE);
            cfg.workflow.defaults.max_wall_clock = default;
            cfg.agents.get_mut("adj").unwrap().max_wall_clock = own;
            assert_eq!(
                unbounded_wall_clock_advisory(&cfg),
                named.then(|| wall_clock_advisory_naming("\"adj\"")),
                "default {default}, own bound {own:?}"
            );
        }
    }

    #[test]
    fn unbounded_wall_clock_advisory_names_only_gating_roles_not_lenses() {
        // A lens/adversary that hangs is not a GATING role; the advisory targets only the
        // verdict-bearing roles the gate awaits, so an unbounded lens is not named.
        let mut cfg = config_with_default_adjudicator(RESULT_LINE);
        cfg.agents
            .insert("lens".into(), agent_with_prompt("lens", RESULT_LINE));
        cfg.workflow.defaults.review.lenses = vec!["lens".into()];
        assert_eq!(
            unbounded_wall_clock_advisory(&cfg),
            Some(wall_clock_advisory_naming("\"adj\"")),
            "an unbounded lens is not a gating role and must not be named"
        );
    }

    #[test]
    fn recurse_false_strips_fan_out_tools() {
        let a = AgentDef {
            id: "impl".into(),
            tools: vec!["Read".into(), "Agent".into()],
            recurse: false,
            ..Default::default()
        };
        assert_eq!(a.allowed_tools(), ["Read"]);
    }

    #[test]
    fn recurse_true_keeps_fan_out_tools() {
        let a = AgentDef {
            id: "lead".into(),
            tools: vec!["Read".into(), "Agent".into()],
            recurse: true,
            ..Default::default()
        };
        assert_eq!(a.allowed_tools(), ["Read", "Agent"]);
    }

    #[test]
    fn isolation_none_opts_out_of_worktrees() {
        let none = AgentDef {
            id: "rev".into(),
            isolation: "none".into(),
            ..Default::default()
        };
        assert!(!none.isolated());
        let wt = AgentDef {
            id: "impl".into(),
            isolation: "worktree".into(),
            ..Default::default()
        };
        assert!(wt.isolated());
        let unset = AgentDef {
            id: "bare".into(),
            ..Default::default()
        };
        assert!(unset.isolated());
    }

    /// A config declaring agent `a` and each `(name, agent, needs)` stage of `stages` must fail
    /// validation.
    fn assert_stages_invalid(stages: &[(&str, &str, &[&str])]) {
        let mut cfg = Config::default();
        cfg.agents.insert("a".into(), agent_def("a"));
        for (name, agent, needs) in stages {
            cfg.workflow.stages.insert(
                (*name).into(),
                Stage {
                    name: (*name).into(),
                    agent: (*agent).into(),
                    needs: needs.iter().map(|n| (*n).into()).collect(),
                    ..Default::default()
                },
            );
        }
        assert!(cfg.validate().is_err());
    }

    crate::test_cases! {
        validate_catches_unknown_ref: assert_stages_invalid(&[("s", "ghost", &[])]);
        validate_catches_cycle: assert_stages_invalid(&[("x", "a", &["y"]), ("y", "a", &["x"])]);
    }

    #[test]
    fn validate_catches_unknown_default_review_agent() {
        // The default review panel's agent ids are validated like every other agent
        // reference: an unknown lens/adversary/adjudicator fails validation.
        let mut cfg = Config::default();
        cfg.agents.insert("a".into(), agent_def("a"));
        cfg.workflow.defaults.review = ReviewPanel {
            lenses: vec!["ghost".into()],
            ..Default::default()
        };
        assert!(
            cfg.validate().is_err(),
            "an unknown agent in defaults.review must fail validation"
        );
    }

    #[test]
    fn default_review_panel_parses_and_validates() {
        // A workflow declaring `defaults.review` parses the three-tier panel and
        // validates it referentially: known lenses + adversary + adjudicator load.
        let yaml = "defaults:\n  \
review:\n    \
lenses: [archlens, techlens]\n    \
adversary: adv\n    \
adjudicator: adj\n\
stages:\n  \
implement:\n    \
agent: worker\n";
        let mut wf: Workflow = yaml_serde::from_str(yaml).unwrap();
        for name in wf.stages.keys().cloned().collect::<Vec<_>>() {
            if let Some(st) = wf.stages.get_mut(&name) {
                st.name = name;
            }
        }
        let review = &wf.defaults.review;
        assert_eq!(review.lenses, ["archlens", "techlens"]);
        assert_eq!(review.adversary, "adv");
        assert_eq!(review.adjudicator, "adj");
        assert_eq!(
            review.agent_ids(),
            ["archlens", "techlens", "adv", "adj"],
            "the panel reports every agent it references for validation"
        );

        // With those agents present, the config validates.
        let mut cfg = Config {
            workflow: wf,
            ..Default::default()
        };
        for id in ["archlens", "techlens", "adv", "adj", "worker"] {
            cfg.agents.insert(id.into(), agent_def(id));
        }
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn review_tiers_depth_policy_parses_from_yaml() {
        // spec 03 / spec 13 unit 4: `defaults.review` carries an OPT-IN `tiers` depth
        // policy - a light panel, a blast-radius threshold, and a high-risk path list -
        // that parse from the workflow YAML alongside the full panel.
        let yaml = "defaults:\n  \
review:\n    \
lenses: [archlens, techlens]\n    \
adversary: adv\n    \
adjudicator: adj\n    \
tiers:\n      \
threshold: 3\n      \
high_risk_paths: [\"src/conductor.rs\", \"specs/**\"]\n      \
light:\n        \
lenses: [archlens]\n        \
adjudicator: adj\n\
stages:\n  \
implement:\n    \
agent: worker\n";
        let wf: Workflow = yaml_serde::from_str(yaml).unwrap();
        let review = &wf.defaults.review;
        let depth = review.depth().expect("the tiers depth policy must parse");
        assert_eq!(depth.threshold, 3);
        assert_eq!(depth.high_risk_paths, ["src/conductor.rs", "specs/**"]);
        assert_eq!(depth.light.lenses, ["archlens"]);
        assert_eq!(depth.light.adjudicator, "adj");
        assert!(
            depth.light.adversary.is_empty(),
            "the light panel typically omits the adversary"
        );
    }

    /// A review panel of `lenses` gated by `adjudicator`.
    fn panel(lenses: &[&str], adjudicator: &str) -> ReviewPanel {
        ReviewPanel {
            lenses: lenses.iter().map(|l| (*l).into()).collect(),
            adjudicator: adjudicator.into(),
            ..Default::default()
        }
    }

    /// A config declaring agent `a` whose default review is `full` with a tiers policy routing
    /// risk below 2 to the `light` panel is refused with exactly `refusal`.
    fn assert_tiered_review_invalid(full: ReviewPanel, light: ReviewPanel, refusal: &str) {
        let mut cfg = Config::default();
        cfg.agents.insert("a".into(), agent_def("a"));
        cfg.workflow.defaults.review = ReviewPanel {
            tiers: Some(Box::new(ReviewDepth {
                light,
                threshold: 2,
                ..Default::default()
            })),
            ..full
        };
        assert_eq!(cfg.validate().expect_err(refusal).0, refusal);
    }

    crate::test_cases! {
        /// The light panel's agent ids are validated exactly like the full panel's: an unknown
        /// light-panel lens/adversary/adjudicator fails `config::load` (spec 03).
        validate_catches_an_unknown_light_panel_agent: assert_tiered_review_invalid(
            panel(&["a"], "a"),
            panel(&["ghost"], "a"),
            "defaults.review references unknown agent \"ghost\"",
        );
        /// The adjudicator's gating verdict is mandatory on every tier - only the adversary
        /// flexes (spec 03 / spec 13 unit 4). A configured light panel that names no
        /// adjudicator would let a low-risk unit approve trivially, so it fails `config::load`
        /// loudly.
        validate_rejects_a_light_panel_with_no_adjudicator: assert_tiered_review_invalid(
            panel(&["a"], "a"),
            panel(&["a"], ""),
            &format!("defaults.{NO_LIGHT_ADJUDICATOR_STEP}"),
        );
        /// The gating verdict is mandatory on EVERY tier, including the FULL one a high-risk
        /// unit routes to (remediation of sdet-u13-empty-full-tiers-skips-adjudicator). A tiers
        /// policy whose ENCLOSING full panel names no adjudicator (here, no roster at all) -
        /// even with a perfectly valid light tier - would let a high-risk unit route to a panel
        /// that approves trivially via `is_empty()`, skipping the adjudicator. So it must fail
        /// `config::load` loudly. Before the fix, `validate_depth` guarded only the light tier,
        /// so `{empty full roster + valid tiers.light}` was ACCEPTED.
        validate_rejects_a_tiers_policy_on_a_full_panel_with_no_adjudicator:
            assert_tiered_review_invalid(
                panel(&[], ""),
                panel(&["a"], "a"),
                &format!("defaults.{NO_FULL_ADJUDICATOR_STEP}"),
            );
    }

    #[test]
    fn validate_accepts_a_well_formed_depth_policy() {
        // A depth policy whose light panel names a known adjudicator and only known
        // agents validates cleanly.
        let mut cfg = Config::default();
        for id in ["arch", "tech", "adv", "judge"] {
            cfg.agents.insert(id.into(), agent_def(id));
        }
        cfg.workflow.defaults.review = ReviewPanel {
            lenses: vec!["arch".into(), "tech".into()],
            adversary: "adv".into(),
            adjudicator: "judge".into(),
            steps: None,
            tiers: Some(Box::new(ReviewDepth {
                light: ReviewPanel {
                    lenses: vec!["arch".into()],
                    adjudicator: "judge".into(),
                    ..Default::default()
                },
                threshold: 3,
                high_risk_paths: vec!["src/conductor.rs".into()],
            })),
            later_rounds: Default::default(),
            meeting: false,
        };
        assert!(
            cfg.validate().is_ok(),
            "a well-formed depth policy must validate"
        );
    }

    #[test]
    fn validate_rejects_a_stage_review_declaring_only_a_tiers_policy() {
        // A per-stage `review:` that declares ONLY a tiers policy (no roster, so no
        // adjudicator on the full panel) is malformed the same way: the per-stage
        // `validate_depth` branch (remediation of sdet-u13-stage-override-tiers-untested,
        // part a) now rejects it loudly instead of the runtime silently discarding it back
        // to defaults. This pins the stage-level validation branch that was untested.
        let mut cfg = Config::default();
        cfg.agents.insert("a".into(), agent_def("a"));
        cfg.workflow.stages.insert(
            "implement".into(),
            Stage {
                name: "implement".into(),
                agent: "a".into(),
                review: ReviewPanel {
                    // Only a tiers policy, no enclosing roster/adjudicator.
                    tiers: Some(Box::new(ReviewDepth {
                        light: ReviewPanel {
                            lenses: vec!["a".into()],
                            adjudicator: "a".into(),
                            ..Default::default()
                        },
                        threshold: 2,
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        assert_eq!(
            cfg.validate().expect_err("no full adjudicator step").0,
            format!("stage \"implement\" {NO_FULL_ADJUDICATOR_STEP}")
        );
    }

    /// A config of [`PANEL_AGENTS`] whose workflow is `body`, parsed and not yet validated.
    fn config_of(body: &str) -> Config {
        let mut cfg = cfg_for(&PANEL_AGENTS);
        cfg.workflow = parse_workflow(body).unwrap_or_else(|e| panic!("parse {body}: {e}"));
        cfg
    }

    /// [`config_of`] the workflow `template` declaring the flow mapping `panel`.
    fn config_declaring(template: &str, panel: &str) -> Config {
        config_of(&declaring(template, panel))
    }

    /// Each of `scopes` accepts the flow mapping `panel`, which steps through exactly `steps`.
    fn assert_accepted_in(scopes: &[(&str, &str, PanelRead)], panel: &str, steps: &[ReviewStep]) {
        for (scope, template, read) in scopes {
            let cfg = config_declaring(template, panel);
            if let Err(e) = cfg.validate() {
                panic!("{scope} must accept {panel}: {e}");
            }
            assert_eq!(read(&cfg.workflow).steps(), steps, "{scope}: {panel}");
        }
    }

    /// The three kinds in the canonical order, as the rows below name them.
    fn lens_a_adversary_x_adjudicator_z() -> [ReviewStep; 3] {
        [
            lenses(&["a"]),
            ReviewStep::Adversary("x".into()),
            ReviewStep::Adjudicator("z".into()),
        ]
    }

    crate::test_cases! {
        /// A list of the three kinds in the canonical order steps through them in every scope.
        validate_accepts_a_list_of_the_three_kinds: assert_accepted_in(
            &PANEL_SCOPES,
            "{ steps: [{ lenses: [a] }, { adversary: x }, { adjudicator: z }] }",
            &lens_a_adversary_x_adjudicator_z(),
        );
        /// A list declares any sequence: the adversary may run ahead of the lenses.
        validate_accepts_an_adversary_before_the_lenses: assert_accepted_in(
            &PANEL_SCOPES,
            ADVERSARY_FIRST_LIST,
            &adversary_first_steps(),
        );
        /// One agent may serve in several steps: only one `lenses` step refuses a repeat.
        validate_accepts_one_agent_in_several_steps: assert_accepted_in(
            &PANEL_SCOPES,
            "{ steps: [{ lenses: [a, b] }, { adversary: a }, { adjudicator: b }] }",
            &[
                lenses(&["a", "b"]),
                ReviewStep::Adversary("a".into()),
                ReviewStep::Adjudicator("b".into()),
            ],
        );
        /// The lone adjudicator is both the only step and the last.
        validate_accepts_a_lone_adjudicator_step: assert_accepted_in(
            &PANEL_SCOPES,
            "{ steps: [{ adjudicator: z }] }",
            &[ReviewStep::Adjudicator("z".into())],
        );
        /// A key is set when non-empty, so an entry's empty keys beside its one set key leave
        /// it an entry of that key.
        validate_accepts_an_entry_whose_other_keys_are_empty: assert_accepted_in(
            &PANEL_SCOPES,
            "{ steps: [{ lenses: [a], adversary: \"\" }, { lenses: [], adjudicator: z }] }",
            &[lenses(&["a"]), ReviewStep::Adjudicator("z".into())],
        );
        /// `steps: null` reads as absent, so the map keys beside it are the map form.
        validate_reads_a_null_steps_as_the_map_form: assert_accepted_in(
            &PANEL_SCOPES,
            "{ steps: null, lenses: [a], adversary: x, adjudicator: z }",
            &lens_a_adversary_x_adjudicator_z(),
        );
        /// A map key is set when non-empty, so empty map keys beside a list refuse nothing.
        validate_accepts_empty_map_keys_beside_a_list: assert_accepted_in(
            &PANEL_SCOPES,
            "{ lenses: [], adversary: \"\", adjudicator: \"\", steps: [{ adjudicator: z }] }",
            &[ReviewStep::Adjudicator("z".into())],
        );
        /// Only a tiers policy owes an adjudicator step: outside one a list may have none.
        validate_accepts_a_list_with_no_adjudicator_step: assert_accepted_in(
            &PANEL_SCOPES[..2],
            "{ steps: [{ lenses: [a] }, { adversary: x }] }",
            &[lenses(&["a"]), ReviewStep::Adversary("x".into())],
        );
        /// The empty list is the panel of no steps.
        validate_accepts_an_empty_list: assert_accepted_in(&PANEL_SCOPES[..2], "{ steps: [] }", &[]);
    }

    /// A list may name any kind but the adjudicator more than once, in every scope: each step
    /// runs under its own token.
    #[test]
    fn validate_accepts_a_list_repeating_a_step_kind() {
        for (panel, steps) in repeated_kind_lists() {
            assert_accepted_in(&PANEL_SCOPES, panel, &steps);
        }
    }

    /// Each panel rule refuses its panels with its exact message in every scope the rule applies
    /// to: the rows of `panel_rule_refusals`, each of its tables stating its rule.
    #[test]
    fn validate_refuses_each_panel_rule_with_its_exact_message_in_every_scope() {
        for (workflow, refusal) in panel_rule_refusals() {
            let validated = config_of(&workflow).validate();
            assert_eq!(validated.expect_err(&refusal).0, refusal, "{workflow}");
        }
    }

    /// A PANEL IS A MEETING WHERE IT SAYS SO (spec 234), in either form and in every scope, and a light
    /// panel reads its own key: neither panel is one for the other's saying so.
    #[test]
    fn a_panel_is_a_meeting_where_it_says_so_and_a_light_panel_reads_its_own_key() {
        // (the panel, whether it is a meeting, whether its light panel is)
        let light = |light: &str| format!("tiers: {{ light: {light} }}");
        let rows = [
            ("{ lenses: [a], adjudicator: z }".to_string(), false, None),
            (
                "{ meeting: false, lenses: [a], adjudicator: z }".to_string(),
                false,
                None,
            ),
            (
                "{ meeting: true, lenses: [a], adjudicator: z, later_rounds: all }".to_string(),
                true,
                None,
            ),
            (
                "{ meeting: true, steps: [{ adversary: x }, { adjudicator: z }] }".to_string(),
                true,
                None,
            ),
            (
                format!(
                    "{{ meeting: true, lenses: [a], adjudicator: z, {} }}",
                    light("{ lenses: [b], adjudicator: z }")
                ),
                true,
                Some(false),
            ),
            (
                format!(
                    "{{ lenses: [a], adjudicator: z, {} }}",
                    light("{ meeting: true, lenses: [b], adjudicator: z }")
                ),
                false,
                Some(true),
            ),
        ];
        for (panel, is_meeting, is_light_one) in &rows {
            for (scope, template, read) in &PANEL_SCOPES[..2] {
                let cfg = config_declaring(template, panel);
                if let Err(e) = cfg.validate() {
                    panic!("{scope} must accept {panel}: {e}");
                }
                let panel_read = read(&cfg.workflow);
                let light = panel_read.depth().map(|depth| depth.light.meeting);
                assert_eq!(
                    (panel_read.meeting, light),
                    (*is_meeting, *is_light_one),
                    "{scope}: {panel}"
                );
            }
        }
    }

    /// A MEETING NEEDS ITS STAGE'S BUILDER (spec 234): one is refused on every stage that would hold it
    /// and has none, its own panel's or the default's, its light one's included. A planner, a review
    /// stage and the plan's critique never review themselves on the default panel, so they are not
    /// refused for it.
    #[test]
    fn validate_refuses_a_meeting_on_a_stage_with_no_builder() {
        let meets = "meeting: true, lenses: [a], adjudicator: z";
        let light = format!("adjudicator: z, tiers: {{ light: {{ {meets} }} }}");
        let whole = |panel: &str| format!("defaults:\n  review: {{ {panel} }}\n");
        let stage = |keys: &str| format!("stages:\n  s: {{ {keys} }}\n");
        let planned = |keys: &str| stage(keys) + "  plan: { agent: a, produces: dag }\n";
        let critiques = "needs: [plan], adversary: a, adjudicator: z";
        // (the workflow, whether a meeting on its stage `s` is refused)
        let rows = [
            (whole(meets) + &stage("agent: a"), false),
            (whole(meets) + &stage("agent: a, strategy: fan-out"), false),
            (whole(meets) + &stage("agent: a, produces: dag"), false),
            (whole(meets) + &stage("agents: [a], adjudicator: z"), false),
            (whole(meets) + &stage("strategy: fan-out"), false),
            (whole(meets) + &stage("needs: []"), true),
            (whole(meets) + &planned(critiques), false),
            (whole(meets) + &planned("needs: [plan]"), true),
            (
                planned(&format!("{critiques}, review: {{ {meets} }}")),
                true,
            ),
            (whole(&light) + &stage("needs: []"), true),
            (
                whole(meets) + &stage("review: { lenses: [a], adjudicator: z }"),
                false,
            ),
            (stage(&format!("agent: a, review: {{ {meets} }}")), false),
            (stage(&format!("agent: a, review: {{ {light} }}")), false),
            (stage(&format!("review: {{ {meets} }}")), true),
            (
                stage(&format!("agent: a, produces: dag, review: {{ {meets} }}")),
                true,
            ),
            (stage(&format!("agents: [a], review: {{ {meets} }}")), true),
            (stage(&format!("agents: [a], review: {{ {light} }}")), true),
        ];
        let refusal =
            "stage \"s\" is reviewed in a meeting and has no builder: the agent that built \
                       a piece answers its reviewers there";
        for (workflow, is_refused) in rows {
            let refused = config_of(&workflow).validate().err().map(|e| e.0);
            let expected = is_refused.then(|| refusal.to_string());
            assert_eq!(refused, expected, "{workflow}");
        }
    }

    /// An agent the `agents` map declares under an id holding `@` is refused, with nothing
    /// naming it.
    #[test]
    fn validate_refuses_an_agents_map_key_holding_the_step_token_separator() {
        assert_eq!(
            cfg_for(&["a", "w@k"]).validate().expect_err("w@k").0,
            separator_refusal("agents", "w@k")
        );
    }

    /// `Config::validate` runs THE EXTRACTORS KEY's check: it accepts each well-formed
    /// `extractors:` declaration and refuses each malformed one with its exact message, naming
    /// `extractors.<name>`.
    #[test]
    fn validate_accepts_each_well_formed_extractors_declaration_and_refuses_each_malformed_one() {
        use crate::test_support::{
            workflow_declaring_extractors, ACCEPTED_EXTRACTORS, EXTRACTOR_REFUSALS,
        };
        for mapping in ACCEPTED_EXTRACTORS {
            if let Err(e) = config_of(&workflow_declaring_extractors(mapping)).validate() {
                panic!("validate must accept {mapping}: {e}");
            }
        }
        for (mapping, refusal) in EXTRACTOR_REFUSALS {
            let validated = config_of(&workflow_declaring_extractors(mapping)).validate();
            assert_eq!(validated.expect_err(refusal).0, refusal, "{mapping}");
        }
    }

    /// `tiers.light` takes either form under a full panel of either form.
    #[test]
    fn a_light_panel_takes_either_form_under_a_full_panel_of_either_form() {
        for panel in LIGHT_PANEL_FORMS {
            assert_accepted_in(
                &PANEL_SCOPES[..2],
                panel,
                &[ReviewStep::Adjudicator("z".into())],
            );
            for (_, template, read) in &PANEL_SCOPES[..2] {
                let workflow = config_declaring(template, panel).workflow;
                assert_eq!(
                    light_of(read(&workflow)).steps(),
                    [
                        ReviewStep::Adversary("x".into()),
                        ReviewStep::Adjudicator("y".into())
                    ],
                    "{panel}"
                );
            }
        }
    }

    /// A key no entry takes fails the parse, naming its path.
    #[test]
    fn a_step_entry_with_an_unknown_key_fails_the_parse_naming_its_path() {
        use crate::test_support::STEP_KEYS_LISTED;

        let refusal = parse_workflow("defaults:\n  review:\n    steps:\n      - lens: [a]\n");
        assert_eq!(
            refusal.expect_err("an unknown entry key").0,
            format!(
                "parse workflow: defaults.review.steps[0].lens: unknown key{STEP_KEYS_LISTED} \
                 at line 4 column 9"
            )
        );
    }

    /// Spec 83 criterion 2, round 2 (the reject's own required fix): [`read_scratch_defaults`]
    /// must read BOTH `defaults.workdir` and `defaults.max_retries` from a project whose
    /// `.rigger/agents/` fleet is entirely absent - the exact shape [`load`] refuses outright
    /// (`load_agents` fails before `Config::validate` ever runs). A caller reading just these
    /// two lightweight fields must never inherit that unrelated failure.
    #[test]
    fn read_scratch_defaults_reads_workdir_and_max_retries_without_an_agents_fleet() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let rigger_dir = tmp.path().join(".rigger");
        std::fs::create_dir_all(&rigger_dir).expect("create .rigger dir");
        std::fs::write(
            rigger_dir.join("workflow.yml"),
            "defaults:\n  workdir: \"/configured/scratch\"\n  max_retries: 5\n",
        )
        .expect("write workflow.yml");
        // No `.rigger/agents/` dir at all - fixture guard confirming this test genuinely
        // exercises the validate-independent axis, not just the field-plumbing.
        assert!(
            load(tmp.path().to_str().unwrap()).is_err(),
            "fixture bug: config::load must fail on an agents-less project for this test to \
             discriminate the lightweight resolver from the full one"
        );

        let d = read_scratch_defaults(&rigger_dir)
            .expect("read_scratch_defaults must succeed with no agents fleet present");
        assert_eq!(
            d.workdir, "/configured/scratch",
            "must read the configured workdir via the lightweight resolver"
        );
        assert_eq!(
            d.max_retries, 5,
            "must read the configured max_retries via the lightweight resolver"
        );
    }

    /// Mirrors [`read_store_config`]'s / [`read_scratch_workdir`]'s own tolerant-absent
    /// contract: a project with no `workflow.yml` at all pins nothing, so every field resolves
    /// to its ordinary default rather than an error.
    #[test]
    fn read_scratch_defaults_resolves_to_the_default_when_workflow_yml_is_absent() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let rigger_dir = tmp.path().join(".rigger");
        std::fs::create_dir_all(&rigger_dir).expect("create .rigger dir");

        let d = read_scratch_defaults(&rigger_dir)
            .expect("an absent workflow.yml must resolve to the default, not an error");
        assert_eq!(
            d.workdir, "",
            "absent config resolves to no configured workdir"
        );
        assert_eq!(
            d.max_retries, 0,
            "absent config resolves to no configured max_retries"
        );
    }

    /// [`read_scratch_workdir`] must keep delegating to [`read_scratch_defaults`] (the shared
    /// parse), not a second independently-maintained copy - a regression guard for the two
    /// already-established call sites (`rigger reset --build-cache`'s two flavors) that read
    /// `read_scratch_workdir` directly and must see byte-identical behavior after this refactor.
    #[test]
    fn read_scratch_workdir_still_matches_read_scratch_defaults_workdir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let rigger_dir = tmp.path().join(".rigger");
        std::fs::create_dir_all(&rigger_dir).expect("create .rigger dir");
        std::fs::write(
            rigger_dir.join("workflow.yml"),
            "defaults:\n  workdir: \"/some/other/scratch\"\n",
        )
        .expect("write workflow.yml");

        assert_eq!(
            read_scratch_workdir(&rigger_dir).unwrap(),
            read_scratch_defaults(&rigger_dir).unwrap().workdir,
            "read_scratch_workdir must stay byte-identical to read_scratch_defaults().workdir"
        );
    }

    #[test]
    fn demo_example_loads() {
        // The worked example the architecture references (§10, §11) must load and
        // validate into a real DAG, so it never rots. The path is relative to the
        // crate root (cargo runs tests there).
        load("../../examples/demo").expect("the demo example must load and validate");
    }

    /// `defaults.grep_guard` reads as written, and a workflow that does not write it declares no
    /// guard.
    #[test]
    fn the_guard_default_parses_and_is_off_when_absent() {
        let rows = [
            ("defaults:\n  grep_guard: true\n", true),
            ("defaults:\n  grep_guard: false\n", false),
            ("defaults:\n  max_retries: 3\n", false),
        ];
        let parsed: Vec<bool> = rows
            .iter()
            .map(|(yaml, _)| {
                yaml_serde::from_str::<Workflow>(yaml)
                    .unwrap()
                    .defaults
                    .grep_guard
            })
            .collect();
        assert_eq!(parsed, rows.map(|(_, declared)| declared));
    }

    /// Spec 121's THE TEST AUTHOR IS DECLARED, at load: `defaults.test_author` reads as written and
    /// as no author when the workflow does not write it, and validation refuses a declared id no
    /// agent defines, naming the key and the id, while no author is never refused, whatever agents
    /// the project defines.
    #[test]
    fn test_author_parses_and_an_id_no_agent_defines_is_refused() {
        let rows = [
            (
                "defaults:\n  test_author: sdet-author\n",
                &["sdet-author"][..],
                "sdet-author",
                Ok(()),
            ),
            (
                "defaults:\n  test_author: test-writer\n",
                &["sdet-author", "test-writer"],
                "test-writer",
                Ok(()),
            ),
            (
                "defaults:\n  test_author: ghost\n",
                &["sdet-author"],
                "ghost",
                Err(GHOST_TEST_AUTHOR_REFUSAL.to_string()),
            ),
            (
                "defaults:\n  max_retries: 3\n",
                &["sdet-author"],
                "",
                Ok(()),
            ),
            ("defaults:\n  test_author: \"\"\n", &[], "", Ok(())),
        ];
        for (yaml, defined, parsed, verdict) in rows {
            let mut cfg = cfg_for(defined);
            cfg.workflow = yaml_serde::from_str(yaml).unwrap();
            assert_eq!(
                (
                    cfg.workflow.defaults.test_author.as_str(),
                    cfg.validate().map(|_| ()).map_err(|e| e.0)
                ),
                (parsed, verdict),
                "{yaml}"
            );
        }
    }

    #[test]
    fn failure_rules_parse_into_an_ordered_taxonomy() {
        // An authored `defaults.failure_rules` block parses into a first-match-wins
        // taxonomy: the matcher fields, the class, the per-rule limit, and the backoff
        // all convert to the runtime form (spec 10, unit 2).
        let yaml = "defaults:\n  \
failure_rules:\n    \
- match: {output_regex: \"segfault|SIGSEGV\"}\n      \
class: flaky\n      \
limit: 3\n      \
backoff: {duration_ms: 500, factor: 2.0, max_ms: 8000}\n    \
- match: {exit_status: 137}\n      \
class: infra\n      \
limit: 1\n    \
- match: {}\n      \
class: product\n";
        let wf: Workflow = yaml_serde::from_str(yaml).unwrap();
        assert_eq!(wf.defaults.failure_rules.len(), 3);
        let tax = wf.failure_taxonomy().expect("authored rules must convert");
        assert_eq!(tax.rules().len(), 3);
        // First-match-wins: the segfault signal hits the flaky rule with its limit and
        // a non-zero backoff, not the product catch-all.
        let flaky = tax
            .classify(&failure::Signal::from_output("thread panicked: SIGSEGV"))
            .unwrap();
        assert_eq!(flaky.class, failure::FailureClass::Flaky);
        assert_eq!(flaky.limit, 3);
        assert_eq!(flaky.backoff.duration, Duration::from_millis(500));
        // The exit-status rule matches a killed worker (137) as infra.
        let infra = tax
            .classify(&failure::Signal {
                exit_status: Some(137),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(infra.class, failure::FailureClass::Infra);
        // Anything else falls through to the product catch-all.
        assert_eq!(
            tax.classify(&failure::Signal::from_output("assertion failed"))
                .unwrap()
                .class,
            failure::FailureClass::Product
        );
    }

    #[test]
    fn absent_failure_rules_fall_back_to_the_spec07_preserving_defaults() {
        // The common case: a workflow authors no failure_rules, so the taxonomy is the
        // shipped default (infra faults reran, everything else product) - preserving
        // spec-07 semantics and every existing gate test.
        let wf: Workflow = yaml_serde::from_str("defaults:\n  max_retries: 3\n").unwrap();
        assert!(wf.defaults.failure_rules.is_empty());
        let tax = wf.failure_taxonomy().unwrap();
        assert!(!tax.is_empty(), "the default taxonomy ships rules");
        assert_eq!(
            tax.classify(&failure::Signal::from_output("FAIL\nassertion failed"))
                .unwrap()
                .class,
            failure::FailureClass::Product,
            "a plain gate failure classifies product by default (no rerun, today's behavior)"
        );
    }

    #[test]
    fn validate_rejects_an_unknown_failure_class_and_a_bad_regex() {
        let base = |rules: &str| -> Config {
            let wf: Workflow =
                yaml_serde::from_str(&format!("defaults:\n  failure_rules:\n{rules}")).unwrap();
            Config {
                workflow: wf,
                ..Default::default()
            }
        };
        // An unknown class is rejected at validation.
        assert!(base("    - match: {}\n      class: bogus\n")
            .validate()
            .is_err());
        // An uncompilable regex is rejected at validation.
        assert!(
            base("    - match: {output_regex: \"(\"}\n      class: flaky\n")
                .validate()
                .is_err()
        );
        // A well-formed rule validates.
        assert!(base(
            "    - match: {output_regex: \"flake\"}\n      class: flaky\n      limit: 2\n"
        )
        .validate()
        .is_ok());
    }

    /// Spec 50, criterion 4 (opt-out): the always-on dash auto-ensure is ON unless a workflow
    /// explicitly opts out. An omitted `dash` key keeps it ON (the always-on promise for a
    /// workflow that says nothing); the documented `dash: off` - and its `false`/`no` synonyms,
    /// case- and whitespace-insensitive - suppress it; `on`/`true`/empty keep it ON. This is the
    /// single config-side resolution the step-path opt-out reads, so it is proven here directly.
    #[test]
    fn dash_enabled_is_on_by_default_and_off_only_on_an_explicit_opt_out() {
        // An omitted `dash` key keeps the always-on dash (a workflow that says nothing gets one).
        let wf: Workflow = yaml_serde::from_str("{}").unwrap();
        assert!(
            wf.dash_enabled(),
            "an omitted `dash` key leaves the always-on dash ON"
        );
        // The documented bare `dash: off` opts out - the exact syntax the spec names.
        let off: Workflow = yaml_serde::from_str("dash: off\n").unwrap();
        assert!(
            !off.dash_enabled(),
            "the documented `dash: off` suppresses the ensure"
        );
        // Case- and whitespace-insensitive, and the `false`/`no` synonyms also opt out.
        for v in ["OFF", " off ", "Off", "false", "no"] {
            let w: Workflow = yaml_serde::from_str(&format!("dash: \"{v}\"\n")).unwrap();
            assert!(!w.dash_enabled(), "`dash: {v:?}` must opt out");
        }
        // `on` / `true` / an empty value keep the always-on dash ON.
        for v in ["on", "true", ""] {
            let w: Workflow = yaml_serde::from_str(&format!("dash: \"{v}\"\n")).unwrap();
            assert!(w.dash_enabled(), "`dash: {v:?}` keeps the dash ON");
        }
    }

    /// Spec 125 criterion 4: `Config::validate` refuses every refused `build.env` entry with
    /// the declared build environment's own refusal, naming the variable.
    #[test]
    fn validate_refuses_each_refused_build_env_declaration_naming_the_variable() {
        for row in REFUSED_DECLARATIONS {
            let mut cfg = Config::default();
            cfg.workflow.build = build_declaring(&[(row.name, row.value)], 3);
            assert_eq!(
                cfg.validate().map_err(|e| e.0),
                Err(row.message.to_string()),
                "{:?} = {:?}",
                row.name,
                row.value
            );
        }
    }

    /// The workflow file's `build.env` parses into the declared map, and a workflow declaring
    /// the criterion's variables validates.
    #[test]
    fn validate_accepts_the_build_env_the_workflow_file_declares() {
        let workflow: Workflow =
            crate::config::parse_yaml_naming_unknown_keys(&build_block_declaring(&DECLARED_BJL, 3))
                .expect("a declared build.env parses");
        assert_eq!(workflow.build, build_declaring(&DECLARED_BJL, 3));
        let cfg = Config {
            workflow,
            ..Default::default()
        };
        assert_eq!(cfg.validate().map_err(|e| e.0), Ok(vec![]));
    }

    /// The `build.wrapper` and `build.cache_dir` keys are RETIRED: rigger exports only what
    /// `build.env` declares. A workflow.yml still carrying either parses, and validation refuses a
    /// value, `auto`, `off` and a named wrapper included, naming the key and the line to delete;
    /// an empty or whitespace-only value passes.
    #[test]
    fn validate_refuses_the_retired_build_wrapper_and_cache_dir_keys_with_the_line_to_delete() {
        for row in RETIRED_BUILD_KEYS {
            let workflow: Workflow = crate::config::parse_yaml_naming_unknown_keys(row.block)
                .unwrap_or_else(|e| panic!("{}: a retired key still parses: {e}", row.why));
            let cfg = Config {
                workflow,
                ..Default::default()
            };
            assert_eq!(
                cfg.validate().map_err(|e| e.0),
                match row.refusal {
                    Some(refusal) => Err(refusal.to_string()),
                    None => Ok(vec![]),
                },
                "{}",
                row.why
            );
        }
    }

    /// The top-level workflow `name` key is RETIRED: nothing ever read it. A workflow.yml that
    /// still carries a `name:` line parses, and validation refuses it naming the key and the
    /// line to delete - never a bare unknown-key error that leaves the operator guessing.
    #[test]
    fn validate_rejects_the_retired_workflow_name_key_with_the_line_to_delete() {
        let workflow: Workflow = crate::config::parse_yaml_naming_unknown_keys(
            "name: my-project\n",
        )
        .expect("a workflow carrying the retired name key still parses, so validate can name it");
        let cfg = Config {
            workflow,
            ..Default::default()
        };
        let msg = cfg
            .validate()
            .expect_err("the retired name key must fail validation")
            .to_string();
        assert!(
            msg.contains("`name` is retired") && msg.contains("delete the `name:` line"),
            "the error must name the retired key and the line to delete: {msg:?}"
        );
    }

    /// Each retired `defaults` key is refused whatever value it carries, `0` included, naming
    /// the key and the line to delete; a workflow without it passes.
    #[test]
    fn validate_refuses_each_retired_defaults_key_at_any_value() {
        let budget = "the workflow key `defaults.budget` is retired (agent work is bounded by \
             `max_retries` and the failure taxonomy's per-class retry limits): delete the \
             `budget:` line under `defaults:` from your workflow.yml (config key: defaults.budget)";
        let unit_cap = "the workflow key `defaults.max_unit_added_lines` is retired (unit size \
             follows from one criterion per unit): delete the `max_unit_added_lines:` line under \
             `defaults:` from your workflow.yml (config key: defaults.max_unit_added_lines)";
        for (block, refusal) in [
            ("defaults:\n  budget: 60\n", Some(budget)),
            ("defaults:\n  budget: 0\n", Some(budget)),
            ("defaults:\n  max_unit_added_lines: 3000\n", Some(unit_cap)),
            ("defaults:\n  max_unit_added_lines: 0\n", Some(unit_cap)),
            ("defaults:\n  max_retries: 3\n", None),
        ] {
            let workflow: Workflow = crate::config::parse_yaml_naming_unknown_keys(block)
                .unwrap_or_else(|e| panic!("{block:?}: a retired key still parses: {e}"));
            let cfg = Config {
                workflow,
                ..Default::default()
            };
            assert_eq!(
                cfg.validate().map_err(|e| e.0),
                match refusal {
                    Some(refusal) => Err(refusal.to_string()),
                    None => Ok(vec![]),
                },
                "{block:?}"
            );
        }
    }

    /// A synthetic workflow declaring the one gate `sweep`, requiring `requires`.
    fn config_with_sweep_requiring(requires: &[&str]) -> Config {
        let mut cfg = Config::default();
        cfg.workflow.gates.insert(
            "sweep".into(),
            Gate {
                run: "true".into(),
                requires: requires.iter().map(|r| (*r).to_string()).collect(),
                ..Default::default()
            },
        );
        cfg
    }

    /// Spec 113 (A GATE DECLARES WHAT IT REQUIRES): a declared gate whose requirement is not
    /// an executable on `PATH` refuses validation with the resolver's one message, naming the
    /// FIRST missing entry in list order - never a later one. `sh` stands for a present entry
    /// (this crate already assumes a Unix `PATH`).
    #[test]
    fn validate_refuses_the_first_missing_gate_requirement() {
        let cfg = config_with_sweep_requiring(&[
            "sh",
            "rigger-absent-requirement-one",
            "rigger-absent-requirement-two",
        ]);
        let msg = cfg
            .validate()
            .expect_err("a missing gate requirement refuses validation")
            .to_string();
        assert_eq!(
            msg,
            "config: gate \"sweep\" requires \"rigger-absent-requirement-one\", which is not \
             an executable on PATH (config key: gates.sweep.requires)"
        );
    }

    /// A declared gate that requires nothing validates, and validation answers the load's own
    /// resolution: one entry per declared gate, here `sweep` with nothing resolved.
    #[test]
    fn validate_accepts_a_gate_that_requires_nothing() {
        let cfg = config_with_sweep_requiring(&[]);
        assert_eq!(
            cfg.validate().expect("a gate requiring nothing validates"),
            vec![crate::gate::GateRequirements {
                gate: "sweep".into(),
                requires: vec![],
            }]
        );
    }

    /// The requirement check runs LAST, after `Workflow::failure_taxonomy` (the check before
    /// it), so a workflow failing both reports the earlier check's message.
    #[test]
    fn validate_reports_an_earlier_check_before_a_missing_gate_requirement() {
        let mut cfg = config_with_sweep_requiring(&["rigger-absent-requirement-one"]);
        cfg.workflow
            .defaults
            .failure_rules
            .push(crate::config::FailureRuleDef {
                class: "not-a-class".into(),
                ..Default::default()
            });
        assert_eq!(
            cfg.validate()
                .expect_err("an unknown failure class refuses validation")
                .to_string(),
            "config: failure rule has unknown class \"not-a-class\" (want infra | product | \
             flaky)",
            "the failure taxonomy's refusal must win over the requirement check"
        );
    }

    /// THE ALLOWED TIMES (spec 322): a workflow with `defaults.allowed_time` and
    /// `allowed_time_long` loads, and [`AllowedTimes`] answers each time as the project's number
    /// for a key above 0, and as rigger's own for an absent key or 0.
    #[test]
    fn an_allowed_time_is_the_projects_above_zero_and_riggers_own_otherwise() {
        use crate::config::{AllowedTime, AllowedTimes};
        use rigger_domain::watch::{DEAD_DRIVER_HEARTBEAT_BOUND, DEAD_DRIVER_QUIET_BOUND};

        let riggers = |time| AllowedTime {
            time,
            of_project: false,
        };
        let projects = |secs| AllowedTime {
            time: std::time::Duration::from_secs(secs),
            of_project: true,
        };
        let short = riggers(DEAD_DRIVER_HEARTBEAT_BOUND);
        let long = riggers(DEAD_DRIVER_QUIET_BOUND);
        // (the case, the workflow YAML, the two parsed keys, the short time, the long time)
        let cases = [
            ("both left out", "{}", (0, 0), short, long),
            (
                "both 0",
                "defaults:\n  allowed_time: 0\n  allowed_time_long: 0\n",
                (0, 0),
                short,
                long,
            ),
            (
                "the short one set",
                "defaults:\n  allowed_time: 1\n",
                (1, 0),
                projects(1),
                long,
            ),
            (
                "the long one set",
                "defaults:\n  allowed_time_long: 1\n",
                (0, 1),
                short,
                projects(1),
            ),
            (
                "both set",
                "defaults:\n  allowed_time: 7\n  allowed_time_long: 11\n",
                (7, 11),
                projects(7),
                projects(11),
            ),
        ];
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join(WORKFLOW_FILE);
        for (case, yaml, keys, short, long) in cases {
            std::fs::write(&path, yaml).expect("write workflow.yml");
            let defaults = load_workflow(&path).expect(case).defaults;
            assert_eq!(
                (defaults.allowed_time, defaults.allowed_time_long),
                keys,
                "{case}"
            );
            assert_eq!(
                AllowedTimes::of(&defaults),
                AllowedTimes { short, long },
                "{case}"
            );
        }
    }

    /// THE EXTRACTION READS BYTES (spec 107): `parse_workflow` answers, for the text of the
    /// extraction tree's workflow definition, the parse `load_workflow` gives the file holding
    /// it - the one stage named after its key with its agent and gate, and the one gate.
    #[test]
    fn parse_workflow_answers_the_parse_load_workflow_gives_the_trees_workflow_definition() {
        use crate::extraction_tree::WORKFLOW_BODY;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("workflow.yml");
        std::fs::write(&path, WORKFLOW_BODY).expect("write workflow.yml");

        let parsed = parse_workflow(WORKFLOW_BODY).expect("the definition parses");
        let loaded = load_workflow(&path).expect("the definition loads");
        assert_eq!(format!("{parsed:?}"), format!("{loaded:?}"));

        let stages: Vec<(&str, &str, &str, Vec<&str>)> = parsed
            .stages
            .iter()
            .map(|(key, stage)| {
                (
                    key.as_str(),
                    stage.name.as_str(),
                    stage.agent.as_str(),
                    stage.gates.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            stages,
            vec![("implement", "implement", "rust-engineer", vec!["fmt"])]
        );
        let gates: Vec<(&str, &str)> = parsed
            .gates
            .iter()
            .map(|(key, gate)| (key.as_str(), gate.run.as_str()))
            .collect();
        assert_eq!(gates, vec![("fmt", "cargo fmt --check")]);
    }

    /// `parse_workflow` names every stage after its own key, whatever the stage's body says.
    #[test]
    fn parse_workflow_names_every_stage_after_its_key() {
        let parsed = parse_workflow(
            "stages:\n  plan:\n    agent: planner\n  implement:\n    agent: rust-engineer\n",
        )
        .expect("the definition parses");

        let names: Vec<(&str, &str)> = parsed
            .stages
            .iter()
            .map(|(key, stage)| (key.as_str(), stage.name.as_str()))
            .collect();
        assert_eq!(names, vec![("implement", "implement"), ("plan", "plan")]);
    }

    /// Text `parse_workflow` refuses is refused in the same words by `load_workflow` over a file
    /// holding it, and a file `load_workflow` cannot read never reaches the parse.
    #[test]
    fn parse_workflow_refuses_an_unknown_key_as_load_workflow_does() {
        use crate::test_support::ROOT_KEYS_LISTED;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("workflow.yml");
        std::fs::write(&path, "bogus: 1\n").expect("write workflow.yml");

        let refused = format!("config: parse workflow: bogus: unknown key{ROOT_KEYS_LISTED}");
        assert_eq!(
            parse_workflow("bogus: 1\n").unwrap_err().to_string(),
            refused
        );
        assert_eq!(load_workflow(&path).unwrap_err().to_string(), refused);
        assert_eq!(
            load_workflow(&tmp.path().join("absent.yml"))
                .unwrap_err()
                .to_string(),
            "config: read workflow: No such file or directory (os error 2)"
        );
    }

    /// A PROJECT'S WORKFLOW IS NONE ONLY WHEN ABSENT: with no `.rigger` or no workflow file in it,
    /// a project has no workflow; a present one is parsed as [`parse_workflow`] parses it, each
    /// stage named after its key; and a file that does not parse, or a path that cannot be read,
    /// is the refusal [`load_workflow`] gives, never the none an absent file gives.
    #[test]
    fn a_project_workflow_is_none_only_when_the_file_is_absent() {
        use crate::test_support::ROOT_KEYS_LISTED;

        /// What stands at a project's workflow path.
        enum At {
            NoRiggerDir,
            NoFile,
            Text(&'static str),
            Directory,
        }
        let directory = tempfile::tempdir().expect("tempdir");
        let unreadable =
            std::fs::read_to_string(directory.path()).expect_err("a directory has no text");
        let rows = [
            (At::NoRiggerDir, Ok(None)),
            (At::NoFile, Ok(None)),
            (
                At::Text("stages:\n  build:\n    agent: a\n  check:\n    agent: b\n"),
                Ok(Some(vec!["build".to_string(), "check".to_string()])),
            ),
            (
                At::Text("bogus: 1\n"),
                Err(format!(
                    "config: parse workflow: bogus: unknown key{ROOT_KEYS_LISTED}"
                )),
            ),
            (
                At::Directory,
                Err(format!("config: read workflow: {unreadable}")),
            ),
        ];
        for (at, want) in rows {
            let project = tempfile::tempdir().expect("tempdir");
            let rigger_dir = project.path().join(RIGGER_DIR);
            let path = rigger_dir.join(WORKFLOW_FILE);
            match at {
                At::NoRiggerDir => {}
                At::NoFile => std::fs::create_dir(&rigger_dir).expect("create .rigger"),
                At::Text(text) => {
                    std::fs::create_dir(&rigger_dir).expect("create .rigger");
                    std::fs::write(&path, text).expect("write the workflow");
                }
                At::Directory => {
                    std::fs::create_dir_all(&path).expect("a directory at the workflow path")
                }
            }
            let got = load_project_workflow(project.path())
                .map(|workflow| {
                    workflow.map(|workflow| {
                        workflow
                            .stages
                            .values()
                            .map(|stage| stage.name.clone())
                            .collect::<Vec<_>>()
                    })
                })
                .map_err(|e| e.to_string());
            assert_eq!(got, want, "{}", path.display());
        }
    }
}
