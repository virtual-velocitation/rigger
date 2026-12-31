//! Extract the enumerable acceptance criteria from a spec document - the
//! "Done-when" list the conductor's coverage gate checks every unit against. A
//! spec with none is not loop-ready.

/// ExtractCriteria returns the FULL text of every markdown checkbox item ("- [ ] ..."), not
/// merely its first physical line. A checkbox's text runs from its marker to the start of
/// the next checkbox item, a blank line, or a heading line, whichever comes first
/// (`criterion_block_boundary`) - continuation lines, including a nested sub-bullet, have
/// their leading indentation stripped and are joined onto the first line with single spaces
/// (spec 80's JOINING RULE). This is load-bearing: `resolve_served_criterion`
/// (src/conductor/planning.rs) canonicalizes every proposal's coverage to exactly this text, so a
/// criterion's continuation lines - most commonly an OWNS/exclusion sentence, per this
/// repo's own Done-when convention - must survive extraction whole or every downstream
/// consumer (unit titles, the grounding query, `UnitStarted.spec_criterion`, plan-critique's
/// own prompt) silently serves the truncated stub instead.
pub fn extract_criteria(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(first) = checkbox_text(lines[i]) {
            let mut joined = first.to_string();
            i += 1;
            while i < lines.len() && !criterion_block_boundary(lines[i]) {
                joined.push(' ');
                joined.push_str(lines[i].trim());
                i += 1;
            }
            out.push(joined);
        } else {
            i += 1;
        }
    }
    out
}

/// True when `line` ends an open checkbox item's text under [`extract_criteria`]'s JOINING
/// RULE (spec 80): the start of the next checkbox item, a blank line, or a heading line.
/// Any other line - indented or not, including a nested sub-bullet - is a continuation.
fn criterion_block_boundary(line: &str) -> bool {
    line.trim().is_empty() || heading_level(line).is_some() || checkbox_text(line).is_some()
}

/// Each checkbox item's FIRST PHYSICAL LINE ONLY - [`extract_criteria`]'s pre-spec-80
/// reading, kept as its own helper so [`spec_shape_advisories`] can go on scanning exactly
/// the text a planner verbatim-copies a criterion LABEL from. [`extract_criteria`]'s full
/// text (spec 80's JOINING RULE) is real, load-bearing content for its actual consumers
/// (`resolve_served_criterion` et al.) but is the wrong input for a SHAPE lint calibrated
/// against `MAX_CRITERION_LEN` and clause-coordinator counts on committed spec prose - an
/// OWNS/exclusion sentence on a continuation line routinely crosses the length threshold or
/// adds a `"; "` coordinator, which is genuine required content, not a bundling/copyability
/// defect.
fn checkbox_opening_lines(text: &str) -> Vec<&str> {
    text.lines().filter_map(checkbox_text).collect()
}

/// The files a spec's `text` names, as `(paths, present_only)`: the repo-relative, path-like
/// tokens (e.g. `src/main.rs`, `crates/foo/src/bar.rs`), and the weaker names a caller counts
/// only where its base holds them - a bare file name with an extension (`Cargo.toml`, which can
/// only be a file at the repository root) and a link target relative to the spec's own folder
/// (`../docs/a.md`, listed without its leading `../`). A run entry checks
/// them against its base ref and refuses an obviously-wrong base before it parks its first unit
/// (spec 18, spec 209). A citation's anchor (`src/x.rs:12`, `src/x.rs:10-20`, `src/x.rs::item`)
/// is dropped, so the citation names its file. Deliberately conservative: a token is a path ONLY
/// when it looks unmistakably like a relative file path (see [`looks_like_repo_path`]), so
/// ordinary prose ("and/or"), option flags (`--base`), type names (`Type::Name`), version numbers
/// (`0.1.0`), and URLs are never mistaken for one. This asymmetry is intentional - a missed path
/// only weakens the wrong-base signal, but a spurious one could refuse a run on a CORRECT base,
/// which the spec forbids. The weaker names are never counted absent, since prose is full of
/// bare names (`events.db`) and a relative target's folder is not read. A file is
/// found wherever it stands inside a word, since Markdown joins it to other text (bold, a link's
/// target, a code span's possessive): a word is cut at every character no name holds (see
/// [`in_a_name_run`]), and from its `://` on it is a URL, read for nothing. The text joined after
/// a glob, a placeholder or a brace list opened inside a path (`crates/<x>-git/src/a.rs`) is the
/// tail of a template and no path (see [`opens_a_template`]). Each list preserves first-seen order
/// and is de-duplicated (an ordered `Vec`, no `HashSet`, so it stays deterministic).
pub fn path_tokens(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut paths, mut present_only) = (Vec::new(), Vec::new());
    for word in text.split_whitespace() {
        let before_url = word.split("://").next().unwrap_or_default();
        let mut in_template = false;
        for piece in before_url.split_inclusive(|c| !in_a_name_run(c)) {
            let run = piece.trim_end_matches(|c| !in_a_name_run(c));
            let is_tail = in_template;
            in_template = opens_a_template(run, piece)
                || (in_template && piece.ends_with(['*', '<', '>', '{', '}', ',']));
            if is_tail {
                continue;
            }
            // A trailing sentence period and Markdown's `_` emphasis are dropped;
            // a leading `_` goes only with a trailing one, so `_periphery.rs` keeps its own.
            let cited = without_anchor(run);
            let mut tok = cited.trim_end_matches(['.', '_']);
            if cited.trim_end_matches('.').ends_with('_') {
                tok = tok.trim_start_matches('_');
            }
            let tok = tok.trim_start_matches("./");
            let target = tok.trim_start_matches("../");
            let is_path = looks_like_repo_path(target);
            let list = if is_path && target == tok {
                &mut paths
            } else if is_path || looks_like_file_name(target) {
                &mut present_only
            } else {
                continue;
            };
            if !list.iter().any(|p| p == target) {
                list.push(target.to_string());
            }
        }
    }
    (paths, present_only)
}

/// `cited` without its citation's anchor: whatever follows the first `:` or `#`, looser than the
/// graph's line-span and node-id cuts, so a malformed anchor still leaves its file.
fn without_anchor(cited: &str) -> &str {
    cited.split([':', '#']).next().unwrap_or_default()
}

/// Whether `path` goes down from the project's root by names alone: no empty segment, so it is not
/// rooted and ends in no `/`, and no `.` or `..`.
fn goes_down_by_names(path: &str) -> bool {
    path.split('/').all(|seg| !matches!(seg, "" | "." | ".."))
}

/// The file extensions that make a dotted term a PATH (`ingest.rs`) rather than a member access
/// (`store.open`).
const FILE_EXTENSIONS: &[&str] = &[
    "rs", "md", "toml", "yml", "yaml", "json", "sh", "py", "ts", "js", "txt", "lock", "html",
    "css", "db",
];

/// A term reads as a file path when it has a `/`, starts with `.` (`.gitignore`) or ends in a
/// known file extension. A term of a criterion grounds only when the tree holds that file; the
/// files a planner names for a unit are read by the same shape, held or not ([`named_file`]).
pub fn is_path(term: &str) -> bool {
    term.contains('/')
        || term.starts_with('.')
        || term
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && FILE_EXTENSIONS.contains(&ext))
}

/// The file a code `span` names as a path from the project's root, held by a tree or not, or
/// `None` when it names none: a span that does not read as a path ([`is_path`]), one of several
/// words, a call, a glob or a placeholder, a path ending in `/`, an absolute one, one holding `..`,
/// one whose last name has no letter or digit (`...`) and a bare extension (`.rs`). A citation's
/// anchor is dropped ([`without_anchor`]), and so is a leading `./`. Looser than [`path_tokens`],
/// which refuses `.gitignore` and a name with no extension: a planner names those as files.
pub fn named_file(span: &str) -> Option<String> {
    let path = without_anchor(span).trim_start_matches("./");
    let is_no_name = |c: char| c.is_whitespace() || "*?<>{}(".contains(c);
    let is_extension = |dotted: &str| FILE_EXTENSIONS.contains(&dotted);
    let is_file = is_path(path)
        && goes_down_by_names(path)
        && !path.contains(is_no_name)
        && (path.rsplit('/').next()).is_some_and(|name| name.contains(char::is_alphanumeric))
        && !path.strip_prefix('.').is_some_and(is_extension);
    is_file.then(|| path.to_string())
}

/// Whether `c` stays inside the run of text [`path_tokens`] reads as one name: a letter or digit,
/// a path's own punctuation, an anchor's `:`, and the marks of a variable, a package scope, an
/// escape or an encoding (`$@+\%`), kept so that such a run is refused whole instead of read in
/// part.
fn in_a_name_run(c: char) -> bool {
    c.is_alphanumeric() || "._-/:$@+\\%".contains(c)
}

/// Whether `piece`, a name `run` and the mark that ends it, opens a glob, a placeholder or a brace
/// list inside a path: the run holds a folder and stops where more of a name must follow
/// (`crates/rigger-*`, `crates/<`, `src/{`). A mark after a whole name is Markdown's emphasis.
fn opens_a_template(run: &str, piece: &str) -> bool {
    run.trim_start_matches('/').contains('/')
        && run.ends_with(['/', '-', '_'])
        && piece.ends_with(['*', '<', '{'])
}

/// Whether `tok` looks unmistakably like a repo-relative file path: a path separator (`/`),
/// no empty, `.`, or `..` segment (so not a rooted path), only path-safe segments, and a final
/// segment that [`looks_like_file_name`]. This is the conservative predicate that keeps
/// [`path_tokens`]' paths free of false positives.
fn looks_like_repo_path(tok: &str) -> bool {
    tok.contains('/')
        && goes_down_by_names(tok)
        && tok.split('/').all(path_safe)
        && tok.rsplit('/').next().is_some_and(looks_like_file_name)
}

/// Whether `name` is a path-safe file name carrying a plausible extension (`name.ext`, where
/// `ext` is 1-10 characters, alphanumeric, and begins with a letter - so a numeric tail like
/// `1.2.3` is not read as an extension).
fn looks_like_file_name(name: &str) -> bool {
    path_safe(name)
        && name.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty()
                && (1..=10).contains(&ext.len())
                && ext.starts_with(|c: char| c.is_ascii_alphabetic())
                && ext.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

/// Whether `seg` holds only path-safe characters (`[A-Za-z0-9._-]`).
fn path_safe(seg: &str) -> bool {
    seg.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn checkbox_text(line: &str) -> Option<&str> {
    let rest = line.trim_start();
    let rest = rest.strip_prefix('-').or_else(|| rest.strip_prefix('*'))?;
    let rest = rest.trim_start().strip_prefix('[')?;
    let mark = rest.chars().next()?;
    if !matches!(mark, ' ' | 'x' | 'X') {
        return None;
    }
    let rest = rest[mark.len_utf8()..].strip_prefix(']')?.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

/// The single recommendation every spec-shape advisory ends with: keep each Done-when
/// criterion to ONE observable behavior, and move type shapes / structural detail into a
/// non-criteria Notes section. A criterion that packs several behaviors, hides a
/// sub-criterion in an indented bullet, or runs long is exactly the shape a planner
/// paraphrases or truncates when told to copy it verbatim, which then fails the
/// baseline-id match the conductor reconciles proposals against.
pub const SHAPE_RECOMMENDATION: &str =
    "one observable behavior per criterion; put type shapes and detail in a non-criteria \
     Notes section";

/// A criterion longer than this many characters is flagged `over-long`: a verbatim
/// planner copy of a criterion this long is unreliable (it paraphrases or truncates).
const MAX_CRITERION_LEN: usize = 240;

/// Which spec-shape rule an advisory fired on. The lint is ADVISORY only - it never
/// hard-fails - so a heuristic false negative just misses a warning, and the rules are
/// deliberately biased against false positives (a clean single-behavior spec stays
/// silent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeRule {
    /// A checkbox that packs more than one observable behavior.
    MultiBehavior,
    /// A plain indented bullet under a checkbox that reads as a separate criterion.
    SubBulletAsUnit,
    /// A criterion long enough that a verbatim planner copy is unreliable.
    OverLong,
}

impl ShapeRule {
    /// The stable rule name that appears in the advisory (and that callers grep for).
    pub fn name(self) -> &'static str {
        match self {
            ShapeRule::MultiBehavior => "multi-behavior",
            ShapeRule::SubBulletAsUnit => "sub-bullet-as-unit",
            ShapeRule::OverLong => "over-long",
        }
    }
}

/// One heuristic spec-shape advisory: which rule fired, the 1-based criterion it fired
/// on, and a short human reason. Rendered (Display) as
/// `<rule>: criterion <n>: <detail>. Recommendation: <SHAPE_RECOMMENDATION>.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeAdvisory {
    pub rule: ShapeRule,
    pub criterion: usize,
    pub detail: String,
}

impl std::fmt::Display for ShapeAdvisory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: criterion {}: {}. Recommendation: {}.",
            self.rule.name(),
            self.criterion,
            self.detail,
            SHAPE_RECOMMENDATION
        )
    }
}

/// Heuristic spec-shape advisories over a spec document's Done-when criteria - warnings
/// only, NEVER a hard failure (a heuristic must not block a run). Flags three shapes that
/// a planner paraphrases or truncates when told to copy a criterion verbatim:
///   - `multi-behavior`: a checkbox that packs several observable behaviors;
///   - `sub-bullet-as-unit`: a plain indented bullet under a checkbox that reads as its
///     own criterion;
///   - `over-long`: a criterion long enough that a verbatim copy is unreliable.
///
/// Deliberately biased against FALSE POSITIVES so a clean single-behavior spec stays
/// silent: false negatives (an unusual shape it misses) are acceptable. Advisories are
/// returned in document order, grouped by criterion then by rule. Uses
/// [`checkbox_opening_lines`] (not [`extract_criteria`]'s full JOINING-RULE text) for the
/// criterion list - see that function's own doc for why - so indices align with it, not
/// with `extract_criteria`.
pub fn spec_shape_advisories(text: &str) -> Vec<ShapeAdvisory> {
    let criteria = checkbox_opening_lines(text);
    let sub_bullets = sub_bullet_criteria(text);
    let mut out = Vec::new();
    for (i, &criterion) in criteria.iter().enumerate() {
        let n = i + 1;
        if let Some(count) = multi_behavior_coordinators(criterion) {
            out.push(ShapeAdvisory {
                rule: ShapeRule::MultiBehavior,
                criterion: n,
                detail: format!(
                    "packs multiple observable behaviors ({count} clause coordinators)"
                ),
            });
        }
        if let Some(bullet) = sub_bullets.get(&n) {
            out.push(ShapeAdvisory {
                rule: ShapeRule::SubBulletAsUnit,
                criterion: n,
                detail: format!(
                    "an indented sub-bullet reads as a separate criterion (\"{bullet}\")"
                ),
            });
        }
        let len = criterion.chars().count();
        if len > MAX_CRITERION_LEN {
            out.push(ShapeAdvisory {
                rule: ShapeRule::OverLong,
                criterion: n,
                detail: format!(
                    "is {len} characters; a verbatim planner copy of a criterion this long is unreliable"
                ),
            });
        }
    }
    out
}

/// The number of clause coordinators in a criterion when there are ENOUGH to flag it
/// `multi-behavior` (>= 2), else `None`. A coordinator is a comma- or semicolon-joined
/// clause separator - `", and "`, `", then "`, or `"; "` (case-insensitive). One
/// coordinator is often a noun pair, an Oxford list, or a single qualifying clause, so
/// the threshold is TWO independent separators: that reliably marks several observable
/// behaviors stacked in one checkbox while keeping the lint silent on a clean
/// single-behavior criterion (the false positive the Unit-4 criterion forbids).
fn multi_behavior_coordinators(criterion: &str) -> Option<usize> {
    let lower = criterion.to_lowercase();
    let count = [", and ", ", then ", "; "]
        .iter()
        .map(|sep| lower.matches(sep).count())
        .sum::<usize>();
    (count >= 2).then_some(count)
}

/// Map from 1-based criterion index to the text of the FIRST plain indented bullet found
/// directly under that checkbox - a bullet that reads as a separate criterion hidden
/// inside one. A checkbox with none is absent from the map; only the first sub-bullet per
/// checkbox is reported (one advisory per criterion makes the point). A NESTED checkbox
/// is not a sub-bullet: it is its own criterion (`extract_criteria` counts it), so it
/// opens a new scope rather than flagging its parent. Indices align with
/// [`extract_criteria`] because both recognize a checkbox with the same [`checkbox_text`].
/// Built on [`line_criterion`]'s block-boundary walk for which criterion a line falls
/// under, PLUS this function's own layered indentation comparison (a candidate bullet's
/// indent against its owning checkbox's own indent, tracked here) to tell a genuinely
/// NESTED sub-bullet apart from a same-or-lesser-indent line that merely sits inside the
/// criterion's full text block. These are deliberately two different questions -
/// `line_criterion` (shared with [`criterion_blocks`]) answers "is this line part of the
/// criterion's text at all", indent-agnostic per spec 80's JOINING RULE; only THIS function
/// additionally asks "is it nested under the checkbox", which does depend on indent - so
/// the indent comparison lives here, not in the shared walk.
fn sub_bullet_criteria(text: &str) -> std::collections::BTreeMap<usize, String> {
    let owners = line_criterion(text);
    let mut checkbox_indent: std::collections::BTreeMap<usize, usize> =
        std::collections::BTreeMap::new();
    let mut out = std::collections::BTreeMap::new();
    for (line, owner) in text.lines().zip(owners) {
        let Some(idx) = owner else { continue };
        let indent = line.len() - line.trim_start().len();
        if checkbox_text(line).is_some() {
            // The checkbox's own line (or a nested checkbox, which owns itself) - not a
            // sub-bullet under a parent. Record its indent so later lines under this idx
            // can be compared against it.
            checkbox_indent.entry(idx).or_insert(indent);
            continue;
        }
        let Some(&cb_indent) = checkbox_indent.get(&idx) else {
            continue;
        };
        if indent <= cb_indent {
            // Same margin as the checkbox, or less: part of the criterion's full text
            // block (line_criterion already counted it), but not NESTED under it.
            continue;
        }
        if let Some(bullet) = plain_bullet_text(line.trim_start()) {
            out.entry(idx).or_insert(bullet);
        }
    }
    out
}

