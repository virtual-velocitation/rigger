//! The checks of a loaded configuration that read nothing but it.

use crate::config::{check_agent_id, check_extractors, err, find_cycle, Config, Error};
use crate::gate::BuildEnv;
use crate::wave::meets_without_a_builder;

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

impl Config {
    /// Every check of a configuration that reads nothing but it: every agent id, review step sequence
    /// and declared extractor is well formed, every reference resolves and the stage graph is acyclic.
    pub fn check(&self) -> Result<(), Error> {
        let wf = &self.workflow;
        // The declared build environment: a `build.env` entry the one check refuses (a bad
        // name, a name rigger sets itself, an unknown placeholder, a stray brace) is a
        // run-start config error naming the variable. This is the ONE check
        // `crate::conductor`'s build-environment authority runs too - never a second,
        // independently re-derived one.
        BuildEnv::declared(&wf.build).map_err(err)?;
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
        check_extractors(&wf.extractors).map_err(err)
    }
}
