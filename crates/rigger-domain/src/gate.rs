//! The gate model: a gate is a command, and the autonomy its stage or `defaults` declares says
//! whether it pauses for a person. A run never changes an autonomy. Also the gate vocabulary
//! the adapters share: names both the gate runner and the worktree reclaimer resolve through, so
//! the two can never spell them differently. The runner itself lives in the `rigger-gates-shell`
//! adapter.

/// The scratch-dir naming suffix [`ExecRunner::run`] appends to `target_dir` to derive the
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