/// The text of a plain markdown bullet (`- ` or `* `), leading marker stripped and
/// truncated for a message, or `None` when `trimmed` is not a plain bullet. Callers pass
/// a line already known not to be a checkbox, so no checkbox re-check is needed.
fn plain_bullet_text(trimmed: &str) -> Option<String> {
    let body = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?
        .trim();
    Some(truncate_for_message(body))
}

/// Truncate a message fragment to a readable length, appending `...` when clipped. Uses a
/// char boundary so multi-byte text is never split mid-codepoint.
fn truncate_for_message(s: &str) -> String {
    const MAX: usize = 60;
    if s.chars().count() <= MAX {
        s.to_string()
    } else {
        let head: String = s.chars().take(MAX).collect();
        format!("{head}...")
    }
}

// ---------------------------------------------------------------------------------------
// Spec 66 (unit c3): the mechanical subset of the planning-field-guide recipe as a lint -
// ownership (F1), open dispositions (F4), and hygiene (the diff gate's em-dash rule) - the
// three classes `spec_shape_advisories` above does NOT cover. These reuse the SAME parsing
// primitives (`extract_criteria`, `checkbox_text`) rather than a second parser, and
// [`spec_lint_advisories`] is the ONE combined surface `cmd_validate` calls for the full
// pre-launch lint (see decision d-u66c3-lint-mechanism).
// ---------------------------------------------------------------------------------------

/// One discipline advisory from the mechanical spec lint: which field-guide class it maps
/// to (`"F1 ownership"`, `"F4 disposition"`, `"F10 landing-order circularity"`, `"F11
/// undecided removal"`, or `"hygiene"` for the diff gate's em-dash rule, which has no
/// catalog entry of its own), the 1-based Done-when criterion it is
/// tied to (`None` when the offending text sits outside any checkbox - Design prose,
/// Global constraints, or Notes), and a human detail. Advisory only: `rigger validate`
/// never fails on one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintAdvisory {
    pub class: &'static str,
    pub criterion: Option<usize>,
    pub detail: String,
}

impl std::fmt::Display for LintAdvisory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.criterion {
            Some(n) => write!(f, "{} (criterion {n}): {}", self.class, self.detail),
            None => write!(f, "{}: {}", self.class, self.detail),
        }
    }
}

/// F1 ownership (`docs/handbook/planning-field-guide.md`): the #1 recurring plan-critique
/// killer is a criterion whose concern is silently claimed by two units, because neither
/// carries an ownership sentence a reviewer (or a planner copying criteria verbatim) can
/// check against its neighbors. At three-plus Done-when criteria, a checkbox carrying
/// neither "OWNS" nor "owner" is flagged a twin-risk. Silent below three criteria: an
/// ownership collision needs at least two OTHER criteria to collide with. Scans each
/// criterion's FULL block via [`criterion_blocks`], kept in lockstep with
/// [`extract_criteria`]'s own JOINING RULE (round 1's regression: an earlier,
/// independently-derived block walk here disagreed with it on two real input shapes - a
/// same-indent continuation carrying an OWNS sentence, and prose reattached across a blank
/// line - see [`line_criterion`]'s doc) - so an OWNS sentence anywhere in the criterion's
/// real, load-bearing text, including a wrapped continuation line (this repo's own
/// standard Done-when convention), is found.
pub fn ownership_advisories(text: &str) -> Vec<LintAdvisory> {
    let criteria = extract_criteria(text);
    if criteria.len() < 3 {
        return Vec::new();
    }
    let blocks = criterion_blocks(text);
    (1..=criteria.len())
        .filter(|i| !blocks.get(i).is_some_and(|b| carries_owner_sentence(b)))
        .map(|i| LintAdvisory {
            class: "F1 ownership",
            criterion: Some(i),
            detail: "no OWNS/owner sentence; among three-plus criteria this is a twin-risk \
                     - a reviewer cannot tell this concern is not already claimed by a \
                     neighbor"
                .to_string(),
        })
        .collect()
}

/// Map from 1-based criterion index to the FULL text of that criterion's block - the
/// checkbox's own text plus every line inside its block ([`line_criterion`]'s boundary,
/// the SAME JOINING RULE [`extract_criteria`] uses), joined with spaces the same way
/// `extract_criteria` joins them, so the two agree: `criterion_blocks(text)[&i]` is
/// `extract_criteria(text)[i - 1]` for every well-formed criterion. This recovers text
/// that sits on a wrapped continuation line or a sub-bullet, so a check like
/// [`carries_owner_sentence`] sees the whole criterion, not just its checkbox's own line.
fn criterion_blocks(text: &str) -> std::collections::BTreeMap<usize, String> {
    let owners = line_criterion(text);
    let mut out: std::collections::BTreeMap<usize, String> = std::collections::BTreeMap::new();
    for (line, owner) in text.lines().zip(owners) {
        let Some(idx) = owner else { continue };
        let body = checkbox_text(line).unwrap_or_else(|| line.trim());
        let entry = out.entry(idx).or_default();
        if !entry.is_empty() {
            entry.push(' ');
        }
        entry.push_str(body);
    }
    out
}

fn carries_owner_sentence(criterion: &str) -> bool {
    let lower = criterion.to_lowercase();
    find_word_across_hyphen(&lower, "owns").is_some() || affirmative_owner_occurs(&lower)
}

/// True when `lower` (already lowercased) contains a standalone "owner" occurrence that is
/// NOT the "owner" consumed by a "no owner" denial phrase elsewhere in the block. Round-4's
/// `denies_ownership` vetoed the WHOLE block the instant any of "no owner"/"ownerless"/"not
/// owned" appeared anywhere in it, even when a genuine, unrelated "OWNS"/"owner" sentence
/// sat elsewhere in the same block - exactly this unit's own governing spec (specs/66's
/// criterion 3 affirmatively OWNS its lint surface while separately describing "an
/// ownerless criterion" as fixture prose for the test it specifies). An affirmative match
/// anywhere in the block must win; only the SPECIFIC "owner" word a "no owner" phrase
/// consumes is excluded, never the block as a whole. "ownerless" and "not owned" need no
/// equivalent exclusion bookkeeping: neither ever produces a standalone "owner" match in
/// the first place ("ownerless" fuses "owner" straight into "less" with no boundary between
/// them, and "owned" is simply a different word from "owner"), so a block whose only owner
/// mention is one of those two phrases already fails this scan with no special-casing.
/// Matched with [`find_word_across_hyphen`] (not [`find_word`]) so a legitimate hyphenated
/// compound like "co-owner" still registers as a real ownership claim - the hyphen as
/// word-forming rule exists for phrase-boundary hedges like "self-worth considering", not
/// for a compound ownership noun.
fn affirmative_owner_occurs(lower: &str) -> bool {
    let denied = denied_owner_positions(lower);
    let mut start = 0;
    while let Some(rel) = find_word_across_hyphen(&lower[start..], "owner") {
        let pos = start + rel;
        if !denied.contains(&pos) {
            return true;
        }
        start = pos + "owner".len();
    }
    false
}

/// Byte positions, within `lower`, of the "owner" word that belongs to a "no owner" denial
/// phrase - excluded from [`affirmative_owner_occurs`]'s count so the denial suppresses
/// only the occurrence it actually consumes, not every "owner" in the block.
fn denied_owner_positions(lower: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(rel) = find_word_across_hyphen(&lower[start..], "no owner") {
        let pos = start + rel;
        out.push(pos + "no ".len());
        start = pos + "no owner".len();
    }
    out
}

/// F4 open dispositions (`docs/handbook/planning-field-guide.md`): "removed" and "ignored"
/// are different verdicts on the same files, and an unresolved disposition left in prose
/// is a rejection loop waiting to happen - the implementer picks one reading, a reviewer
/// picks the other. The countermeasure is grepping a draft for its own draft-smell
/// phrases; this lint runs that grep mechanically for the three the field guide names:
/// "worth considering", "either ... or", and "could instead". Scanned in PROSE only: the
/// `## Notes` section (and any deeper subsection under it) is the spec's explicit-deferral
/// home, so a hit there is exempt; a fenced code block, a backtick-quoted inline code span,
/// or a double-quoted span (the field guide's own convention for NAMING these exact
/// phrases, e.g. this spec's own Design bullet) can carry any of these words as literal
/// quoted text, so all three are excluded too, through the one masker
/// [`strip_inline_code`]: backtick spans pair by backtick run, as Markdown delimits a code
/// span, so a double-backtick span blanks as one span, prose between two code spans is
/// linted, and a run that no later run of its length closes blanks to the paragraph end;
/// quoted text blanks from the first quote mark through the last, or to the paragraph end
/// on an odd count, so quoted text can never false-positive.
pub fn disposition_advisories(text: &str) -> Vec<LintAdvisory> {
    let notes = section_lines(text, &["notes"]);
    let fenced = fenced_code_lines(text);
    let owners = line_criterion(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    // Scan LOGICAL PARAGRAPHS, not physical lines: this repo hard-wraps prose, so a
    // hedge split across a wrap ("either X\nor Y") is one sentence to a reader and must
    // be one haystack to the lint (the same block-join reasoning `criterion_blocks`
    // applies for F1). A paragraph is a maximal run of unmasked, non-empty lines whose
    // continuations do not START a new structural element (bullet, heading, table row,
    // fence); paragraphs are DISJOINT, so a hedge is reported exactly once, attributed
    // to the paragraph's first line's criterion owner.
    let mut i = 0;
    while i < lines.len() {
        if notes[i] || fenced[i] || lines[i].trim().is_empty() {
            i += 1;
            continue;
        }
        let start = i;
        // Join the paragraph's RAW lines first, then mask inline-code/quoted spans ONCE
        // over the whole joined string. Masking per physical line (as an earlier version
        // did) resets the open-delimiter state at every line boundary, so a double-quoted
        // or backtick span whose close falls on a hard-wrapped continuation line loses its
        // exemption partway through - see disposition_check_ignores_a_double_quoted_span_
        // that_crosses_a_line_wrap. Masking after the join keeps the span state continuous
        // across the whole paragraph, matching the join's own stated purpose (a hedge split
        // across a wrap is one sentence and must be one haystack) for the exemption too.
        let mut raw = String::from(lines[i]);
        i += 1;
        while i < lines.len()
            && !notes[i]
            && !fenced[i]
            && !lines[i].trim().is_empty()
            && !starts_new_element(lines[i])
        {
            raw.push(' ');
            raw.push_str(lines[i]);
            i += 1;
        }
        let joined = strip_inline_code(&raw);
        if let Some(phrase) = disposition_smell(&joined) {
            out.push(LintAdvisory {
                class: "F4 disposition",
                criterion: owners[start],
                detail: format!(
                    "open disposition (\"{phrase}\") outside Notes; decide it in Design or \
                     move it to Notes as an explicit deferral"
                ),
            });
        }
    }
    out
}

/// True when `line` begins a NEW structural element rather than continuing the previous
/// line's hard-wrapped sentence: a bullet (`- ` / `* `), a checkbox item, a heading, a
/// table row, or a fence opener. The paragraph joiner in [`disposition_advisories`]
/// breaks on these so two adjacent bullets never merge into one false haystack.
fn starts_new_element(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with('#')
        || t.starts_with('|')
        || t.starts_with("```")
}

/// The first draft-smell phrase `prose` contains, case-insensitively, or `None`.
fn disposition_smell(prose: &str) -> Option<&'static str> {
    let lower = prose.to_lowercase();
    if find_word(&lower, "worth considering").is_some() {
        return Some("worth considering");
    }
    if lower.contains("could instead") {
        return Some("could instead");
    }
    if either_or_hedge(&lower) {
        return Some("either ... or");
    }
    None
}

/// True when `lower` (already lowercased) contains a genuine, unresolved "either ... or"
/// hedge: a standalone "either" paired with a standalone "or" IN THE SAME CLAUSE (see
/// [`clause_end`]) that is not a decided-disposition sentence (see
/// [`is_decided_disposition`]). Both halves are matched as a STANDALONE word ([`find_word`]),
/// never a bare substring: "either" is itself a substring of "neither" (a "neither ... or"
/// sentence must never be misread as this pairing), and "or" is itself a substring of
/// ordinary words like "original", "order", or "orphan".
///
/// Scans every standalone "either" on the line, not only the first: "either" also has an
/// ordinary, non-disjunctive sense ("one of the two", e.g. specs/68's own "cannot bypass
/// either surface"), and stopping at the first occurrence would let that earlier,
/// non-disjunctive use shadow a real disjunction later on the same line - or, before the
/// per-clause bound below existed, wrongly pair with a faraway, unrelated standalone "or" in
/// a LATER clause (specs/68 criterion 1's "cannot bypass either surface; ... installs,
/// replaces, or modifies ..." - a live false-fire this exact shape produced,
/// `adj-u66c3-r5-reject-selfclean-live-violation`'s remedy plus a corpus-wide sweep found).
fn either_or_hedge(lower: &str) -> bool {
    let mut start = 0;
    while let Some(rel) = find_word(&lower[start..], "either") {
        let pos = start + rel;
        let clause = &lower[pos..clause_end(lower, pos)];
        if find_word(clause, "or").is_some() && !is_decided_disposition(lower, pos) {
            return true;
        }
        start = pos + "either".len();
    }
    false
}

/// The byte position, within `lower`, of the end of the grammatical clause that starts at
/// `from` - the next `.` or `;` after `from`, or `lower.len()` when neither appears. Bounds
/// the "either ... or" pairing search to ONE clause, the field guide's own countermeasure
/// describing a single disjunctive clause, not any two occurrences of the words anywhere on
/// a physical line regardless of how many unrelated sentences separate them.
fn clause_end(lower: &str, from: usize) -> usize {
    lower[from..]
        .find(['.', ';'])
        .map_or(lower.len(), |rel| from + rel)
}

/// True when the nearest word before the "either" match at `either_pos` (byte offset
/// into `lower`) is an unnegated "satisfied" - the field guide's own decided-disposition
/// idiom. "Satisfied either by A or by B" names two concrete, already-accepted satisfaction
/// paths (e.g. specs/68's Global constraints and every Done-when criterion: "each may be
/// satisfied either by fresh implementation or by independently re-verifying
/// already-integrated code ..., evidence bar = ..."); unlike a bare hedge ("Either the
/// daemon retries or it escalates"), it never poses an unresolved question about which
/// outcome occurs - both named paths are decided-acceptable. Round 5's REJECT
/// (`adj-u66c3-r5-reject-selfclean-live-violation`) found `disposition_smell` false-firing
/// on exactly this idiom, 5 times, on real committed spec prose.
///
/// The match is TOKEN-BASED, generalizing the round-6 rejects instead of patching a
/// seventh literal: the nearest WORD before "either" - punctuation between them ignored,
/// so the comma-separated form "satisfied, either by A or by B" reads as the same decided
/// idiom - must be "satisfied" exactly (a fused negation like "unsatisfied" is a
/// different token and stays an open hedge). NEGATION SCOPE: a negator among the two
/// tokens before "satisfied" ("not satisfied either", "not yet satisfied either")
/// cancels the exemption - an explicitly negated satisfaction is an OPEN question, the
/// exact opposite of a decided one.
fn is_decided_disposition(lower: &str, either_pos: usize) -> bool {
    let words = trailing_words(lower, either_pos, 3);
    if words.first() != Some(&"satisfied") {
        return false;
    }
    const NEGATORS: [&str; 6] = ["not", "never", "cannot", "no", "neither", "nor"];
    !words[1..].iter().any(|w| NEGATORS.contains(w))
}

/// The last `n` whole words (alphanumeric/hyphen runs) of `lower[..pos]`, nearest first.
/// The token walk behind [`is_decided_disposition`]: punctuation and whitespace between
/// words carry no meaning here, only the words themselves and their order.
fn trailing_words(lower: &str, pos: usize, n: usize) -> Vec<&str> {
    lower[..pos]
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
        .rev()
        .take(n)
        .collect()
}

/// The byte position of `word` as a STANDALONE word inside `haystack` (a character that is
/// neither alphanumeric nor a hyphen, or absent, on both sides), or `None`. Guards a plain
/// substring search from matching a fragment of a larger word - e.g. "either" inside
/// "neither", or "worth" as the tail of the hyphenated compound "self-worth". A hyphen
/// counts as WORD-FORMING (not a boundary) so a hyphenated compound is treated as one
/// token, the same way a reader parses it - otherwise "self-worth considering" would
/// misread its trailing "worth" as the standalone word this function exists to isolate.
fn find_word(haystack: &str, word: &str) -> Option<usize> {
    find_word_boundary(haystack, word, true)
}

