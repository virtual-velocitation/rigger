//! The graph QUERY ENGINE (spec 93 criterion 5, THE QUERY ENGINE MOVES WITH THE OPS): pure reads
//! over an already-projected [`Graph`], relocated here from `dash.rs` so the console core (a
//! `core`-only, dependency-free surface that also builds for `wasm32-unknown-unknown`) can answer
//! the SAME KG queries the dashboard's HTTP route already serves, without a second implementation
//! reimplemented in JavaScript. `dash.rs` stays wholly behind the `store` feature (it owns HTTP
//! serving only) and calls these functions for every one of its `/api/graph` views; nothing here
//! reads the store, spawns a process, or touches the clock - every input arrives as an argument.
//!
//! [`neighborhood`], [`card`], [`path`], [`clustered_overview`], and [`cluster_detail`] are the
//! five relocated functions THE QUERY ENGINE MOVES WITH THE OPS names, with their [`Lens`],
//! [`Neighborhood`], and [`ClusterOverview`] result types; [`search`] is authored beside them as
//! the sixth, new pure query. [`graph_load`]/[`graph_query`] are the two ops criterion 5 owns
//! (`"the graph ops of criterion 5 ARE this relocated engine plus the two new queries behind
//! graph_load/graph_query"`): stateless, so the console member crate (criterion 2) and the status
//! parity fold (criterion 4) wire the `graph_load`/`graph_query` op NAMES to these functions
//! without owning their logic - no other unit touches them.
//!
//! Every other pure helper `neighborhood`/`card`/`clustered_overview`/`cluster_detail` need
//! (`Buckets`, `fold_buckets`, `member_set`, `memory_rail`, ...) moved with them rather than being
//! duplicated for `dash.rs`'s own `reproject`/`reproject_derived`/`reproject_files` (the SUBJECT x
//! LENS re-projection, which stays HTTP-side because it is not one of the five named queries): they
//! are `pub(crate)` here and `dash.rs` calls them by their new path, so there remains exactly ONE
//! bucket-fold authority, never two reconciled after the fact.

use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::community::{self, COMMUNITY_ID_PREFIX};
use crate::concepts::CONCEPT_ID_PREFIX;
use crate::contextgraph::{
    is_call_target, Edge, Error, Graph, Node, KIND_ARCH_DECISION, KIND_ARTIFACT, KIND_CODE_ENTITY,
    KIND_COMMUNITY, KIND_CONCEPT, KIND_DECISION, KIND_DESIGN_DOC, KIND_FILE, KIND_FINDING,
    KIND_HANDBOOK_RULE, KIND_LESSON, KIND_RATIONALE, PLACEHOLDER_SIGIL, REL_ABOUT, REL_GOVERNS,
    REL_IN_COMMUNITY, REL_REALIZES,
};
use crate::eventstore::Position;
use crate::test_view::TESTS_ATTR;

/// The default hop bound for a seeded [`neighborhood`] walk (spec 30 c5) - the same breadth an
/// agent's own blast-radius grounding walk uses (`subgraph` calls it, and `rigger graph --around`
/// calls it), so a reader's default breadth is the same the run grounds on.
pub const DEFAULT_GRAPH_DEPTH: i64 = 2;

/// The upper bound on a [`neighborhood`] walk's `depth`, so an over-large (or hostile) request can
/// never make the in-memory walk churn the whole graph. A neighborhood detail view needs only a
/// few hops; the run itself grounds at depth 2.
pub const MAX_GRAPH_DEPTH: i64 = 6;

/// The GOD-NODE degree threshold (spec 30 c6): a node whose degree WITHIN the returned neighborhood
/// is STRICTLY above this is a high-degree hub a reader flags. A neighborhood detail view is a
/// handful of nodes, so a node wired to more than this many of its in-view neighbors dominates the
/// picture and is worth calling out; a leaf or an ordinary chain node stays well under it.
pub const GOD_NODE_DEGREE_THRESHOLD: usize = 5;

/// The human-readable label of a graph node: its `summary` (a decision / finding), else its `title`
/// (a design-doc / rule), else its `name` (a code entity), else its id. ONE label authority every
/// query below reads, never a re-invented derivation.
pub fn node_label(node: &Node) -> String {
    for key in ["summary", "title", "name"] {
        if let Some(v) = node.attrs.get(key) {
            if !v.is_empty() {
                return v.clone();
            }
        }
    }
    node.id.clone()
}

// ---------------------------------------------------------------------------
// The whole-graph exploration fold (spec 42 c1): [`cluster_key`] folds EVERY graph node into one
// super-node bucket, so a reader can render a 7k-node graph as a few dozen clusters instead of
// node-for-node. A node whose id NAMES A FILE under its kind's arm of [`node_file`]'s table
// clusters by that file's DIRECTORY (its module); a directory-less (repo-root) path falls back to
// the `(root)` bucket. Every node whose id names no file under its kind's arm - every dev-loop
// node, and an id of a file-naming kind that names none (a `::`-less code entity, an
// extensionless design doc) - clusters by its KIND. The fold is a pure function of `(id, kind)`,
// so a given graph yields one stable overview (the determinism the spec requires by
// construction). This is the fold KEY only; the overview and drill aggregations (c2, c3) consume
// it.
// ---------------------------------------------------------------------------

/// The bucket a directory-less (repo-root) path id folds to, since it names a file with no parent
/// module. A `(root)` sentinel - the parentheses keep it from ever colliding with a real directory
/// name - so the overview can name and colour the repo-root cluster like any other.
pub const CLUSTER_ROOT: &str = "(root)";

/// Fold a graph node `(id, kind)` into its exploration super-node bucket (spec 42 c1).
///
/// A node whose id NAMES A FILE clusters by that file's DIRECTORY (its module); a directory-less
/// (repo-root) file falls back to [`CLUSTER_ROOT`]. Every other node clusters by its `kind`. The
/// file an id names is [`node_file`]'s, read by its kind's arm of that table: a code entity
/// `<file>::<path>` names the part before the first `::` whatever it looks like (`Makefile::all`
/// names `Makefile`) and a `::`-less one names none; a file node names its whole path; a
/// design-doc, arch-decision, handbook-rule, rationale or artifact id names the part before its
/// first `#` when its last segment carries an extension, and none otherwise; every other kind
/// names none, a dotted id (`v1.2-choice`) included. The fold is a pure, total function of
/// `(id, kind)`, so a given graph folds to one stable set of buckets (the determinism the
/// exploration view relies on).
pub fn cluster_key(id: &str, kind: &str) -> String {
    match node_file(kind, id) {
        // A file-bearing id clusters by the file's DIRECTORY (its module); a directory-less repo-root
        // file -> `(root)`.
        Some(file) => match file.rsplit_once('/') {
            Some((dir, _)) if !dir.is_empty() => dir.to_string(),
            _ => CLUSTER_ROOT.to_string(),
        },
        // An id naming no file under its kind's arm of `node_file`: cluster by its KIND.
        None => kind.to_string(),
    }
}

/// The FILE an id of kind `kind` names (spec 119), by one kind table over the sixteen graph kinds:
///
/// | kind | file |
/// | --- | --- |
/// | `code-entity` | [`split_id`]'s file half; `None` when the id holds no `::` or its file half is empty |
/// | `file` | [`split_id`]'s file half, its whole path whatever its last segment (`src/utils/Makefile`) |
/// | `design-doc`, `arch-decision`, `handbook-rule`, `rationale`, `artifact` | [`file_of`] |
/// | `finding`, `lesson`, `decision`, `unit`, `agent`, `gate`, `stage`, `community`, `concept` | `None` |
///
/// So `Makefile::all` names `Makefile`, while a dotted id of a kind naming no file (a decision
/// `v1.2-choice`) names none. The ONE file read [`cluster_key`] (which folds to the file's
/// DIRECTORY), the files lens ([`whole_graph_lens_key`]), [`card`], [`member_file`], `dash.rs`'s
/// `reproject_files` and the console map's district all take. Pure and total.
pub fn node_file<'a>(kind: &str, id: &'a str) -> Option<&'a str> {
    match kind {
        KIND_CODE_ENTITY => match split_id(id) {
            (file, Some(_)) if !file.is_empty() => Some(file),
            _ => None,
        },
        KIND_FILE => Some(split_id(id).0),
        KIND_DESIGN_DOC | KIND_ARCH_DECISION | KIND_HANDBOOK_RULE | KIND_RATIONALE
        | KIND_ARTIFACT => file_of(id),
        _ => None,
    }
}

/// The file a node is a MEMBER of (spec 119, THE MEMBER RULE): [`node_file`] of a `code-entity`
/// node carrying a non-empty `name` ([`node_name`]), a definition however deeply nested, and
/// `None` for any other node - a placeholder, a bare parent, a bare caller, a flat id a
/// knowledge assertion holds and a non-`code-entity` node whose id holds `::` (an `artifact`)
/// alike. Membership reads no edge: a file's members are the named code entities its id range
/// holds, whatever `CONTAINS` reaches them. The one rule [`member_set`]'s file arm,
/// [`neighborhood_of`]'s member hops, the conductor's file of a definition and the store's
/// `member_sql()` read.
pub fn member_file(node: &Node) -> Option<&str> {
    if node.kind != KIND_CODE_ENTITY {
        return None;
    }
    node_name(node)?;
    node_file(KIND_CODE_ENTITY, &node.id)
}

/// The FILE PATH a path-shaped id names, or `None` when the id names no file: the file half
/// [`node_file`] reads for a design doc, an architecture decision, a handbook rule, a rationale
/// anchor or an artifact.
///
/// An id is reduced to a file path by taking [`split_id`]'s file half, then stripping a rationale /
/// doc-section `#...` suffix ([`sans_anchor`]; a plain path id survives both untouched). The reduced path names a file
/// iff its LAST segment carries an extension: a `.` with a non-empty stem AND a non-empty suffix - so
/// a dotfile like `.gitignore` (whose only `.` is leading) is NOT a file, and an extensionless
/// path like `docs/README` never is either. A file path contains neither `::` nor `#`, so the
/// cuts leave a plain path untouched. Pure and total.
pub fn file_of(id: &str) -> Option<&str> {
    let file = sans_anchor(split_id(id).0);
    let last_segment = file.rsplit_once('/').map_or(file, |(_, seg)| seg);
    let names_a_file = last_segment
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty());
    names_a_file.then_some(file)
}

/// `path` without one trailing `:line` or `:line-line` suffix: a line, or a `from-to` span of
/// lines, each a non-empty run of ASCII digits. A suffix of any other shape (`x.rs:`, `x.rs:-20`,
/// `x.rs:12-`, `x.rs:1-2-3`, `x.rs:1a`) is part of the path as written. The one read of a line
/// citation in the graph: [`referenced_id`] and the grounder's path a design-doc mention names both
/// read it. A run's base check cuts looser, at the first `:` ([`crate::spec::path_tokens`]).
pub fn sans_line_span(path: &str) -> &str {
    let is_line_span = |s: &str| {
        let (from, to) = s.split_once('-').unwrap_or((s, s));
        is_line_number(from) && is_line_number(to)
    };
    match path.rsplit_once(':') {
        Some((file, span)) if is_line_span(span) => file,
        _ => path,
    }
}

/// Whether `n` is written as a line's number: a non-empty run of ASCII digits.
fn is_line_number(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
}

/// The node id a record's reference names - an entry of a decision's `governs` or of a lesson's or
/// finding's `about`: the FILE when the reference cites a line or a span of lines of one
/// (`tests/x.rs:12` and `tests/x.rs:12-20` give `tests/x.rs`), so a record citing `file:line` is
/// about that file; the reference as written otherwise. A reference cites lines of a file only
/// when [`sans_line_span`] leaves a path [`file_of`] reads as a whole file and holding no other
/// `:`, so a code-entity path (`a.rs::f`), a record id, a section name or an extensionless name
/// (`stage:12`) is never cut. Every reader matching a record's references against files reads it:
/// the graph's record fold, the side-car's peer scope, the review metrics, the canary's catch, the
/// playbook triggers, the dash's graph seeds, the spec a decision governs, the test of a place
/// within a part ([`is_within`]) and the places on a record's page.
pub fn referenced_id(reference: &str) -> &str {
    let path = sans_line_span(reference);
    match file_of(path) {
        Some(file) if file == path && !path.contains(':') => path,
        _ => reference,
    }
}

/// Whether `place`, a reference a record names, is the part `part` or is inside it (spec 304): the id it
/// names ([`place_id`]) is the part's own, or the part's followed by `::` or `/` and more, as a
/// definition's is by its file's, a method's by its type's and a file's by a folder's above it; or,
/// where the part is a definition, by `.` and more, as a field's is by its type's; or, where the part
/// is a file, by `#` and more ([`is_anchor_in`]).
pub fn is_within(place: &str, part: &str) -> bool {
    let part = place_id(part);
    let is_definition = split_id(part).1.is_some();
    let inside = |rest: &str| {
        let more = (rest.strip_prefix("::"))
            .or_else(|| rest.strip_prefix('/'))
            .or_else(|| rest.strip_prefix('.').filter(|_| is_definition));
        more.is_some_and(|more| !more.is_empty())
    };
    place_id(place)
        .strip_prefix(part)
        .is_some_and(|rest| rest.is_empty() || inside(rest))
        || is_anchor_in(place, part)
}

/// Whether `place`, a reference a record names, is written with `#` after the file `file`: a section of
/// a document (`docs/d.md#why`) or a rationale line (`src/a.rs#L2`). A file is what [`file_of`] reads
/// whole; only a file has lines, so a line's anchor counts after a name with no extension too
/// (`Makefile#L2`). An id does not say whether such a name is a file's, so a line's anchor written after
/// a folder's name or a record's id counts too; the graph writes none.
pub fn is_anchor_in(place: &str, file: &str) -> bool {
    let file = place_id(file);
    let anchor = (place_id(place).strip_prefix(file)).and_then(|rest| rest.strip_prefix('#'));
    anchor.is_some_and(|anchor| {
        let is_line = anchor.strip_prefix('L').is_some_and(is_line_number);
        let is_plain = split_id(file).1.is_none() && !file.contains('#');
        !anchor.is_empty() && (file_of(file) == Some(file) || is_line && is_plain)
    })
}

/// Whether `place`, a reference a record names, is the part `part` itself ([`place_id`]), whatever line
/// of it each cites.
pub fn is_same_place(place: &str, part: &str) -> bool {
    place_id(place) == place_id(part)
}

/// The id `reference` names ([`referenced_id`]), less any `./` a path may be written with before it and
/// the slash a folder may be written with after it.
fn place_id(reference: &str) -> &str {
    (referenced_id(reference).trim_start_matches("./")).trim_end_matches('/')
}

/// The file an id alone names, whatever its kind: what [`node_file`] gives of a node of that id where
/// its kind names a file. It is the text before the first `::` where the id holds one, however that
/// looks, and [`file_of`] elsewhere.
pub fn file_named(id: &str) -> Option<&str> {
    match split_id(id) {
        (file, Some(_)) => Some(file).filter(|file| !file.is_empty()),
        _ => file_of(id),
    }
}

/// The ONE cut of a node id (spec 119): its file half, the text before its first `::` (the whole
/// id when it holds none), and its rest half, the text after that `::` (`Some("")` for `a.rs::`,
/// `None` when the id holds no `::`). The domain owns the id format `<file>::<path>`, and this is
/// its in-memory cut: [`node_file`], [`file_of`], [`file_named`] and [`leaf_of`] read it, the store's show site
/// and candidates taking their file from [`node_file`]; the store spells the file half in SQL
/// over its id range and as a cut at the first `::`, which its test holds to this one.
pub fn split_id(id: &str) -> (&str, Option<&str>) {
    match id.split_once("::") {
        Some((file, rest)) => (file, Some(rest)),
        None => (id, None),
    }
}

/// `file`, the file half of an id ([`split_id`]) or a path a document mentions, without the `#` and what
/// follows it: a section of a document, or a line of a file.
pub fn sans_anchor(file: &str) -> &str {
    file.split_once('#').map_or(file, |(file, _)| file)
}

/// The leaf an id alone names (spec 119): [`split_id`]'s rest half less exactly one leading
/// [`PLACEHOLDER_SIGIL`] (`<file>::%x` gives `x`, `<file>::%%x` gives `%x`), the qualified name as
/// written for a placeholder keyed by one (spec 117: `<file>::%T.x` gives `T.x`, whose leaf is
/// [`path_leaf`]'s `x`), `None` for an id holding no `::` and for a rest half not beginning with
/// the sigil (`<file>::x`, a definition's or a bare node's id): the one decision of what is a
/// placeholder. Read only where an id is all a reader holds; a reader holding a node reads
/// [`node_leaf`].
pub fn leaf_of(id: &str) -> Option<&str> {
    split_id(id).1?.strip_prefix(PLACEHOLDER_SIGIL)
}

/// The name a placeholder `id` is keyed by ([`leaf_of`]) cut into its qualifier and its leaf
/// ([`split_path`]): `<file>::%T.x` gives `T` and `x`, `<file>::%x` gives none and `x`; `None`
/// for an id that is no placeholder. The one home of a placeholder's leaf and of whether a
/// qualified name keys it (spec 117, RESOLVER AT READ).
pub(crate) fn placeholder_cut(id: &str) -> Option<(Option<&str>, &str)> {
    leaf_of(id).map(split_path)
}

/// The leaf a path query names (spec 119, A BARE SHOW FINDS A LEAF OR PATH): [`split_path`]'s
/// leaf, the text after its last `::` or `.`, the whole text when it holds neither (`T::new` and
/// `a.rs::T::new` give `new`, `S.field` gives `field`). The show lookup's path form, the
/// grounder's symbol of a path-shaped term and [`is_path_qualified`] read it.
pub fn path_leaf(path: &str) -> &str {
    split_path(path).1
}

/// The separator of a path qualifier, `T::new`. Its home, with [`MEMBER_SEPARATOR`]'s (spec 117,
/// CAPTURES); which qualifier kind each writes is paired once, in [`separator_of`].
pub const PATH_SEPARATOR: &str = "::";

/// The separator of a member qualifier, `S.field`.
pub const MEMBER_SEPARATOR: &str = ".";

/// The separator a qualifier writes before its leaf: [`PATH_SEPARATOR`] for a path qualifier
/// (`path`), [`MEMBER_SEPARATOR`] for a member qualifier. The one pairing of a separator with its
/// qualifier kind: [`qualified_name`] writes by it and [`separator_is_path`] reads it back.
fn separator_of(path: bool) -> &'static str {
    if path {
        PATH_SEPARATOR
    } else {
        MEMBER_SEPARATOR
    }
}

/// Whether `separator` writes a path qualifier, the inverse of [`separator_of`]: `::` gives
/// true, `.` false, any other text none.
pub fn separator_is_path(separator: &str) -> Option<bool> {
    [true, false]
        .into_iter()
        .find(|&path| separator_of(path) == separator)
}

/// A path cut at its last `::` or `.` into its qualifier and its leaf: the text before that
/// separator, none when the path holds neither, and the text after it, the whole path when it
/// holds neither (`a::b.c` gives `a::b` and `c`, `new` gives none and `new`). The one cut of a
/// path: [`path_leaf`] reads its leaf, and the resolver a qualified mention's qualifier (spec
/// 117, RESOLVER AT READ). [`qualified_name`] is its inverse for a leaf holding neither
/// separator and, after a path qualifier's `::`, not starting with `:`.
pub(crate) fn split_path(path: &str) -> (Option<&str>, &str) {
    let (head, tail) = path
        .rsplit_once(PATH_SEPARATOR)
        .map_or((None, path), |(head, tail)| (Some(head), tail));
    match tail.rsplit_once(MEMBER_SEPARATOR) {
        Some((_, leaf)) => (
            Some(&path[..path.len() - leaf.len() - MEMBER_SEPARATOR.len()]),
            leaf,
        ),
        None => (head, tail),
    }
}

