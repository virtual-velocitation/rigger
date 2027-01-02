//! The gate model: a gate is a command, and the autonomy its stage or `defaults` declares says
//! whether it pauses for a person. A run never changes an autonomy. Also the gate vocabulary
//! the adapters share: names both the gate runner and the worktree reclaimer resolve through, so
//! the two can never spell them differently. [`Runner`] is the interface a gate runs through, and
//! the `rigger-gates` adapter implements it.

use std::path::{Path, PathBuf};

/// The scratch-dir naming suffix `rigger_gates::gate::ExecRunner::run` appends to `target_dir` to derive the
/// store fence's own sibling scratch dir (`{target_dir}{STORE_FENCE_SUFFIX}`). Shared with
/// `worktree::reclaim_cache_sibling` (the ONE reclaim authority for a unit's
/// `cargo-target-<slug>` cache sibling) so it reclaims the fence's sibling by the exact
/// same name it was created under, rather than a second, independently-spelled copy that
/// could drift from this one.
pub const STORE_FENCE_SUFFIX: &str = "-store-fence";

/// Kind says when a gate runs.
///
/// - `Core` gates run inline with their stage.
/// - `Elevated` gates act as `Core` ones do: the word is accepted and has no effect of its own.
/// - `Deferred` gates are held until a phase boundary rather than run inline; see
///   [`Kind::runs_inline`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Core,
    Elevated,
    Deferred,
}

/// A config keyword enum: each spelled value maps to one variant, and anything else (an
/// empty / unset value included) falls back to [`Keyword::DEFAULT`]. [`parse`] reads one.
pub trait Keyword: Copy + 'static {
    /// The spelled keywords and the variant each names.
    const KEYWORDS: &'static [(&'static str, Self)];
    /// The variant every other spelling parses to.
    const DEFAULT: Self;
}

/// Parse a config keyword: the variant `s` names in [`Keyword::KEYWORDS`], else
/// [`Keyword::DEFAULT`].
pub fn parse<T: Keyword>(s: &str) -> T {
    T::KEYWORDS
        .iter()
        .find(|(word, _)| *word == s)
        .map_or(T::DEFAULT, |(_, v)| *v)
}

/// A gate kind parses from `elevated` / `deferred`; anything else is `Core`.
impl Keyword for Kind {
    const KEYWORDS: &'static [(&'static str, Self)] =
        &[("elevated", Kind::Elevated), ("deferred", Kind::Deferred)];
    const DEFAULT: Self = Kind::Core;
}

impl Kind {
    /// Whether a gate of this kind runs inline with its stage. `Deferred` gates
    /// are held until a phase boundary instead of running in-line.
    pub fn runs_inline(&self) -> bool {
        !matches!(self, Kind::Deferred)
    }
}

/// Autonomy is how much a stage's gates are trusted to run unattended: the workflow declares it
/// on the stage or in `defaults`, never on a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Autonomy {
    Manual,
    AutoNotify,
    Silent,
}

/// An autonomy string parses from `manual` / `silent`. An empty / unset value defaults to
/// `AutoNotify` (§4.3): an unconfigured gate still runs and integrates unattended; only an
/// explicit `manual` pauses a unit for human review. `manual` is therefore opt-in, never the
/// silent default.
impl Keyword for Autonomy {
    const KEYWORDS: &'static [(&'static str, Self)] =
        &[("manual", Autonomy::Manual), ("silent", Autonomy::Silent)];
    const DEFAULT: Self = Autonomy::AutoNotify;
}

/// A gate's verdict with compact evidence.
#[derive(Clone, Debug, Default)]
pub struct GateResult {
    pub pass: bool,
    pub evidence: String,
    /// What the run's record says about how the gate ran, beside its verdict: empty, or one
    /// clause ending `"; "` (a build budget the run could not enforce). Never part of
    /// `evidence`, so a note never decides how a failure is classified.
    pub note: String,
}

/// A verification command and its kind, with the autonomy [`decide`] reads.
#[derive(Clone, Debug)]
pub struct Gate {
    pub id: String,
    pub run: String,
    pub kind: Kind,
    pub autonomy: Autonomy,
}

