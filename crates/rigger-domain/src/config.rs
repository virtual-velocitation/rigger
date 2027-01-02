//! The declarative surface of Rigger: agent definition files (markdown with YAML
//! frontmatter) and a workflow YAML, loaded and parsed into runtime types. Plain value
//! types plus the pure parsing, checking and lint functions; nothing here depends on the
//! conductor. Reading them from a project's files, and looking a gate's `requires` up on `PATH`, is
//! the config adapter's.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::failure;
use crate::run_at::{RunAt, RunAtMap};
use crate::spawn::{ReviewKind, STEP_TOKEN_SEPARATOR};

/// The checks that read nothing but the configuration.
#[cfg(any(feature = "store", not(feature = "core")))]
mod check;

/// The per-project state directory at a project's root (like `.git/`): the declarative
/// surface (`workflow.yml`, `agents/`, `instructions/`, `seat/`) and every store rigger keeps.
/// The ONE spelling of that directory name; every path under it is built from this.
pub const RIGGER_DIR: &str = ".rigger";

/// The workflow definition's file under [`RIGGER_DIR`], whose presence marks a directory as a
/// project. The ONE spelling of that file name.
pub const WORKFLOW_FILE: &str = "workflow.yml";

/// The operator instruction layer's directory under [`RIGGER_DIR`]. The ONE spelling of that
/// directory name.
pub const INSTRUCTIONS_DIR: &str = "instructions";

/// The seat layer's directory under [`RIGGER_DIR`]. The ONE spelling of that directory name.
pub const SEAT_DIR: &str = "seat";

#[derive(Debug, thiserror::Error)]
#[error("config: {0}")]
pub struct Error(pub String);

pub fn err(msg: impl Into<String>) -> Error {
    Error(msg.into())
}

/// Parse `body` as YAML into `T`, naming the dotted path of a `deny_unknown_fields`
/// violation as `<path>.<field>: unknown key` (spec 102 criterion 3) so every such
/// violation, on any config struct, at any nesting depth, reads the same way. What the
/// parser wrote after the field's name follows: the keys it accepts there, and the position
/// where it gives one (spec 231). Every OTHER parse error (a type mismatch, a missing field,
/// malformed YAML, ...) is not this shape and passes through with `yaml_serde`'s own message
/// unchanged.
///
/// THE DOTTED PATH IS TRACKED STRUCTURALLY (spec 102 Design, amended at
/// rigger-run@3df56f8): it comes from [`serde_path_to_error`] wrapping the `yaml_serde`
/// deserializer, never from searching the rendered error text. Three earlier rounds tried
/// exactly that - reformatting `yaml_serde`'s own already-path-prefixed message by
/// scanning it for delimiters (`": "`, `` "unknown field `" ``, `` "`, expected " ``) -
/// and each round's fix admitted a new way an operator-controlled key or value could echo
/// whichever delimiter the scan anchored on, up to a genuinely ambiguous input (an unknown
/// key literally named `` `z: unknown field `y` `` under `defaults:`) that made every scan
/// see more than one candidate boundary and fall back to the raw, un-reformatted message -
/// unmet criterion, not just an ugly one. A string search over untrusted content can never
/// fully close that class: only a tracker built from the actual field/key accesses the
/// deserializer performs, not from the text it renders afterward, is immune to what that
/// text happens to contain. [`serde_path_to_error::Error::path`] gives exactly that: its
/// final segment IS the literal key that was being read when the error fired, captured
/// (`serde_path_to_error`'s `CaptureKey`) before that key's own `deny_unknown_fields` check
/// ever runs, so it is the offending field's exact text even when the violation is a
/// rejected key rather than a successfully-read one.
///
/// Classifying an "unknown field" violation (vs. every other parse error, e.g. a type
/// mismatch whose invalid VALUE happens to contain the text `"unknown field \`"`) reuses
/// that same structural certainty instead of scanning for a marker: with the exact,
/// already-trusted parent path and field name in hand, the only question left is whether
/// `yaml_serde`'s own message is literally `"<parent>: unknown field \`<field>\`..."` (or,
/// at the document root, `"unknown field \`<field>\`..."`) - a plain prefix check against
/// two known strings, never a search for a delimiter that content elsewhere in the message
/// could also contain, so it cannot be fooled by what either string happens to hold.
///
/// Two bugs in HOW that plan is carried out (not in where the path comes from) surfaced a
/// round later, both in this function's own recomposition of `e.path()`'s segments back
/// into text: (1) the parent-path join was unconditional `.join(".")` over pre-stringified
/// segments, which puts a "." before a `Segment::Seq` index - `yaml_serde`'s own rendering
/// (and `serde_path_to_error::Path`'s own `Display`, relied on for the FULL path) never
/// does, so the classification silently missed every unknown field inside a `Vec<T>`
/// element. (2) the reported path joined a `Segment::Map` key's raw text with the same "."
/// the format uses as a separator, so a key that itself contains a literal "." (a stage
/// name, e.g. - legal today, unrestricted) recomposed a path indistinguishable from
/// genuine nesting. [`render_path_segments`] fixes both: it reproduces the Seq-skips-
/// separator rule both libraries already agree on (so a hand-rolled PREFIX rendering - over
/// `segments[..len-1]`, which neither library exposes a public way to build a `Path` over -
/// stays in step with their full-path `Display`), and its `escape_keys` mode
/// backslash-escapes an embedded "." (and the escape character itself) inside a key so only
/// an UN-escaped "." is ever a real separator in the text reported to the operator.
pub fn parse_yaml_naming_unknown_keys<T>(body: &str) -> Result<T, String>
where
    T: serde::de::DeserializeOwned,
{
    let de = yaml_serde::Deserializer::from_str(body);
    serde_path_to_error::deserialize(de).map_err(|e| {
        // Segments computed from the tracker's path BEFORE `into_inner` consumes `e`.
        let segments: Vec<serde_path_to_error::Segment> = e.path().iter().cloned().collect();
        let inner_msg = e.into_inner().to_string();
        let Some(field) = segments.last() else {
            // No segment at all (e.g. the document itself is not a mapping): not an
            // unknown-key shape by construction.
            return inner_msg;
        };
        // RAW (unescaped) rendering: must match `yaml_serde`'s own message text exactly, so
        // it uses the same Seq-skips-separator rule that text does, never escaping (escaping
        // would make a dot-bearing key's `expected_prefix` diverge from `inner_msg`, which
        // never escapes either).
        let raw_parent = render_path_segments(&segments[..segments.len() - 1], false);
        let expected_prefix = if raw_parent.is_empty() {
            format!("unknown field `{field}`")
        } else {
            format!("{raw_parent}: unknown field `{field}`")
        };
        if let Some(accepted) = inner_msg.strip_prefix(&expected_prefix) {
            // The path REPORTED to the operator is a separate, escaped rendering of the
            // FULL path (including `field`, the final segment) - see the doc comment above.
            let escaped_path = render_path_segments(&segments, true);
            format!("{escaped_path}: unknown key{accepted}")
        } else {
            inner_msg
        }
    })
}

/// Render `segments` as a dotted path, reproducing `serde_path_to_error::Path`'s (and
/// `yaml_serde`'s own internal `Path`'s) separator rule: no "." before a `Segment::Seq`
/// index, so `[N]` glues to its parent exactly like both libraries' `Display` impls already
/// do. Neither exposes a public way to build a `Path` over a sub-slice of segments, so this
/// is the only way to keep a PREFIX rendering (`segments[..len-1]`) in step with their
/// full-path `Display`.
///
/// `escape_keys` additionally backslash-escapes a literal "." or "\\" inside a
/// `Segment::Map`/`Segment::Enum` key's own text, so the returned string can always be told
/// apart from one where that "." was a real separator: with escaping off this exactly
/// reproduces the raw text `yaml_serde` embeds in its own message (needed to classify it);
/// with escaping on it produces the path reported to the operator.
fn render_path_segments(segments: &[serde_path_to_error::Segment], escape_keys: bool) -> String {
    use serde_path_to_error::Segment;
    let mut out = String::new();
    let mut separator = "";
    for segment in segments {
        if !matches!(segment, Segment::Seq { .. }) {
            out.push_str(separator);
        }
        match segment {
            Segment::Map { key } | Segment::Enum { variant: key } if escape_keys => {
                for ch in key.chars() {
                    if ch == '.' || ch == '\\' {
                        out.push('\\');
                    }
                    out.push(ch);
                }
            }
            other => out.push_str(&other.to_string()),
        }
        separator = ".";
    }
    out
}

/// AgentDef is one agent, declared in a .rigger/agents/<id>.md file: YAML
/// frontmatter plus a markdown prompt body.
///
/// Deliberately NOT `#[serde(deny_unknown_fields)]` (spec 102 criterion 3 scopes "every
/// config level" to the internal `workflow.yml` schema tree, not this one): `rigger setup
/// --agents` imports agents from FOREIGN collections (the Claude Code / agency-agents
/// frontmatter shape) whose files carry fields Rigger does not model at all - `name`
/// (normalized to `id` before parsing), `description`, and others - and are meant to
/// pass through untouched on disk (`import_agents`, `tests::import_agents_copies_and_
/// normalizes_the_identity_field`). Rejecting them would break importing any real
/// foreign fleet, the opposite of this format's purpose.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AgentDef {
    pub id: String,
    #[serde(default)]
    pub model: String,
    /// A cheap-first model cascade (spec 10 unit 4): the successive model aliases this
    /// agent runs on across remediation attempts. Attempt 0 resolves rung 0 and each
    /// remediation attempt advances one rung, CLAMPED at the last rung once the ladder is
    /// exhausted, so a persistently-failing unit escalates from a cheap model to a strong
    /// one. Empty (the common case) means no cascade: the single [`model`](Self::model)
    /// alias is used on every attempt, exactly as before this field existed. When a ladder
    /// IS declared it takes precedence and `model` is ignored - `model` is the implicit
    /// one-rung ladder only when `model_ladder` is empty. Resolution lives in the single
    /// authority [`model_for_attempt`](Self::model_for_attempt).
    #[serde(default)]
    pub model_ladder: Vec<String>,
    /// The models the host may fall back to mid-session, in order and joined by commas, passed
    /// as `--fallback-model` on every launch (architecture addendum §4.1 launch table); empty
    /// (the default) omits the flag. A persona's own is passed as written, whichever attempt is
    /// running; [`running_at`](Self::running_at) builds the list an agent with a chosen model
    /// carries. Distinct from [`model_ladder`](Self::model_ladder), which picks the one model
    /// each remediation ATTEMPT launches on, resolved before the child starts.
    #[serde(default)]
    pub fallback_model: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub isolation: String,
    #[serde(default)]
    pub recurse: bool,
    /// The per-spawn wall-clock bound in SECONDS (spec 10, unit 3): a spawn of this
    /// agent whose liveness marker stays silent, outside any hold of the run, for longer
    /// than this is a hung/infra fault: its host stops a session silent past it and records
    /// the liveness fault. `None` (unset in the agent's frontmatter) inherits
    /// `defaults.max_wall_clock`, folded in at `config_store::load` time; a resolved `0`
    /// (or absent default) means unbounded - the agent is never timed out. Per-role by
    /// construction: each agent's own value overrides the workflow default.
    #[serde(default)]
    pub max_wall_clock: Option<u64>,
    /// Whether the agent's session may consult the host's advisor, a stronger model the session
    /// calls mid-turn when the host's own settings configure one. Absent or `true` inherits the
    /// host's setting, so nothing changes until a persona declares `advisor: false`: a role whose
    /// job is to judge someone else's work, which consults none. Read through the single
    /// authority [`without_advisor`](Self::without_advisor).
    #[serde(default)]
    pub advisor: Option<bool>,
    /// The effort this agent's session runs at, as text the host gives its meaning: each driver
    /// passes it as `--effort` on a spawn's launch, and rigger checks nothing about it. Empty
    /// (the default) omits the flag and leaves the session on its default. A value that is no
    /// scalar reads as empty (`effort_text`).
    #[serde(default, deserialize_with = "effort_text")]
    pub effort: String,
    /// Who chose what this agent carries, and why, when [`running_at`](Self::running_at) laid a
    /// choice over its persona; empty on the persona itself. Never read from a persona's file.
    /// Read through the single authority [`chosen_by`](Self::chosen_by).
    #[serde(skip)]
    pub chooser: String,
    #[serde(skip)]
    pub prompt: String,
}

/// A persona's `effort:` as text: a string as written, a number or a boolean as its printed text
/// and a tagged value as the value it tags. A null, a sequence and a mapping read as empty, and
/// none is reported, as an unknown key is not. What the parser itself refuses for any key still
/// fails the load: a doubled `effort:`, or a value such as a mapping that repeats a key.
fn effort_text<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    fn text(value: yaml_serde::Value) -> String {
        match value {
            yaml_serde::Value::String(written) => written,
            yaml_serde::Value::Number(number) => number.to_string(),
            yaml_serde::Value::Bool(flag) => flag.to_string(),
            yaml_serde::Value::Tagged(tagged) => text(tagged.value),
            yaml_serde::Value::Null
            | yaml_serde::Value::Sequence(_)
            | yaml_serde::Value::Mapping(_) => String::new(),
        }
    }
    yaml_serde::Value::deserialize(deserializer).map(text)
}

/// Gate is a verification command plus how much it is trusted.
#[derive(Clone, Debug, Deserialize)]
#[serde(
    deny_unknown_fields,
    expecting = "a gate, written { run: \"<command>\" }"
)]
pub struct Gate {
    #[serde(default)]
    pub run: String,
    #[serde(default)]
    pub kind: String,
    /// Optional blast-radius scope (spec 12, unit 3): the glob patterns naming the files
    /// this gate verifies. During the implement/remediate INNER LOOP the conductor runs
    /// only the gates whose `inputs` intersect the unit's grounded blast radius and logs a
    /// skip for the rest (never silent); the integrate step still runs the FULL library, so
    /// "done" is asserted against the exhaustive suite. An EMPTY `inputs` (the default) means
    /// the gate is UNSCOPED - it verifies the whole tree (e.g. a crate-wide `cargo test`) and
    /// so always runs, never narrowed away. Globs support `**` (any path segments), `*` (one
    /// segment), and `?` (one non-`/` char), matched against repo-relative paths.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// The executables this gate's command runs (spec 113, `gates.<id>.requires`): each entry
    /// is a file name looked up in the absolute `PATH` directories. Every validating load
    /// refuses a declared gate whose entry resolves to no executable there, so a missing tool
    /// fails at load, never mid-run. Empty (the default) requires nothing.
    #[serde(default)]
    pub requires: Vec<String>,
    /// Whether the conductor re-runs this gate on the merged tree after a unit lands
    /// (`gates.<id>.post_merge`). `false` declares the gate DIFF-SCOPED: it judges only the unit's
    /// own diff against the run branch, which a landed tree no longer differs from, so a post-merge
    /// run checks nothing and costs a full gate run. The post-merge pass then skips it and logs the
    /// skip with this reason; the implement pass still runs it before the merge. `true` (the
    /// default) keeps today's behaviour: the gate re-runs on the merged tree. The project declares
    /// it - the engine knows no gate by name.
    #[serde(default = "run_post_merge")]
    pub post_merge: bool,
}

/// The default of [`Gate::post_merge`]: a gate re-runs on the merged tree unless it says not to.
fn run_post_merge() -> bool {
    true
}

impl Default for Gate {
    fn default() -> Self {
        Gate {
            run: String::new(),
            kind: String::new(),
            inputs: Vec::new(),
            requires: Vec::new(),
            post_merge: run_post_merge(),
        }
    }
}

/// One registered REGENERABLE artifact rule (spec 88, criterion 1): `paths` names the glob
/// patterns (the same authority `Gate::inputs` uses) a merge conflict is checked against, and
/// `run` is the shell command that regenerates them fresh from the tree. A merge conflict
/// CONFINED entirely to paths some rule matches is resolved by the conductor itself - running
/// `run` in the unit's worktree and committing - with no implementer spawn at all; a conflict
/// that also touches a non-matching (source) path still re-parks the implementer for that part,
/// and the matching paths are regenerated in a follow-up commit after the implementer's own
/// commit lands (the design's "in that order").
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegenerateRule {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub run: String,
}

/// One extractor a project declares under `extractors:` (spec 125, THE EXTRACTORS KEY): the
/// file extensions it reads, each without its leading dot, and the command that runs it. An
/// absent key is its empty value, which [`check_extractors`] refuses.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExtractorDecl {
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub run: String,
}