/// The ONE join of a qualified name: `qualifier`, then `::` for a path qualifier or `.` for a
/// member qualifier ([`separator_of`]), then `leaf` (`T`, a path, and `new` give `T::new`; `S`, a
/// member, and `field` give `S.field`). The facts layer writes a qualified mention's name with it
/// (spec 117, CAPTURES). It is the inverse of [`split_path`] for a `leaf` holding neither `::` nor
/// `.` and, after a path qualifier, not starting with `:`; the cut reads any other leaf back under
/// another qualifier (`Q`, a path, and `:b` give `Q:::b`, cut into `Q:` and `b`), so the extractor
/// protocol refuses a declared extractor's qualified ref whose name the cut does not give back.
pub fn qualified_name(qualifier: &str, path: bool, leaf: &str) -> String {
    format!("{qualifier}{}{leaf}", separator_of(path))
}

/// Whether [`split_path`] cuts `path` at a `::`, a path qualifier (`T::new`, `a.b::c`), rather
/// than at a `.`, a member qualifier (`S.field`, `a::b.c`); false when it holds neither. The
/// resolver reads it for a qualifier that keeps no candidate (spec 117, RESOLVER AT READ).
pub(crate) fn is_path_qualified(path: &str) -> bool {
    path[..path.len() - path_leaf(path).len()].ends_with(PATH_SEPARATOR)
}

/// The ONE join of a code-entity id (spec 119), the inverse of [`split_id`]: `<file>::<rest>`,
/// the rest a definition's id path in its file (spec 119, IDS FOLLOW THE LANGUAGE'S PATH: `T::new`,
/// `S.field`, a file-level definition's own name), a caller's path, or a placeholder's sigiled
/// leaf ([`placeholder_id`]).
pub fn entity_id(file: &str, rest: &str) -> String {
    joined_id(file, &[rest])
}

/// `<file>::` then `rest`, in one allocation of the exact size.
fn joined_id(file: &str, rest: &[&str]) -> String {
    let len = file.len() + 2 + rest.iter().map(|r| r.len()).sum::<usize>();
    let mut id = String::with_capacity(len);
    id.push_str(file);
    id.push_str("::");
    rest.iter().for_each(|r| id.push_str(r));
    id
}

/// The id of the placeholder a reference to `name` from `file` lands on when the file holds no
/// one candidate for it (spec 119), `name` a leaf or, for a call whose qualifier keeps several
/// candidates, the qualified name as written (spec 117): `<file>::%<name>` ([`entity_id`]), the
/// name behind one [`PLACEHOLDER_SIGIL`], so [`leaf_of`] gives `name` back whatever it begins with.
pub fn placeholder_id(file: &str, name: &str) -> String {
    let mut sigil = [0; 4];
    joined_id(file, &[PLACEHOLDER_SIGIL.encode_utf8(&mut sigil), name])
}

/// The `name` attr a node's `attrs` carry when it is non-empty: an empty `name` reads as absent,
/// the one in-memory spelling of the name-presence test every reader keying a definition by its
/// leaf applies (spec 119), over a node's attrs ([`node_name`]) or an entity site's.
pub fn attrs_name(attrs: &BTreeMap<String, String>) -> Option<&str> {
    attrs
        .get("name")
        .map(String::as_str)
        .filter(|name| !name.is_empty())
}

/// The `name` attr a node carries when it is non-empty ([`attrs_name`]).
pub fn node_name(node: &Node) -> Option<&str> {
    attrs_name(&node.attrs)
}

/// Whether `node` is a name the code uses that no definition of its own answers to: a code entity
/// with no name ([`node_name`]).
pub fn is_placeholder(node: &Node) -> bool {
    node.kind == KIND_CODE_ENTITY && node_name(node).is_none()
}

/// Whether `node` is a part a person can open (spec 303), and not a placeholder ([`is_placeholder`]),
/// a citation the graph holds nothing for, such as a line of a file, or a community, which is a group
/// of parts: those only carry the links of what uses, cites or holds them.
pub(crate) fn is_part(node: &Node) -> bool {
    !is_placeholder(node) && ![KIND_ARTIFACT, KIND_COMMUNITY].contains(&node.kind.as_str())
}

/// Whether `node` is test code: the code graph marks a test entity's node, and a test file's, with a
/// `test` attribute.
pub fn is_test(node: &Node) -> bool {
    node.attrs.contains_key("test")
}

/// A node's leaf (spec 119): its non-empty `name` attr whatever it holds ([`node_name`]: `new` for
/// `a.rs::T::new`, `A.B`, `a::b`, a C# `operator %`'s `%`, so a named node is never read as a
/// placeholder), else the leaf of [`placeholder_cut`] its id, the text after the last `::` or
/// `.` of the name a placeholder is keyed by (spec 117: `<file>::%T.x` and `<file>::%x` both give
/// `x`). The store's pinned twin is the adapter's `node_leaf_sql()`, NULL exactly where this
/// reads the id.
pub fn node_leaf(node: &Node) -> Option<&str> {
    node_name(node).or_else(|| Some(placeholder_cut(&node.id)?.1))
}

/// The attribute a placeholder keyed by a qualified name carries (spec 117, RESOLVER AT READ):
/// the ids of the candidates its down-hop keeps, a JSON array, so a reader holding the graph
/// alone keeps what the walk keeps.
pub const CANDIDATES_ATTR: &str = "candidates";

/// `cands` less those `kept` does not hold, when it is given: of the call-target definitions of
/// a leaf, those a placeholder reaches.
pub fn kept_of<C: AsRef<str> + Clone>(cands: &[C], kept: Option<&[String]>) -> Vec<C> {
    let reached = cands
        .iter()
        .filter(|c| kept.is_none_or(|k| k.iter().any(|id| id == c.as_ref())));
    reached.cloned().collect()
}

/// The call-target definitions a bare placeholder `node` resolves over, of `defs_by_suffix`
/// ([`defs_by_entity_suffix`]): those of its leaf ([`node_leaf`]), less those its
/// [`CANDIDATES_ATTR`] does not name when it carries one that parses ([`kept_of`]); none when it
/// names no leaf.
pub fn placeholder_candidates<'g>(
    node: &Node,
    defs_by_suffix: &BTreeMap<&str, Vec<&'g str>>,
) -> Vec<&'g str> {
    let kept: Option<Vec<String>> = node
        .attrs
        .get(CANDIDATES_ATTR)
        .and_then(|ids| serde_json::from_str(ids).ok());
    let cands = node_leaf(node).and_then(|leaf| defs_by_suffix.get(leaf));
    kept_of(cands.map_or(&[], Vec::as_slice), kept.as_deref())
}

/// Index every code-entity DEFINITION a call resolves onto (a non-empty `name` attr,
/// [`node_name`] - the extraction fold's marker that a node is a real definition, never a bare
/// placeholder - and a kind that passes [`is_call_target`], so never a data member or a
/// declaration) by its leaf (a named node's [`node_leaf`] is that name, so `a.rs::T::new` keys
/// under `new`):
/// the ONE resolution authority a bare placeholder's [`node_file`] attribution reads, so the files-lens
/// whole-graph fold ([`Buckets::new`]'s [`Lens::Files`] arm) and `dash.rs`'s `reproject_files` resolve
/// the IDENTICAL shape identically (the store's `definitions_with_suffix`, in-memory). Each candidate
/// list is sorted + deduped for a deterministic frontier: EXACTLY ONE candidate resolves a bare
/// placeholder honestly, MORE THAN ONE (or zero) cannot be.
pub fn defs_by_entity_suffix(graph: &Graph) -> BTreeMap<&str, Vec<&str>> {
    let mut defs_by_suffix: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for n in &graph.nodes {
        if n.kind != KIND_CODE_ENTITY || !is_call_target(n.attrs.get("kind").map(String::as_str)) {
            continue;
        }
        if let Some(leaf) = node_name(n) {
            defs_by_suffix.entry(leaf).or_default().push(n.id.as_str());
        }
    }
    for cands in defs_by_suffix.values_mut() {
        cands.sort_unstable();
        cands.dedup();
    }
    defs_by_suffix
}

// ---------------------------------------------------------------------------
// The overview/drill LENS (spec 53 c4): the bucket key is PLUGGABLE. `lens=files` is the default
// spec-42 directory/kind fold ([`cluster_key`]), byte-identical to today and to a `lens`-absent
// request. `lens=code` buckets a node by its DERIVED coupling-community membership at a resolution
// grain - the SAME overview/drill folds, a different key - so the middle-altitude view groups the
// graph by how the code WORKS TOGETHER, not where it sits on disk. There is ONE fold authority: both
// aggregations consume [`Buckets`], never a second parallel fold reconciled after the fact.
// ---------------------------------------------------------------------------

/// The documented empty-state message the [`Lens::Code`] overview carries when the graph it reads
/// holds NO community assignment at the selected grain, which the read computes when the store
/// holds another: a graph with no code to group, or one served without a code view to compute
/// from. The groupings reports only read, so it names no command; why a graph holds nothing (none
/// built) is the reply's graph header. The panel shows this instead of an error or a bare
/// kind-bucket view (spec 53 c4).
pub const CODE_LENS_UNDERIVED: &str =
    "code lens not derived yet - no community can be computed from this graph";

/// The documented empty-state message the [`Lens::Concepts`] overview carries when the graph it
/// reads holds NO concept assignment at the selected grain, which the read computes when the store
/// holds another: a graph with nothing to derive concepts from, or one served without a code view
/// to compute from. The groupings reports only read, so it names no command; why a graph holds
/// nothing (none built) is the reply's graph header. The panel shows this instead of an error or a
/// bare kind-bucket view (spec 54 c3).
pub const CONCEPTS_LENS_UNDERIVED: &str =
    "concepts not derived yet - no concept can be computed from this graph";

/// The documented empty-CELL message a [`Lens::Code`] RE-PROJECTION (spec 55 c2) carries when the
/// selected subject's member set folds into NO coupling community - the members exist, but none is
/// part of any derived community at this grain. Distinct from [`CODE_LENS_UNDERIVED`] (the whole
/// graph yields no community at all): a re-projection cell is empty when THIS subject's members
/// carry no membership, whether or not the grain is derived elsewhere, so `dash.rs`'s
/// `reproject_derived` captions the defined-but-empty cell rather than showing a bare kind-bucket
/// fold with no explanation.
pub const REPROJECT_NO_COMMUNITY: &str = "no derived communities";

/// The documented empty-CELL message a [`Lens::Concepts`] RE-PROJECTION (spec 55 c2) carries when the
/// selected subject's member set realizes NO concept - the [`Lens::Concepts`] twin of
/// [`REPROJECT_NO_COMMUNITY`].
pub const REPROJECT_NO_CONCEPT: &str = "not part of any concept";

/// The documented texts a DERIVED lens carries (see [`Buckets::derived_texts`]).
pub struct DerivedLensTexts {
    /// The empty-state message when [`Buckets::underived`]: the derivation prompt.
    pub(crate) underived: &'static str,
    /// The empty-CELL message for a derived-lens RE-PROJECTION whose member set folds into NO
    /// derived bucket (spec 55 c2).
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))]
    // only read by dash.rs's reproject_derived, gated out under core-only
    pub no_membership: &'static str,
    /// The super-node KIND whose deterministic `label` attr names a bucket cluster.
    pub(crate) label_kind: &'static str,
}

/// [`Lens::Code`]'s texts: a coupling community ([`KIND_COMMUNITY`]) names its buckets.
const CODE_LENS_TEXTS: DerivedLensTexts = DerivedLensTexts {
    underived: CODE_LENS_UNDERIVED,
    no_membership: REPROJECT_NO_COMMUNITY,
    label_kind: KIND_COMMUNITY,
};

/// [`Lens::Concepts`]'s texts: a derived concept ([`KIND_CONCEPT`]) names its buckets.
const CONCEPTS_LENS_TEXTS: DerivedLensTexts = DerivedLensTexts {
    underived: CONCEPTS_LENS_UNDERIVED,
    no_membership: REPROJECT_NO_CONCEPT,
    label_kind: KIND_CONCEPT,
};

/// The documented empty-state message a [`Lens::Files`] WHOLE-GRAPH overview ([`clustered_overview`],
/// spec 63 c3, FILES-LENS PURITY) carries when the graph holds at least one node but the Files fold
/// admits NONE of them into any cluster - every node either falls outside [`KIND_CODE_ENTITY`] (a
/// file's own node, a decision, a design-doc, ...) or is a bare placeholder
/// [`whole_graph_lens_key`] could not honestly attribute to one file (zero or more than one
/// leaf candidate). A TRULY EMPTY graph (`total == 0`) never reaches this message:
/// [`clustered_overview`] leaves `empty_state` `None` there instead.
pub const WHOLE_GRAPH_FILES_UNRESOLVED: &str = "no node resolves to a file";

/// The overview/drill bucket lens (spec 53 c4): how a graph node folds to its super-node bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lens {
    /// The DEFAULT fold (spec 42): a node buckets by its file's DIRECTORY (module) or its KIND, via
    /// [`cluster_key`]. Byte-identical to a `lens`-absent request.
    Files,
    /// The CODE fold (spec 53): a node with a live `IN_COMMUNITY` membership at `resolution` buckets
    /// by its coupling COMMUNITY (its `community/<resolution>/<n>` id). The whole-graph overview and
    /// drill fold code entities alone and leave a membership-less one out entirely (spec 63,
    /// `whole_graph_lens_key`); a subject re-projection keeps a membership-less member in its KIND
    /// bucket ([`Buckets::key`]). The `resolution` grain string selects which derived grain to read;
    /// a grain with no derived assignments is the overview's empty state.
    Code {
        /// The resolution grain to read, as the community id's grain segment (e.g. `1`, `1.5`).
        resolution: String,
    },
    /// The CONCEPTS fold (spec 54): a node with a live `REALIZES` membership at `resolution` buckets
    /// by its intent CONCEPT (its `concept/<resolution>/<n>` id) - the idea the docs and code realize,
    /// grouped across directory lines. The whole-graph overview and drill leave a membership-less node
    /// of any kind out entirely (spec 63, `whole_graph_lens_key`); a subject re-projection keeps a
    /// membership-less member in its KIND bucket ([`Buckets::key`]). A node realizing MORE THAN ONE
    /// concept folds under its PRIMARY (the largest concept by member count, ties by
    /// lexicographically-smallest id) and is flagged `shared` - counted once, never silently
    /// duplicated. The `resolution` grain string selects which derived grain to read; a grain with no
    /// derived assignments is the overview's empty state.
    Concepts {
        /// The resolution grain to read, as the concept id's grain segment (e.g. `1`, `1.5`).
        resolution: String,
    },
}

impl Lens {
    /// Resolve the lens from the `/api/graph` selector params: `lens=code` selects the code fold and
    /// `lens=concepts` the concepts fold, each at the grain `resolution=` selects (`selected_grain`:
    /// the default grain, [`community::grain`] of [`community::DEFAULT_RESOLUTION`], which both
    /// derivations share, when absent or empty); every other value - `lens=files`, an
    /// unknown lens, or an absent one - resolves to [`Lens::Files`], the byte-identical default. Total
    /// and infallible, so a hostile selector can never error the route; it just falls back to the
    /// files view.
    pub fn from_query(lens: Option<&str>, resolution: Option<&str>) -> Lens {
        match lens {
            Some("code") => Lens::Code {
                resolution: selected_grain(resolution),
            },
            Some("concepts") => Lens::Concepts {
                resolution: selected_grain(resolution),
            },
            _ => Lens::Files,
        }
    }

    /// The resolution this derived lens reads ([`community::parse_resolution`] of its grain text),
    /// or the text as written when it names no grain; `None` under [`Lens::Files`], which reads no
    /// grain.
    pub fn resolution(&self) -> Option<Result<f64, community::NotAGrain>> {
        match self {
            Lens::Files => None,
            Lens::Code { resolution } | Lens::Concepts { resolution } => {
                Some(community::parse_resolution(resolution))
            }
        }
    }

    /// The text this derived lens's grain is written as, when it names no grain: the overview and
    /// the re-projection fold nothing and say so ([`community::NotAGrain`]'s sentence).
    pub fn not_a_grain(&self) -> Option<community::NotAGrain> {
        self.resolution().and_then(Result::err)
    }

    /// The grain this derived lens displays, as its ids spell it ([`community::grain`]), so a view
    /// states which grain it shows; `None` under [`Lens::Files`] and when the text names no grain.
    pub fn grain(&self) -> Option<String> {
        self.resolution().and_then(Result::ok).map(community::grain)
    }
}

/// The grain a `resolution=` selects: the default resolution's when absent or empty; a resolution in
/// any spelling ([`community::parse_resolution`]) as the grain segment derivation mints for it
/// ([`community::grain`]), so `1.0` reads grain `1`; any other text as written, which names no
/// grain ([`Lens::not_a_grain`]).
fn selected_grain(raw: Option<&str>) -> String {
    match raw.filter(|r| !r.is_empty()) {
        None => community::grain(community::DEFAULT_RESOLUTION),
        Some(raw) => {
            community::parse_resolution(raw).map_or_else(|_| raw.to_string(), community::grain)
        }
    }
}

/// The bucket resolver for one `(graph, lens)` (spec 53 c4): the SINGLE authority mapping a node to
/// its super-node bucket key - or `None` to EXCLUDE it from the fold - that both the overview and the
/// drill consume. Built ONCE per request, so the code lens scans the live `IN_COMMUNITY` memberships
/// a single time. `pub(crate)`: `dash.rs`'s `reproject`/`reproject_derived` re-bucket a SUBJECT's
/// member set through this SAME resolver, so there is ONE bucket-fold authority, never two.
pub struct Buckets<'g> {
    pub lens: &'g Lens,
    /// A node id -> its single bucket super-node id: under [`Lens::Code`] the `community/<r>/<n>` it
    /// lives in (at most one live membership per grain, per the spec 53 c3 fold); under
    /// [`Lens::Concepts`] the PRIMARY `concept/<r>/<n>` it realizes (the largest concept it realizes,
    /// ties by lexicographically-smallest id, when it realizes more than one). Empty under
    /// [`Lens::Files`], and empty under a derived-lens grain with NO assignments - the empty-state
    /// signal [`Buckets::underived`] reads.
    pub membership: BTreeMap<&'g str, &'g str>,
    /// The member nodes carrying MORE THAN ONE live `REALIZES` membership at this grain (spec 54 c3):
    /// each folds under its PRIMARY concept above and is FLAGGED `shared` in the drill, so a
    /// multi-concept member appears once, never silently duplicated. Always empty under
    /// [`Lens::Files`] and [`Lens::Code`] (a node carries at most one community).
    shared: BTreeSet<&'g str>,
    /// [`Lens::Files`] ONLY (spec 63 c3, FILES-LENS PURITY): every call-target DEFINITION indexed by
    /// its leaf ([`defs_by_entity_suffix`]), so [`whole_graph_lens_key`] can resolve a bare
    /// placeholder to its unique real definition's file - the SAME honest resolution
    /// `dash.rs`'s `reproject_files` performs - rather than taking [`node_file`] of the placeholder's
    /// own id (which names the REFERENCING file, not its true definition file). Empty under
    /// [`Lens::Code`] / [`Lens::Concepts`].
    pub(crate) defs_by_suffix: BTreeMap<&'g str, Vec<&'g str>>,
}