/// The conductor's action for a gate, given its autonomy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    RunSilent,
    RunNotify,
    Pause,
}

/// Decide maps a gate's autonomy to the conductor's action.
pub fn decide(g: &Gate) -> Action {
    match g.autonomy {
        Autonomy::Silent => Action::RunSilent,
        Autonomy::AutoNotify => Action::RunNotify,
        Autonomy::Manual => Action::Pause,
    }
}

/// Runner runs a gate command in a working directory (`dir`, "" = this process's own
/// directory; the conductor hands a stage with no unit tree the run's checkout instead) with the
/// declared [`BuildEnv`] resolved at the gate's site build cache ([`gate_site_cache`]): its
/// unit's `target_dir` when set, else the shared gate cache `build_cache_dir`, "" for none.
/// The default/empty `BuildEnv` sets nothing, so the gate inherits the runner's environment.
///
/// A gate that runs INSIDE a unit's worktree is handed a unit-keyed `target_dir` (Gap 19)
/// so a declaration over `{build_cache}` never has divergent unit trees share one build
/// cache: a compile error a gate sees is then always that unit's own, never a concurrent
/// neighbour poisoning a shared target. A gate on the single integrated tree (the deferred
/// phase-boundary gate) is handed "" and builds over the shared gate cache.
///
/// The SAME non-empty `target_dir` signal also fences the gate's own store resolution
/// (spec 70 criterion 3, "the gate store fence"): `ExecRunner::run` pins
/// [`STORE_FENCE_ENV`] to a scratch location derived from `target_dir`, so a store-opening
/// courier the gate's spawned process runs (a test invoking `rigger emit`/`result`/`peers`/
/// `reported`, say) can never walk up past the unit worktree into the repo's LIVE run
/// stream - `main.rs::require_store_dir` honors that env var. A gate on the integrated
/// tree ("" target_dir) is never fenced by that path, exactly as it is never given a
/// target_dir. The fenced-sibling scratch dir this creates is reclaimed by the SAME
/// authority that reclaims `target_dir`'s own `cargo-target-<slug>` sibling (`worktree::
/// reclaim_cache_sibling`, sharing [`STORE_FENCE_SUFFIX`]'s naming), so a fenced gate
/// leaves no more orphaned state on disk than the pre-existing cache sibling already did.
///
/// `store_fence` is a SECOND, caller-injected fence override for a gate that has no
/// `target_dir` to derive one from yet still needs fencing: a standalone review worktree
/// (`rigger-review-*`) owns no per-unit build cache (so `target_dir` is always ""), but its
/// EXHAUSTIVE gate pass still runs real store-opening couriers inside a scratch-root
/// worktree. `store_fence` is used ONLY when `target_dir` is empty (the `target_dir` branch
/// always wins when both could apply); "" means no override, leaving the gate unfenced
/// exactly as before this parameter existed. Deliberately a plain value, not derived here:
/// the CALLER (`conductor::run_gates`) computes it via `worktree::review_fence_sibling(dir)`
/// and threads it in, so this module never depends on `worktree` - the one-directional
/// `gate` -> nothing / `conductor` -> `{gate, worktree}` dependency shape stays intact
/// rather than growing a cycle back into `worktree`.
///
/// This is a process-tree-wide fence, not a per-courier one: EVERY descendant of the
/// gate's spawned process inherits [`STORE_FENCE_ENV`] via normal env-var inheritance,
/// including a periphery test that spawns the product binary to prove its OWN
/// store-resolution/precedence logic against a fixture of its own choosing - a caller the
/// fence was never meant to redirect. Such a test must defensively clear the var before it
/// spawns its own courier (`tests/common::rigger_courier` is the one shared authority every
/// periphery suite already spawns the product through, so this is handled once there
/// rather than by each test file remembering it).
///
/// `gate_scratch` (spec 113, THE GATE SCRATCH ROOT IS HANDED GENERICALLY) is the unit's gate
/// scratch root, handed to the gate as [`GATE_SCRATCH_ENV`]: the `rigger-gate-<slug>` sibling
/// of the unit worktree, a directory the unit's gates share and no other unit's gate sees. The
/// CALLER (`conductor::run_gates`) computes it via
/// `worktree::unit_sibling(dir, UNIT_GATE_SCRATCH_PREFIX)` and threads it in, exactly like
/// `target_dir`, so this module still never depends on `worktree`. Empty for a gate that runs
/// for no unit (a standalone review worktree, a run with no worktree, the deferred gate), and
/// then `ExecRunner::run` REMOVES the variable from the gate's environment, so no gate ever
/// inherits a root from the process that runs it. rigger never creates the root; a gate that
/// uses it does, and touches only the names it created there.
///
/// A non-empty `build_cache_guard` is locked shared through `hold_shared_lock` before the gate
/// command runs (spec 121 criterion 19, spec 125 criterion 10): a guard that cannot be locked is
/// the [`ProbeFault`] `Err`, never a [`GateResult`], and the gate command never runs, so nothing
/// is built anywhere. A `budget` no slot of which can ever be locked is its `Err` likewise.
pub trait Runner: Send + Sync {
    fn run(
        &self,
        g: &Gate,
        dir: &str,
        target_dir: &str,
        gate_scratch: &str,
        build_cache_dir: &str,
        build_cache_guard: &str,
        store_fence: &str,
        build_env: &BuildEnv,
        budget: &BuildBudget,
    ) -> Result<GateResult, ProbeFault>;
}