/// Same search as [`find_word`], but a hyphen counts as a plain BOUNDARY, not a
/// word-forming character - so a legitimate hyphenated compound like "co-owner" splits
/// into separate tokens, letting a real ownership claim buried in it still match. Used
/// only where the hyphen-word-forming rule would wrongly hide a genuine standalone word
/// (owner/owns matching); [`find_word`]'s hyphen-word-forming rule exists for
/// phrase-boundary hedges like "self-worth considering", a different concern.
fn find_word_across_hyphen(haystack: &str, word: &str) -> Option<usize> {
    find_word_boundary(haystack, word, false)
}

/// Shared word-boundary walker behind [`find_word`] and [`find_word_across_hyphen`] - the
/// one substring-with-boundary-check algorithm in this file, parameterized on whether a
/// hyphen counts as word-forming rather than duplicated per caller.
fn find_word_boundary(haystack: &str, word: &str, hyphen_is_word_char: bool) -> Option<usize> {
    let is_word_char = |c: char| c.is_alphanumeric() || (hyphen_is_word_char && c == '-');
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(word) {
        let pos = start + rel;
        let before_ok = haystack[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !is_word_char(c));
        let after_ok = haystack[pos + word.len()..]
            .chars()
            .next()
            .is_none_or(|c| !is_word_char(c));
        if before_ok && after_ok {
            return Some(pos);
        }
        start = pos + word.len();
    }
    None
}