impl<'g> Buckets<'g> {
    /// Build the resolver. Under [`Lens::Code`], index every live `IN_COMMUNITY` edge whose target
    /// carries the selected grain's `community/<resolution>/` prefix (a substring equality on the id,
    /// never a wildcard match). Under [`Lens::Concepts`], index every live `REALIZES` edge to a
    /// `concept/<resolution>/` target, then fold each member to its PRIMARY concept (the largest
    /// concept by member count, ties by smallest id) and record the members that realize more than one
    /// as `shared`. A no-op under [`Lens::Files`].
    pub fn new(graph: &'g Graph, lens: &'g Lens) -> Self {
        let mut membership: BTreeMap<&str, &str> = BTreeMap::new();
        let mut shared: BTreeSet<&str> = BTreeSet::new();
        let mut defs_by_suffix: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        match lens {
            Lens::Files => {
                defs_by_suffix = defs_by_entity_suffix(graph);
            }
            Lens::Code { resolution } => {
                let prefix = format!("{COMMUNITY_ID_PREFIX}{resolution}/");
                for e in &graph.edges {
                    if e.valid_to.is_none()
                        && e.rel == REL_IN_COMMUNITY
                        && e.to.starts_with(&prefix)
                    {
                        membership.insert(e.from.as_str(), e.to.as_str());
                    }
                }
            }
            Lens::Concepts { resolution } => {
                // Every live `<member> --REALIZES--> concept/<resolution>/<n>` membership, grouped per
                // member. The derivation records at most one membership per grain, but a later
                // model-assisted refinement may realize a member under several concepts, so index them
                // ALL and fold honestly rather than trust a single-membership assumption.
                let prefix = format!("{CONCEPT_ID_PREFIX}{resolution}/");
                let mut realized: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
                for e in &graph.edges {
                    if e.valid_to.is_none() && e.rel == REL_REALIZES && e.to.starts_with(&prefix) {
                        realized
                            .entry(e.from.as_str())
                            .or_default()
                            .insert(e.to.as_str());
                    }
                }
                // Each concept's member count, to pick a multi-concept member's PRIMARY bucket: the
                // largest concept, ties by lexicographically-smallest id.
                let mut size: BTreeMap<&str, usize> = BTreeMap::new();
                for concepts in realized.values() {
                    for c in concepts {
                        *size.entry(*c).or_default() += 1;
                    }
                }
                for (node, concepts) in &realized {
                    let primary = concepts
                        .iter()
                        .copied()
                        .max_by(|a, b| {
                            let sa = size.get(a).copied().unwrap_or(0);
                            let sb = size.get(b).copied().unwrap_or(0);
                            // Larger member count wins; on a tie the lexicographically-SMALLER id wins
                            // (so `b.cmp(a)` makes the smaller `a` compare greater).
                            sa.cmp(&sb).then_with(|| b.cmp(a))
                        })
                        .expect("a realized member has at least one concept");
                    membership.insert(node, primary);
                    if concepts.len() > 1 {
                        shared.insert(node);
                    }
                }
            }
        }
        Buckets {
            lens,
            membership,
            shared,
            defs_by_suffix,
        }
    }

    /// The bucket key a node folds to, or `None` to EXCLUDE it. Under [`Lens::Files`] every node
    /// folds by [`cluster_key`] (never excluded). Under [`Lens::Code`] / [`Lens::Concepts`] a member
    /// folds by its (primary) super-node id; the super-node itself ([`KIND_COMMUNITY`] /
    /// [`KIND_CONCEPT`]) is EXCLUDED (it IS a bucket, not a member, so it never inflates a bucket's
    /// member count or dominant kind); every other membership-less node keeps its KIND bucket.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from dash.rs's reproject, gated out under core-only
    pub fn key(&self, node: &Node) -> Option<String> {
        match self.lens {
            Lens::Files => Some(cluster_key(&node.id, &node.kind)),
            Lens::Code { .. } | Lens::Concepts { .. } => {
                if let Some(bucket) = self.membership.get(node.id.as_str()) {
                    Some((*bucket).to_string())
                } else if self.excludes_super_node(&node.kind) {
                    None
                } else {
                    Some(node.kind.clone())
                }
            }
        }
    }

    /// The super-node KIND this lens EXCLUDES from the member fold (it IS a bucket, not a member):
    /// [`KIND_COMMUNITY`] under [`Lens::Code`], [`KIND_CONCEPT`] under [`Lens::Concepts`]. Excludes
    /// nothing under [`Lens::Files`].
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only reachable via `key`, gated out under core-only
    fn excludes_super_node(&self, kind: &str) -> bool {
        match self.lens {
            Lens::Files => false,
            Lens::Code { .. } => kind == KIND_COMMUNITY,
            Lens::Concepts { .. } => kind == KIND_CONCEPT,
        }
    }

    /// A derived lens at the selected grain has NO assignments: the documented empty state (no
    /// grouping can be computed from this graph). Always `false` under [`Lens::Files`].
    pub(crate) fn underived(&self) -> bool {
        matches!(self.lens, Lens::Code { .. } | Lens::Concepts { .. }) && self.membership.is_empty()
    }

    /// Why a derived lens's whole-graph overview reads nothing: its grain text names no grain
    /// ([`Lens::not_a_grain`]), or nothing is derived at its grain ([`Buckets::underived`], the
    /// lens's underived text). `None` when the grain has assignments, and always under
    /// [`Lens::Files`].
    fn unread(&self) -> Option<String> {
        match self.lens.not_a_grain() {
            Some(bad) => Some(bad.to_string()),
            None => self
                .underived()
                .then(|| self.derived_texts().map(|t| t.underived.to_string()))
                .flatten(),
        }
    }

    /// Whether `node` is a MEMBER of the bucket [`whole_graph_lens_key`] folds it to, rather than
    /// only standing in for that bucket on its coupling edges. Under [`Lens::Files`] a file's members
    /// are spec 119's, the nodes [`member_file`] gives it, so a bare placeholder the fold resolves
    /// by its leaf attributes its edges to its definition's file but is none of that file's
    /// members; every node a derived lens folds is a member of its bucket.
    pub(crate) fn is_member(&self, node: &Node) -> bool {
        !matches!(self.lens, Lens::Files) || member_file(node).is_some()
    }

    /// The derived lens's own documented texts ([`CODE_LENS_TEXTS`] under [`Lens::Code`],
    /// [`CONCEPTS_LENS_TEXTS`] under [`Lens::Concepts`]), or `None` under [`Lens::Files`], which
    /// is never underived, never reaches a derived re-projection (`dash.rs`'s `reproject_files`
    /// computes its own empty-cell case directly), and attaches no bucket label.
    pub fn derived_texts(&self) -> Option<&'static DerivedLensTexts> {
        match self.lens {
            Lens::Files => None,
            Lens::Code { .. } => Some(&CODE_LENS_TEXTS),
            Lens::Concepts { .. } => Some(&CONCEPTS_LENS_TEXTS),
        }
    }

    /// Whether `id` carries MORE THAN ONE live concept membership at this grain (spec 54 c3): a shared
    /// member the drill flags. Always `false` under [`Lens::Files`] and [`Lens::Code`].
    pub fn is_shared(&self, id: &str) -> bool {
        self.shared.contains(id)
    }
}

/// Fold the WHOLE graph into its clustered overview (spec 42 c2): the default KG view that renders a
/// ~7k-node graph as a few dozen super-nodes. Every node is folded (by [`cluster_key`]) into a
/// [`Cluster`] carrying its member count and its DOMINANT member kind; every currently-valid edge
/// whose endpoints fall in two DIFFERENT clusters weights a symmetric [`ClusterEdge`]; and `total`
/// carries the full node count. A pure read over the already-projected `graph`: it reads nothing
/// from the store and adds no event type. An empty graph yields an empty overview, never an error.
pub fn clustered_overview(graph: &Graph, lens: &Lens) -> ClusterOverview {
    let buckets = Buckets::new(graph, lens);

    // The documented empty states (spec 53 c4 / spec 54 c3): a derived lens whose grain text names
    // no grain, or whose selected grain has NO assignments AT ALL. Return an empty overview carrying
    // why ([`Buckets::unread`]) instead of an error or a bare kind-bucket view. `total` still reports
    // the whole graph size, and `grain` the grain asked for (none for a text that names none). This
    // is NOT the only path to the underived empty state - see the post-fold re-check below.
    if let Some(empty_state) = buckets.unread() {
        return ClusterOverview {
            clusters: Vec::new(),
            edges: Vec::new(),
            total: graph.nodes.len(),
            empty_state: Some(empty_state),
            grain: lens.grain(),
            tests_hidden: 0,
        };
    }

    // Fold the WHOLE graph through the shared bucket fold: every node folds by
    // [`whole_graph_lens_key`] (the code lens's purity-gated wrapper over [`Buckets::key`]; byte-
    // identical to it under Files / Concepts), a cluster counts its members ([`Buckets::is_member`],
    // so a file's count is its member count and a placeholder resolved by its leaf only carries its
    // definition file's edges), and cross-bucket edges weight the super-edges. `total` reports the
    // whole node count.
    let bucket_label = bucket_label_index(graph, &buckets);
    let (mut clusters, edges) = fold_buckets(
        graph.nodes.iter(),
        &graph.edges,
        |n| whole_graph_lens_key(&buckets, n),
        |n| buckets.is_member(n),
        &bucket_label,
    );
    count_tests(&mut clusters, graph, &buckets);
    // Spec 63 c1 round 4: a POST-FOLD re-check (mirrors `dash.rs`'s `reproject_derived`'s own
    // `has_derived_bucket` fix pattern at that sibling call site). `buckets.underived()` above only
    // asks whether ANY membership exists anywhere in the graph - it says nothing about whether a
    // membership actually LANDED a cluster under this lens's OWN purity gate. Under `Lens::Code`
    // specifically, `whole_graph_lens_key` drops every non-code-entity member with NO kind-bucket
    // fallback (stricter than `Buckets::key`), so a graph whose ONLY live community membership belongs
    // to a purity-excluded node (a file / decision / design-doc, zero code entities anywhere) makes
    // `underived()` read `false` while this fold still yields NO clusters at all - a blank,
    // unexplained canvas were `empty_state` left `None`. Classify by the fold's own emptiness instead.
    //
    // Spec 63 c3 (FILES-LENS PURITY): `Lens::Files` carries this SAME hazard - `whole_graph_lens_key`'s
    // own purity gate can exclude EVERY node in a non-empty graph - but `buckets.underived()` is
    // unconditionally `false` under `Lens::Files` and `buckets.derived_texts()` is unconditionally
    // `None` there, so neither signal this fold's own emptiness the way the Code/Concepts arms above
    // do. A non-empty graph the fold admits nothing from carries `WHOLE_GRAPH_FILES_UNRESOLVED`; a
    // TRULY empty graph stays `None`, falling through to the generic "empty graph" caption.
    let empty_state = clusters
        .is_empty()
        .then(|| match buckets.lens {
            Lens::Files => {
                (!graph.nodes.is_empty()).then_some(WHOLE_GRAPH_FILES_UNRESOLVED.to_string())
            }
            Lens::Code { .. } | Lens::Concepts { .. } => {
                buckets.derived_texts().map(|t| t.underived.to_string())
            }
        })
        .flatten();
    ClusterOverview {
        clusters,
        edges,
        total: graph.nodes.len(),
        empty_state,
        grain: lens.grain(),
        tests_hidden: 0,
    }
}

/// The WHOLE-GRAPH lens fold key for one node (spec 63 c1/c3/c4, CODE-LENS, FILES-LENS, and
/// CONCEPTS-LENS PURITY - the subjects-only rule): layered on top of the shared [`Buckets::key`]
/// authority, used by [`clustered_overview`], [`cluster_detail`] and the console's groups
/// ([`super::groups`]). Under [`Lens::Code`] a node
/// outside [`KIND_CODE_ENTITY`] is excluded outright (`None`), and a membership-less code entity gets
/// NO bucket either (unlike [`Buckets::key`]'s own fallback). Under [`Lens::Concepts`] a node with NO
/// live `REALIZES` membership at this grain gets NO bucket either, REGARDLESS of its own kind. Under
/// [`Lens::Files`], the SAME shape of gate: a node outside [`KIND_CODE_ENTITY`] is excluded outright,
/// and a code entity folds by [`node_file`] - its OWN FILE - rather than [`cluster_key`]'s directory
/// fold. A REAL definition (a non-empty `name` attr, [`node_name`], a data member's included) takes
/// [`node_file`] of its own id directly; a BARE placeholder resolves FIRST by its leaf
/// ([`node_leaf`]) over [`Buckets::defs_by_suffix`], the call targets alone, those its down-hop
/// keeps for one keyed by a qualified name ([`placeholder_candidates`]).
pub(crate) fn whole_graph_lens_key(buckets: &Buckets, node: &Node) -> Option<String> {
    match buckets.lens {
        Lens::Code { .. } => {
            if node.kind != KIND_CODE_ENTITY {
                return None;
            }
            buckets
                .membership
                .get(node.id.as_str())
                .map(|b| (*b).to_string())
        }
        Lens::Concepts { .. } => buckets
            .membership
            .get(node.id.as_str())
            .map(|b| (*b).to_string()),
        Lens::Files => {
            if node.kind != KIND_CODE_ENTITY {
                return None;
            }
            // A real definition (a non-empty `name` attr), a data member or a declaration as much
            // as a fn, folds under its OWN file. A BARE placeholder (no `name`, or an
            // empty one) resolves by its leaf over `buckets.defs_by_suffix`, the call targets,
            // those its down-hop keeps for one keyed by a qualified name
            // ([`placeholder_candidates`]), FIRST - the same honest resolution `reproject_files`
            // performs - since its raw id names the REFERENCING file, not its true definition
            // file: EXACTLY ONE candidate resolves to that definition's file; ZERO or MORE THAN
            // ONE cannot be honestly attributed to any one file, so the fold excludes it entirely
            // (never mis-attributed to the referencing file its own id encodes).
            if node_name(node).is_some() {
                return node_file(&node.kind, &node.id).map(str::to_string);
            }
            match placeholder_candidates(node, &buckets.defs_by_suffix).as_slice() {
                [only] => node_file(KIND_CODE_ENTITY, only).map(str::to_string),
                _ => None,
            }
        }
    }
}

/// Index each bucket super-node's deterministic display `label` attr, so a bucket cluster can name
/// its subsystem / idea instead of its opaque id: a coupling community under [`Lens::Code`] (folded
/// by spec 53 c3), a derived concept under [`Lens::Concepts`] (spec 54). Empty under [`Lens::Files`]
/// (no super-node bucket exists there) and for the FILES re-projection (a file names itself).
pub fn bucket_label_index<'g>(
    graph: &'g Graph,
    buckets: &Buckets<'g>,
) -> BTreeMap<&'g str, &'g str> {
    match buckets.derived_texts().map(|t| t.label_kind) {
        Some(super_kind) => graph
            .nodes
            .iter()
            .filter(|n| n.kind == super_kind)
            .filter_map(|n| {
                n.attrs
                    .get("label")
                    .filter(|l| !l.is_empty())
                    .map(|l| (n.id.as_str(), l.as_str()))
            })
            .collect(),
        None => BTreeMap::new(),
    }
}

/// Sets each of `clusters`' `tests` to the attached test count its bucket super-node carries
/// (its [`TESTS_ATTR`] attr): a community under [`Lens::Code`], a concept under [`Lens::Concepts`].
/// Nothing under [`Lens::Files`], which has no super-node.
pub fn count_tests(clusters: &mut [Cluster], graph: &Graph, buckets: &Buckets) {
    let Some(super_kind) = buckets.derived_texts().map(|t| t.label_kind) else {
        return;
    };
    let carried: BTreeMap<&str, usize> = graph
        .nodes
        .iter()
        .filter(|n| n.kind == super_kind)
        .filter_map(|n| Some((n.id.as_str(), n.attrs.get(TESTS_ATTR)?.parse().ok()?)))
        .collect();
    for c in clusters {
        c.tests = carried.get(c.key.as_str()).copied().unwrap_or(0);
    }
}