/// A lock a gate run needs before its command runs that the filesystem refuses. An
/// infrastructure fault, not a gate failure: no wait and no rerun changes a local filesystem's
/// answer, only the operator's fix, so its text names the path, the OS error and that fix.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProbeFault {
    /// A requested shared-cache guard that `hold_shared_lock` could not lock (spec 121
    /// criterion 19): its parent directory could not be created, the guard could not be opened,
    /// or its filesystem refused an advisory lock.
    #[error(
        "build cache guard {guard:?} failed its probe: {error}; fix the path or set the \
         project's scratch root to a filesystem with advisory locks, then relaunch"
    )]
    Guard { guard: String, error: String },
    /// A build budget no slot of which could be opened and locked while no other process held
    /// one, so no holder will ever free one: `BuildBudget::acquire`'s error, naming the slot
    /// and the OS error.
    #[error("{0}; fix the path, then relaunch")]
    BudgetSlot(String),
}

/// BuildEnv is the ONE build-environment authority: the workflow's declared `build.env`,
/// checked once by [`declared`](Self::declared), plus the pairs a caller layers on with
/// [`with_var`](Self::with_var). [`at`](Self::at) resolves it at one site's build cache into the
/// [`SiteEnv`] that site's process carries: a gate build (`ExecRunner::run`, over
/// [`gate_site_cache`]) and an agent spawn (the conductor's `spawn_env`, over the spawn's own
/// build cache), so a gate build and an agent's own build see the same declared variables, each
/// over its own cache. rigger exports nothing else of a build environment: a variable no
/// declaration names reaches a gate or a spawn as rigger's own process holds it.
/// `driver::replay`'s wire contract does not carry these vars.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildEnv {
    /// The declared variables in name order, each its template's pieces.
    declared: Vec<(String, Vec<Piece>)>,
    /// The `build.jobs` a `{jobs}` placeholder resolves to; 0 resolves it nowhere.
    jobs: u32,
    /// The [`with_var`](Self::with_var) pairs, in the order they were layered on.
    with: Vec<(String, String)>,
}

/// One piece of a declared variable's template: literal text, or a placeholder resolved at a
/// site.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    BuildCache,
    Jobs,
}

