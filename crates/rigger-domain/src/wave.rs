//! The wave logic: which stages a wave may run, the fan-out shape predicates, the
//! deterministic decomposition baseline and the coverage gate over the stage graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::agent::Error;
use crate::blocker::stage_max_retries;
use crate::config::{first_seen, ReviewPanel, ReviewStep, Stage, Workflow};
pub use crate::config::{
    first_stage_named, is_built, is_check_in, is_fan_out, is_fan_out_template, is_producer,
};
use crate::cycle::in_order_of_needs;
use crate::playbooks::fnv1a_64;
pub use crate::reply::normalize_ws;
use crate::run::workflow::RecordedStage;

/// What `text` carries past `criterion` when it opens with the criterion's verbatim text
/// (both [`normalize_ws`]-normalized, the criterion ending on a word break): `Some("")` for
/// a verbatim copy, `Some(rest)` for the criterion followed by more (a split part's
/// ownership sentence), `None` when the text does not open with the criterion (a
/// paraphrase or a truncation). The one prefix authority for matching a proposal's text
/// to a criterion.
pub fn criterion_remainder(criterion: &str, text: &str) -> Option<String> {
    let (criterion, text) = (normalize_ws(criterion), normalize_ws(text));
    if criterion.is_empty() {
        return None;
    }
    let rest = text.strip_prefix(&criterion)?;
    if rest.is_empty() {
        return Some(String::new());
    }
    rest.strip_prefix(' ').map(str::to_string)
}

/// A baseline criterion's STABLE id (spec 18 §3.3, addendum "Planner ↔ baseline
/// robustness"): its 1-based `position` plus a content hash of the criterion, so the
/// planner can echo the id and `harvest_proposed` can match a proposal to its baseline
/// by ID rather than by re-normalized prose. That closes the highest-risk failure: a
/// planner that PARAPHRASES or TRUNCATES a long criterion it was told to copy verbatim
/// produces a proposal that no longer prose-matches its baseline, so both run - two
/// units claim the same files and plan-critique rejects in a loop. With the id echoed,
/// the paraphrase still resolves to its criterion and supersedes the one baseline.
///
/// The hash is over [`normalize_ws`] of the criterion - the SAME single normalization
/// authority the prose fallback uses, which already collapses every run of whitespace
/// (including CR/LF) to one space, so the id is inherently line-ending-normalized and
/// robust to incidental reflow without loosening into fuzzy matching. The `position`
/// disambiguates two criteria that normalize equal (each still gets a distinct id).
/// Deterministic by construction: the same criterion at the same position yields the
/// same id on every run, so the id the planner is shown equals the id the baseline
/// carries equals the id `harvest_proposed` matches.
pub fn criterion_stable_id(position: usize, criterion: &str) -> String {
    format!(
        "c{position}-{:016x}",
        fnv1a_64(normalize_ws(criterion).as_bytes())
    )
}

/// The index in `criteria` of the criterion a proposal carrying the text `coverage` and echoing
/// `criterion_id` serves: the one whose stable id it echoes ([`criterion_stable_id`]), else the
/// longest one its text opens with ([`criterion_remainder`]). `None` for an empty text and for one
/// that maps to no criterion.
pub fn served_criterion(criteria: &[String], coverage: &str, criterion_id: &str) -> Option<usize> {
    if coverage.trim().is_empty() {
        return None;
    }
    let echoed_id = normalize_criterion_id(criterion_id);
    let numbered = || criteria.iter().enumerate();
    numbered()
        .find(|(i, c)| !echoed_id.is_empty() && echoed_id == criterion_stable_id(i + 1, c))
        .or_else(|| {
            numbered()
                .filter(|(_, c)| criterion_remainder(c, coverage).is_some())
                .min_by_key(|(_, c)| std::cmp::Reverse(normalize_ws(c).len()))
        })
        .map(|(i, _)| i)
}

/// Normalize a planner-echoed `criterion_id` for the supersede match. The acceptance
/// criteria are DISPLAYED to the planner as `- [<id>] <text>` (the plan protocol), so a
/// planner that echoes "the id shown next to that criterion" naturally copies the
/// surrounding display brackets and emits `[c<pos>-<hex>]`, while the baseline stores
/// (and [`criterion_stable_id`] derives) the UN-bracketed `c<pos>-<hex>`. Strip the
/// surrounding brackets and incidental whitespace so the matcher tolerates the exact
/// form the display invites: a compliant echo then supersedes its one baseline instead
/// of re-opening the paraphrase duplicate this unit exists to kill (spec 18 §3.3). A
/// stable id never contains `[`/`]`, so trimming them from both ends is loss-free, and
/// `render_plan_protocol` tells the planner the brackets are display delimiters, so the prompt
/// and the matcher agree that either form (with or without brackets) resolves.
fn normalize_criterion_id(id: &str) -> &str {
    id.trim().trim_matches(|c| c == '[' || c == ']').trim()
}

/// The rule-6 blast-radius conflicts in a proposed decomposition (Unit 1, spec 10;
/// `docs/handbook/authoring-loops.md` rule 6: "criteria that share a blast radius
/// belong in ONE unit"). `units` pairs each fan-out unit's id with the distinct
/// files in its blast radius - the SAFE-superset view the conductor's `RunCtx::grounded_blast_radius`
/// computes (spec 17 unit 3, 3b: rule-6 detection is a SAFETY consumer, so it reads the same safe
/// view [`partition_by_blast_radius`](crate::metrics::partition_by_blast_radius) does - addendum 2.4 - NOT the precise seed).
/// It returns every unordered pair of DISTINCT
/// units whose blast radii INTERSECT, each with the shared files, so a decomposition
/// that splits one blast radius across two units is surfaced as concrete evidence the
/// plan-critique reviewers judge. The order is deterministic (input order for the
/// pairs, sorted+deduped shared files), so the same DAG produces the same critique
/// prompt across replay steps. A partition that is already disjoint yields no
/// conflicts. This is the DETECTION half; the adjudicator renders the verdict.
///
/// This asks a DIFFERENT question from [`radii_conflict`](crate::metrics::radii_conflict), so it
/// does not share that rule. `radii_conflict` asks "may these two units run side by side?", and an
/// empty (unassessable) radius answers no. Rule 6 asks "do these two criteria share files, so they
/// belong in one unit?", and its answer is the shared files themselves: an empty radius shares no
/// file, so it is evidence for no merge, and a partition in force for that unit still runs it
/// alone.
pub fn blast_radius_conflicts(
    units: &[(String, Vec<String>)],
) -> Vec<(String, String, Vec<String>)> {
    let mut conflicts = Vec::new();
    for (i, (a_name, a_files)) in units.iter().enumerate() {
        let a_set: HashSet<&str> = a_files.iter().map(|s| s.as_str()).collect();
        for (b_name, b_files) in units.iter().skip(i + 1) {
            let mut shared: Vec<String> = b_files
                .iter()
                .filter(|f| a_set.contains(f.as_str()))
                .cloned()
                .collect();
            shared.sort();
            shared.dedup();
            if !shared.is_empty() {
                conflicts.push((a_name.clone(), b_name.clone(), shared));
            }
        }
    }
    conflicts
}

/// NO UNGATED FAN-OUT TEMPLATE advisory (spec 103, criterion 2): names every fan-out
/// implement template ([`is_fan_out_template`]'s own shape - never a second guess at
/// it) that declares NO gates at all, so `rigger validate` can warn on it at author
/// time - before a spec ever decomposes against it and reaches the runtime invariant
/// [`assert_no_ungated_fanout_unit`] enforces. A template WITH gates is never named
/// here: an author who deliberately wrote an ungated fan-out stage gets silence, per
/// the Design's "empty template gates - a workflow authored with no gates keeps
/// running ungated" constraint - this only surfaces the case most likely to be an
/// oversight (gates omitted entirely).
pub fn ungated_fan_out_templates(stages: &BTreeMap<String, Stage>) -> Vec<String> {
    stages
        .iter()
        .filter(|(_, st)| is_fan_out_template(st) && st.gates.is_empty())
        .map(|(name, _)| name.clone())
        .collect()
}