/// The SINGLE bucket-fold authority the whole-graph overview ([`clustered_overview`]) and `dash.rs`'s
/// subject re-projection (`reproject`) both consume - implemented ONCE over the shared abstraction,
/// never a second parallel fold. Fold each node `key_of` yields a bucket key for into a [`Cluster`]
/// carrying its MEMBER COUNT and DOMINANT member kind (ties -> the lexicographically-smallest kind),
/// attach the bucket's display `label` when `bucket_label` names one, and weight the SYMMETRIC
/// cross-bucket [`ClusterEdge`]s over `edges`.
///
/// A node `key_of` maps to `None` is EXCLUDED. A keyed node `is_member` rejects is a STAND-IN: it
/// carries its bucket's coupling edges but is none of its members, so it adds nothing to the
/// bucket's count or kind and makes no bucket of its own. An edge is followed only when currently
/// valid and BOTH endpoints fall in the folded set; an intra-bucket edge (or self-loop) adds no
/// weight; the pair is canonicalized (smaller key first) so an `a -> b` and a `b -> a` graph edge
/// fold into one weighted super-edge. Deterministic by construction (`BTreeMap` folds).
pub fn fold_buckets<'g>(
    nodes: impl Iterator<Item = &'g Node>,
    edges: &[Edge],
    key_of: impl Fn(&Node) -> Option<String>,
    is_member: impl Fn(&Node) -> bool,
    bucket_label: &BTreeMap<&str, &str>,
) -> (Vec<Cluster>, Vec<ClusterEdge>) {
    // Each folded node with its bucket key and whether it is a member, then each distinct
    // members' key once in order: a bucket is named by its key's RANK, so ranks order as the keys
    // do and the fold below allocates nothing per node or edge.
    let keyed: Vec<(&'g Node, String, bool)> = nodes
        .filter_map(|n| key_of(n).map(|key| (n, key, is_member(n)))) // `None` excluded: a super-node / an unresolvable member
        .collect();
    let mut keys: Vec<&str> = (keyed.iter())
        .filter(|(_, _, member)| *member)
        .map(|(_, key, _)| key.as_str())
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut node_cluster: FxHashMap<&str, usize> = FxHashMap::default();
    let mut counts = vec![0usize; keys.len()];
    let mut kind_hist: Vec<BTreeMap<&'g str, usize>> = vec![BTreeMap::new(); keys.len()];
    for (n, key, member) in &keyed {
        // A stand-in for a bucket no member makes carries no edge.
        let Ok(at) = keys.binary_search(&key.as_str()) else {
            continue;
        };
        node_cluster.insert(n.id.as_str(), at);
        if *member {
            counts[at] += 1;
            *kind_hist[at].entry(n.kind.as_str()).or_default() += 1;
        }
    }

    // Each bucket becomes a Cluster whose kind is its DOMINANT member kind: the highest-count kind,
    // ties broken by the lexicographically-smallest kind (the histogram iterates in sorted kind
    // order, so replacing only on a STRICTLY-greater count keeps the first/smallest kind on a tie).
    let clusters: Vec<Cluster> = (keys.iter().zip(counts).zip(&kind_hist))
        .map(|((key, count), hist)| {
            let mut dominant = "";
            let mut best = 0usize;
            for (kind, c) in hist {
                if *c > best {
                    best = *c;
                    dominant = kind;
                }
            }
            let label = bucket_label.get(key).map(|l| l.to_string());
            Cluster {
                key: key.to_string(),
                count,
                kind: dominant.to_string(),
                label,
                tests: 0,
            }
        })
        .collect();

    // Every currently-valid edge whose two endpoints are known FOLDED nodes in DIFFERENT clusters
    // weights a symmetric cluster edge; an endpoint outside the folded set (e.g. a member-set fold's
    // edge to a non-member) has no cluster to weight, and an intra-cluster edge adds none.
    let mut weights: FxHashMap<(usize, usize), usize> = FxHashMap::default();
    for e in edges {
        if e.valid_to.is_some() {
            continue;
        }
        let (Some(&a), Some(&b)) = (
            node_cluster.get(e.from.as_str()),
            node_cluster.get(e.to.as_str()),
        ) else {
            continue;
        };
        if a != b {
            *weights.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut weights: Vec<((usize, usize), usize)> = weights.into_iter().collect();
    weights.sort_unstable();
    let cluster_edges: Vec<ClusterEdge> = weights
        .into_iter()
        .map(|((from, to), weight)| ClusterEdge {
            from: keys[from].to_string(),
            to: keys[to].to_string(),
            weight,
        })
        .collect();

    (clusters, cluster_edges)
}

/// The RENDER BUDGET a drilled cluster / a wide re-projection is capped to (spec 42 c3, spec 55 c2). A
/// cluster with at most this many members renders WHOLE; a bigger one is capped to its this-many
/// highest-degree members - the hubs worth seeing - so the library-free SVG panel never tries to draw
/// a thousand nodes.
pub const CLUSTER_RENDER_BUDGET: usize = 60;

/// `members`, the one with the most currently-valid edges to the others first, ties by id: an edge
/// counts for each of its two ends, a self-loop once.
pub(crate) fn most_linked_first<'g>(graph: &Graph, members: &BTreeSet<&'g str>) -> Vec<&'g str> {
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &graph.edges {
        if e.valid_to.is_none()
            && members.contains(e.from.as_str())
            && members.contains(e.to.as_str())
        {
            *degree.entry(e.from.as_str()).or_default() += 1;
            if e.to != e.from {
                *degree.entry(e.to.as_str()).or_default() += 1;
            }
        }
    }
    let mut ranked: Vec<&str> = members.iter().copied().collect();
    ranked.sort_by_key(|id| std::cmp::Reverse(degree.get(id).copied().unwrap_or(0)));
    ranked
}

/// Drill a cluster to its members (spec 42 c3): the nodes the lens folds to `key`
/// (`whole_graph_lens_key`) that are members of it (`Buckets::is_member`), the
/// currently-valid edges AMONG them, each returned node carrying its degree WITHIN the returned set
/// and its god-node flag - reusing spec 30's [`Neighborhood`] shape so the SAME renderer draws it.
///
/// A cluster with at most [`CLUSTER_RENDER_BUDGET`] members renders WHOLE ([`Neighborhood::truncated`]
/// stays `None`). A bigger one keeps only its [`CLUSTER_RENDER_BUDGET`] highest-degree members ranked
/// by INTRA-CLUSTER degree with an ID tie-break, and sets `truncated = Some(total)`. Every returned
/// edge has BOTH endpoints in the rendered set. An unknown / empty `key` yields an empty drill, never
/// an error. Under [`Lens::Files`] (spec 63 c3) a file drills to its entities, its members by spec
/// 119's member rule ([`member_file`]), through this same budget, truncation and ordering.
pub fn cluster_detail(graph: &Graph, key: &str, lens: &Lens) -> Neighborhood {
    let buckets = Buckets::new(graph, lens);
    // The cluster's members: every node [`whole_graph_lens_key`] folds to `key` that is a member of
    // it ([`Buckets::is_member`]), keyed by id for a deterministic, deduped set. A node the lens
    // EXCLUDES (a super-node under the code or concepts lens, or - spec 63 c1/c3/c4 - a
    // non-code-entity / membership-less node there) is never a member of any bucket, and a
    // placeholder the files lens resolves by its leaf is none of its definition file's members.
    let members: BTreeSet<&str> = graph
        .nodes
        .iter()
        .filter(|n| {
            buckets.is_member(n) && whole_graph_lens_key(&buckets, n).as_deref() == Some(key)
        })
        .map(|n| n.id.as_str())
        .collect();
    let total = members.len();

    // Choose the rendered members: WHOLE at/under budget, else the CLUSTER_RENDER_BUDGET highest
    // intra-cluster degree members (ties broken by id ascending, for a pick stable across polls).
    // `truncated` carries the full member count only when the cap fired.
    let (rendered, truncated) = if total <= CLUSTER_RENDER_BUDGET {
        (members.iter().copied().collect::<Vec<&str>>(), None)
    } else {
        let mut ranked = most_linked_first(graph, &members);
        ranked.truncate(CLUSTER_RENDER_BUDGET);
        (ranked, Some(total))
    };
    let rendered: BTreeSet<&str> = rendered.into_iter().collect();

    // The returned edges: currently-valid, BOTH endpoints in the RENDERED set (a dropped member's
    // edges never dangle). Built FIRST so the in-view degree counts exactly what a reader draws.
    let edges: Vec<NeighborhoodEdge> = graph
        .edges
        .iter()
        .filter(|e| {
            e.valid_to.is_none()
                && rendered.contains(e.from.as_str())
                && rendered.contains(e.to.as_str())
        })
        .map(|e| NeighborhoodEdge {
            from: e.from.clone(),
            to: e.to.clone(),
            rel: e.rel.to_string(),
            tier: e.tier.to_string(),
            // A neighborhood / drill edge is never a directed-call back edge (spec 52 c4).
            back: false,
        })
        .collect();

    // Each rendered node's degree WITHIN the returned set (the honest in-view degree [`neighborhood`]
    // reports): the count of returned edges incident to it, a self-loop once.
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &edges {
        *degree.entry(e.from.as_str()).or_default() += 1;
        if e.to != e.from {
            *degree.entry(e.to.as_str()).or_default() += 1;
        }
    }

    // Emit the rendered nodes in ascending-id order (the `rendered` BTreeSet order) for a poll-stable
    // layout, reusing `node_label` - the one label authority.
    let by_id: BTreeMap<&str, &Node> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let nodes: Vec<NeighborhoodNode> = rendered
        .iter()
        .filter_map(|id| {
            by_id.get(id).map(|n| {
                let d = degree.get(id).copied().unwrap_or(0);
                NeighborhoodNode {
                    id: n.id.clone(),
                    kind: n.kind.clone(),
                    label: node_label(n),
                    degree: d,
                    god: d > GOD_NODE_DEGREE_THRESHOLD,
                    // A neighborhood / drill node carries no directed-call layer or frontier (spec 52 c4).
                    layer: None,
                    frontier: None,
                    // A concepts-lens drill flags a member that realizes MORE THAN ONE concept (spec 54
                    // c3); every other lens leaves this false (the resolver's `shared` set is empty).
                    shared: buckets.is_shared(n.id.as_str()),
                }
            })
        })
        .collect();

    Neighborhood {
        // The panel echoes the drilled cluster key (labels the drill + its back link); a cluster is
        // not a hop-bounded walk, so `depth` is 0 and there is no query path or seed provenance.
        seed: key.to_string(),
        depth: 0,
        nodes,
        edges,
        path: Vec::new(),
        explain: None,
        truncated,
        // A grain text that names no grain folds no member; the drill says why.
        empty_state: lens.not_a_grain().map(|bad| bad.to_string()),
        // A cluster drill is not a directed-call view (spec 52 c4).
        dir: None,
        referenced_not_called: Vec::new(),
        // A drill is not the plain seeded-neighborhood path; it carries no memory rail (spec 63 c5).
        memory: None,
    }
}

/// The subject's MEMBER SET at its own grain (spec 55 c1), as the member NODES (so the fold can read
/// each member's kind / attrs). Dispatched on the SUBJECT'S node kind: a concept's `REALIZES`
/// members, a community's `IN_COMMUNITY` members, a file's members by [`member_file`] (its named
/// code entities, nested ones included, whatever `CONTAINS` reaches them), else the subject's own
/// singleton set; an unknown subject (absent from the graph) is empty. Deterministic - members come
/// out in ascending-id order - and deduped. `pub(crate)`: shared by [`card`] (a file's `top_entities` /
/// a concept's `top_evidence`) and `dash.rs`'s `reproject`.
pub fn member_set<'g>(graph: &'g Graph, subject: &str) -> Vec<&'g Node> {
    let by_id: BTreeMap<&str, &Node> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut ids: BTreeSet<&str> = BTreeSet::new();
    match by_id.get(subject).map(|n| n.kind.as_str()) {
        // A concept re-grains to the members that REALIZE it (spec 54).
        Some(KIND_CONCEPT) => {
            for e in &graph.edges {
                if e.valid_to.is_none() && e.rel == REL_REALIZES && e.to == subject {
                    ids.insert(e.from.as_str());
                }
            }
        }
        // A coupling community re-grains to its IN_COMMUNITY members (spec 53).
        Some(KIND_COMMUNITY) => {
            for e in &graph.edges {
                if e.valid_to.is_none() && e.rel == REL_IN_COMMUNITY && e.to == subject {
                    ids.insert(e.from.as_str());
                }
            }
        }
        // A file re-grains to its members (spec 119, THE MEMBER RULE): no edge is read.
        Some(KIND_FILE) => {
            ids.extend(
                graph
                    .nodes
                    .iter()
                    .filter(|n| member_file(n) == Some(subject))
                    .map(|n| n.id.as_str()),
            );
        }
        // A single entity (a code entity / doc / any other node) is its own member set.
        Some(_) => {
            ids.insert(subject);
        }
        // An unknown subject has no member set (the documented empty cell, spec 55 c2).
        None => {}
    }
    ids.into_iter()
        .filter_map(|id| by_id.get(id).copied())
        .collect()
}

/// Compute the seeded neighborhood of `seed` WITHIN the already-projected `graph` (spec 30 c5): a
/// breadth-first walk following currently-valid edges in EITHER direction up to `depth` hops, a
/// reached file also reaching its members and a reached member its file one hop on (spec 119,
/// THE MEMBER RULE, by [`member_file`]), returning the reachable nodes and the TIER-TAGGED edges
/// among them. This mirrors [`crate::contextgraph::ContextGraph::subgraph`]'s traversal
/// (both-direction, valid-only, the two member hops, node-and-edge-in-set) applied to the graph
/// the dash already loaded, so the route stays a pure
/// read over the projected inputs - a reader never re-queries the store. An unknown seed or an
/// empty graph yields an empty neighborhood (never an error), the graceful degradation the spec's
/// empty-graph case requires.
pub fn neighborhood(graph: &Graph, seed: &str, depth: i64) -> Neighborhood {
    neighborhood_of(graph, std::slice::from_ref(&seed.to_string()), seed, depth)
}

/// How many nodes of `withheld` - the part a read withheld beside `graph`, the nodes it withheld
/// and the edges it dropped for an end it withheld - the walk [`neighborhood_of`] takes from
/// `seeds` within `depth` hops reaches, stepping as the store's walk does: a withheld node is
/// counted and never stepped from, except that a withheld seed still reaches its members by THE
/// MEMBER RULE, which reads no edge. The label of a walk's answer counts these.
pub fn withheld_reached(graph: &Graph, withheld: &Graph, seeds: &[String], depth: i64) -> usize {
    let held: BTreeSet<&str> = withheld.nodes.iter().map(|n| n.id.as_str()).collect();
    if held.is_empty() {
        return 0;
    }
    let mut members_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut file_of_member: BTreeMap<&str, &str> = BTreeMap::new();
    for n in graph.nodes.iter().chain(&withheld.nodes) {
        if let Some(file) = member_file(n) {
            members_of.entry(file).or_default().push(n.id.as_str());
            file_of_member.insert(n.id.as_str(), file);
        }
    }
    // Each node's neighbours either way over the live edges: every answered edge, and a dropped
    // edge toward its withheld end alone.
    let mut adjacent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let answered = graph.edges.iter().map(|e| (e, true));
    for (e, answered) in answered.chain(withheld.edges.iter().map(|e| (e, false))) {
        if e.valid_to.is_some() {
            continue;
        }
        for (near, far) in [(&e.from, &e.to), (&e.to, &e.from)] {
            if answered || held.contains(far.as_str()) {
                adjacent.entry(near).or_default().push(far);
            }
        }
    }
    let mut reached: BTreeSet<&str> = seeds.iter().map(String::as_str).collect();
    let mut frontier: Vec<&str> = reached.iter().copied().collect();
    for _ in 0..depth {
        let mut next = Vec::new();
        for near in std::mem::take(&mut frontier) {
            let members = members_of.get(near).into_iter().flatten().copied();
            let far: Vec<&str> = match held.contains(near) {
                true => members.collect(),
                false => (members.chain(file_of_member.get(near).copied()))
                    .chain(adjacent.get(near).into_iter().flatten().copied())
                    .collect(),
            };
            for far in far {
                if reached.insert(far) && !held.contains(far) {
                    next.push(far);
                }
            }
        }
        frontier = next;
    }
    reached.iter().filter(|id| held.contains(*id)).count()
}

/// The multi-seed core of [`neighborhood`]: the seeded BFS over `seeds` (each seed is initially
/// reached, so the walk fans out from ALL of them at once), returning the reached nodes and the
/// tier-tagged edges among them, with `echo_seed` recorded as the response's `seed`. This is the
/// single traversal authority; the single-seed [`neighborhood`] is the one-element case. `dash.rs`'s
/// re-pointed run-tree click (spec 43) uses it to seed from a unit's several decision/finding
/// content nodes at once - the unit id itself being no longer a node - and still echo the unit id
/// the client asked for.
pub fn neighborhood_of(
    graph: &Graph,
    seeds: &[String],
    echo_seed: &str,
    depth: i64,
) -> Neighborhood {
    // Reached-node set (each seed is always in it, matching `subgraph`'s CTE seed rows), and a
    // BFS frontier of only the nodes newly reached at the previous hop, so `depth` bounds the number
    // of hops exactly as the recursive CTE's `depth < ?` does.
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut frontier: Vec<String> = Vec::new();
    for seed in seeds {
        if reached.insert(seed.clone()) {
            frontier.push(seed.clone());
        }
    }
    // THE MEMBER RULE's two hops (spec 119): each file's members and each member's file, read
    // off the nodes, never an edge.
    let mut members_of: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut file_of_member: BTreeMap<&str, &str> = BTreeMap::new();
    for n in &graph.nodes {
        if let Some(file) = member_file(n) {
            members_of.entry(file).or_default().push(n.id.as_str());
            file_of_member.insert(n.id.as_str(), file);
        }
    }
    let mut hops = 0;
    while hops < depth && !frontier.is_empty() {
        let mut next: Vec<String> = Vec::new();
        for near in &frontier {
            let members = members_of.get(near.as_str()).into_iter().flatten();
            let file = file_of_member.get(near.as_str());
            for far in members.chain(file) {
                if reached.insert(far.to_string()) {
                    next.push(far.to_string());
                }
            }
        }
        for e in &graph.edges {
            if e.valid_to.is_some() {
                continue; // an invalidated (superseded) edge is not currently valid
            }
            // Follow the edge in whichever direction touches the frontier: reaching `b` from an
            // edge `b -> a` when `a` is the seed proves the walk is undirected (an agent's blast
            // radius reaches both the decisions it made and the files that reference it).
            for (near, far) in [(&e.from, &e.to), (&e.to, &e.from)] {
                if frontier.iter().any(|f| f == near) && reached.insert(far.clone()) {
                    next.push(far.clone());
                }
            }
        }
        frontier = next;
        hops += 1;
    }

    // The tier-tagged edges of the neighborhood: currently-valid, both endpoints reached. Built
    // FIRST so the GOD-NODE degree is counted over the edges a reader actually draws.
    let edges: Vec<NeighborhoodEdge> = graph
        .edges
        .iter()
        .filter(|e| e.valid_to.is_none() && reached.contains(&e.from) && reached.contains(&e.to))
        .map(|e| NeighborhoodEdge {
            from: e.from.clone(),
            to: e.to.clone(),
            rel: e.rel.to_string(),
            tier: e.tier.to_string(),
            // A neighborhood / drill edge is never a directed-call back edge (spec 52 c4).
            back: false,
        })
        .collect();

    // Each node's degree WITHIN the returned neighborhood (spec 30 c6 GOD-NODE analysis): the count
    // of returned edges incident to it. Each edge adds one to each distinct endpoint, so a self-loop
    // counts once. A node reads as a hub only when enough of its neighbors are in the returned set,
    // which is the honest degree of what a reader renders (never a global-graph claim that the
    // depth-bounded pre-fetch could not back).
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &edges {
        *degree.entry(e.from.as_str()).or_default() += 1;
        if e.to != e.from {
            *degree.entry(e.to.as_str()).or_default() += 1;
        }
    }

    let nodes = graph
        .nodes
        .iter()
        .filter(|n| reached.contains(&n.id))
        .map(|n| {
            let d = degree.get(n.id.as_str()).copied().unwrap_or(0);
            NeighborhoodNode {
                id: n.id.clone(),
                kind: n.kind.clone(),
                label: node_label(n),
                degree: d,
                god: d > GOD_NODE_DEGREE_THRESHOLD,
                // A plain neighborhood node carries no directed-call layer or frontier (spec 52 c4).
                layer: None,
                frontier: None,
                // A plain neighborhood is not a lens fold, so no node is a shared concept member.
                shared: false,
            }
        })
        .collect();

    Neighborhood {
        seed: echo_seed.to_string(),
        depth,
        nodes,
        edges,
        // A plain seeded neighborhood carries no query path; the route fills it when given `from`/`to`.
        path: Vec::new(),
        // The seed's provenance (spec 30 c7); the route fills it from `explain`, absent by default.
        explain: None,
        // A seeded neighborhood is a COMPLETE node set (never capped); only `cluster_detail` sets this.
        truncated: None,
        // A seeded neighborhood reads no grain, so no grain text can leave it empty.
        empty_state: None,
        // A plain neighborhood is not a directed-call view (spec 52 c4): no direction, no
        // referenced-but-not-called sidecar. Absent, these keep the neighborhood byte-identical.
        dir: None,
        referenced_not_called: Vec::new(),
        // `dash.rs`'s `graph_json` fills this from `memory_rail` for the requested seed (spec 63 c5);
        // absent by default, matching `explain`'s own fill-after-construction pattern.
        memory: None,
    }
}

/// Compute the PROVENANCE of `node` (spec 30 c7): the graph facts that produced it - every
/// currently-valid edge incident to the node, each carrying its relation, endpoints, confidence
/// tier, and the source event POSITION that folded it. `explain(<node>)` answers "what produced
/// this node" purely over the already-projected `graph` (the same neighborhood input the rest of
/// a reader reads), reusing the graph's recorded [`crate::contextgraph::Edge::source`] stamp
/// rather than re-deriving any fold logic. Returns `None` when `node` is not a graph node (an
/// unknown / absent id explains nothing - the graceful empty a reader degrades to); a superseded
/// (invalidated) edge is not live provenance, matching the currently-valid view [`neighborhood`]
/// and [`path`] present.
pub fn explain(graph: &Graph, node: &str) -> Option<Explanation> {
    if !graph.nodes.iter().any(|n| n.id == node) {
        return None;
    }
    let sources: Vec<ProvenanceEdge> = graph
        .edges
        .iter()
        .filter(|e| e.valid_to.is_none() && (e.from == node || e.to == node))
        .map(|e| ProvenanceEdge {
            rel: e.rel.to_string(),
            from: e.from.clone(),
            to: e.to.clone(),
            tier: e.tier.to_string(),
            source: e.source,
        })
        .collect();
    Some(Explanation {
        node: node.to_string(),
        sources,
    })
}