/// The names rigger sets itself on a gate or a spawn, which a `build.env` declaration may not
/// take in any letter case: the gate store fence, the gate scratch root, the run base, the run
/// branch, the spawn marker, whose a spawn's records are (its run, clone, host and orchestrator),
/// the gate socket, the event store connection and the two agent credential names. A host whose
/// variable names ignore case (Windows) reads any spelling as the variable rigger sets, and one
/// workflow means the same on every host.
const RESERVED_ENV: [&str; 13] = [
    STORE_FENCE_ENV,
    GATE_SCRATCH_ENV,
    crate::spawn::RUN_BASE_ENV,
    crate::spawn::RUN_BRANCH_ENV,
    crate::spawn::SPAWN_ENV,
    crate::run::stamp::RUN_ENV,
    crate::run::stamp::CLONE_ENV,
    crate::run::stamp::HOST_ENV,
    crate::run::stamp::ORCHESTRATOR_ENV,
    crate::gate_channel::GATE_SOCKET_ENV,
    crate::spawn::CONN_ENV,
    crate::spawn::AGENT_TOKEN_VAR,
    crate::spawn::RIGGER_AGENT_TOKEN_VAR,
];

/// The build environment one site's process carries: the declared variables that resolved
/// there and the [`BuildEnv::with_var`] pairs after them, and the site's build cache when an
/// exported variable uses `{build_cache}`, else empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteEnv {
    pub vars: Vec<(String, String)>,
    pub cache: String,
}

impl BuildEnv {
    /// The one check of the workflow's `build.env`, holding the declaration it accepts with
    /// `build.jobs`. Each variable in name order: a name that is not a letter or underscore
    /// followed by letters, digits and underscores, a name rigger sets itself in any letter
    /// case, a placeholder
    /// other than `{build_cache}` and `{jobs}`, and a brace that is neither doubled nor part of
    /// a placeholder are each refused with a message naming the variable.
    pub fn declared(build: &crate::config::BuildConfig) -> Result<BuildEnv, String> {
        let declared = build
            .env
            .iter()
            .map(|(name, value)| {
                if !is_variable_name(name) {
                    return Err(format!(
                        "build.env: {name:?} is not a variable name; a name is a letter or \
                         underscore followed by letters, digits and underscores"
                    ));
                }
                if RESERVED_ENV.iter().any(|r| r.eq_ignore_ascii_case(name)) {
                    return Err(format!(
                        "build.env: {name} is set by rigger itself; declare another name"
                    ));
                }
                Ok((name.clone(), template_pieces(name, value)?))
            })
            .collect::<Result<_, String>>()?;
        Ok(BuildEnv {
            declared,
            jobs: build.jobs,
            with: Vec::new(),
        })
    }

    /// Layer one more `(name, value)` pair onto this environment, exported after the declared
    /// variables at every site - for a caller that must add a value the workflow's `build`
    /// block cannot carry (`$RIGGER_RUN_BASE`, the run's own recorded state, which the check-in
    /// stage's gates diff the whole spec's work against, and `$RIGGER_RUN_BRANCH`, the branch the
    /// run integrates onto). A no-op for an empty `value` -
    /// "empty means off", the same convention every other optional var in this environment
    /// already follows. No new [`Runner::run`] parameter and no new call site to update: every
    /// existing caller already threads `build_env` through unconditionally, so a value layered
    /// on here reaches every gate command this environment is passed to and every agent spawn
    /// whose environment is built from it.
    pub fn with_var(mut self, name: &str, value: &str) -> BuildEnv {
        if !value.is_empty() {
            self.with.push((name.to_string(), value.to_string()));
        }
        self
    }

    /// This environment at the site whose build cache is `cache` (empty for a site with none):
    /// each declared variable, in name order, whose placeholders all resolve non-empty there -
    /// `{build_cache}` to `cache`, `{jobs}` to `build.jobs` when above 0 - so a template with no
    /// placeholder is exported as written at every site; then the
    /// [`with_var`](Self::with_var) pairs. The site's cache is `cache` exactly when an exported
    /// variable uses `{build_cache}`.
    pub fn at(&self, cache: &str) -> SiteEnv {
        let mut site = SiteEnv {
            vars: Vec::new(),
            cache: String::new(),
        };
        for (name, pieces) in &self.declared {
            let Some(value) = self.resolved(pieces, cache) else {
                continue;
            };
            if pieces.contains(&Piece::BuildCache) {
                site.cache = cache.to_string();
            }
            site.vars.push((name.clone(), value));
        }
        site.vars.extend(self.with.iter().cloned());
        site
    }

