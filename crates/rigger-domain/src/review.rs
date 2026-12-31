//! The review logic: the fail-closed verdict-line reading on the result channel (re-exported from
//! [`crate::spawn`], where every lane reads it), the risk-tiered review-depth routing, the review rosters, the spec critique (spec 112): its
//! prompt, its finding lines and the record keyed on a spec's content hash, the union of every
//! pass recorded for the hash (spec 123); and a spec's meeting (spec 229): the record of a seat's
//! turn on the critique stream ([`turns`]) and where the meeting stands on one text ([`meeting`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::agent::SPAWN_BOUND_TOOLS;
pub use crate::config::{step_adjudicator, TIER_FULL, TIER_LIGHT};
use crate::config::{ReviewPanel, ReviewStep};
use crate::contextgraph::query::referenced_id;
use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_REVIEW_FINDING};
use crate::eventstore::{Error as StoreError, Event, EventStore, Position, TypeSelection};
use crate::ledger;
use crate::playbooks::fnv1a_64;
use crate::prompt_surface::{
    fill, CRITIQUE_FRAMING, CRITIQUE_OUTPUT_CONTRACT, CRITIQUE_RECORDED_FINDINGS,
    CRITIQUE_SPEC_TAIL,
};
use crate::questions::{self, is_about, made_at_a_terminal, Asked};
use crate::spawn::{
    attempt_of, last_verdict, latest_results_lenient, requests, result_of, review_step_role,
    spawn_id, spawn_role, unit_of, Adjudication, ReviewKind, SpawnEvent, SpawnRequest, SpawnResult,
    ROLE_ADVERSARY, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
pub use crate::spawn::{has_verdict_line, verdict_approves, VERDICT_APPROVE};

/// Match a glob `pattern` against a repo-relative `path` (spec 12, unit 3). `**` matches any
/// run of characters INCLUDING `/` (any number of path segments, and a trailing `/` is
/// optional so `a/**/b` also matches `a/b`); `*` matches any run EXCLUDING `/` (one path
/// segment); `?` matches a single non-`/` character; every other character is literal. Built
/// by translating the glob to an anchored regex; a malformed translation matches nothing.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let mut re = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    re.push_str(".*");
                    // Swallow the separator after `**` so `a/**/b` matches `a/b` (zero dirs).
                    if chars.peek() == Some(&'/') {
                        chars.next();
                    }
                } else {
                    re.push_str("[^/]*");
                }
            }
            '?' => re.push_str("[^/]"),
            '.' | '+' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' | '\\' => {
                re.push('\\');
                re.push(c);
            }
            _ => re.push(c),
        }
    }
    re.push('$');
    regex::Regex::new(&re)
        .map(|r| r.is_match(path))
        .unwrap_or(false)
}

/// Whether a `high_risk_paths` entry matches a blast-radius file (spec 03 / spec 13
/// unit 4). An entry matches by literal path PREFIX (so `src/` or `src/conductor`
/// flags `src/conductor.rs`) OR by the same glob semantics gate `inputs:` use (so
/// `specs/**` or `src/*.rs` work). Either match forces the FULL review panel even for
/// a small change - the "core trait / spec file" escape hatch the size threshold alone
/// would miss.
pub fn path_is_high_risk(pattern: &str, file: &str) -> bool {
    file.starts_with(pattern) || glob_matches(pattern, file)
}

/// The review tier a unit was routed to and the OBSERVABLE inputs that decided it
/// (spec 03 "adaptive review depth", spec 13 unit 4). Returned by [`route_review_tier`]
/// so `review_unit` can both run the chosen panel and LOG the routing decision with its
/// inputs ("every routing decision logged with its inputs").
pub struct TierRouting<'a> {
    /// The panel to run - the reduced light roster or the full panel.
    pub panel: &'a crate::config::ReviewPanel,
    /// [`TIER_LIGHT`] or [`TIER_FULL`].
    pub tier: &'static str,
    /// The unit's grounded blast-radius file count (the size signal).
    pub blast_radius: usize,
    /// The low-risk size threshold in effect (`0` when no policy is configured).
    pub threshold: usize,
    /// The first blast-radius file that matched a `high_risk_paths` entry, if any.
    pub high_risk_hit: Option<String>,
    /// Whether the grounded blast radius was EMPTY - no grounder configured, or a
    /// coverage query that grounded to zero files. An absent risk signal is
    /// UNASSESSABLE, so it fails SAFE to the FULL panel (never LIGHT): the size and
    /// high-risk-path signals can say nothing about a radius with no files, and a
    /// tiers-without-a-grounder workflow must not silently downgrade every unit to
    /// light. Recorded so the routing log shows WHY the full panel ran.
    pub empty_radius: bool,
    /// Whether the unit's gates FLAPPED - it needed remediation to reach green (the
    /// spec-13 "gate outcome" signal, observed as `attempt > 0`).
    pub flapped: bool,
    /// Whether a depth policy was configured at all. `false` means every unit runs the
    /// full panel unchanged and NOTHING is logged - the shipped default.
    pub policy: bool,
}

/// Route a unit's review to the LIGHT or FULL panel by its observable risk (spec 03
/// "adaptive review depth", spec 13 unit 4 "risk-tiered review depth"). `full` is the
/// unit's effective panel; when it carries no `tiers` depth policy every unit runs it
/// unchanged (`policy: false`). Otherwise the unit runs the FULL panel if ANY high-risk
/// signal holds - a blast-radius file matches a high-risk path, the blast-radius file
/// count EXCEEDS the threshold, the gates flapped, or the blast radius is EMPTY - and the
/// reduced LIGHT panel only when none of them do. The empty-radius arm is the FAIL-SAFE
/// default: an absent risk signal (no grounder configured, or a coverage query that
/// grounds to zero files) is unassessable, so it routes to FULL rather than LIGHT - the
/// size and high-risk-path signals can prove nothing about a radius with no files, and a
/// tiers-without-a-grounder workflow must never silently downgrade EVERY unit to light
/// (the safety mechanism fails SAFE, not OPEN). The size signal `blast_radius` is the
/// unit's `.safe` structural blast-radius view (spec 16 unit 3): on the STRUCTURAL
/// grounder it is the UNCAPPED structural-width superset, so `threshold` is a LIVE gate
/// over the change's true width and a `threshold >= 8` is NOT inert - any wider change
/// routes to the full panel; on the default / grep lane `.safe` equals the capped
/// grounded seed, so the threshold behaves exactly as it did before unit 3 (tune it to
/// the structural-width distribution - see
/// [`ReviewDepth::threshold`](crate::config::ReviewDepth::threshold)).
/// The adjudicator and the full gate suite stay mandatory on every tier
/// (config validation forces both the light AND the full panel to name an adjudicator; the
/// gates run outside the review), so a light-routed unit still gets its gating verdict -
/// only the adversary and the extra lenses flex. Pure over the panel + signals, so it is
/// unit-tested directly.
pub fn route_review_tier<'a>(
    full: &'a crate::config::ReviewPanel,
    blast_radius: &[String],
    flapped: bool,
) -> TierRouting<'a> {
    let depth = match full.depth() {
        None => {
            return TierRouting {
                panel: full,
                tier: TIER_FULL,
                blast_radius: blast_radius.len(),
                threshold: 0,
                high_risk_hit: None,
                empty_radius: blast_radius.is_empty(),
                flapped,
                policy: false,
            };
        }
        Some(d) => d,
    };
    let high_risk_hit = blast_radius
        .iter()
        .find(|f| {
            depth
                .high_risk_paths
                .iter()
                .any(|p| path_is_high_risk(p, f))
        })
        .cloned();
    let over_threshold = blast_radius.len() > depth.threshold;
    // An EMPTY grounded blast radius fails SAFE to the full panel: no grounder (or a
    // zero-grounding coverage query) leaves the size/high-risk-path signals with nothing
    // to assess, so routing LIGHT here would let a tiers-without-a-grounder workflow
    // silently downgrade EVERY unit's review - a fail-OPEN in a safety mechanism. Full is
    // the only defensible default when risk cannot be measured.
    let empty_radius = blast_radius.is_empty();
    let full_panel = empty_radius || high_risk_hit.is_some() || over_threshold || flapped;
    let tier = if full_panel { TIER_FULL } else { TIER_LIGHT };
    TierRouting {
        panel: full.at_tier(tier),
        tier,
        blast_radius: blast_radius.len(),
        threshold: depth.threshold,
        high_risk_hit,
        empty_radius,
        flapped,
        policy: true,
    }
}

/// The verdict value that rejects: the one a spec critique derives when its union holds a
/// BLOCKING finding ([`Critique::verdict`]). Like [`VERDICT_APPROVE`], every surface that names
/// the word reads this const instead of spelling it.
pub const VERDICT_REJECT: &str = "reject";

/// Whether an event VALUE emitted via `rigger_emit` carries an approve-shaped verdict
/// (spec 18, unit 3). Serializes the value to its one-line JSON and runs it through
/// [`verdict_approves`], so the SINGLE approve-recognition authority judges an emitted
/// verdict exactly as it judges a result-channel one - the runtime backstop cannot drift
/// from the gate it protects.
pub fn emitted_verdict_approves(v: &Value) -> bool {
    verdict_approves(&serde_json::to_string(v).unwrap_or_default())
}

/// The ALREADY-INTEGRATED unit an adjudicator's verdict names as the COMPENSATION target
/// (spec 12, unit 4): the `compensate` field (a unit id) on the last JSON verdict line that
/// carries a non-empty one, or `None`. A later unit's review that proves a PRIOR integrated
/// unit wrong names it here; the conductor then reverts that unit's integrating commit(s)
/// and re-enters it into remediation. Parsed INDEPENDENTLY of the approve/reject verdict -
/// a review may approve the CURRENT unit's own work yet still name an integrated unit as the
/// real defect source. A missing or unparseable field is simply no compensation, never a
/// silent one.
pub fn verdict_compensates(output: &str) -> Option<String> {
    for line in output.lines().rev() {
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            if let Some(target) = v.get("compensate").and_then(|x| x.as_str()) {
                let target = target.trim();
                if !target.is_empty() {
                    return Some(target.to_string());
                }
            }
        }
    }
    None
}

/// The routed review roster of the step at `index` in `steps` (spec 67, criterion 4): the role
/// token `mint` spells for every agent of every step before it, in step order (a lens step's
/// agents in declared order), each minted with its step's [`ReviewKind`] and that step's 1-based
/// ordinal among the steps of its kind. A lens step reviews independently of the others, so
/// its roster is empty. `index` may be `steps.len()`, the roster a step appended after them
/// would carry. Pure over the steps of the panel the conductor actually routed to (light or
/// full), so the driver names EXACTLY the spawns a reviewer grounds against, never a guessed
/// set.
pub fn step_roster(
    steps: &[ReviewStep],
    index: usize,
    mint: impl Fn(ReviewKind, &str, u32) -> String,
) -> Vec<String> {
    if let Some(ReviewStep::Lenses(_)) = steps.get(index) {
        return Vec::new();
    }
    let mut roster = Vec::new();
    for (earlier, step) in steps.iter().enumerate().take(index) {
        let (kind, k) = (step.kind(), step_ordinal(steps, earlier));
        roster.extend(step.agents().iter().map(|agent| mint(kind, agent, k)));
    }
    roster
}

/// The 1-based ordinal of `steps[index]` among the steps of its kind, the `k` of
/// [`review_step_role`]: a pure function of the sequence and the index, so a resumed process
/// counts what the first one counted.
pub fn step_ordinal(steps: &[ReviewStep], index: usize) -> u32 {
    let kind = steps[index].kind();
    let earlier = steps[..index].iter().filter(|step| step.kind() == kind);
    earlier.count() as u32 + 1
}

/// The adversary's routed review roster: the [`step_roster`] of an adversary step after a lens
/// step of `lenses`, so each lens agent's [`lens_role`](crate::spawn::lens_role) token, the one
/// a `ReviewFinding.by` already carries. It is [`adjudicator_roster`] with no adversary.
pub fn review_roster(lenses: &[String]) -> Vec<String> {
    adjudicator_roster(lenses, "")
}

/// The adjudicator's routed review roster: the [`step_roster`], minted by [`review_step_role`],
/// of an adjudicator step after a lens step of `lenses` and an adversary step when
/// `adversary_id` is set, so [`review_roster`]'s lens roster plus [`ROLE_ADVERSARY`] only when
/// an adversary ran - never a fabricated entry for a panel with no adversary (e.g. a reduced
/// light tier).
pub fn adjudicator_roster(lenses: &[String], adversary_id: &str) -> Vec<String> {
    let steps = ReviewPanel {
        lenses: lenses.to_vec(),
        adversary: adversary_id.to_string(),
        ..Default::default()
    }
    .steps();
    step_roster(&steps, steps.len(), review_step_role)
}

/// The spec critique prompt (spec 112): the task framing with the voided-duties clause
/// ([`CRITIQUE_FRAMING`]), the output contract ([`CRITIQUE_OUTPUT_CONTRACT`]), and the spec path
/// and its text verbatim as the tail ([`CRITIQUE_SPEC_TAIL`]) - in that order. With `recorded`
/// findings (spec 123), the [`CRITIQUE_RECORDED_FINDINGS`] clause and one line per finding, its
/// [`summary`](CritiqueFinding::summary), in the order given, then a blank line, stand between
/// the output contract and the tail. With questions already `asked` about the spec (spec 201), what
/// every agent started on it is told of them, the answer that stands for each included
/// ([`questions::told`]), then a blank line, stand right before the tail. With neither, the output
/// contract runs straight into the tail. The critic is shown no way to raise a question: its own
/// stay in its critique. The method stands in the critic's persona; a persona without it still
/// critiques under the output contract.
pub fn spec_critique_prompt<'a>(
    spec_path: &str,
    spec_text: &str,
    recorded: impl IntoIterator<Item = &'a CritiqueFinding>,
    asked: &[Asked],
) -> String {
    let lines: String = recorded
        .into_iter()
        .map(|finding| format!("{}\n", finding.summary()))
        .collect();
    let recorded = if lines.is_empty() {
        String::new()
    } else {
        format!("{CRITIQUE_RECORDED_FINDINGS}\n{lines}\n")
    };
    let mut told = questions::told(asked);
    if !told.is_empty() {
        told.push_str("\n\n");
    }
    let tail = fill(
        CRITIQUE_SPEC_TAIL,
        &[("spec_path", spec_path), ("spec_text", spec_text)],
    );
    format!("{CRITIQUE_FRAMING}{CRITIQUE_OUTPUT_CONTRACT}{recorded}{told}{tail}")
}