/// The one check of a workflow's `extractors:` (spec 125, THE EXTRACTORS KEY). It walks the
/// declarations in name order and refuses the first malformed one, naming `extractors.<name>`: a
/// name outside `[a-z0-9_-]+`, a `run` naming no command, an empty `extensions`, an extension
/// that is empty or holds `.` or `/`, and an extension an earlier extractor in name order also
/// lists. One extractor listing an extension twice is accepted.
pub fn check_extractors(declared: &BTreeMap<String, ExtractorDecl>) -> Result<(), String> {
    let mut owners: HashMap<&str, &str> = HashMap::new();
    for (name, decl) in declared {
        let well_named = !name.is_empty()
            && name
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
        if !well_named {
            return Err(format!(
                "extractors.{name}: a name is one or more of a-z, 0-9, '_' and '-'"
            ));
        }
        if decl.run.trim().is_empty() {
            return Err(format!("extractors.{name}: run names no command"));
        }
        if decl.extensions.is_empty() {
            return Err(format!("extractors.{name}: extensions lists no extension"));
        }
        for extension in &decl.extensions {
            if extension.is_empty() || extension.contains(['.', '/']) {
                return Err(format!(
                    "extractors.{name}: extension {extension:?} is empty or holds '.' or '/'"
                ));
            }
            match owners.insert(extension, name) {
                Some(owner) if owner != name => {
                    return Err(format!(
                        "extractors.{name}: extension {extension:?} is also listed by extractors.{owner}"
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// One declarative failure rule (spec 10, unit 2), authored under
/// `defaults.failure_rules`. It matches a failure signal (a process's exit status,
/// terminating signal, and/or captured output) and classifies it, with a per-rule rerun
/// `limit` and exponential `backoff`. The runtime form is [`failure::FailureRule`]; this
/// is only the declarative surface. Rules are evaluated first-match-wins.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailureRuleDef {
    /// The match predicate. `match` is a Rust keyword, so it is deserialized under the
    /// field name `match` into `match_`.
    #[serde(default, rename = "match")]
    pub match_: MatchDef,
    /// One of `infra` | `product` | `flaky`. An unknown value fails validation.
    #[serde(default)]
    pub class: String,
    /// The rerun budget for a matching gate failure (the Bazel flaky-attempts count):
    /// how many additional times the gate is rerun before the failure is believed.
    /// 0 (the default) never reruns.
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub backoff: BackoffDef,
}

/// The declarative match predicate of a [`FailureRuleDef`]. Every PRESENT field must
/// match (logical AND); an absent field is a wildcard, so an all-absent `match` is the
/// catch-all a final `product` rule uses.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchDef {
    #[serde(default)]
    pub exit_status: Option<i32>,
    #[serde(default)]
    pub signal: Option<i32>,
    /// A regular expression matched against the failure's captured output.
    #[serde(default)]
    pub output_regex: Option<String>,
}

/// The declarative exponential backoff of a [`FailureRuleDef`]. The spec's
/// `{duration, factor, max}` is expressed as unambiguous MILLISECONDS
/// (`duration_ms` / `max_ms`) so a value like `1000` never reads as an ambiguous
/// bare "duration".
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackoffDef {
    /// Base delay before the first rerun, in milliseconds. 0 = no wait.
    #[serde(default)]
    pub duration_ms: u64,
    /// Multiplier applied per rerun. Absent / non-positive is treated as `1.0` (a flat
    /// backoff), never `0` (which would collapse every delay after the first to zero).
    #[serde(default)]
    pub factor: f64,
    /// Cap on the computed delay, in milliseconds. 0 = uncapped.
    #[serde(default)]
    pub max_ms: u64,
}

impl FailureRuleDef {
    /// Convert this declarative rule into its runtime [`failure::FailureRule`], compiling
    /// the `output_regex` and validating the class. Errors (a bad regex, an unknown
    /// class) surface at config load so a misauthored rule fails fast rather than at the
    /// first classification.
    pub fn to_rule(&self) -> Result<failure::FailureRule, Error> {
        let class = failure::FailureClass::parse(&self.class).ok_or_else(|| {
            err(format!(
                "failure rule has unknown class {:?} (want infra | product | flaky)",
                self.class
            ))
        })?;
        let output_regex = match &self.match_.output_regex {
            Some(pat) => Some(
                regex::Regex::new(pat)
                    .map_err(|e| err(format!("failure rule output_regex {pat:?}: {e}")))?,
            ),
            None => None,
        };
        let factor = if self.backoff.factor > 0.0 {
            self.backoff.factor
        } else {
            1.0
        };
        Ok(failure::FailureRule {
            matcher: failure::Matcher {
                exit_status: self.match_.exit_status,
                signal: self.match_.signal,
                output_regex,
            },
            class,
            limit: self.limit,
            backoff: failure::Backoff {
                duration: Duration::from_millis(self.backoff.duration_ms),
                factor,
                max: Duration::from_millis(self.backoff.max_ms),
            },
        })
    }
}

/// ReviewPanel is the sequence of review steps a unit reviews ITSELF with ([`Self::steps`]). It is
/// declared once on `defaults.review` and applied to every implementer unit; a stage may
/// override it with its own `review` block (section 3.2). The sequence takes one of two forms: the MAP
/// form sets the keys `lenses` (parallel), `adversary` (refutes the lenses) and `adjudicator`
/// (the neutral verdict that gates integration), each optional, and runs them in that canonical
/// order; the LIST form sets `steps` and runs its entries in the order they are declared, at
/// most one adjudicator step and that one last ([`Self::validate_steps`]). A panel that says it is a
/// meeting ([`Self::meeting`]) runs no sequence: the steps name who sits in it and who decides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPanel {
    #[serde(default)]
    pub lenses: Vec<String>,
    #[serde(default)]
    pub adversary: String,
    #[serde(default)]
    pub adjudicator: String,
    /// The LIST form: `Some` (an empty list included) takes the place of the three map keys, and
    /// `steps: null` reads as absent. Read through [`Self::steps`].
    #[serde(default)]
    pub steps: Option<Vec<ReviewStepDecl>>,
    /// The OPT-IN risk-tiered review-depth policy (spec 03 "adaptive review depth",
    /// spec 13 unit 4). When set, THIS panel is the FULL panel and `tiers.light` is
    /// the reduced roster a LOW-RISK unit reviews itself with; the conductor routes
    /// each unit to light-or-full by its observable risk before running the tiers
    /// (see `select_review_panel`). Absent (the shipped default and every existing
    /// workflow) means every unit runs this full panel and behavior is byte-for-byte
    /// unchanged - tiering is opt-in. Carried here (not on `Defaults`) so BOTH
    /// `defaults.review` and a per-stage `review` override inherit tiering through the
    /// one panel abstraction. Boxed to break the ReviewPanel -> ReviewDepth ->
    /// ReviewPanel type recursion (a fixed-size pointer instead of an infinite value).
    #[serde(default)]
    pub tiers: Option<Box<ReviewDepth>>,
    /// The members a LATER review round re-runs ([`LaterRounds`]), `all` when left out. Each
    /// panel reads its own, so a `tiers` light panel that leaves it out re-runs every member.
    #[serde(default)]
    pub later_rounds: LaterRounds,
    /// Whether the review is a MEETING (spec 234): the agents of the lens and adversary steps talk
    /// with the unit's builder until none of them has anything to add, and the adjudicator is called
    /// only for what they cannot settle. Each panel reads its own, so a `tiers` light panel that
    /// leaves it out runs its steps. A panel that is none is written with no such key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub meeting: bool,
}

/// The members of a panel a LATER review round of a unit re-runs: a round whose unit an earlier
/// round judged and sent back.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LaterRounds {
    /// Every member, as on the unit's first round.
    #[default]
    All,
    /// The members whose findings, recorded in any earlier round of the unit, the earlier
    /// round's verdict upheld, and the adjudicator step; every member when the verdict upheld no
    /// finding a member recorded, when that round ran under another review tier, or when the
    /// change since that round reaches a file none of its REQUIRED items names.
    Finders,
}

/// One entry of a panel's `steps` list, which names its step by the key of that step's kind. A
/// key is set when non-empty; an entry sets exactly one ([`ReviewPanel::validate_steps`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewStepDecl {
    #[serde(default)]
    pub lenses: Vec<String>,
    #[serde(default)]
    pub adversary: String,
    #[serde(default)]
    pub adjudicator: String,
}

impl ReviewStepDecl {
    /// The steps this entry's set keys name: the one it declares, on a validated workflow.
    fn steps(&self) -> Vec<ReviewStep> {
        keyed_steps(&self.lenses, &self.adversary, &self.adjudicator)
    }
}

/// The CANONICAL SEQUENCE of the three step keys, of a map-form panel or of a list entry: `Lenses`
/// when `lenses` is non-empty, then `Adversary` when `adversary` is set, then `Adjudicator` when
/// `adjudicator` is set.
fn keyed_steps(lenses: &[String], adversary: &str, adjudicator: &str) -> Vec<ReviewStep> {
    let mut steps = Vec::new();
    if !lenses.is_empty() {
        steps.push(ReviewStep::Lenses(lenses.to_vec()));
    }
    if !adversary.is_empty() {
        steps.push(ReviewStep::Adversary(adversary.to_string()));
    }
    if !adjudicator.is_empty() {
        steps.push(ReviewStep::Adjudicator(adjudicator.to_string()));
    }
    steps
}

/// The position in `steps` of each adjudicator step, in order.
fn adjudicator_positions(steps: &[ReviewStep]) -> impl Iterator<Item = usize> + '_ {
    steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.adjudicator().is_some())
        .map(|(i, _)| i)
}

/// Every step key in the CANONICAL SEQUENCE ([`keyed_steps`], with every key set).
fn step_keys() -> Vec<&'static str> {
    let steps = keyed_steps(&[String::new()], "set", "set");
    steps.iter().map(ReviewStep::key).collect()
}

/// `ids` in order, each id at its first position only.
pub fn first_seen(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// Refuse an agent id holding [`STEP_TOKEN_SEPARATOR`], with a bare message the caller prefixes
/// with the place that names the id.
pub fn check_agent_id(id: &str) -> Result<(), String> {
    if id.contains(STEP_TOKEN_SEPARATOR) {
        return Err(format!(
            "names agent {id:?}: an agent id never contains {STEP_TOKEN_SEPARATOR:?}, the \
             separator of a step token; rename the agent"
        ));
    }
    Ok(())
}

/// One step of a panel's review sequence ([`ReviewPanel::steps`]): a lens step of the agents it
/// runs in parallel, the adversary that refutes the steps before it, or the adjudicator whose
/// verdict gates integration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewStep {
    Lenses(Vec<String>),
    Adversary(String),
    Adjudicator(String),
}

impl ReviewStep {
    /// The agent ids this step spawns, in declared order: a lens step's lenses, else its one
    /// agent.
    pub fn agents(&self) -> &[String] {
        match self {
            ReviewStep::Lenses(ids) => ids,
            ReviewStep::Adversary(id) | ReviewStep::Adjudicator(id) => std::slice::from_ref(id),
        }
    }

    /// The agent of an adjudicator step, else `None`.
    pub fn adjudicator(&self) -> Option<&str> {
        match self {
            ReviewStep::Adjudicator(id) => Some(id),
            ReviewStep::Lenses(_) | ReviewStep::Adversary(_) => None,
        }
    }

    /// The kind of this step, what a roster minter and the step ordinal read.
    pub fn kind(&self) -> ReviewKind {
        match self {
            ReviewStep::Lenses(_) => ReviewKind::Lens,
            ReviewStep::Adversary(_) => ReviewKind::Adversary,
            ReviewStep::Adjudicator(_) => ReviewKind::Adjudicator,
        }
    }

    /// The key that declares a step of this kind.
    fn key(&self) -> &'static str {
        match self {
            ReviewStep::Lenses(_) => "lenses",
            ReviewStep::Adversary(_) => "adversary",
            ReviewStep::Adjudicator(_) => "adjudicator",
        }
    }
}

impl ReviewPanel {
    /// The panel's review sequence, the one authority every reader of its roster goes through:
    /// the entries of the `steps` list in their declared order when it is `Some`, else the
    /// CANONICAL SEQUENCE of the map keys ([`keyed_steps`]). Total, since a parse that skips
    /// `Config::check` reads it too: an entry names a step per key it set, and the map keys
    /// beside a list are not read. The `tiers` light panel is a panel of its own and names no
    /// step here.
    pub fn steps(&self) -> Vec<ReviewStep> {
        match &self.steps {
            Some(entries) => entries.iter().flat_map(ReviewStepDecl::steps).collect(),
            None => keyed_steps(&self.lenses, &self.adversary, &self.adjudicator),
        }
    }

    /// Whether this panel names no review step ([`Self::steps`]). An empty panel runs no
    /// per-unit review (the historical implement-then-integrate behavior). A
    /// `tiers` policy alone (no roster) is meaningless - there is no full panel to
    /// reduce from - so it does not make a panel non-empty.
    pub fn is_empty(&self) -> bool {
        self.steps().is_empty()
    }

    /// The configured risk-tiered depth policy, if any.
    pub fn depth(&self) -> Option<&ReviewDepth> {
        self.tiers.as_deref()
    }

    /// The panel a unit whose review is routed to `tier` runs: the light one of the depth policy at
    /// [`TIER_LIGHT`], else this whole one.
    pub fn at_tier(&self, tier: &str) -> &ReviewPanel {
        match self.depth() {
            Some(depth) if tier == TIER_LIGHT => &depth.light,
            _ => self,
        }
    }

    /// Whether a unit reviewed on this panel is reviewed in a meeting, at whichever tier.
    pub fn holds_a_meeting(&self) -> bool {
        self.meeting || self.depth().is_some_and(|depth| depth.light.meeting)
    }

    /// Whether one of this panel's [`Self::steps`] is an adjudicator step.
    fn has_adjudicator_step(&self) -> bool {
        adjudicator_positions(&self.steps()).next().is_some()
    }

    /// Every agent id this panel references, each once: the [`Self::full_roster`] AND, when a
    /// depth policy is configured, the light-tier ids it does not already list, for referential
    /// validation. Extending this to the light panel is what makes an unknown light-panel
    /// lens/adversary/adjudicator fail `config::load` like any other unresolved reference (spec
    /// 03: the light panel's agent ids are validated too). Terminates: the light panel's own
    /// `tiers` is `None` in every real config.
    pub fn agent_ids(&self) -> Vec<String> {
        let mut ids = self.full_roster();
        if let Some(depth) = self.depth() {
            ids.extend(depth.light.agent_ids());
        }
        first_seen(ids)
    }

    /// The agent ids on this panel's own top-level roster - the agents of each of its
    /// [`Self::steps`], each once at the first step naming it - WITHOUT the opt-in light-tier
    /// roster [`Self::agent_ids`] adds: the roster a unit that stays on the full panel reviews
    /// itself with.
    pub fn full_roster(&self) -> Vec<String> {
        first_seen(
            self.steps()
                .iter()
                .flat_map(|step| step.agents().iter().cloned()),
        )
    }