/// The RATIONALE of a single node (spec 55, the rationale overlay data path): the decisions,
/// findings, and lessons attached to `node` through the live knowledge edges - a `decision` that
/// `GOVERNS` it, or a `finding` / `lesson` that is `ABOUT` it - as CONTENT-only [`RationaleLeaf`]s.
///
/// A leaf is the SOURCE of a currently-valid (`valid_to` unset) edge whose TARGET is `node`, whose
/// relation is [`REL_GOVERNS`] or [`REL_ABOUT`], and whose source node is a [`KIND_DECISION`],
/// [`KIND_FINDING`], or [`KIND_LESSON`]. Leaves are DEDUPED by id and sorted by `(kind, id)` - kind
/// first (so decisions, then findings, then lessons), id within a kind - so the same graph yields a
/// byte-identical list every request. A node with no attached decision/finding/lesson returns an
/// EMPTY vec. Pure over the already-projected `graph`, like [`explain`].
pub fn node_rationale(graph: &Graph, node: &str) -> Vec<RationaleLeaf> {
    // Collect the SOURCE of every live GOVERNS/ABOUT edge into `node` whose source node is a
    // decision / finding / lesson. Keyed by id in a `BTreeMap` so a leaf reached by two edges (a
    // decision that governs the node twice) is counted once.
    let mut leaves: BTreeMap<String, RationaleLeaf> = BTreeMap::new();
    for e in &graph.edges {
        if e.valid_to.is_some() || e.to != node {
            continue; // only LIVE edges that TARGET this node
        }
        if e.rel != REL_GOVERNS && e.rel != REL_ABOUT {
            continue; // excludes SUPERSEDES / DECIDED / ... - only the rationale attachments
        }
        let Some(src) = graph.nodes.iter().find(|n| n.id == e.from) else {
            continue;
        };
        if src.kind != KIND_DECISION && src.kind != KIND_FINDING && src.kind != KIND_LESSON {
            continue; // excludes a handbook-rule (also GOVERNS) and any other kind
        }
        leaves
            .entry(src.id.clone())
            .or_insert_with(|| RationaleLeaf {
                id: src.id.clone(),
                kind: src.kind.clone(),
                // CONTENT only: the summary attr. A finding's `by`/`unit` are deliberately not read.
                summary: src.attrs.get("summary").cloned().unwrap_or_default(),
            });
    }
    let mut leaves: Vec<RationaleLeaf> = leaves.into_values().collect();
    leaves.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.id.cmp(&b.id)));
    leaves
}

/// The display label of the concept `node`: its derived `label`, its id when the fold recorded none.
pub(crate) fn concept_label(node: &Node) -> String {
    (node.attrs.get("label"))
        .filter(|l| !l.is_empty())
        .unwrap_or(&node.id)
        .clone()
}

/// One CONCEPT a memory-rail subject REALIZES (spec 63 c5, spec 54's `REALIZES` edge read in the
/// MEMBER's own direction: `<member> --REALIZES--> <concept>`). Content only, like
/// [`RationaleLeaf`]: the concept's id and its derived display `label` (falling back to the id
/// when the fold recorded none), never the fold's resolution-grain bookkeeping.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ConceptRef {
    pub id: String,
    pub label: String,
}

/// The DOCKED MEMORY RAIL body (spec 63 c5): a subject's governing decisions, findings, and
/// concepts, grouped for a reader's rail cards. Decisions/findings are [`RationaleLeaf`]s - the
/// same GOVERNS/ABOUT content [`node_rationale`] computes - narrowed to [`KIND_DECISION`] /
/// [`KIND_FINDING`] only; a `lesson` is deliberately excluded (it is memory ABOUT the build
/// process, not the target project's design memory the rail exists to surface). Concepts are
/// [`ConceptRef`]s. Each list may be independently empty; a reader shows the rail only while
/// one of them has an entry.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MemoryRail {
    pub decisions: Vec<RationaleLeaf>,
    pub findings: Vec<RationaleLeaf>,
    pub concepts: Vec<ConceptRef>,
}

/// The memory rail of `node` (spec 63 c5, the SUBJECT VIEW's docked rail): `node`'s governing
/// decisions, its ABOUT findings, and the concepts it REALIZES - grouped for a reader, as a pure
/// SEPARATE read over the already-projected `graph` that never touches the walked
/// neighborhood - listing a subject's memory here adds no node to any `nodes`/`edges` list.
pub fn memory_rail(graph: &Graph, node: &str) -> MemoryRail {
    memory_rail_of(graph, std::slice::from_ref(&node.to_string()))
}

/// The multi-seed core of [`memory_rail`] (spec 63 c5, closing
/// adv-u63c5-rail-lies-empty-for-a-repointed-unit-seed): folds the governing decisions,
/// findings, and REALIZES concepts over EVERY seed in `seeds`, deduped by id, rather than a
/// single node. [`memory_rail`] is the one-element case - matching [`neighborhood_of`]'s own
/// multi-seed-core / single-seed-wrapper split, and reusing the SAME `effective_seeds` `dash.rs`'s
/// `graph_json` already computes (spec 43's `repoint_seed`).
pub fn memory_rail_of(graph: &Graph, seeds: &[String]) -> MemoryRail {
    let mut decisions: BTreeMap<String, RationaleLeaf> = BTreeMap::new();
    let mut findings: BTreeMap<String, RationaleLeaf> = BTreeMap::new();
    let mut concepts: BTreeMap<String, ConceptRef> = BTreeMap::new();
    for seed in seeds {
        for leaf in node_rationale(graph, seed) {
            match leaf.kind.as_str() {
                KIND_DECISION => {
                    decisions.entry(leaf.id.clone()).or_insert(leaf);
                }
                KIND_FINDING => {
                    findings.entry(leaf.id.clone()).or_insert(leaf);
                }
                // KIND_LESSON (or anything else node_rationale might ever return): build-process
                // memory, deliberately excluded from the target-project memory rail.
                _ => {}
            }
        }
        for e in &graph.edges {
            if e.valid_to.is_some() || &e.from != seed || e.rel != REL_REALIZES {
                continue; // only a LIVE edge, FROM this seed, of the REALIZES relation
            }
            let Some(target) = graph.nodes.iter().find(|n| n.id == e.to) else {
                continue;
            };
            if target.kind != KIND_CONCEPT {
                continue; // REALIZES targets only ever a concept; anything else is not a rail concept
            }
            concepts
                .entry(target.id.clone())
                .or_insert_with(|| ConceptRef {
                    id: target.id.clone(),
                    label: concept_label(target),
                });
        }
    }

    MemoryRail {
        decisions: decisions.into_values().collect(),
        findings: findings.into_values().collect(),
        concepts: concepts.into_values().collect(),
    }
}

/// A reference to another graph node from a [`Card`]'s chip list (spec 63 c2): id + kind +
/// display label, the raw material for a client-side chip whose click hands off to the id's OWN
/// taxonomy's lens.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CardRef {
    pub id: String,
    pub kind: String,
    pub label: String,
}

/// The METADATA CARD (spec 63 c2, "one hover-card anatomy everywhere"): the ONE card shape for
/// any subject of the graph, built by [`card`] as a pure read over the already-projected
/// graph, on demand for a SINGLE requested id. Every OTHER taxonomy than the card's own subject
/// lives here as METADATA, never a second graph node:
///
/// - a [`KIND_CODE_ENTITY`] subject carries its definition `file`/`line`, the coupling
///   `community` it belongs to (spec 53's default grain), the `concepts` it REALIZES, and
///   `decisions`/`findings` COUNTS;
/// - a [`KIND_FILE`] subject carries `top_entities` - its [`member_set`], by [`member_file`];
/// - a [`KIND_CONCEPT`] subject carries `top_evidence` - the [`member_set`] that REALIZES it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// This subject's degree over the WHOLE graph (unlike [`NeighborhoodNode::degree`], which is
    /// bounded to a returned view) - the card is fetched independent of any view, so it reports
    /// the honest whole-graph fact.
    pub degree: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub community: Option<String>,
    pub concepts: Vec<ConceptRef>,
    pub decisions: usize,
    pub findings: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top_entities: Vec<CardRef>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top_evidence: Vec<CardRef>,
    /// Spec 86 criterion 2 (PROOF LANDS ON THE CARD): the count of TEST-ORIGIN references the
    /// graph fold recorded onto this code entity (`0` for a code entity no test reaches, and for
    /// every non-code-entity subject, which carries no proof of its own). Read off the node's
    /// `proven_by` attr, defaulting to `0` on absence or a malformed value, never a panic.
    pub proven_by: usize,
    /// The `proven_by` evidence itself: each test-origin reference's own `file:line`, in fold
    /// order. Read off the node's `proof_evidence` attr, defaulting to empty on absence or a
    /// malformed value. Omitted from the wire when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub proof_evidence: Vec<String>,
}

/// `id`'s degree over the WHOLE graph (every currently-valid edge incident to it, either
/// direction; a self-loop counts once) - the card's own degree fact, distinct from
/// [`NeighborhoodNode::degree`]'s view-bounded count because a card is fetched on demand for one
/// subject, independent of any currently-drawn neighborhood; and the degree the MCP `around`
/// gives each node of the merged `Graph` it loaded (spec 119, SHOW IS ONE RENDERER).
pub fn whole_graph_degree(graph: &Graph, id: &str) -> usize {
    graph
        .edges
        .iter()
        .filter(|e| e.valid_to.is_none() && (e.from == id || e.to == id))
        .count()
}

/// The display name of the coupling COMMUNITY `id` belongs to at the DEFAULT resolution grain
/// (spec 53's `community/1/<n>`), or `None` when it carries no live membership at that grain.
/// Falls back to the community's own id when the derivation folded no explicit `label` attr for
/// it, matching [`bucket_label_index`]'s own `filter(|l| !l.is_empty())` discipline.
pub(crate) fn community_label(graph: &Graph, id: &str) -> Option<String> {
    let prefix = format!(
        "{COMMUNITY_ID_PREFIX}{}/",
        community::grain(community::DEFAULT_RESOLUTION)
    );
    let community_id = graph.edges.iter().find_map(|e| {
        (e.valid_to.is_none()
            && e.rel == REL_IN_COMMUNITY
            && e.from == id
            && e.to.starts_with(&prefix))
        .then_some(e.to.as_str())
    })?;
    let label = graph
        .nodes
        .iter()
        .find(|n| n.id == community_id)
        .and_then(|n| n.attrs.get("label"))
        .filter(|l| !l.is_empty())
        .cloned()
        .unwrap_or_else(|| community_id.to_string());
    Some(label)
}

/// A [`member_set`] node as a [`CardRef`] (id + kind + display label) - the shared mapping
/// [`card`]'s `top_entities` (a file's members) and `top_evidence` (a concept's REALIZES
/// members) both use, so the two chip lists are built by ONE conversion, never two. `kind` is the
/// member's OWN [`Node::kind`], never the subject's.
pub(crate) fn card_ref(n: &Node) -> CardRef {
    CardRef {
        id: n.id.clone(),
        kind: n.kind.clone(),
        label: node_label(n),
    }
}

/// The METADATA CARD of `id` (spec 63 c2): `None` when `id` is not a graph node (the graceful
/// empty every read of one node degrades to). See [`Card`] for the per-taxonomy field contract.
/// Reuses [`memory_rail`] for the concepts/decision/finding facts and [`member_set`] for a file's
/// members / a concept's realizing members - ONE read authority per fact, never a
/// second parallel derivation kept in sync by hand.
pub fn card(graph: &Graph, id: &str) -> Option<Card> {
    let node = graph.nodes.iter().find(|n| n.id == id)?;
    let rail = memory_rail(graph, id);
    let (top_entities, top_evidence) = match node.kind.as_str() {
        KIND_FILE => (
            member_set(graph, id).into_iter().map(card_ref).collect(),
            Vec::new(),
        ),
        KIND_CONCEPT => (
            Vec::new(),
            member_set(graph, id).into_iter().map(card_ref).collect(),
        ),
        _ => (Vec::new(), Vec::new()),
    };
    // `file`/`line` name a CODE ENTITY's definition site only: [`node_file`] names a file's OWN
    // id as its file (a file's path is its file), which would render as a meaningless
    // "file: <its own path>" row on a file's card, so this is gated on the entity kind.
    let (file, line) = if node.kind == KIND_CODE_ENTITY {
        (
            node_file(&node.kind, id).map(str::to_string),
            node.attrs.get("line").cloned(),
        )
    } else {
        (None, None)
    };
    // PROOF (spec 86 criterion 2): a code entity's own `proven_by`/`proof_evidence` attrs, gated
    // to KIND_CODE_ENTITY like `file`/`line` above - a file/concept/decision/... subject carries
    // no proof of its own, so it reports `0`/empty rather than reading a stray same-named attr.
    let (proven_by, proof_evidence) = if node.kind == KIND_CODE_ENTITY {
        (
            node.attrs
                .get("proven_by")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            node.attrs
                .get("proof_evidence")
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default(),
        )
    } else {
        (0, Vec::new())
    };
    Some(Card {
        id: id.to_string(),
        kind: node.kind.clone(),
        label: node_label(node),
        file,
        line,
        degree: whole_graph_degree(graph, id),
        community: community_label(graph, id),
        concepts: rail.concepts,
        decisions: rail.decisions.len(),
        findings: rail.findings.len(),
        top_entities,
        top_evidence,
        proven_by,
        proof_evidence,
    })
}

/// Compute the QUERY-PATH between two selected nodes (spec 30 c6): the shortest chain of node ids
/// from `from` to `to` (inclusive) over the graph's currently-valid edges, walked in EITHER
/// direction (the same undirected, valid-only traversal [`neighborhood`] uses). A breadth-first
/// search, so the returned chain is a fewest-hops path; ties break by the deterministic edge order.
/// Returns just `[from]` when `from == to` and an EMPTY path when `to` is unreachable or either
/// endpoint is absent, so a reader highlights a path only when one genuinely exists - never an
/// error. Pure over the already-projected `graph`, like every other read in this module.
pub fn path(graph: &Graph, from: &str, to: &str) -> Vec<String> {
    // Neither endpoint present -> no path (a selection that is not a node highlights nothing).
    let is_node = |id: &str| graph.nodes.iter().any(|n| n.id == id);
    if !is_node(from) || !is_node(to) {
        return Vec::new();
    }
    if from == to {
        return vec![from.to_string()];
    }
    // BFS over currently-valid edges, both-direction, recording each node's predecessor so the
    // shortest chain can be reconstructed once `to` is dequeued.
    let mut predecessor: BTreeMap<String, String> = BTreeMap::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    visited.insert(from.to_string());
    let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    queue.push_back(from.to_string());
    while let Some(current) = queue.pop_front() {
        for e in &graph.edges {
            if e.valid_to.is_some() {
                continue; // an invalidated (superseded) edge does not carry the path
            }
            for (near, far) in [(&e.from, &e.to), (&e.to, &e.from)] {
                if near == &current && visited.insert(far.clone()) {
                    predecessor.insert(far.clone(), current.clone());
                    if far == to {
                        // Reconstruct from `to` back to `from`, then reverse to a forward chain.
                        let mut chain = vec![to.to_string()];
                        let mut step = to.to_string();
                        while let Some(prev) = predecessor.get(&step) {
                            chain.push(prev.clone());
                            step = prev.clone();
                        }
                        chain.reverse();
                        return chain;
                    }
                    queue.push_back(far.clone());
                }
            }
        }
    }
    Vec::new()
}

/// One node in a seeded KG neighborhood (spec 30 c5). `label` is the node's human-readable handle
/// (its summary / title / name, else its id), so a reader renders it without re-deriving the
/// label, and `kind` lets a reader style it. `degree` and `god` are the c6 GOD-NODE analysis: the
/// node's degree WITHIN the returned neighborhood and whether that makes it a high-degree hub, so
/// a reader flags hubs without re-counting edges.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct NeighborhoodNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    /// This node's degree WITHIN the returned neighborhood: the number of returned (currently-valid,
    /// both-endpoints-in-set) edges incident to it. A self-loop counts once. It is the degree of
    /// what a reader actually draws, so a hub only reads as a hub when enough of its neighbors are
    /// in view.
    pub degree: usize,
    /// True when this node is a GOD-NODE (spec 30 c6): its in-neighborhood `degree` is strictly
    /// above [`GOD_NODE_DEGREE_THRESHOLD`], i.e. a high-degree hub a reader flags.
    pub god: bool,
    /// The DIRECTED-CALL LAYER (spec 52 c4): the node's SIGNED x-ordinate in a `view=calls` DAG -
    /// the seed is `0`, a callee sits at `+hop` (so a DOWN walk draws the seed at the LEFT), and a
    /// caller at `-hop` (so an UP walk draws the seed at the RIGHT); a `dir=both` walk carries both
    /// signs around the centered seed. The left-to-right renderer maps `layer` directly to x. `None`
    /// for every non-call node (a neighborhood / drill node), so those views are byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<i64>,
    /// The MULTI-CANDIDATE FRONTIER marker (spec 52 c4): when `Some`, this cross-file hop's name has
    /// more than one definition, so the walk did NOT descend it and returns the SORTED candidate
    /// definition ids for the human to re-seed on - honest by construction. `None` for a
    /// fully-resolved node and for every non-call node, so a plain neighborhood is byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontier: Option<Vec<String>>,
    /// The SHARED-MEMBERSHIP marker (spec 54 c3): true when this node realizes MORE THAN ONE derived
    /// concept, so a [`Lens::Concepts`] drill flags it. `false` (and omitted from the JSON) for a
    /// single-concept or membership-less node and for every non-concepts view.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub shared: bool,
}

/// One TIER-TAGGED edge in a seeded KG neighborhood (spec 30 c5). `tier` is the edge's confidence
/// tier (`extracted` / `inferred` / `ambiguous`) carried verbatim from the graph, so a later
/// criterion can partition edge visibility by tier without the server re-deriving it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct NeighborhoodEdge {
    pub from: String,
    pub to: String,
    pub rel: String,
    pub tier: String,
    /// The RECURSION / BACK-edge marker (spec 52 c4): true when this edge (in a `view=calls` DAG)
    /// points at a node whose layer is NOT deeper than its source - a recursion / mutual call the
    /// walk marked rather than followed a second time. Always `false` for a neighborhood / drill
    /// edge (and omitted from the JSON), so those views are byte-identical.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub back: bool,
}

/// The `/api/graph` body (spec 30 c5): the seeded neighborhood of a selected node as
/// self-contained JSON - the reachable nodes and the tier-tagged edges among them, plus the `seed`
/// and `depth` a reader echoes. Built by [`neighborhood`] from the graph the dash already
/// projected, so it is a pure read (never a live re-query, never an error).
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Neighborhood {
    pub seed: String,
    pub depth: i64,
    pub nodes: Vec<NeighborhoodNode>,
    pub edges: Vec<NeighborhoodEdge>,
    /// The QUERY-PATH between two selected nodes (spec 30 c6): the shortest chain of node ids from
    /// `from` to `to` (inclusive) over the currently-valid edges, filled ONLY when the route is
    /// given both `from=` and `to=`. Empty (and omitted from the JSON) for a plain seed request, so
    /// a reader highlights a path only when the operator has selected two nodes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<String>,
    /// The PROVENANCE of the SEED node (spec 30 c7): the events/decisions that produced it, as the
    /// currently-valid edges incident to the seed (each stamped with its source event position and
    /// tier). Filled by the route for a seed that resolves to a graph node; absent (omitted) for an
    /// unknown seed / empty graph, so a reader shows provenance only when there is a node to explain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<Explanation>,
    /// The DRILL RENDER-BUDGET marker (spec 42 c3): the FULL member count of a drilled cluster whose
    /// membership EXCEEDED [`CLUSTER_RENDER_BUDGET`], so a reader can caption "showing the N
    /// most-connected of M". Set ONLY by [`cluster_detail`] when the cap fired; omitted (`None`) for a
    /// COMPLETE node set - a plain [`neighborhood`] and a drill at/under the budget.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<usize>,
    /// Why a drill draws nothing: [`community::NotAGrain`]'s sentence when [`cluster_detail`]'s
    /// derived lens names no grain, as the overview and the re-projection say it. Omitted (`None`)
    /// for every other drill and every other view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<String>,
    /// The DIRECTED-CALL view marker (spec 52 c4): the direction the `view=calls` walk ran -
    /// `"down"` (execution path / callees), `"up"` (call sites / callers), or `"both"` (the flow
    /// through a centered seed). Set ONLY on a call view; omitted (`None`) for every neighborhood /
    /// overview / drill.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The UP call view's "referenced but not called" sidecar (spec 52 c4): the FILE nodes that
    /// import / use the seed's leaf at file level, or reference it from a definition within them
    /// (spec 117), but call it from no function. Carried verbatim
    /// from [`crate::contextgraph::CallGraph::referenced_not_called`], sorted by id. Empty (and
    /// omitted) for a DOWN walk and for every non-call view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub referenced_not_called: Vec<NeighborhoodNode>,
    /// The SUBJECT VIEW's docked MEMORY RAIL (spec 63 c5): the seed's governing decisions,
    /// findings, and concepts, grouped for a reader's rail cards - metadata on the subject, never
    /// additional graph nodes. Set ONLY by `dash.rs`'s `graph_json` (the plain seeded-neighborhood
    /// path); omitted for a cluster drill and a directed-call view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryRail>,
}