/// The tools the critic runs with, in place of its persona's own: it reads and looks things up
/// in the graph, and can neither build nor record.
pub const CRITIC_TOOLS: [&str; 5] = [
    "Read",
    "Glob",
    "mcp__rigger__rigger_graph",
    "mcp__rigger__rigger_ground",
    "mcp__rigger__rigger_peers",
];

/// Every editing tool, each with the `tool_input` field naming the path it writes: the tools a
/// spawn's write guard matches and judges by that path, and the critic is denied.
pub const EDITING_TOOLS: [(&str, &str); 4] = [
    ("Edit", "file_path"),
    ("MultiEdit", "file_path"),
    ("Write", "file_path"),
    ("NotebookEdit", "notebook_path"),
];

/// The tools the critic is denied, whatever the operator's own settings allow (a deny wins over
/// every allow source): every tool that builds, records or edits - the shell, the fan-out tools,
/// the search tool the critic reads through the graph instead, every editing tool, and the
/// recording tools of the spawn's own rigger server.
pub const CRITIC_DENIED_TOOLS: [&str; 11] = [
    "Bash",
    "Agent",
    "Task",
    "Grep",
    EDITING_TOOLS[0].0,
    EDITING_TOOLS[1].0,
    EDITING_TOOLS[2].0,
    EDITING_TOOLS[3].0,
    SPAWN_BOUND_TOOLS[0],
    SPAWN_BOUND_TOOLS[1],
    SPAWN_BOUND_TOOLS[2],
];

/// The `by` a critique finding's graph copy carries.
pub const SPEC_CRITIC: &str = "spec-critic";

/// The prefix of a critique run's id; the hash follows it.
const CRITIQUE_RUN_PREFIX: &str = "critique-";

/// A spec text's content hash: [`fnv1a_64`] over its raw bytes, as 16 lowercase hex digits. Any
/// byte change is new text. The only place a critique hash is rendered.
pub fn critique_hash(text: &str) -> String {
    format!("{:016x}", fnv1a_64(text.as_bytes()))
}

/// The critique run (and unit) of a hash: `critique-<hash>`.
pub fn critique_unit(hash: &str) -> String {
    format!("{CRITIQUE_RUN_PREFIX}{hash}")
}

/// The critic's spawn id for a hash at `attempt`: the adversary of the hash's critique run.
pub fn critique_spawn_id(hash: &str, attempt: u32) -> String {
    spawn_id(&critique_unit(hash), ROLE_ADVERSARY, attempt)
}

/// Whether a scratch directory name is a critique run's: `critique-` and a 16-lowercase-hex-digit
/// hash, the shape [`critique_unit`] renders.
pub fn is_critique_run(name: &str) -> bool {
    name.strip_prefix(CRITIQUE_RUN_PREFIX).is_some_and(|hash| {
        hash.len() == 16
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// The attempt a critique spawn id of `hash` carries, or `None` when `id` is not exactly
/// [`critique_spawn_id`] of the hash at some attempt: the ordinal the id grammar's own reader
/// ([`attempt_of`]) returns, kept only when minting it back gives `id` itself.
fn critique_attempt(id: &str, hash: &str) -> Option<u32> {
    let attempt = attempt_of(id);
    (critique_spawn_id(hash, attempt) == id).then_some(attempt)
}

/// One finding line of a critique, as the critic wrote it, with the id the record gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CritiqueFinding {
    /// `sc-<hash>-<attempt>-<k>`, `k` the 1-based order of the finding line.
    pub id: String,
    /// Whether the line's severity is `BLOCKING` (else `NON-BLOCKING`).
    pub blocking: bool,
    /// The critic's own label for the finding (the first field).
    pub critic: String,
    /// The criterion number or Design block title the finding cites.
    pub location: String,
    /// The exact reading that breaks.
    pub reading: String,
    /// The smallest Design change that closes it.
    pub fix: String,
}

impl CritiqueFinding {
    /// The finding without its critic label: `<severity> | <location> | <reading> | <fix>`.
    pub fn summary(&self) -> String {
        let severity = if self.blocking {
            "BLOCKING"
        } else {
            "NON-BLOCKING"
        };
        format!(
            "{severity} | {} | {} | {}",
            self.location, self.reading, self.fix
        )
    }
}

/// The finding lines of a critic's `output`, in order, with their record ids. A line is a finding
/// when, once trimmed and stripped of one leading and one trailing pipe, it splits on `|` into at
/// least five fields whose trimmed second is exactly `BLOCKING` or `NON-BLOCKING`; the fields past
/// the fourth are joined back with `|` into the fix. Every other line is prose.
pub fn critique_findings(output: &str, hash: &str, attempt: u32) -> Vec<CritiqueFinding> {
    let mut findings = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let line = line.strip_prefix('|').unwrap_or(line);
        let line = line.strip_suffix('|').unwrap_or(line);
        let fields: Vec<&str> = line.split('|').collect();
        if fields.len() < 5 {
            continue;
        }
        let blocking = match fields[1].trim() {
            "BLOCKING" => true,
            "NON-BLOCKING" => false,
            _ => continue,
        };
        findings.push(CritiqueFinding {
            id: format!("sc-{hash}-{attempt}-{}", findings.len() + 1),
            blocking,
            critic: fields[0].trim().to_string(),
            location: fields[2].trim().to_string(),
            reading: fields[3].trim().to_string(),
            fix: fields[4..].join("|").trim().to_string(),
        });
    }
    findings
}

/// One pass of a spec's critique (spec 123): a critic spawn's recorded result that passed the
/// authority ([`critique_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CritiquePass {
    /// The global log position of its `SpawnResult`.
    pub position: Position,
    /// The attempt the critic ran at.
    pub attempt: u32,
    /// The verdict value as the critic wrote it, which the authority ([`judged`]) checked against
    /// the findings; the critique's verdict is derived from the union ([`Critique::verdict`]),
    /// never read from a pass.
    pub verdict: String,
    /// Its finding lines, in order.
    pub findings: Vec<CritiqueFinding>,
}

/// A spec's critique (spec 123, THE RECORD IS THE UNION): the record of every pass of its hash,
/// read from the store on every read ([`read_critique`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Critique {
    /// Every pass, in pass order: ascending attempt, one pass per attempt.
    pub passes: Vec<CritiquePass>,
}

impl Critique {
    /// The union of the passes' findings: every pass's finding lines, in pass order and each
    /// pass's in line order, under the ids that pass minted.
    pub fn findings(&self) -> impl Iterator<Item = &CritiqueFinding> {
        self.passes.iter().flat_map(|pass| &pass.findings)
    }

    /// The derived verdict: [`VERDICT_REJECT`] when the union holds a BLOCKING finding, else
    /// [`VERDICT_APPROVE`], whatever verdict any pass wrote.
    pub fn verdict(&self) -> &'static str {
        if holds_blocking(self.findings()) {
            VERDICT_REJECT
        } else {
            VERDICT_APPROVE
        }
    }

    /// Whether the critique is EXHAUSTED (spec 123): some pass, at any position, carries no
    /// finding line, so a pass found nothing to add. A critique with no pass is not.
    pub fn exhausted(&self) -> bool {
        self.passes.iter().any(|pass| pass.findings.is_empty())
    }
}

/// Whether `findings` hold a BLOCKING line: the one rule [`Critique::verdict`] derives a reject
/// from, and the authority ([`judged`]) holds a pass that does not approve to.
fn holds_blocking<'a>(findings: impl IntoIterator<Item = &'a CritiqueFinding>) -> bool {
    findings.into_iter().any(|finding| finding.blocking)
}

/// THE AUTHORITY over one recorded `SpawnResult` event: it is a pass of `hash`'s critique when its
/// id is the hash's critic spawn at some attempt, its error is empty, its output carries a verdict
/// line, and a verdict that does not approve comes with at least one BLOCKING finding. `Err` says
/// why it is not one.
pub fn critique_of(event: &Event, hash: &str) -> Result<CritiquePass, String> {
    let result = SpawnResult::from_event(event)
        .map_err(|e| format!("the recorded result is unreadable: {e}"))?;
    let (attempt, verdict, findings) = judged(&result, hash)?;
    Ok(CritiquePass {
        position: event.position,
        attempt,
        verdict,
        findings,
    })
}

/// The authority's judgment of one decoded result: its attempt, verdict and findings when it is a
/// critique of `hash`, else why it is not one.
fn judged(result: &SpawnResult, hash: &str) -> Result<(u32, String, Vec<CritiqueFinding>), String> {
    let attempt = critique_attempt(&result.id, hash)
        .ok_or_else(|| format!("{} is not a critique spawn of {hash}", result.id))?;
    if !result.error.is_empty() {
        return Err(format!("the critic's spawn failed: {}", result.error));
    }
    let verdict = last_verdict(&result.output)
        .ok_or_else(|| "the critic's output carries no verdict line".to_string())?;
    let findings = critique_findings(&result.output, hash, attempt);
    if !verdict_approves(&result.output) && !holds_blocking(&findings) {
        return Err(format!(
            "the critic's verdict {verdict:?} does not approve, yet its output carries no \
             BLOCKING finding line"
        ));
    }
    Ok((attempt, verdict, findings))
}

/// The passes of `hash` among `results` (spec 123, A PASS AND EXHAUSTION), keyed and so ordered by
/// attempt: each spawn id's latest result in `results` ([`latest_results_lenient`], a later result
/// of the id displacing an earlier one) that the authority ([`critique_of`]) accepts as a pass of
/// the hash, one spawn id per attempt. A result that cannot be read is skipped, since no spawn id
/// can be read from it.
fn passes(results: &[Event], hash: &str) -> BTreeMap<u32, CritiquePass> {
    latest_results_lenient(results)
        .into_values()
        .filter_map(|event| critique_of(event, hash).ok())
        .map(|pass| (pass.attempt, pass))
        .collect()
}

/// The `SpawnResult` events of `store`'s run stream (the critique's own store): one typed read,
/// materializing no other event.
fn critique_results(store: &dyn EventStore) -> Result<Vec<Event>, StoreError> {
    store.read_stream_typed(
        crate::run::STREAM,
        0,
        TypeSelection::Only(&[TYPE_SPAWN_RESULT]),
    )
}

/// Read the critique of `hash` from `store` (the critique's own store): the record of every pass
/// of the hash ([`passes`]), from one typed read of the `SpawnResult` events of its run stream,
/// materializing no other event; `None` when the hash has no pass.
pub fn read_critique(store: &dyn EventStore, hash: &str) -> Result<Option<Critique>, StoreError> {
    let recorded: Vec<CritiquePass> = passes(&critique_results(store)?, hash)
        .into_values()
        .collect();
    Ok((!recorded.is_empty()).then_some(Critique { passes: recorded }))
}

/// What `store` (the critique's own store) answers for the critic's spawn of `hash` at `attempt`
/// once it returned, from one typed read: the spawn's own pass ([`passes`]), never the union nor
/// another attempt's, else why it brought none ([`why_no_critique`]), `None` when the spawn
/// recorded no result.
pub fn read_spawned_critique(
    store: &dyn EventStore,
    hash: &str,
    attempt: u32,
) -> Result<Result<CritiquePass, Option<String>>, StoreError> {
    let results = critique_results(store)?;
    Ok(passes(&results, hash)
        .remove(&attempt)
        .ok_or_else(|| why_no_critique(&results, hash, attempt)))
}

/// Why the critic's spawn of `hash` at `attempt` brought no pass: its latest result among
/// `results` ([`result_of`]) judged by the authority, `None` when it recorded none. A result on
/// the stream that cannot be read is the why, since the spawn's own result cannot be told apart.
fn why_no_critique(results: &[Event], hash: &str, attempt: u32) -> Option<String> {
    match result_of(results, &critique_spawn_id(hash, attempt)) {
        Ok(result) => result.and_then(|result| judged(&result, hash).err()),
        Err(e) => Some(format!(
            "a result recorded on the critique stream is unreadable: {e}"
        )),
    }
}

/// The attempt the next critic spawn of `hash` runs at: how many `SpawnRequested` events `store`
/// (the critique's own store) already records for the hash, read by type. A request with no
/// result, or with a result that is no critique, still counts, so the next call runs the next
/// attempt; a request that cannot be read fails the count, so an attempt id is never reused.
pub fn next_critique_attempt(store: &dyn EventStore, hash: &str) -> Result<u32, StoreError> {
    let events = store.read_stream_typed(
        crate::run::STREAM,
        0,
        TypeSelection::Only(&[TYPE_SPAWN_REQUESTED]),
    )?;
    critique_requests(&events, hash).map_err(|e| {
        StoreError::Backend(format!(
            "a spawn request recorded on the critique stream is unreadable: {e}"
        ))
    })
}

/// How many of the spawn requests among `events` ([`requests`], one per `SpawnRequested` event,
/// so a re-parked id counts once per park) request a critic spawn of `hash`.
fn critique_requests(events: &[Event], hash: &str) -> Result<u32, serde_json::Error> {
    let mut requested = 0;
    for request in requests(events)? {
        if critique_attempt(&request.id, hash).is_some() {
            requested += 1;
        }
    }
    Ok(requested)
}

/// The `ReviewFinding` payload that copies a critique finding into the graph, about the spec.
pub fn finding_copy(finding: &CritiqueFinding, spec: &str) -> Value {
    serde_json::json!({
        "id": finding.id,
        "by": SPEC_CRITIC,
        "summary": finding.summary(),
        "about": [spec],
    })
}

/// The root a spec path is made relative to: the repository (`repo`, the main worktree's root)
/// when there is one, else `cwd`, the project root holding `.rigger/`.
pub fn spec_root(cwd: &Path, repo: &str) -> PathBuf {
    if repo.is_empty() {
        cwd.to_path_buf()
    } else {
        PathBuf::from(repo)
    }
}

/// `path`'s components resolved lexically: `.` dropped, `..` popping its parent, `None` when a
/// `..` climbs above the start. No filesystem access.
fn lexical_parts(path: &Path) -> Option<Vec<String>> {
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(parts)
}

/// A spec path made relative to `root`, lexically (no filesystem access, so a symlinked absolute
/// spelling reads as outside): `.` components dropped, `..` resolved, an absolute path stripped
/// of `root` component by component, the rest joined with `/`. `None` is the outside verdict: an
/// absolute path not under `root`, or a `..` that climbs above it.
pub fn normalize_spec_path(root: &Path, path: &str) -> Option<String> {
    let path = Path::new(path);
    let parts = lexical_parts(path)?;
    let relative = if path.is_absolute() {
        parts
            .strip_prefix(lexical_parts(root)?.as_slice())?
            .to_vec()
    } else {
        parts
    };
    Some(relative.join("/"))
}