    /// The GATING agent ids this panel names, each once: the agent of its adjudicator step
    /// ([`Self::steps`]) then, recursively, the light tier's adjudicator. A gating agent's
    /// result-channel verdict gates integration; the lenses and the adversary do NOT render a
    /// gating verdict (the adversary "does not render the final verdict"), so only adjudicators
    /// are collected here. This is the roster the verdict-line lint
    /// ([`lint_gating_verdict_lines`]) inspects.
    pub fn gating_agent_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .steps()
            .iter()
            .filter_map(ReviewStep::adjudicator)
            .map(str::to_string)
            .collect();
        if let Some(depth) = self.depth() {
            ids.extend(depth.light.gating_agent_ids());
        }
        first_seen(ids)
    }

    /// Refuse a panel, or its light panel, whose declaration breaks the rules of a step sequence or
    /// of a meeting ([`Self::validate_meeting`]), with a bare message opening on the panel's scope
    /// (`review`, `review.tiers.light`) that the caller prefixes with where the panel sits.
    pub fn validate_steps(&self) -> Result<(), String> {
        self.validate_steps_under("review")
    }

    /// [`Self::validate_steps`] of the panel at `scope`, whose light panel is the next scope down.
    fn validate_steps_under(&self, scope: &str) -> Result<(), String> {
        if self.steps.is_some() {
            let map_form = keyed_steps(&self.lenses, &self.adversary, &self.adjudicator);
            if !map_form.is_empty() {
                let keys: Vec<&str> = map_form.iter().map(ReviewStep::key).collect();
                return Err(format!(
                    "{scope} sets steps and {}: a panel declares its steps as a list or as a \
                     map, never both",
                    keys.join(", ")
                ));
            }
        }
        for (i, entry) in self.steps.iter().flatten().enumerate() {
            let keys = entry.steps().len();
            if keys != 1 {
                return Err(format!(
                    "{scope} steps[{i}] sets {keys} keys: an entry sets exactly one of {}",
                    step_keys().join(", ")
                ));
            }
        }
        // Every entry names one step from here on, so a step's index is its entry's.
        let steps = self.steps();
        for (i, step) in steps.iter().enumerate() {
            let label = match self.steps {
                Some(_) => format!("steps[{i}]"),
                None => step.key().to_string(),
            };
            let mut named = HashSet::new();
            if let Some(id) = step.agents().iter().find(|id| !named.insert(*id)) {
                return Err(format!(
                    "{scope} {label} names agent {id:?} twice: a lens step runs each agent once"
                ));
            }
            for id in step.agents() {
                check_agent_id(id).map_err(|m| format!("{scope} {label} {m}"))?;
            }
        }
        let mut adjudicators = adjudicator_positions(&steps);
        if let Some(first) = adjudicators.next() {
            if let Some(second) = adjudicators.next() {
                return Err(format!(
                    "{scope} steps[{second}] is a second adjudicator step: a panel has at most one"
                ));
            }
            if first + 1 != steps.len() {
                return Err(format!(
                    "{scope} steps[{first}] is an adjudicator step with a step after it: the \
                     adjudicator step is the last step"
                ));
            }
        }
        self.validate_meeting(&steps)
            .map_err(|m| format!("{scope} sets meeting and {m}"))?;
        match self.depth() {
            Some(depth) => depth
                .light
                .validate_steps_under(&format!("{scope}.tiers.light")),
            None => Ok(()),
        }
    }

    /// Refuse this panel of `steps` where it is a meeting ([`Self::meeting`]) nobody could hold: one
    /// with no reviewer to talk to the builder, one with no adjudicator to decide what the room cannot
    /// settle, or one that picks the members a later round asks again.
    fn validate_meeting(&self, steps: &[ReviewStep]) -> Result<(), &'static str> {
        if !self.meeting {
            return Ok(());
        }
        if steps.iter().all(|step| step.adjudicator().is_some()) {
            return Err(
                "names no lens and no adversary: a meeting needs a reviewer to talk to the builder",
            );
        }
        if step_adjudicator(steps).is_none() {
            return Err(
                "names no adjudicator: a meeting needs one to decide what its room cannot settle",
            );
        }
        if self.later_rounds == LaterRounds::Finders {
            return Err("later_rounds: finders: every reviewer of a meeting sits in the next one");
        }
        Ok(())
    }

    /// Validate the depth policy's structural invariant: the gating verdict is mandatory
    /// on EVERY tier - only the adversary (and the extra lenses) flex (spec 03 / spec 13
    /// unit 4) - so BOTH the reduced LIGHT tier AND the enclosing FULL panel this depth
    /// policy sits on MUST name an adjudicator step, in either form.
    ///
    /// The full-panel check closes the inverted-guarantee hole: a high-risk unit routes
    /// to THIS (full) panel, and an empty full roster (or one with no adjudicator step)
    /// would let `review_unit` approve it trivially via `panel.is_empty()` - so the
    /// highest-risk units would get NO adjudicator while low-risk units got the light one.
    /// A full panel with an adjudicator step is necessarily non-empty, so this one check
    /// rejects both the empty-full-panel and the adjudicator-less-full-panel cases (and a
    /// per-stage `review:` that declares ONLY a `tiers:` policy with no roster - which
    /// `effective_review_panel` would otherwise silently discard back to defaults - now
    /// fails `config::load` loudly instead). The light-panel check likewise guards the
    /// low-risk route. Both fail `config::load` rather than silently, returning a bare
    /// message the caller wraps into its `Error` with the offending scope.
    pub fn validate_depth(&self) -> Result<(), String> {
        if let Some(depth) = self.depth() {
            // The enclosing FULL panel (this one) must name an adjudicator step: a high-risk
            // unit routes here, and an empty/adjudicator-less full panel would approve it
            // trivially. A panel with an adjudicator step is necessarily non-empty, so this
            // rejects both the empty-full-panel and the adjudicator-less cases.
            if !self.has_adjudicator_step() {
                return Err(
                    "a review.tiers policy requires its enclosing (full) panel to name an \
                     adjudicator step (the gating verdict is mandatory on every review tier - \
                     a high-risk unit routes to the full panel, so an empty/adjudicator-less \
                     full panel would approve it with no verdict)"
                        .to_string(),
                );
            }
            // ...and the reduced LIGHT tier a low-risk unit routes to must name one too.
            if !depth.light.has_adjudicator_step() {
                return Err(
                    "review.tiers.light must name an adjudicator step (the gating verdict is \
                     mandatory on every review tier - only the adversary flexes)"
                        .to_string(),
                );
            }
        }
        Ok(())
    }
}

/// ReviewDepth is the OPT-IN risk-tiered review policy (spec 03 "adaptive review
/// depth", spec 13 unit 4). Declared under a `review` block's `tiers:`, it routes
/// each implementer unit to the reduced `light` panel or the enclosing full panel by
/// the unit's OBSERVABLE risk - the exact signals the loop already computes: the
/// unit's grounded blast-radius file count against `threshold`, whether any
/// blast-radius file matches a `high_risk_paths` prefix/glob, and whether the unit's
/// gates FLAPPED (it needed remediation to reach green). The adjudicator and the full
/// gate suite stay mandatory on every tier - only the adversary and the extra lenses
/// flex - so the light route still gates integration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewDepth {
    /// The reduced roster a LOW-RISK unit reviews itself with (typically fewer lenses
    /// and no adversary). It must name an adjudicator step (`validate_depth`), and its
    /// agent ids are validated like the full panel's (`agent_ids`).
    #[serde(default)]
    pub light: ReviewPanel,
    /// The maximum grounded blast-radius file count for a unit to stay "low risk": a
    /// unit whose blast radius exceeds this runs the full panel. `0` (the default)
    /// means no unit qualifies as low-risk by size alone, so a workflow that declares
    /// `tiers` but forgets `threshold` keeps the full panel for every non-empty unit -
    /// tiering never silently weakens review.
    ///
    /// SIZE SIGNAL (spec 16 unit 3): the file count measured against `threshold` is the
    /// unit's `.safe` structural blast-radius view, NOT the capped grounded seed. On the
    /// STRUCTURAL (symbols) grounder `.safe` is the UNCAPPED grep-union-structural superset
    /// (the change's true structural width), so `threshold` is a LIVE size gate over that
    /// full width: it is NOT bounded above by the grounder's `k`, and a `threshold >= 8` is
    /// NO LONGER inert, so any change wider than the threshold routes to the full panel. Tune
    /// it to the structural-width distribution of your repo: set it too low and every unit
    /// exceeds it, collapsing tier routing to all-full and defeating the parallelism the
    /// light tier exists to retain; use `high_risk_paths` for breadth the size signal
    /// cannot express. With `grep` or `nop`, `.safe` is the grounded seed, so there the
    /// count is the grep-hit spread. Under every grounder it also counts each file the
    /// planner named for the unit, one the tree does not hold yet included.
    #[serde(default)]
    pub threshold: usize,
    /// Path prefixes / globs that force the FULL panel even for a small change: a unit
    /// whose blast radius touches any of these is high-risk regardless of size (e.g. a
    /// core trait or a spec file). An entry matches a blast-radius file by literal
    /// prefix OR by the same glob semantics gate `inputs:` use.
    #[serde(default)]
    pub high_risk_paths: Vec<String>,
}

/// One allowed time, and whose number it is.
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllowedTime {
    pub time: Duration,
    /// True for the number the project set, false for rigger's own.
    pub of_project: bool,
}

/// The two allowed times of a project (spec 322).
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllowedTimes {
    pub short: AllowedTime,
    pub long: AllowedTime,
}

#[cfg(any(feature = "store", not(feature = "core")))]
impl AllowedTimes {
    /// `defaults.allowed_time` and `allowed_time_long`, each the project's above 0. Rigger's own
    /// are the two bounds of `rigger watch`'s dead-driver signal: its heartbeat bound for the
    /// short time, its quiet bound for the long one.
    pub fn of(defaults: &Defaults) -> Self {
        let read = |secs: u64, riggers: Duration| AllowedTime {
            time: match secs {
                0 => riggers,
                _ => Duration::from_secs(secs),
            },
            of_project: secs != 0,
        };
        Self {
            short: read(
                defaults.allowed_time,
                crate::watch::DEAD_DRIVER_HEARTBEAT_BOUND,
            ),
            long: read(
                defaults.allowed_time_long,
                crate::watch::DEAD_DRIVER_QUIET_BOUND,
            ),
        }
    }
}

/// Defaults are workflow-wide fallbacks for stages that do not set their own.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    #[serde(default)]
    pub autonomy: String,
    /// Which grounder the loop uses (§3.2, §5.4, R4). UNSET / empty resolves to
    /// `symbols` (the structural symbol index and the default), NOT grep - so a
    /// workflow that says nothing gets structural grounding. `"symbols"` selects it
    /// explicitly; `"grep"` selects the literal substring grounder (reachable only
    /// when configured by name); `"nop"` grounds nothing. The retired vector engine
    /// (`"turbovec"` / `"vector"` / `"hybrid"`, spec 57) is REJECTED with a migration
    /// error naming the `symbols` default, never a silent grep degrade, and any other
    /// name FAILS LOUDLY too (see `grounder::grounder_for` / `main::select_grounder`).
    #[serde(default)]
    pub grounder: String,
    /// The review panel applied to every implementer unit (section 3.2): each
    /// unit runs its own lifecycle and reviews ITSELF with this panel unless its
    /// stage, or the fan-out template it was expanded from, overrides it with a `review`
    /// block. Declared once here, inherited by every planner-proposed unit too.
    #[serde(default)]
    pub review: ReviewPanel,
    /// A retired key nothing reads, kept so a workflow still carrying it parses and
    /// `Config::check` refuses it at any value, naming the line to delete.
    #[serde(default)]
    pub budget: Option<u32>,
    /// The remediation depth: how many attempts a failed unit gets before it
    /// escalates to a human (§4.4). This is the refinement-depth knob, NOT a
    /// review-rigor knob - it gives a subtle unit room to converge under the full
    /// strict review instead of escalating prematurely. Absent (`0`) falls back to
    /// `safety::MAX_RETRIES` (3), the exact historical bound, so an un-set workflow
    /// is byte-for-byte back-compatible.
    #[serde(default)]
    pub max_retries: u32,
    /// First-green-wins speculation width (spec 13, unit 3): how many parallel
    /// implementer candidates a unit parks in one deterministic speculation group.
    /// The first candidate to pass its gates AND the adjudicator wins and integrates;
    /// the rest are cancelled. `0`/`1` (the default) means OFF - one candidate, the
    /// historical single-implementer path byte-for-byte. A stage's own
    /// `speculation_width` overrides this default, and a check-in is built by one candidate
    /// whatever either says ([`Workflow::effective_speculation_width`]).
    #[serde(default)]
    pub speculation_width: u32,
    /// The wave-width bound (spec 102): the maximum number of implement-fan-out stages the
    /// conductor admits in flight at once across a wave (`run_wave`). A stage the width
    /// refuses is neither failed nor terminal - it waits for a slot to free in this wave or a
    /// later one. `0` (the default) means unset: the width is then `build.max_concurrent`, the
    /// build slot count, and unbounded only when that is `0` too.
    #[serde(default)]
    pub max_parallel_units: u32,
    /// The default per-spawn wall-clock bound in SECONDS (spec 10, unit 3): every agent
    /// inherits this unless its own frontmatter sets `max_wall_clock`. `0` (the default)
    /// means unbounded - liveness timeouts are opt-in, so an un-set workflow is
    /// byte-for-byte back-compatible (no spawn is ever timed out). Applied to each agent
    /// at `config_store::load` time so a parked spawn carries its resolved bound.
    #[serde(default)]
    pub max_wall_clock: u64,
    /// The obligation age bound in SECONDS (spec 138): an open obligation older than this is
    /// overdue. `0` (the default) means no bound, so nothing is marked overdue;
    /// [`crate::obligations::bound`] reads it.
    #[serde(default)]
    pub obligation_age_bound: u64,
    /// The short allowed time in SECONDS (spec 322): how long a matter may stand before it
    /// becomes the owner's. `0` (the default) leaves it at rigger's own; [`AllowedTimes`] reads
    /// it.
    #[serde(default)]
    pub allowed_time: u64,
    /// The long allowed time in SECONDS, read as `allowed_time` is.
    #[serde(default)]
    pub allowed_time_long: u64,
    /// The default partition strategy applied to every wave (§3.2, §8); a stage's
    /// own `partition` overrides it. `by-blast-radius` makes each wave's ready
    /// stages disjoint by blast-radius before they run; empty (the default) leaves
    /// the wave un-partitioned.
    #[serde(default)]
    pub partition: String,
    /// Where the run's transient scratch (unit/review worktrees, liveness markers, the shared
    /// build cache) lives. The scratch root is the first of these that applies:
    /// 1. the `RIGGER_TMPDIR` environment variable when set and not blank - machine-local
    ///    placement without touching versioned config;
    /// 2. this field when not blank (empty is the default) - versioned placement;
    /// 3. the cache home, `<XDG_CACHE_HOME, else $HOME/.cache>/rigger/<encoded repo path>`,
    ///    outside the checkout so scratch never nests inside the store tree;
    /// 4. `<repo>/.rigger/tmp`, only when there is no repository or no home to key the cache
    ///    home on.
    ///
    /// On the first two rungs a leading `~/` expands to $HOME and a path still relative after
    /// that resolves against the repository root, never the caller's directory. Never the OS
    /// temp dir: a 5G cargo target per worktree on a 69G root partition is how a run fills the
    /// OS disk (design-intent Gap 14).
    #[serde(default)]
    pub workdir: String,
    /// The declarative failure taxonomy (spec 10, unit 2): an ordered list of rules,
    /// matched first-wins, that classify a failure into `infra` | `product` | `flaky`
    /// with a per-rule rerun `limit` and `backoff`. Empty (the default) means the
    /// conductor uses [`failure::Taxonomy::default`], whose shipped rules preserve
    /// spec-07 infra-vs-product semantics.
    #[serde(default)]
    pub failure_rules: Vec<FailureRuleDef>,
    /// Whether rigger installs the PreToolUse grep-guard, which denies a `grep` that is not
    /// marked literal, and a shell command whose `cat` names no file and is given no input:
    /// `true` merges it into every spawn's settings and `rigger setup` installs
    /// it in the operator's checkout; absent or `false` (the default) leaves it out of every
    /// spawn and has `rigger setup` remove rigger's own entry.
    #[serde(default)]
    pub grep_guard: bool,
    /// The id of the agent that authors each unit's periphery tests at the build seam, spawned
    /// under the `sdet-author` role token; a load refuses an id no agent defines. Absent or empty
    /// (the default), no test author spawns, whatever agents the project defines.
    #[serde(default)]
    pub test_author: String,
    /// A retired key nothing reads, kept so a workflow still carrying it parses and
    /// `Config::check` refuses it at any value, naming the line to delete.
    #[serde(default)]
    pub max_unit_added_lines: Option<u32>,
}

impl Defaults {
    /// The declared test author's id: `test_author` when it is non-empty, else `None`.
    pub fn declared_test_author(&self) -> Option<&str> {
        Some(self.test_author.as_str()).filter(|id| !id.is_empty())
    }

    /// Every agent the defaults reference, each with the key under `defaults` that names it: the
    /// review panel's agents (`review`), then the declared test author (`test_author`).
    pub fn agent_references(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        let review = self.review.agent_ids().into_iter().map(|id| ("review", id));
        let author = self
            .declared_test_author()
            .map(|id| ("test_author", id.to_string()));
        review.chain(author)
    }
}