    /// The value `pieces` resolve to at the site whose build cache is `cache`, or `None` when
    /// a placeholder resolves empty there.
    fn resolved(&self, pieces: &[Piece], cache: &str) -> Option<String> {
        let mut value = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(text) => value.push_str(text),
                Piece::BuildCache if !cache.is_empty() => value.push_str(cache),
                Piece::Jobs if self.jobs > 0 => value.push_str(&self.jobs.to_string()),
                Piece::BuildCache | Piece::Jobs => return None,
            }
        }
        Some(value)
    }
}

/// Whether `name` is a variable name: a letter or underscore followed by letters, digits and
/// underscores, ASCII only.
pub fn is_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The pieces of the template `value` declared for the variable `name`: `{{` and `}}` are
/// literal braces, `{build_cache}` and `{jobs}` placeholders, and anything else between braces
/// an unknown placeholder; a `{` that closes on no `}` before another `{` or the end, and a `}`
/// that closes nothing, is a stray brace. Either refusal names the variable and the value.
fn template_pieces(name: &str, value: &str) -> Result<Vec<Piece>, String> {
    let stray = || {
        format!(
            "build.env: {name}: a stray brace in {value:?}; write {{{{ or }}}} for a literal brace"
        )
    };
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' if chars.peek() == Some(&c) => {
                chars.next();
                text.push(c);
            }
            '}' => return Err(stray()),
            '{' => {
                let mut inner = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some('{') | None => return Err(stray()),
                        Some(ch) => inner.push(ch),
                    }
                }
                let placeholder = match inner.as_str() {
                    "build_cache" => Piece::BuildCache,
                    "jobs" => Piece::Jobs,
                    _ => {
                        return Err(format!(
                            "build.env: {name}: unknown placeholder {{{inner}}} in {value:?}; a \
                             value knows {{build_cache}} and {{jobs}}, and {{{{ and }}}} for a \
                             literal brace"
                        ))
                    }
                };
                if !text.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                }
                pieces.push(placeholder);
            }
            c => text.push(c),
        }
    }
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    Ok(pieces)
}

/// The build cache a gate's site resolves `{build_cache}` to: the unit's `target_dir` when the
/// gate runs for a unit, else the shared gate cache `build_cache_dir`, empty when neither is
/// set.
pub fn gate_site_cache(target_dir: &str, build_cache_dir: &str) -> String {
    if target_dir.is_empty() {
        build_cache_dir.to_string()
    } else {
        target_dir.to_string()
    }
}

/// The env var `ExecRunner::run` pins to fence a gate's store resolution (spec 70
/// criterion 3) - a unit-worktree gate's `target_dir` signal, or a caller-injected
/// `store_fence` override for a worktree (a standalone review worktree) with no
/// `target_dir` to derive one from. `main.rs`'s store-resolution authority
/// (`require_store_dir`/`walk_stores_from`) honors this when set, PINNING resolution to
/// the named scratch directory instead of walking up - so a gate-spawned process (a test
/// invoking a store-opening courier) can never reach the repo's live store. Additive and
/// defaulted off: unset, resolution is byte-identical to before this existed. Set ONLY by
/// the gate runner around a gate's spawned process, never by a test itself - "the fence is
/// the gate runner's job, not each test's" (spec 70 Design).
///
/// SCOPE: this is a process-tree-wide override - every descendant of the gate's spawned
/// process inherits it, not just an incidental courier the gate's own test suite spawns as
/// a side effect. A periphery test whose entire purpose is driving the product binary
/// through its OWN store-resolution/precedence logic end to end (never the gate runner's
/// intended protection target) must therefore defensively clear this var before spawning
/// its own courier, or it would silently observe the fenced scratch location instead of
/// the fixture it built - `tests/common::rigger_courier` is the one shared authority every
/// such periphery suite spawns the product through, so it clears this ambient inheritance
/// once, for every current and future courier-spawning call site.
pub const STORE_FENCE_ENV: &str = "RIGGER_STORE_FENCE_DIR";