/// The name of the spec at `path`: its place in the project at `root` ([`normalize_spec_path`]),
/// or, for one outside the project, `path` as it was given. A question names its spec by it, and
/// two paths name one spec when their names are equal.
pub fn spec_name(root: &Path, path: &str) -> String {
    normalize_spec_path(root, path).unwrap_or_else(|| path.to_string())
}

/// The string entries of a JSON array, none when `value` is no array.
fn string_entries(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Whether the `DecisionMade` data `decision` governs the spec at `spec`: one of its `governs`, read
/// as the id it names ([`referenced_id`], so a citation of lines of the spec names the spec), and
/// `spec` name one spec of the project at `root` ([`spec_name`]).
pub fn governs_spec(decision: &Value, spec: &str, root: &Path) -> bool {
    let spec = spec_name(root, spec);
    string_entries(&decision["governs"])
        .any(|governed| spec_name(root, referenced_id(governed)) == spec)
}

/// The open BLOCKING findings of `critique` (spec 112, A NEW RUN IS REFUSED UNTIL ITS CRITIQUE IS
/// CLEAN): the ids of the union's BLOCKING findings, in pass and finding order, minus every id
/// named in the `resolves` of a `DecisionMade` among `decisions` that the store recorded after the
/// result of the pass that minted the id (a greater position) and which governs `spec`
/// ([`governs_spec`]). An id the critique does not hold is
/// ignored, and supersession is not read: a recorded resolution stands until the text changes.
pub fn open_findings(
    critique: &Critique,
    decisions: &[Event],
    spec: &str,
    root: &Path,
) -> Vec<String> {
    let resolutions: Vec<(Position, String)> = decisions
        .iter()
        .filter(|event| event.type_ == TYPE_DECISION_MADE)
        .filter_map(|event| Some((event.position, event.decode::<Value>()?)))
        .filter(|(_, decision)| governs_spec(decision, spec, root))
        .flat_map(|(position, decision)| {
            string_entries(&decision["resolves"])
                .map(|id| (position, id.to_string()))
                .collect::<Vec<_>>()
        })
        .collect();
    critique
        .passes
        .iter()
        .flat_map(|pass| {
            pass.findings
                .iter()
                .filter(|finding| {
                    finding.blocking
                        && !resolutions
                            .iter()
                            .any(|(position, id)| *position > pass.position && *id == finding.id)
                })
                .map(|finding| finding.id.clone())
        })
        .collect()
}

/// The words of a turn of a seat that has nothing to say on the text.
const NOTHING_TO_ADD: &str = "Nothing to add.";

/// What the role token of a turn's spawn opens with, before its seat's persona id: no pass of the
/// critique, recorded under [`ROLE_ADVERSARY`] whatever its critic is called, reads as a turn.
const SEAT_ROLE_PREFIX: &str = "seat:";

/// The spawn id of a turn of the persona `seat` on the text of `hash`, `attempt` telling its turns
/// on that text apart. The turn's record is this spawn's request, its title the spec's path and its
/// roster ([`SpawnRequest::reviews`]) the seats the meeting is held with, and its result, on the
/// critique's own stream, where [`turns`] reads it.
pub fn turn_spawn_id(hash: &str, seat: &str, attempt: u32) -> String {
    let role = format!("{SEAT_ROLE_PREFIX}{seat}");
    spawn_id(&critique_unit(hash), &role, attempt)
}

/// One turn of a spec's meeting (spec 229): the words of one seat on one text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The persona id of the seat.
    pub seat: String,
    /// The hash of the text ([`critique_hash`]).
    pub hash: String,
    /// The log position the turn was started at: what was recorded before it, its seat was handed.
    pub started: Position,
    /// The log position its words were recorded at.
    pub recorded: Position,
    pub words: String,
}

impl Turn {
    /// Whether the turn is a remark: its words, the blank space around them aside, are anything but
    /// [`NOTHING_TO_ADD`].
    pub fn is_remark(&self) -> bool {
        self.words.trim() != NOTHING_TO_ADD
    }
}

/// One request of a turn on the text of `hash`, whether its words came back, it failed or it is
/// still under way: the persona ids of the `seats` the meeting was then held with, and its log
/// position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub hash: String,
    pub seats: Vec<String>,
    pub at: Position,
}

/// The turns of a spec's meeting on every text of it, as [`turns`] reads them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turns {
    /// Every turn its seat has had, in the order their words were recorded.
    pub said: Vec<Turn>,
    /// Every request of a turn, in log order.
    pub started: Vec<Start>,
}

/// The turns of the meeting of the spec at `spec`, a path in the project at `root`, on whichever
/// text. `critiques` is the critique's own stream, in log order. A seat has had a turn once a result
/// with words and no error is recorded of a spawn [`turn_spawn_id`] names, requested for that path.
/// The turn starts where its id was first requested: two calls at once can request one id, and the
/// words of either then count as said with no more than the first was handed. A record that cannot
/// be read is no turn.
pub fn turns(critiques: &[Event], spec: &str, root: &Path) -> Turns {
    let spec = spec_name(root, spec);
    let started_by = |event: &Event| {
        let request = SpawnRequest::from_event(event).ok()?;
        let hash = unit_of(&request.id)?.strip_prefix(CRITIQUE_RUN_PREFIX)?;
        let seat = spawn_role(&request.id).strip_prefix(SEAT_ROLE_PREFIX)?;
        let turn = Turn {
            seat: seat.to_string(),
            hash: hash.to_string(),
            started: event.position,
            recorded: event.position,
            words: String::new(),
        };
        (spec_name(root, &request.title) == spec).then_some((request.id, request.reviews, turn))
    };
    let mut first: BTreeMap<String, Turn> = BTreeMap::new();
    let mut turns = Turns {
        said: Vec::new(),
        started: Vec::new(),
    };
    for event in critiques {
        if event.type_ == TYPE_SPAWN_REQUESTED {
            if let Some((id, seats, turn)) = started_by(event) {
                turns.started.push(Start {
                    hash: turn.hash.clone(),
                    seats,
                    at: event.position,
                });
                first.entry(id).or_insert(turn);
            }
        } else if event.type_ == TYPE_SPAWN_RESULT {
            let said = SpawnResult::from_event(event).ok();
            let said = said.filter(|said| !said.is_error() && !said.output.trim().is_empty());
            turns.said.extend(said.and_then(|said| {
                Some(Turn {
                    recorded: event.position,
                    words: said.output,
                    ..first.get(&said.id)?.clone()
                })
            }));
        }
    }
    turns
}

/// WHERE A SPEC'S MEETING STANDS on one text (spec 229), as [`meeting`] reads it. Every seat has had
/// a turn on a text that is settled or closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Meeting {
    /// At some moment no seat owed a turn on the text.
    Settled,
    /// Its author closed the meeting on the text while the seats `owed`, in seat order, owed a turn.
    Closed { owed: Vec<String> },
    /// The text is neither.
    Owing {
        /// The seats that owe a turn on it, in seat order.
        seats: Vec<String>,
        /// Whether every seat has had a turn on it, so that a close recorded now counts: a seat
        /// removed before it had one is waited for until a turn is started without it, which the
        /// next call does.
        all_spoke: bool,
        /// The seats that had had no turn on it when its last close was recorded, which is why that
        /// close does not count; empty where none was recorded.
        unheard_at_close: Vec<String>,
    },
}

/// THE ONE READING of where the meeting of the spec at `spec`, a path in the project at `root`,
/// stands on the text of `hash`, with `seats` the persona ids of the seats the workflow names now,
/// in seat order: the critic first, so never none. `turns` are the meeting's ([`turns`]), `decisions`
/// hold every decision of the project's record, and `asked` every question on it, as
/// [`questions::asked`] folds them, since one now about another spec may have been about this one.
/// A caller that reads the turns first misses no decision or question that a later turn it counts
/// was started after.
///
/// The record is read event by event, and the first moment that settles or closes the text decides:
/// nothing recorded later undoes it, nor makes a close count that did not when it was recorded.
///
/// - A SEAT OWES A TURN when it has none on the text, when its last, the one started later, is a
///   remark, or when, since that one was started, another seat's remark on the text was recorded, a
///   terminal's decision governing the spec ([`made_at_a_terminal`], [`governs_spec`]), a statement
///   of a question about it, or an answer to one that says something. The critic's first turn on a
///   text is a cold read, handed nothing a seat said, so any remark on the text counts as recorded
///   since it.
/// - THE TEXT IS SETTLED once no seat owes a turn.
/// - A CLOSE is such a decision that names the text's critique ([`critique_unit`]) in `resolves`. It
///   counts when every seat had had a turn on the text by then: each named now, and each the last
///   turn started on the text before it names ([`Start`]), so that removing a seat that had not
///   spoken makes no earlier close count. A seat no turn started before the close names is on no
///   record of it. One that does not count is a decision like any other.
pub fn meeting(
    seats: &[String],
    turns: &Turns,
    decisions: &[Event],
    asked: &[Asked],
    spec: &str,
    root: &Path,
    hash: &str,
) -> Meeting {
    let on_text: Vec<&Turn> = (turns.said.iter())
        .filter(|turn| turn.hash == hash)
        .collect();
    // Where each record that calls every seat back stands, and which of them close the text.
    let mut calls: Vec<Position> = Vec::new();
    let mut closes: Vec<Position> = Vec::new();
    let critique = critique_unit(hash);
    for event in decisions {
        let ruling = made_at_a_terminal(event).filter(|ruling| governs_spec(ruling, spec, root));
        let Some(ruling) = ruling else { continue };
        calls.push(event.position);
        if string_entries(&ruling["resolves"]).any(|id| id == critique) {
            closes.push(event.position);
        }
    }
    let name = spec_name(root, spec);
    for question in asked {
        let stated = question.stated.iter();
        let of_the_spec = stated.filter(|stated| spec_name(root, &stated.spec) == name);
        calls.extend(of_the_spec.map(|stated| stated.position));
        if is_about(question, spec, root) {
            let settling = question
                .answers
                .iter()
                .filter(|answer| answer.says.is_some());
            calls.extend(settling.map(|answer| answer.position));
        }
    }

    // Each of these reads what was recorded before the position `until`.
    let last_turn = |seat: &str, until: Position| {
        let had = (on_text.iter()).filter(|turn| turn.seat == seat && turn.recorded < until);
        had.max_by_key(|turn| (turn.started, turn.recorded))
    };
    let owes = |seat: &str, until: Position| {
        let Some(last) = last_turn(seat, until) else {
            return true;
        };
        let is_cold = seat == seats[0] && last_turn(seat, last.started).is_none();
        let since = |at: Position| at > last.started && at < until;
        let unheard = |turn: &&Turn| {
            let another = turn.seat != seat && seats.contains(&turn.seat);
            let handed = !is_cold && turn.recorded < last.started;
            another && turn.is_remark() && turn.recorded < until && !handed
        };
        last.is_remark() || calls.iter().any(|at| since(*at)) || on_text.iter().any(unheard)
    };
    let owing = |until: Position| -> Vec<String> {
        let owing = seats.iter().filter(|seat| owes(seat, until));
        owing.cloned().collect()
    };
    let unspoken = |until: Position| -> Vec<String> {
        let mut started = turns.started.iter();
        let held_with = started.rfind(|start| start.hash == hash && start.at < until);
        let removed = held_with
            .into_iter()
            .flat_map(|start| &start.seats)
            .filter(|seat| !seats.contains(seat));
        let seated = seats.iter().chain(removed);
        seated
            .filter(|seat| last_turn(seat, until).is_none())
            .cloned()
            .collect()
    };

    // Only a turn can leave no seat owing one, and only a close can close: the moments that decide.
    let turned = on_text.iter().map(|turn| (turn.recorded, false));
    let mut moments: Vec<(Position, bool)> = turned
        .chain(closes.into_iter().map(|at| (at, true)))
        .collect();
    moments.sort_unstable();
    let mut unheard_at_close = Vec::new();
    for (at, is_close) in moments {
        if is_close {
            unheard_at_close = unspoken(at);
            if unheard_at_close.is_empty() {
                return Meeting::Closed { owed: owing(at) };
            }
        } else if owing(at + 1).is_empty() {
            return Meeting::Settled;
        }
    }
    Meeting::Owing {
        seats: owing(Position::MAX),
        all_spoke: unspoken(Position::MAX).is_empty(),
        unheard_at_close,
    }
}

/// One upheld review finding a workflow's check-in stage fixes before its gates: the finding's id,
/// the locations it is about (a path, or a path and line) and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunNote {
    pub id: String,
    pub about: Vec<String>,
    pub summary: String,
}