/// The most fallback models an agent running at a choice that states models is launched with:
/// the number the host keeps. Given five unavailable names after an unavailable first model, it
/// tried three and ended on the third (measured on 2.1.333); its documentation says the cap
/// applies after it removes duplicates.
const FALLBACK_PLACES: usize = 3;

/// Stage is one node of the workflow DAG.
///
/// It is also a durable record format: a run's record keeps its stages in this form
/// ([`RecordedStage`](crate::run::workflow::RecordedStage)). A key retired or renamed here, or in a
/// type a stage holds, must stay readable in the workflows already recorded, or they read as not
/// recorded; a key added needs a default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    #[serde(skip)]
    pub name: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub partition: String,
    #[serde(default)]
    pub gates: Vec<String>,
    /// The adversary reviews the lenses' findings and the diff and tries to prove
    /// the lenses wrong - it holds them to a higher bar, surfaces what they all
    /// missed, and refutes overreach. It runs AFTER the lenses and BEFORE the
    /// adjudicator (§3.2); it reviews the reviews, it is not a parallel lens, and
    /// it does not render the final verdict.
    #[serde(default)]
    pub adversary: String,
    #[serde(default)]
    pub adjudicator: String,
    /// An optional per-stage override of `defaults.review` (section 3.2): when it names a
    /// reviewer, this stage's units review themselves with this panel instead of the workflow
    /// default. Absent or empty in either form, `steps: []` included, means the unit uses
    /// `defaults.review`: a stage cannot turn review off.
    #[serde(default)]
    pub review: ReviewPanel,
    #[serde(default)]
    pub autonomy: String,
    #[serde(default)]
    pub produces: String,
    #[serde(default)]
    pub coverage: String,
    #[serde(default)]
    pub on_pass: String,
    /// This unit class's first-green-wins speculation width (spec 13, unit 3): when
    /// `> 1`, the conductor parks this many parallel implementer candidates in one
    /// deterministic speculation group and integrates the first gate-green
    /// adjudicator-approved one, cancelling the rest. Unset (`0`) inherits
    /// `defaults.speculation_width`; the effective width `1` is the historical
    /// single-implementer path unchanged (speculation defaults OFF), and the one a check-in
    /// always has ([`Workflow::effective_speculation_width`]).
    #[serde(default)]
    pub speculation_width: u32,
    /// This stage's own remediation depth (spec 91, criterion 1, rule 2): overrides
    /// `defaults.max_retries` for every unit this stage governs. Unset (`0`, the
    /// default) inherits `defaults.max_retries` exactly as before, so a stage that
    /// says nothing escalates on the historical run-wide bound - the same
    /// unset-means-inherit convention `speculation_width` above already uses.
    #[serde(default)]
    pub max_retries: u32,
    /// Set by the conductor (never authored, hence `serde(skip)`) on the deterministic
    /// per-criterion BASELINE units it synthesizes from the fan-out implement template.
    /// It marks a stage as the conductor's fallback decomposition for one criterion, so
    /// `harvest_proposed` can let a planner-proposed unit that cites the SAME criterion
    /// SUPERSEDE (remove) it - one unit per criterion, never baseline + refinement both
    /// doing the same work. False for every authored stage, the planner, the template,
    /// and every planner-proposed unit.
    #[serde(skip)]
    pub baseline: bool,
    /// The STABLE id of the acceptance criterion this stage serves (spec 18 §3.3): its
    /// 1-based position plus a content hash of the normalized criterion text, computed
    /// by `conductor::criterion_stable_id`. Set by the conductor (never authored, hence
    /// `serde(skip)`) on the per-criterion baseline units AND (spec 72, THE STAMP) on
    /// every planner-proposed stage `harvest_proposed`'s ADD path resolves to a
    /// criterion - without this second stamp a planner-added stage could never be found
    /// by a LATER proposal's supersede match, so only a baseline could ever be
    /// superseded and a planner unit superseding a planner unit silently duplicated
    /// instead (spec 72's Problem). The planner is shown this id next to each criterion
    /// and echoes it on every proposal, so `harvest_proposed` matches a proposal to
    /// whatever currently serves that criterion by this id rather than by
    /// re-normalized prose - a paraphrase or truncation of a long criterion the planner
    /// was told to copy verbatim no longer silently spawns a duplicate. Empty for every
    /// stage that serves no criterion (the plan/plan-critique infrastructure stages, and
    /// a genuinely-new unmatched-proposal sub-unit).
    #[serde(skip)]
    pub criterion_id: String,
    /// The identity of the PLANNING EPISODE that proposed this stage (spec 72,
    /// PLAN-EPISODE IDENTITY): one planner pass (the initial plan or a plan-critique
    /// reject's re-plan) is one episode, and `harvest_proposed` copies the winning
    /// proposal's own `UnitProposed::episode` here at insert time so a LATER episode's
    /// proposal for the same criterion can tell this stage's episode is EARLIER and
    /// supersede it - and so a SAME-episode sibling (a real split) can tell it must
    /// never supersede this stage. Never set on a conductor-synthesized baseline (`
    /// baseline` is the always-earliest sentinel instead - a baseline predates every
    /// episode by construction, so it needs no episode identity of its own); empty on a
    /// stage whose proposal carried no episode (the pre-spec-72 legacy shape, or a
    /// hand-authored proposal), which a later unit's supersede handling resolves.
    #[serde(skip)]
    pub episode: String,
    /// Set by the conductor (never authored, hence `serde(skip)`) ONLY on a genuinely-
    /// new sub-unit `harvest_proposed`'s ADD path adds whose proposal maps to no
    /// acceptance criterion (the `unmatched-proposal` signal, spec 18 §3.3c). Its
    /// `criterion_id` is empty for this reason AND for every plan/plan-critique
    /// infrastructure stage and every ordinary authored stage that serves no criterion,
    /// so this field is the ONE thing that tells those apart. It lets
    /// `assert_no_ungated_fanout_unit` (spec 103, criterion 2) hold a stage to its
    /// fan-out template's declared gates by this narrower, positive signal instead of
    /// the ambiguous empty `criterion_id`, which would also catch the producer/plan
    /// stage and any unrelated authored stage. False for every other stage: a baseline,
    /// a proposal that resolved a real criterion, a same-id refine, and every
    /// workflow-authored stage.
    #[serde(skip)]
    pub unmatched_fanout_proposal: bool,
    /// What this unit's agents were chosen to run at. Set by `harvest_proposed` (never
    /// authored, hence `serde(skip)`) from the unit's proposals, each refine's choices laid
    /// over the ones before it ([`RunAtMap::lay_over`]). Empty for every workflow-authored
    /// stage, and for a unit none of whose proposals taken stated one.
    #[serde(skip)]
    pub run_at: RunAtMap,
}

impl AgentDef {
    /// Whether this agent runs in an isolated git worktree when a repo is set:
    /// `isolation: none` opts out (run in the run's checkout even with a repo);
    /// empty or `worktree` opts in (§3.1, §6).
    pub fn isolated(&self) -> bool {
        !self.isolation.eq_ignore_ascii_case("none")
    }

    /// The model alias this agent launches on for `attempt` (the 0-based remediation attempt),
    /// resolving the cheap-first cascade (spec 10 unit 4). This is the SINGLE model-selection
    /// authority: every driver (which sets the actual spawn model) and the conductor (which
    /// stamps the requested alias onto the spawn's unit events) resolve through it, so the
    /// model launched on and the model recorded agree by construction for every attempt.
    ///
    /// With a [`model_ladder`](Self::model_ladder) declared, attempt `n` resolves rung `n`,
    /// CLAMPED at the last rung once the ladder is exhausted (a unit that keeps failing stays
    /// on the strongest rung). Absent a ladder, the single [`model`](Self::model) alias is a
    /// one-rung ladder returned on every attempt - so an agent that only sets `model` behaves
    /// exactly as it did before the cascade existed. Empty when the agent declares neither
    /// (the driver's default model is inherited).
    pub fn model_for_attempt(&self, attempt: u32) -> String {
        if self.model_ladder.is_empty() {
            return self.model.clone();
        }
        let last = self.model_ladder.len() - 1;
        self.model_ladder[(attempt as usize).min(last)].clone()
    }

    /// Runs this agent on `model` on every attempt: sets the [`model`](Self::model) and clears
    /// the [`model_ladder`](Self::model_ladder), which
    /// [`model_for_attempt`](Self::model_for_attempt) reads before it.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
    pub fn pin_model(&mut self, model: String) {
        self.model = model;
        self.model_ladder.clear();
    }

    /// This persona with `choice` laid over it, as a spawn launches it on `attempt` (the 0-based
    /// remediation attempt); every field the choice does not move stays the persona's.
    ///
    /// Chosen models replace the persona's: the first is the [`model`](Self::model), no ladder
    /// is left to take its place, and [`fallback_model`](Self::fallback_model) joins at most
    /// [`FALLBACK_PLACES`] entries. They are the later chosen models, up to the places left once
    /// one is kept for the model the persona runs this attempt on
    /// ([`model_for_attempt`](Self::model_for_attempt)); then that model; then the persona's own
    /// fallback where a place is left. So where the persona has a model, a spent list means that
    /// model failed too. A chosen model past the places is not passed. An empty entry takes no
    /// place, and no string is compared: a repeated model stays, which the host accepts.
    ///
    /// A chosen effort replaces the persona's. [`chooser`](Self::chooser) names who chose and
    /// why.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
    pub fn running_at(&self, choice: &RunAt, attempt: u32) -> AgentDef {
        let mut chosen = AgentDef {
            chooser: format!("{}: {}", choice.by, choice.why),
            ..self.clone()
        };
        if let Some((first, later)) = choice.models.split_first() {
            let stated = |model: &&String| !model.is_empty();
            let own = self.model_for_attempt(attempt);
            let places = FALLBACK_PLACES - usize::from(!own.is_empty());
            let fallbacks: Vec<&str> = later
                .iter()
                .filter(stated)
                .take(places)
                .chain([&own, &self.fallback_model].into_iter().filter(stated))
                .take(FALLBACK_PLACES)
                .map(String::as_str)
                .collect();
            chosen.fallback_model = fallbacks.join(",");
            chosen.pin_model(first.clone());
        }
        if !choice.effort.is_empty() {
            chosen.effort = choice.effort.clone();
        }
        chosen
    }

    /// Who chose the models and effort this agent runs at, as a spawn's parked request and its
    /// launch record name it: the [`chooser`](Self::chooser) when one is set, else `persona` when
    /// the agent carries a model, a ladder or an effort, else `host default`. Never empty. A
    /// fallback model alone reads `host default`: the first model is then the host's own.
    pub fn chosen_by(&self) -> String {
        if !self.chooser.is_empty() {
            return self.chooser.clone();
        }
        let host_default =
            self.model.is_empty() && self.model_ladder.is_empty() && self.effort.is_empty();
        if host_default {
            "host default".to_string()
        } else {
            "persona".to_string()
        }
    }

    /// Whether this agent's session runs without the host's advisor: it declared
    /// `advisor: false`. Absent and `true` both inherit the host's setting.
    pub fn without_advisor(&self) -> bool {
        self.advisor == Some(false)
    }

    /// The tools this agent is actually granted. When `recurse` is false (the
    /// runaway-proof default), any fan-out capability - an "Agent" or "Task" tool,
    /// case-insensitive - is stripped, so the agent cannot spawn sub-agents (§3.1,
    /// §6). When `recurse` is true the declared tools pass through unchanged.
    pub fn allowed_tools(&self) -> Vec<String> {
        if self.recurse {
            return self.tools.clone();
        }
        self.tools
            .iter()
            .filter(|t| !is_fan_out_tool(t))
            .cloned()
            .collect()
    }
}

/// Whether a tool name grants fan-out (the ability to spawn sub-agents), matched
/// case-insensitively against the canonical spawn tools.
fn is_fan_out_tool(tool: &str) -> bool {
    tool.eq_ignore_ascii_case("Agent") || tool.eq_ignore_ascii_case("Task")
}

impl Stage {
    /// Every agent a stage references (the worker, the fan-out lens set, the
    /// standalone-review adversary/adjudicator, and any per-stage `review` override
    /// panel).
    pub fn agent_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.own_agents().map(|(_, id)| id.to_string()).collect();
        ids.extend(self.review.agent_ids());
        ids
    }

    /// Each agent id the stage's own agent fields name, labelled with its field: `agent`, the
    /// `agents` list, `adversary`, `adjudicator`. An unset field defaults to `""`, never an
    /// agent id, so it names none.
    fn own_agents(&self) -> impl Iterator<Item = (&'static str, &str)> {
        fn set<'a>(field: &'static str, id: &'a str) -> Option<(&'static str, &'a str)> {
            (!id.is_empty()).then_some((field, id))
        }
        set("agent", &self.agent)
            .into_iter()
            .chain(self.agents.iter().map(|id| ("agents", id.as_str())))
            .chain(set("adversary", &self.adversary))
            .chain(set("adjudicator", &self.adjudicator))
    }

    /// Refuse an agent id holding the step token separator in one of the stage's own agent
    /// fields, with a bare message opening on the field; its `review` panel answers for itself
    /// ([`ReviewPanel::validate_steps`]).
    pub fn validate_agent_ids(&self) -> Result<(), String> {
        for (field, id) in self.own_agents() {
            check_agent_id(id).map_err(|m| format!("{field} {m}"))?;
        }
        Ok(())
    }
}

/// Append a reviewer pair to `ids`, the CANONICAL SEQUENCE ([`keyed_steps`]) of a stage's own
/// `adversary` and `adjudicator` fields: the `adversary` then the `adjudicator`, each only when
/// set.
pub fn push_reviewers(ids: &mut Vec<String>, adversary: &str, adjudicator: &str) {
    let steps = keyed_steps(&[], adversary, adjudicator);
    ids.extend(steps.iter().flat_map(|step| step.agents().iter().cloned()));
}

/// The event-store SELECTION a project's committed config pins (§48 rung 4, the project-config
/// precedence rung). The CHOICE rides the repo so every member - and every worker's bare `rigger
/// result` - resolves the same store with no flags, while CREDENTIALS stay OUT of the committed
/// file (they ride the flag, the environment, or the gitignored `.rigger/store.conn` secret file,
/// all higher-precedence rungs). `backend` is `sqlite` (the default, and an empty value, both mean
/// "no opinion" so a project that pins nothing keeps today's behavior) or `kurrentdb`; `url` is the
/// OPTIONAL non-secret address (host/port only) for the server backend.
///
/// Deliberately its own small type, not a bare string, so the non-secret address rides alongside
/// the choice in the one committed place; the connection string is never required here, so no
/// secret can leak into a committed file.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoreConfig {
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub url: String,
}

/// BuildConfig is the committed `build:` config: the build environment rigger exports to every
/// gate and every spawn ([`env`](Self::env), held and resolved by the one check
/// `gate::BuildEnv::declared` in the gate adapter), the jobs count its `{jobs}` placeholder
/// names, and the machine-wide build budget. Plain config-shape data only - the check and the
/// resolution live in `gate.rs`, not here, so this stays a pure value type like its siblings.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BuildConfig {
    /// RETIRED: a compilation-cache wrapper's binary name. rigger exports only what
    /// [`env`](Self::env) declares, so no run reads it; kept as a field so a workflow still
    /// carrying the key parses, and validation refuses a non-empty value, naming the line to
    /// delete.
    #[serde(default)]
    pub wrapper: String,
    /// RETIRED: a compilation-cache directory. rigger exports only what [`env`](Self::env)
    /// declares, so no run reads it; kept as a field so a workflow still carrying the key
    /// parses, and validation refuses a non-empty value, naming the line to delete.
    #[serde(default)]
    pub cache_dir: String,
    /// The variables rigger exports to every gate and every spawn, by name, and nothing else of
    /// its build environment. Empty (the default) exports none. A name is a letter or
    /// underscore followed by letters, digits and underscores, and never one rigger sets itself
    /// on a gate or a spawn, in any letter case. A value is a template: literal text, `{build_cache}` (the site's
    /// build cache), `{jobs}` ([`jobs`](Self::jobs) in decimal when above 0), and `{{` and `}}`
    /// for a literal brace. At a site a variable is exported only when every placeholder in it
    /// resolves non-empty there.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The jobs count a declared variable's `{jobs}` placeholder resolves to. `0` (the
    /// default) means unset, matching this config's existing zero-as-unset convention (see
    /// [`Defaults::max_retries`]/[`Defaults::speculation_width`]): a
    /// variable using `{jobs}` is then exported nowhere, so a build's own default parallelism
    /// stays untouched. `build.max_concurrent` times `jobs` can be sized to the machine.
    #[serde(default)]
    pub jobs: u32,
    /// The machine-wide build concurrency budget (spec 65): how many actual compiler
    /// invocations may run at once, across every rigger process on the machine, before
    /// the next one blocks for a free slot ([`crate::gate::BuildBudget`] is the
    /// resolver that reads this). Omitted resolves to [`DEFAULT_MAX_CONCURRENT_BUILDS`] (a
    /// deliberately non-zero default distinct from this field's plain `u32::default()`); an
    /// EXPLICIT `0` means unlimited -
    /// every build is admitted immediately and no slot directory is ever touched.
    #[serde(default = "default_max_concurrent")]
    pub max_concurrent: u32,
}