/// The PROVENANCE of a node (spec 30 c7): the graph facts that produced it, as a self-contained
/// view DTO over the already-projected neighborhood - so `explain(<node>)` answers "what produced
/// this node" without a second store query. Built by [`explain`] and carried on the `/api/graph`
/// response for the SEED node.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Explanation {
    /// The explained node's id (echoed so a reader can label the provenance section).
    pub node: String,
    /// The provenance facts: every currently-valid edge incident to the node, each stamped with the
    /// event that folded it. Empty when the node exists but is isolated (no incident edges).
    pub sources: Vec<ProvenanceEdge>,
}

/// One provenance fact (spec 30 c7): a currently-valid edge incident to an explained node, carrying
/// what the edge asserts (`rel` + its endpoints), the confidence `tier` it was folded at, and the
/// `source` event POSITION that produced it - so the operator can trace the node back to the event /
/// decision on the log that wove it into the graph. Read straight off the graph's recorded
/// [`crate::contextgraph::Edge::source`] stamp; `explain` re-derives no fold logic.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProvenanceEdge {
    pub rel: String,
    pub from: String,
    pub to: String,
    pub tier: String,
    pub source: Position,
}

/// One RATIONALE LEAF (spec 55, the rationale overlay "why" layer): a decision, finding, or lesson
/// attached to a graph node through a live knowledge edge - a `decision` that `GOVERNS` the node, or
/// a `finding` / `lesson` that is `ABOUT` it. It carries the leaf's CONTENT only - its `id`, its
/// `kind` (`"decision"` / `"finding"` / `"lesson"`), and its `summary` - and deliberately NOT the
/// builder-agent attribution a finding node also carries. Built by [`node_rationale`] over the
/// already-projected graph.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RationaleLeaf {
    /// The leaf node's id (the decision / finding / lesson id, so the client can key its disclosure).
    pub id: String,
    /// The leaf's node kind: [`KIND_DECISION`], [`KIND_FINDING`], or [`KIND_LESSON`].
    pub kind: String,
    /// The leaf's human CONTENT: the `summary` attr the fold records for a decision / finding /
    /// lesson node. Empty only if the node carries no summary (never for a real emitted leaf).
    pub summary: String,
}

/// One super-node in the whole-graph clustered overview (spec 42 c2): a [`cluster_key`] bucket the
/// reader draws as a single circle instead of its member nodes. `count` is how many graph nodes
/// folded into it (the circle's size) and `kind` is its DOMINANT member kind (the kind the most of
/// its members carry, for the circle's colour). Ties for the dominant kind resolve to the
/// lexicographically-smallest kind, so a given graph yields one stable colour per cluster. Built by
/// [`clustered_overview`] so the overview is a pure read over the already-projected graph.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Cluster {
    /// The cluster's fold key: a module DIRECTORY, the [`CLUSTER_ROOT`] sentinel, or a node KIND -
    /// whatever [`cluster_key`] folded its members into. Also a reader's cluster label.
    pub key: String,
    /// The number of graph nodes that folded into this cluster (its super-node size).
    pub count: usize,
    /// The cluster's DOMINANT member kind (the most common kind among its members; ties broken by the
    /// lexicographically-smallest kind), so a reader colours the super-node without re-counting.
    pub kind: String,
    /// The human DISPLAY label under [`Lens::Code`]: a coupling community's deterministic `label`
    /// attr (its highest-degree member, folded by the `CommunityAssigned` recording of spec 53 c3),
    /// so a reader names the subsystem instead of its opaque `community/<r>/<n>` id. Absent (skipped
    /// in JSON) under [`Lens::Files`] and for a non-community bucket, where `key` already names the
    /// module / kind - so the default files overview stays byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The tests attached to this bucket (the code store's test views): how many test entities
    /// prove the product it holds, whatever tests the view shows. Zero (skipped in JSON) for a
    /// bucket with none and under [`Lens::Files`].
    #[serde(skip_serializing_if = "is_zero")]
    pub tests: usize,
}

/// Whether `n` is zero: the serde skip for a count that is absent when none.
fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A weighted, symmetric edge between two DIFFERENT clusters in the overview (spec 42 c2): its
/// `weight` is the number of currently-valid graph edges that cross from one cluster to the other.
/// Directionless - `from` and `to` are canonicalized so `from <= to` by cluster key - so an `a -> b`
/// and a `b -> a` graph edge fold into ONE cluster edge whose weight sums both. Intra-cluster graph
/// edges (both endpoints in one cluster, self-loops included) contribute nothing. Built by
/// [`clustered_overview`], so a reader scales the line thickness by `weight` with no re-derivation.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ClusterEdge {
    /// The lexicographically-smaller endpoint cluster key (the canonical `from <= to` orientation).
    pub from: String,
    /// The lexicographically-larger endpoint cluster key.
    pub to: String,
    /// How many currently-valid graph edges cross between the two clusters (the line's thickness).
    pub weight: usize,
}

/// The whole-graph clustered overview (spec 42 c2): the DEFAULT KG view. Every graph node is folded
/// (by [`cluster_key`]) into a few dozen [`Cluster`] super-nodes and the [`ClusterEdge`]s among them,
/// plus the full node `total` so a reader can say "N nodes in M clusters". Bounded by the module /
/// kind count, never the node count, so it renders at any graph size. Built by [`clustered_overview`]
/// as a pure read over the already-projected graph - it adds no event type and never touches the
/// store.
#[derive(Debug, Serialize, PartialEq, Eq, Default)]
pub struct ClusterOverview {
    /// The cluster super-nodes, ordered deterministically by [`Cluster::key`].
    pub clusters: Vec<Cluster>,
    /// The cross-cluster edges, ordered deterministically by `(from, to)` key.
    pub edges: Vec<ClusterEdge>,
    /// The full graph node count (every node, folded or not), so a reader reports the whole size.
    pub total: usize,
    /// The documented empty state of a derived lens that folds nothing: [`community::NotAGrain`]'s
    /// sentence when its grain text names no grain, else [`CODE_LENS_UNDERIVED`] /
    /// [`CONCEPTS_LENS_UNDERIVED`] when its grain has NO assignments, so a reader says why instead
    /// of an error or a bare kind-bucket view; [`WHOLE_GRAPH_FILES_UNRESOLVED`] under [`Lens::Files`]
    /// when a non-empty graph resolves no node to a file. Absent (skipped in JSON) whenever a cluster
    /// folds and over an empty graph, so the default files overview stays byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<String>,
    /// The grain a derived lens displays ([`Lens::grain`]), read from the store or computed at
    /// read when the store holds another, and stated beside an empty state when nothing can be
    /// computed at it; absent under [`Lens::Files`] and when the lens's text names no grain, so the
    /// files overview stays byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grain: Option<String>,
    /// How many test entities the read hid, attached to a cluster or not: the caller sets it from
    /// the opened graph's `hidden_tests()`, since the drawn graph holds none of them. Skipped in
    /// JSON when none is hidden.
    #[serde(skip_serializing_if = "is_zero")]
    pub tests_hidden: usize,
}

// ---------------------------------------------------------------------------
// SEARCH (spec 93 criterion 5, authored beside the relocated five): a text lookup over the graph's
// node ids and labels - the sixth pure query, genuinely new (no dash.rs precursor). Deterministic
// and total: an empty query yields no hits rather than the whole graph, and ranking never depends on
// map/hash iteration order.
// ---------------------------------------------------------------------------

/// The default cap on [`search`]'s returned hits when a caller passes no explicit `limit` (a
/// `graph_query` request with `limit` omitted) - generous enough for a lookup panel to page through,
/// small enough that a broad query over a large graph still returns promptly.
pub const SEARCH_RESULT_LIMIT: usize = 50;

/// One [`search`] match: the node's id, kind, and display label (mirroring [`CardRef`]'s shape) plus
/// which FIELD matched, so a reader can show why a hit surfaced.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SearchHit {
    pub id: String,
    pub kind: String,
    pub label: String,
}