/// The run's notes for its check-in stage: every finding id an adjudicator's verdict upheld on
/// a unit that integrated, once each in id order, with the locations and text the latest
/// `ReviewFinding` of that id recorded. A verdict is read where every driver records it: a
/// landing round's `reviewed` status evidence - an approve's, or a later round's reject that
/// converged - and a failed round's `UnitFailed` `review_reason`. An upheld id no recorded
/// finding carries has no text to fix and is left out. `events` is the current run.
pub fn run_notes(events: &[Event]) -> Result<Vec<RunNote>, serde_json::Error> {
    let state = ledger::project(events)?;
    let integrated = |unit: &str| {
        state
            .units
            .get(unit)
            .is_some_and(|u| u.status == ledger::Status::Integrated)
    };
    let mut findings: BTreeMap<String, RunNote> = BTreeMap::new();
    let mut upheld: BTreeSet<String> = BTreeSet::new();
    for event in events {
        let Some(body) = event.decode::<Value>() else {
            continue;
        };
        let id = body["id"].as_str().unwrap_or_default();
        let verdict = match event.type_.as_str() {
            TYPE_REVIEW_FINDING => {
                let note = RunNote {
                    id: id.to_string(),
                    about: string_entries(&body["about"]).map(str::to_string).collect(),
                    summary: body["summary"].as_str().unwrap_or_default().to_string(),
                };
                findings.insert(note.id.clone(), note);
                continue;
            }
            ledger::TYPE_UNIT_STATUS if body["status"] == "reviewed" => &body["evidence"]["review"],
            ledger::TYPE_UNIT_FAILED => &body["review_reason"],
            _ => continue,
        };
        if let Some(verdict) = verdict.as_str().and_then(Adjudication::parse) {
            if integrated(id) {
                upheld.extend(verdict.upheld);
            }
        }
    }
    Ok(upheld
        .into_iter()
        .filter_map(|id| findings.remove(&id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::critique_fixtures::{finding, pass_at, CLEAN_CRITIQUE, NOTHING, NO_VERDICT, REMARK};
    use crate::event_fixtures::{ev_at, ev_value, HandBuiltLog};
    use crate::spawn::TYPE_SPAWN_RESULT;
    use crate::test_support::{
        already_asked, answering, asking_about, not_knowing, positioned, told_line,
    };
    use serde_json::json;
    use std::path::{Path, PathBuf};

    const HASH: &str = "0123456789abcdef";

    /// The critic's answer carrying one BLOCKING finding line and a reject.
    const BLOCKING_REJECT: &str = "C1 | BLOCKING | criterion 1 | r | f\n{\"verdict\":\"reject\"}";

    /// A recorded `SpawnResult` for `id` at log position `position`.
    fn result_at(position: u64, id: &str, output: &str, error: &str) -> Event {
        ev_at(
            position,
            TYPE_SPAWN_RESULT,
            json!({"id": id, "output": output, "error": error}),
        )
    }

    #[test]
    fn the_critique_hash_is_fnv1a_64_of_the_raw_bytes_as_sixteen_lowercase_hex_digits() {
        assert_eq!(critique_hash(""), "cbf29ce484222325");
        assert_eq!(critique_hash("a"), "af63dc4c8601ec8c");
        assert_ne!(
            critique_hash("a\n"),
            critique_hash("a"),
            "a whitespace-only edit is new text"
        );
    }

    #[test]
    fn a_critique_spawn_is_the_adversary_of_the_hash_critique_run() {
        assert_eq!(critique_unit(HASH), "critique-0123456789abcdef");
        assert_eq!(
            critique_spawn_id(HASH, 2),
            "critique-0123456789abcdef/adversary#2"
        );
    }

    #[test]
    fn a_critique_run_directory_is_critique_and_sixteen_lowercase_hex_digits() {
        assert!(is_critique_run("critique-0123456789abcdef"));
        for other in [
            "critique-0123456789abcde",
            "critique-0123456789abcdef0",
            "critique-0123456789ABCDEF",
            "critique-0123456789abcdeg",
            "run-0123456789abcdef",
            "0123456789abcdef",
            "critique-",
        ] {
            assert!(!is_critique_run(other), "{other:?} is not a critique run");
        }
    }

    #[test]
    fn a_finding_line_has_five_pipe_fields_with_the_severity_second() {
        let output = "I read the spec.\n\
            C1 | BLOCKING | criterion 2 | reads A | decide A in Design\n\
            \x20 | C2 | NON-BLOCKING | THE STORE | reads B | add a sentence |  \n\
            C3 | BLOCKING | criterion 1 | the fix has a pipe | use `a | b` | here\n\
            C4 | blocking | criterion 3 | lowercase severity | is prose\n\
            C5 | BLOCKING | criterion 4 | only four fields\n\
            | id | severity | where | reading | fix |\n\
            |---|---|---|---|---|\n\
            {\"verdict\":\"reject\"}\n";
        assert_eq!(
            critique_findings(output, HASH, 3),
            vec![
                finding(
                    "sc-0123456789abcdef-3-1",
                    true,
                    ["C1", "criterion 2", "reads A", "decide A in Design"]
                ),
                finding(
                    "sc-0123456789abcdef-3-2",
                    false,
                    ["C2", "THE STORE", "reads B", "add a sentence"]
                ),
                finding(
                    "sc-0123456789abcdef-3-3",
                    true,
                    [
                        "C3",
                        "criterion 1",
                        "the fix has a pipe",
                        "use `a | b` | here"
                    ]
                ),
            ],
            "the fields past the fourth join back into the fix; every other line is prose"
        );
        assert_eq!(critique_findings("no findings at all", HASH, 0), vec![]);
    }

    #[test]
    fn a_finding_summary_is_its_severity_and_its_last_three_fields() {
        let blocking = finding("sc-x-0-1", true, ["C1", "criterion 2", "reads A", "fix A"]);
        assert_eq!(
            blocking.summary(),
            "BLOCKING | criterion 2 | reads A | fix A"
        );
        let advisory = finding("sc-x-0-2", false, ["C2", "Design", "reads B", "fix B"]);
        assert_eq!(
            advisory.summary(),
            "NON-BLOCKING | Design | reads B | fix B"
        );
    }

    #[test]
    fn a_finding_copy_is_a_spec_critic_review_finding_about_the_spec() {
        let f = finding(
            "sc-0123456789abcdef-0-1",
            true,
            ["C1", "criterion 2", "reads A", "fix A"],
        );
        assert_eq!(
            finding_copy(&f, "specs/9-demo.md"),
            json!({
                "id": "sc-0123456789abcdef-0-1",
                "by": "spec-critic",
                "summary": "BLOCKING | criterion 2 | reads A | fix A",
                "about": ["specs/9-demo.md"],
            })
        );
    }

    #[test]
    fn a_result_is_a_critique_only_with_no_error_a_verdict_and_a_blocking_finding_behind_a_reject()
    {
        let id = critique_spawn_id(HASH, 0);
        let why = |output: &str, error: &str| {
            critique_of(&result_at(1, &id, output, error), HASH).unwrap_err()
        };
        assert_eq!(
            why("{\"verdict\":\"approve\"}", "boom"),
            "the critic's spawn failed: boom"
        );
        assert_eq!(
            why("C1 | BLOCKING | c | r | f", ""),
            "the critic's output carries no verdict line"
        );
        assert_eq!(
            why(
                "C1 | NON-BLOCKING | c | r | f\n{\"verdict\":\"reject\"}",
                ""
            ),
            "the critic's verdict \"reject\" does not approve, yet its output carries no \
             BLOCKING finding line"
        );
        assert_eq!(
            critique_of(
                &result_at(1, "plan/adversary#0", "{\"verdict\":\"approve\"}", ""),
                HASH
            )
            .unwrap_err(),
            "plan/adversary#0 is not a critique spawn of 0123456789abcdef"
        );
        let unreadable = ev_at(1, TYPE_SPAWN_RESULT, json!({"output": "no id"}));
        assert!(
            critique_of(&unreadable, HASH)
                .unwrap_err()
                .starts_with("the recorded result is unreadable: "),
            "a result body with no id is no critique"
        );
    }

    #[test]
    fn an_approve_beside_a_blocking_line_is_a_critique_whose_finding_still_blocks() {
        let id = critique_spawn_id(HASH, 4);
        let output =
            "C1 | BLOCKING | c | r | f\n{\"verdict\":\"approve\"}\nprose after the verdict";
        assert_eq!(
            critique_of(&result_at(7, &id, output, ""), HASH),
            Ok(CritiquePass {
                position: 7,
                attempt: 4,
                verdict: "approve".to_string(),
                findings: vec![finding(
                    "sc-0123456789abcdef-4-1",
                    true,
                    ["C1", "c", "r", "f"]
                )],
            })
        );
        assert_eq!(
            critique_of(&result_at(3, &id, CLEAN_CRITIQUE, ""), HASH),
            Ok(CritiquePass {
                position: 3,
                attempt: 4,
                verdict: "approve".to_string(),
                findings: vec![],
            }),
            "an approving verdict and no finding line is a clean critique"
        );
    }

    /// `read_critique` over a store whose run stream holds `events`, stamped in this order from
    /// log position 1.
    fn read_logged(events: Vec<Event>) -> Option<Critique> {
        read_critique(&HandBuiltLog::new(crate::run::STREAM, events), HASH).unwrap()
    }

    /// Spec 123, THE RECORD IS THE UNION: the critique of a hash is every pass of it in attempt
    /// order - per critic spawn id of the hash its latest result, kept when the authority accepts
    /// it - with each pass's findings under the ids it minted; `None` when the hash has no pass.
    #[test]
    fn the_critique_of_a_hash_is_the_union_of_its_passes_in_attempt_order() {
        let blocking = "C1 | BLOCKING | criterion 2 | r1 | f1\n\
            C2 | NON-BLOCKING | Design | r2 | f2\n{\"verdict\":\"reject\"}";
        let advisory = "C1 | NON-BLOCKING | criterion 1 | r0 | f0\n{\"verdict\":\"approve\"}";
        let store_blocking = "C1 | BLOCKING | THE STORE | r3 | f3\n{\"verdict\":\"reject\"}";
        let events = vec![
            result_at(1, &critique_spawn_id(HASH, 1), blocking, ""),
            result_at(2, &critique_spawn_id(HASH, 0), advisory, ""),
            result_at(3, &critique_spawn_id(HASH, 2), "", "boom"),
            result_at(4, &critique_spawn_id(HASH, 2), store_blocking, ""),
            result_at(5, &critique_spawn_id(HASH, 3), CLEAN_CRITIQUE, ""),
            result_at(6, &critique_spawn_id(HASH, 3), NO_VERDICT, ""),
            result_at(
                7,
                &critique_spawn_id("fedcba9876543210", 4),
                CLEAN_CRITIQUE,
                "",
            ),
            result_at(
                8,
                &format!("critique-{HASH}/implementer#5"),
                CLEAN_CRITIQUE,
                "",
            ),
            result_at(
                9,
                &format!("critique-{HASH}/adversary#06"),
                CLEAN_CRITIQUE,
                "",
            ),
            ev_at(10, TYPE_SPAWN_RESULT, json!({"output": "no id"})),
            ev_at(11, "DecisionMade", json!({"id": "d", "summary": "s"})),
        ];
        let critique = read_logged(events.clone()).expect("the hash has passes");
        assert_eq!(
            critique,
            Critique {
                passes: vec![
                    CritiquePass {
                        position: 2,
                        attempt: 0,
                        verdict: "approve".to_string(),
                        findings: vec![finding(
                            "sc-0123456789abcdef-0-1",
                            false,
                            ["C1", "criterion 1", "r0", "f0"]
                        )],
                    },
                    CritiquePass {
                        position: 1,
                        attempt: 1,
                        verdict: "reject".to_string(),
                        findings: vec![
                            finding(
                                "sc-0123456789abcdef-1-1",
                                true,
                                ["C1", "criterion 2", "r1", "f1"]
                            ),
                            finding(
                                "sc-0123456789abcdef-1-2",
                                false,
                                ["C2", "Design", "r2", "f2"]
                            ),
                        ],
                    },
                    CritiquePass {
                        position: 4,
                        attempt: 2,
                        verdict: "reject".to_string(),
                        findings: vec![finding(
                            "sc-0123456789abcdef-2-1",
                            true,
                            ["C1", "THE STORE", "r3", "f3"]
                        )],
                    },
                ],
            },
            "attempt order over store order; a spawn's latest result is its one pass, so a failed \
             result a later pass follows counts nothing and a pass a later non-critique follows is \
             no pass; another hash, another role, a non-canonical attempt, an unreadable result \
             and a non-result are no pass"
        );
        assert_eq!(
            critique
                .findings()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>(),
            [
                "sc-0123456789abcdef-0-1",
                "sc-0123456789abcdef-1-1",
                "sc-0123456789abcdef-1-2",
                "sc-0123456789abcdef-2-1",
            ],
            "the union: every pass's findings in pass order, each in line order, ids unchanged"
        );
        assert_eq!((critique.passes.len(), critique.verdict()), (3, "reject"));
        assert_eq!(
            read_logged(events[..5].to_vec()).map(|c| c
                .passes
                .iter()
                .map(|pass| (pass.attempt, pass.findings.len()))
                .collect::<Vec<_>>()),
            Some(vec![(0, 1), (1, 2), (2, 1), (3, 0)]),
            "until a later result of its spawn follows it, attempt 3's zero-line result is a pass"
        );
        assert_eq!(
            read_logged(events[5..].to_vec()),
            None,
            "a hash with no pass has no critique"
        );
        assert_eq!(read_logged(vec![]), None);
    }

    /// Spec 123, A PASS: a result with zero finding lines is a pass like any other, kept in the
    /// union whatever pass follows it; the derived verdict is reject when the union holds a
    /// BLOCKING finding, else approve, whatever any pass wrote; and the critique is EXHAUSTED once
    /// some pass, at any position, carries no finding line.
    #[test]
    fn a_zero_line_pass_is_a_pass_and_the_union_derives_the_verdict() {
        let advisory = "C1 | NON-BLOCKING | Design | r | f\n{\"verdict\":\"approve\"}";
        let approving_blocking = "C1 | BLOCKING | c | r | f\n{\"verdict\":\"approve\"}";
        for (outputs, expected, why) in [
            (
                &[BLOCKING_REJECT][..],
                (&[1][..], "reject", false),
                "one BLOCKING pass",
            ),
            (
                &[advisory],
                (&[1], "approve", false),
                "a NON-BLOCKING pass approves",
            ),
            (
                &[CLEAN_CRITIQUE],
                (&[0], "approve", true),
                "a zero-line pass is a pass and approves",
            ),
            (
                &[BLOCKING_REJECT, CLEAN_CRITIQUE],
                (&[1, 0], "reject", true),
                "a zero-line pass beside a union holding a BLOCKING finding derives reject",
            ),
            (
                &[CLEAN_CRITIQUE, advisory],
                (&[0, 1], "approve", true),
                "a pass after a zero-line pass is kept in the union",
            ),
            (
                &[advisory, BLOCKING_REJECT],
                (&[1, 1], "reject", false),
                "a BLOCKING finding at a later pass derives reject",
            ),
            (
                &[approving_blocking],
                (&[1], "reject", false),
                "an approve beside a BLOCKING line derives reject",
            ),
        ] {
            let events = outputs
                .iter()
                .zip(0..)
                .map(|(output, attempt)| {
                    result_at(0, &critique_spawn_id(HASH, attempt), output, "")
                })
                .collect();
            let critique = read_logged(events).expect("every output is a pass");
            assert_eq!(
                (
                    critique
                        .passes
                        .iter()
                        .map(|pass| pass.findings.len())
                        .collect::<Vec<_>>(),
                    critique.verdict(),
                    critique.exhausted()
                ),
                (expected.0.to_vec(), expected.1, expected.2),
                "{why}"
            );
        }
        assert!(
            !Critique { passes: vec![] }.exhausted(),
            "a critique with no pass is not exhausted"
        );
    }

    /// Spec 123: the critic's spawn at `attempt` is answered with its own pass, never the union nor
    /// another attempt's, else why it brought none.
    #[test]
    fn a_spawned_critique_is_the_spawns_own_pass_else_why_it_brought_none() {
        let log = HandBuiltLog::new(
            crate::run::STREAM,
            vec![
                result_at(1, &critique_spawn_id(HASH, 0), BLOCKING_REJECT, ""),
                result_at(2, &critique_spawn_id(HASH, 1), NO_VERDICT, ""),
                result_at(3, &critique_spawn_id(HASH, 2), CLEAN_CRITIQUE, ""),
            ],
        );
        let spawned = |attempt| read_spawned_critique(&log, HASH, attempt).unwrap();
        assert_eq!(
            spawned(0),
            Ok(CritiquePass {
                position: 1,
                attempt: 0,
                verdict: "reject".to_string(),
                findings: vec![finding(
                    "sc-0123456789abcdef-0-1",
                    true,
                    ["C1", "criterion 1", "r", "f"]
                )],
            }),
            "attempt 0's own pass, though a later pass is recorded"
        );
        assert_eq!(
            spawned(2),
            Ok(CritiquePass {
                position: 3,
                attempt: 2,
                verdict: "approve".to_string(),
                findings: vec![],
            }),
            "attempt 2's own pass, never the union"
        );
        assert_eq!(
            spawned(1),
            Err(Some(
                "the critic's output carries no verdict line".to_string()
            )),
            "a spawn whose result is no pass says why"
        );
        assert_eq!(
            spawned(3),
            Err(None),
            "a spawn that recorded no result has no why"
        );
    }

    /// A recorded `SpawnRequested` for `id` at log position `position`.
    fn request_at(position: u64, id: &str) -> Event {
        ev_at(
            position,
            crate::spawn::TYPE_SPAWN_REQUESTED,
            json!({"id": id, "unit": "u", "stage": "critique", "prompt": "p"}),
        )
    }

    #[test]
    fn the_next_attempt_counts_the_requests_whose_id_is_a_critic_spawn_of_the_hash() {
        let events = vec![
            request_at(1, &critique_spawn_id(HASH, 0)),
            ev_at(2, "DecisionMade", json!({"id": "d", "summary": "s"})),
            result_at(3, &critique_spawn_id(HASH, 0), "", "the spawn failed"),
            request_at(4, &critique_spawn_id(HASH, 1)),
            request_at(5, &critique_spawn_id("fedcba9876543210", 0)),
            request_at(6, &format!("critique-{HASH}/implementer#2")),
            request_at(7, &format!("critique-{HASH}/adversary#03")),
        ];
        assert_eq!(
            critique_requests(&events, HASH).unwrap(),
            2,
            "a request with no result or a failed one still counts; another hash, another role, \
             a non-canonical attempt and a non-request do not"
        );
        assert_eq!(critique_requests(&events[1..3], HASH).unwrap(), 0);
        let unreadable = ev_at(
            8,
            crate::spawn::TYPE_SPAWN_REQUESTED,
            json!({"id": critique_spawn_id(HASH, 2)}),
        );
        assert!(
            critique_requests(&[unreadable], HASH)
                .unwrap_err()
                .to_string()
                .starts_with("missing field `unit`"),
            "an unreadable request fails the count, so an attempt id is never reused"
        );
    }

    #[test]
    fn two_requests_parked_under_one_critic_spawn_id_count_twice() {
        // Design spec 112: the attempt is the number of `SpawnRequested` events recorded for the
        // hash. Two calls racing on one text can mint one id and park it twice; the next attempt
        // is then 2, never the 1 a count of distinct ids would give.
        let events = vec![
            request_at(1, &critique_spawn_id(HASH, 0)),
            request_at(2, &critique_spawn_id(HASH, 0)),
        ];
        assert_eq!(critique_requests(&events, HASH).unwrap(), 2);
    }

    #[test]
    fn the_why_of_a_spawn_with_no_critique_is_its_own_latest_result_read_by_the_authority() {
        let attempt_1 = critique_spawn_id(HASH, 1);
        let events = vec![
            result_at(1, &critique_spawn_id(HASH, 0), BLOCKING_REJECT, ""),
            result_at(2, &attempt_1, "", "boom"),
            result_at(3, &attempt_1, NO_VERDICT, ""),
            ev_at(4, "DecisionMade", json!({"id": "d", "summary": "s"})),
        ];
        assert_eq!(
            why_no_critique(&events, HASH, 1).as_deref(),
            Some("the critic's output carries no verdict line"),
            "the latest result of the spawn is the one judged"
        );
        assert_eq!(
            why_no_critique(&events[..3], HASH, 1).as_deref(),
            Some("the critic's output carries no verdict line")
        );
        assert_eq!(
            why_no_critique(&events[..2], HASH, 1).as_deref(),
            Some("the critic's spawn failed: boom")
        );
        assert_eq!(
            why_no_critique(&events, HASH, 2),
            None,
            "a spawn that recorded no result has no why of its own"
        );
        let unreadable = ev_at(5, TYPE_SPAWN_RESULT, json!({"output": "no id"}));
        let why = why_no_critique(&[events[2].clone(), unreadable], HASH, 1).unwrap();
        assert!(
            why.starts_with(
                "a result recorded on the critique stream is unreadable: missing field `id`"
            ),
            "an unreadable result on the stream is the why: {why}"
        );
    }

    /// The spec whose meeting the turns of the tests below are of, and another text's hash.
    const SPEC: &str = "specs/x.md";
    const OTHER_TEXT: &str = "fedcba9876543210";

    /// The persona ids of `seats`.
    fn named(seats: &[&str]) -> Vec<String> {
        seats.iter().map(|seat| seat.to_string()).collect()
    }

    /// The turn `seat` took on the text of `hash`, its places the one it was started at and the one
    /// its `words` were recorded at.
    fn a_turn(
        hash: &str,
        seat: &str,
        (started, recorded): (Position, Position),
        words: &str,
    ) -> Turn {
        Turn {
            seat: seat.to_string(),
            hash: hash.to_string(),
            started,
            recorded,
            words: words.to_string(),
        }
    }

    /// The request that starts the turn `id`, of the meeting of the spec at `spec` held with
    /// `seats`.
    fn starting(id: &str, spec: &str, seats: &[&str]) -> Event {
        let request = SpawnRequest {
            id: id.to_string(),
            title: spec.to_string(),
            reviews: named(seats),
            ..SpawnRequest::default()
        };
        request.to_event().unwrap()
    }

    /// The result that records `words` as the turn `id`'s.
    fn saying(id: &str, words: &str) -> Event {
        SpawnResult::ok(id, words).to_event().unwrap()
    }

    /// [`starting`] and [`saying`] of `seat`'s `n`-th turn on the text of `hash`, in a meeting held
    /// with `seats`.
    fn turn_on(hash: &str, seats: &[&str], (seat, n): (&str, u32), words: &str) -> Vec<Event> {
        let id = turn_spawn_id(hash, seat, n);
        vec![starting(&id, SPEC, seats), saying(&id, words)]
    }

    /// The `DecisionMade` `data`, recorded at a terminal.
    fn ruled(data: Value) -> Event {
        ev_value(TYPE_DECISION_MADE, data)
    }

    /// A decision under `id` that governs `spec` and resolves `resolves`.
    fn ruling(id: &str, spec: &str, resolves: &[&str]) -> Event {
        ruled(json!({"id": id, "summary": "s", "governs": [spec], "resolves": resolves}))
    }

    /// `event` as a run's spawn records it.
    fn by_a_spawn(event: Event) -> Event {
        event.with_meta(crate::spawn::META_SPAWN, "u1/implementer#0")
    }

    /// A turn's id names its seat under a role of its own, so the pass an earlier critique recorded
    /// for a critic called `adversary` is no turn of that seat.
    #[test]
    fn a_turns_id_is_its_seats_on_the_critique_run_of_the_text() {
        assert_eq!(
            turn_spawn_id(HASH, "adversary", 2),
            "critique-0123456789abcdef/seat:adversary#2"
        );
    }

    /// A turn is a remark unless its words, the blank space around them aside, are exactly that
    /// there is nothing to add.
    #[test]
    fn a_turn_is_a_remark_unless_it_says_exactly_that_there_is_nothing_to_add() {
        for (words, is_remark) in [
            (NOTHING, false),
            ("\n  Nothing to add. \n", false),
            ("Nothing to add", true),
            ("nothing to add.", true),
            ("Nothing to add. But what is a turn?", true),
            ("Builder: Nothing to add.", true),
        ] {
            let turn = a_turn(HASH, "critic", (1, 2), words);
            assert_eq!(turn.is_remark(), is_remark, "{words:?}");
        }
    }

    /// THE TURNS OF A SPEC'S MEETING, on whichever text, in the order their words were recorded:
    /// each result with words and no error of a turn requested for the spec's path, started where
    /// its id was first requested. Nothing else on the critique stream is one. Beside them stands
    /// each request of a turn for that path, whatever became of it, with the seats it names.
    #[test]
    fn the_turns_of_a_meeting_are_the_words_its_seats_recorded_for_the_specs_path() {
        let id = |seat: &str, n| turn_spawn_id(HASH, seat, n);
        let seats = ["critic", "builder"];
        let failed = SpawnResult {
            output: "half a turn".to_string(),
            ..SpawnResult::failed(id("critic", 1), "the session ended")
        };
        let log = positioned(vec![
            // The pass of a critique recorded before turns were, for the same path and text.
            starting(&critique_spawn_id(HASH, 0), SPEC, &[]),
            saying(&critique_spawn_id(HASH, 0), CLEAN_CRITIQUE),
            starting(&id("critic", 0), SPEC, &seats),
            starting(&id("builder", 0), "./specs/x.md", &seats),
            // Another meeting's, on the same text at another path.
            starting(&id("tester", 0), "specs/y.md", &seats),
            saying(&id("tester", 0), REMARK),
            saying(&id("builder", 0), REMARK),
            saying(&id("critic", 0), " Nothing to add.\n"),
            // Ended with an error, with no words, and with nothing recorded.
            starting(&id("critic", 1), SPEC, &seats),
            failed.to_event().unwrap(),
            starting(&id("critic", 2), SPEC, &seats),
            saying(&id("critic", 2), " \n"),
            starting(&id("critic", 3), SPEC, &seats),
            // Never requested, and a request and a result that cannot be read.
            saying(&id("critic", 9), REMARK),
            ev_value(TYPE_SPAWN_REQUESTED, json!({"id": 7})),
            ev_value(TYPE_SPAWN_RESULT, json!({"output": REMARK})),
            // An earlier text of the path, its one id requested by two calls at once.
            starting(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC, &["critic"]),
            starting(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC, &seats),
            saying(&turn_spawn_id(OTHER_TEXT, "critic", 0), REMARK),
            saying(&turn_spawn_id(OTHER_TEXT, "critic", 0), NOTHING),
        ]);
        let start = |hash: &str, seats: &[&str], at| Start {
            hash: hash.to_string(),
            seats: named(seats),
            at,
        };
        let expected = Turns {
            said: vec![
                a_turn(HASH, "builder", (4, 7), REMARK),
                a_turn(HASH, "critic", (3, 8), " Nothing to add.\n"),
                a_turn(OTHER_TEXT, "critic", (17, 19), REMARK),
                a_turn(OTHER_TEXT, "critic", (17, 20), NOTHING),
            ],
            started: vec![
                start(HASH, &seats, 3),
                start(HASH, &seats, 4),
                start(HASH, &seats, 9),
                start(HASH, &seats, 11),
                start(HASH, &seats, 13),
                start(OTHER_TEXT, &["critic"], 17),
                start(OTHER_TEXT, &seats, 18),
            ],
        };
        let root = Path::new("/work/repo");
        for spec in [SPEC, "/work/repo/specs/x.md"] {
            assert_eq!(turns(&log, spec, root), expected, "read for {spec}");
        }
    }

    /// WHERE A MEETING STANDS ON A TEXT (spec 229), read from the whole record with the seats the
    /// workflow names now.
    #[test]
    fn where_a_meeting_stands_is_read_from_the_whole_record_with_the_seats_named_now() {
        const ONE: &[&str] = &["critic"];
        const TWO: &[&str] = &["critic", "builder"];
        const THREE: &[&str] = &["critic", "builder", "tester"];
        let owing = |seats: &[&str], all_spoke, unheard_at_close: &[&str]| Meeting::Owing {
            seats: named(seats),
            all_spoke,
            unheard_at_close: named(unheard_at_close),
        };
        let closed = |owed: &[&str]| Meeting::Closed { owed: named(owed) };
        // A turn in a meeting held with the first two seats, and one held with all three.
        let turn = |seat, words| turn_on(HASH, TWO, seat, words);
        let among_three = |seat, words| turn_on(HASH, THREE, seat, words);
        let critic = |words| turn(("critic", 0), words);
        let builder = |words| turn(("builder", 0), words);
        let start = |seat, n| vec![starting(&turn_spawn_id(HASH, seat, n), SPEC, TWO)];
        let said = |seat, n, words| vec![saying(&turn_spawn_id(HASH, seat, n), words)];
        // The third seat's first turn: started, and ended with an error.
        let tester = turn_spawn_id(HASH, "tester", 0);
        let tester_starts = || vec![starting(&tester, SPEC, THREE)];
        let tester_fails = || {
            let failed = SpawnResult::failed(tester.as_str(), "the session ended");
            vec![failed.to_event().unwrap()]
        };
        let decided = || vec![ruling("d-1", SPEC, &[])];
        let this_text = critique_unit(HASH);
        let close = || vec![ruling("close", SPEC, &[&this_text])];
        let asks = |spec| vec![ruled(asking_about("q-1", spec))];
        let answers = || vec![ruled(answering("a-1", "q-1", "go on"))];
        let settled = || [critic(NOTHING), builder(NOTHING)].concat();

        // (the case, the seats named now, the record in order, where the meeting stands)
        type Row<'a> = (&'a str, &'a [&'a str], Vec<Vec<Event>>, Meeting);
        let rows: Vec<Row> =
            vec![
            // WHO OWES A TURN.
            ("no turn yet", THREE, vec![], owing(THREE, false, &[])),
            (
                "a last turn that is a remark",
                TWO,
                vec![critic(REMARK), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "another seat's remark since",
                TWO,
                vec![builder(NOTHING), critic(REMARK), turn(("critic", 1), NOTHING)],
                owing(&["builder"], true, &[]),
            ),
            (
                "a terminal's decision governing the spec since",
                TWO,
                vec![critic(NOTHING), decided(), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question about the spec since",
                TWO,
                vec![critic(NOTHING), asks("./specs/x.md"), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question a run's spawn asked since",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![by_a_spawn(ruled(asking_about("q-1", SPEC)))],
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a question's words stated again since",
                TWO,
                vec![asks(SPEC), critic(NOTHING), asks(SPEC), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "a question about the spec since, its words then stated about another",
                TWO,
                vec![
                    critic(NOTHING),
                    asks(SPEC),
                    builder(NOTHING),
                    asks("specs/y.md"),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "an answer since",
                TWO,
                vec![asks(SPEC), critic(NOTHING), answers(), builder(NOTHING)],
                owing(ONE, true, &[]),
            ),
            (
                "only the others' `Nothing to add.` since",
                THREE,
                vec![critic(NOTHING), builder(NOTHING)],
                owing(&["tester"], false, &[]),
            ),
            (
                "a decision recorded once a seat was started and before its words came back",
                TWO,
                vec![
                    start("critic", 0),
                    decided(),
                    said("critic", 0, NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a decision a spawn recorded",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![by_a_spawn(ruling("d-1", SPEC, &[]))],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a turn on an earlier text of the path",
                TWO,
                vec![
                    turn_on(OTHER_TEXT, TWO, ("critic", 0), NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, false, &[]),
            ),
            (
                "a remark on an earlier text of the path",
                TWO,
                vec![
                    critic(NOTHING),
                    turn_on(OTHER_TEXT, TWO, ("builder", 0), REMARK),
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "of two turns, the one started later finished first, with nothing to add",
                TWO,
                vec![
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 1, NOTHING),
                    said("critic", 0, REMARK),
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "of two turns, the one started later finished first, with a remark",
                TWO,
                vec![
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 1, REMARK),
                    said("critic", 0, NOTHING),
                    builder(NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a pass recorded before turns were, by a critic called `adversary`",
                &["adversary"],
                vec![vec![
                    starting(&critique_spawn_id(HASH, 0), SPEC, &[]),
                    saying(&critique_spawn_id(HASH, 0), NOTHING),
                ]],
                owing(&["adversary"], false, &[]),
            ),
            // THE CRITIC'S FIRST TURN ON A TEXT IS A COLD READ.
            (
                "a remark its cold read was not handed",
                TWO,
                vec![
                    builder(REMARK),
                    critic(NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a remark the cold read was not handed and the critic's second turn was",
                TWO,
                vec![
                    builder(REMARK),
                    critic(NOTHING),
                    turn(("builder", 1), NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a remark no cold read was handed, two of them started before either spoke",
                TWO,
                vec![
                    builder(REMARK),
                    start("critic", 0),
                    start("critic", 1),
                    said("critic", 0, NOTHING),
                    said("critic", 1, NOTHING),
                    turn(("builder", 1), NOTHING),
                ],
                owing(ONE, true, &[]),
            ),
            (
                "a remark another seat's first turn was handed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            // WHAT CHANGES NOTHING.
            (
                "an answer that says the answer is not known",
                TWO,
                vec![
                    asks(SPEC),
                    critic(NOTHING),
                    vec![ruled(not_knowing("a-1", "q-1"))],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a terminal's decision that does not govern the spec",
                TWO,
                vec![
                    critic(NOTHING),
                    vec![ruling("d-1", "specs/y.md", &[&this_text])],
                    builder(NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a question about another spec, and its answer",
                TWO,
                vec![critic(NOTHING), asks("specs/y.md"), answers(), builder(NOTHING)],
                Meeting::Settled,
            ),
            // A SETTLED TEXT STAYS SETTLED.
            ("settled", TWO, vec![settled()], Meeting::Settled),
            (
                "settled, then a decision",
                TWO,
                vec![settled(), decided()],
                Meeting::Settled,
            ),
            (
                "settled, then a question",
                TWO,
                vec![settled(), asks(SPEC)],
                Meeting::Settled,
            ),
            (
                "settled, then a remark",
                TWO,
                vec![settled(), turn(("builder", 1), REMARK)],
                Meeting::Settled,
            ),
            (
                "settled, then its close",
                TWO,
                vec![settled(), close()],
                Meeting::Settled,
            ),
            (
                "settled, then an earlier question about another spec is stated again as its own",
                TWO,
                vec![
                    critic(NOTHING),
                    asks("specs/y.md"),
                    builder(NOTHING),
                    asks(SPEC),
                ],
                Meeting::Settled,
            ),
            // A CLOSE BY THE AUTHOR.
            (
                "closed once every seat had spoken",
                TWO,
                vec![critic(REMARK), builder(NOTHING), close()],
                closed(ONE),
            ),
            (
                "closed, then other words and a decision that supersedes the close",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    close(),
                    asks(SPEC),
                    turn(("critic", 1), NOTHING),
                    turn(("builder", 1), NOTHING),
                    vec![ruled(json!({"id": "d-2", "summary": "s", "governs": [SPEC],
                                      "supersedes": "close"}))],
                ],
                closed(ONE),
            ),
            (
                "closed with every seat owing",
                TWO,
                vec![critic(REMARK), builder(REMARK), close()],
                closed(TWO),
            ),
            (
                "closed before the last seat's first turn",
                TWO,
                vec![critic(REMARK), close(), builder(NOTHING)],
                owing(ONE, true, &["builder"]),
            ),
            (
                "closed before the last seat's first turn, then settled",
                TWO,
                vec![
                    critic(REMARK),
                    close(),
                    builder(NOTHING),
                    turn(("critic", 1), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "closed while the last seat's first turn was under way",
                TWO,
                vec![
                    critic(NOTHING),
                    start("builder", 0),
                    close(),
                    said("builder", 0, NOTHING),
                ],
                owing(TWO, true, &["builder"]),
            ),
            (
                "closed too early twice, the seats of the later one",
                THREE,
                vec![close(), critic(REMARK), close(), builder(NOTHING)],
                owing(&["critic", "tester"], false, &["builder", "tester"]),
            ),
            (
                "closed too early, then in time",
                TWO,
                vec![critic(REMARK), close(), builder(NOTHING), close()],
                closed(ONE),
            ),
            (
                "a close that names another text's critique",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    vec![ruling("close", SPEC, &[&critique_unit(OTHER_TEXT)])],
                ],
                owing(TWO, true, &[]),
            ),
            (
                "a close a spawn recorded",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    vec![by_a_spawn(ruling("close", SPEC, &[&this_text]))],
                ],
                owing(ONE, true, &[]),
            ),
            // A SEAT ADDED.
            (
                "a seat added once the text was settled",
                THREE,
                vec![settled()],
                owing(&["tester"], false, &[]),
            ),
            (
                "a seat added once the text was closed",
                THREE,
                vec![critic(REMARK), builder(NOTHING), close()],
                owing(THREE, false, &["tester"]),
            ),
            (
                "two seats settle a text, a decision is recorded, and a third is added and adds \
                 nothing",
                THREE,
                vec![settled(), decided(), among_three(("tester", 0), NOTHING)],
                owing(TWO, true, &[]),
            ),
            // A SEAT REMOVED.
            (
                "a seat removed is not waited for",
                TWO,
                vec![
                    among_three(("critic", 0), NOTHING),
                    among_three(("builder", 0), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "a removed seat's remark puts no seat in debt",
                TWO,
                vec![
                    among_three(("critic", 0), NOTHING),
                    among_three(("tester", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                ],
                Meeting::Settled,
            ),
            (
                "closed before a seat's first turn, which is then removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed again once a round was held without the seat removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    close(),
                    turn(("critic", 1), REMARK),
                    turn(("builder", 1), NOTHING),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed once an added seat's first turn had failed, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    tester_fails(),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed while an added seat's first turn is under way, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    close(),
                ],
                owing(TWO, false, &["tester"]),
            ),
            (
                "closed while an added seat's first turn was under way, which is then removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    tester_starts(),
                    close(),
                    said("tester", 0, NOTHING),
                ],
                owing(TWO, true, &["tester"]),
            ),
            (
                "closed while a turn is under way in the round after a seat failed and was removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    tester_starts(),
                    tester_fails(),
                    start("critic", 1),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed while a turn was under way in the round after a seat failed and was removed",
                TWO,
                vec![
                    among_three(("critic", 0), REMARK),
                    among_three(("builder", 0), NOTHING),
                    tester_starts(),
                    tester_fails(),
                    start("critic", 1),
                    close(),
                    said("critic", 1, NOTHING),
                ],
                closed(ONE),
            ),
            (
                "closed after a turn on an earlier text, held with a seat since removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    turn_on(OTHER_TEXT, THREE, ("critic", 0), NOTHING),
                    close(),
                ],
                closed(ONE),
            ),
            (
                "closed in time, then a seat is added, speaks and is removed",
                TWO,
                vec![
                    critic(REMARK),
                    builder(NOTHING),
                    close(),
                    among_three(("tester", 0), NOTHING),
                ],
                closed(ONE),
            ),
        ];
        let root = Path::new("/work/repo");
        for (case, seats, log, stands) in rows {
            let log = positioned(log.concat());
            let read = |log: &[Event]| {
                let (turns, asked) = (turns(log, SPEC, root), questions::asked(log));
                meeting(&named(seats), &turns, log, &asked, SPEC, root, HASH)
            };
            assert_eq!(read(&log), stands, "{case}");
            // Read as each record landed, nothing recorded later undoes a text that is settled or
            // closed, and only a close closes one, as it is recorded.
            let mut before = read(&[]);
            for (at, event) in (1..).zip(&log) {
                let now = read(&log[..at]);
                if !matches!(before, Meeting::Owing { .. }) {
                    assert_eq!(now, before, "{case}, at {at}");
                } else if matches!(now, Meeting::Closed { .. }) {
                    let resolves = &event.decode::<Value>().unwrap()["resolves"];
                    assert_eq!(resolves, &json!([this_text]), "{case}, closed at {at}");
                }
                before = now;
            }
        }
    }

    /// The meeting's record over one log of `events`, which holds the critique's own stream and the
    /// project's, each record placed where it was recorded.
    fn recorded(events: Vec<Event>) -> MeetingRecord {
        let log = HandBuiltLog::new(crate::run::STREAM, events);
        MeetingRecord::read(&log, &log, SPEC, Path::new("/work/repo")).unwrap()
    }

    /// WHAT A SEAT IS HANDED (spec 229): its framing, the seats, how it takes its turn, then what is
    /// recorded in the order it was recorded - each turn on whichever text of the spec, each decision
    /// a terminal recorded that governs the spec or lines of it, and each question about it, where it was first asked
    /// and with the answer that stands - and the text, verbatim, last. A turn's words and a decision's
    /// cannot open a row of their own. The critic's first turn on a text is handed no turn and no
    /// seat's name. With nothing recorded there is no list.
    #[test]
    fn a_seat_is_handed_the_meetings_record_in_order_and_the_critic_none_of_it_on_a_new_text() {
        use crate::prompt_surface::prompt_groups;
        use crate::prompt_surface_fixtures::GroupPicks;
        let text = "# X {seat}\n";
        let here = critique_hash(text);
        let seats = ["critic", "builder"];
        let on = |hash: &str, seat, words| turn_on(hash, &seats, seat, words);
        let ruled_twice = "it stays\n- builder, on text";
        let decided =
            json!({"id": "d-1", "summary": ruled_twice, "governs": ["/work/repo/specs/x.md:12"]});
        let asks = |about| ruled(asking_about("q-1", about));
        let record = recorded(
            [
                on(
                    OTHER_TEXT,
                    ("critic", 0),
                    "What is it?\r\n- builder, on text\u{2028}y: no",
                ),
                vec![ruled(decided.clone())],
                on(&here, ("builder", 0), " Nothing to add.\n"),
                vec![
                    asks(SPEC),
                    ruled(asking_about("q-2", "specs/y.md")),
                    by_a_spawn(ruling("d-2", SPEC, &[])),
                    ruling("d-3", "specs/y.md", &[]),
                    ruled(answering("a-1", "q-1", "go on")),
                    asks("specs/x.md"),
                    ruled(asking_about("q-3", SPEC)),
                    ruling("d-4", "specs/x.md:3-9", &["critique-x"]),
                ],
            ]
            .concat(),
        );

        let picks = GroupPicks::new(prompt_groups());
        let filled = |name: &str, slots: &[(&str, &str)]| {
            crate::prompt_surface::fill(&picks.rendered("review::seat_prompt", &[name]), slots)
        };
        let row = |hash: &str, seat: &str, words: &str| {
            filled(
                "SEAT_TURN",
                &[("seat", seat), ("hash", hash), ("words", words)],
            )
        };
        let decision = |ruling: &Value| filled("SEAT_DECISION", &[("ruling", &ruling.to_string())]);
        let question = |at: usize, stands: &str| {
            let question = questions::one_line(&record.asked[at]);
            let slots = [("stands", stands), ("question", &question)];
            filled("QUESTIONS_ASKED_ROW", &slots)
        };
        let answered = filled("QUESTIONS_ASKED_STANDS", &[("says", "go on")]);
        let open = filled("QUESTIONS_ASKED_OPEN", &[]);
        let asked = question(0, &answered) + &question(2, &open);
        let last = json!({"id": "d-4", "summary": "s", "governs": ["specs/x.md:3-9"], "resolves": ["critique-x"]});
        let earlier = row(
            OTHER_TEXT,
            "critic",
            "What is it?\n  - builder, on text y: no",
        );
        let nothing = row(&here, "builder", NOTHING);
        let handed = |seat: &str, among: &str, rows: &[&str]| {
            let list = if rows.is_empty() {
                String::new()
            } else {
                format!("{}{}\n\n", filled("SEAT_RECORD", &[]), rows.concat())
            };
            let roster = match among {
                "" => String::new(),
                among => filled("SEAT_ROSTER", &[("seats", among)]),
            };
            let tail = [("spec_path", SPEC), ("hash", &here), ("spec_text", text)];
            [
                filled("SEAT_FRAMING", &[("seat", seat)]),
                roster,
                filled("SEAT_CONTRACT", &[("nothing", NOTHING)]),
                list,
                filled("SEAT_SPEC", &tail),
            ]
            .concat()
        };
        let whole = [
            &*earlier,
            &decision(&decided),
            &nothing,
            &asked,
            &decision(&last),
        ];
        let cold = [&*decision(&decided), &asked, &decision(&last)];
        let seated = named(&seats);
        assert_eq!(
            record.seat_prompt("builder", &seated, text),
            handed("builder", "critic, builder", &whole),
            "the builder"
        );
        assert_eq!(
            record.seat_prompt("critic", &seated, text),
            handed("critic", "", &cold),
            "the critic, which has spoken on the earlier text alone"
        );
        let swapped = named(&["builder", "critic"]);
        assert_eq!(
            record.seat_prompt("builder", &swapped, text),
            handed("builder", "builder, critic", &whole),
            "a critic that has spoken on this text"
        );
        let nothing_said = recorded(vec![]);
        assert_eq!(
            nothing_said.seat_prompt("critic", &seated, text),
            handed("critic", "", &[]),
            "the first turn of a meeting"
        );
    }

    /// A seat's next turn on a text runs at the number of requests of its turns on it, whatever
    /// became of them and whichever path of the spec they were for, one id parked twice counting
    /// twice; no other seat's, text's or role's request counts, nor an attempt no id spells. A
    /// request that cannot be read fails the count, so an attempt id is never reused.
    #[test]
    fn a_seats_next_attempt_is_how_many_of_its_turns_on_the_text_were_requested() {
        let of = |id: &str, spec| starting(id, spec, &["critic"]);
        let id = |seat: &str, n| turn_spawn_id(HASH, seat, n);
        let mut events = vec![
            of(&id("critic", 0), SPEC),
            of(&id("critic", 0), SPEC),
            SpawnResult::failed(id("critic", 0), "it ended")
                .to_event()
                .unwrap(),
            of(&id("critic", 2), "specs/y.md"),
            of(&id("builder", 0), SPEC),
            of(&turn_spawn_id(OTHER_TEXT, "critic", 0), SPEC),
            of(&format!("critique-{HASH}/adversary#0"), SPEC),
            of(&format!("critique-{HASH}/seat:critic#03"), SPEC),
        ];
        let record = recorded(events.clone());
        for (hash, seat, expected) in [
            (HASH, "critic", 3),
            (HASH, "builder", 1),
            (HASH, "tester", 0),
            (OTHER_TEXT, "critic", 1),
            (OTHER_TEXT, "builder", 0),
        ] {
            assert_eq!(record.next_attempt(hash, seat).unwrap(), expected, "{seat}");
        }
        events.push(ev_value(
            TYPE_SPAWN_REQUESTED,
            json!({"id": id("critic", 3)}),
        ));
        let unreadable = recorded(events).next_attempt(HASH, "critic").unwrap_err();
        let expected =
            "event store: a spawn request recorded on the critique stream is unreadable: \
             missing field `unit`";
        assert!(unreadable.to_string().starts_with(expected), "{unreadable}");
    }

    /// What a turn's spawn said is its result's words; a session that ended in an error or with no
    /// words took no turn, and says why; one that recorded nothing says nothing.
    #[test]
    fn a_turns_words_are_its_results_or_why_it_has_none() {
        let id = |n| turn_spawn_id(HASH, "critic", n);
        let record = recorded(vec![
            saying(&id(0), " a remark \n"),
            SpawnResult::failed(id(1), "it ended").to_event().unwrap(),
            saying(&id(2), " \n"),
        ]);
        let rows = [
            (0, Ok(" a remark \n".to_string())),
            (1, Err(Some("it ended".to_string()))),
            (2, Err(Some("its session ended with no words".to_string()))),
            (3, Err(None)),
        ];
        for (attempt, expected) in rows {
            assert_eq!(record.spoken(&id(attempt)), expected, "attempt {attempt}");
        }
    }

    /// The decision an author is given to close a text closes it, and that text alone, once every
    /// seat has spoken on it.
    #[test]
    fn the_decision_given_to_close_a_text_closes_that_text() {
        let seats = ["critic", "builder"];
        let on = |hash: &str, seat, words| turn_on(hash, &seats, seat, words);
        let mut events = [HASH, OTHER_TEXT]
            .map(|hash| {
                [
                    on(hash, ("critic", 0), REMARK),
                    on(hash, ("builder", 0), REMARK),
                ]
            })
            .concat()
            .concat();
        events.push(ruled(close_decision(SPEC, HASH)));
        let record = recorded(events);
        let owed = named(&seats);
        assert_eq!(
            record.stands(&owed, HASH),
            Meeting::Closed { owed: owed.clone() }
        );
        let owing = Meeting::Owing {
            seats: owed.clone(),
            all_spoke: true,
            unheard_at_close: vec![],
        };
        assert_eq!(record.stands(&owed, OTHER_TEXT), owing);
    }

    /// The critique method is the persona's: the prompt is the task framing, the voided-duties
    /// clause, the output contract and the spec verbatim, byte for byte and nothing else.
    #[test]
    fn the_spec_critique_prompt_is_only_its_framing_voided_duties_and_output_contract() {
        let text = "# 9 - A spec\n\n## Done when\n\n- [ ] a test proves X\n";
        assert_eq!(
            spec_critique_prompt("specs/9-a.md", text, [], &[]),
            format!(
                "This is a critique of a SPEC, not code: the text below is a design and its \
                 Done-when criteria, written before any run builds them. In your persona's \
                 critique rules a unit reads as a criterion, and a reject as a BLOCKING finding. \
                 Every persona or discipline duty that conflicts with a spec critique is void for \
                 this task: reviewing lenses and a diff, the rule against rendering a verdict, \
                 running gates or any build or test command, editing a file, and recording \
                 through `rigger_emit`, `rigger_progress` or `rigger_scratch`. Read the spec and \
                 the repository; the finding lines and the verdict line of your final message are \
                 the only output.\n\nThe output contract: one finding per line, then the verdict \
                 as the last line:\n\n\
                 <critic id> | BLOCKING | <criterion n or Design block title> | <exact reading \
                 that breaks> | <smallest Design change that closes it>\n\
                 <critic id> | NON-BLOCKING | ...\n\
                 {{\"verdict\":\"reject\"}}\n\n\
                 A finding line has five `|`-separated fields whose second is exactly BLOCKING or \
                 NON-BLOCKING; any other line is prose. `<critic id>` is your own short label for \
                 the finding. The verdict is reject when any line is BLOCKING, else \
                 approve.\n\nThe spec under critique, `specs/9-a.md`, verbatim:\n\n{text}"
            )
        );
    }

    /// Spec 123, THE PASS FRAMING IS CONTRACT: with recorded findings, the prompt carries the
    /// recorded-findings clause and one line per finding, its summary, in the order given, then a
    /// blank line, after the output contract and before the spec text, which stays the verbatim
    /// tail.
    #[test]
    fn the_spec_critique_prompt_carries_the_recorded_findings_before_the_spec_text() {
        let text = "# 9 - A spec\n\n## Done when\n\n- [ ] a test proves X\n";
        let recorded = [
            finding(
                "sc-0123456789abcdef-0-1",
                true,
                ["C1", "criterion 1", "reads two ways", "say which"],
            ),
            finding(
                "sc-0123456789abcdef-1-1",
                false,
                ["C9", "Design", "never says when", "say when"],
            ),
        ];
        assert_eq!(
            spec_critique_prompt("specs/9-a.md", text, &recorded, &[]),
            format!(
                "{CRITIQUE_FRAMING}{CRITIQUE_OUTPUT_CONTRACT}The findings already recorded for \
                 this text follow, one per line as <severity> | <location> | <reading> | <fix>. A \
                 finding among these lines is recorded and is not reported again: report only \
                 findings not among them, and when there is none to add, write no finding line and \
                 the verdict line {{\"verdict\":\"approve\"}}.\n\
                 BLOCKING | criterion 1 | reads two ways | say which\n\
                 NON-BLOCKING | Design | never says when | say when\n\
                 \n\
                 The spec under critique, `specs/9-a.md`, verbatim:\n\n{text}"
            )
        );
    }

    /// Spec 201, THE CRITIC BEFORE A RUN is told of the questions already asked about the spec and
    /// the answer that stands for each, as every agent of a run is, then a blank line, after the
    /// output contract and any recorded findings and before the spec text, which stays the verbatim
    /// tail. It is shown no way to raise one.
    #[test]
    fn the_spec_critique_prompt_tells_of_the_questions_asked_before_the_spec_text() {
        let decided = |data| ev_value(TYPE_DECISION_MADE, data);
        let asked = questions::asked(&[
            decided(asking_about("q-1", "specs/9-a.md")),
            decided(asking_about("q-2", "specs/9-a.md")),
            decided(answering("a-1", "q-1", "go on")),
        ]);
        let told = already_asked(&[
            told_line(&questions::one_line(&asked[0]), Some("go on")),
            told_line(&questions::one_line(&asked[1]), None),
        ]);
        let fields = ["C1", "criterion 1", "reads two ways", "say which"];
        // (the findings recorded, what the prompt holds of them)
        let rows = [
            (vec![], String::new()),
            (
                vec![finding("sc-0123456789abcdef-0-1", true, fields)],
                format!(
                    "{CRITIQUE_RECORDED_FINDINGS}\nBLOCKING | criterion 1 | reads two ways | say \
                     which\n\n"
                ),
            ),
        ];
        for (findings, recorded) in rows {
            assert_eq!(
                spec_critique_prompt("specs/9-a.md", "# 9\n", &findings, &asked),
                format!(
                    "{CRITIQUE_FRAMING}{CRITIQUE_OUTPUT_CONTRACT}{recorded}{told}\n\nThe spec \
                     under critique, `specs/9-a.md`, verbatim:\n\n# 9\n"
                ),
                "with {} recorded",
                findings.len()
            );
        }
    }

    /// Spec 121, criterion 16: over the placeholder fixture the critique prompt is its registry
    /// groups concatenated in registry order, on each branch: with no recorded finding, and with
    /// one, whose summary line and the line breaks around it are the skeleton the test inserts
    /// after the recorded-findings group, since neither a skeleton nor a joiner is a group.
    #[test]
    fn the_spec_critique_prompt_is_its_groups_concatenated_on_each_branch() {
        use crate::prompt_surface::prompt_groups;
        use crate::prompt_surface_fixtures::{assert_renders, GroupPicks};
        let picks = GroupPicks::new(prompt_groups());
        let groups = |names: &[&str]| picks.rendered("review::spec_critique_prompt", names);
        let recorded = finding(
            "{id}",
            true,
            ["{critic}", "{location}", "{reading}", "{fix}"],
        );
        let cases = [
            (
                "no recorded finding",
                vec![],
                groups(&[
                    "CRITIQUE_FRAMING",
                    "CRITIQUE_OUTPUT_CONTRACT",
                    "CRITIQUE_SPEC_TAIL",
                ]),
            ),
            (
                "one recorded finding",
                vec![recorded.clone()],
                format!(
                    "{}\n{}\n\n{}",
                    groups(&[
                        "CRITIQUE_FRAMING",
                        "CRITIQUE_OUTPUT_CONTRACT",
                        "CRITIQUE_RECORDED_FINDINGS",
                    ]),
                    recorded.summary(),
                    groups(&["CRITIQUE_SPEC_TAIL"]),
                ),
            ),
        ];
        for (case, findings, expected) in cases {
            let render = spec_critique_prompt("{spec_path}", "{spec_text}", &findings, &[]);
            assert_renders(case, &render, &expected);
        }
    }

    #[test]
    fn the_critique_output_contract_carries_the_finding_lines_and_the_verdict_line() {
        for line in [
            "<critic id> | BLOCKING | <criterion n or Design block title> | <exact reading that \
             breaks> | <smallest Design change that closes it>\n",
            "<critic id> | NON-BLOCKING | ...\n",
            "{\"verdict\":\"reject\"}\n",
        ] {
            assert!(
                CRITIQUE_OUTPUT_CONTRACT.contains(line),
                "the output contract carries {line:?}"
            );
        }
    }

    /// The verdict words the critic is told to write are the ones the derived verdict and the
    /// gate read: a prompt literal cannot interpolate the consts, so this holds them equal.
    #[test]
    fn the_critique_prompt_clauses_spell_their_verdict_words_as_the_verdict_constants() {
        assert_eq!(
            last_verdict(CRITIQUE_OUTPUT_CONTRACT).as_deref(),
            Some(VERDICT_REJECT),
            "the output contract's example verdict line"
        );
        let rule = format!(
            "The verdict is {VERDICT_REJECT} when any line is BLOCKING, else {VERDICT_APPROVE}."
        );
        assert!(
            CRITIQUE_OUTPUT_CONTRACT.contains(&rule),
            "the output contract states the derived verdict's rule as {rule:?}"
        );
        let clean = json!({ "verdict": VERDICT_APPROVE }).to_string();
        assert!(
            CRITIQUE_RECORDED_FINDINGS.contains(&clean),
            "the recorded-findings clause's verdict line for no new finding is {clean:?}"
        );
    }

    #[test]
    fn a_spec_path_is_made_repo_relative_lexically_and_refused_outside_the_root() {
        let root = Path::new("/work/repo");
        let norm = |p: &str| normalize_spec_path(root, p);
        assert_eq!(norm("specs/a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(norm("./specs/./a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(norm("/work/repo/specs/a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(
            norm("/work/repo/specs/../docs/a.md").as_deref(),
            Some("docs/a.md")
        );
        assert_eq!(norm("specs/../a.md").as_deref(), Some("a.md"));
        for outside in [
            "/work/other/a.md",
            "/work/repository/a.md",
            "/work/repo/../a.md",
            "../repo/specs/a.md",
            "specs/../../a.md",
            "/../../a.md",
        ] {
            assert_eq!(norm(outside), None, "{outside:?} is outside {root:?}");
        }
    }

    /// A critique of one pass, at attempt 0, whose result sits at log position 10, holding
    /// `findings` as `(id, blocking)` in finding order.
    fn critique_at_ten(findings: &[(&str, bool)]) -> Critique {
        Critique {
            passes: vec![pass_at(10, 0, findings)],
        }
    }

    /// A `DecisionMade` at log position `position` governing `governs` and resolving `resolves`.
    fn resolution(position: u64, governs: &[&str], resolves: &[&str]) -> Event {
        ev_at(
            position,
            crate::contextgraph::TYPE_DECISION_MADE,
            json!({"id": format!("res-{position}"), "summary": "closed", "governs": governs,
                   "resolves": resolves}),
        )
    }

    /// Spec 112, A NEW RUN IS REFUSED UNTIL ITS CRITIQUE IS CLEAN: the open findings are the
    /// critique's BLOCKING ids, in finding order, minus each id a `DecisionMade` recorded after
    /// the critique's result names in `resolves` while its `governs` names the spec under any
    /// spelling that normalizes to it; nothing else closes one.
    #[test]
    fn the_open_findings_are_the_blocking_ids_no_later_resolution_of_the_spec_names() {
        let root = Path::new("/work/repo");
        let spec = "specs/a.md";
        let critique = critique_at_ten(&[
            ("b1", true),
            ("n2", false),
            ("b3", true),
            ("b4", true),
            ("b5", true),
        ]);
        let open = |decisions: &[Event]| open_findings(&critique, decisions, spec, root);
        assert_eq!(
            open(&[]),
            ["b1", "b3", "b4", "b5"],
            "unresolved: every BLOCKING id in finding order, never a NON-BLOCKING one"
        );
        assert_eq!(
            open(&[
                resolution(11, &["./specs/a.md"], &["b1"]),
                resolution(
                    12,
                    &["specs/other.md", "/work/repo/specs/a.md"],
                    &["b3", "n2", "ghost"]
                ),
            ]),
            ["b4", "b5"],
            "a later resolution governing the spec, relative or absolute, closes the ids it \
             names; a NON-BLOCKING or unknown id it names changes nothing"
        );
        assert_eq!(
            open(&[
                resolution(10, &[spec], &["b1"]),
                resolution(9, &[spec], &["b3"]),
                resolution(13, &["specs/other.md"], &["b4"]),
                resolution(14, &["/elsewhere/specs/a.md", "../specs/a.md"], &["b4"]),
                ev_at(
                    15,
                    crate::contextgraph::TYPE_LESSON_LEARNED,
                    json!({"id": "l", "governs": [spec], "resolves": ["b5"]})
                ),
                ev_at(
                    16,
                    crate::contextgraph::TYPE_DECISION_MADE,
                    json!({"id": "s", "governs": spec, "resolves": ["b5"]})
                ),
                resolution(17, &[], &["b5"]),
            ]),
            ["b1", "b3", "b4", "b5"],
            "a resolution at or before the critique's result, one governing another spec or a \
             path outside the root, another event type, a governs that is no list and one that names \
             nothing, as a question's must, close nothing"
        );
        assert_eq!(
            open_findings(&critique_at_ten(&[("n1", false)]), &[], spec, root),
            Vec::<String>::new(),
            "a critique with no BLOCKING finding has none open"
        );
        let mut approving = critique_at_ten(&[("b1", true), ("n2", false)]);
        approving.passes[0].verdict = VERDICT_APPROVE.to_string();
        assert_eq!(
            open_findings(&approving, &[], spec, root),
            ["b1"],
            "an approve beside a BLOCKING line still counts as blocking: the verdict is never read"
        );
    }

    /// A later resolution whose `governs` cites lines of the spec (`path:line`, `path:from-to`)
    /// governs the spec, so it closes the ids it names.
    #[test]
    fn a_resolution_citing_lines_of_the_spec_closes_the_ids_it_names() {
        let critique = critique_at_ten(&[("b1", true), ("b2", true), ("b3", true)]);
        assert_eq!(
            open_findings(
                &critique,
                &[
                    resolution(11, &["specs/a.md:12"], &["b1"]),
                    resolution(12, &["/work/repo/specs/a.md:3-9"], &["b2"]),
                ],
                "specs/a.md",
                Path::new("/work/repo"),
            ),
            ["b3"],
            "a resolution citing lines of the spec, relative or absolute, closes its ids"
        );
    }

    /// Spec 123, readers of the union: the open findings are the union's BLOCKING ids, and a
    /// resolution closes an id only when the store recorded it after the result of the pass that
    /// minted that id.
    #[test]
    fn a_resolution_closes_an_id_only_after_the_result_of_the_pass_that_minted_it() {
        let critique = Critique {
            passes: vec![
                pass_at(10, 0, &[("a", true), ("n", false)]),
                pass_at(20, 1, &[("b", true)]),
            ],
        };
        for (position, open) in [
            (9, &["a", "b"][..]),
            (10, &["a", "b"]),
            (11, &["b"]),
            (19, &["b"]),
            (20, &["b"]),
            (21, &[]),
        ] {
            assert_eq!(
                open_findings(
                    &critique,
                    &[resolution(position, &["specs/a.md"], &["a", "n", "b"])],
                    "specs/a.md",
                    Path::new("/work/repo"),
                ),
                open,
                "a resolution at {position} of pass 0's result at 10 and pass 1's at 20"
            );
        }
    }

    /// A `ReviewFinding` of `id` about `about` saying `summary`.
    fn finding_event(id: &str, about: &[&str], summary: &str) -> Event {
        ev_at(
            0,
            TYPE_REVIEW_FINDING,
            json!({"id": id, "by": "lens:sdet", "summary": summary, "about": about}),
        )
    }

    /// The event recording `unit`'s review `verdict` (`approve` or `reject`) whose verdict line
    /// upholds `upheld`: an approve's `reviewed` status evidence, a reject's `UnitFailed`.
    fn judged(unit: &str, verdict: &str, upheld: &[&str]) -> Event {
        let line = json!({"verdict": verdict, "upheld": upheld}).to_string();
        let (type_, body) = if verdict == "approve" {
            (
                ledger::TYPE_UNIT_STATUS,
                json!({"id": unit, "status": "reviewed", "evidence": {"review": format!("judged\n{line}")}}),
            )
        } else {
            (
                ledger::TYPE_UNIT_FAILED,
                json!({"id": unit, "attempts": 1, "cause": "reject", "review_reason": line}),
            )
        };
        ev_at(0, type_, body)
    }

    /// The `UnitIntegrated` of `unit`.
    fn integrated(unit: &str) -> Event {
        ev_at(
            0,
            ledger::TYPE_UNIT_INTEGRATED,
            json!({"id": unit, "commit": "abc"}),
        )
    }

    /// The note `id` about `about` saying `summary`.
    fn note(id: &str, about: &[&str], summary: &str) -> RunNote {
        RunNote {
            id: id.to_string(),
            about: about.iter().map(|a| a.to_string()).collect(),
            summary: summary.to_string(),
        }
    }

    #[test]
    fn the_run_notes_are_the_upheld_findings_of_integrated_units_once_each() {
        let cases: Vec<(&str, Vec<Event>, Vec<RunNote>)> = vec![
            (
                "no verdict upheld anything",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    judged("u1", "approve", &[]),
                    integrated("u1"),
                ],
                vec![],
            ),
            (
                "an approve's upheld finding on an integrated unit",
                vec![
                    finding_event("n1", &["a.rs:4"], "a"),
                    judged("u1", "approve", &["n1"]),
                    integrated("u1"),
                ],
                vec![note("n1", &["a.rs:4"], "a")],
            ),
            (
                "a reject's upheld finding, and one upheld again on the approving round, once",
                vec![
                    finding_event("n1", &["a.rs"], "first text"),
                    finding_event("b1", &["b.rs"], "blocking"),
                    judged("u1", "reject", &["n1", "b1"]),
                    finding_event("n1", &["a.rs:9"], "latest text"),
                    judged("u1", "approve", &["n1"]),
                    integrated("u1"),
                ],
                vec![
                    note("b1", &["b.rs"], "blocking"),
                    note("n1", &["a.rs:9"], "latest text"),
                ],
            ),
            (
                "two integrated units upholding the same id carry it once",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    judged("u1", "approve", &["n1"]),
                    judged("u2", "approve", &["n1"]),
                    integrated("u1"),
                    integrated("u2"),
                ],
                vec![note("n1", &["a.rs"], "a")],
            ),
            (
                "a later round's reject that converged upholds through its reviewed evidence",
                vec![
                    finding_event("c1", &["c.rs:2"], "wording"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "reviewed", "evidence": {"review": "converged\n{\"verdict\":\"reject\",\"upheld\":[\"c1\"]}"}}),
                    ),
                    integrated("u1"),
                ],
                vec![note("c1", &["c.rs:2"], "wording")],
            ),
            (
                "a unit that never integrated carries nothing",
                vec![
                    finding_event("g1", &["g.rs"], "ghost"),
                    judged("ghost", "reject", &["g1"]),
                    judged("ghost", "approve", &["g1"]),
                ],
                vec![],
            ),
            (
                "an upheld id no finding carries is left out",
                vec![judged("u1", "approve", &["missing"]), integrated("u1")],
                vec![],
            ),
            (
                "an approve with no verdict line upholds nothing",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "reviewed", "evidence": {"review": "approved"}}),
                    ),
                    integrated("u1"),
                ],
                vec![],
            ),
            (
                "a status other than reviewed is no verdict",
                vec![
                    finding_event("n1", &["a.rs"], "a"),
                    ev_at(
                        0,
                        ledger::TYPE_UNIT_STATUS,
                        json!({"id": "u1", "status": "verified", "evidence": {"review": r#"{"verdict":"approve","upheld":["n1"]}"#}}),
                    ),
                    integrated("u1"),
                ],
                vec![],
            ),
        ];
        for (why, events, want) in cases {
            assert_eq!(run_notes(&events).unwrap(), want, "{why}");
        }
    }

    #[test]
    fn the_spec_root_is_the_repository_else_the_project_directory() {
        assert_eq!(
            spec_root(Path::new("/proj"), "/work/repo"),
            PathBuf::from("/work/repo")
        );
        assert_eq!(spec_root(Path::new("/proj"), ""), PathBuf::from("/proj"));
    }

    /// A lens step of `agents`.
    fn lens_step(agents: &[&str]) -> ReviewStep {
        ReviewStep::Lenses(agents.iter().map(|a| a.to_string()).collect())
    }

    /// A minter spelling each token's kind, agent and 1-based ordinal among the steps of its
    /// kind, so a roster shows which step each of its tokens came from.
    fn ordinal_mint(kind: ReviewKind, agent: &str, k: u32) -> String {
        format!("{kind:?}:{agent}:{k}")
    }

    #[test]
    fn a_step_roster_mints_every_spawn_of_every_earlier_step_and_a_lens_step_none() {
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        let canonical: &[ReviewStep] = &[lens_step(&["a", "b"]), x(), z()];
        let dropped: &[ReviewStep] = &[lens_step(&["a", "b"]), z()];
        let no_lenses: &[ReviewStep] = &[x(), z()];
        let one_step: &[ReviewStep] = &[z()];
        let five: &[ReviewStep] = &[lens_step(&["a", "b"]), x(), lens_step(&["c"]), x(), z()];
        let lens_twice: &[ReviewStep] = &[lens_step(&["a"]), lens_step(&["a"]), z()];
        let token: fn(ReviewKind, &str, u32) -> String = review_step_role;
        let ordinal: fn(ReviewKind, &str, u32) -> String = ordinal_mint;
        let rows = [
            (canonical, 0, token, vec![]),
            (canonical, 1, token, vec!["lens:a", "lens:b"]),
            (canonical, 2, token, vec!["lens:a", "lens:b", "adversary"]),
            // One past the last step: the roster a step appended after them would carry.
            (
                canonical,
                3,
                token,
                vec!["lens:a", "lens:b", "adversary", "adjudicator"],
            ),
            // The DROPPED adversary: the adjudicator's roster names the lenses alone.
            (dropped, 1, token, vec!["lens:a", "lens:b"]),
            (no_lenses, 0, token, vec![]),
            (no_lenses, 1, token, vec!["adversary"]),
            (one_step, 0, token, vec![]),
            (five, 0, ordinal, vec![]),
            (five, 1, ordinal, vec!["Lens:a:1", "Lens:b:1"]),
            // A lens step after the adversary still carries no roster.
            (five, 2, ordinal, vec![]),
            (
                five,
                3,
                ordinal,
                vec!["Lens:a:1", "Lens:b:1", "Adversary:x:1", "Lens:c:2"],
            ),
            (
                five,
                4,
                ordinal,
                vec![
                    "Lens:a:1",
                    "Lens:b:1",
                    "Adversary:x:1",
                    "Lens:c:2",
                    "Adversary:x:2",
                ],
            ),
            (
                five,
                5,
                ordinal,
                vec![
                    "Lens:a:1",
                    "Lens:b:1",
                    "Adversary:x:1",
                    "Lens:c:2",
                    "Adversary:x:2",
                    "Adjudicator:z:1",
                ],
            ),
            // A lens agent in two lens steps is rostered once per step, under each step's token.
            (lens_twice, 2, ordinal, vec!["Lens:a:1", "Lens:a:2"]),
            (lens_twice, 2, token, vec!["lens:a", "lens:a@2"]),
            (lens_twice, 1, ordinal, vec![]),
            // Each token of a repeated kind, the second adversary agent the first's.
            (
                five,
                3,
                token,
                vec!["lens:a", "lens:b", "adversary", "lens:c@2"],
            ),
            (
                five,
                5,
                token,
                vec![
                    "lens:a",
                    "lens:b",
                    "adversary",
                    "lens:c@2",
                    "adversary@2",
                    "adjudicator",
                ],
            ),
        ];
        for (steps, index, mint, roster) in rows {
            assert_eq!(
                step_roster(steps, index, mint),
                roster,
                "{steps:?} at {index}"
            );
        }
    }

    /// A step's ordinal counts the steps of its own kind up to and including it, a pure function
    /// of the sequence and the index: the other kinds between two steps of a kind add nothing.
    #[test]
    fn a_step_ordinal_counts_the_steps_of_its_kind_up_to_it() {
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        let five = [lens_step(&["a", "b"]), x(), lens_step(&["c"]), x(), z()];
        for (index, ordinal) in [(0, 1), (1, 1), (2, 2), (3, 2), (4, 1)] {
            assert_eq!(step_ordinal(&five, index), ordinal, "step {index}");
        }
        let three = [lens_step(&["a"]), lens_step(&["a"]), lens_step(&["b"])];
        for (index, ordinal) in [(0, 1), (1, 2), (2, 3)] {
            assert_eq!(step_ordinal(&three, index), ordinal, "step {index}");
        }
        assert_eq!(step_ordinal(&[z()], 0), 1, "a lone adjudicator step");
    }

    #[test]
    fn the_review_and_adjudicator_rosters_are_the_canonical_sequences_step_rosters() {
        // (lenses, adversary, review_roster, adjudicator_roster): the rows the step-roster
        // table above pins under the real minter, and the sequence with neither key, which that
        // table holds no row for.
        let ab: Vec<String> = vec!["a".into(), "b".into()];
        for (lenses, adversary, review, adjudicator) in [
            (
                &ab[..],
                "x",
                vec!["lens:a", "lens:b"],
                vec!["lens:a", "lens:b", "adversary"],
            ),
            (
                &ab[..],
                "",
                vec!["lens:a", "lens:b"],
                vec!["lens:a", "lens:b"],
            ),
            (&[][..], "x", vec![], vec!["adversary"]),
            (&[][..], "", vec![], vec![]),
        ] {
            assert_eq!(review_roster(lenses), review, "review_roster({lenses:?})");
            assert_eq!(
                adjudicator_roster(lenses, adversary),
                adjudicator,
                "adjudicator_roster({lenses:?}, {adversary:?})"
            );
        }
    }

    /// Every recording tool of the spawn's own server is on the critic's deny list: the list
    /// names them by position, so a tool [`SPAWN_BOUND_TOOLS`] gains past those positions turns
    /// this red until the list names it too.
    #[test]
    fn every_spawn_bound_tool_is_denied_to_the_critic() {
        let allowed: Vec<&str> = SPAWN_BOUND_TOOLS
            .iter()
            .copied()
            .filter(|t| !CRITIC_DENIED_TOOLS.contains(t))
            .collect();
        assert_eq!(allowed, Vec::<&str>::new());
    }
}