/// Whether the run loop reviews a stage's units through its effective review panel
/// ([`Workflow::effective_review_panel`]): every stage but a standalone review stage
/// ([`is_fan_out`], reviewed by its own lenses and fields) and a producer ([`is_producer`], which
/// emits a DAG, never a diff to review). Gates play no part: the run reviews an ungated unit as
/// it reviews a gated one, so the workflow-definition graph reads this one rule to say who
/// reviews a stage.
pub fn reviews_through_panel(st: &Stage) -> bool {
    !is_fan_out(st) && !is_producer(st)
}

/// The panel that reviews stage `name` of `workflow`, by the rule the run loop reads it by: its
/// effective one, but for a stage that reviews no unit through one ([`reviews_through_panel`]) and the
/// plan's critique, which its own reviewers judge ([`critique_gate_name`]). Those read no default, so
/// theirs is the one they declare.
fn panel_in_force<'a>(workflow: &'a Workflow, name: &str, st: &'a Stage) -> &'a ReviewPanel {
    let is_critique = critique_gate_name(&workflow.stages).as_deref() == Some(name);
    match reviews_through_panel(st) && !is_critique {
        true => workflow.effective_review_panel(st),
        false => &st.review,
    }
}

/// Whether stage `name` of `workflow` would hold a meeting (spec 234) with nobody who built what it
/// reviews: no agent builds its units ([`is_built`]), and the panel that reviews it
/// ([`panel_in_force`]) is a meeting ([`ReviewPanel::holds_a_meeting`]).
pub fn meets_without_a_builder(workflow: &Workflow, name: &str, st: &Stage) -> bool {
    !is_built(st) && panel_in_force(workflow, name, st).holds_a_meeting()
}

/// The stages of `workflow` as the record of a run carries them (spec 220,
/// [`META_WORKFLOW`](crate::run::META_WORKFLOW)), each after the stages it needs. A stage holds what
/// it declares, and each default of the workflow by the rule the run loop reads it by, where the loop
/// reads it, its panel too ([`panel_in_force`]). What an agent's own definition or a run with no repository turns off is not the
/// workflow's to say.
pub fn recorded_workflow(workflow: &Workflow) -> String {
    let defaults = &workflow.defaults;
    let stages: Vec<RecordedStage> = in_order_of_needs(&workflow.stages, |st| &st.needs)
        .into_iter()
        .map(|(name, st)| {
            let mut stage = Stage {
                max_retries: stage_max_retries(st, defaults),
                partition: workflow.effective_partition(st).to_string(),
                review: panel_in_force(workflow, name, st).clone(),
                ..st.clone()
            };
            let mut test_author = String::new();
            if !st.gates.is_empty() {
                stage.autonomy = workflow.effective_autonomy(st).to_string();
            }
            if is_built(st) {
                stage.speculation_width = workflow.effective_speculation_width(st);
                test_author = defaults.test_author.clone();
            }
            RecordedStage {
                name: name.clone(),
                stage,
                test_author,
            }
        })
        .collect();
    serde_json::json!(stages).to_string()
}

/// The name of the plan-critique gate stage, if the workflow wires one (Unit 1, spec
/// 10). The gate is recognized by ROLE, not by a hard-coded name: it is the review-only
/// stage (no `agent` - it critiques the DAG, it does not implement) that carries an
/// `adjudicator` (its verdict gates the fan-out) and `needs` the producer (it runs
/// AFTER the planner refined the DAG, BEFORE any implementer). A downstream standalone
/// review stage (which needs the implementer, not the producer) is therefore never
/// mistaken for it. Returns None when the workflow has no producer or no such gate, so
/// a non-decomposing or ungated workflow runs exactly as before.
pub fn critique_gate_name(stages: &BTreeMap<String, Stage>) -> Option<String> {
    let producer = first_stage_named(stages, is_producer)?;
    stages
        .iter()
        .find(|(_, st)| {
            st.agent.is_empty() && !st.adjudicator.is_empty() && st.needs.contains(&producer)
        })
        .map(|(name, _)| name.clone())
}

/// The names of the stages of `stages` that plan the work and build none of it: each producer
/// ([`is_producer`]) and the gate that critiques the plan ([`critique_gate_name`]), in name order.
/// An agent of one is at work on no piece (spec 202).
pub fn planning_stages(stages: &BTreeMap<String, Stage>) -> Vec<String> {
    let gate = critique_gate_name(stages);
    (stages.iter())
        .filter(|(name, st)| is_producer(st) || gate.as_ref() == Some(*name))
        .map(|(name, _)| name.clone())
        .collect()
}

/// What a workflow with no critic names neither of (spec 112): the one clause every message
/// about a missing critic carries.
pub const NO_CRITIC_CLAUSE: &str =
    "the workflow names neither the plan-critique gate's adversary nor an adversary step in defaults.review";

/// The workflow's spec critic (spec 112): the adversary persona of the plan-critique gate
/// ([`critique_gate_name`]), else the first adversary step of `defaults.review`, read in the
/// order [`ReviewPanel::steps`](crate::config::ReviewPanel::steps) gives, else `None` - a
/// workflow naming neither has no critic, and there is no built-in one.
fn critic_of(workflow: &Workflow) -> Option<String> {
    let gate = critique_gate_name(&workflow.stages).map(|gate| &workflow.stages[&gate]);
    let of_the_gate = gate.map(|gate| gate.adversary.clone());
    of_the_gate.filter(|id| !id.is_empty()).or_else(|| {
        let mut steps = workflow.defaults.review.steps().into_iter();
        steps.find_map(|step| match step {
            ReviewStep::Adversary(id) => Some(id),
            ReviewStep::Lenses(_) | ReviewStep::Adjudicator(_) => None,
        })
    })
}

/// The seats of a spec's meeting (spec 229), in order: the critic ([`critic_of`]), the agent of
/// the fan-out stage ([`is_fan_out_template`]), the declared test author, then each lens of
/// `defaults.review`, each persona once. A workflow with no critic has no seat.
pub fn meeting_seats(workflow: &Workflow) -> Vec<String> {
    let Some(critic) = critic_of(workflow) else {
        return Vec::new();
    };
    let implementer = first_stage_named(&workflow.stages, is_fan_out_template)
        .map(|name| workflow.stages[&name].agent.clone());
    let author = workflow.defaults.declared_test_author().map(str::to_string);
    let lenses = workflow
        .defaults
        .review
        .steps()
        .into_iter()
        .flat_map(|step| match step {
            ReviewStep::Lenses(ids) => ids,
            ReviewStep::Adversary(_) | ReviewStep::Adjudicator(_) => Vec::new(),
        });
    first_seen(
        std::iter::once(critic)
            .chain(implementer)
            .chain(author)
            .chain(lenses),
    )
}

/// A stable, unique, human-legible unit id derived from a criterion's text plus its
/// ordinal: a lowercased, hyphen-joined slug of the first words, prefixed `unit-<n>-`
/// so the id is deterministic, collision-free across criteria, and references the
/// criterion it serves. The ordinal alone guarantees uniqueness even when two criteria
/// slug identically; the slug makes the id readable in the event log.
pub fn unit_slug(n: usize, criterion: &str) -> String {
    let mut slug = String::new();
    for ch in criterion.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.extend(ch.to_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.trim_matches('-').len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("unit-{n}")
    } else {
        format!("unit-{n}-{slug}")
    }
}