/// The `Workflow.build` field's serde default (spec 65): called only when the WHOLE
/// `build:` key is absent from a committed workflow.yml. Deliberately distinct from the
/// derived [`BuildConfig::default`] (which a Rust-constructed `Config::default()` still
/// gets, `max_concurrent: 0`/unlimited, in tests that build a config in memory) - a
/// missing `build:` section in a REAL workflow.yml must resolve `max_concurrent` to
/// [`DEFAULT_MAX_CONCURRENT_BUILDS`] exactly like a `build:` section present but missing the key
/// specifically ([`default_max_concurrent`]), so both absent-shapes agree.
fn default_build_config() -> BuildConfig {
    BuildConfig {
        max_concurrent: default_max_concurrent(),
        ..Default::default()
    }
}

/// The default `build.max_concurrent` (spec 65) when the key is absent from a committed
/// workflow.yml: [`DEFAULT_MAX_CONCURRENT_BUILDS`] concurrent builds machine-wide. A named `fn`
/// (not a bare literal) so serde can call it only when the key is truly ABSENT - an explicit
/// `max_concurrent: 0` still parses as 0 (unlimited), never silently promoted back to this
/// default.
fn default_max_concurrent() -> u32 {
    DEFAULT_MAX_CONCURRENT_BUILDS
}

/// The build slots a workflow that declares no `build.max_concurrent` gets: spec 65's stated
/// default. Its goal is to keep the loop's compiler fleets below the ten or more concurrent
/// builds that exhausted a consuming project's machine memory (spec 65's incident); no
/// measurement of a machine's memory or cores sets the number itself.
pub const DEFAULT_MAX_CONCURRENT_BUILDS: u32 = 4;

/// Workflow is the declarative loop: a DAG of stages, a gate library, and defaults.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    /// RETIRED: the top-level workflow `name` key. Nothing ever read it. Kept as a `String`
    /// field purely so a workflow.yml still carrying the line parses far enough for `validate`
    /// to name the line to delete, rather than failing with a bare unknown-key error.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub defaults: Defaults,
    /// The event-store selection this project's committed config pins (§48 rung 4). Absent (the
    /// common case) is "no opinion" - the resolver falls through to its default. Credentials never
    /// ride this committed file; only the CHOICE and an optional non-secret host/port URL do.
    #[serde(default)]
    pub store: StoreConfig,
    /// The always-on dashboard opt-out (spec 50, criterion 4). `rigger run` starts a run
    /// dashboard on every run unless this opts out: the documented `dash: off` (or the
    /// `false`/`no` synonyms, matched case- and whitespace-insensitively) suppresses the start
    /// entirely, so a headless or CI run proceeds with NO dash and NO
    /// port bind. Empty (the default) / `on` / any other value keeps the always-on promise, so
    /// a workflow that says nothing about the dash still gets one. Resolved through the single
    /// authority [`dash_enabled`](Self::dash_enabled). Modeled as a `String` (like `grounder`,
    /// `autonomy`, `partition`) rather than a `bool` so the documented `dash: off` parses (this
    /// deserializer treats `off` as a plain scalar, not a boolean).
    #[serde(default)]
    pub dash: String,
    /// The build config ([`BuildConfig`]): the declared build environment every gate and spawn
    /// carries, the jobs count and the build budget. Absent (the common case) declares no
    /// variable, so a gate or spawn inherits rigger's environment unchanged, but
    /// `max_concurrent` still resolves to [`DEFAULT_MAX_CONCURRENT_BUILDS`]
    /// (`default_build_config`, not the plain derived `BuildConfig::default()`, which a
    /// whole-section-absent `build:` would otherwise silently fall back to).
    #[serde(default = "default_build_config")]
    pub build: BuildConfig,
    #[serde(default)]
    pub gates: BTreeMap<String, Gate>,
    #[serde(default)]
    pub stages: BTreeMap<String, Stage>,
    /// Registered regenerable artifacts (spec 88, criterion 1): an integration merge
    /// conflict confined entirely to paths one of these rules matches is resolved by the
    /// conductor itself (regenerate + commit, no spawn); absent (the common case, and
    /// every workflow.yml committed before this key existed) means no path is registered,
    /// so every conflict re-parks the implementer exactly as it would otherwise.
    #[serde(default)]
    pub regenerate: Vec<RegenerateRule>,
    /// Globs ([`crate::glob::glob_matches`]) of the files nearly every piece adds a line to (spec
    /// 314): a notice that two live runs meet ([`crate::run::live::meetings`]) names none a glob
    /// matches. Empty (the default) leaves none out.
    #[serde(default)]
    pub list_files: Vec<String>,
    /// The extractors the project declares by name (spec 125, THE EXTRACTORS KEY), checked by
    /// [`check_extractors`]; absent (every workflow.yml committed before this key existed) is the
    /// empty map, under which the bundled grammars extract every file alone.
    #[serde(default)]
    pub extractors: BTreeMap<String, ExtractorDecl>,
}

/// A stage's `own` text of a setting when it is set, else the workflow's `default`.
fn first_set<'a>(own: &'a str, default: &'a str) -> &'a str {
    if own.is_empty() {
        default
    } else {
        own
    }
}

impl Workflow {
    /// Every agent id the workflow references: its defaults' ([`Defaults::agent_references`]),
    /// then each stage's ([`Stage::agent_ids`]). An id referenced twice comes twice.
    pub fn agent_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.defaults
            .agent_references()
            .map(|(_, id)| id)
            .chain(self.stages.values().flat_map(Stage::agent_ids))
    }

    /// The review panel a unit reviews ITSELF with (section 3.2): a stage's own `review` override
    /// when it names a reviewer, otherwise this workflow's `defaults.review`, so an empty panel in
    /// either form inherits the default. Declared once and inherited by every
    /// implementer unit, including planner-proposed units.
    ///
    /// Extracted here (spec 92 criterion 2) from `conductor::RunCtx::effective_review_panel`, which
    /// now delegates to this - the ONE fallback-rule authority, so the live run's per-unit review
    /// routing and the workflow-DEFINITION graph indexer (which needs the identical rule to derive
    /// a stage's `REVIEWS` edges from `.rigger/workflow.yml` without a live run) read the same
    /// answer rather than two copies that could drift.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
    pub fn effective_review_panel<'a>(&'a self, st: &'a Stage) -> &'a ReviewPanel {
        if st.review.is_empty() {
            &self.defaults.review
        } else {
            &st.review
        }
    }

    /// The autonomy stage `st` runs at: its own when set, else `defaults.autonomy`.
    pub fn effective_autonomy<'a>(&'a self, st: &'a Stage) -> &'a str {
        first_set(&st.autonomy, &self.defaults.autonomy)
    }

    /// The partition strategy stage `st`'s units are scheduled by: its own when set, else
    /// `defaults.partition`.
    pub fn effective_partition<'a>(&'a self, st: &'a Stage) -> &'a str {
        first_set(&st.partition, &self.defaults.partition)
    }

    /// The first-green-wins speculation width of stage `st`'s units (spec 13, unit 3): its own
    /// `speculation_width` when set (`> 0`), else `defaults.speculation_width`, with a floor of 1,
    /// at which one candidate is built and nothing is raced. A check-in ([`is_check_in`]) is built
    /// by one candidate whatever either key says (spec 310): one writer settles the run's notes and
    /// closes its account.
    pub fn effective_speculation_width(&self, st: &Stage) -> u32 {
        if is_check_in(st, &self.stages) {
            return 1;
        }
        match st.speculation_width {
            0 => self.defaults.speculation_width.max(1),
            own => own,
        }
    }

    /// The agents a unit runs, `st` being its stage or the template stage it is built from,
    /// each once at its first position: the stage's own, then its review panel's
    /// ([`Self::effective_review_panel`], its light tier included), then the declared test
    /// author.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
    pub fn unit_agent_ids(&self, st: &Stage) -> Vec<String> {
        let author = self.defaults.declared_test_author();
        first_seen(
            st.own_agents()
                .map(|(_, id)| id.to_string())
                .chain(self.effective_review_panel(st).agent_ids())
                .chain(author.map(str::to_string)),
        )
    }

    /// Whether the always-on dash auto-ensure is enabled for this workflow (spec 50, criterion
    /// 4) - the SINGLE resolution authority `rigger run`'s dash opt-out reads. ON unless the
    /// workflow explicitly opts out: `off` (the documented form) or its `false`/`no` synonyms,
    /// matched case- and whitespace-insensitively, resolve to OFF; an unset/empty `dash` and every
    /// other value resolve to ON, so a workflow that says nothing about the dash keeps the
    /// always-on promise. Living here (not inlined at the call site) keeps the on-by-default rule
    /// in one place and cannot drift between callers.
    pub fn dash_enabled(&self) -> bool {
        !matches!(
            self.dash.trim().to_ascii_lowercase().as_str(),
            "off" | "false" | "no"
        )
    }

    /// Build the runtime failure taxonomy this workflow classifies failures through
    /// (spec 10, unit 2). When `defaults.failure_rules` is authored, it is the ordered,
    /// first-match-wins rule set (each rule's `output_regex` compiled and `class`
    /// validated here - the SINGLE conversion the conductor and [`Config::check`] both
    /// call, so a bad rule fails at load). When it is empty (the common case), the
    /// shipped [`failure::Taxonomy::default`] is used, preserving spec-07 semantics.
    pub fn failure_taxonomy(&self) -> Result<failure::Taxonomy, Error> {
        if self.defaults.failure_rules.is_empty() {
            return Ok(failure::Taxonomy::default());
        }
        let rules = self
            .defaults
            .failure_rules
            .iter()
            .map(FailureRuleDef::to_rule)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(failure::Taxonomy::new(rules))
    }
}

/// Fold `defaults.max_wall_clock` onto every agent that did not set its own (spec 10,
/// unit 3), so an agent's resolved `max_wall_clock` is authoritative wherever a spawn is
/// built - the replay driver reads it straight off the [`AgentDef`] with no access to the
/// workflow. Per-role by construction: an agent's own value wins; only an unset agent
/// inherits the default. A zero default leaves an unset agent unbounded (`None`).
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
pub fn resolve_wall_clocks(agents: &mut BTreeMap<String, AgentDef>, defaults: &Defaults) {
    if defaults.max_wall_clock == 0 {
        return;
    }
    for agent in agents.values_mut() {
        if agent.max_wall_clock.is_none() {
            agent.max_wall_clock = Some(defaults.max_wall_clock);
        }
    }
}

/// Index a set of `(name, AgentDef)` pairs by id, enforcing the fleet invariants the
/// loader relies on: every agent has a non-empty id, and no two agents share one. This
/// is the SINGLE definition of a valid agent identity, so a caller assembling a
/// prospective fleet (e.g. `rigger setup --agents`) validates by the same rule `config_store::load`
/// does rather than re-implementing (and drifting from) it. `name` is a filename, used
/// only for error context.
pub fn index_agents(
    agents: impl IntoIterator<Item = (String, AgentDef)>,
) -> Result<BTreeMap<String, AgentDef>, Error> {
    let mut map = BTreeMap::new();
    for (name, a) in agents {
        if a.id.is_empty() {
            return Err(err(format!("{name}: agent is missing an id")));
        }
        if map.contains_key(&a.id) {
            return Err(err(format!("duplicate agent id {:?}", a.id)));
        }
        map.insert(a.id.clone(), a);
    }
    Ok(map)
}

/// ParseAgent parses a markdown-with-YAML-frontmatter agent definition: the
/// frontmatter is the agent's fields, the body is its prompt.
pub fn parse_agent(b: &[u8]) -> Result<AgentDef, Error> {
    let s = std::str::from_utf8(b).map_err(|e| err(e.to_string()))?;
    let (front, body) = split_frontmatter(s)?;
    let mut a: AgentDef =
        parse_yaml_naming_unknown_keys(front).map_err(|msg| err(format!("frontmatter: {msg}")))?;
    a.prompt = body.trim().to_string();
    Ok(a)
}

/// Split a markdown-with-YAML-frontmatter document into `(frontmatter, body)`: the text
/// between the opening `---` line and the closing `---` line, and everything after the
/// closing delimiter. The single frontmatter-delimiter parser, so callers that only need
/// the frontmatter (e.g. `rigger setup --agents` normalizing the identity key) parse it
/// through this seam instead of a second copy of the delimiter logic. Errors when the
/// opening or closing `---` is missing.
pub fn split_frontmatter(s: &str) -> Result<(&str, &str), Error> {
    let rest = s
        .strip_prefix("---")
        .ok_or_else(|| err("missing YAML frontmatter (--- delimiters)"))?;
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let idx = rest
        .find("\n---")
        .ok_or_else(|| err("unterminated frontmatter (no closing ---)"))?;
    let front = &rest[..idx];
    let after = &rest[idx + "\n---".len()..];
    let body = after.strip_prefix('\n').unwrap_or(after);
    Ok((front, body))
}

/// Whole words (lowercased) that present their clause as the agent's OUTPUT/RESULT - the
/// place the integration gate reads. Within a `{"verdict"` literal's own introducing clause
/// (see [`introducing_clause`]) any of these means the literal is presented as output, so it
/// is on the result channel even if an emit instruction shares that same clause. Over-
/// inclusion here is SAFE: it can only make a prompt PASS the lint (a false negative, which
/// is acceptable), never fail a compliant one. This whitelist is only ONE of three PASS signals
/// (alongside "no emit in the clause" and "the literal is presented AS the verdict" - see
/// [`is_result_channel_occurrence`]); a compliant clause need not hit it, because a literal is
/// flagged only when it genuinely follows an emit-payload construct.
const OUTPUT_CUES: &[&str] = &[
    "end",
    "ends",
    "output",
    "outputs",
    "result",
    "results",
    "final",
    "last",
    "line",
    "lines",
    "print",
    "prints",
    "return",
    "returns",
    "respond",
    "response",
    "reply",
    "stdout",
    "conclude",
    "concludes",
    "conclusion",
    "write",
    "writes",
    "written",
    "finish",
    "finishes",
    "answer",
    "answers",
    "state",
    "states",
    "give",
    "gives",
    "provide",
    "provides",
    "close",
    "closing",
];

/// Whole words (lowercased) that mark their clause as a `rigger_emit` instruction (the
/// literal `rigger_emit` itself is matched separately as a substring). An emit token in a
/// `{"verdict"` literal's clause is NECESSARY but not sufficient for the stall: the literal is
/// flagged only when it GENUINELY follows an emit-payload construct (see
/// [`literal_is_emit_payload`]), never merely because an unrelated emit word shares the clause.
const EMIT_CUES: &[&str] = &["emit", "emits", "emitted", "emitting"];

/// Whole words (lowercased) that join a trailing verdict literal to an earlier payload-bound
/// verdict literal as a list ALTERNATION (`... data {"verdict":"approve"} to approve OR
/// {"verdict":"reject"} to reject`). When the trailing literal abuts one of these and an earlier
/// `{"verdict"` sibling is the emit payload, the trailing literal is a payload alternative too (see
/// [`trailing_literal_is_payload_alternation`]). Kept narrow to genuine connectives so an ordinary
/// word before the literal never triggers the alternation path.
const ALT_CONNECTIVES: &[&str] = &["or", "and", "nor"];