/// The env var naming a unit's gate scratch root (spec 113): set on a gate's spawned process
/// from a non-empty `gate_scratch` and removed from it on an empty one (see [`Runner`]).
pub const GATE_SCRATCH_ENV: &str = "RIGGER_GATE_SCRATCH";

/// BuildBudget is the resolved, PURE config a caller re-derives per call (mirroring
/// [`BuildEnv`]) from the committed `build.max_concurrent` value: how many
/// slots exist and where their lock files live. It holds no lock itself - `acquire` mints
/// the actual guard.
///
/// `Default` (`max_concurrent: 0`, an empty `slot_dir`) is the unlimited, no-gating shape -
/// the same "unset means nothing happens" convention a [`BuildEnv`] declaring
/// nothing follows, exporting nothing - so a caller that never resolves one from config gates
/// nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildBudget {
    max_concurrent: u32,
    slot_dir: PathBuf,
}

impl BuildBudget {
    /// Resolve the budget from the workflow's `build.max_concurrent` config (spec 65): `0`
    /// means unlimited - every `acquire` call is admitted immediately and no slot directory is
    /// ever created or touched. A positive N caps concurrent builds at N, machine-wide, under
    /// `slot_dir`.
    pub fn new(max_concurrent: u32, slot_dir: PathBuf) -> BuildBudget {
        BuildBudget {
            max_concurrent,
            slot_dir,
        }
    }

    /// How many builds may run at once, machine-wide: `0` is unlimited.
    pub fn slots(&self) -> u32 {
        self.max_concurrent
    }