/// The executable shape every unit fanned out from `template` inherits: its `agent`, `gates`,
/// `on_pass`, `partition`, `review`, `autonomy`, `speculation_width` and `max_retries`. The one
/// inheritance list a baseline ([`baseline_units`]) and a planner-proposed unit both start from,
/// so a unit is run, gated, integrated, scheduled, reviewed, paused, raced and retried as its
/// template declares whichever way it reached the DAG; a setting the template leaves unset
/// stays unset on the unit, which then reads the run's `defaults`. Every other field starts at
/// its default: the unit's own name, needs, coverage and `run_at` are set per unit, `strategy`
/// and `produces` would make it a template or a producer, `agents`, `adversary` and
/// `adjudicator` belong to a standalone review stage (a unit's panel is `review`), and the rest
/// is the run's per-unit bookkeeping. The destructure names every field, so a field added to
/// [`Stage`] does not compile here until it is classified.
pub fn inherited_shape(template: &Stage) -> Stage {
    let Stage {
        agent,
        gates,
        on_pass,
        partition,
        review,
        autonomy,
        speculation_width,
        max_retries,
        name: _,
        needs: _,
        coverage: _,
        strategy: _,
        produces: _,
        agents: _,
        adversary: _,
        adjudicator: _,
        baseline: _,
        criterion_id: _,
        episode: _,
        unmatched_fanout_proposal: _,
        run_at: _,
    } = template.clone();
    Stage {
        agent,
        gates,
        on_pass,
        partition,
        review,
        autonomy,
        speculation_width,
        max_retries,
        ..Default::default()
    }
}

/// The deterministic decomposition BASELINE (§3.2): given a fan-out implement
/// `template` stage and the spec's acceptance `criteria`, synthesize ONE implement
/// unit per criterion. Each unit inherits the template's executable shape
/// ([`inherited_shape`]) but carries THE CRITERION TEXT as its `coverage`, so it grounds on the real criterion (not the template's label) and
/// its `UnitStarted` records the real `spec_criterion`. Each unit `needs` the planner
/// (`producer`) when one exists, so the baseline runs only after the planner refines.
/// The template itself is NOT run as a unit - these per-criterion units replace it.
pub fn baseline_units(
    template: &Stage,
    criteria: &[String],
    producer: Option<&str>,
) -> Vec<(String, Stage)> {
    let mut needs = template.needs.clone();
    if let Some(p) = producer {
        if !needs.iter().any(|n| n == p) {
            needs.push(p.to_string());
        }
    }
    let shape = inherited_shape(template);
    let mut units = Vec::with_capacity(criteria.len());
    for (i, criterion) in criteria.iter().enumerate() {
        let name = unit_slug(i + 1, criterion);
        units.push((
            name.clone(),
            Stage {
                name,
                needs: needs.clone(),
                // The criterion text IS the unit's coverage: it grounds on the
                // criterion, and its UnitStarted spec_criterion is the real criterion.
                coverage: criterion.clone(),
                // Mark it the deterministic baseline for this criterion, so a
                // planner-proposed unit citing the same criterion supersedes it in
                // `harvest_proposed` rather than duplicating the work.
                baseline: true,
                // The stable id the planner echoes and `harvest_proposed` matches on
                // (spec 18 §3.3) - position + normalized-content hash, so a paraphrase
                // still resolves to this baseline instead of spawning a duplicate.
                criterion_id: criterion_stable_id(i + 1, criterion),
                ..shape.clone()
            },
        ));
    }
    units
}

/// The lens set a standalone review stage runs concurrently: its `agents` list when
/// populated, else its single `agent`, else empty (§3.2). A standalone review stage
/// always has `agents` (it has no `agent` - that is what routes it to the fan-out
/// path), so the `agent` fallback is defensive; an implementer stage with an `agent`
/// runs its per-unit lifecycle instead and never reaches here.
pub fn fan_out_lenses(st: &Stage) -> Vec<String> {
    if !st.agents.is_empty() {
        st.agents.clone()
    } else if !st.agent.is_empty() {
        vec![st.agent.clone()]
    } else {
        Vec::new()
    }
}

/// Whether a stage carries an LLM judge, i.e. a real verifier and not a mechanical
/// proxy. A stage covers a criterion only if it has one (§8 proxy-gap guard, item 5):
/// a worker agent, a fan-out lens set, or an adjudicator. A gate-command-only stage
/// is a mechanical proxy and does not satisfy a conceptual criterion.
fn has_llm_verifier(st: &Stage) -> bool {
    !st.agent.is_empty() || !st.agents.is_empty() || !st.adjudicator.is_empty()
}

/// coverage_gap is the coverage gate (§3.2, §8). Every spec criterion must be
/// covered by a stage that has a real (LLM-judge) verifier; a criterion covered only
/// by a mechanical gate counts as NOT covered (the proxy-gap guard, item 5). It runs
/// against the live `stages` map, so proposed planner units (which carry their own
/// `coverage`) count toward closing the gap. A stage covers a criterion when it carries
/// that criterion's stable id (every planner unit serving it does, including each part of
/// a split whose coverage runs on past the criterion with its ownership sentence) or its
/// coverage is the criterion's text (an authored stage). Returns the gap reason, or None
/// if every criterion is covered (or there are no criteria to enforce).
pub fn coverage_gap(stages: &BTreeMap<String, Stage>, criteria: &[String]) -> Option<String> {
    if criteria.is_empty() {
        return None;
    }
    let verifiers: Vec<&Stage> = stages.values().filter(|st| has_llm_verifier(st)).collect();
    let gaps: Vec<&str> = criteria
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            let id = criterion_stable_id(i + 1, c);
            !verifiers.iter().any(|st| {
                st.criterion_id == id
                    || (!st.coverage.trim().is_empty() && st.coverage.trim() == c.trim())
            })
        })
        .map(|(_, c)| c.trim())
        .collect();
    if gaps.is_empty() {
        return None;
    }
    Some(format!(
        "coverage gap - no stage with an LLM verifier covers: {}",
        gaps.join("; ")
    ))
}

/// The stages a WAVE may run: [`ready_stages`] minus the plan-critique gate. The gate
/// belongs to the producer prelude EXCLUSIVELY (its reject re-runs the planner - a
/// coupling the per-stage scheduler cannot express), so no wave may ever schedule it.
/// Load-bearing on resume: a gate left verified-but-not-integrated by an interrupted
/// step satisfies `ready_stages` (needs the producer, not terminal), and driving it
/// through `run_single_stage`'s standalone-review path spawns lenses with no worktree -
/// the empty-cwd isolation refusal that killed the first adopted spec-10 run.
///
/// `fanout_criteria` is threaded straight through to [`ready_stages`] - see its own doc
/// comment for what it resolves (spec 91, criterion 1, rule 1).
pub fn wave_ready(
    stages: &BTreeMap<String, Stage>,
    integrated: &HashSet<String>,
    terminal: &HashSet<String>,
    critique_gate: Option<&str>,
    fanout_criteria: &HashMap<String, HashSet<String>>,
) -> Vec<String> {
    ready_stages(stages, integrated, terminal, fanout_criteria)
        .into_iter()
        .filter(|n| critique_gate != Some(n.as_str()))
        .collect()
}