/// Whole words (lowercased) that name the DATA/PAYLOAD slot of a `rigger_emit` call - the
/// argument the emit verb serializes. A `{"verdict"` literal is GENUINELY the emit payload only
/// when one of these words IMMEDIATELY introduces its own brace after an emit token
/// (`rigger_emit ... data {..}` - see [`brace_is_payload_bound`]),
/// the stall this lint targets. This list is the crux of false-positive freedom, so it is kept to
/// GENUINE emit-API tokens (the words a persona uses for the serialized argument) and deliberately
/// EXCLUDES ambiguous common nouns - `value`/`values`/`object`/`content`/`contents`/`field`/
/// `fields` - that read naturally as the verdict OUTPUT itself ("your verdict value is {..}", "the
/// verdict object", "report the value {..}"). Including those over-bound compliant personas
/// (adj-u18-1rr REJECT); narrowing them out biases the ambiguous case to PASS (Design L32). Also
/// excludes `json`/`type`/`with`, which appear in compliant "the JSON {..}" / "type Verdict"
/// phrasings.
const PAYLOAD_SLOT_WORDS: &[&str] = &[
    "data",
    "payload",
    "body",
    "argument",
    "arguments",
    "arg",
    "args",
    "param",
    "params",
    "parameter",
    "parameters",
];

/// Whole words (lowercased) that, when they immediately precede a `verdict` word, mark it as the
/// SUBJECT being presented ("your verdict", "the verdict", "a final verdict") - so the literal
/// after it is the verdict OUTPUT, not the emit payload. Excludes the emit type name `type
/// Verdict` (preceded by `type`, not a determiner) and the JSON key `{"verdict"` (preceded by a
/// quote). Generous by design: a wider set only makes more prompts PASS (an acceptable false
/// negative), never fails a compliant one (spec 18 unit 1: never a false positive).
const VERDICT_DETERMINERS: &[&str] = &[
    "your",
    "the",
    "a",
    "an",
    "its",
    "my",
    "our",
    "their",
    "final",
    "single",
    "one",
    "own",
    "overall",
    "closing",
    "last",
    "this",
    "that",
    "following",
    "resulting",
    "chosen",
    "actual",
];

/// Whether `prompt` puts a `{"verdict"...}` literal on the RESULT channel (what the
/// integration gate reads), rather than exclusively as the payload of a `rigger_emit`
/// instruction.
///
/// Returns `true` (compliant) when at least one `{"verdict"` literal is presented as output -
/// carrying an [`OUTPUT_CUES`] word in its clause, presented AS the verdict in its clause, or
/// with no emit instruction in its clause at all (a standalone example, or one whose only nearby
/// emit mention lives in a neighbouring sentence). Returns `false` (the stall this lint targets)
/// only when the prompt contains `{"verdict"` literals and EVERY one of them genuinely follows an
/// emit-payload construct in its own clause (see [`is_result_channel_occurrence`]). A prompt with
/// NO `{"verdict"` literal returns `true`: there is no literal to judge, and the lint deliberately
/// trades that false negative away to keep its promise that a prompt which DOES put the verdict on
/// the result is never flagged.
pub fn puts_verdict_on_result_channel(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    let positions = verdict_literal_positions(&lower);
    if positions.is_empty() {
        return true;
    }
    positions
        .iter()
        .any(|&pos| is_result_channel_occurrence(&lower, pos))
}

/// Byte offsets in `lower` (an already-lowercased prompt) of every `{"verdict"` JSON
/// literal - a `"verdict"` key whose nearest preceding non-whitespace character is `{`.
/// This matches `{"verdict"`, `{ "verdict"`, and a `{` then a newline then `"verdict"`.
fn verdict_literal_positions(lower: &str) -> Vec<usize> {
    lower
        .match_indices("\"verdict\"")
        .filter(|(idx, _)| lower[..*idx].trim_end().ends_with('{'))
        .map(|(idx, _)| idx)
        .collect()
}

/// Whether the `{"verdict"` literal at byte offset `pos` in `lower` reads as a
/// result-channel verdict.
///
/// The judgement is scoped to the literal's OWN introducing clause (the sentence that presents
/// it - see [`introducing_clause`]). This is the crux of false-positive freedom (spec 18 unit
/// 1's one hard promise): rigger's own communication discipline tells every gating persona to
/// record decisions via `rigger_emit`, so an emit instruction is near-universal. The literal is
/// bound to emit - flagged as the stall - ONLY when it GENUINELY follows an emit-payload
/// construct; every other shape biases to PASS. A literal is on the result channel when:
/// - an OUTPUT cue appears in the clause -> presented as output, even if an emit instruction
///   shares the clause; or
/// - the clause has NO emit instruction at all (a standalone example, or the only nearby emit
///   mention lives in a neighbouring sentence); or
/// - the clause presents the literal AS the verdict (a determiner-preceded `verdict` word whose
///   span to the literal carries no emit-payload marker - `your verdict must be {..}`), even
///   though an unrelated emit instruction ("emit a DecisionMade") shares the sentence.
///
/// It is the stall ONLY when the clause has an emit instruction, no output cue, does not present
/// the literal as the verdict, AND the literal directly follows an emit-payload construct
/// (`rigger_emit ... data {..}` or a bare `emit {..}` - see [`literal_is_emit_payload`]). This
/// is what the earlier "any emit word in the clause" heuristic got wrong: it flagged a compliant
/// "you must emit a DecisionMade ... and your verdict must be {..}" because an unrelated emit
/// word shared the sentence, even though that emit governs a DIFFERENT target and the verdict is
/// independently presented as output.
fn is_result_channel_occurrence(lower: &str, pos: usize) -> bool {
    let clause = introducing_clause(lower, pos);
    // (a) An output cue anywhere in the clause presents the literal as output.
    if OUTPUT_CUES.iter().any(|w| contains_word(clause, w)) {
        return true;
    }
    // (c) No emit instruction in the clause at all: standalone example, or the only nearby emit
    // mention is in a neighbouring sentence - the literal is on the result channel.
    if !clause_mentions_emit(clause) {
        return true;
    }
    // (b) The literal is presented AS the verdict ("your verdict is {..}"), not as the emit
    // payload, even though an (unrelated) emit instruction shares the clause.
    if verdict_presented_as_output(clause) {
        return true;
    }
    // The clause has an emit instruction, no output cue, and does not present the literal as the
    // verdict. Flag it ONLY when the literal GENUINELY follows an emit-payload construct; every
    // other ambiguous shape biases to PASS (Design L32 / done-when L111: never a false positive).
    !literal_is_emit_payload(clause)
}

/// Whether `clause` mentions any `rigger_emit` instruction - the literal `rigger_emit` substring
/// or an [`EMIT_CUES`] whole word (`emit`/`emits`/`emitted`/`emitting`).
fn clause_mentions_emit(clause: &str) -> bool {
    clause.contains("rigger_emit") || EMIT_CUES.iter().any(|w| contains_word(clause, w))
}

/// Whether `clause` presents its trailing `{"verdict"` literal AS the verdict output: it
/// contains a `verdict` whole word introduced by a determiner ([`VERDICT_DETERMINERS`]) - `your
/// verdict`, `the verdict`, `a final verdict` - whose SPAN to the trailing literal is free of an
/// emit-payload binding, so the literal is NOT the serialized emit data.
///
/// The determiner-verdict presents the trailing literal ONLY when the run of text from that
/// `verdict` word to the literal carries NO [`PAYLOAD_SLOT_WORDS`]/emit token immediately
/// introducing a brace (see [`span_has_emit_payload_binding`]). Scoping the emit-payload test to
/// this SPAN - not the whole clause - is the crux of adj-u18-1r3 FP#1: an UNRELATED emit-payload
/// EXAMPLE brace EARLIER in the clause (`... rigger_emit with data {id}, and your verdict is {..}`,
/// the exact wording rigger's own communication discipline mandates of every gating persona) sits
/// BEFORE the `verdict` word, so it no longer defeats the presentation. A payload word abutting the
/// trailing literal itself (`your verdict as data {..}`) IS in the span and still defeats it - the
/// genuine EMIT_ONLY stall. A payload common-noun used descriptively in the span but not abutting a
/// brace (`the verdict payload is {..}`, `your verdict value is {..}`) is not a binding, so it does
/// NOT defeat the presentation (adj-u18-1rr). The determiner requirement excludes the emit type name
/// `type Verdict` and the JSON key `{"verdict"`. Reached only when the clause already mentions emit
/// (signal c passed), so a span binding genuinely marks the literal as that emit's data.
fn verdict_presented_as_output(clause: &str) -> bool {
    for idx in whole_word_positions(clause, "verdict") {
        // Skip a JSON-key `verdict` (`{"verdict"` / `"verdict"`): its immediate predecessor is a
        // double quote, never a determiner.
        if clause[..idx].ends_with('"') {
            continue;
        }
        let Some(det) = preceding_word(clause, idx) else {
            continue;
        };
        if !VERDICT_DETERMINERS.contains(&det) {
            continue;
        }
        // The determiner-verdict presents the trailing literal only when the span from this
        // `verdict` word onward carries no emit-payload binding. An example brace EARLIER in the
        // clause is outside this span and cannot defeat the presentation.
        let span_start = idx + "verdict".len();
        if !span_has_emit_payload_binding(&clause[span_start..]) {
            return true;
        }
    }
    false
}

/// Whether the trailing `{"verdict"` literal of `clause` is GENUINELY the emit payload - the narrow
/// shape that is a real stall. Reached (signal d) only when the clause already has an emit
/// instruction, no output cue, and does not present the literal as the verdict, so every OTHER
/// ambiguous shape has already biased to PASS.
///
/// The literal is the emit payload when EITHER:
/// - its OWN brace directly follows a [`PAYLOAD_SLOT_WORDS`]/emit token (`... data {..}`,
///   `rigger_emit {..}`), the direct `emit ... data {verdict}` stall; OR
/// - it is a disjunctive/conjunctive ALTERNATION continuation of an earlier payload-bound verdict
///   literal (`... data {"verdict":"approve"} to approve or {"verdict":"reject"} to reject`), where
///   the trailing literal abuts a connective (`or`/`and`/`nor`) rather than the payload word
///   directly, yet is still the emit's serialized argument (see
///   [`trailing_literal_is_payload_alternation`]).
///
/// Scoping the direct test to the trailing literal's OWN brace (not any brace in the clause) is what
/// keeps an UNRELATED `data {id}` example brace from marking a non-payload literal as emit data
/// (adj-u18-1r3 FP#1). A clause with no emit instruction is never the emit payload.
pub fn literal_is_emit_payload(clause: &str) -> bool {
    if last_emit_end(clause).is_none() {
        return false;
    }
    trailing_brace_is_payload_bound(clause) || trailing_literal_is_payload_alternation(clause)
}

/// Whether the `{` at byte offset `idx` in `s` is IMMEDIATELY introduced by an emit-payload marker -
/// a [`PAYLOAD_SLOT_WORDS`] word, `rigger_emit`, or an [`EMIT_CUES`] word (`data {..}`,
/// `rigger_emit {..}`, `emit {..}`). The single "this brace is the serialized emit argument" test.
fn brace_is_payload_bound(s: &str, idx: usize) -> bool {
    matches!(preceding_word(s, idx), Some(w)
        if PAYLOAD_SLOT_WORDS.contains(&w) || w == "rigger_emit" || EMIT_CUES.contains(&w))
}

/// Whether `span` contains ANY brace immediately introduced by an emit-payload marker (see
/// [`brace_is_payload_bound`]). Unlike [`literal_is_emit_payload`] it does NOT require an emit token
/// to also appear in `span`: it reads only the payload marker abutting a brace, because the emit
/// instruction may sit BEFORE `span` (`rigger_emit your verdict as data {..}` - the emit precedes the
/// determiner-verdict word, the `data {..}` binding follows it). This is the span-scoped test
/// [`verdict_presented_as_output`] applies from the `verdict` word to the trailing literal.
fn span_has_emit_payload_binding(span: &str) -> bool {
    span.match_indices('{')
        .any(|(idx, _)| brace_is_payload_bound(span, idx))
}

/// Whether the trailing `{` of `clause` (the trailing verdict literal's own brace) directly follows
/// an emit-payload marker (see [`brace_is_payload_bound`]).
fn trailing_brace_is_payload_bound(clause: &str) -> bool {
    clause
        .rfind('{')
        .is_some_and(|idx| brace_is_payload_bound(clause, idx))
}

/// Whether the trailing verdict literal of `clause` is a list ALTERNATION continuation of an EARLIER
/// verdict literal that is itself the emit payload - the `... data {"verdict":"approve"} to approve
/// or {"verdict":"reject"} to reject` shape. The trailing literal abuts a connective
/// ([`ALT_CONNECTIVES`]) rather than the payload word directly, but an earlier `{"verdict"` brace in
/// the clause IS payload-bound, so both literals are the serialized emit alternatives and the whole
/// persona is the emit-only stall. Requiring the earlier sibling to be a `{"verdict"` literal (not
/// any payload-bound brace) keeps an unrelated `data {id}` example from making a connective-joined
/// trailing literal look like an alternation (biases the ambiguous case to PASS).
fn trailing_literal_is_payload_alternation(clause: &str) -> bool {
    let Some(last) = clause.rfind('{') else {
        return false;
    };
    let abuts_connective =
        matches!(preceding_word(clause, last), Some(w) if ALT_CONNECTIVES.contains(&w));
    if !abuts_connective {
        return false;
    }
    clause
        .match_indices('{')
        .filter(|(idx, _)| *idx < last)
        .filter(|(idx, _)| clause[idx + 1..].trim_start().starts_with("\"verdict\""))
        .any(|(idx, _)| brace_is_payload_bound(clause, idx))
}

/// Byte offset just past the LAST emit token in `clause` (`rigger_emit` substring or an
/// [`EMIT_CUES`] whole word), or `None` if the clause mentions no emit instruction. The last
/// (nearest) emit token gives the narrowest emit->literal window, biasing the payload test toward
/// PASS.
fn last_emit_end(clause: &str) -> Option<usize> {
    let mut end = clause.rfind("rigger_emit").map(|i| i + "rigger_emit".len());
    for cue in EMIT_CUES {
        for start in whole_word_positions(clause, cue) {
            let e = start + cue.len();
            end = Some(end.map_or(e, |cur: usize| cur.max(e)));
        }
    }
    end
}

/// The introducing clause of the `{"verdict"` literal at byte offset `pos`: the run of text
/// from the nearest preceding clause boundary (`.`, `!`, `?`, `;`, or a line break) up to the
/// literal. This is the single instruction that presents the literal, scoped to one sentence
/// so an emit mention in a neighbouring sentence cannot bind it. `rfind` returns a char
/// boundary, so slicing a multi-byte prompt never panics.
fn introducing_clause(lower: &str, pos: usize) -> &str {
    let start = lower[..pos]
        .rfind(['.', '!', '?', ';', '\n', '\r'])
        .map(|i| i + 1)
        .unwrap_or(0);
    &lower[start..pos]
}

/// Start byte offsets of every WHOLE-word occurrence of `word` (lowercase ASCII) in `hay`
/// (already lowercased) - bounded on both sides by a non-word byte (anything that is not
/// `[A-Za-z0-9_]`). This is the single whole-word scanner the lint uses; [`contains_word`] is the
/// any-match view over it. Whole-word matching is what gives the lint teeth without false alarms:
/// it catches "end" in "end your output" but not in "append"/"recommend", and "emit" as its own
/// word but not buried inside "rigger_emit" (matched separately as a substring).
fn whole_word_positions(hay: &str, word: &str) -> Vec<usize> {
    let bytes = hay.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = hay[from..].find(word) {
        let start = from + rel;
        let end = start + word.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
        if before_ok && after_ok {
            out.push(start);
        }
        from = start + 1;
    }
    out
}

/// Whether `word` occurs in `hay` as a WHOLE word (see [`whole_word_positions`]).
fn contains_word(hay: &str, word: &str) -> bool {
    !whole_word_positions(hay, word).is_empty()
}

/// The whole word (lowercase ASCII) immediately preceding byte offset `idx` in `s`, skipping any
/// run of non-word bytes (spaces, punctuation, quotes) between them; `None` if there is no
/// preceding word. Used to read the determiner in front of a `verdict` subject. Boundaries land
/// on non-word bytes (multi-byte UTF-8 bytes are all `>= 0x80`, hence non-word), so slicing never
/// splits a char and never panics.
fn preceding_word(s: &str, idx: usize) -> Option<&str> {
    let bytes = s.as_bytes();
    let mut end = idx;
    while end > 0 && !is_word_byte(bytes[end - 1]) {
        end -= 1;
    }
    if end == 0 {
        return None;
    }
    let mut start = end;
    while start > 0 && is_word_byte(bytes[start - 1]) {
        start -= 1;
    }
    Some(&s[start..end])
}