/// Text-search the graph's nodes by id / label (spec 93 criterion 5, authored beside the relocated
/// query engine): a case-insensitive match, ranked EXACT match first, then a PREFIX match, then a
/// SUBSTRING match elsewhere in the id or label - each tier sorted by id ascending for a
/// deterministic, poll-stable order - and capped to `limit` hits. An empty `query` returns no hits
/// (never the whole graph - a blank search box shows nothing rather than everything). Pure over the
/// already-projected `graph`, like every other query here.
pub fn search(graph: &Graph, query: &str, limit: usize) -> Vec<SearchHit> {
    if query.is_empty() {
        return Vec::new();
    }
    let q = query.to_lowercase();
    let mut ranked: Vec<(u8, &Node, String)> = graph
        .nodes
        .iter()
        .filter_map(|n| {
            let label = node_label(n);
            let id_l = n.id.to_lowercase();
            let label_l = label.to_lowercase();
            let rank = if id_l == q {
                0
            } else if label_l == q {
                1
            } else if id_l.starts_with(&q) || label_l.starts_with(&q) {
                2
            } else if id_l.contains(&q) || label_l.contains(&q) {
                3
            } else {
                return None;
            };
            Some((rank, n, label))
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, n, label)| SearchHit {
            id: n.id.clone(),
            kind: n.kind.clone(),
            label,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// THE TWO OPS (spec 93 criterion 5, THE QUERY ENGINE MOVES WITH THE OPS): `graph_load`/`graph_query`
// are the console ABI's op-level entry points over this engine. Both are stateless free functions -
// `graph_load` only PARSES a payload, `graph_query` only READS the `&Graph` it is given - so the
// console member crate (criterion 2) and the status parity fold (criterion 4) can wire the
// `"graph_load"`/`"graph_query"` op NAMES to these functions without owning a thread-local `Console`
// here; "no other unit touches these functions" (THE QUERY ENGINE MOVES WITH THE OPS) holds because
// wiring an op name to a call is not touching the query logic itself.
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct NeighborhoodParams {
    seed: String,
    #[serde(default)]
    depth: Option<i64>,
}

#[derive(Deserialize)]
struct CardParams {
    id: String,
}

#[derive(Deserialize)]
struct PathParams {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct CommunitiesParams {
    #[serde(default)]
    lens: Option<String>,
    #[serde(default)]
    resolution: Option<String>,
    /// A bucket key: present drills that bucket ([`cluster_detail`]); absent folds the whole graph
    /// ([`clustered_overview`]) - the same two-shape dispatch `dash.rs`'s `/api/graph` route makes
    /// on `cluster=`.
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
struct SearchParams {
    query: String,
    #[serde(default)]
    limit: Option<usize>,
}

/// Deserialize a `Graph` from its wire form (spec 93 criterion 5: "`graph_load` accepts the map
/// payload"): the JSON a page sends to load the graph the query ops then read. A malformed payload
/// is an [`Error`], never a panic - the console op layer (criterion 2) turns it into the documented
/// `{"error": ...}` reply.
pub fn graph_load(payload: &[u8]) -> Result<Graph, Error> {
    serde_json::from_slice(payload).map_err(|e| Error(format!("graph_load: {e}")))
}

/// Parse one op's JSON params, folding a deserialize failure into the SAME [`Error`] shape
/// [`graph_query`]'s unknown-kind arm uses, so the console op layer needs one error path for both.
fn parse_params<T: for<'de> Deserialize<'de>>(params: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(params).map_err(|e| Error(format!("graph_query: malformed params: {e}")))
}

/// Serialize a query result to a generic JSON [`serde_json::Value`] (rather than a `String`), so a
/// caller - a test, or the future console op layer - can inspect / re-embed the reply structurally
/// without a second parse.
fn to_value<T: Serialize>(v: T) -> Result<serde_json::Value, Error> {
    serde_json::to_value(v).map_err(|e| Error(format!("graph_query: {e}")))
}

/// Answer one of the five graph query KINDS over an already-loaded `graph` (spec 93 criterion 5,
/// "graph_query answers neighborhood, card, path, communities and search with the same results the
/// library's query functions return for the same graph"): `"neighborhood"` -> [`neighborhood`],
/// `"card"` -> [`card`], `"path"` -> [`path`], `"communities"` -> [`clustered_overview`] (no `key`
/// param) or [`cluster_detail`] (a `key` param, the bucket to drill), `"search"` -> [`search`]. An
/// unknown `kind` or malformed `params` is an [`Error`], never a panic - the console op layer turns
/// it into the documented `{"error": ...}` reply; this function itself never touches the console's
/// own state, so it is exactly as easy to call from a plain Rust test as from that op layer.
pub fn graph_query(graph: &Graph, kind: &str, params: &[u8]) -> Result<serde_json::Value, Error> {
    match kind {
        "neighborhood" => {
            let p: NeighborhoodParams = parse_params(params)?;
            let depth = p
                .depth
                .unwrap_or(DEFAULT_GRAPH_DEPTH)
                .clamp(0, MAX_GRAPH_DEPTH);
            to_value(neighborhood(graph, &p.seed, depth))
        }
        "card" => {
            let p: CardParams = parse_params(params)?;
            to_value(card(graph, &p.id))
        }
        "path" => {
            let p: PathParams = parse_params(params)?;
            to_value(path(graph, &p.from, &p.to))
        }
        "communities" => {
            let p: CommunitiesParams = parse_params(params)?;
            let lens = Lens::from_query(p.lens.as_deref(), p.resolution.as_deref());
            match p.key {
                Some(key) => to_value(cluster_detail(graph, &key, &lens)),
                None => to_value(clustered_overview(graph, &lens)),
            }
        }
        "search" => {
            let p: SearchParams = parse_params(params)?;
            to_value(search(
                graph,
                &p.query,
                p.limit.unwrap_or(SEARCH_RESULT_LIMIT),
            ))
        }
        other => Err(Error(format!("graph_query: unknown kind {other:?}"))),
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::contextgraph::KIND_FILE;
    use crate::test_support::node_with_attrs as node;

    fn graph() -> Graph {
        Graph {
            nodes: vec![
                node("src/dash.rs", KIND_FILE, &[]),
                node("src/dash.rs::card", KIND_CODE_ENTITY, &[("name", "card")]),
                node(
                    "src/dash.rs::cluster_detail",
                    KIND_CODE_ENTITY,
                    &[("name", "cluster_detail")],
                ),
                node(
                    "adj-u93c5-search",
                    KIND_DECISION,
                    &[("summary", "search is authored beside the relocated engine")],
                ),
            ],
            edges: Vec::new(),
        }
    }

    /// The shared case body: searching the fixture graph for `query` yields no hits.
    fn assert_no_hits(query: &str) {
        assert!(search(&graph(), query, 50).is_empty());
    }

    crate::test_cases! {
        /// An empty query yields no hits, never the whole graph - a blank search box shows nothing.
        an_empty_query_yields_no_hits: assert_no_hits("");
        /// A query matching nothing returns an empty vec, never an error.
        an_unmatched_query_returns_no_hits: assert_no_hits("no-such-thing-in-this-graph");
    }

    /// An EXACT id match (case-insensitive) ranks first, ahead of a mere substring match elsewhere.
    #[test]
    fn an_exact_id_match_ranks_before_a_substring_match() {
        let hits = search(&graph(), "SRC/DASH.RS", 50);
        assert_eq!(
            hits.first().map(|h| h.id.as_str()),
            Some("src/dash.rs"),
            "the exact (case-insensitive) id match should rank first: {hits:?}"
        );
    }

    /// A prefix match on the id ranks before a same-substring match buried mid-id, and both
    /// `card`-prefixed ids come back (a query with no exact match still finds every real hit).
    #[test]
    fn a_prefix_match_outranks_a_mid_id_substring_match_and_both_surface() {
        let hits = search(&graph(), "card", 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["src/dash.rs::card"],
            "only the entity actually named card should match 'card': {ids:?}"
        );
    }

    /// A query matching a node's LABEL (its `summary` attr, not its id) still finds it.
    #[test]
    fn a_query_matching_only_the_label_still_finds_the_node() {
        let hits = search(&graph(), "authored beside", 50);
        assert_eq!(
            hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["adj-u93c5-search"]
        );
    }

    /// `limit` caps the returned hits even when more match.
    #[test]
    fn limit_caps_the_returned_hit_count() {
        let hits = search(&graph(), "dash", 1);
        assert_eq!(hits.len(), 1, "limit=1 should cap to exactly one hit");
    }

    /// A node whose ID alone is a PREFIX match outranks a mere substring match even when
    /// that SAME node's own label is not a prefix match - the prefix tier is `id_l.starts_with
    /// OR label_l.starts_with`, not AND: an id-only prefix hit must not be demoted to the
    /// lower substring tier just because its label happens not to also start with the query.
    #[test]
    fn an_id_only_prefix_match_still_ranks_above_a_mere_substring_match() {
        let g = Graph {
            nodes: vec![
                // id is a PREFIX match ("findme..."); label ("unrelated-thing") is not -
                // must still rank in the prefix tier (2), not fall to the substring tier (3).
                node("findme-file.rs", KIND_FILE, &[("name", "unrelated-thing")]),
                // id contains "findme" only mid-string (never a prefix) and its label
                // doesn't match at all - genuinely tier 3 either way, and its id sorts
                // BEFORE "findme-file.rs" so a tier-3-vs-tier-3 tie would put it FIRST,
                // the opposite of the correct tier-2-vs-tier-3 order.
                node(
                    "aardvark-findme-mid.rs",
                    KIND_FILE,
                    &[("name", "irrelevant")],
                ),
            ],
            edges: Vec::new(),
        };
        let hits = search(&g, "findme", 50);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["findme-file.rs", "aardvark-findme-mid.rs"],
            "the id-prefix match must rank first even though its label is not a prefix \
             match: {ids:?}"
        );
    }
}

#[cfg(test)]
mod graph_ops_tests {
    use super::*;
    use crate::contextgraph::{KIND_FILE, REL_CONTAINS};
    use crate::test_support::node_with_attrs as node;

    fn sample_graph() -> Graph {
        Graph {
            nodes: vec![
                node("src/a.rs", KIND_FILE, &[]),
                node("src/a.rs::widget", KIND_CODE_ENTITY, &[("name", "widget")]),
                node("src/b.rs::gadget", KIND_CODE_ENTITY, &[("name", "gadget")]),
            ],
            edges: vec![Edge {
                from: "src/a.rs".to_string(),
                to: "src/a.rs::widget".to_string(),
                rel: REL_CONTAINS.into(),
                valid_from: 1,
                valid_to: None,
                source: 1,
                tier: "extracted".into(),
            }],
        }
    }

    /// `graph_load` round-trips a graph's own wire form (the shape [`graph_load`]'s doc promises:
    /// the JSON a page would send to load the graph the query ops then read).
    #[test]
    fn graph_load_parses_a_graphs_own_serialized_form() {
        let original = sample_graph();
        let payload = serde_json::to_vec(&original).unwrap();
        let loaded = graph_load(&payload).expect("a graph's own wire form must load");
        assert_eq!(loaded.nodes.len(), original.nodes.len());
        assert_eq!(loaded.edges.len(), original.edges.len());
    }

    /// A malformed payload is a graceful `Error`, never a panic.
    #[test]
    fn graph_load_rejects_malformed_json_without_panicking() {
        assert!(graph_load(b"not json").is_err());
    }

    /// THE CRITERION 5 PROOF: for the SAME graph, `graph_load` + `graph_query` answers every one of
    /// the five kinds with the SAME result the library's own query functions return directly - the
    /// exact claim spec 93 criterion 5's done-when names.
    #[test]
    fn graph_query_answers_every_kind_identically_to_the_direct_library_call() {
        let g = sample_graph();
        let payload = serde_json::to_vec(&g).unwrap();
        let loaded = graph_load(&payload).unwrap();

        let n = graph_query(&loaded, "neighborhood", br#"{"seed":"src/a.rs","depth":1}"#).unwrap();
        assert_eq!(n, to_value(neighborhood(&g, "src/a.rs", 1)).unwrap());

        let c = graph_query(&loaded, "card", br#"{"id":"src/a.rs::widget"}"#).unwrap();
        assert_eq!(c, to_value(card(&g, "src/a.rs::widget")).unwrap());

        let p = graph_query(
            &loaded,
            "path",
            br#"{"from":"src/a.rs","to":"src/a.rs::widget"}"#,
        )
        .unwrap();
        assert_eq!(
            p,
            to_value(path(&g, "src/a.rs", "src/a.rs::widget")).unwrap()
        );

        let overview = graph_query(&loaded, "communities", br#"{}"#).unwrap();
        assert_eq!(
            overview,
            to_value(clustered_overview(&g, &Lens::Files)).unwrap()
        );

        let drill = graph_query(&loaded, "communities", br#"{"key":"src"}"#).unwrap();
        assert_eq!(
            drill,
            to_value(cluster_detail(&g, "src", &Lens::Files)).unwrap()
        );

        let s = graph_query(&loaded, "search", br#"{"query":"widget"}"#).unwrap();
        assert_eq!(
            s,
            to_value(search(&g, "widget", SEARCH_RESULT_LIMIT)).unwrap()
        );
    }

    /// The shared case body: `graph_query` over the sample graph answers `kind` with `params`
    /// as a graceful `Error`, never a panic.
    fn assert_rejected(kind: &str, params: &[u8]) {
        let g = sample_graph();
        assert!(graph_query(&g, kind, params).is_err());
    }

    crate::test_cases! {
        /// An unknown op kind is a graceful `Error`, never a panic - the console op layer's
        /// documented `{"error": ...}` reply contract.
        graph_query_rejects_an_unknown_kind_without_panicking: assert_rejected("no-such-op", b"{}");
        /// Malformed params for a real kind is a graceful `Error`, never a panic.
        graph_query_rejects_malformed_params_without_panicking: assert_rejected("card", b"not json");
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;
    use crate::contextgraph::TIER_EXTRACTED;
    use crate::test_support::edge;
    use crate::test_support::plain;

    /// `path` over the graph of `nodes` and `edges` finds no path from `from` to `to`.
    fn assert_no_path(nodes: Vec<Node>, edges: Vec<Edge>, from: &str, to: &str, why: &str) {
        let g = Graph { nodes, edges };
        assert_eq!(path(&g, from, to), Vec::<String>::new(), "{why}");
    }

    crate::test_cases! {
        /// `path`'s own documented contract: an EMPTY path when "either endpoint is absent" - `to`
        /// need not be UNREACHABLE, it must not even be a real NODE. The gate is
        /// `!is_node(from) || !is_node(to)`, not `&&` (both absent): either one missing is already
        /// disqualifying, so a dangling edge (an endpoint string naming no real node - a malformed
        /// projection the function must still refuse defensively) must never let the walk "find" a
        /// `to` that never passed the is-a-node gate.
        an_absent_to_endpoint_yields_no_path_even_via_a_dangling_edge: assert_no_path(
            vec![plain("src/a.rs", KIND_FILE)],
            // "ghost" is never a node, only an edge endpoint.
            vec![edge("src/a.rs", "ghost", REL_ABOUT, TIER_EXTRACTED)],
            "src/a.rs",
            "ghost",
            "to is not a real node, so no path may be returned even though a dangling edge \
             names it",
        );
        /// `is_node`'s contract is IDENTITY (`n.id == id`), not "some OTHER node's id differs from
        /// this string" - with 2+ real nodes in the graph, that inverted check is true for almost
        /// any string, including one naming no real node at all. The `from == to` same-endpoint
        /// short-circuit runs AFTER the is-a-node guard, so a fabricated id equal to itself must
        /// still be caught there, never fall through to report a one-node path to a node that does
        /// not exist.
        neither_endpoint_a_real_node_yields_no_path_even_when_they_are_equal: assert_no_path(
            vec![plain("src/a.rs", KIND_FILE), plain("src/b.rs", KIND_FILE)],
            vec![edge("src/a.rs", "src/b.rs", REL_ABOUT, TIER_EXTRACTED)],
            "ghost",
            "ghost",
            "neither endpoint is a real node, so no path - not even the trivial one-node path \
             a same-endpoint shortcut would otherwise report",
        );
    }
}

#[cfg(test)]
mod member_set_tests {
    use super::*;
    use crate::contextgraph::{REL_CONTAINS, TIER_EXTRACTED};
    use crate::test_support::{
        edge_valid_to, file_half, leaf_named_node, member_graph, plain, BARE_PARENT, FILE_MATE,
        LEAF_PLACEHOLDER, MAKE_TARGET, NESTED_METHOD, RANGE_ARTIFACT,
    };

    /// `member_set` of `of` over the graph of `nodes` and `edges` is exactly `members`.
    fn assert_members(nodes: Vec<Node>, edges: Vec<Edge>, of: &str, members: &[&str], why: &str) {
        let g = Graph { nodes, edges };
        let ids: Vec<&str> = member_set(&g, of).iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, members, "{why}: {ids:?}");
    }

    /// The ids of the nodes [`neighborhood`] reaches in [`member_graph`] from `seed` within
    /// `depth` hops, sorted.
    fn member_graph_reach(seed: &str, depth: i64) -> Vec<String> {
        let mut ids: Vec<String> = neighborhood(&member_graph(), seed, depth)
            .nodes
            .into_iter()
            .map(|n| n.id)
            .collect();
        ids.sort();
        ids
    }

    crate::test_cases! {
        /// `member_set` of a COMMUNITY counts ONLY a currently-valid `IN_COMMUNITY` edge whose
        /// target is EXACTLY this community - all three conjuncts load-bearing, each proven by an
        /// edge that satisfies every OTHER one: a superseded membership, a live `IN_COMMUNITY`
        /// edge to a DIFFERENT community, and a live edge of a DIFFERENT rel to THIS community must
        /// every one be excluded, while the one edge satisfying all three is the only member.
        member_set_of_a_community_counts_only_its_own_live_in_community_edges:
            assert_members(
                vec![
                    plain("community/1/0", KIND_COMMUNITY),
                    plain("community/1/1", KIND_COMMUNITY),
                    plain("src/w.rs::w", KIND_CODE_ENTITY), // the one genuine live member
                    plain("src/x.rs::x", KIND_CODE_ENTITY), // live IN_COMMUNITY, wrong community
                    plain("src/y.rs::y", KIND_CODE_ENTITY), // right rel+target, but superseded
                    plain("src/z.rs::z", KIND_CODE_ENTITY), // right target, wrong rel
                ],
                vec![
                    edge_valid_to("src/w.rs::w", "community/1/0", REL_IN_COMMUNITY, TIER_EXTRACTED, None),
                    edge_valid_to("src/x.rs::x", "community/1/1", REL_IN_COMMUNITY, TIER_EXTRACTED, None),
                    edge_valid_to("src/y.rs::y", "community/1/0", REL_IN_COMMUNITY, TIER_EXTRACTED, Some(9)),
                    edge_valid_to("src/z.rs::z", "community/1/0", REL_ABOUT, TIER_EXTRACTED, None),
                ],
                "community/1/0",
                &["src/w.rs::w"],
                "only the live, right-rel, right-target edge should count as membership",
            );
        /// `member_set` of a FILE is its named code entities by `member_file` (spec 119, THE
        /// MEMBER RULE), reading no edge: `src/w.rs::w` (a live `CONTAINS`), `::y` (a superseded
        /// one) and `::z` (an edge of another rel) carry `name` and are all three members, while
        /// `src/x.rs::x`, named in another file's range though a live `CONTAINS` from this file
        /// reaches it, and the nameless in-range `src/w.rs::v` are not.
        member_set_of_a_file_holds_its_named_entities_whatever_their_contains_edges: assert_members(
            vec![
                plain("src/w.rs", KIND_FILE),
                plain("src/x.rs", KIND_FILE),
                leaf_named_node("src/w.rs::w"),
                leaf_named_node("src/x.rs::x"),
                leaf_named_node("src/w.rs::y"),
                leaf_named_node("src/w.rs::z"),
                plain("src/w.rs::v", KIND_CODE_ENTITY),
            ],
            vec![
                edge_valid_to("src/w.rs", "src/w.rs::w", REL_CONTAINS, TIER_EXTRACTED, None),
                edge_valid_to("src/w.rs", "src/x.rs::x", REL_CONTAINS, TIER_EXTRACTED, None),
                edge_valid_to("src/w.rs", "src/w.rs::y", REL_CONTAINS, TIER_EXTRACTED, Some(9)),
                edge_valid_to("src/w.rs", "src/w.rs::z", REL_ABOUT, TIER_EXTRACTED, None),
            ],
            "src/w.rs",
            &["src/w.rs::w", "src/w.rs::y", "src/w.rs::z"],
            "a file's members are its named code entities, whatever edge reaches them",
        );
        /// THE MEMBER RULE over nested ids with no file `CONTAINS` (spec 119): a file's member
        /// set holds its nested method and the file-mate beside it, never the placeholder, the
        /// bare parent or the named artifact in its range.
        member_set_of_a_file_holds_its_nested_method_and_no_nameless_or_artifact_node:
            assert_members(
                member_graph().nodes,
                Vec::new(),
                file_half(NESTED_METHOD),
                &[NESTED_METHOD, FILE_MATE],
                "a.rs's members",
            );
        /// An extensionless file's target is its member (spec 119): `Makefile::all` in
        /// `Makefile`'s set.
        member_set_of_an_extensionless_file_holds_its_target: assert_members(
            member_graph().nodes,
            Vec::new(),
            file_half(MAKE_TARGET),
            &[MAKE_TARGET],
            "Makefile's members",
        );
    }

    /// The file half of an id ends at its first `#`, whatever the name before it looks like, and one with none
    /// is whole.
    #[test]
    fn an_anchor_is_cut_at_the_first_sign_of_one() {
        for (id, file) in [
            ("docs/d.md#why", "docs/d.md"),
            ("Makefile#L2", "Makefile"),
            ("src/a.rs#L2#3", "src/a.rs"),
            ("#why", ""),
            ("src/a.rs", "src/a.rs"),
            ("", ""),
        ] {
            assert_eq!(sans_anchor(id), file, "{id}");
        }
    }

    #[test]
    fn member_file_names_the_file_of_a_named_code_entity_alone() {
        let g = member_graph();
        let file_of = |id: &str| {
            let node = g.nodes.iter().find(|n| n.id == id).unwrap();
            member_file(node)
        };
        let ids = [
            NESTED_METHOD,
            LEAF_PLACEHOLDER,
            BARE_PARENT,
            RANGE_ARTIFACT,
            MAKE_TARGET,
        ];
        let files: Vec<Option<&str>> = ids.into_iter().map(file_of).collect();
        let nested_file = file_half(NESTED_METHOD);
        assert_eq!(
            files,
            [
                Some(nested_file),
                None,
                None,
                None,
                Some(file_half(MAKE_TARGET))
            ]
        );
    }

    #[test]
    fn a_file_reaches_its_members_and_a_member_its_file_one_hop_on() {
        let file = file_half(NESTED_METHOD).to_string();
        let (method, mate) = (NESTED_METHOD.to_string(), FILE_MATE.to_string());
        assert_eq!(member_graph_reach(&file, 0), [file.as_str()]);
        assert_eq!(
            member_graph_reach(&file, 1),
            [file.clone(), method.clone(), mate.clone()]
        );
        assert_eq!(
            member_graph_reach(NESTED_METHOD, 1),
            [file.clone(), method.clone()]
        );
        assert_eq!(member_graph_reach(NESTED_METHOD, 2), [file, method, mate]);
    }

    #[test]
    fn a_placeholder_reaches_no_file() {
        assert_eq!(member_graph_reach(LEAF_PLACEHOLDER, 1), [LEAF_PLACEHOLDER]);
    }
}

#[cfg(test)]
mod bucket_fold_edge_case_tests {
    use super::*;

    /// A file id with a LEADING slash (an absolute-looking path) still names a real
    /// directory-less file: `rsplit_once('/')` finds a separator but the part before it is
    /// EMPTY, which must still fall back to [`CLUSTER_ROOT`] - the guard is `!dir.is_empty()`,
    /// not an unconditional match, or an empty-string "directory" would leak out as the
    /// cluster key instead of the root bucket.
    #[test]
    fn a_leading_slash_file_id_folds_to_cluster_root_not_an_empty_directory() {
        assert_eq!(cluster_key("/root.rs", KIND_FILE), CLUSTER_ROOT);
    }

    /// A CONCEPT super-node is excluded from its own (or any) concepts-lens bucket - it IS a
    /// bucket, never a member - so `Buckets::key` must return `None` for it, never
    /// `Some(node.kind)`. Pins `excludes_super_node`'s `Lens::Concepts` arm
    /// (`kind == KIND_CONCEPT`) specifically: a mutant flipping it to `!=` would instead
    /// exclude every NON-concept node from the concepts fold and let a concept super-node
    /// leak in as if it were an ordinary membership-less member.
    #[test]
    fn a_concept_super_node_is_excluded_from_the_concepts_lens_member_fold() {
        let lens = Lens::Concepts {
            resolution: "1".to_string(),
        };
        let g = Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
        };
        let buckets = Buckets::new(&g, &lens);
        let concept = Node {
            id: "concept/1/0".to_string(),
            kind: KIND_CONCEPT.to_string(),
            attrs: BTreeMap::new(),
        };
        assert_eq!(
            buckets.key(&concept),
            None,
            "a concept super-node must never fold into a bucket under the concepts lens"
        );
    }
}

#[cfg(test)]
mod cluster_detail_budget_ranking_tests {
    use super::*;
    use crate::contextgraph::TIER_EXTRACTED;
    use crate::test_support::edge_valid_to;
    use crate::test_support::{plain, ONE_COMMUNITY};

    /// `cluster_detail`'s INTRA-CLUSTER degree fold only ever shows up in the OUTPUT through
    /// WHICH members survive an over-budget cluster's truncation - under budget every member
    /// renders regardless of degree - so this drives a cluster over [`CLUSTER_RENDER_BUDGET`]
    /// and pins the kept/dropped split against three load-bearing details of that fold:
    ///
    /// - a member reached ONLY by a SUPERSEDED (invalidated) edge must stay at degree 0 (the
    ///   `valid_to.is_none()` membership conjunct);
    /// - a member reached ONLY as an edge's `to` endpoint must still gain real degree (the
    ///   `e.to != e.from` non-self-loop guard's TRUE branch, and the `+=` accumulate it guards,
    ///   are both load-bearing for a purely-incoming edge - a mutant that turns either into a
    ///   no-op silently drops it).
    #[test]
    fn an_over_budget_cluster_ranks_members_by_the_real_intra_cluster_degree() {
        let lens = Lens::Code {
            resolution: "1".to_string(),
        };

        let mut nodes = vec![Node {
            id: ONE_COMMUNITY.to_string(),
            kind: KIND_COMMUNITY.to_string(),
            attrs: BTreeMap::new(),
        }];
        let mut edges = Vec::new();

        // The anchor: sends one VALID edge to the receiver (real degree for both ends) and one
        // SUPERSEDED edge to the victim (must contribute nothing to either end).
        nodes.push(plain("a0-anchor", KIND_CODE_ENTITY));
        edges.push(edge_valid_to(
            "a0-anchor",
            ONE_COMMUNITY,
            REL_IN_COMMUNITY,
            TIER_EXTRACTED,
            None,
        ));
        nodes.push(plain("zzz-receiver", KIND_CODE_ENTITY));
        edges.push(edge_valid_to(
            "zzz-receiver",
            ONE_COMMUNITY,
            REL_IN_COMMUNITY,
            TIER_EXTRACTED,
            None,
        ));
        edges.push(edge_valid_to(
            "a0-anchor",
            "zzz-receiver",
            REL_ABOUT,
            TIER_EXTRACTED,
            None,
        ));
        nodes.push(plain("zzz-victim", KIND_CODE_ENTITY));
        edges.push(edge_valid_to(
            "zzz-victim",
            ONE_COMMUNITY,
            REL_IN_COMMUNITY,
            TIER_EXTRACTED,
            None,
        ));
        edges.push(edge_valid_to(
            "a0-anchor",
            "zzz-victim",
            REL_ABOUT,
            TIER_EXTRACTED,
            Some(1),
        ));
        // 59 filler members with no degree-bearing edge at all (degree 0, tied with the
        // victim); ids "f00000".."f00058" all sort before both "zzz-..." ids.
        for i in 0..59 {
            let id = format!("f{i:05}");
            edges.push(edge_valid_to(
                &id,
                ONE_COMMUNITY,
                REL_IN_COMMUNITY,
                TIER_EXTRACTED,
                None,
            ));
            nodes.push(plain(&id, KIND_CODE_ENTITY));
        }
        // total members = anchor + receiver + victim + 59 fillers = 62, over the 60 budget by
        // exactly 2.

        let g = Graph { nodes, edges };
        let drill = cluster_detail(&g, ONE_COMMUNITY, &lens);
        assert_eq!(drill.truncated, Some(62));
        assert_eq!(drill.nodes.len(), 60);
        let kept: BTreeSet<&str> = drill.nodes.iter().map(|n| n.id.as_str()).collect();

        assert!(
            kept.contains("a0-anchor"),
            "the sender of the real edge always ranks in (degree 1)"
        );
        assert!(
            kept.contains("zzz-receiver"),
            "a member reached only as an edge's `to` endpoint must still gain real degree and \
             rank ahead of the degree-0 tier, even though its id sorts after every filler and \
             the victim"
        );
        assert!(
            !kept.contains("zzz-victim"),
            "a SUPERSEDED edge must contribute no degree - the victim stays tied with the \
             degree-0 fillers and, carrying the largest id in that tie, is one of the two \
             dropped"
        );
    }
}

/// The lens views the files-lens tests compare.
#[cfg(test)]
mod lens_views {
    use super::*;

    /// The files-lens key of each node of `g`, in node order.
    pub(super) fn files_lens_keys(g: &Graph) -> Vec<Option<String>> {
        let buckets = Buckets::new(g, &Lens::Files);
        g.nodes
            .iter()
            .map(|n| whole_graph_lens_key(&buckets, n))
            .collect()
    }
}

/// Spec 116 criterion 4, A DATA MEMBER IS NO CALL TARGET, at the files lens: a bare placeholder
/// never resolves onto a data member, which folds under its own file.
#[cfg(test)]
mod call_target_tests {
    use super::lens_views::files_lens_keys;
    use super::*;
    use crate::test_support::kinded_def_node;
    use crate::test_support::plain;

    /// The files-lens key of each of `ids` in a graph of `defs` - `(id, kind)` definitions -
    /// and the bare placeholder `src/b.rs::%x`.
    fn files_keys(defs: &[(&str, &str)], ids: &[&str]) -> Vec<Option<String>> {
        let mut nodes = vec![plain("src/b.rs::%x", KIND_CODE_ENTITY)];
        nodes.extend(defs.iter().map(|(id, kind)| kinded_def_node(id, kind)));
        let g = Graph {
            nodes,
            edges: Vec::new(),
        };
        let keys = files_lens_keys(&g);
        ids.iter()
            .map(|id| keys[g.nodes.iter().position(|n| n.id == *id).unwrap()].clone())
            .collect()
    }

    fn files(keys: &[Option<&str>]) -> Vec<Option<String>> {
        keys.iter().map(|k| k.map(str::to_string)).collect()
    }

    /// A placeholder beside only a `member` of its leaf folds nowhere; the member folds under
    /// its own file.
    fn a_lone_member_resolves_no_placeholder(member: &str) {
        assert_eq!(
            files_keys(&[("src/a.rs::x", member)], &["src/b.rs::%x", "src/a.rs::x"]),
            files(&[None, Some("src/a.rs")])
        );
    }

    crate::test_cases! {
        a_lone_field_resolves_no_placeholder: a_lone_member_resolves_no_placeholder("field");
        a_lone_property_resolves_no_placeholder:
            a_lone_member_resolves_no_placeholder("property");
        a_lone_declaration_resolves_no_placeholder:
            a_lone_member_resolves_no_placeholder("declaration");
    }

    #[test]
    fn a_placeholder_resolves_past_every_member_onto_the_one_fn() {
        assert_eq!(
            files_keys(
                &[
                    ("src/a.rs::x", "field"),
                    ("src/c.rs::x", "function"),
                    ("src/d.rs::x", "declaration"),
                    ("src/p.rs::x", "property"),
                ],
                &["src/b.rs::%x", "src/a.rs::x", "src/d.rs::x", "src/p.rs::x"]
            ),
            files(&[
                Some("src/c.rs"),
                Some("src/a.rs"),
                Some("src/d.rs"),
                Some("src/p.rs")
            ])
        );
    }

    #[test]
    fn the_candidate_index_holds_call_targets_only() {
        let g = Graph {
            nodes: vec![
                kinded_def_node("src/a.rs::x", "field"),
                kinded_def_node("src/k.rs::x", "constant"),
                kinded_def_node("src/c.rs::x", "function"),
                kinded_def_node("src/d.rs::x", "declaration"),
                kinded_def_node("src/p.rs::x", "property"),
                kinded_def_node("src/p.rs::y", "property"),
            ],
            edges: Vec::new(),
        };
        assert_eq!(
            defs_by_entity_suffix(&g),
            BTreeMap::from([("x", vec!["src/c.rs::x", "src/k.rs::x"])])
        );
    }
}

/// Spec 119 criterion 1, THE LEAF KEYS RESOLUTION: one cut [`split_id`] and one node leaf
/// [`node_leaf`] key the in-memory readers, a nested definition `a.rs::T::new` answering file
/// `b.rs`'s placeholder of its leaf.
#[cfg(test)]
mod leaf_tests {
    use super::lens_views::files_lens_keys;
    use super::*;
    use crate::test_support::{def_node, empty_named_node, plain};

    /// The nested definition `a.rs::T::new` and `b.rs`'s placeholder of `new`.
    fn nested_and_placeholder() -> Graph {
        Graph {
            nodes: vec![
                def_node("a.rs::T::new", "new"),
                plain("b.rs::%new", KIND_CODE_ENTITY),
            ],
            edges: Vec::new(),
        }
    }

    #[test]
    fn an_id_is_cut_once_at_its_first_separator() {
        assert_eq!(
            ["a.rs::T::new", "a.rs", "Makefile::all", "a.rs::"].map(split_id),
            [
                ("a.rs", Some("T::new")),
                ("a.rs", None),
                ("Makefile", Some("all")),
                ("a.rs", Some("")),
            ]
        );
        // The leaf is the rest half less one leading sigil, and only a rest half beginning with
        // the sigil, a placeholder's, has one.
        assert_eq!(
            [
                "b.rs::%new",
                "b.rs::%%x",
                "b.rs::new",
                "a.rs::",
                "a.rs",
                "a.rs::%"
            ]
            .map(leaf_of),
            [Some("new"), Some("%x"), None, None, None, Some("")]
        );
        // The file half answers `file_of` as at the base.
        assert_eq!(
            ["docs/x.md", "docs/x.md#sec", "foo::bar"].map(file_of),
            [Some("docs/x.md"), Some("docs/x.md"), None]
        );
    }

    #[test]
    fn a_path_query_is_looked_up_by_the_text_after_its_last_separator() {
        // (the path, its qualifier, its leaf, whether it is cut at a `::`); a path with a
        // qualifier is also joined back from its three parts, the cut's inverse.
        let cases = [
            ("T::new", Some("T"), "new", true),
            ("S.field", Some("S"), "field", false),
            ("a::b.c", Some("a::b"), "c", false),
            ("a.b::c", Some("a.b"), "c", true),
            ("a.rs::T::new", Some("a.rs::T"), "new", true),
            ("new", None, "new", false),
            ("T::%", Some("T"), "%", true),
            ("T::", Some("T"), "", true),
            ("::x", Some(""), "x", true),
            ("T:new", None, "T:new", false),
        ];
        for (path, qualifier, leaf, path_qualified) in cases {
            assert_eq!(
                (split_path(path), path_leaf(path), is_path_qualified(path)),
                ((qualifier, leaf), leaf, path_qualified),
                "{path}"
            );
            if let Some(qualifier) = qualifier {
                assert_eq!(qualified_name(qualifier, path_qualified, leaf), path);
            }
        }
    }

    #[test]
    fn a_separator_is_read_back_as_the_qualifier_kind_it_writes() {
        // (the separator, whether it writes a path qualifier, none for no qualifier kind); a
        // kind is also written back by qualified_name, the pairing's other direction.
        let cases = [
            ("::", Some(true)),
            (".", Some(false)),
            (":", None),
            ("", None),
            ("::.", None),
            ("->", None),
        ];
        for (separator, path) in cases {
            assert_eq!(separator_is_path(separator), path, "{separator:?}");
            if let Some(path) = path {
                assert_eq!(qualified_name("Q", path, "x"), format!("Q{separator}x"));
            }
        }
    }

    #[test]
    fn a_placeholder_is_its_file_and_its_leaf_behind_one_sigil() {
        assert_eq!(
            [("b.rs", "new"), ("b.rs", "%x"), ("Makefile", "")].map(|(f, l)| placeholder_id(f, l)),
            ["b.rs::%new", "b.rs::%%x", "Makefile::%"].map(str::to_string)
        );
        assert_eq!(leaf_of(&placeholder_id("b.rs", "%x")), Some("%x"));
    }

    #[test]
    fn node_leaf_is_a_non_empty_name_else_the_ids_leaf() {
        let unnamed = empty_named_node("b.rs::%new");
        assert_eq!(
            [
                node_leaf(&def_node("a.rs::T::new", "new")),
                node_leaf(&def_node("f.ts::%", "%")),
                node_leaf(&unnamed),
                node_leaf(&plain("x", KIND_CODE_ENTITY)),
                node_leaf(&plain("b.rs::%T.new", KIND_CODE_ENTITY)),
                node_leaf(&plain("b.rs::%T::new", KIND_CODE_ENTITY)),
            ],
            [
                Some("new"),
                Some("%"),
                Some("new"),
                None,
                Some("new"),
                Some("new")
            ]
        );
    }

    #[test]
    fn defs_by_entity_suffix_keys_a_nested_definition_by_its_leaf() {
        let mut g = nested_and_placeholder();
        g.nodes.push(empty_named_node("c.rs::new"));
        assert_eq!(
            defs_by_entity_suffix(&g),
            BTreeMap::from([("new", vec!["a.rs::T::new"])])
        );
    }

    #[test]
    fn the_files_lens_folds_a_placeholder_under_its_leafs_nested_definition() {
        let mut g = nested_and_placeholder();
        g.nodes.push(empty_named_node("c.rs::%new"));
        assert_eq!(files_lens_keys(&g), vec![Some("a.rs".to_string()); 3]);
    }
}

/// Spec 117, SEVERAL NARROWED CANDIDATES NEVER PREFER THEIR FILE, at the files lens: a
/// placeholder keyed by a qualified name binds by its leaf.
#[cfg(test)]
mod qualified_placeholder_tests {
    use super::lens_views::files_lens_keys;
    use super::*;
    use crate::test_support::{def_node, node_with_optional_attrs};

    /// One row: what the row shows, each definition with its file, the down-hop carried, the
    /// placeholder's key.
    type Row<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        Option<&'a str>,
        Option<&'a str>,
    );

    /// Each row: the definitions of the leaf `new` the graph holds, the `candidates` attribute
    /// the placeholder `b.rs::%T.new` carries, and the file the files lens folds it under. It
    /// keeps the definitions of its leaf its attribute names, the resolver's down-hop, and every
    /// one when it carries none or one that does not parse: exactly one kept gives its file.
    #[test]
    fn the_files_lens_folds_a_qualified_placeholder_by_its_leaf_over_its_down_hop() {
        let both = [("a.rs::T::new", "a.rs"), ("c.rs::U::new", "c.rs")];
        let cases: [Row; 6] = [
            (
                "a down-hop of both definitions",
                &both,
                Some(r#"["a.rs::T::new","c.rs::U::new"]"#),
                None,
            ),
            (
                "a down-hop of one shown definition and one the graph does not hold",
                &both,
                Some(r#"["c.rs::U::new","tests/t.rs::T::new"]"#),
                Some("c.rs"),
            ),
            (
                "a down-hop of none the graph holds",
                &both,
                Some(r#"["tests/t.rs::T::new"]"#),
                None,
            ),
            ("no down-hop carried, two definitions", &both, None, None),
            (
                "no down-hop carried, one definition",
                &both[1..],
                None,
                Some("c.rs"),
            ),
            (
                "a down-hop that does not parse, one definition",
                &both[1..],
                Some("c.rs::U::new"),
                Some("c.rs"),
            ),
        ];
        for (case, defs, carried, want) in cases {
            let mut nodes = vec![node_with_optional_attrs(
                "b.rs::%T.new",
                KIND_CODE_ENTITY,
                &[("candidates", carried)],
            )];
            nodes.extend(defs.iter().map(|(d, _)| def_node(d, "new")));
            let g = Graph {
                nodes,
                edges: Vec::new(),
            };
            let mut want = vec![want.map(str::to_string)];
            want.extend(defs.iter().map(|(_, file)| Some(file.to_string())));
            assert_eq!(files_lens_keys(&g), want, "{case}");
        }
    }
}

/// Spec 119 criterion 13, THE FILE HALF IS ONE READ: the file an id names is read by its kind,
/// one id per arm of the kind table observed through [`cluster_key`].
#[cfg(test)]
mod file_half_tests {
    use super::lens_views::files_lens_keys;
    use super::*;
    use crate::contextgraph::{KIND_DESIGN_DOC, KIND_FILE};
    use crate::test_support::{card_file, def_node, plain};

    #[test]
    fn cluster_key_folds_an_id_by_the_file_its_kind_names() {
        assert_eq!(
            [
                ("Makefile::all", KIND_CODE_ENTITY),
                ("docs/design/x.md", KIND_DESIGN_DOC),
                ("v1.2-choice", KIND_DECISION),
                ("src/utils/Makefile", KIND_FILE),
                // A code entity whose id holds no `::`, or whose file half is empty, names no file.
                ("src/a.rs", KIND_CODE_ENTITY),
                ("::x", KIND_CODE_ENTITY),
            ]
            .map(|(id, kind)| cluster_key(id, kind)),
            [
                CLUSTER_ROOT,
                "docs/design",
                KIND_DECISION,
                "src/utils",
                KIND_CODE_ENTITY,
                KIND_CODE_ENTITY,
            ]
            .map(str::to_string)
        );
    }

    #[test]
    fn an_id_alone_names_the_file_a_node_of_it_is_in() {
        // (the id, the file it names)
        let cases = [
            ("src/a.rs::T::draw", Some("src/a.rs")),
            ("src/a.rs", Some("src/a.rs")),
            ("Makefile::all", Some("Makefile")),
            ("docs/d.md#why", Some("docs/d.md")),
            ("::x", None),
            ("src", None),
            ("concept/1/0", None),
            ("", None),
        ];
        assert_eq!(cases.map(|(id, _)| (id, file_named(id))), cases);
    }

    /// The files lens folds `Makefile::all`, and the placeholder `src/b.rs::%all` of its leaf,
    /// under `Makefile`, and its card gives it `file` `Makefile`.
    #[test]
    fn the_files_lens_and_the_card_give_an_extensionless_files_entity_its_file() {
        let g = Graph {
            nodes: vec![
                def_node("Makefile::all", "all"),
                plain("src/b.rs::%all", KIND_CODE_ENTITY),
            ],
            edges: Vec::new(),
        };
        assert_eq!(files_lens_keys(&g), vec![Some("Makefile".to_string()); 2]);
        assert_eq!(card_file(&g, "Makefile::all"), Some("Makefile".to_string()));
    }
}

/// A record's reference citing a line or a span of lines of a file names that file; no other
/// reference is cut, whatever other suffix it carries.
#[cfg(test)]
mod line_citation_tests {
    use super::*;

    #[test]
    fn a_reference_citing_lines_of_a_file_names_the_file_and_no_other_is_cut() {
        assert_eq!(
            ["tests/x.rs:12", "tests/x.rs:12-20", "tests/x.rs"].map(referenced_id),
            ["tests/x.rs"; 3]
        );
        let kept = [
            "tests/x.rs:",
            "tests/x.rs:-20",
            "tests/x.rs:12-",
            "tests/x.rs:1-2-3",
            "tests/x.rs:1a",
            "a.rs::f",
            "a.rs::f:12",
            "crate::path::name",
            "adv-x",
            "stage:12",
            "Makefile:12",
            "a.rs:12:5",
            "docs/x.md#sec:12",
        ];
        assert_eq!(kept.map(referenced_id), kept);
    }

    /// A PLACE IS WITHIN A PART when it is the part, or is inside it: a definition, a section or a
    /// rationale line within its file, a method or a field within its type, a file within each folder
    /// above it, whatever line it cites. A name that only begins as the part's does is another part, a
    /// dot after a file's or a folder's name begins no field, a `#` counts after a file alone, and a part
    /// is within nothing it holds. The part is read as the place is: a line it cites and a slash it ends
    /// with are no part of its name.
    #[test]
    fn a_place_is_within_a_part_it_is_or_is_inside() {
        // (the place a record names, the part, whether it is within it)
        let cases = [
            ("src/a.rs", "src/a.rs", true),
            ("src/a.rs:12", "src/a.rs", true),
            ("src/a.rs:12-20", "src", true),
            ("src/a.rs::T", "src/a.rs", true),
            ("src/a.rs::T::draw", "src/a.rs::T", true),
            ("src/a.rs::T::draw", "src/a.rs::T::draw", true),
            ("src/a.rs::T.name", "src/a.rs::T", true),
            ("src/a.rs::T.name", "src/a.rs", true),
            ("src/cli/a.rs::f", "src/cli", true),
            ("src/cli/a.rs", "src", true),
            ("adv-x", "adv-x", true),
            ("src/ab.rs", "src/a", false),
            ("src/a.rs::Tab", "src/a.rs::T", false),
            ("src/a.rs", "src/a.rs::T", false),
            ("src", "src/a.rs", false),
            ("lib/src/a.rs", "src/a.rs", false),
            ("src/a.rs::", "src/a.rs", false),
            ("src/a.rs::T.", "src/a.rs::T", false),
            ("src/a.rs::Tab.name", "src/a.rs::T", false),
            ("src/a.rs.md", "src/a.rs", false),
            ("src/a.rs", "src/a", false),
            ("", "src", false),
            // A folder may be written with a slash after it, and a part as a line of a file.
            ("src/", "src", true),
            ("src/", "src/", true),
            ("src/cli/", "src", true),
            ("src/a.rs", "src/", true),
            ("src/a.rs::T", "src/a.rs:12", true),
            ("src/a.rs:3", "src/a.rs:12-20", true),
            ("srcs/a.rs", "src/", false),
            ("src", "src/cli/", false),
            // Either may be written from the folder it is in.
            ("src/cli/a.rs", "./src/cli", true),
            ("./src/cli/a.rs:3", "src/cli/", true),
            ("./src/a.rs", "././src/a.rs", true),
            ("../src/a.rs", "src", false),
            (".src/a.rs", "src", false),
            // A section of a document and a rationale line are written with `#` after their file.
            ("docs/d.md#why", "docs/d.md", true),
            ("docs/d.md#why", "docs", true),
            ("docs/d.md#Type::new", "docs/d.md", true),
            ("src/a.rs#L2", "src/a.rs", true),
            ("./src/a.rs#L2", "src/a.rs:7", true),
            ("docs/d.md#why", "docs/d.md#why", true),
            // Only a file has lines, so a line's anchor counts after a name with no extension too.
            ("Makefile#L2", "Makefile", true),
            ("Makefile#why", "Makefile", false),
            ("Makefile#L", "Makefile", false),
            ("Makefile#L2a", "Makefile", false),
            ("docs/d.md2#why", "docs/d.md", false),
            ("docs/d.md#", "docs/d.md", false),
            ("docs#why", "docs", false),
            ("src/a.rs::T#why", "src/a.rs::T", false),
            ("src/a.rs::T#L2", "src/a.rs::T", false),
            ("docs/d.md#how", "docs/d.md#why", false),
            ("docs/d.md#why#more", "docs/d.md#why", false),
            ("docs/d.md#why#L2", "docs/d.md#why", false),
            ("docs/d.md", "docs/d.md#why", false),
        ];
        for (place, part, within) in cases {
            assert_eq!(is_within(place, part), within, "{place} within {part}");
        }
    }
}

/// [`fold_buckets`]' STAND-IN: a keyed node `is_member` rejects carries the coupling edges of the
/// bucket its key names and adds nothing to that bucket's count or kind, and a stand-in whose key
/// no member names makes no bucket, so it carries no edge.
#[cfg(test)]
mod fold_tests {
    use super::*;
    use crate::contextgraph::{REL_CALLS, TIER_EXTRACTED};
    use crate::test_support::{edge, plain};

    #[test]
    fn a_stand_in_carries_its_buckets_edges_and_is_none_of_its_members() {
        let nodes = [
            plain("a", KIND_CODE_ENTITY),
            plain("b", KIND_CODE_ENTITY),
            plain("b-stand-in", KIND_ARTIFACT),
            plain("lone-stand-in", KIND_CODE_ENTITY),
        ];
        let key = |n: &Node| {
            let key = match n.id.as_str() {
                "a" => "A",
                "lone-stand-in" => "C",
                _ => "B",
            };
            Some(key.to_string())
        };
        let calls = [
            edge("a", "b-stand-in", REL_CALLS, TIER_EXTRACTED),
            edge("a", "lone-stand-in", REL_CALLS, TIER_EXTRACTED),
        ];
        let (clusters, edges) = fold_buckets(
            nodes.iter(),
            &calls,
            key,
            |n| !n.id.ends_with("stand-in"),
            &BTreeMap::new(),
        );
        assert_eq!(
            (clusters.iter())
                .map(|c| (c.key.as_str(), c.count, c.kind.as_str()))
                .collect::<Vec<_>>(),
            [("A", 1, KIND_CODE_ENTITY), ("B", 1, KIND_CODE_ENTITY)],
            "a stand-in is none of its bucket's members and makes no bucket of its own"
        );
        assert_eq!(
            edges,
            [ClusterEdge {
                from: "A".to_string(),
                to: "B".to_string(),
                weight: 1,
            }],
            "a stand-in carries the edges of the bucket a member makes, and of no other"
        );
    }
}