/// A stage's `needs` entry `need` is satisfied against `stages`/`integrated` directly
/// when it names a LIVE stage (the historical rule, unchanged). When it instead names a
/// fan-out implement TEMPLATE - a stage `run` REMOVES from `stages` the moment it
/// expands into per-criterion baseline units (§ the baseline-decomposition block), so it
/// can never again satisfy a literal `integrated.contains(need)` - the entry is
/// satisfied once EVERY criterion id `fanout_criteria` records as covered by that
/// template's expansion has ALL of its CURRENT `stages` owners integrated (spec 91,
/// criterion 1, rule 1; round 3 fix for adj-u91c1-r2-verdict-reject). Each criterion id
/// is resolved LIVE against `stages` - never a frozen unit-id snapshot - because
/// `harvest_proposed`'s supersede fold can replace which unit id owns a criterion (a
/// planner refinement superseding a fan-out baseline member) without ever touching this
/// table; walking `stages` fresh on every call means whichever unit id(s) currently
/// carry that `criterion_id` are exactly the ones this checks, so a supersede can never
/// orphan the edge. A criterion id can name MORE THAN ONE live `stages` entry at once -
/// a same-episode planner SPLIT (spec 31/72's real-split guarantee: `harvest_proposed`
/// never reaps a genuinely-new same-episode sibling, only a strictly-earlier-episode
/// owner) leaves every split sibling live under the identical criterion_id
/// simultaneously (round 2's own `.find()`-first-match resolution wrongly assumed
/// exactly one live owner always exists, checked only the BTreeMap-key-first sibling,
/// and so could satisfy - or permanently fail to satisfy - the whole entry on that one
/// sibling's status alone while silently ignoring every other live sibling; round 2 was
/// rejected for this: arch-u91c1-r2-need-satisfied-ignores-real-split-siblings). This
/// resolves every criterion id against ALL of its current live owners via
/// `stages.iter().filter(..).all(..)`, not a single `.find()`, so the entry is
/// satisfied only once every live sibling under that criterion id has integrated. An
/// empty filtered set (no live `stages` entry names that criterion id at all) is
/// vacuously `true` by `Iterator::all`'s definition, but is unreachable in the designed
/// paths today: `harvest_proposed` never removes a criterion's last live owner without a
/// same-pass insertion replacing it (a bare `stages.remove` for a criterion-owning stage
/// must always be paired with a same-pass insert, never left standing alone), so a
/// tracked criterion id always resolves to at least one live entry in practice
/// (adv-u91c1-r2-cleared-fix-direction-vacuous-empty-owner-candidate). A member that is
/// merely open (never in `integrated`), or reached a terminal-but-not-integrated state
/// (escalated, or failed-terminal), leaves the whole entry unsatisfied - the run's
/// escalated fixpoint stays loud, never silently satisfied by a partial fan-out. A
/// `need` naming neither a live stage nor a tracked template resolves to the historical
/// `integrated.contains(need)` (false for a typo'd or already-consumed name), so a
/// workflow with no fan-out template is byte-for-byte unaffected.
fn need_satisfied(
    need: &str,
    stages: &BTreeMap<String, Stage>,
    integrated: &HashSet<String>,
    fanout_criteria: &HashMap<String, HashSet<String>>,
) -> bool {
    (units_of_need(need, stages, fanout_criteria).iter()).all(|unit| integrated.contains(*unit))
}

/// The units a stage's `needs` entry `need` names now, the one reading [`need_satisfied`] and
/// [`units_needed`] share: every stage of `stages` that serves a criterion `fanout_criteria` records
/// for the template `need` names, or, where it names no template, `need` itself.
fn units_of_need<'a>(
    need: &'a str,
    stages: &'a BTreeMap<String, Stage>,
    fanout_criteria: &HashMap<String, HashSet<String>>,
) -> Vec<&'a str> {
    let Some(criteria) = fanout_criteria.get(need) else {
        return vec![need];
    };
    (stages.iter())
        .filter(|(_, st)| criteria.contains(&st.criterion_id))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// The units each stage of `stages` needs landed before it starts, for each that needs any, in name
/// order, each need read as the scheduler reads it ([`units_of_need`]).
pub fn units_needed(
    stages: &BTreeMap<String, Stage>,
    fanout_criteria: &HashMap<String, HashSet<String>>,
) -> BTreeMap<String, Vec<String>> {
    let needed = |need| units_of_need(need, stages, fanout_criteria);
    (stages.iter())
        .map(|(name, st)| {
            let units: BTreeSet<&str> = st.needs.iter().flat_map(|need| needed(need)).collect();
            let units: Vec<String> = units.into_iter().map(str::to_string).collect();
            (name.clone(), units)
        })
        .filter(|(_, units)| !units.is_empty())
        .collect()
}

/// `fanout_criteria` maps a fan-out implement TEMPLATE's name to the stable criterion
/// ids `run` synthesized ONE baseline unit per, at the moment the template was consumed
/// (§ the baseline-decomposition block) - the live resolution table [`need_satisfied`]
/// consults for a `needs` entry that names a template rather than a still-live stage
/// (spec 91, criterion 1, rule 1). It never names unit ids: which unit id currently
/// owns a criterion is looked up FRESH in `stages` on every call (round 2 fix for
/// adj-u91c1-verdict-reject), so a planner supersede that swaps the owning unit id
/// needs no companion update here - one authority (`stages`/`criterion_id`, already kept
/// in sync by `harvest_proposed`), not a second membership index to maintain. Empty for
/// a workflow with no fan-out template, so `ready_stages` degrades to its historical
/// literal-needs check.
pub fn ready_stages(
    stages: &BTreeMap<String, Stage>,
    integrated: &HashSet<String>,
    terminal: &HashSet<String>,
    fanout_criteria: &HashMap<String, HashSet<String>>,
) -> Vec<String> {
    let mut ready: Vec<String> = stages
        .iter()
        .filter(|(name, st)| {
            !terminal.contains(*name)
                && st
                    .needs
                    .iter()
                    .all(|n| need_satisfied(n, stages, integrated, fanout_criteria))
        })
        .map(|(name, _)| name.clone())
        .collect();
    ready.sort();
    ready
}

/// validate_acyclic checks that the stage DAG has no dependency cycle; a residual
/// cycle is a hard error (the config is already validated acyclic, so this is
/// defense in depth). It is a CYCLE CHECK, not a scheduler: the conductor schedules
/// waves with [`ready_stages`] (which selects every stage whose `needs` are all
/// integrated), so the Kahn-style topological order computed here is used ONLY to
/// detect a cycle - if every node can be peeled off in dependency order the graph is
/// acyclic, otherwise it is not. It therefore returns no order (item 10: the name
/// now matches the behavior - it does not compute an order anyone consumes).
pub fn validate_acyclic(stages: &BTreeMap<String, Stage>) -> Result<(), Error> {
    let mut indeg: HashMap<String, usize> = HashMap::new();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    for (name, st) in stages {
        indeg.insert(name.clone(), st.needs.len());
        for need in &st.needs {
            dependents
                .entry(need.clone())
                .or_default()
                .push(name.clone());
        }
    }
    let mut queue: Vec<String> = indeg
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(n, _)| n.clone())
        .collect();
    // The count of nodes successfully peeled off in dependency order: if it reaches
    // the stage count the graph is acyclic, otherwise a cycle blocked some nodes.
    let mut peeled = 0usize;
    while let Some(n) = queue.pop() {
        peeled += 1;
        if let Some(deps) = dependents.get(&n) {
            for dep in deps {
                if let Some(d) = indeg.get_mut(dep) {
                    *d -= 1;
                    if *d == 0 {
                        queue.push(dep.clone());
                    }
                }
            }
        }
    }
    if peeled != stages.len() {
        return Err(Error("workflow has a dependency cycle".into()));
    }
    Ok(())
}