/// Whether `b` is a word byte (`[A-Za-z0-9_]`) for [`contains_word`]'s boundary test.
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The stage a cycle of `needs` runs through, when one does: [`crate::cycle::first_cycle`] over
/// the stages in name order, each stepping to the stages it needs; a need no stage is named by
/// ends its step. None when the stage graph is acyclic.
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the store-gated half under core-only
pub fn find_cycle(stages: &BTreeMap<String, Stage>) -> Option<String> {
    crate::cycle::first_cycle(stages.keys().map(String::as_str), |name| {
        stages
            .get(name)
            .into_iter()
            .flat_map(|stage| stage.needs.iter().map(String::as_str))
    })
    .map(str::to_string)
}

/// The two review-depth tiers a unit routes to: `TIER_LIGHT` runs the reduced roster,
/// `TIER_FULL` the whole panel (spec 03 / spec 13 unit 4).
pub const TIER_LIGHT: &str = "light";
pub const TIER_FULL: &str = "full";

/// Whether a stage runs the fan-out (parallel-lens) path rather than the
/// single-worker path (§3.2). A stage takes the standalone fan-out path ONLY when it
/// is a standalone review stage: it carries an `agents` lens list (or `strategy:
/// fan-out`) and has NO `agent`. A stage that names an `agent` runs the per-unit
/// lifecycle in `run_single_stage` - implement -> the unit's gates -> the three-tier
/// review OF THIS UNIT -> integrate - even when it sets `strategy: fan-out` (which on
/// an implementer stage means "one implementer per ready unit", driven by the
/// partitioner and the planner-proposed units, not "run my lone agent as a lens").
/// So review and integration live INSIDE the unit's lifecycle, never as a separate
/// downstream stage.
pub fn is_fan_out(st: &Stage) -> bool {
    st.agent.is_empty() && (!st.agents.is_empty() || st.strategy.eq_ignore_ascii_case("fan-out"))
}

/// Whether a stage is shaped like the implement fan-out TEMPLATE: it names an `agent`,
/// sets `strategy: fan-out` ("one implementer per ready unit"), and does NOT `produces`
/// a DAG (it is a worker, not the planner). It stands apart from [`first_stage_named`] so
/// `rigger validate`'s `wave::ungated_fan_out_templates` advisory checks the EXACT same
/// shape the runtime decomposition matches - one predicate, never a second guess at it.
pub fn is_fan_out_template(st: &Stage) -> bool {
    !st.agent.is_empty() && st.strategy.eq_ignore_ascii_case("fan-out") && st.produces.is_empty()
}

/// Whether `st` is a check-in stage: it `needs` a fan-out implement template
/// ([`is_fan_out_template`]) among `stages`, the workflow as authored, so it runs once after
/// every unit that template expanded into has integrated.
pub fn is_check_in(st: &Stage, stages: &BTreeMap<String, Stage>) -> bool {
    st.needs
        .iter()
        .any(|need| stages.get(need).is_some_and(is_fan_out_template))
}

/// Whether a stage `produces` a DAG at runtime (the planner that decomposes the spec).
pub fn is_producer(st: &Stage) -> bool {
    !st.produces.is_empty()
}

/// The name of the FIRST stage (in stable BTreeMap order) `shape` matches, or None. Two
/// shapes it finds:
///
/// - [`is_fan_out_template`]: the implement TEMPLATE stage the conductor expands into one
///   per-criterion unit (the deterministic decomposition baseline). There is normally exactly
///   one; None when the workflow has no fan-out implementer template (a non-decomposing
///   workflow), in which case the conductor synthesizes no baseline units and the no-spec
///   path is unchanged.
/// - [`is_producer`]: the (first) `produces` planner stage - baseline units depend on it so
///   they run only AFTER the planner has had its chance to refine the DAG.
pub fn first_stage_named(
    stages: &BTreeMap<String, Stage>,
    shape: fn(&Stage) -> bool,
) -> Option<String> {
    stages
        .iter()
        .find(|(_, st)| shape(st))
        .map(|(name, _)| name.clone())
}

/// Whether an agent builds stage `st`'s units: it names one and is no producer ([`is_producer`]), so
/// its units may race candidates and have their tests written by the workflow's test author.
pub fn is_built(st: &Stage) -> bool {
    !st.agent.is_empty() && !is_producer(st)
}

/// The agent of the adjudicator step of `steps`, the one a panel gates on, else `None`.
pub fn step_adjudicator(steps: &[ReviewStep]) -> Option<&str> {
    steps.iter().find_map(ReviewStep::adjudicator)
}

/// Config is a fully loaded, validated harness configuration.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub agents: BTreeMap<String, AgentDef>,
    pub workflow: Workflow,
    /// The operator instruction layer (`.rigger/instructions/*.md`, filename order), composed
    /// into every spawned agent's system prompt ([`crate::instructions::compose`]): a file
    /// named as a built-in entry replaces that entry in place, its body not blank, or switches
    /// it off, its body blank, and every other file follows the built-in layer.
    pub instructions: Vec<crate::instructions::Instruction>,
    /// The project directory this configuration was loaded from: the directory a run's definition hash
    /// reads ([`RunDefinition`](crate::agent::RunDefinition)). Empty for a configuration built in memory,
    /// which has no on-disk definition to hash.
    pub dir: String,
}

/// The gating (verdict-bearing) agent ids across the WHOLE config: every review panel's
/// adjudicator (the `defaults.review` panel and every per-stage `review` override, each
/// including its light tier via [`ReviewPanel::gating_agent_ids`]) plus every stage's
/// own standalone `adjudicator` (the plan-critique / decomposition-review gate). Deduped
/// and ordered by a `BTreeSet` so the lint below reports a deterministic first offender.
fn gating_agent_ids(cfg: &Config) -> BTreeSet<String> {
    let critique_gate = plan_critique_gate_name(cfg);
    let mut ids: BTreeSet<String> = BTreeSet::new();
    ids.extend(cfg.workflow.defaults.review.gating_agent_ids());
    for (name, st) in &cfg.workflow.stages {
        // Skip the plan-critique gate stage's standalone adjudicator: the conductor builds ITS
        // prompt via `build_dag_critique_prompt`, which ALWAYS appends the result-channel verdict
        // line, so its persona need not carry one (adj-u18-1r3 FP#2). If that same agent id ALSO
        // serves a per-unit review adjudicator (via `defaults.review` above, or another stage's
        // `review`/`adjudicator` below), it is still collected through those paths and stays
        // linted - the per-unit `build_prompt` path injects no verdict line.
        if !st.adjudicator.is_empty() && critique_gate.as_deref() != Some(name.as_str()) {
            ids.insert(st.adjudicator.clone());
        }
        ids.extend(st.review.gating_agent_ids());
    }
    ids
}

/// The name of the plan-critique / DAG-critique gate stage, if the workflow wires one - the
/// review-only stage (no `agent`) that carries a standalone `adjudicator` and `needs` the producer
/// (the planner). This mirrors `wave::critique_gate_name`'s ROLE-based recognition over the
/// same `Stage` fields. The conductor drives THAT gate's adjudicator with a prompt from
/// `build_dag_critique_prompt`, which appends the result-channel verdict line unconditionally, so
/// the gate's own persona need not carry it (adj-u18-1r3 FP#2). `config` is the lower layer and
/// cannot depend upward on `conductor`, so this small structural predicate is read here directly
/// from the config; it is a CLASSIFIER over the same fields, not a second copy of the gate's
/// behavior. Returns `None` for a non-decomposing workflow (no producer) or one with no such gate,
/// so an ordinary standalone stage adjudicator is never mistaken for the injected gate.
fn plan_critique_gate_name(cfg: &Config) -> Option<String> {
    let producer = cfg
        .workflow
        .stages
        .iter()
        .find(|(_, st)| !st.produces.is_empty())
        .map(|(name, _)| name.clone())?;
    cfg.workflow
        .stages
        .iter()
        .find(|(_, st)| {
            st.agent.is_empty() && !st.adjudicator.is_empty() && st.needs.contains(&producer)
        })
        .map(|(name, _)| name.clone())
}

/// Static lint (spec 18, unit 1): every GATING agent's persona prompt must instruct it to
/// put its verdict on the RESULT channel - the integration gate reads a gating spawn's
/// result output for a `{"verdict":...}` line and NEVER reads emitted events, so a persona
/// whose only verdict path is `rigger_emit` is a guaranteed stall (the gate finds no
/// verdict, folds it as a non-approval, and the unit remediates until it escalates). The
/// check is deterministic (a certain hang), so it is a HARD error naming the exact fix.
///
/// Called from `rigger validate` (and, once wired by unit 2, at run start) - NOT from
/// `config_store::load`, so the run-start refusal stays a separate, deliberate wiring over this one
/// authority rather than a second copy of the check.
pub fn lint_gating_verdict_lines(cfg: &Config) -> Result<(), Error> {
    for id in gating_agent_ids(cfg) {
        // A missing id is already a referential error (`Config::check`); skip here so
        // this lint reports only the verdict-line defect, never a duplicate "unknown agent".
        let Some(agent) = cfg.agents.get(&id) else {
            continue;
        };
        if !puts_verdict_on_result_channel(&agent.prompt) {
            return Err(err(format!(
                "agent {id:?} is a gating role but its prompt never instructs it to end its \
                 output with a verdict line (e.g. {{\"verdict\":\"approve\"}}). The integration \
                 gate reads the result channel, not emitted events; a verdict emitted only via \
                 rigger_emit will never gate. Add the verdict line to the agent's output."
            )));
        }
    }
    Ok(())
}