    /// Where the slots' lock files live: empty for the directory every process of the machine shares.
    pub fn slot_dir(&self) -> &Path {
        &self.slot_dir
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_declarations::{build_declaring, DECLARED_BJL, REFUSED_DECLARATIONS};

    /// The build environment the `build` block declaring `pairs` with `build.jobs` = `jobs`
    /// resolves to, at the build cache `cache`.
    fn site_of(pairs: &[(&str, &str)], jobs: u32, cache: &str) -> SiteEnv {
        BuildEnv::declared(&build_declaring(pairs, jobs))
            .expect("an accepted declaration")
            .at(cache)
    }

    fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    /// Every variable name of a letter or underscore followed by letters, digits and
    /// underscores is accepted, `CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS` included: rigger sets it
    /// only as a default a declaration overrides.
    #[test]
    fn build_env_declared_accepts_every_variable_name() {
        for name in ["_", "a", "Z9_", "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS"] {
            assert_eq!(
                site_of(&[(name, "lit")], 0, "").vars,
                owned(&[(name, "lit")]),
                "{name}"
            );
        }
    }

    /// A site exports a declared variable exactly when every placeholder of its template
    /// resolves non-empty (`{build_cache}` to the site's cache, `{jobs}` to a positive jobs
    /// cap), and a placeholder-free template, an empty one included, everywhere, in name order.
    /// The site's cache is the given one exactly when an exported variable uses `{build_cache}`.
    #[test]
    fn build_env_at_exports_each_variable_whose_placeholders_resolve() {
        struct Case {
            why: &'static str,
            declared: &'static [(&'static str, &'static str)],
            jobs: u32,
            cache: &'static str,
            vars: &'static [(&'static str, &'static str)],
            site_cache: &'static str,
        }
        let cases = [
            Case {
                why: "the criterion's declaration at a cache with jobs 3",
                declared: &DECLARED_BJL,
                jobs: 3,
                cache: "/c",
                vars: &[("B", "/c/x"), ("J", "3"), ("L", "lit")],
                site_cache: "/c",
            },
            Case {
                why: "no cache exports no B",
                declared: &DECLARED_BJL,
                jobs: 3,
                cache: "",
                vars: &[("J", "3"), ("L", "lit")],
                site_cache: "",
            },
            Case {
                why: "jobs 0 exports no J",
                declared: &DECLARED_BJL,
                jobs: 0,
                cache: "/c",
                vars: &[("B", "/c/x"), ("L", "lit")],
                site_cache: "/c",
            },
            Case {
                why: "jobs 1 exports J",
                declared: &[("J", "{jobs}")],
                jobs: 1,
                cache: "",
                vars: &[("J", "1")],
                site_cache: "",
            },
            Case {
                why: "neither a cache nor jobs exports only the literal",
                declared: &DECLARED_BJL,
                jobs: 0,
                cache: "",
                vars: &[("L", "lit")],
                site_cache: "",
            },
            Case {
                why: "an empty template is exported",
                declared: &[("E", "")],
                jobs: 0,
                cache: "/c",
                vars: &[("E", "")],
                site_cache: "",
            },
            Case {
                why: "one unresolved placeholder withholds the whole variable",
                declared: &[("M", "{build_cache}/{jobs}")],
                jobs: 0,
                cache: "/c",
                vars: &[],
                site_cache: "",
            },
            Case {
                why: "both placeholders resolved",
                declared: &[("M", "{build_cache}/{jobs}")],
                jobs: 2,
                cache: "/c",
                vars: &[("M", "/c/2")],
                site_cache: "/c",
            },
            Case {
                why: "the cache unresolved",
                declared: &[("M", "{build_cache}/{jobs}")],
                jobs: 2,
                cache: "",
                vars: &[],
                site_cache: "",
            },
            Case {
                why: "a placeholder twice",
                declared: &[("R", "{build_cache}:{build_cache}")],
                jobs: 0,
                cache: "/c",
                vars: &[("R", "/c:/c")],
                site_cache: "/c",
            },
            Case {
                why: "doubled braces are literal braces, never a placeholder",
                declared: &[("T", "{{build_cache}}")],
                jobs: 0,
                cache: "/c",
                vars: &[("T", "{build_cache}")],
                site_cache: "",
            },
            Case {
                why: "doubled braces anywhere",
                declared: &[("T", "a}}b{{c")],
                jobs: 0,
                cache: "",
                vars: &[("T", "a}b{c")],
                site_cache: "",
            },
            Case {
                why: "variables in name order",
                declared: &[("Z", "1"), ("A", "{build_cache}")],
                jobs: 0,
                cache: "/c",
                vars: &[("A", "/c"), ("Z", "1")],
                site_cache: "/c",
            },
            Case {
                why: "nothing declared",
                declared: &[],
                jobs: 3,
                cache: "/c",
                vars: &[],
                site_cache: "",
            },
        ];
        for case in cases {
            assert_eq!(
                site_of(case.declared, case.jobs, case.cache),
                SiteEnv {
                    vars: owned(case.vars),
                    cache: case.site_cache.to_string(),
                },
                "{}",
                case.why
            );
        }
    }

    /// A `with_var` pair follows the declared variables at every site, an empty value adds
    /// nothing, and neither makes the site's cache.
    #[test]
    fn build_env_at_appends_the_with_var_pairs_after_the_declared_ones() {
        let env = BuildEnv::declared(&build_declaring(&DECLARED_BJL, 3))
            .unwrap()
            .with_var("RIGGER_RUN_BASE", "abc")
            .with_var("X", "");
        assert_eq!(
            env.at("/c"),
            SiteEnv {
                vars: owned(&[
                    ("B", "/c/x"),
                    ("J", "3"),
                    ("L", "lit"),
                    ("RIGGER_RUN_BASE", "abc"),
                ]),
                cache: "/c".to_string(),
            }
        );
        assert_eq!(
            BuildEnv::default().with_var("R", "v").at("/c"),
            SiteEnv {
                vars: owned(&[("R", "v")]),
                cache: String::new(),
            }
        );
    }

    /// Every refused `build.env` entry is refused naming the variable: a bad name, each name
    /// rigger sets itself, an unknown placeholder and a stray brace.
    #[test]
    fn build_env_declared_refuses_each_refused_declaration_naming_the_variable() {
        for row in REFUSED_DECLARATIONS {
            assert_eq!(
                BuildEnv::declared(&build_declaring(&[(row.name, row.value)], 3)),
                Err(row.message.to_string()),
                "{:?} = {:?}",
                row.name,
                row.value
            );
        }
    }
}