/// Hygiene: a U+2014 em dash anywhere in the document - inside a criterion, Design prose,
/// or Notes alike, with NO exemption - is flagged now rather than discovered only when the
/// diff gate rejects the committed spec later (`.rigger/workflow.yml`'s em-dash check).
pub fn hygiene_advisories(text: &str) -> Vec<LintAdvisory> {
    let owners = line_criterion(text);
    text.lines()
        .enumerate()
        .filter(|(_, line)| line.contains('\u{2014}'))
        .map(|(i, _)| LintAdvisory {
            class: "hygiene",
            criterion: owners[i],
            detail: "contains a U+2014 em dash; the diff gate rejects it - use a hyphen or \
                     rewrite the sentence"
                .to_string(),
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// Spec 112 (THE VALIDATE TELLS): the two spec-preflight defect classes findable from the
// spec text alone - F10 landing-order circularity (two criteria asserting a measure over one
// surface) and F11 undecided removal (an identity claim with no comparison surface, or with
// no removal corner decided in Design or Notes). Each tell reads a criterion's sentences
// ([`criterion_sentences`]) and matches its words whole-word and case-insensitively through
// [`find_word`] on the sentence [`strip_inline_code`] masked.
// ---------------------------------------------------------------------------------------

/// A sentence carrying one of these asserts a measured property of the surface it names.
const MEASURE_WORDS: [&str; 8] = [
    "exactly",
    "zero",
    "at most",
    "no more than",
    "reads no",
    "costs",
    "materializes",
    "appends",
];

/// A sentence carrying one of these claims an identity between two things.
const IDENTITY_WORDS: [&str; 5] = [
    "identical",
    "byte-identical",
    "equal to",
    "equals",
    "the same as",
];

/// A sentence carrying one of these names the surface an identity claim is compared on.
const COMPARISON_SURFACE_WORDS: [&str; 6] = [
    "projection",
    "wire form",
    "compared on",
    "comparison surface",
    "bytes of",
    "ordered by",
];

/// A Design or Notes line carrying one of these decides a removal corner.
const REMOVAL_WORDS: [&str; 8] = [
    "drop",
    "drops",
    "dropped",
    "removed",
    "removal",
    "absent",
    "deleted",
    "no longer",
];

/// The class label the twin measured surface tell reports under.
const F10_LANDING_ORDER: &str = "F10 landing-order circularity";
/// The class label both identity-claim tells report under.
const F11_UNDECIDED_REMOVAL: &str = "F11 undecided removal";

/// Whether `lower` (already lowercased) carries any word of `list` as a standalone word
/// ([`find_word`]).
fn carries_any(lower: &str, list: &[&str]) -> bool {
    list.iter().any(|w| find_word(lower, w).is_some())
}

/// One sentence of a criterion: its raw text, whose backtick spans ([`code_spans`]) name the
/// surfaces it measures, and `words`, that text masked by [`strip_inline_code`] and
/// lowercased - the haystack every word list of the tells matches on through
/// [`carries_any`].
struct Sentence {
    raw: String,
    words: String,
}

/// Each criterion's sentences, numbered as [`criterion_blocks`] numbers the criteria: a
/// sentence is the text between `. ` boundaries of the criterion's full block.
fn criterion_sentences(text: &str) -> Vec<(usize, Vec<Sentence>)> {
    criterion_blocks(text)
        .into_iter()
        .map(|(n, block)| {
            let sentences = block
                .split(". ")
                .map(|raw| Sentence {
                    words: strip_inline_code(raw).to_lowercase(),
                    raw: raw.to_string(),
                })
                .collect();
            (n, sentences)
        })
        .collect()
}

/// F10 twin measured surface: criteria `i < j` each hold a sentence carrying the same
/// backtick span and a [`MEASURE_WORDS`] word, so whichever lands first is asserted over a
/// surface the other changes. One advisory per pair and shared span, on criterion `j`,
/// naming criterion `i` and the span; pairs run in criterion order and spans in byte order.
fn twin_surface_advisories(text: &str) -> Vec<LintAdvisory> {
    let measured: Vec<(usize, std::collections::BTreeSet<String>)> = criterion_sentences(text)
        .into_iter()
        .map(|(n, sentences)| {
            let spans = sentences
                .iter()
                .filter(|s| carries_any(&s.words, &MEASURE_WORDS))
                .flat_map(|s| code_spans(&s.raw))
                .collect();
            (n, spans)
        })
        .collect();
    let mut out = Vec::new();
    for (j, (later, later_spans)) in measured.iter().enumerate() {
        for (earlier, earlier_spans) in &measured[..j] {
            for span in earlier_spans.intersection(later_spans) {
                out.push(LintAdvisory {
                    class: F10_LANDING_ORDER,
                    criterion: Some(*later),
                    detail: format!(
                        "twin measured surface `{span}` with criterion {earlier}; if either \
                         lands first without the other, does its own text hold? simulate the \
                         landing order and split ownership at the seam in Design"
                    ),
                });
            }
        }
    }
    out
}

/// The one F11 rule both identity-claim tells share: a criterion holding a sentence that
/// carries an [`IDENTITY_WORDS`] word and whose masked words also satisfy `offends` draws
/// one advisory carrying `detail`, once per criterion however many of its sentences offend.
fn identity_claim_advisories(
    text: &str,
    offends: impl Fn(&str) -> bool,
    detail: &str,
) -> Vec<LintAdvisory> {
    criterion_sentences(text)
        .into_iter()
        .filter(|(_, sentences)| {
            sentences
                .iter()
                .any(|s| carries_any(&s.words, &IDENTITY_WORDS) && offends(&s.words))
        })
        .map(|(n, _)| LintAdvisory {
            class: F11_UNDECIDED_REMOVAL,
            criterion: Some(n),
            detail: detail.to_string(),
        })
        .collect()
}

/// F11 identity claim without a comparison surface: an identity sentence
/// ([`identity_claim_advisories`]) carrying no [`COMPARISON_SURFACE_WORDS`] word.
fn comparison_surface_advisories(text: &str) -> Vec<LintAdvisory> {
    identity_claim_advisories(
        text,
        |words| !carries_any(words, &COMPARISON_SURFACE_WORDS),
        "identity claim names no comparison surface; name the bytes, projection or ordering it \
         is compared on",
    )
}

/// F11 identity claim with no removal corner: while no line of a Design or Notes section
/// ([`section_lines`]), read unmasked with fenced lines included, carries a
/// [`REMOVAL_WORDS`] word, every criterion holding an identity sentence
/// ([`identity_claim_advisories`]) draws one advisory.
fn removal_corner_advisories(text: &str) -> Vec<LintAdvisory> {
    let decided = text
        .lines()
        .zip(section_lines(text, &["design", "notes"]))
        .any(|(line, inside)| inside && carries_any(&line.to_lowercase(), &REMOVAL_WORDS));
    if decided {
        return Vec::new();
    }
    identity_claim_advisories(
        text,
        |_| true,
        "identity claim while no Design or Notes line decides removal; decide in Design what a \
         later generation that drops a fact does to it",
    )
}

/// The full mechanical spec lint (spec 66): every shape advisory ([`spec_shape_advisories`]
/// above, mapped through with its ORIGINAL wording preserved verbatim so every existing
/// caller/test pinned to that wording keeps matching), plus ownership, open-disposition,
/// and hygiene advisories, then spec 112's preflight tells (F10 twin measured surface, F11
/// identity claim without a comparison surface, F11 identity claim with no removal corner).
/// This is the ONE surface `cmd_validate` and the in-run `load_criteria` call for the spec
/// lint - never a second, parallel aggregation.
pub fn spec_lint_advisories(text: &str) -> Vec<LintAdvisory> {
    let mut out: Vec<LintAdvisory> = spec_shape_advisories(text)
        .into_iter()
        .map(|a| LintAdvisory {
            class: match a.rule {
                ShapeRule::MultiBehavior => "F2 bundling",
                ShapeRule::SubBulletAsUnit | ShapeRule::OverLong => "F6 copyability",
            },
            // The criterion number is already named inside `detail` (ShapeAdvisory's own
            // Display), so it is not duplicated here.
            criterion: None,
            detail: a.to_string(),
        })
        .collect();
    out.extend(ownership_advisories(text));
    out.extend(disposition_advisories(text));
    out.extend(hygiene_advisories(text));
    out.extend(twin_surface_advisories(text));
    out.extend(comparison_surface_advisories(text));
    out.extend(removal_corner_advisories(text));
    out
}

/// For each line (0-based, aligned with `text.lines()`), whether it falls inside a section
/// whose heading title starts, case-insensitively, with one of `titles` (each lowercase):
/// `["notes"]` is F4's `## Notes` (or deeper) exemption, `["design", "notes"]` the F11
/// removal-corner tell's Design-or-Notes prose. A section runs from its heading to the next
/// heading at the SAME OR SHALLOWER level, or to end of file; a matching heading nested
/// inside an open section opens nothing new, so the outer section keeps every subsection up
/// to its own end. A heading-shaped line inside a fence counts as a heading.
fn section_lines(text: &str, titles: &[&str]) -> Vec<bool> {
    let mut out = Vec::with_capacity(text.lines().count());
    let mut open: Option<usize> = None;
    for line in text.lines() {
        if let Some(level) = heading_level(line) {
            if open.is_some_and(|outer| level <= outer) {
                open = None;
            }
            let title = line.trim_start()[level..].trim().to_lowercase();
            if open.is_none() && titles.iter().any(|t| title.starts_with(t)) {
                open = Some(level);
            }
        }
        out.push(open.is_some());
    }
    out
}

/// The heading level (number of leading `#`s) of a markdown ATX heading line, or `None`.
fn heading_level(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
        Some(hashes)
    } else {
        None
    }
}

/// For each line (0-based), whether it sits inside a fenced code block, read as CommonMark
/// reads a fence: a line whose text, leading whitespace aside, opens with a run of three or
/// more backticks or tildes opens a block (a backtick run whose rest holds a backtick is
/// inline code, never a fence), and only a later line holding nothing but a run of the SAME
/// character at least as long closes it - so a tilde line inside a backtick fence, or a
/// shorter run inside a longer one, is the block's text. Both fence lines count as inside, so
/// a phrase on a fence line is never read as prose, and an unclosed block runs to the end of
/// the text. Leading whitespace of any width is allowed before a fence, as a fence nested in
/// a list item is indented. The one Markdown fence reader (`d112-op-seam-items-from-c4`): the
/// spec lint and the grounder's design-doc links both read fences through it, so the two
/// never disagree on which lines are code.
pub fn fenced_code_lines(text: &str) -> Vec<bool> {
    let mut out = Vec::with_capacity(text.lines().count());
    let mut open: Option<(char, usize)> = None;
    for line in text.lines() {
        let fence = fence_run(line.trim_start());
        let inside = match (open, fence) {
            (None, Some((mark, len, rest))) if mark == '~' || !rest.contains('`') => {
                open = Some((mark, len));
                true
            }
            (Some((mark, len)), Some((run, run_len, rest)))
                if run == mark && run_len >= len && rest.trim().is_empty() =>
            {
                open = None;
                true
            }
            _ => open.is_some(),
        };
        out.push(inside);
    }
    out
}

/// The fence run `text` opens with - its mark (a backtick or a tilde), its length (three or
/// more) and the text after it - or `None` when `text` opens with no such run.
fn fence_run(text: &str) -> Option<(char, usize, &str)> {
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = text.chars().take_while(|&c| c == mark).count();
    (len >= 3).then(|| (mark, len, &text[len..]))
}

/// `text` with quoted-or-named text blanked to spaces (never dropped, so word boundaries
/// around a masked span cannot merge two words into a new one), so a prose scan cannot
/// match text quoted as code (backticks) or a phrase NAMED in double quotes - the field
/// guide's own convention for listing its exact smell phrases (e.g. specs/66's own Design
/// bullet, which quotes all three: it must not trip its own lint). The one span masker of
/// this file: F4 runs it once over a whole joined paragraph (see
/// [`disposition_advisories`]), so a span may cross an original hard-wrap boundary, and the
/// spec 112 tells run it over one criterion sentence (see [`criterion_sentences`]).
///
/// BACKTICKS PAIR BY RUN (specs/112 Design, *The one masker*, `d112-op-backtick-run-pairing`):
/// a code span is a paired Markdown construct, delimited as CommonMark delimits one, so
/// [`backtick_spans`] opens a span at a run of n consecutive backticks and closes it at the
/// next run of exactly n, and each span is blanked through both runs: a double-backtick
/// span masks as one span, and prose between two code spans stays visible to the scan. A
/// run that no later run of its length closes blanks from itself to the end of the masked
/// text. A stray backtick run pairs with the opener of the next real span of its length, so
/// that span's text is linted - a Markdown defect the rendered spec shows.
///
/// DOUBLE QUOTES KEEP ONE SPAN (specs/66 Design, `d66-mask-one-span-per-kind`, narrowed to
/// the quote kind by `d112-mask-narrows-d66-one-span-to-quotes`): a stray quote is common
/// prose (an inches mark), so
/// [`quote_span`] blanks from the FIRST quote mark through the LAST when their count is
/// even, and from the FIRST to the end of the masked text when it is odd. Any genuinely
/// quoted text follows some quote mark, so it is masked under any arrangement of strays,
/// units marks or several quoted spans; unquoted prose between quotes is over-masked,
/// which is expendable recall - quoted text fails closed.
fn strip_inline_code(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut mask = vec![false; chars.len()];
    for (open, close) in backtick_spans(&chars).into_iter().chain(quote_span(&chars)) {
        let end = close.unwrap_or(chars.len() - 1);
        mask[open..=end].fill(true);
    }
    chars
        .iter()
        .zip(mask.iter())
        .map(|(&c, &masked)| if masked { ' ' } else { c })
        .collect()
}

/// The char index of every `mark` in `chars`, in order.
fn mark_positions(chars: &[char], mark: char) -> Vec<usize> {
    chars
        .iter()
        .enumerate()
        .filter(|&(_, &c)| c == mark)
        .map(|(i, _)| i)
        .collect()
}

/// The maximal runs of consecutive backticks in `chars`, in order, as `(first, last)` char
/// indices of each run's first and last mark.
fn backtick_runs(chars: &[char]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for at in mark_positions(chars, '`') {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == at => *last = at,
            _ => runs.push((at, at)),
        }
    }
    runs
}

/// The backtick code spans of `chars`, in order, as `(open, close)` char indices, paired as
/// CommonMark delimits a code span: a run of n backticks ([`backtick_runs`]) opens a span
/// that the next run of exactly n closes, every run between them being the span's text, and
/// `close` is the closing run's last mark. An opening run that no later run of its length
/// closes yields no close (`None`) and ends the scan, its blank running to the end of the
/// masked text. The one pairing [`strip_inline_code`] masks with and [`code_spans`] reads
/// spans from, so the two never disagree on which runs pair.
fn backtick_spans(chars: &[char]) -> Vec<(usize, Option<usize>)> {
    let mut runs = backtick_runs(chars).into_iter();
    let mut spans = Vec::new();
    while let Some((open, opened)) = runs.next() {
        let close = runs
            .find(|&(first, last)| last - first == opened - open)
            .map(|(_, last)| last);
        spans.push((open, close));
    }
    spans
}

/// The content of each closed backtick code span of `text` ([`backtick_spans`]), in order, as
/// CommonMark reads it: the one backtick code-span reader, so every reader of a Markdown code
/// span (the twin tell, the grounder's design links, the canary anchor) pairs runs by the rule
/// [`strip_inline_code`] masks with and sees one surface for a span and its padded spelling.
/// The text between the delimiting runs is the content, except that when it begins and ends
/// with a space and is not all spaces, one leading and one trailing space are stripped
/// (`d112-op-code-span-padding`). An unclosed run names no span. No span is empty: runs are
/// maximal, so a closing run never directly follows its opener, and a stripped span keeps a
/// character that is not a space - never an empty surface.
pub fn code_spans(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    backtick_spans(&chars)
        .into_iter()
        .filter_map(|(open, close)| {
            let span: String = chars[open..=close?].iter().collect();
            let inner = span.trim_matches('`');
            let padded =
                inner.starts_with(' ') && inner.ends_with(' ') && !inner.chars().all(|c| c == ' ');
            let content = if padded {
                &inner[1..inner.len() - 1]
            } else {
                inner
            };
            Some(content.to_string())
        })
        .collect()
}

/// The one double-quote span of `chars` as `(open, close)` char indices: from the first
/// quote mark through the last when their count is even, with no close (`None`) when it is
/// odd; `None` when `chars` holds no quote mark.
fn quote_span(chars: &[char]) -> Option<(usize, Option<usize>)> {
    let quotes = mark_positions(chars, '"');
    let open = *quotes.first()?;
    let close = quotes
        .last()
        .copied()
        .filter(|_| quotes.len().is_multiple_of(2));
    Some((open, close))
}

/// For each line (0-based), the 1-based Done-when criterion whose FULL TEXT BLOCK it falls
/// inside (the checkbox's own line, or any line up to the next checkbox, a blank line, or a
/// heading - [`extract_criteria`]'s own JOINING RULE, spec 80), or `None` for a line outside
/// any block. INDENT AGNOSTIC: shares its boundary test, [`criterion_block_boundary`], with
/// `extract_criteria` itself, so this walk can never again silently diverge from the text
/// `extract_criteria` actually returns. [`criterion_blocks`] (and through it
/// [`ownership_advisories`]) is built directly on this. [`sub_bullet_criteria`] also starts
/// here for which criterion a line belongs to, then layers its OWN indentation comparison
/// on top to answer its different question (is this line NESTED under the checkbox, not
/// merely inside its text block) - see that function's doc.
///
/// Round 1's regression, fixed here: an earlier version of this walk required a
/// continuation line to be MORE indented than its checkbox (so a same-margin continuation
/// carrying an OWNS sentence was wrongly excluded from [`ownership_advisories`]'s F1 scan -
/// a false positive) and never reset its open block on a blank line (so unrelated prose
/// after a blank line could wrongly reattach to the prior checkbox and mask a real missing
/// OWNS sentence - a false negative). Both are pinned by
/// `ownership_check_finds_an_owns_sentence_on_an_unindented_continuation_line` and
/// `ownership_check_does_not_reattach_prose_after_a_blank_line_to_the_prior_criterion`.
fn line_criterion(text: &str) -> Vec<Option<usize>> {
    let mut out = Vec::with_capacity(text.lines().count());
    let mut count = 0usize;
    let mut open = false;
    for line in text.lines() {
        if checkbox_text(line).is_some() {
            count += 1;
            open = true;
            out.push(Some(count));
        } else if criterion_block_boundary(line) {
            // A blank line or a heading (a checkbox line is already handled above, and
            // `criterion_block_boundary` treats one as a boundary too) - always closes
            // whatever block was open, matching `extract_criteria` exactly.
            open = false;
            out.push(None);
        } else if open {
            out.push(Some(count));
        } else {
            out.push(None);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared case bodies for the table-driven test families below ([`test_cases!`]).
    mod support {
        use super::*;
        use std::fmt::Debug;

        /// `extract_criteria` returns exactly `expected` for `text`.
        pub(super) fn assert_extracts(text: &str, expected: &[&str]) {
            assert_eq!(extract_criteria(text), expected);
        }

        /// A check stayed silent: `got` is empty (`why` prefixes the failure's dump of it).
        pub(super) fn assert_silent<T: Debug>(got: Vec<T>, why: &str) {
            assert!(got.is_empty(), "{why}{got:?}");
        }

        /// A check fired: `got` is non-empty (`why` prefixes the failure's dump of it).
        pub(super) fn assert_fires<T: Debug>(got: Vec<T>, why: &str) {
            assert!(!got.is_empty(), "{why}{got:?}");
        }

        /// Whether some advisory is attributed to Done-when criterion `criterion` is exactly
        /// `flagged`.
        pub(super) fn assert_criterion_flagged(
            advisories: Vec<LintAdvisory>,
            criterion: usize,
            flagged: bool,
            why: &str,
        ) {
            assert_eq!(
                advisories.iter().any(|a| a.criterion == Some(criterion)),
                flagged,
                "{why}{advisories:?}"
            );
        }

        /// Some advisory's detail names `detail`.
        pub(super) fn assert_flags_detail(advisories: Vec<LintAdvisory>, detail: &str, why: &str) {
            assert!(
                advisories.iter().any(|a| a.detail.contains(detail)),
                "{why}{advisories:?}"
            );
        }

        /// The first advisory of `class` (which must exist - else `missing`) is attributed to
        /// `criterion`.
        pub(super) fn assert_attributed(
            advisories: Vec<LintAdvisory>,
            class: &str,
            missing: &str,
            criterion: Option<usize>,
        ) {
            let hit = advisories.iter().find(|a| a.class == class).expect(missing);
            assert_eq!(hit.criterion, criterion);
        }

        /// `criterion_blocks` and `extract_criteria` see the identical text for criterion 1 -
        /// the two walks agree on the block, not just coincidentally on a verdict.
        pub(super) fn assert_criterion_1_blocks_agree(text: &str) {
            assert_eq!(
                criterion_blocks(text).get(&1).cloned(),
                extract_criteria(text).first().cloned(),
                "criterion_blocks and extract_criteria must agree on criterion 1's full text"
            );
        }

        /// No `multi-behavior` shape advisory fires on `text`.
        pub(super) fn assert_no_multi_behavior(text: &str, why: &str) {
            let advisories = spec_shape_advisories(text);
            assert!(
                !advisories
                    .iter()
                    .any(|a| a.rule == ShapeRule::MultiBehavior),
                "{why}{advisories:?}"
            );
        }

        /// `path_tokens` over `lines` yields exactly `expected` paths, in order.
        pub(super) fn assert_path_tokens(lines: &[&str], expected: &[&str]) {
            assert_eq!(path_tokens(&lines.join("\n")).0, expected);
        }

        /// `predicate` classifies each `(line, expected, why)` case as `expected`.
        pub(super) fn assert_classifies(predicate: fn(&str) -> bool, cases: &[(&str, bool, &str)]) {
            for (line, expected, why) in cases {
                assert_eq!(predicate(line), *expected, "{why}");
            }
        }
    }
    use support::*;

    #[test]
    fn extracts_checkbox_criteria() {
        let text = "# Feature\n\nsome prose\n\n- [ ] the store passes the contract suite\n- [x] the graph supersedes\n* [ ] the conductor integrates\n\n- a plain bullet is ignored\n";
        assert_eq!(
            extract_criteria(text),
            [
                "the store passes the contract suite",
                "the graph supersedes",
                "the conductor integrates",
            ]
        );
    }

    #[test]
    fn empty_when_no_criteria() {
        assert!(extract_criteria("# just prose\n\nno checkboxes").is_empty());
    }

    // -----------------------------------------------------------------------------------
    // Spec 80 (unit c1): the JOINING RULE - a checkbox item's text runs from its marker to
    // the start of the next checkbox item, a blank line, or a heading line, whichever comes
    // first; continuation lines (including nested sub-bullets) have leading indentation
    // stripped and are joined with single spaces. Pinned at the src/spec.rs seam.
    // -----------------------------------------------------------------------------------

    crate::test_cases! {
        /// A checkbox wrapping across three-plus physical lines, with an OWNS sentence on the
        /// THIRD line, is returned as one single-spaced, indentation-stripped string - the
        /// truncation this unit exists to fix (previously only the first physical line was
        /// kept, silently dropping the OWNS sentence).
        extract_criteria_joins_a_three_line_wrap_including_the_owns_sentence_on_line_three: assert_extracts(
            "## Done when\n\n\
                - [ ] a test proves something that wraps across\n\
                \x20\x20three physical lines and needs a bit more room to make its\n\
                \x20\x20point. This criterion OWNS the wrap boundary.\n\
                - [ ] a short, single-line criterion\n",
            &[
                "a test proves something that wraps across three physical lines and needs \
                 a bit more room to make its point. This criterion OWNS the wrap boundary.",
                "a short, single-line criterion",
            ],
        );
    }

    crate::test_cases! {
        /// Adjacent checkboxes with NO blank line between them: a wrapped continuation line
        /// belongs to the checkbox above it, but the next checkbox marker immediately ends that
        /// block - the two criteria's text never bleeds into each other.
        extract_criteria_stops_a_wrap_at_the_next_checkbox_item_with_no_blank_line_between: assert_extracts(
            "## Done when\n\n\
                - [ ] the first behaviour continues\n\
                \x20\x20onto a second physical line\n\
                - [ ] the second behaviour\n",
            &[
                "the first behaviour continues onto a second physical line",
                "the second behaviour",
            ],
        );
    }

    crate::test_cases! {
        /// A blank line ends a checkbox's block: prose that follows a blank line - even prose
        /// that reads as a natural continuation of the sentence above - is NOT joined into the
        /// criterion above it.
        extract_criteria_stops_a_wrap_at_a_blank_line_and_excludes_the_prose_after_it: assert_extracts(
            "## Done when\n\n\
                - [ ] the first behaviour\n\
                \x20\x20wraps onto a second line\n\
                \n\
                some unrelated prose that must not be joined into criterion one\n",
            &["the first behaviour wraps onto a second line"],
        );
    }

    crate::test_cases! {
        /// A heading line ends a checkbox's block, the same as a blank line does - text after
        /// the heading is not joined into the criterion above it.
        extract_criteria_stops_a_wrap_at_a_following_heading: assert_extracts(
            "## Done when\n\n\
                - [ ] the first behaviour\n\
                \x20\x20wraps onto a second line\n\
                ## Notes\n\
                more prose here, not a criterion\n",
            &["the first behaviour wraps onto a second line"],
        );
    }

    crate::test_cases! {
        /// A nested sub-bullet (a plain `-`/`*` line with no checkbox marker, indented under a
        /// checkbox) is PART of that checkbox's text, joined the same way as any other
        /// continuation line - the spec-shape lint discourages authors from writing this shape,
        /// but the extractor must not silently drop what they wrote.
        extract_criteria_includes_a_nested_sub_bullet_as_part_of_the_criterion_text: assert_extracts(
            "## Done when\n\n\
                - [ ] the first behaviour\n\
                \x20\x20- a nested sub-bullet note\n\
                \x20\x20- another nested sub-bullet\n\
                - [ ] the second behaviour\n",
            &[
                "the first behaviour - a nested sub-bullet note - another nested sub-bullet",
                "the second behaviour",
            ],
        );
    }

    crate::test_cases! {
        /// A clean single-behavior spec emits NO spec-shape advisory - the Unit-4 no-false
        /// positive requirement: each criterion is one short observable behavior.
        clean_single_behavior_spec_is_silent: assert_silent(
            spec_shape_advisories("# Feature\n\n## Done when\n\n\
                - [ ] the store passes the contract suite\n\
                - [ ] the graph projector supersedes an older decision\n\
                - [ ] the conductor integrates an approved unit\n"),
            "a clean single-behavior spec must yield no advisory; got: ",
        );
    }

    /// A checkbox that packs several observable behaviors (two or more clause
    /// coordinators) is flagged `multi-behavior`, on the right criterion, with the
    /// recommendation.
    #[test]
    fn multi_behavior_checkbox_is_flagged() {
        let text = "## Done when\n\n\
            - [ ] the store passes the contract suite\n\
            - [ ] the daemon starts on boot, and it writes a pidfile, and it rotates the log nightly\n";
        let advisories = spec_shape_advisories(text);
        let hit = advisories
            .iter()
            .find(|a| a.rule == ShapeRule::MultiBehavior)
            .expect("the two-coordinator checkbox must be flagged multi-behavior");
        assert_eq!(hit.criterion, 2, "it is the SECOND criterion");
        assert!(
            hit.to_string().contains("multi-behavior")
                && hit.to_string().contains(SHAPE_RECOMMENDATION),
            "the advisory names the rule and carries the recommendation; got: {hit}"
        );
        // The clean first criterion must NOT be flagged.
        assert!(
            !advisories.iter().any(|a| a.criterion == 1),
            "the clean single-behavior criterion 1 must stay silent; got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// A single clause coordinator is NOT enough to flag `multi-behavior` - the threshold
        /// is two, biased against false positives (a noun pair / Oxford list / single qualifier
        /// carries one coordinator and must stay silent).
        a_single_coordinator_does_not_flag_multi_behavior: assert_no_multi_behavior(
            "## Done when\n\n\
            - [ ] rigger version reports the crate version, and a build-provenance id\n",
            "one coordinator is below the multi-behavior threshold: ",
        );
    }

    /// A plain indented bullet directly under a checkbox reads as a separate criterion and
    /// is flagged `sub-bullet-as-unit` on the ENCLOSING checkbox - while a nested checkbox
    /// (its own criterion) does not flag its parent.
    #[test]
    fn indented_sub_bullet_under_a_checkbox_is_flagged() {
        let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile\n\
            \x20\x20- it is mode 0644\n\
            \x20\x20- it is removed on shutdown\n\
            - [ ] the store passes the contract suite\n";
        let advisories = spec_shape_advisories(text);
        let hit = advisories
            .iter()
            .find(|a| a.rule == ShapeRule::SubBulletAsUnit)
            .expect("the indented plain bullet must be flagged sub-bullet-as-unit");
        assert_eq!(hit.criterion, 1, "the sub-bullet belongs to criterion 1");
        assert!(
            hit.detail.contains("mode 0644"),
            "the advisory names the offending sub-bullet; got: {}",
            hit.detail
        );
        // Criterion 2 has no sub-bullet.
        assert!(
            !advisories
                .iter()
                .any(|a| a.criterion == 2 && a.rule == ShapeRule::SubBulletAsUnit),
            "criterion 2 has no sub-bullet; got: {advisories:?}"
        );
    }

    /// `sub_bullet_criteria` (via `spec_shape_advisories`) flags an indented bullet nested
    /// under its checkbox by genuine indent arithmetic (`line.len() - trimmed.len()`), not
    /// by a length coincidence - a SHORT bullet nested under a much LONGER checkbox line is
    /// still correctly seen as more-indented. This is the indent comparison that moved out
    /// of `line_criterion` (now indent-agnostic, shared with `criterion_blocks`) and into
    /// this function's own layered check.
    #[test]
    fn sub_bullet_detection_uses_genuine_indent_arithmetic_not_line_length() {
        let text = "## Done when\n\n\
            - [ ] the store passes the full end-to-end contract suite across every adapter\n\
            \x20\x20- short\n\
            - [ ] the graph supersedes an older decision\n";
        let advisories = spec_shape_advisories(text);
        assert!(
            advisories
                .iter()
                .any(|a| a.rule == ShapeRule::SubBulletAsUnit && a.criterion == 1),
            "a short nested bullet under a long checkbox must still be flagged; got: \
             {advisories:?}"
        );
    }

    /// A plain bullet back at the checkbox's OWN margin (not more indented) is part of the
    /// criterion's full text block (`line_criterion` now includes it) but is NOT a nested
    /// sub-bullet - `sub_bullet_criteria`'s own indent comparison must still exclude it, so
    /// this shape draws no `sub-bullet-as-unit` advisory.
    #[test]
    fn a_same_margin_plain_bullet_is_not_flagged_as_a_sub_bullet() {
        let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile\n\
            - not nested, same margin as the checkbox above\n\
            - [ ] the store passes the contract suite\n\
            - [ ] the graph supersedes an older decision\n";
        let advisories = spec_shape_advisories(text);
        assert!(
            !advisories
                .iter()
                .any(|a| a.rule == ShapeRule::SubBulletAsUnit),
            "a same-margin plain bullet is not nested under the checkbox; got: {advisories:?}"
        );
    }

    /// A criterion long enough that a verbatim planner copy is unreliable is flagged
    /// `over-long`, and a short criterion beside it is not.
    #[test]
    fn over_long_criterion_is_flagged() {
        let long = "x".repeat(MAX_CRITERION_LEN + 1);
        let text =
            format!("## Done when\n\n- [ ] the store passes the contract suite\n- [ ] {long}\n");
        let advisories = spec_shape_advisories(&text);
        let hit = advisories
            .iter()
            .find(|a| a.rule == ShapeRule::OverLong)
            .expect("a criterion over the length threshold must be flagged over-long");
        assert_eq!(hit.criterion, 2, "the long criterion is the second");
        assert!(
            !advisories.iter().any(|a| a.criterion == 1),
            "the short criterion 1 must stay silent; got: {advisories:?}"
        );
    }

    // -----------------------------------------------------------------------------------
    // Spec 80 (unit c1): spec_shape_advisories must keep scanning a checkbox's FIRST
    // PHYSICAL LINE ONLY (its pre-existing, corpus-calibrated behavior), never extract_criteria's new full-JOINING-RULE text - an
    // OWNS/exclusion sentence on a continuation line is real content, not a shape defect,
    // and routinely crosses MAX_CRITERION_LEN or adds a clause-coordinator that would
    // false-positive over-long/multi-behavior if the shape lint scanned it too.
    // -----------------------------------------------------------------------------------

    /// A checkbox whose FIRST line is short stays silent on `over-long` even when its
    /// continuation line (an OWNS sentence, this repo's own convention) pushes the FULL
    /// joined text past MAX_CRITERION_LEN - the shape lint must not have started scanning
    /// extract_criteria's new full text.
    #[test]
    fn spec_shape_advisories_ignores_length_added_by_a_continuation_line() {
        let filler = "x".repeat(MAX_CRITERION_LEN);
        let text = format!(
            "## Done when\n\n\
             - [ ] a short first line\n\
             \x20\x20This criterion OWNS a great deal of following detail: {filler}\n\
             - [ ] a second, unrelated criterion\n"
        );
        assert!(
            !spec_shape_advisories(&text)
                .iter()
                .any(|a| a.rule == ShapeRule::OverLong),
            "the checkbox's first physical line is short; length added by its continuation \
             line must not trigger over-long; got: {:?}",
            spec_shape_advisories(&text)
        );
    }

    crate::test_cases! {
        /// A checkbox whose FIRST line carries no clause coordinators stays silent on
        /// `multi-behavior` even when its continuation lines (again, OWNS-sentence-shaped
        /// prose) carry two or more `"; "` separators - the coordinator count must come from
        /// the first physical line alone.
        spec_shape_advisories_ignores_coordinators_added_by_continuation_lines: assert_no_multi_behavior(
            "## Done when\n\n\
            - [ ] the daemon starts up cleanly\n\
            \x20\x20and it writes a pidfile; it rotates the log; it emits a heartbeat too\n\
            - [ ] a second, unrelated criterion\n",
            "the checkbox's first physical line carries no coordinators; coordinators added \
             by continuation lines must not trigger multi-behavior; got: ",
        );
    }

    crate::test_cases! {
        path_tokens_extracts_relative_file_paths_and_trims_markdown: assert_path_tokens(
            &[
                "touches `src/main.rs` and crates/foo/src/bar.rs",
                "the file src/x/y.rs exports Z",
            ],
            &["src/main.rs", "crates/foo/src/bar.rs", "src/x/y.rs"],
        );
    }

    crate::test_cases! {
        path_tokens_ignores_prose_flags_versions_types_and_urls: assert_silent(
            path_tokens(
                "refuse and/or warn, pass --base <ref>, see https://example.com/x.html\n\
                 a bare word config, a Type::Name, rigger_emit, and version 0.1.0"
            )
            .0,
            "no non-path token may be read as a path; got ",
        );
    }

    crate::test_cases! {
        path_tokens_reads_the_path_before_a_citations_anchor: assert_path_tokens(
            &["`src/a.rs:2611`, (src/b.rs:10-20) and `src/c.rs::item`, src/a.rs. src/d.rs:12:5"],
            &["src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs"],
        );
    }

    crate::test_cases! {
        path_tokens_dedupes_and_preserves_first_seen_order: assert_path_tokens(
            &["b/two.rs then a/one.rs", "again a/one.rs and b/two.rs"],
            &["b/two.rs", "a/one.rs"],
        );
    }

    #[test]
    fn path_tokens_drops_trailing_period_but_keeps_a_hidden_directory() {
        assert_path_tokens(
            &["adds .github/workflows/ci.yml."],
            &[".github/workflows/ci.yml"],
        );
    }

    crate::test_cases! {
        // No separator, or a directory-only / numeric-tail token, never qualifies.
        path_tokens_requires_an_alphabetic_extension_and_a_separator: assert_silent(
            path_tokens(
                "main.rs Cargo.toml\n\
                 crates/foo/ and foo/1.2.3"
            )
            .0,
            "got ",
        );
    }

    crate::test_cases! {
        path_tokens_finds_the_paths_inside_a_markdown_or_joined_token: assert_path_tokens(
            &[
                "**`src/a.rs`**, **New `src/b.rs`**, [the lib](src/c.rs) and ![](docs/d.png)",
                "`src/e.rs`'s `src/f.rs`/`src/g.rs`, __src/h.rs__, _the src/i.rs_ file",
                "|src/j.rs|src/k.rs| a=src/l.rs src/m.rs#L3 ./src/n.rs src/o.rs\u{2019}s",
                "[src/p.rs](https://example.com/x/q.rs) ~~src/r.rs~~",
            ],
            &[
                "src/a.rs", "src/b.rs", "src/c.rs", "docs/d.png", "src/e.rs", "src/f.rs",
                "src/g.rs", "src/h.rs", "src/i.rs", "src/j.rs", "src/k.rs", "src/l.rs",
                "src/m.rs", "src/n.rs", "src/o.rs", "src/p.rs", "src/r.rs",
            ],
        );
        path_tokens_reads_no_path_in_a_url_variable_or_template: assert_silent(
            path_tokens(
                "[the docs](https://example.com/a/x.html) <https://example.com/b/y.rs> \
                 https://example.com/?f=src/z.rs https://example.com/w_(v)/u.rs \
                 git@github.com:org/repo.git $HOME/a/b.rs @scope/c.ts src/*.rs \
                 crates/<name>/src/lib.rs ../src/d.rs a+b/e.rs dir\\f/g.rs src/h%20i.rs \
                 crates/rigger-*-git/src/j.rs crates/rigger_*_git/src/k.rs \
                 crates/<x>-git/src/l.rs src/{a/m.rs,b/n.rs} \
                 crates/**-x/o.rs crates/<a><b>-x/p.rs src/{a,{b/q.rs,c/r.rs}}-x/s.rs"
            )
            .0,
            "got ",
        );
    }

    crate::test_cases! {
        path_tokens_reads_on_after_a_template_or_emphasis_ends: assert_path_tokens(
            &[
                "`src/*.rs`/`src/a.rs` [**crates/foo/**](src/b.rs) **src/c.rs**/**src/d.rs**",
                "the driver--**src/e.rs** _**src/f.rs**_ <src/g.rs>,<src/h.rs>",
            ],
            &[
                "src/a.rs", "src/b.rs", "src/c.rs", "src/d.rs", "src/e.rs", "src/f.rs",
                "src/g.rs", "src/h.rs",
            ],
        );
    }

    crate::test_cases! {
        path_tokens_keeps_a_leading_underscore_no_emphasis_closes: assert_path_tokens(
            &["src/_a.rs and _b/c.rs."],
            &["src/_a.rs", "_b/c.rs"],
        );
    }

    #[test]
    fn path_tokens_lists_a_spec_relative_target_apart_from_paths() {
        assert_eq!(
            path_tokens("[a](../docs/a.md) and [b](../../src/b.rs), ../Cargo.toml."),
            (
                vec![],
                vec![
                    "docs/a.md".to_string(),
                    "src/b.rs".to_string(),
                    "Cargo.toml".to_string()
                ]
            )
        );
    }

    #[test]
    fn path_tokens_lists_bare_file_names_apart_from_paths() {
        let text = "`Cargo.toml:3` (README.md), Cargo.toml and src/a.rs; docs, .gitignore, 0.1.0, \
                    https://example.com/x.html and Type::Name.";
        assert_eq!(
            path_tokens(text),
            (
                vec!["src/a.rs".to_string()],
                vec!["Cargo.toml".to_string(), "README.md".to_string()]
            )
        );
    }

    // -----------------------------------------------------------------------------------
    // Spec 66, unit c3: the mechanical planning-field-guide recipe as a lint - ownership
    // (F1), open dispositions (F4), and hygiene (em dash) - reusing extract_criteria /
    // checkbox_text (no second parser), surfaced through spec_lint_advisories.
    // -----------------------------------------------------------------------------------

    crate::test_cases! {
        /// F1 ownership: below three criteria, the ownership check stays silent even when
        /// NONE of the criteria carry an OWNS/owner sentence - a collision needs at least two
        /// other criteria to collide with.
        ownership_check_is_silent_below_three_criteria: assert_silent(
            ownership_advisories("## Done when\n\n\
                - [ ] the store passes the contract suite\n\
                - [ ] the graph projector supersedes an older decision\n"),
            "two criteria must never draw an ownership advisory; got: ",
        );
    }

    /// F1 ownership: at three-plus criteria, a checkbox with no "OWNS"/"owner" sentence is
    /// flagged `F1 ownership` naming the right criterion; a sibling that DOES carry one
    /// stays silent.
    #[test]
    fn ownership_check_flags_the_criterion_missing_an_owns_sentence() {
        let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile. This criterion OWNS the pidfile write.\n\
            - [ ] the store passes the contract suite\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede path.\n";
        let advisories = ownership_advisories(text);
        let hit = advisories
            .iter()
            .find(|a| a.class == "F1 ownership")
            .expect("the ownerless criterion must be flagged F1 ownership");
        assert_eq!(hit.criterion, Some(2), "criterion 2 is the ownerless one");
        assert!(
            !advisories
                .iter()
                .any(|a| a.criterion == Some(1) || a.criterion == Some(3)),
            "criteria carrying an OWNS sentence must stay silent; got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// F1 ownership: "owner" (not just "OWNS") also counts as an ownership sentence.
        ownership_check_accepts_the_word_owner: assert_criterion_flagged(
            ownership_advisories("## Done when\n\n\
            - [ ] the daemon writes a pidfile; no clear owner is named otherwise\n\
            - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede path.\n"),
            1,
            false,
            "the word owner must satisfy the ownership check: ",
        );
    }

    crate::test_cases! {
        /// F1 ownership: an OWNS sentence on a WRAPPED CONTINUATION line (this repo's own
        /// standard Done-when convention - see specs/66-ship-the-planning-discipline.md's own
        /// Done-when list) must satisfy the check, not only one on the checkbox's first
        /// physical line. `extract_criteria`/`checkbox_text` only ever see that first line, so
        /// the ownership check must scan the criterion's FULL block (via `line_criterion`'s
        /// block boundary), not `extract_criteria`'s truncated text.
        ownership_check_finds_an_owns_sentence_on_a_wrapped_continuation_line: assert_criterion_flagged(
            ownership_advisories("## Done when\n\n\
            - [ ] the daemon writes a pidfile that is mode 0644 and readable only by the\n\
            \x20\x20service account. This criterion OWNS the pidfile permissions.\n\
            - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
            path.\n"),
            1,
            false,
            "criterion 1's OWNS sentence sits on a wrapped continuation line, not the \
             checkbox's first physical line - it must still satisfy the ownership check; \
             got: ",
        );
    }

    // -----------------------------------------------------------------------------------
    // Spec 80 round 2 (adjudication REJECT, adj-u80c1-verdict-reject-dual-boundary-walk):
    // `line_criterion` and `criterion_block_boundary` used to be two independently-derived
    // block-boundary walks that silently disagreed on real input. These two tests pin the
    // exact fixtures the review reproduced, and cross-check `criterion_blocks` against
    // `extract_criteria` directly (not merely the pass/fail verdict `ownership_advisories`
    // derives from it) so the fix is proven to make the two walks AGREE, not merely to
    // relocate the discrepancy to a different symptom.
    // -----------------------------------------------------------------------------------

    crate::test_cases! {
        /// FALSE POSITIVE fixture (round 2): a continuation line at the SAME margin as its
        /// checkbox (no indentation at all) carries the OWNS sentence. `extract_criteria`
        /// already joins it into criterion 1's real, load-bearing text (spec 80's JOINING RULE
        /// is indent-agnostic); before this fix, `ownership_advisories` (built on the
        /// indent-gated `line_criterion`) could not see it and false-fired F1 on a criterion
        /// that genuinely carries an OWNS sentence.
        ownership_check_finds_an_owns_sentence_on_an_unindented_continuation_line: {
            let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile that is mode 0644\n\
            and readable only by the service account. This criterion OWNS the pidfile \
            permissions.\n\
            - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
            path.\n";
            assert_criterion_1_blocks_agree(text);
            assert_criterion_flagged(
                ownership_advisories(text),
                1,
                false,
                "criterion 1's OWNS sentence sits on an UNINDENTED continuation line - it must \
                 still satisfy the ownership check; got: ",
            );
        };
    }

    crate::test_cases! {
        /// FALSE NEGATIVE fixture (round 2): a checkbox, then a BLANK LINE, then unrelated
        /// indented prose that happens to contain "owns". `extract_criteria` correctly stops
        /// the block at the blank line (spec 80's JOINING RULE: a blank line is a hard
        /// boundary), so criterion 1's real text carries no OWNS sentence and MUST be flagged.
        /// Before this fix, `line_criterion` never reset its open block on a blank line, so the
        /// indented prose after it wrongly reattached to criterion 1 and suppressed the F1 hit.
        ownership_check_does_not_reattach_prose_after_a_blank_line_to_the_prior_criterion: {
            let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile\n\
            \n\
            \x20\x20Unrelated prose that just happens to mention who owns the roadmap.\n\
            - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
            path.\n";
            assert_criterion_1_blocks_agree(text);
            assert_criterion_flagged(
                ownership_advisories(text),
                1,
                true,
                "the blank line closes criterion 1's block before the prose that mentions \
                 \"owns\" - it must still be flagged F1 ownership, not silently suppressed; \
                 got: ",
            );
        };
    }

    crate::test_cases! {
        /// `criterion_blocks` must join a checkbox's continuation lines with a SEPARATING
        /// SPACE, not concatenate them directly - a dropped separator can accidentally weld
        /// two words across a line break into one that spuriously satisfies
        /// `carries_owner_sentence`'s substring check (e.g. "own" + "ership" -> "ownership",
        /// which contains "owner").
        ownership_check_does_not_let_a_dropped_word_boundary_fake_an_owns_sentence: assert_criterion_flagged(
            ownership_advisories("## Done when\n\n\
                - [ ] the widget adopts a new own\n\
                \x20\x20ership model for the config\n\
                - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
                - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
                path.\n"),
            1,
            true,
            "criterion 1 has no real OWNS/owner sentence - \"own\" and \"ership\" sit on \
                 separate lines and must NOT be welded into a false \"ownership\" match; got: \
                 ",
        );
    }

    crate::test_cases! {
        /// The sibling of the test above, closing the same defect class with a fixture the
        /// welded word "ownership" cannot exercise: "own" welded straight to "ership" still
        /// fails `find_word_across_hyphen`'s OWN after-boundary check (the trailing "ship"
        /// keeps it from matching standalone "owner"), so that fixture cannot tell a correct
        /// join from a dropped-separator weld apart. Splitting "own" from "er" instead welds
        /// into EXACTLY the five letters "owner" with nothing trailing - a weld
        /// `find_word_across_hyphen`'s boundary check cannot distinguish from a genuine
        /// standalone word, so only the separating space stands between this fixture and a
        /// false ownership claim.
        ownership_check_does_not_let_a_dropped_word_boundary_weld_own_and_er_into_owner: assert_criterion_flagged(
            ownership_advisories("## Done when\n\n\
                - [ ] the widget locks down its own\n\
                \x20\x20er and simpler path through the config\n\
                - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
                - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
                path.\n"),
            1,
            true,
            "criterion 1 has no real OWNS/owner sentence - \"own\" and \"er\" sit on \
                 separate lines and must NOT be welded into a false standalone \"owner\" match; \
                 got: ",
        );
    }

    /// F1 ownership: an explicit DENIAL of ownership ("no owner", "ownerless", "not
    /// owned") must NOT satisfy `carries_owner_sentence` just because it contains the bare
    /// substring "owner" - a criterion that says ownership has NOT been assigned is exactly
    /// the twin-risk case F1 exists to catch, so it must still be flagged, not read as
    /// carrying an ownership sentence.
    #[test]
    fn ownership_check_flags_a_criterion_that_explicitly_denies_ownership() {
        let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile. No owner has been assigned to this \
            criterion yet.\n\
            - [ ] the store passes the contract suite. This criterion OWNS the suite.\n\
            - [ ] the graph supersedes an older decision. This criterion OWNS the supersede \
            path.\n";
        let advisories = ownership_advisories(text);
        assert!(
            advisories.iter().any(|a| a.criterion == Some(1)),
            "an explicit ownership denial must still be flagged twin-risk, not misread as \
             carrying an ownership sentence; got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// F1 ownership: "ownerless" and "not owned" are also explicit denials, not ownership
        /// sentences.
        ownership_check_flags_ownerless_and_not_owned_as_denials: assert_classifies(
            carries_owner_sentence,
            &[
            (
                "this criterion is ownerless for now",
                false,
                "\"ownerless\" is a denial, not an ownership sentence",
            ),
            (
                "the pidfile write is not owned by this criterion",
                false,
                "\"not owned\" is a denial, not an ownership sentence",
            ),
            (
                "this criterion OWNS the pidfile write",
                true,
                "a genuine OWNS sentence must still satisfy the check",
            ),
            ],
        );
    }

    crate::test_cases! {
        /// F1 ownership: "owns" and "owner" are themselves substrings of ordinary English
        /// words that carry no ownership claim at all - "owns" inside "drowns", "owner" inside
        /// "downer" - so a criterion using one of those unrelated words must not be misread as
        /// carrying a genuine OWNS/owner sentence just because the bare substring happens to
        /// appear inside a larger word. The same defect class already fixed twice in this file
        /// (either/or, then worth-considering); left unapplied here it is the identical corner
        /// cut one function away.
        ownership_check_does_not_match_owns_or_owner_inside_an_unrelated_word: assert_classifies(
            carries_owner_sentence,
            &[
            (
                "the retry handler drowns duplicate signals during a backoff storm",
                false,
                "\"drowns\" contains the substring \"owns\" but claims no ownership",
            ),
            (
                "a stale cache entry is a real downer for latency",
                false,
                "\"downer\" contains the substring \"owner\" but claims no ownership",
            ),
            (
                "this criterion OWNS the pidfile write",
                true,
                "a genuine standalone OWNS must still satisfy the check",
            ),
            (
                "no clear owner is named otherwise",
                true,
                "a genuine standalone owner must still satisfy the check",
            ),
            ],
        );
    }

    crate::test_cases! {
        /// Round-4 REJECT remedy (a) (`adj-u66c3-r4-reject-owner-veto-and-compound-hyphen-defects`):
        /// `denies_ownership` vetoed the WHOLE block the instant any denial phrase appeared
        /// anywhere in it, even when a completely separate, genuine "OWNS"/"owner" sentence sat
        /// elsewhere in the same block - exactly the shape of this unit's own governing spec
        /// (specs/66's criterion 3 affirmatively OWNS its lint surface while separately
        /// describing an "ownerless criterion" as fixture prose). An affirmative match
        /// elsewhere in the block must win; only the "owner" consumed by the "no owner" phrase
        /// itself is excluded.
        ownership_check_lets_an_affirmative_owns_win_over_an_unrelated_denial_elsewhere: assert_classifies(
            carries_owner_sentence,
            &[
            (
                "this criterion OWNS the pre-launch lint surface. the test also builds an \
                 ownerless fixture to prove the check fires on it",
                true,
                "an unrelated \"ownerless\" mention describing a FIXTURE must not veto a real \
             OWNS sentence elsewhere in the same block",
            ),
            (
                "the pidfile write is not owned by criterion two. this criterion OWNS the \
                 daemon startup sequence",
                true,
                "an unrelated \"not owned\" mention must not veto a real OWNS sentence \
             elsewhere in the same block",
            ),
            (
                "no owner has been assigned to this criterion yet",
                false,
                "a block whose ONLY owner mention is itself the \"no owner\" denial phrase must \
             still be flagged twin-risk, not read as carrying an ownership sentence",
            ),
            ],
        );
    }

    /// Round-4 REJECT remedy (b): a legitimate hyphenated compound noun like "co-owner"
    /// must still register as a real ownership claim. `find_word`'s hyphen-as-word-forming
    /// rule (added to fix "self-worth considering") exists for phrase-boundary hedges, not
    /// for a compound ownership noun - a genuine ownership claim buried in a hyphenated
    /// compound must not be silenced.
    #[test]
    fn ownership_check_recognizes_owner_inside_a_hyphenated_compound() {
        assert!(
            carries_owner_sentence("the co-owner of this criterion is the widget team"),
            "\"co-owner\" is a real ownership claim; the hyphen must not hide the standalone \
             \"owner\" inside it"
        );
    }

    /// F4 open dispositions: each of the three draft-smell phrases the field guide names
    /// is caught in prose - "worth considering", "could instead", and an "either ... or"
    /// pairing.
    #[test]
    fn disposition_check_catches_each_draft_smell_phrase() {
        let text = "## Design\n\n\
            The retry policy is worth considering for a future revision.\n\n\
            We could instead retry indefinitely.\n\n\
            Either the daemon retries or it escalates immediately.\n";
        let advisories = disposition_advisories(text);
        assert!(
            advisories
                .iter()
                .any(|a| a.detail.contains("worth considering")),
            "must catch \"worth considering\"; got: {advisories:?}"
        );
        assert!(
            advisories
                .iter()
                .any(|a| a.detail.contains("could instead")),
            "must catch \"could instead\"; got: {advisories:?}"
        );
        assert!(
            advisories.iter().any(|a| a.detail.contains("either")),
            "must catch the either...or pairing; got: {advisories:?}"
        );
        assert!(
            advisories.iter().all(|a| a.class == "F4 disposition"),
            "every disposition advisory carries the F4 disposition class; got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: "either" is a substring of "neither", so a sentence using
        /// "neither ... or" must NOT be misread as the "either ... or" draft-smell pairing
        /// just because "either" appears as a fragment of "neither".
        disposition_check_does_not_match_either_inside_neither: assert_silent(
            disposition_advisories("## Design\n\nThis works in neither case A or case B.\n"),
            "\"neither\" contains \"either\" as a substring; that must not false-fire the \
                 either...or pairing; got: ",
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: "or" is itself a substring of ordinary words - "original",
        /// "order", "orphan" - so a standalone "either" earlier on the line must not make a
        /// LATER, unrelated "or"-prefixed word false-fire as the disjunction's second half. The
        /// fixture sentence has a real standalone "either" but no real disjunction at all.
        disposition_check_does_not_match_or_inside_a_later_word: assert_silent(
            disposition_advisories("## Design\n\n\
                Either approach works well; the original design remains valid throughout.\n"),
            "\"original\" contains \" or\" as a substring; that must not false-fire the \
                 either...or pairing when there is no standalone \"or\" on the line; got: ",
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: "worth considering" must be matched as a STANDALONE phrase
        /// the same way either/or already are - a hyphenated compound noun like "self-worth"
        /// immediately followed by "considering" is ordinary prose, not the hedging
        /// disposition the check exists to catch, and must not false-fire just because the
        /// bare substring "worth considering" happens to appear across the hyphen boundary.
        disposition_check_does_not_match_worth_considering_across_a_hyphenated_compound: assert_silent(
            disposition_advisories("## Design\n\n\
                A fair price reflects self-worth considering every relevant factor.\n"),
            "\"self-worth\" is a hyphenated compound noun; its trailing \"worth\" followed \
                 by \"considering\" must not false-fire the worth-considering draft-smell \
                 phrase; got: ",
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: a smell phrase NAMED in double quotes - the field guide's own
        /// convention for listing the exact phrases it watches for (see specs/66's Design
        /// bullet, which quotes all three) - must not false-positive, the same as a backtick
        /// code span already does not.
        disposition_check_ignores_a_phrase_named_in_double_quotes: assert_silent(
            disposition_advisories("## Design\n\nThe lint watches for draft-smell phrases: \"worth \
                considering\", \"either ... or\", \"could instead\".\n"),
            "a phrase NAMED in double quotes (not used as open prose) must not \
                 false-positive; got: ",
        );
    }

    /// The double-quote/backtick exemption must properly CLOSE at its matching delimiter
    /// and resume normal scanning afterward - it must not blank the rest of the line once
    /// a span opens, or a genuine draft-smell phrase appearing later on the SAME line
    /// (outside the span) would be missed.
    #[test]
    fn disposition_check_resumes_scanning_after_a_quoted_span_closes_on_the_same_line() {
        let text = "## Design\n\nUse `example` here; this is worth considering separately.\n";
        assert!(
            disposition_advisories(text)
                .iter()
                .any(|a| a.detail.contains("worth considering")),
            "scanning must resume after the backtick span closes, catching the later \
             smell phrase on the same line; got: {:?}",
            disposition_advisories(text)
        );
    }

    crate::test_cases! {
        /// Round-5 REJECT remedy (`adj-u66c3-r5-reject-selfclean-live-violation`,
        /// `adv-u66c3-r5-f4-either-or-false-fires-on-a-decided-disposition-rule`): "satisfied
        /// either by A or by B" is the field guide's own decided-disposition idiom (specs/68's
        /// Global constraints and all four Done-when criteria use it verbatim) - it names two
        /// concrete, already-accepted satisfaction paths, not an open question about which
        /// outcome occurs, so it must never trip F4.
        disposition_check_does_not_match_a_satisfied_either_or_decided_disposition: assert_silent(
            disposition_advisories("## Global constraints\n\n\
                - Disposition for criteria 1-4: each may be satisfied either by fresh \
                implementation or by independently re-verifying already-integrated code at the \
                run's base commit - the evidence bar for the re-verify path is rerunning that \
                criterion's own pinned tests plus both feature lanes.\n"),
            "a \"satisfied either ... or ...\" decided-disposition sentence must not \
                 false-fire F4; got: ",
        );
    }

    /// The decided-disposition exemption is scoped to the "satisfied either" idiom
    /// specifically, not to "either ... or" in general - a genuine unresolved hedge sitting
    /// right beside a decided one on a different line must still be flagged, proving the fix
    /// is not a blanket F4 suppression.
    #[test]
    fn disposition_check_still_flags_an_unresolved_hedge_beside_a_decided_disposition() {
        let text = "## Design\n\n\
            Disposition: satisfied either by A or by B, evidence bar named per path.\n\n\
            Separately, either the daemon retries or it escalates immediately - undecided.\n";
        let advisories = disposition_advisories(text);
        assert_eq!(
            advisories.len(),
            1,
            "only the genuine unresolved hedge must be flagged, not the decided sentence; \
             got: {advisories:?}"
        );
        assert!(advisories[0].detail.contains("either"));
    }

    crate::test_cases! {
        /// The "satisfied" governing word must be the STANDALONE word immediately preceding
        /// "either" - a negated form like "unsatisfied either ... or ..." is a different word
        /// (word-boundary check, not a bare suffix match) and must still be read as an open
        /// hedge, not silently swallowed by the decided-disposition exemption.
        disposition_check_does_not_exempt_unsatisfied_either_or: assert_fires(
            disposition_advisories("## Design\n\nthe criterion remains unsatisfied either by retry or by \
                escalation, undecided.\n"),
            "\"unsatisfied\" is a different word from \"satisfied\" - the exemption must not \
                 match a bare suffix; got: ",
        );
    }

    crate::test_cases! {
        /// Corpus-wide sweep residual (found reproducing round 5's fix on the real specs/68
        /// file, not named individually in the REJECT verdict): "either" also has an ordinary,
        /// non-disjunctive sense ("one of the two") with no "or" of its own - specs/68
        /// criterion 1's "cannot bypass either surface" - followed, in a LATER unrelated clause
        /// on the same physical line, by a genuine standalone "or" ("installs, replaces, or
        /// modifies"). Before the either...or pairing was bounded to one clause, this unrelated
        /// pair false-fired F4. It must not.
        disposition_check_does_not_pair_a_non_disjunctive_either_with_a_faraway_unrelated_or: assert_silent(
            disposition_advisories("## Design\n\nan entry cannot bypass either surface; a test also proves \
                an agent never installs, replaces, or modifies the operator's binary.\n"),
            "\"either surface\" has no \"or\" of its own; a faraway, unrelated \"or\" in a \
                 later clause must not be misread as its pair; got: ",
        );
    }

    crate::test_cases! {
        /// The clause bound must not swallow a GENUINE disjunction that follows a
        /// non-disjunctive "either" earlier on the same line - the scan must keep looking past
        /// the first, non-paired "either" rather than stopping there.
        disposition_check_finds_a_genuine_hedge_after_an_earlier_non_disjunctive_either: assert_flags_detail(
            disposition_advisories("## Design\n\nan entry cannot bypass either surface; either the daemon \
                retries or it escalates, undecided.\n"),
            "either",
            "a genuine hedge later on the line must still be caught even though an earlier, \
                 non-disjunctive \"either\" precedes it; got: ",
        );
    }

    crate::test_cases! {
        /// A bare "either ... or" hedge with no governing "satisfied" word at all is unaffected
        /// by the exemption and still flags - the baseline case the exemption must not weaken.
        disposition_check_still_flags_a_bare_either_or_with_no_satisfied_word: assert_fires(
            disposition_advisories("## Design\n\nreindex either retires or re-points to the symbol index, \
                whichever the surviving command surface makes honest.\n"),
            "a bare either...or hedge with no \"satisfied\" governing word must still be \
                 flagged; got: ",
        );
    }

    crate::test_cases! {
        /// The double-quote exemption must track its OPENING delimiter all the way to the
        /// matching CLOSE, not merely blank a couple of characters after the opening mark -
        /// padding right after the quote (before the phrase itself starts) must not let the
        /// phrase later in the same span leak into the prose scan.
        disposition_check_ignores_a_wide_double_quoted_span: assert_silent(
            disposition_advisories(
                "## Design\n\nThe phrase is named here: \" worth considering \" as an example.\n",
            ),
            "the whole double-quoted span must be exempt regardless of its width; got: ",
        );
    }

    crate::test_cases! {
        /// Round-9 REJECT remedy (`adj-u66c3-r9-verdict-reject`,
        /// `adv-u66c3-r9-strip-inline-code-resets-per-line-crossline-quote-false-fires`): the
        /// quote-open span state must carry across a hard-wrapped paragraph's line boundary, not
        /// reset at each physical line. A double-quoted phrase whose closing delimiter falls on
        /// the NEXT line must stay exempt for its whole span, including the continuation line's
        /// content up to the close.
        disposition_check_ignores_a_double_quoted_span_that_crosses_a_line_wrap: assert_silent(
            disposition_advisories("## Design\n\n\
                The plan states: \"we\n\
                could instead retry\" as the documented phrasing.\n"),
            "a double-quoted span split across a hard-wrapped line must stay exempt for its \
                 whole span, including the continuation line; got: ",
        );
    }

    /// The ODD-count arm of the one-span-per-kind rule (specs/66 Design,
    /// `d66-mask-one-span-per-kind`, SUPERSEDING round-10's closed-span-only disposition
    /// `adj-u66c3-r10-reject-paragraph-mask-false-negative`): an unmatched delimiter
    /// leaves the paragraph's quote state unknowable, and the invariant (quoted text can
    /// NEVER false-positive) outranks advisory recall - so an odd count masks from the
    /// first mark to the paragraph end, and prose after a stray mark is deliberately NOT
    /// linted. The balanced-paragraph companion below pins that recall survives wherever
    /// the invariant permits it.
    #[test]
    fn disposition_check_fails_closed_after_a_stray_unmatched_quote_earlier_in_the_paragraph() {
        let text = "## Design\n\n\
            The gap measured 6\" today, well within tolerance for the current\n\
            build, and unrelated to the next point entirely, but the team\n\
            could instead retry the whole approach if this keeps recurring.\n";
        let advisories = disposition_advisories(text);
        assert!(
            advisories.is_empty(),
            "an odd delimiter count makes the paragraph's quote state unknowable, so the \
             masker fails closed to the paragraph end - the invariant outranks recall; \
             got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// The balanced companion to the fail-closed test above: with an EVEN delimiter
        /// count the mask covers first-through-last mark only, so an unquoted smell OUTSIDE
        /// the marks still fires - recall survives wherever the invariant permits it.
        disposition_check_still_fires_outside_a_balanced_quote_pair: assert_flags_detail(
            disposition_advisories("## Design\n\n\
                The report labels this \"a tolerance issue\" in passing, but the team\n\
                could instead retry the whole approach if this keeps recurring.\n"),
            "could instead",
            "an unquoted smell after a balanced quote pair must still fire; got: ",
        );
    }

    /// Round-11 REJECT remedy (`adj-u66c3-r11-reject-stray-mark-steals-real-quote`,
    /// `sdet-u66c3-r11-stray-mark-unmasks-a-later-real-quote`): the mirror of the test
    /// above. An earlier stray, digit-adjacent inches-mark quote must never consume a
    /// LATER genuinely double-quoted span's own opening delimiter as its forward-scan
    /// partner - doing so would leave that real quoted disposition phrase unmasked and
    /// false-fire F4 on it, falsifying the documented "quoted or named text can never
    /// false-positive" intent (spec.rs:406-407) this unit was rejected for at rounds
    /// 4, 5, 6, 9, 10, and 11. Same fixture shape as the adjudicator's own round-11
    /// probe: an unmatched `6"` earlier in the paragraph, a real `"...could instead..."`
    /// span later in the SAME paragraph.
    /// Mutation-efficacy gap (round-14 accounting, `mutants.out/outcomes.json`): the
    /// existing F4-empty/non-empty proxy tests cannot distinguish several `is_opener_
    /// candidate`/closer-arithmetic mutants because mask-to-last-occurrence's own
    /// over-masking tolerance (`impl-u66c3-r14-mask-to-last-occurrence`) makes a WRONGLY
    /// widened mask just as F4-silent as the correct one - the digit-exclusion guard
    /// failing open (any of: `ch == '"'` flipped to `!=`, `i > 0` flipped to `i < 0`
    /// (always false for a `usize`), or the `chars[i - 1]` look-back flipped to
    /// `chars[i + 1]`/`chars[i]`) still leaves the real span later in the paragraph
    /// masked either way, so "F4 must stay silent" cannot tell correct from broken. Direct
    /// exact-output assertions on `strip_inline_code` close that gap: with the guard
    /// working, the digit-adjacent `6"` at the very start stays UNEXCLUDED-visible and
    /// only the genuine `"hedge"` span (columns 7-13) is masked; with the guard failing
    /// open, the `6"` itself wrongly becomes the opener and the mask swallows everything
    /// from it through the real span's own close - a different string, not just a
    /// different F4 verdict. The same fixture's real span (opener at a non-zero index,
    /// non-zero, non-one `offset` from `rposition`) also pins the closer-index arithmetic
    /// (`i + 1 + offset` on the `.map` closure): a mutant collapsing the first `+` to `*`
    /// (`i * 1 + offset`, one column short) leaves the real span's own closing quote
    /// wrongly unmasked and visible; a mutant collapsing the second `+` to `*`
    /// (`(i + 1) * offset`) computes an index far past the string's length and panics on
    /// the `mask[i..=close]` slice - both are distinguishable from the correct output.
    #[test]
    fn strip_inline_code_direct_exact_output_pins_the_one_span_per_kind_rule() {
        // Odd count (3 marks): mask from the FIRST mark to the end - the stray makes the
        // paragraph's quote state unknowable, and the invariant outranks recall.
        assert_eq!(
            strip_inline_code("6\" and \"hedge\" tail"),
            "6                  ",
            "an odd double-quote count masks from the first mark to the paragraph end"
        );
        // Even count (2 marks): mask first-through-last only; prose outside survives.
        assert_eq!(
            strip_inline_code("says \"hedge words\" then tail"),
            "says               then tail",
            "an even double-quote count masks first-through-last mark, no more"
        );
        // Kinds are independent: a lone backtick masks to end for the backtick kind,
        // regardless of the balanced quote pair.
        assert_eq!(
            strip_inline_code("a \"q\" then ` code tail"),
            "a     then            ",
            "each delimiter kind computes its own span independently"
        );
        // Backticks pair span by span (specs/112, *The one masker*): two code spans blank
        // pair by pair, and the prose between them stays visible to the scan.
        assert_eq!(
            strip_inline_code("`x` could instead `y` end"),
            "    could instead     end",
            "two backtick spans blank pair by pair, never first-through-last"
        );
    }

    /// Mutation-efficacy gap (round-14 accounting): the loop-continuation index
    /// `i = close + 1` (after a span is fully masked) has no test distinguishing it from
    /// `close` or `close - 1`, because this algorithm's greedy first-opener-to-absolute-
    /// last-occurrence pairing means a redundant backward re-scan into already-masked
    /// territory ordinarily rediscovers the identical final mask (harmless no-op) - EXCEPT
    /// when the span is a zero-width pair (`""`, the opener and closer are adjacent, so
    /// `offset == 0` and `close == i + 1`): there, `close - 1 == i`, so the `+` to `-`
    /// mutant sets the resume index back to the position it started from, re-evaluates
    /// the identical opener, and never advances - an infinite loop, not a silent wrong
    /// answer. This fixture's `""` is the ONLY quote pair present (nothing later to widen
    /// the mask into), isolating exactly that zero-width case: the real code (`+`)
    /// terminates immediately with the two quote characters masked; the mutant hangs.
    /// `close * 1` (the `+` to `*` mutant on the same token, `i = close`) advances by one
    /// less than correct but does not repeat `i` itself, so it does not hang - see the
    /// mutation-accounting DecisionMade for why that specific mutant is JUSTIFIED as
    /// behaviorally equivalent rather than killed by a test.
    #[test]
    fn strip_inline_code_direct_exact_output_pins_a_zero_width_quote_pair() {
        assert_eq!(
            strip_inline_code("quite real \"\" trailing content"),
            "quite real    trailing content",
            "an empty, back-to-back quote pair must mask just the two quote characters and \
             the scan must still terminate (not hang) once past it"
        );
    }

    crate::test_cases! {
        disposition_check_a_stray_unmatched_quote_does_not_unmask_a_later_real_quoted_phrase: assert_silent(
            disposition_advisories("## Design\n\n\
                The gap measured 6\" today, well within tolerance for the current\n\
                build, and the plan states \"we could instead retry\" as the\n\
                documented phrasing, unrelated to the rest of this paragraph.\n"),
            "a real double-quoted disposition phrase must stay exempt even after an earlier \
                 stray unmatched quote mark in the same paragraph - only the stray mark is \
                 spurious, the later span is genuinely quoted; got: ",
        );
    }

    crate::test_cases! {
        /// Round-13 REJECT remedy (`adj-u66c3-r13-role-based-digit-adjacency`,
        /// `sdet-u66c3-r12-closing-quote-digit-adjacency-false-positive`,
        /// `adv-u66c3-r12-confirmed-closing-quote-digit-adjacency-live-repro`): the mirror
        /// defect the round-12 opener-only fix left open on the CLOSER side. Candidacy must
        /// depend on scan ROLE, not merely the character preceding it: once a genuine
        /// (non-digit-adjacent) opener has already been found, ANY later occurrence of the
        /// same delimiter is eligible to close it, including one that happens to sit
        /// immediately after a digit - the algorithm already knows a real span is open at
        /// that point, so it is no longer guessing whether a lone mark is spurious. Before
        /// this fix, a genuinely quoted span whose own closing `"` fell right after a digit
        /// (`"...retry 10"`) could never close - the opener was left unmatched-to-end and,
        /// per the closed-span-only masking design, left completely unmasked - so F4
        /// false-fired on content that is genuinely double-quoted in the source, falsifying
        /// the "quoted or named text can never false-positive" intent (spec.rs:406-407) this
        /// unit has been REJECTed for at rounds 4, 5, 6, 9, 10, 11, and 12. Same fixture
        /// shape as the adjudicator's own round-12 reproduction probe. Paired with the
        /// opener-exclusion test immediately below so both directions of the role-based
        /// predicate are proven together in this round's diff, per the adjudicator's explicit
        /// instruction not to fix and ship one side at a time again.
        disposition_check_a_real_quoted_phrase_whose_closing_quote_follows_a_digit_stays_exempt: assert_silent(
            disposition_advisories("## Design\n\n\
                The plan states \"we could instead retry 10\" as documented, unrelated\n\
                to the rest of this paragraph.\n"),
            "a real double-quoted disposition phrase must stay exempt even when its own \
                 closing quote sits immediately after a digit with no separating whitespace - \
                 the digit-adjacency exclusion is opener-only, a closer must keep pairing \
                 regardless of what precedes it; got: ",
        );
    }

    crate::test_cases! {
        /// Round-13 remedy (`adj-u66c3-r13-role-based-digit-adjacency`): the OPENER
        /// direction, paired with the closer-direction test immediately above. A `"`
        /// immediately after a digit must stay excluded from OPENER candidacy - unchanged
        /// from round-12 - so a stray inches-mark quote can never itself start a span and
        /// thereby steal a later real span's own opening delimiter. Distinct fixture from the
        /// round-10/round-11 tests above (a single stray mark with no other quote earlier to
        /// confuse the read), scanned together with the closer-direction test above so this
        /// round's diff proves the new role-based predicate holds in both directions at once,
        /// not just the direction this round happened to fix.
        disposition_check_digit_adjacent_quote_still_excluded_as_opener: assert_silent(
            disposition_advisories("## Design\n\n\
                The gap measured 6\" today, and the plan states \"we could instead\n\
                retry\" as documented, unrelated to the rest of this paragraph.\n"),
            "a stray digit-adjacent quote must stay excluded as an opener - if it wrongly \
                 opened, it would forward-pair with the real span's own opening quote as its \
                 \"close\", leaving the real quoted hedge phrase unmasked; got: ",
        );
    }

    crate::test_cases! {
        /// Mutation-efficacy gap (round-13 accounting, `mutants.out/outcomes.json`): a mutant
        /// replacing the `i > 0` bounds guard in `is_opener_candidate` with `i >= 0` survived
        /// the suite above unnoticed - `i >= 0` is always true for a `usize`, so the mutant
        /// only diverges from the real guard when `i == 0` AND `chars[0] == '"'`, a case none
        /// of this file's fixtures exercise (every quote in every fixture above is preceded by
        /// at least one other character). At `i == 0` the real code's short-circuit never
        /// evaluates `chars[i - 1]`; the mutant's vacuous `i >= 0` lets evaluation reach
        /// `chars[i - 1]` anyway, which underflows (`0usize - 1`) and panics. This fixture's
        /// very first character, of the whole joined paragraph, is a genuine opening `"` (no
        /// digit, nothing at all, precedes it) - proving both that the real guard correctly
        /// treats a leading quote as a valid opener (this assertion) and, independently
        /// verified by temporarily applying the `i >= 0` mutant and rerunning this exact test,
        /// that the mutant panics here instead.
        disposition_check_a_quote_at_the_very_start_of_a_paragraph_is_a_valid_opener: assert_silent(
            disposition_advisories("## Design\n\n\
                \"we could instead retry\" is the documented approach, unrelated to \
                anything else.\n"),
            "a paragraph that opens with a genuine double quote as its very first \
                 character must treat that quote as a valid opener, not panic on an \
                 out-of-bounds look-back; got: ",
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: a smell phrase inside the `## Notes` section is an explicit,
        /// intentional deferral - it must NOT be flagged.
        disposition_check_is_silent_inside_notes: assert_silent(
            disposition_advisories("## Design\n\nsettled prose, nothing open.\n\n\
                ## Notes (non-criteria)\n\n\
                - worth considering for a later revision, deliberately deferred here.\n"),
            "a smell phrase inside Notes is an explicit deferral, not an open disposition; \
                 got: ",
        );
    }

    /// F4 open dispositions: the Notes exemption ends at the next heading - prose AFTER
    /// Notes is scanned again.
    #[test]
    fn disposition_check_resumes_scanning_after_notes_ends() {
        let text = "## Notes (non-criteria)\n\nworth considering, deferred.\n\n\
            ## Global constraints\n\nit is worth considering here too.\n";
        let advisories = disposition_advisories(text);
        assert_eq!(
            advisories.len(),
            1,
            "only the occurrence AFTER Notes ends must be flagged; got: {advisories:?}"
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: a smell phrase quoted inside a fenced code block or an inline
        /// code span must never false-positive.
        disposition_check_ignores_fenced_and_inline_code: assert_silent(
            disposition_advisories("## Design\n\n\
                ```\nworth considering as literal example text\n```\n\n\
                The config carries `either this or that` as a literal token, unrelated prose.\n"),
            "quoted code must never false-positive; got: ",
        );
        /// The one fence reader reads fences as CommonMark does (`d112-op-seam-items-from-c4`):
        /// a tilde fence is a fenced block, and inside a four-backtick fence neither a tilde
        /// run nor a shorter backtick run closes it, so the smell after both stays code.
        disposition_check_ignores_tilde_fences_and_runs_that_do_not_close_their_fence: assert_silent(
            disposition_advisories("## Design\n\n\
                ~~~\nworth considering as literal example text\n~~~\n\n\
                ````md\n```\n~~~\ncould instead as literal example text\n````\n"),
            "fenced code must never false-positive; got: ",
        );
    }

    /// The one Markdown fence reader, pinned line by line (`d112-op-seam-items-from-c4`): a run
    /// of three or more backticks or tildes opens a block, only a run of the same character at
    /// least as long with nothing after it closes it, both fence lines are inside, an unclosed
    /// block runs to the end, and a backtick run whose rest holds a backtick opens nothing.
    #[test]
    fn fenced_code_lines_reads_fences_as_commonmark_does() {
        let text = "a\n````md\n```\n~~~\nx\n````\nb\n~~~\n```\n~~~\n``` `x` ```\n  ```\ny";
        assert_eq!(
            fenced_code_lines(text),
            [false, true, true, true, true, true, false, true, true, true, false, true, true],
            "fences of {text:?}"
        );
    }

    crate::test_cases! {
        /// F4 open dispositions: a smell phrase inside a Done-when checkbox is attributed to
        /// that criterion.
        disposition_check_attributes_a_hit_inside_a_criterion: assert_attributed(
            disposition_advisories("## Done when\n\n\
                - [ ] the store passes the contract suite\n\
                - [ ] either the recovery path retries or it escalates immediately\n"),
            "F4 disposition",
            "the either...or checkbox must be flagged",
            Some(2),
        );
    }

    crate::test_cases! {
        /// `starts_new_element` recognizes EACH of its five prefix kinds independently
        /// (`d-u66c3-mutation-starts-new-element-gap`): every existing `disposition_advisories`
        /// scenario only ever exercises a "- " dash bullet (the only bullet mark this repo's own
        /// Done-when checkboxes use) or a fence line (which the paragraph loop's separate
        /// `fenced[i]` check already excludes regardless of what this function returns for it),
        /// so mutation testing surfaced three surviving `||` -> `&&` mutants spanning the '#',
        /// '|', and "```" arms of the boolean chain - none of the five-term `||` chain's terms
        /// beyond the first "- "/"* " pair was ever independently proven true on its own. Each
        /// assertion below fixes exactly one term true with the other four false, which
        /// (boolean algebra, since a line's first character satisfies at most one of these five
        /// prefixes) forces every possible single-`||`-mutated-to-`&&` variant of the chain to
        /// disagree with the correct `true` result for at least one assertion here.
        starts_new_element_recognizes_every_prefix_kind_independently: assert_classifies(
            starts_new_element,
            &[
            (
                "- a dash bullet",
                true,
                "dash bullet",
            ),
            (
                "* a star bullet",
                true,
                "star bullet",
            ),
            (
                "# a heading",
                true,
                "heading",
            ),
            (
                "| a table row |",
                true,
                "table row",
            ),
            (
                "```a fence opener",
                true,
                "fence opener",
            ),
            (
                "plain prose with none of the five prefixes",
                false,
                "plain prose must not start a new element",
            ),
            ],
        );
    }

    crate::test_cases! {
        /// Hygiene: a U+2014 em dash is flagged anywhere in the document - Design prose here,
        /// with NO criterion attribution since it sits outside any checkbox.
        hygiene_check_flags_an_em_dash_in_prose: assert_attributed(
            hygiene_advisories("## Design\n\nthe daemon starts \u{2014} then it writes a pidfile.\n"),
            "hygiene",
            "a U+2014 em dash in prose must be flagged",
            None,
        );
    }

    crate::test_cases! {
        /// Hygiene: an em dash INSIDE a Done-when checkbox is attributed to that criterion -
        /// no exemption for criteria, Notes, or code, unlike the disposition check.
        hygiene_check_attributes_a_hit_inside_a_criterion: assert_attributed(
            hygiene_advisories("## Done when\n\n\
                - [ ] the store passes the contract suite\n\
                - [ ] the report renders a summary line \u{2014} appended at the end\n"),
            "hygiene",
            "the em dash inside criterion 2 must be flagged",
            Some(2),
        );
    }

    /// `line_criterion` attributes a continuation line to its checkbox regardless of
    /// indentation - even a plain line back at the checkbox's own margin (no indent at
    /// all), which the pre-fix version wrongly excluded. Pins the round-1 regression fix:
    /// [`criterion_block_boundary`] (and therefore `line_criterion`, which now shares it)
    /// never gates on indent - only a blank line, a heading, or the next checkbox closes a
    /// block, matching [`extract_criteria`]'s own JOINING RULE exactly.
    #[test]
    fn line_criterion_attributes_a_same_margin_continuation_line() {
        let text = "- [ ] the store passes the contract suite\n\
                     a line back at the same margin\n";
        assert_eq!(line_criterion(text), vec![Some(1), Some(1)]);
    }

    /// `line_criterion` closes a checkbox's block on a BLANK LINE, unconditionally - even
    /// when the next non-blank line is indented enough that an indent-only rule would have
    /// reattached it. Pins the round-1 regression fix: the pre-fix walk pushed `None` for
    /// the blank line itself but never reset its `open` state, so an indented line after a
    /// blank line could wrongly reattach to the prior checkbox.
    #[test]
    fn line_criterion_closes_the_block_on_a_blank_line_even_before_an_indented_line() {
        let text = "- [ ] the store passes the contract suite\n\
                     \n\
                     \x20\x20unrelated indented prose, not part of the criterion\n";
        assert_eq!(line_criterion(text), vec![Some(1), None, None]);
    }

    /// A markdown heading carries at most six `#`s (CommonMark); seven or more - even
    /// followed by a space, which otherwise looks exactly like a heading - is NOT one, so
    /// it can never open (or close) a `## Notes` section by accident.
    #[test]
    fn heading_level_rejects_more_than_six_hashes() {
        assert_eq!(heading_level("####### Notes"), None);
    }

    /// Hygiene: a document with no em dash draws no hygiene advisory.
    #[test]
    fn hygiene_check_is_silent_without_an_em_dash() {
        let text = "## Design\n\nplain hyphen-only prose, no unicode dash at all.\n";
        assert!(hygiene_advisories(text).is_empty());
    }

    /// spec_lint_advisories is the ONE combined surface `cmd_validate` calls: on a fixture
    /// carrying all four Done-when-c3 defect kinds (a multi-behavior criterion, an
    /// ownerless criterion among three-plus, a disposition smell, and an em dash), it
    /// reports each with a criterion and a field-guide class, and stays silent on a clean
    /// fixture.
    #[test]
    fn spec_lint_advisories_reports_every_defect_with_its_criterion_and_class() {
        let text = "# Widget\n\n## Done when\n\n\
            - [ ] the daemon starts on boot, and it writes a pidfile, and it rotates the log \
            nightly. This criterion OWNS the startup sequence.\n\
            - [ ] the store passes the contract suite\n\
            - [ ] either the recovery path retries or it escalates immediately. This \
            criterion OWNS the recovery path.\n\
            - [ ] the report renders a trailing summary line \u{2014} appended at the end. \
            This criterion OWNS the summary render.\n";
        let advisories = spec_lint_advisories(text);

        let shape_hit = advisories
            .iter()
            .find(|a| a.detail.contains("multi-behavior"))
            .expect("criterion 1's multi-behavior defect must be reported");
        assert_eq!(shape_hit.class, "F2 bundling");

        let ownership_hit = advisories
            .iter()
            .find(|a| a.class == "F1 ownership")
            .expect("criterion 2's missing OWNS sentence must be reported");
        assert_eq!(ownership_hit.criterion, Some(2));

        let disposition_hit = advisories
            .iter()
            .find(|a| a.class == "F4 disposition")
            .expect("criterion 3's either...or smell must be reported");
        assert_eq!(disposition_hit.criterion, Some(3));

        let hygiene_hit = advisories
            .iter()
            .find(|a| a.class == "hygiene")
            .expect("criterion 4's em dash must be reported");
        assert_eq!(hygiene_hit.criterion, Some(4));

        // Every advisory prints with SOME class label (never blank).
        for a in &advisories {
            assert!(!a.class.is_empty());
            assert!(!a.to_string().is_empty());
        }
    }

    crate::test_cases! {
        /// spec_lint_advisories reports a clean fixture (three-plus criteria, each carrying an
        /// OWNS sentence, single-behavior, no smells, no em dash) as fully clean.
        spec_lint_advisories_is_silent_on_a_clean_fixture: assert_silent(
            spec_lint_advisories("# Widget\n\n## Done when\n\n\
                - [ ] the store passes the contract suite. This criterion OWNS the contract \
                coverage.\n\
                - [ ] the graph projector supersedes an older decision. This criterion OWNS the \
                supersede path.\n\
                - [ ] the conductor integrates an approved unit. This criterion OWNS the \
                integration step.\n"),
            "a fully clean fixture must draw no advisory; got: ",
        );
    }

    /// Determinism: calling spec_lint_advisories twice on the same text yields identical
    /// output (no map iteration / unordered collection anywhere in the pipeline).
    #[test]
    fn spec_lint_advisories_is_deterministic() {
        let text = "## Done when\n\n\
            - [ ] the daemon writes a pidfile, and it rotates the log, and it archives it\n\
            - [ ] the store passes the contract suite\n\
            - [ ] either it retries or it escalates \u{2014} immediately\n";
        assert_eq!(spec_lint_advisories(text), spec_lint_advisories(text));
    }

    // -----------------------------------------------------------------------------------
    // Spec 112 (unit c3): THE VALIDATE TELLS - F10 twin measured surface, F11 identity claim
    // without a comparison surface, F11 identity claim with no removal corner - and the
    // backtick pair rule of the one masker they read through. Pinned at the pure
    // `spec_lint_advisories` seam, each tell read back through its class label.
    // -----------------------------------------------------------------------------------

    /// The rendered advisories of `class` that `spec_lint_advisories` reports on `text`.
    fn tells(text: &str, class: &str) -> Vec<String> {
        spec_lint_advisories(text)
            .into_iter()
            .filter(|a| a.class == class)
            .map(|a| a.to_string())
            .collect()
    }

    const F10: &str = "F10 landing-order circularity";
    const F11: &str = "F11 undecided removal";
    const NO_SURFACE: &str =
        "identity claim names no comparison surface; name the bytes, projection or ordering it \
         is compared on";
    const NO_REMOVAL: &str =
        "identity claim while no Design or Notes line decides removal; decide in Design what a \
         later generation that drops a fact does to it";

    /// The rendered F10 advisory on criterion `later` naming `earlier` and `span`.
    fn twin(later: usize, span: &str, earlier: usize) -> String {
        format!(
            "F10 landing-order circularity (criterion {later}): twin measured surface `{span}` \
             with criterion {earlier}; if either lands first without the other, does its own \
             text hold? simulate the landing order and split ownership at the seam in Design"
        )
    }

    /// The rendered F11 advisory on criterion `n` carrying `detail` ([`NO_SURFACE`] or
    /// [`NO_REMOVAL`]).
    fn f11(n: usize, detail: &str) -> String {
        format!("F11 undecided removal (criterion {n}): {detail}")
    }

    /// A spec whose Design decides removal, so only `criteria` can draw a tell.
    fn decided_spec(criteria: &[&str]) -> String {
        let mut text =
            String::from("# W\n\n## Design\n\nA dropped link is decided here.\n\n## Done when\n\n");
        for c in criteria {
            text.push_str(&format!("- [ ] {c} This criterion OWNS it.\n"));
        }
        text
    }

    /// `spec_lint_advisories` on [`decided_spec`] over `criteria` reports exactly `expected`
    /// (rendered, in order) under `class`.
    fn assert_decided_tells(criteria: &[&str], class: &str, expected: &[String]) {
        assert_eq!(tells(&decided_spec(criteria), class), expected);
    }

    crate::test_cases! {
        /// Criterion 1's measure word ("reads no") sits between two backtick spans: the pair
        /// rule leaves it visible, where one span from first to last mark would mask it.
        twin_tell_names_the_later_criterion_the_earlier_one_and_the_shared_span: assert_decided_tells(
            &["`rigger step` reads no `derived` event.", "`rigger step` costs at most one read."],
            F10,
            &[twin(2, "rigger step", 1)],
        );
        /// A span shared by three criteria yields one advisory per pair.
        twin_tell_reports_one_advisory_per_pair_of_criteria_sharing_a_span: assert_decided_tells(
            &[
                "`store` appends one event.",
                "`store` appends two events.",
                "`store` appends three events.",
            ],
            F10,
            &[twin(2, "store", 1), twin(3, "store", 1), twin(3, "store", 2)],
        );
        /// Two shared spans draw one advisory each, in byte order, however often a criterion
        /// repeats one.
        twin_tell_reports_each_shared_span_once_in_byte_order: assert_decided_tells(
            &[
                "`b` and `a` costs one read, and `b` appends once.",
                "`a` and `b` and `c` costs one read.",
            ],
            F10,
            &[twin(2, "a", 1), twin(2, "b", 1)],
        );
        /// The measure word must sit in the span's own sentence (`. ` boundaries).
        twin_tell_needs_the_measure_word_in_the_spans_own_sentence: assert_decided_tells(
            &["`store` appends one event.", "`store` is opened. It costs one read."],
            F10,
            &[],
        );
        /// After a pair, an unpaired last backtick names no span: only the paired `s` is a
        /// twin, never the unpaired tail.
        twin_tell_names_no_span_for_an_unpaired_last_backtick: assert_decided_tells(
            &["`s` appends `tail one.", "`s` appends `tail one."],
            F10,
            &[twin(2, "s", 1)],
        );
        /// An unpaired last backtick after a pair blanks to its sentence end, so a measure
        /// word after it is hidden and criterion 1 measures nothing.
        twin_tell_does_not_see_a_measure_word_after_an_unpaired_backtick_that_follows_a_pair: assert_decided_tells(
            &["`s` is `odd appends one.", "`s` appends two."],
            F10,
            &[],
        );
        /// The blank of an unpaired backtick stops at its sentence end, so the next sentence's
        /// span and measure word are seen.
        twin_tell_sees_the_sentence_after_an_unpaired_backtick: assert_decided_tells(
            &["`s` is `odd. `s` appends one.", "`s` appends two."],
            F10,
            &[twin(2, "s", 1)],
        );
        /// The blank of an odd count of quote marks stops at its sentence end, so the next
        /// sentence's span and measure word are seen.
        twin_tell_sees_the_sentence_after_an_odd_quote_mark: assert_decided_tells(
            &["`s` is \"odd. `s` appends one.", "`s` appends two."],
            F10,
            &[twin(2, "s", 1)],
        );
        /// A double-backtick span is one span whose text is the surface it names, never an
        /// empty surface, so it twins with the same surface spelled in single backticks.
        twin_tell_reads_a_double_backtick_span_as_the_surface_it_delimits: assert_decided_tells(
            &["``store`` appends one event.", "`store` appends two events."],
            F10,
            &[twin(2, "store", 1)],
        );
        /// A measure word inside a code span is masked, so it measures nothing.
        twin_tell_does_not_see_a_measure_word_inside_a_code_span: assert_decided_tells(
            &["`s` sets `exactly` one.", "`s` sets `exactly` two."],
            F10,
            &[],
        );
        /// A measure word between two quoted spans is masked and not seen (accepted): quoted
        /// text keeps one span from the first quote mark through the last.
        twin_tell_does_not_see_a_measure_word_between_two_quoted_spans: assert_decided_tells(
            &["`s` sets \"a\" exactly \"b\".", "`s` sets \"a\" exactly \"b\"."],
            F10,
            &[],
        );
        /// Two offending sentences in one criterion still draw one advisory.
        identity_tell_fires_once_per_criterion_on_a_claim_naming_no_comparison_surface: assert_decided_tells(
            &[
                "the rebuild is identical to the original. The log equals the copy.",
                "the daemon starts.",
                "the export is the same as the import.",
            ],
            F11,
            &[f11(1, NO_SURFACE), f11(3, NO_SURFACE)],
        );
        /// An identity word inside a code span is masked, so it claims nothing.
        identity_tell_does_not_see_an_identity_word_inside_a_code_span: assert_decided_tells(
            &["the `identical` flag is set."],
            F11,
            &[],
        );
    }

    /// `strip_inline_code` blanks `text` to exactly `masked`, and `code_spans` reads exactly
    /// `spans` from it: the masker and the span reader pair backtick runs by one rule.
    fn assert_backtick_runs(text: &str, masked: &str, spans: &[&str]) {
        assert_eq!(strip_inline_code(text), masked, "masked {text:?}");
        assert_eq!(code_spans(text), spans, "spans of {text:?}");
    }

    crate::test_cases! {
        /// Spec 112, *The one masker* (`d112-op-backtick-run-pairing`): a run of two backticks
        /// opens a span that the next run of two closes, so the span blanks through both runs
        /// and reads as its text; the character right after the closing run stays visible.
        backtick_runs_mask_a_double_backtick_span_as_one_span: assert_backtick_runs(
            "a``x``y z",
            "a     y z",
            &["x"],
        );
        /// Single backticks inside a double-backtick span are its text, as Markdown nests
        /// them: only the closing run of two ends the span, and the one padding space each
        /// side of the nested span is stripped from its content.
        backtick_runs_read_single_backticks_inside_a_double_backtick_span_as_text: assert_backtick_runs(
            "`` `a` `` b",
            "          b",
            &["`a`"],
        );
        /// A span's content is read as CommonMark reads it (`d112-op-code-span-padding`): one
        /// leading and one trailing space are stripped when the text between the runs begins
        /// and ends with a space and is not all spaces; an all-space span, or one padded on
        /// one side only, reads as is.
        backtick_runs_strip_one_padding_space_each_side_of_a_padded_span: assert_backtick_runs(
            "` a `, `  b  `, `  `, ` c`",
            "     ,        ,     ,     ",
            &["a", " b ", "  ", " c"],
        );
        /// A run with no later run of its length blanks to the end of the masked text and
        /// names no span, whatever shorter runs follow it.
        backtick_runs_blank_an_unclosed_run_to_the_end_past_shorter_runs: assert_backtick_runs(
            "x ``a` b `c` d",
            "x             ",
            &[],
        );
        /// Spans of different widths pair independently and in order, and an unclosed last
        /// run blanks to the end; prose between the spans stays visible.
        backtick_runs_pair_each_width_in_order_and_blank_an_unclosed_last_run: assert_backtick_runs(
            "`a`, ``b``, `c d",
            "   ,      ,     ",
            &["a", "b"],
        );
        /// A stray single backtick pairs with the opener of the next single-backtick span,
        /// passing over a double-backtick span as its text, so that span's own text is
        /// linted and its closing mark blanks to the end.
        backtick_runs_pair_a_stray_backtick_with_the_next_run_of_its_width: assert_backtick_runs(
            "`x ``y`` `z` w",
            "          z   ",
            &["x ``y`` "],
        );
    }

    #[test]
    fn twin_tell_matches_every_measure_word_whole_word_and_case_insensitively() {
        for word in [
            "exactly",
            "ZERO",
            "At Most",
            "no more than",
            "reads no",
            "Costs",
            "materializes",
            "APPENDS",
        ] {
            let first = format!("`s` {word} one.");
            let second = format!("`s` {word} two.");
            let text = decided_spec(&[&first, &second]);
            assert_eq!(
                tells(&text, F10),
                [twin(2, "s", 1)],
                "measure word {word:?}"
            );
        }
        let text = decided_spec(&["`s` zeroed one.", "`s` zeroed two."]);
        assert_eq!(
            tells(&text, F10),
            Vec::<String>::new(),
            "a measure word inside a longer word is no measure word"
        );
    }

    #[test]
    fn identity_tell_matches_every_identity_word_whole_word_and_case_insensitively() {
        for word in [
            "IDENTICAL",
            "Byte-Identical",
            "equal to",
            "equals",
            "The Same As",
        ] {
            let claim = format!("the rebuild is {word} the original.");
            let text = decided_spec(&[&claim]);
            assert_eq!(
                tells(&text, F11),
                [f11(1, NO_SURFACE)],
                "identity word {word:?}"
            );
        }
        for near_miss in [
            "the rebuild is unequal to the original.",
            "the rebuild is the same asset.",
            "the rebuild is near-identical.",
        ] {
            let text = decided_spec(&[near_miss]);
            assert_eq!(tells(&text, F11), Vec::<String>::new(), "{near_miss:?}");
        }
    }

    #[test]
    fn identity_tell_is_silenced_by_each_comparison_surface_word_in_the_same_sentence() {
        for surface in [
            "projection",
            "Wire Form",
            "compared on",
            "COMPARISON SURFACE",
            "bytes of",
            "ordered by",
        ] {
            let claim = format!("the rebuild is identical, its {surface} pinned.");
            let text = decided_spec(&[&claim]);
            assert_eq!(
                tells(&text, F11),
                Vec::<String>::new(),
                "surface {surface:?}"
            );
        }
        let text = decided_spec(&["the rebuild is identical. Its projection is pinned."]);
        assert_eq!(
            tells(&text, F11),
            [f11(1, NO_SURFACE)],
            "a comparison surface in another sentence does not name this claim's surface"
        );
    }

    #[test]
    fn removal_tell_fires_on_every_identity_criterion_when_no_design_or_notes_line_decides_removal()
    {
        let text = "# W\n\n## Design\n\nThe rebuild reads the log.\n\n\
            ## Done when\n\n\
            - [ ] the rebuild is identical, compared on the projection. This criterion OWNS it.\n\
            - [ ] the daemon starts and no longer stops. This criterion OWNS it.\n\
            - [ ] the export equals the import, compared on its bytes. The copy equals it, \
            compared on the projection. This criterion OWNS it.\n\n\
            ## Global constraints\n\n- A dropped fact is out of scope here.\n";
        assert_eq!(tells(text, F11), [f11(1, NO_REMOVAL), f11(3, NO_REMOVAL)]);
    }

    #[test]
    fn removal_tell_is_silenced_by_each_removal_word_on_a_design_or_notes_line() {
        for word in [
            "drop",
            "DROPS",
            "dropped",
            "Removed",
            "removal",
            "absent",
            "deleted",
            "No Longer",
        ] {
            for section in ["## Design", "## Notes (non-criteria)", "### DESIGN"] {
                let text = format!(
                    "# W\n\n{section}\n\nA fact `{word}` here.\n\n## Done when\n\n\
                     - [ ] the rebuild is identical, compared on the projection. This \
                     criterion OWNS it.\n"
                );
                assert_eq!(
                    tells(&text, F11),
                    Vec::<String>::new(),
                    "{word:?} under {section:?}"
                );
            }
        }
        let fenced = "# W\n\n## Design\n\n```\ndeleted\n```\n\n## Done when\n\n\
            - [ ] the rebuild is identical, compared on the projection. This criterion OWNS it.\n";
        assert_eq!(
            tells(fenced, F11),
            Vec::<String>::new(),
            "a fenced Design line decides removal too"
        );
    }

    #[test]
    fn removal_tell_reads_a_design_section_to_the_next_heading_of_its_own_level() {
        let claim = "## Done when\n\n- [ ] the rebuild is identical, compared on the projection. \
            This criterion OWNS it.\n";
        let fires = |design: &str| tells(&format!("# W\n\n{design}\n\n{claim}"), F11);
        assert_eq!(
            fires("## Design\n\nok.\n\n### Notes on it\n\nok.\n\n### Later\n\nA dropped fact."),
            Vec::<String>::new(),
            "a subsection after a nested Notes heading is still the Design section's"
        );
        assert_eq!(
            fires("## Design\n\n### Sub\n\nA dropped fact."),
            Vec::<String>::new(),
            "a deeper heading stays inside the Design section"
        );
        assert_eq!(
            fires("## Design\n\nok.\n\n## Other\n\nA dropped fact."),
            [f11(1, NO_REMOVAL)],
            "a heading of the same level ends the Design section"
        );
        assert_eq!(
            fires("### Design\n\nok.\n\n## Other\n\nA dropped fact."),
            [f11(1, NO_REMOVAL)],
            "a shallower heading ends the Design section"
        );
    }

    #[test]
    fn the_tells_are_silent_on_a_spec_with_no_criteria() {
        let text = "# W\n\n## Design\n\n`s` costs exactly one read and is identical.\n";
        assert_eq!(tells(text, F10), Vec::<String>::new());
        assert_eq!(tells(text, F11), Vec::<String>::new());
    }
}