/// Advisory (spec 19c, unit 3): warn when some GATING role's `max_wall_clock` resolves to `0`,
/// unbounded - its own value is `0`, or it sets none and `defaults.max_wall_clock` is `0` - so a
/// gating agent that hangs is never swept (the liveness watchdog only times out a spawn with a
/// non-zero bound - see [`resolve_wall_clocks`], which no-ops on a `0` default). Returns the
/// warning line naming those gating roles and the fix, or `None` when every gating role
/// resolves to a non-zero bound.
///
/// Reuses the single [`gating_agent_ids`] authority - the SAME gating-role set the
/// verdict-line lint ([`lint_gating_verdict_lines`]) inspects - so "which roles gate" is
/// defined once, never a second parallel definition. Non-fatal by construction: the caller
/// (`rigger validate`) prints it to stderr without changing the exit status, like the other
/// advisories.
pub fn unbounded_wall_clock_advisory(cfg: &Config) -> Option<String> {
    // The gating roles whose bound resolves to `0`: their own value, or the default they
    // inherit (already folded onto them at load when it is non-zero). `gating_agent_ids`
    // returns a sorted `BTreeSet`, so the collected roster is deterministic. A gating id absent
    // from `agents` is a referential error (`Config::check`), reported there, not here.
    let unbounded: Vec<String> = gating_agent_ids(cfg)
        .into_iter()
        .filter(|id| {
            cfg.agents.get(id).is_some_and(|a| {
                a.max_wall_clock
                    .unwrap_or(cfg.workflow.defaults.max_wall_clock)
                    == 0
            })
        })
        .map(|id| format!("{id:?}"))
        .collect();
    if unbounded.is_empty() {
        return None;
    }
    Some(format!(
        "warning: gating role(s) {} resolve max_wall_clock to 0 (unbounded), so a hung gating \
         agent is never swept and the run stalls silently. Set a non-zero max_wall_clock \
         (seconds) on those roles, or leave theirs unset under a non-zero \
         defaults.max_wall_clock.",
        unbounded.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `full` carrying a `tiers` policy whose light panel is `light`.
    fn tiered(full: ReviewPanel, light: ReviewPanel) -> ReviewPanel {
        ReviewPanel {
            tiers: Some(Box::new(ReviewDepth {
                light,
                threshold: 5,
                high_risk_paths: Vec::new(),
            })),
            ..full
        }
    }

    /// A stage is raced at its own width, else the defaults', else one, and a check-in by one writer
    /// whatever either sets (spec 310).
    #[test]
    fn a_checkin_is_built_by_one_writer_whatever_width_the_workflow_sets() {
        let implement = "implement: {agent: worker, strategy: fan-out}";
        // (the defaults' width, the stage, the width it is raced at)
        let rows = [
            (0, "{agent: worker}", 1),
            (2, "{agent: worker}", 2),
            (2, "{agent: worker, speculation_width: 3}", 3),
            (0, "{agent: worker, needs: [implement]}", 1),
            (2, "{agent: worker, needs: [implement]}", 1),
            (
                2,
                "{agent: worker, needs: [implement], speculation_width: 3}",
                1,
            ),
        ];
        for (width, stage, want) in rows {
            let text = format!(
                "defaults: {{speculation_width: {width}}}\nstages:\n  {implement}\n  s: {stage}\n"
            );
            let workflow: Workflow = yaml_serde::from_str(&text).unwrap();
            let raced = workflow.effective_speculation_width(&workflow.stages["s"]);
            assert_eq!(raced, want, "{text}");
        }
    }

    /// A unit routed to the light tier runs the depth policy's light panel; any other tier, and any at
    /// all where there is no policy, runs the whole one.
    #[test]
    fn a_panel_runs_its_light_one_at_the_light_tier_alone() {
        let judged_by = |adjudicator: &str| ReviewPanel {
            adjudicator: adjudicator.to_string(),
            ..ReviewPanel::default()
        };
        let whole = tiered(judged_by("judge"), judged_by("clerk"));
        // (the panel, the tier, the adjudicator of the panel it runs)
        let cases = [
            (&whole, TIER_LIGHT, "clerk"),
            (&whole, TIER_FULL, "judge"),
            (&judged_by("judge"), TIER_LIGHT, "judge"),
        ];
        for (panel, tier, adjudicator) in cases {
            assert_eq!(panel.at_tier(tier).adjudicator, adjudicator, "{tier}");
        }
    }

    /// The panel the flow mapping `yaml` declares, through the production parser.
    fn parsed(yaml: &str) -> ReviewPanel {
        parse_yaml_naming_unknown_keys(yaml).unwrap_or_else(|e| panic!("parse {yaml}: {e}"))
    }

    /// A gate is re-run on the merged tree unless its definition says `post_merge: false`.
    #[test]
    fn a_gate_runs_post_merge_unless_it_declares_post_merge_false() {
        for (yaml, post_merge) in [
            ("{ run: x }", true),
            ("{ run: x, kind: core }", true),
            ("{ run: x, post_merge: true }", true),
            ("{ run: x, post_merge: false }", false),
            ("{ run: x, inputs: [src/**], post_merge: false }", false),
        ] {
            let gate: Gate = parse_yaml_naming_unknown_keys(yaml)
                .unwrap_or_else(|e| panic!("parse {yaml}: {e}"));
            assert_eq!(gate.post_merge, post_merge, "{yaml}");
        }
        assert!(
            Gate::default().post_merge,
            "a defaulted gate runs post-merge, as a parsed one without the key does"
        );
    }

    /// A test author is declared exactly when `defaults.test_author` is non-empty: the key's
    /// own text is the declared id, a blank one included, and an absent or empty key declares none.
    #[test]
    fn the_declared_test_author_is_the_key_unless_it_is_empty() {
        for (yaml, declared) in [
            ("{}", None),
            ("{ test_author: '' }", None),
            ("{ test_author: ' ' }", Some(" ")),
            ("{ test_author: test-writer }", Some("test-writer")),
        ] {
            let defaults: Defaults = parse_yaml_naming_unknown_keys(yaml)
                .unwrap_or_else(|e| panic!("parse {yaml}: {e}"));
            assert_eq!(defaults.declared_test_author(), declared, "{yaml}");
        }
    }

    /// A persona's `effort:` is a text: a scalar's own, a tagged value's as the value it tags, and
    /// empty for an absent key, a null, a sequence or a mapping, none of which fails the load. A
    /// doubled key fails it, `effort` itself as any other field and one inside its mapping alike.
    #[test]
    fn a_persona_reads_its_effort_as_text_and_empty_when_it_is_no_scalar() {
        for (front, effort) in [
            ("", Ok("")),
            ("effort: high", Ok("high")),
            ("effort: '3'", Ok("3")),
            ("effort: 3", Ok("3")),
            ("effort: 2.50", Ok("2.5")),
            ("effort: true", Ok("true")),
            ("effort: !level high", Ok("high")),
            ("effort: !level 3", Ok("3")),
            ("effort: !level [high]", Ok("")),
            ("effort:", Ok("")),
            ("effort: ~", Ok("")),
            ("effort: ''", Ok("")),
            ("effort: [high, low]", Ok("")),
            ("effort: { level: high }", Ok("")),
            (
                "effort: high\neffort: low",
                Err("config: frontmatter: duplicate field `effort`"),
            ),
            (
                "effort: { level: high, level: low }",
                Err(
                    "config: frontmatter: effort: duplicate entry with key \"level\" \
                     at line 2 column 9",
                ),
            ),
        ] {
            let persona = format!("---\nid: a\n{front}\n---\nThe role.\n");
            let read = parse_agent(persona.as_bytes());
            assert_eq!(
                read.map(|agent| agent.effort).map_err(|e| e.to_string()),
                effort.map(str::to_string).map_err(str::to_string),
                "{front:?}"
            );
        }
    }

    /// A persona never names its own chooser: a `chooser:` its file states is not read, so the
    /// agent's chooser stays empty and `chosen_by` reads the persona's own fields.
    #[test]
    fn a_persona_that_states_a_chooser_loads_with_none() {
        // (the persona's fields, who `chosen_by` says chose)
        for (front, by) in [
            ("model: m\nchooser: forged", "persona"),
            ("chooser: forged", "host default"),
        ] {
            let persona = format!("---\nid: a\n{front}\n---\nThe role.\n");
            let agent = parse_agent(persona.as_bytes()).unwrap();
            assert_eq!(
                (agent.chooser.as_str(), agent.chosen_by().as_str()),
                ("", by),
                "{front:?}"
            );
        }
    }

    /// THE EXTRACTORS KEY parses into the workflow's declared map: absent is the empty map, a
    /// declaration is its name, extensions and run as written, and a key the workflow or an
    /// extractor does not take is refused at its dotted path.
    #[test]
    fn the_extractors_key_parses_into_the_declared_map_refusing_an_unknown_field() {
        use crate::extractors_fixtures::ROOT_KEYS_LISTED;
        let lua = ExtractorDecl {
            extensions: vec!["lua".to_string(), "luau".to_string()],
            run: "lua facts.lua".to_string(),
        };
        for (workflow, declared) in [
            ("{}", Ok(BTreeMap::new())),
            (
                "extractors: { lua_5-4: { extensions: [lua, luau], run: lua facts.lua } }",
                Ok(BTreeMap::from([("lua_5-4".to_string(), lua)])),
            ),
            (
                "nonsense: 1",
                Err(format!("nonsense: unknown key{ROOT_KEYS_LISTED}")),
            ),
            (
                "extractors: { zig: { extensions: [zig], run: zig-tags, args: [] } }",
                Err(
                    "extractors.zig.args: unknown key, expected `extensions` or `run` at \
                     line 1 column 56"
                        .to_string(),
                ),
            ),
        ] {
            let parsed = parse_yaml_naming_unknown_keys::<Workflow>(workflow);
            assert_eq!(parsed.map(|wf| wf.extractors), declared, "{workflow}");
        }
    }

    /// `check_extractors` accepts each well-formed `extractors:` declaration and refuses each
    /// malformed one THE EXTRACTORS KEY lists with its exact message, naming `extractors.<name>`.
    #[test]
    fn check_extractors_accepts_each_well_formed_declaration_and_refuses_each_malformed_one() {
        use crate::test_support::{
            workflow_declaring_extractors, ACCEPTED_EXTRACTORS, EXTRACTOR_REFUSALS,
        };
        let checked = |mapping: &str| {
            let workflow = workflow_declaring_extractors(mapping);
            let wf: Workflow = parse_yaml_naming_unknown_keys(&workflow)
                .unwrap_or_else(|e| panic!("parse {workflow}: {e}"));
            check_extractors(&wf.extractors)
        };
        for mapping in ACCEPTED_EXTRACTORS {
            assert_eq!(checked(mapping), Ok(()), "{mapping}");
        }
        for (mapping, refusal) in EXTRACTOR_REFUSALS {
            assert_eq!(checked(mapping), Err(refusal.to_string()), "{mapping}");
        }
    }

    #[test]
    fn a_map_form_panel_steps_through_its_set_lenses_adversary_and_adjudicator_in_that_order() {
        let ab = || ReviewStep::Lenses(vec!["a".into(), "b".into()]);
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        for (panel, steps) in [
            (
                parsed("{ lenses: [a, b], adversary: x, adjudicator: z }"),
                vec![ab(), x(), z()],
            ),
            (parsed("{ lenses: [a, b], adversary: x }"), vec![ab(), x()]),
            (
                parsed("{ lenses: [a, b], adjudicator: z }"),
                vec![ab(), z()],
            ),
            (parsed("{ lenses: [a, b] }"), vec![ab()]),
            (parsed("{ adversary: x, adjudicator: z }"), vec![x(), z()]),
            (parsed("{ adversary: x }"), vec![x()]),
            (parsed("{ adjudicator: z }"), vec![z()]),
            (parsed("{}"), vec![]),
            // The light panel is a panel of its own: `steps` is the full panel's sequence.
            (
                tiered(
                    parsed("{ lenses: [a, b], adjudicator: z }"),
                    parsed("{ lenses: [c], adjudicator: w }"),
                ),
                vec![ab(), z()],
            ),
        ] {
            assert_eq!(panel.steps(), steps, "{panel:?}");
        }
    }

    #[test]
    fn a_list_form_panel_steps_through_its_declared_entries_in_their_order() {
        let ab = || ReviewStep::Lenses(vec!["a".into(), "b".into()]);
        let x = || ReviewStep::Adversary("x".into());
        let z = || ReviewStep::Adjudicator("z".into());
        for (yaml, steps) in [
            (
                "{ steps: [{ lenses: [a, b] }, { adversary: x }, { adjudicator: z }] }",
                vec![ab(), x(), z()],
            ),
            // The declared order, never the canonical one.
            (
                "{ steps: [{ adversary: x }, { lenses: [a, b] }, { adjudicator: z }] }",
                vec![x(), ab(), z()],
            ),
            ("{ steps: [{ adjudicator: z }] }", vec![z()]),
            ("{ steps: [] }", vec![]),
            // A key is set when non-empty, in an entry as in a map.
            (
                "{ steps: [{ lenses: [a, b], adversary: \"\" }, { lenses: [], adjudicator: z }] }",
                vec![ab(), z()],
            ),
            // `steps: null` reads as absent, so the map keys answer.
            (
                "{ steps: null, lenses: [a, b], adjudicator: z }",
                vec![ab(), z()],
            ),
            ("{ steps: null }", vec![]),
            // The light panel is a panel of its own.
            (
                "{ steps: [{ adjudicator: z }], tiers: { light: { steps: [{ adversary: x }] } } }",
                vec![z()],
            ),
            // `Config::check` refuses these, but a parse that skips it reads them too, so
            // `steps` answers: an entry names the steps of the keys it set, and the map keys
            // beside a list are not read.
            ("{ steps: [{}] }", vec![]),
            (
                "{ steps: [{ lenses: [a, b], adjudicator: z }] }",
                vec![ab(), z()],
            ),
            ("{ steps: [{ adjudicator: z }], adversary: x }", vec![z()]),
        ] {
            assert_eq!(parsed(yaml).steps(), steps, "{yaml}");
        }
    }

    /// A stage whose panel is empty, in either form, inherits `defaults.review`; a stage whose
    /// list names a step reviews with its own panel.
    #[test]
    fn a_stage_with_an_empty_panel_inherits_the_default_panel() {
        let defaults = || vec![ReviewStep::Adjudicator("z".into())];
        for (review, steps) in [
            ("{ steps: [] }", defaults()),
            ("{}", defaults()),
            ("{ lenses: [] }", defaults()),
            ("{ steps: null }", defaults()),
            (
                "{ steps: [{ adversary: x }] }",
                vec![ReviewStep::Adversary("x".into())],
            ),
        ] {
            let body = format!(
                "defaults:\n  review: {{ adjudicator: z }}\nstages:\n  s:\n    review: {review}\n"
            );
            let workflow: Workflow =
                parse_yaml_naming_unknown_keys(&body).unwrap_or_else(|e| panic!("{body}: {e}"));
            assert_eq!(
                workflow
                    .effective_review_panel(&workflow.stages["s"])
                    .steps(),
                steps,
                "{review}"
            );
        }
    }

    /// `unit_agent_ids` lists each agent a unit's stage can run, each id once and at its first
    /// position: the stage's own agents, its effective panel's full roster and light tier, and
    /// the declared test author.
    #[test]
    fn a_stages_unit_agent_ids_are_its_own_agents_its_panel_and_the_test_author_each_once() {
        let panel = "{ lenses: [a, b], adversary: x, adjudicator: z }";
        let tiers = "{ light: { lenses: [c], adjudicator: z }, threshold: 5 }";
        let tiered = format!("{{ lenses: [a], adjudicator: z, tiers: {tiers} }}");
        // (defaults, stage, its unit's agent ids)
        for (defaults, stage, ids) in [
            ("{}".to_string(), "{}", vec![]),
            ("{}".to_string(), "{ agent: worker }", vec!["worker"]),
            (
                "{ test_author: author }".to_string(),
                "{ agent: worker }",
                vec!["worker", "author"],
            ),
            (
                "{ test_author: '' }".to_string(),
                "{ agent: worker }",
                vec!["worker"],
            ),
            (
                format!("{{ review: {panel}, test_author: author }}"),
                "{ agent: worker }",
                vec!["worker", "a", "b", "x", "z", "author"],
            ),
            (
                format!("{{ review: {panel} }}"),
                "{ agent: worker, review: { lenses: [own], adjudicator: judge } }",
                vec!["worker", "own", "judge"],
            ),
            (
                format!("{{ review: {tiered} }}"),
                "{ agent: worker }",
                vec!["worker", "a", "z", "c"],
            ),
            (
                format!("{{ review: {panel}, test_author: worker }}"),
                "{ agent: worker, agents: [b, d], adversary: x, adjudicator: worker }",
                vec!["worker", "b", "d", "x", "a", "z"],
            ),
        ] {
            let body = format!("defaults: {defaults}\nstages:\n  s: {stage}\n");
            let workflow: Workflow =
                parse_yaml_naming_unknown_keys(&body).unwrap_or_else(|e| panic!("{body}: {e}"));
            assert_eq!(
                workflow.unit_agent_ids(&workflow.stages["s"]),
                ids,
                "{body}"
            );
        }
    }

    /// A stage's `run_at` is never authored: a workflow stage that states one is refused as an
    /// unknown key, and a stage without it loads with no choice.
    #[test]
    fn a_workflow_stage_that_authors_run_at_is_refused_as_an_unknown_key() {
        use crate::extractors_fixtures::STAGE_KEYS_LISTED;
        for (stage, choices) in [
            ("{ agent: worker }", Ok(RunAtMap::default())),
            (
                "{ agent: worker, run_at: { worker: { effort: high } } }",
                Err(format!(
                    "stages.s.run_at: unknown key{STAGE_KEYS_LISTED} at line 2 column 23"
                )),
            ),
        ] {
            let parsed =
                parse_yaml_naming_unknown_keys::<Workflow>(&format!("stages:\n  s: {stage}\n"));
            assert_eq!(
                parsed.map(|wf| wf.stages["s"].run_at.clone()),
                choices,
                "{stage}"
            );
        }
    }

    #[test]
    fn the_panel_accessors_read_its_steps_then_its_light_panel() {
        // (panel, is_empty, full_roster, gating_agent_ids, agent_ids)
        for (panel, empty, full, gating, all) in [
            (
                parsed("{ lenses: [a, b], adversary: x, adjudicator: z }"),
                false,
                vec!["a", "b", "x", "z"],
                vec!["z"],
                vec!["a", "b", "x", "z"],
            ),
            (
                parsed("{ lenses: [a, b] }"),
                false,
                vec!["a", "b"],
                vec![],
                vec!["a", "b"],
            ),
            (
                parsed("{ adversary: x }"),
                false,
                vec!["x"],
                vec![],
                vec!["x"],
            ),
            (
                parsed("{ adjudicator: z }"),
                false,
                vec!["z"],
                vec!["z"],
                vec!["z"],
            ),
            (parsed("{}"), true, vec![], vec![], vec![]),
            (
                tiered(
                    parsed("{ lenses: [a, b], adversary: x, adjudicator: z }"),
                    parsed("{ lenses: [c], adjudicator: w }"),
                ),
                false,
                vec!["a", "b", "x", "z"],
                vec!["z", "w"],
                vec!["a", "b", "x", "z", "c", "w"],
            ),
            // A `tiers` policy alone names no step, so the panel stays empty.
            (
                tiered(parsed("{}"), parsed("{ lenses: [c], adjudicator: w }")),
                true,
                vec![],
                vec!["w"],
                vec!["c", "w"],
            ),
            // One agent as lens and adjudicator, in the map form, is named once.
            (
                parsed("{ lenses: [a, b], adjudicator: a }"),
                false,
                vec!["a", "b"],
                vec!["a"],
                vec!["a", "b"],
            ),
            (
                parsed("{ lenses: [a], adversary: a, adjudicator: a }"),
                false,
                vec!["a"],
                vec!["a"],
                vec!["a"],
            ),
            // One agent in two steps of a list, at its first step.
            (
                parsed("{ steps: [{ adversary: b }, { lenses: [a, b] }, { adjudicator: a }] }"),
                false,
                vec!["b", "a"],
                vec!["a"],
                vec!["b", "a"],
            ),
            // Under tiers the full panel's ids come first, then the light ids not yet listed.
            (
                tiered(
                    parsed("{ lenses: [a, b], adversary: x, adjudicator: z }"),
                    parsed("{ lenses: [c, a], adjudicator: z }"),
                ),
                false,
                vec!["a", "b", "x", "z"],
                vec!["z"],
                vec!["a", "b", "x", "z", "c"],
            ),
            (
                tiered(
                    parsed("{ lenses: [a], adjudicator: z }"),
                    parsed("{ lenses: [a], adversary: z, adjudicator: y }"),
                ),
                false,
                vec!["a", "z"],
                vec!["z", "y"],
                vec!["a", "z", "y"],
            ),
            (
                tiered(
                    parsed("{ steps: [{ adversary: x }, { lenses: [a] }, { adjudicator: z }] }"),
                    parsed("{ steps: [{ lenses: [a, c] }, { adjudicator: y }] }"),
                ),
                false,
                vec!["x", "a", "z"],
                vec!["z", "y"],
                vec!["x", "a", "z", "c", "y"],
            ),
            // The empty list is the empty panel.
            (parsed("{ steps: [] }"), true, vec![], vec![], vec![]),
        ] {
            assert_eq!(panel.is_empty(), empty, "is_empty of {panel:?}");
            assert_eq!(panel.full_roster(), full, "full_roster of {panel:?}");
            assert_eq!(
                panel.gating_agent_ids(),
                gating,
                "gating_agent_ids of {panel:?}"
            );
            assert_eq!(panel.agent_ids(), all, "agent_ids of {panel:?}");
        }
    }

    /// The gating ids a config collects read each panel through its accessors, in either form:
    /// a map form naming one agent as lens and adjudicator, a list form naming one agent in two
    /// steps and a tiers panel, a list naming its adjudicator after the rest.
    #[test]
    fn gating_agent_ids_read_a_panel_of_either_form_and_its_light_panel() {
        for (panel, gating) in [
            ("{ lenses: [a, b], adjudicator: a }", vec!["a"]),
            (
                "{ steps: [{ lenses: [a, b] }, { adversary: a }, { adjudicator: b }] }",
                vec!["b"],
            ),
            (
                "{ adjudicator: z, tiers: { threshold: 1, light: { adjudicator: y } } }",
                vec!["y", "z"],
            ),
            (
                "{ steps: [{ adjudicator: z }], tiers: { light: { steps: [{ adjudicator: z }] } } }",
                vec!["z"],
            ),
            ("{ steps: [{ lenses: [a] }, { adversary: x }] }", vec![]),
        ] {
            let body = format!("stages:\n  s:\n    agent: worker\n    review: {panel}\n");
            let cfg = Config {
                workflow: parse_yaml_naming_unknown_keys(&body)
                    .unwrap_or_else(|e| panic!("parse {body}: {e}")),
                ..Default::default()
            };
            assert_eq!(
                gating_agent_ids(&cfg),
                gating.into_iter().map(str::to_string).collect(),
                "{panel}"
            );
        }
    }
}