/// NO UNGATED FAN-OUT UNIT (spec 103, criterion 2): a conductor invariant, checked
/// against exactly the units about to spawn in THIS wave (`ready`) before `run_wave`
/// runs them. A unit whose `criterion_id` names a criterion `fanout_criteria` records
/// as belonging to some fan-out template, and whose OWN `gates` list is empty, while
/// that SAME template's captured `gates` (`fanout_template_gates`) is non-empty, is a
/// defect a future edit introduced - never a normal outcome - so the step fails loudly,
/// naming both the unit and the template, rather than letting the unit spawn ungated.
/// The SAME check also catches a genuinely-new unmatched-proposal sub-unit
/// (`st.unmatched_fanout_proposal`, spec 18 §3.3c): its `criterion_id` is always empty
/// (it names no baseline criterion, by definition), so it can never match a
/// `fanout_criteria` entry the loop above resolves against - it is checked separately,
/// against whichever template `fanout_template_gates` tracks (a run tracks at most
/// one, per [`first_stage_named`]'s single `.find`), so it is unambiguous which
/// template's gates it was meant to inherit.
///
/// Criterion 1 owns gate INHERITANCE (`harvest_proposed`'s union of a proposal's gates
/// with its template's), which is supposed to make this violation unreachable in
/// practice; this guard is the backstop that keeps a future regression in that path
/// loud instead of silent. A stage whose `criterion_id` names no tracked template AND
/// is not an unmatched-proposal sub-unit (the plan/plan-critique infrastructure, or
/// any other workflow-authored stage outside the fan-out mechanism entirely) is out of
/// scope regardless of gates - it was never a fan-out unit to begin with, so it is
/// never this guard's business. An unmatched-proposal sub-unit under a template that
/// itself declares no gates is ALSO out of scope - an authored ungated workflow keeps
/// running ungated (the Design's own carve-out) - which is exactly why the check below
/// only ever fires against a template `fanout_template_gates` records NON-empty gates
/// for.
pub fn assert_no_ungated_fanout_unit(
    stages: &BTreeMap<String, Stage>,
    ready: &[String],
    fanout_criteria: &HashMap<String, HashSet<String>>,
    fanout_template_gates: &HashMap<String, Vec<String>>,
) -> Result<(), Error> {
    for name in ready {
        let Some(st) = stages.get(name) else {
            continue;
        };
        if !st.gates.is_empty() {
            continue;
        }
        for (template_name, criteria) in fanout_criteria {
            if !criteria.contains(&st.criterion_id) {
                continue;
            }
            let Some(template_gates) = fanout_template_gates.get(template_name) else {
                continue;
            };
            if template_gates.is_empty() {
                continue;
            }
            return Err(Error(format!(
                "conductor invariant violated: fan-out unit '{name}' has an empty gate \
                 list but its template '{template_name}' declares gates ({}) - refusing \
                 to spawn it ungated",
                template_gates.join(", ")
            )));
        }
        if st.unmatched_fanout_proposal {
            if let Some((template_name, template_gates)) =
                fanout_template_gates.iter().find(|(_, g)| !g.is_empty())
            {
                return Err(Error(format!(
                    "conductor invariant violated: fan-out unit '{name}' (an unmatched-\
                     proposal sub-unit) has an empty gate list but its template \
                     '{template_name}' declares gates ({}) - refusing to spawn it \
                     ungated",
                    template_gates.join(", ")
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Workflow;
    use crate::run::workflow::workflows_of;
    use crate::run::RunStarted;
    use crate::test_support::{run_at, run_at_map};

    /// A workflow parsed from its YAML, as `workflow.yml` carries it.
    fn workflow(yaml: &str) -> Workflow {
        yaml_serde::from_str(yaml).expect("a well-formed workflow")
    }

    const PLAN: &str = "  plan:\n    agent: planner\n    produces: dag\n";

    /// A worker stage `name` with `coverage`, stamped with `criterion_id`.
    fn covering_stage(name: &str, coverage: &str, criterion_id: &str) -> (String, Stage) {
        (
            name.to_string(),
            Stage {
                name: name.to_string(),
                agent: "worker".into(),
                coverage: coverage.to_string(),
                criterion_id: criterion_id.to_string(),
                ..Default::default()
            },
        )
    }

    /// THE CRITERION A PROPOSAL SERVES: the echoed id first, with or without its display
    /// brackets, whatever the text says; else the longest criterion the text opens with; none for
    /// an empty text, whatever it echoes, and for a text that opens with none.
    #[test]
    fn a_proposal_serves_the_criterion_it_echoes_else_the_longest_its_text_opens_with() {
        let criteria = ["the page lists", "the page lists runs"].map(String::from);
        let [first, second] = [0, 1].map(|i| criterion_stable_id(i + 1, &criteria[i]));
        let bracketed = format!(" [{second}] ");
        let cases: [(&str, &str, Option<usize>); 9] = [
            ("a paraphrase", &first, Some(0)),
            ("a paraphrase", &bracketed, Some(1)),
            ("the page lists runs", &first, Some(0)),
            ("the page lists runs", "", Some(1)),
            ("the page\n  lists runs, its half", "c9-0", Some(0)),
            ("the page lists runs and more", "", Some(1)),
            ("the page listsruns", "", None),
            ("a paraphrase", "", None),
            ("  ", &first, None),
        ];
        for (text, id, serves) in cases {
            assert_eq!(
                served_criterion(&criteria, text, id),
                serves,
                "{text:?}, {id:?}"
            );
        }
    }

    /// The stages [`recorded_workflow`] records of the workflow `yaml`, as they are read back.
    fn recorded(yaml: &str) -> Vec<RecordedStage> {
        let start = RunStarted {
            workflow: recorded_workflow(&workflow(yaml)),
            ..RunStarted::default()
        };
        let read = workflows_of(&[start.to_event().unwrap()]);
        read.into_iter()
            .next()
            .flatten()
            .expect("a recorded workflow")
    }

    /// The stages `yaml` spells under the names of the workflow file, each recorded with the test
    /// author beside it, in the order given.
    fn spelled(stages: &[(&str, &str, &str)]) -> Vec<RecordedStage> {
        let stage = |(name, test_author, fields): &(&str, &str, &str)| RecordedStage {
            name: name.to_string(),
            stage: Stage {
                name: name.to_string(),
                ..yaml_serde::from_str(fields).expect("a well-formed stage")
            },
            test_author: test_author.to_string(),
        };
        stages.iter().map(stage).collect()
    }

    /// EVERY STAGE AS THE DRIVER RESOLVED IT (spec 220): each field a stage declares as the file has
    /// it, and each default of the workflow on the stages the driver applies it to. The panel is on a
    /// stage reviewed through it, so not on a producer, the plan's critique or a standalone review
    /// stage; the candidates raced and the test author are on a stage an agent builds; the autonomy is
    /// on a stage with gates; the bound of attempts and the partition are on every stage. A stage's own
    /// value stands before a default, save that a check-in, as `own` is, races one candidate whatever
    /// width is set.
    #[test]
    fn a_recorded_stage_holds_what_it_declares_and_the_defaults_the_driver_applies() {
        let declared = "
defaults:
  autonomy: silent
  partition: by-blast-radius
  max_retries: 5
  speculation_width: 2
  test_author: sdet
  review: {lenses: [arch, sec], adversary: adv, adjudicator: adj, later_rounds: finders}
stages:
  audit: {needs: [own], agents: [l1, l2], adversary: adv, adjudicator: adj}
  critique: {needs: [plan], adversary: adv, adjudicator: adj}
  implement: {needs: [critique], agent: worker, strategy: fan-out, gates: [fmt], on_pass: merge}
  own:
    needs: [implement]
    agent: worker
    gates: [fmt, test]
    autonomy: manual
    partition: none
    coverage: the text
    on_pass: none
    speculation_width: 3
    max_retries: 9
    review:
      steps: [{adversary: adv}, {lenses: [arch]}, {adjudicator: adj}]
      tiers: {light: {adjudicator: adj}, threshold: 7, high_risk_paths: [src/]}
  plan: {agent: planner, produces: dag, gates: [fmt]}
";
        let resolved = [
            (
                "plan",
                "",
                "{agent: planner, produces: dag, gates: [fmt], autonomy: silent, \
                 partition: by-blast-radius, max_retries: 5}",
            ),
            (
                "critique",
                "",
                "{needs: [plan], adversary: adv, adjudicator: adj, partition: by-blast-radius, \
                 max_retries: 5}",
            ),
            (
                "implement",
                "sdet",
                "{needs: [critique], agent: worker, strategy: fan-out, gates: [fmt], \
                 on_pass: merge, autonomy: silent, partition: by-blast-radius, max_retries: 5, \
                 speculation_width: 2, review: {lenses: [arch, sec], adversary: adv, \
                 adjudicator: adj, later_rounds: finders}}",
            ),
            (
                "own",
                "sdet",
                "{needs: [implement], agent: worker, gates: [fmt, test], autonomy: manual, \
                 partition: none, coverage: the text, on_pass: none, speculation_width: 1, \
                 max_retries: 9, review: {steps: [{adversary: adv}, {lenses: [arch]}, \
                 {adjudicator: adj}], tiers: {light: {adjudicator: adj}, threshold: 7, \
                 high_risk_paths: [src/]}}}",
            ),
            (
                "audit",
                "",
                "{needs: [own], agents: [l1, l2], adversary: adv, adjudicator: adj, \
                 partition: by-blast-radius, max_retries: 5}",
            ),
        ];
        assert_eq!(recorded(declared), spelled(&resolved));

        let no_defaults = "stages: {b: {agent: worker}, a: {gates: [fmt]}}";
        let built_in = [
            ("a", "", "{gates: [fmt], max_retries: 3}"),
            (
                "b",
                "",
                "{agent: worker, max_retries: 3, speculation_width: 1}",
            ),
        ];
        assert_eq!(recorded(no_defaults), spelled(&built_in));
        assert_eq!(recorded("stages: {}"), []);
    }

    /// A recorded stage is spelled under the workflow file's own names, every field it declares
    /// present and nothing of what the conductor alone keeps on a stage.
    #[test]
    fn a_recorded_stage_is_spelled_under_the_files_own_names() {
        let mut workflow = workflow("stages: {s: {agent: worker}}");
        let stage = workflow.stages.get_mut("s").unwrap();
        stage.baseline = true;
        stage.criterion_id = "c1".to_string();
        stage.episode = "e".to_string();
        stage.unmatched_fanout_proposal = true;
        let text: serde_json::Value = serde_json::from_str(&recorded_workflow(&workflow)).unwrap();
        let review = serde_json::json!({"lenses": [], "adversary": "", "adjudicator": "",
            "steps": null, "tiers": null, "later_rounds": "all"});
        let stage = serde_json::json!({"agent": "worker", "agents": [], "needs": [],
            "strategy": "", "partition": "", "gates": [], "adversary": "", "adjudicator": "",
            "review": review, "autonomy": "", "produces": "", "coverage": "", "on_pass": "",
            "speculation_width": 1, "max_retries": 3});
        let recorded = serde_json::json!([{"name": "s", "stage": stage, "test_author": ""}]);
        assert_eq!(text, recorded);
    }

    #[test]
    fn a_criterion_served_only_by_split_parts_is_covered() {
        let criterion = "the report is rendered".to_string();
        let cid = criterion_stable_id(1, &criterion);
        let stages: BTreeMap<String, Stage> = [
            covering_stage(
                "part-1",
                &format!("{criterion}\n\nTHIS UNIT OWNS the parser"),
                &cid,
            ),
            covering_stage(
                "part-2",
                &format!("{criterion}\n\nTHIS UNIT OWNS the view"),
                &cid,
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(coverage_gap(&stages, &[criterion]), None);
    }

    #[test]
    fn a_criterion_no_stage_is_stamped_with_or_copies_is_a_gap() {
        let criterion = "the report is rendered".to_string();
        let stages: BTreeMap<String, Stage> = [
            covering_stage("authored", "the report is rendered", ""),
            covering_stage("other", "something else", "c9-0000000000000000"),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            coverage_gap(&stages, std::slice::from_ref(&criterion)),
            None
        );
        let other = "the log is parsed".to_string();
        assert!(coverage_gap(&stages, &[criterion, other])
            .is_some_and(|gap| gap.contains("the log is parsed")));
    }

    #[test]
    fn a_check_in_stage_is_one_needing_a_fan_out_template() {
        let flow = workflow(&format!(
            "stages:\n{PLAN}  implement:\n    agent: worker\n    strategy: fan-out\n    needs: [plan]\n  checkin:\n    agent: worker\n    needs: [implement]\n  after-plan:\n    agent: worker\n    needs: [plan]\n  alone:\n    agent: worker\n  dangling:\n    agent: worker\n    needs: [gone]\n"
        ));
        let cases = [
            ("needs the fan-out template", "checkin", true),
            ("needs the producer only", "after-plan", false),
            ("needs nothing", "alone", false),
            ("needs a stage the workflow lacks", "dangling", false),
            ("the template itself", "implement", false),
        ];
        for (why, name, want) in cases {
            assert_eq!(is_check_in(&flow.stages[name], &flow.stages), want, "{why}");
        }
    }

    /// THE STAGES THAT PLAN are the producer and the plan-critique gate, each only where the workflow
    /// has it: never the template a plan fans out to, a review of what was built, a check-in, nor a
    /// review-only stage of a workflow that plans nothing.
    #[test]
    fn the_stages_that_plan_are_the_producer_and_the_gate_that_critiques_it() {
        let build = "  implement:\n    agent: worker\n    strategy: fan-out\n    needs: [plan]\n  \
                     checkin:\n    agent: worker\n    needs: [implement]\n  review:\n    \
                     needs: [implement]\n    adversary: a\n    adjudicator: j\n";
        let gate = "  plan-critique:\n    needs: [plan]\n    adversary: a\n    adjudicator: j\n";
        // (the case, the stages, those that plan)
        let rows: [(&str, String, &[&str]); 3] = [
            (
                "a plan and its critique",
                format!("{PLAN}{gate}{build}"),
                &["plan", "plan-critique"],
            ),
            (
                "a plan no gate critiques",
                format!("{PLAN}{build}"),
                &["plan"],
            ),
            ("no plan", format!("{gate}{build}"), &[]),
        ];
        for (case, stages, planning) in rows {
            let flow = workflow(&format!("stages:\n{stages}"));
            assert_eq!(planning_stages(&flow.stages), planning, "{case}");
        }
    }

    #[test]
    fn the_critic_is_the_plan_critique_gates_adversary_first() {
        for review in [
            "{ adversary: fallback }",
            "{ steps: [{ adversary: fallback }, { adjudicator: z }] }",
        ] {
            let wf = workflow(&format!(
                "defaults:\n  review: {review}\nstages:\n{PLAN}  plan-critique:\n    \
                 needs: [plan]\n    adversary: critic\n    adjudicator: judge\n"
            ));
            assert_eq!(critic_of(&wf).as_deref(), Some("critic"), "{review}");
        }
    }

    #[test]
    fn the_critic_falls_back_to_the_default_review_adversary() {
        let gate_without_adversary = workflow(&format!(
            "defaults:\n  review:\n    adversary: fallback\nstages:\n{PLAN}  plan-critique:\n    \
             needs: [plan]\n    adjudicator: judge\n"
        ));
        assert_eq!(
            critic_of(&gate_without_adversary).as_deref(),
            Some("fallback")
        );
        let no_gate = workflow(
            "defaults:\n  review:\n    adversary: fallback\nstages:\n  a:\n    agent: worker\n",
        );
        assert_eq!(critic_of(&no_gate).as_deref(), Some("fallback"));
    }

    #[test]
    fn a_workflow_naming_neither_key_has_no_critic() {
        let review_stage_only = workflow(&format!(
            "stages:\n{PLAN}  implement:\n    needs: [plan]\n    agent: worker\n  review:\n    \
             needs: [implement]\n    adversary: lens-adversary\n    adjudicator: judge\n"
        ));
        assert_eq!(
            critic_of(&review_stage_only),
            None,
            "a review stage that does not need the producer is not the plan-critique gate"
        );
        assert_eq!(
            critic_of(&workflow("stages:\n  a:\n    agent: worker\n")),
            None
        );
        assert_eq!(
            NO_CRITIC_CLAUSE,
            "the workflow names neither the plan-critique gate's adversary nor an adversary step \
             in defaults.review"
        );
    }

    /// THE SEATS of a spec's meeting (spec 229): the critic, the fan-out stage's agent, the
    /// declared test author, then each lens of `defaults.review`, each persona once. A workflow
    /// with no critic has none, whatever else it names.
    #[test]
    fn the_seats_are_the_critic_the_implementer_the_test_author_then_each_lens() {
        // A stage that fans out nothing and sorts ahead of the template, the template itself,
        // and a plan critique whose adversary is the critic and whose adjudicator has no seat.
        let stages = |implementer: &str| {
            format!(
                "stages:\n{PLAN}  checkin:\n    agent: closer\n    needs: [implement]\n  \
                 implement:\n    agent: {implementer}\n    strategy: fan-out\n    needs: [plan]\n  \
                 plan-critique:\n    needs: [plan]\n    adversary: critic\n    adjudicator: judge\n"
            )
        };
        let full = "defaults:\n  test_author: author\n  review:\n    lenses: [a, b]\n    \
                    adversary: other\n    adjudicator: chair\n";
        // (the case, the workflow, its seats)
        let rows: [(&str, String, &[&str]); 7] = [
            (
                "a persona in every place, in order",
                format!("{full}{}", stages("worker")),
                &["critic", "worker", "author", "a", "b"],
            ),
            (
                "the lenses of a panel declared as steps, step by step",
                format!(
                    "defaults:\n  review:\n    steps: [{{ lenses: [b] }}, {{ adversary: other }}, \
                     {{ lenses: [a, b] }}, {{ adjudicator: chair }}]\n{}",
                    stages("worker")
                ),
                &["critic", "worker", "b", "a"],
            ),
            (
                "the implementer is the critic and the test author is a lens",
                format!(
                    "defaults:\n  test_author: a\n  review:\n    lenses: [critic, a]\n{}",
                    stages("critic")
                ),
                &["critic", "a"],
            ),
            (
                "a critic read from defaults.review, with no gate",
                "defaults:\n  review:\n    lenses: [a]\n    adversary: critic\nstages:\n  \
                 implement:\n    agent: worker\n    strategy: fan-out\n"
                    .to_string(),
                &["critic", "worker", "a"],
            ),
            (
                "a critic and none of the others, a stage that does not fan out included",
                "defaults:\n  review:\n    adversary: critic\nstages:\n  a:\n    agent: worker\n"
                    .to_string(),
                &["critic"],
            ),
            (
                "no critic, with every other place filled",
                "defaults:\n  test_author: author\n  review:\n    lenses: [a]\n    \
                 adjudicator: chair\nstages:\n  implement:\n    agent: worker\n    \
                 strategy: fan-out\n"
                    .to_string(),
                &[],
            ),
            ("nothing at all", "stages: {}\n".to_string(), &[]),
        ];
        for (case, yaml, seats) in rows {
            assert_eq!(meeting_seats(&workflow(&yaml)), seats, "{case}");
        }
    }

    /// Under no gate adversary of its own, the critic is the first adversary step of
    /// `defaults.review`: the list form's rows, each over a workflow with no gate and one whose
    /// gate names no adversary. A key beside the list is not read, as `steps` does not read it.
    #[test]
    fn the_critic_is_the_first_adversary_step_of_a_listed_default_review() {
        let gate = "  plan-critique:\n    needs: [plan]\n    adjudicator: judge\n";
        let cases = [
            (
                "the one adversary step, after a lens step",
                "{ steps: [{ lenses: [a] }, { adversary: x }, { adjudicator: z }] }",
                Some("x"),
            ),
            (
                "the first of two adversary steps",
                "{ steps: [{ adversary: x }, { lenses: [a] }, { adversary: y }, { adjudicator: z }] }",
                Some("x"),
            ),
            (
                "the first of two steps with a lens step ahead of them",
                "{ steps: [{ lenses: [a] }, { adversary: y }, { adversary: x }] }",
                Some("y"),
            ),
            (
                "no adversary step",
                "{ steps: [{ lenses: [a] }, { adjudicator: z }] }",
                None,
            ),
            ("an empty list", "{ steps: [] }", None),
            (
                "the adversary key beside a list naming no adversary step",
                "{ adversary: m, steps: [{ lenses: [a] }, { adjudicator: z }] }",
                None,
            ),
        ];
        for (why, review, want) in cases {
            for stages in [PLAN.to_string(), format!("{PLAN}{gate}")] {
                let wf = workflow(&format!("defaults:\n  review: {review}\nstages:\n{stages}"));
                assert_eq!(critic_of(&wf).as_deref(), want, "{why}: {stages}");
            }
        }
    }

    /// Every field of `stage` by name, as its debug rendering. The destructure names every field,
    /// so a field added to `Stage` does not compile here until it is listed.
    fn stage_fields(stage: &Stage) -> Vec<(&'static str, String)> {
        let Stage {
            name,
            agent,
            agents,
            needs,
            strategy,
            partition,
            gates,
            adversary,
            adjudicator,
            review,
            autonomy,
            produces,
            coverage,
            on_pass,
            speculation_width,
            max_retries,
            baseline,
            criterion_id,
            episode,
            unmatched_fanout_proposal,
            run_at,
        } = stage;
        vec![
            ("name", format!("{name:?}")),
            ("agent", format!("{agent:?}")),
            ("agents", format!("{agents:?}")),
            ("needs", format!("{needs:?}")),
            ("strategy", format!("{strategy:?}")),
            ("partition", format!("{partition:?}")),
            ("gates", format!("{gates:?}")),
            ("adversary", format!("{adversary:?}")),
            ("adjudicator", format!("{adjudicator:?}")),
            ("review", format!("{review:?}")),
            ("autonomy", format!("{autonomy:?}")),
            ("produces", format!("{produces:?}")),
            ("coverage", format!("{coverage:?}")),
            ("on_pass", format!("{on_pass:?}")),
            ("speculation_width", format!("{speculation_width:?}")),
            ("max_retries", format!("{max_retries:?}")),
            ("baseline", format!("{baseline:?}")),
            ("criterion_id", format!("{criterion_id:?}")),
            ("episode", format!("{episode:?}")),
            (
                "unmatched_fanout_proposal",
                format!("{unmatched_fanout_proposal:?}"),
            ),
            ("run_at", format!("{run_at:?}")),
        ]
    }

    /// The fields every unit takes from its fan-out template: what runs it, how it is gated,
    /// integrated, scheduled and reviewed, whether its gate pauses for a human, how many
    /// candidates race it and how many attempts it gets.
    const INHERITED: &[&str] = &[
        "agent",
        "gates",
        "on_pass",
        "partition",
        "review",
        "autonomy",
        "speculation_width",
        "max_retries",
    ];

    /// The fields a unit never takes from its template: its identity, dependencies and coverage,
    /// which the baseline and the planner set per unit; its `run_at`, which the planner sets per
    /// unit; the fields that make a stage a fan-out template, a producer or a standalone review
    /// stage instead of a unit; and the run's own bookkeeping the conductor stamps.
    const NOT_INHERITED: &[&str] = &[
        "name",
        "needs",
        "coverage",
        "strategy",
        "produces",
        "agents",
        "adversary",
        "adjudicator",
        "baseline",
        "criterion_id",
        "episode",
        "unmatched_fanout_proposal",
        "run_at",
    ];

    /// A unit's inherited shape carries each [`INHERITED`] field of a template that sets every
    /// field, and leaves each [`NOT_INHERITED`] field at its default; every `Stage` field is in
    /// exactly one of the two.
    #[test]
    fn a_unit_takes_exactly_its_templates_inherited_fields() {
        let template = Stage {
            name: "implement".into(),
            agent: "worker".into(),
            agents: vec!["lens".into()],
            needs: vec!["plan".into()],
            strategy: "fan-out".into(),
            partition: "by-blast-radius".into(),
            gates: vec!["fmt".into()],
            adversary: "adversary".into(),
            adjudicator: "adjudicator".into(),
            review: crate::config::ReviewPanel {
                lenses: vec!["template-lens".into()],
                ..Default::default()
            },
            autonomy: "manual".into(),
            produces: "dag".into(),
            coverage: "each unit is implemented".into(),
            on_pass: "merge".into(),
            speculation_width: 3,
            max_retries: 5,
            baseline: true,
            criterion_id: "c1-0000000000000000".into(),
            episode: "plan#1".into(),
            unmatched_fanout_proposal: true,
            run_at: run_at_map([("worker", run_at(&["m1"], "high", "w", "plan/implementer#0"))]),
        };
        let shape = inherited_shape(&template);
        let fields = stage_fields(&template)
            .into_iter()
            .zip(stage_fields(&shape))
            .zip(stage_fields(&Stage::default()));
        for (((field, declared), (_, carried)), (_, default)) in fields {
            let inherited = INHERITED.contains(&field);
            assert_ne!(
                inherited,
                NOT_INHERITED.contains(&field),
                "`{field}` must be classified in exactly one of INHERITED and NOT_INHERITED"
            );
            assert_ne!(declared, default, "the template must set `{field}`");
            let (want, which) = if inherited {
                (declared, "the template's value")
            } else {
                (default, "its default")
            };
            assert_eq!(carried, want, "a unit's `{field}` must be {which}");
        }
    }

    #[test]
    fn validate_acyclic_detects_a_cycle() {
        // Item 10: the function formerly named `topo_sort` computed an order nobody
        // consumed; it is now `validate_acyclic`, a pure cycle check whose name matches
        // its behavior. It returns Ok for an acyclic DAG and Err for a cycle.
        let needing = |(name, need): (&str, &[&str])| {
            let needs = need.iter().map(|n| n.to_string()).collect();
            let stage = Stage {
                needs,
                ..Default::default()
            };
            (name.to_string(), stage)
        };
        let acyclic = [("a", &[][..]), ("b", &["a"])].map(needing).into();
        assert!(
            validate_acyclic(&acyclic).is_ok(),
            "an acyclic DAG must validate"
        );
        let cyclic = [("x", &["y"][..]), ("y", &["x"])].map(needing).into();
        assert!(
            validate_acyclic(&cyclic).is_err(),
            "a dependency cycle must be rejected"
        );
    }

    // NO UNGATED FAN-OUT UNIT PASSES SILENTLY (spec 103, criterion 2). These test
    // `assert_no_ungated_fanout_unit` DIRECTLY, with hand-built `stages`/
    // `fanout_criteria`/`fanout_template_gates`, never through `harvest_proposed`:
    // criterion 1 owns gate INHERITANCE (the union that is supposed to make an empty
    // result unreachable from that path); this criterion owns only the runtime guard
    // and must keep proving it independently of whatever inheritance does.

    /// Shared harness for the six cases below: puts `stage` alone into a `stages` map
    /// keyed by its own name, marks it the lone `ready` entry, and runs
    /// `assert_no_ungated_fanout_unit` against it with `fanout_criteria` and
    /// `fanout_template_gates`. Every case differs only in the stage shape, the
    /// template map, and the expected outcome, so the repeated wiring lives here once
    /// instead of six times over (the operator's strict-DRY convention).
    fn run_ungated_fanout_guard(
        stage: Stage,
        fanout_criteria: HashMap<String, HashSet<String>>,
        fanout_template_gates: HashMap<String, Vec<String>>,
    ) -> Result<(), Error> {
        let ready = vec![stage.name.clone()];
        let mut stages = BTreeMap::new();
        stages.insert(stage.name.clone(), stage);
        assert_no_ungated_fanout_unit(&stages, &ready, &fanout_criteria, &fanout_template_gates)
    }

    #[test]
    fn ungated_fanout_unit_under_a_gated_template_fails_the_step() {
        let mut fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        fanout_criteria.insert("implement".into(), ["crit-1".into()].into_iter().collect());
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), vec!["fmt".into(), "test".into()]);

        let err = run_ungated_fanout_guard(
            Stage {
                name: "u-a".into(),
                agent: "worker".into(),
                criterion_id: "crit-1".into(),
                gates: Vec::new(),
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        )
        .expect_err("an empty gate list under a gated template must fail the step");
        assert!(
            err.0.contains("u-a"),
            "the failure must name the ungated unit; got {:?}",
            err.0
        );
        assert!(
            err.0.contains("implement"),
            "the failure must name the template that declared gates; got {:?}",
            err.0
        );
    }

    #[test]
    fn ungated_fanout_unit_under_an_ungated_template_is_not_flagged() {
        // Empty template gates is a legitimate, authored, ungated workflow (a Design
        // constraint) - the guard must stay silent, not invent a violation.
        let mut fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        fanout_criteria.insert("implement".into(), ["crit-1".into()].into_iter().collect());
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), Vec::new());

        let outcome = run_ungated_fanout_guard(
            Stage {
                name: "u-a".into(),
                agent: "worker".into(),
                criterion_id: "crit-1".into(),
                gates: Vec::new(),
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        );
        assert!(
            outcome.is_ok(),
            "a template that itself declares no gates keeps running ungated"
        );
    }

    #[test]
    fn gated_fanout_unit_passes() {
        let mut fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        fanout_criteria.insert("implement".into(), ["crit-1".into()].into_iter().collect());
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), vec!["fmt".into()]);

        let outcome = run_ungated_fanout_guard(
            Stage {
                name: "u-a".into(),
                agent: "worker".into(),
                criterion_id: "crit-1".into(),
                gates: vec!["fmt".into()],
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        );
        assert!(
            outcome.is_ok(),
            "a unit that inherited its template's gates must spawn"
        );
    }

    #[test]
    fn non_fanout_stage_with_no_gates_is_never_flagged() {
        // A stage that never came from a gated fan-out template at all (its
        // criterion_id names no `fanout_criteria` entry) - e.g. the plan or
        // plan-critique infrastructure stages - is out of this guard's scope
        // entirely, gated or not.
        let fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), vec!["fmt".into()]);

        let outcome = run_ungated_fanout_guard(
            Stage {
                name: "plan".into(),
                agent: "planner".into(),
                produces: "dag".into(),
                gates: Vec::new(),
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        );
        assert!(
            outcome.is_ok(),
            "a stage outside every tracked fan-out template's criteria must never be flagged"
        );
    }

    #[test]
    fn unmatched_fanout_proposal_under_a_gated_template_fails_the_step() {
        // adv-u103c2-guard-blind-to-unmatched-subunit: a genuinely-new sub-unit
        // `harvest_proposed` adds resolves no baseline criterion, so its
        // `criterion_id` is empty and it can never match a `fanout_criteria` entry -
        // the loop above alone would silently pass it, gated template or not. The
        // positive `unmatched_fanout_proposal` marker closes exactly that hole.
        let fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), vec!["fmt".into(), "test".into()]);

        let err = run_ungated_fanout_guard(
            Stage {
                name: "new-subunit".into(),
                agent: "worker".into(),
                gates: Vec::new(),
                unmatched_fanout_proposal: true,
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        )
        .expect_err(
            "an unmatched-proposal sub-unit with an empty gate list under a gated \
             template must fail the step",
        );
        assert!(
            err.0.contains("new-subunit"),
            "the failure must name the ungated unit; got {:?}",
            err.0
        );
        assert!(
            err.0.contains("implement"),
            "the failure must name the template that declared gates; got {:?}",
            err.0
        );
    }

    #[test]
    fn unmatched_fanout_proposal_under_an_ungated_template_is_not_flagged() {
        // The Design's own carve-out applies to an unmatched-proposal sub-unit exactly
        // as it does to a matched one: a template that itself declares no gates keeps
        // running ungated, so the check must never fire against it.
        let fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        fanout_template_gates.insert("implement".into(), Vec::new());

        let outcome = run_ungated_fanout_guard(
            Stage {
                name: "new-subunit".into(),
                agent: "worker".into(),
                gates: Vec::new(),
                unmatched_fanout_proposal: true,
                ..Default::default()
            },
            fanout_criteria,
            fanout_template_gates,
        );
        assert!(
            outcome.is_ok(),
            "an unmatched-proposal sub-unit under a template that itself declares no \
             gates keeps running ungated"
        );
    }
}
