//! The context graph's domain model and its interface: the node, edge and relation vocabulary, the
//! graph and call-graph values, the event types and payloads the offline passes record, and the
//! `RecordFold`, `ContextGraph` and `Neighbors` traits, plus the pure query engine over a projected [`Graph`] (`query`). The
//! sqlite projector lives in `rigger-graph`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::code_facts::MentionKind;
use crate::code_view::{CodeView, Head, Tests, ViewFilter};
use crate::eventstore::{Event, Position};

// THE QUERY ENGINE MOVES WITH THE OPS (spec 93 criterion 5): the pure graph query functions
// (`neighborhood`, `card`, `path`, `clustered_overview`, `cluster_detail`, `communities`'s
// dispatch, `search`) and the `graph_load`/`graph_query` ops, relocated from `dash.rs` - `core`,
// like this module itself, never gated.
pub mod groups;
pub mod query;

/// One part of the project's code as its page shows it (spec 303).
pub mod part;

// Node kinds. Rigger's own vocabulary, never a consuming project's domain.
pub const KIND_DECISION: &str = "decision";
pub const KIND_ARTIFACT: &str = "artifact";
pub const KIND_AGENT: &str = "agent";
pub const KIND_GATE: &str = "gate";
pub const KIND_UNIT: &str = "unit";
pub const KIND_LESSON: &str = "lesson";
/// A workflow STAGE node (spec 92 criterion 2, THE WHOLE PRODUCT IS COVERED): one entry of the
/// project's own `.rigger/workflow.yml` `stages:` map (`plan`, `implement`, `checkin`, ...) - the
/// workflow DEFINITION itself, never a live run's per-unit instance (spec 43 de-noised those; a
/// `stage` node is definitional, folded from a `DocConceptExtracted` event exactly like a
/// `design-doc`, never from a run's `UnitStarted`/`UnitIntegrated`). Its id is `stage:<name>`,
/// matching the Design text's own `stage:implement` example. Distinct from [`KIND_UNIT`] (a
/// de-noised run-instance kind no fold projects any more) and reuses [`KIND_GATE`] / [`KIND_AGENT`]
/// for the sibling `gate:<name>` / `agent:<name>` definition nodes this same pass folds.
pub const KIND_STAGE: &str = "stage";
/// A review finding a lens / adversary raised about a unit's files. It is the
/// cross-agent memory the three review tiers communicate THROUGH: a reviewer emits
/// a ReviewFinding, the projector folds it ABOUT the files it concerns, and the
/// later tiers (and concurrent lenses) RETRIEVE it via grounding, never via the
/// conductor hand-threading one agent's stdout into another's prompt.
pub const KIND_FINDING: &str = "finding";
/// A definition site extracted from source (a function, type, module, and so on): the code
/// half of the one graph (spec 29a). Folded from a `CodeEntityExtracted` event, so code
/// structure is a rebuildable projection over the log, not a mutable side index. Its id is
/// `<file>::<path>`, the path its language gives it in the file (spec 119, IDS FOLLOW THE
/// LANGUAGE'S PATH: `T::new`, `S.field`, a file-level definition's own name); its attrs carry the
/// name, its leaf, the rigger `Kind` string, the 1-based line, and the language it was parsed as.
pub const KIND_CODE_ENTITY: &str = "code-entity";
/// The sigil that marks a placeholder's leaf in its id, `<file>::%<leaf>` (spec 119), or the
/// qualified name a call keeping several candidates writes, `<file>::%<Q>::<leaf>` or
/// `<file>::%<Q>.<leaf>` (spec 117): `%` begins no identifier in any registered grammar.
/// [`query::leaf_of`] strips exactly one.
pub const PLACEHOLDER_SIGIL: char = '%';
/// The code kind (a code entity's `kind` attr) of a constructor: function-like, so a reference
/// inside one has it as caller.
pub const CODE_KIND_CONSTRUCTOR: &str = "constructor";
/// The code kind of a macro, whose body is function-like to the caller rule.
pub const CODE_KIND_MACRO: &str = "macro";
/// The code kind of a declaration: a function, method or constructor with no body. Never a
/// caller: a reference in its signature takes the next enclosing definition.
pub const CODE_KIND_DECLARATION: &str = "declaration";
/// The code kind of a function with a body.
pub const CODE_KIND_FUNCTION: &str = "function";
/// The code kind of a method with a body.
pub const CODE_KIND_METHOD: &str = "method";
/// The code kind of a type.
pub const CODE_KIND_TYPE: &str = "type";
/// The code kind of a trait.
pub const CODE_KIND_TRAIT: &str = "trait";
/// The code kind of an impl block.
pub const CODE_KIND_IMPL: &str = "impl";
/// The code kind of a module.
pub const CODE_KIND_MODULE: &str = "module";
/// The code kind of a constant.
pub const CODE_KIND_CONSTANT: &str = "constant";
/// The code kind of a definition no other kind names.
pub const CODE_KIND_OTHER: &str = "other";
/// The code kind of a field, a data member of a type.
pub const CODE_KIND_FIELD: &str = "field";
/// The code kind of a property, a data member read through accessors.
pub const CODE_KIND_PROPERTY: &str = "property";
/// The code kind of a static.
pub const CODE_KIND_STATIC: &str = "static";
/// The code kind of a variant of an enumerated type.
pub const CODE_KIND_VARIANT: &str = "variant";
/// The code kind of a variable.
pub const CODE_KIND_VARIABLE: &str = "variable";
/// Every code kind, in the order that settles a node the definitions of one file share: of the
/// definitions one generation of a file asserts on one node, the node takes the kind and line of
/// the one whose kind comes first here, the lower line and then the lesser kind string breaking
/// a tie. A kind string outside the list ranks with [`CODE_KIND_OTHER`], last.
pub const CODE_KIND_PRECEDENCE: [&str; 16] = [
    CODE_KIND_TYPE,
    CODE_KIND_TRAIT,
    CODE_KIND_IMPL,
    CODE_KIND_FUNCTION,
    CODE_KIND_METHOD,
    CODE_KIND_MACRO,
    CODE_KIND_CONSTRUCTOR,
    CODE_KIND_VARIANT,
    CODE_KIND_CONSTANT,
    CODE_KIND_STATIC,
    CODE_KIND_VARIABLE,
    CODE_KIND_DECLARATION,
    CODE_KIND_PROPERTY,
    CODE_KIND_FIELD,
    CODE_KIND_MODULE,
    CODE_KIND_OTHER,
];
/// Where `kind` stands in [`CODE_KIND_PRECEDENCE`]: a kind outside the list ranks with its last
/// member, `other`.
pub fn kind_rank(kind: &str) -> usize {
    CODE_KIND_PRECEDENCE
        .iter()
        .position(|listed| *listed == kind)
        .unwrap_or(CODE_KIND_PRECEDENCE.len() - 1)
}
/// The order that picks one of the definitions sharing a node (spec 116, A SHARED NODE TAKES ONE
/// KIND; spec 119, ONE PATH, ONE EVENT): a definition of `kind` at `line` ranks by its kind's
/// place in [`CODE_KIND_PRECEDENCE`] ([`kind_rank`]), then by its line, the lesser first.
pub fn definition_precedence(kind: &str, line: u32) -> (usize, u32) {
    (kind_rank(kind), line)
}
/// The code kinds no call resolves onto: a data member, and a declaration, whose calls reach
/// its implementation.
pub const NON_TARGET_KINDS: [&str; 3] =
    [CODE_KIND_FIELD, CODE_KIND_PROPERTY, CODE_KIND_DECLARATION];

/// Whether a named code entity of `kind` (its `kind` attr, `None` when it carries none) is a
/// call target: a definition a call, a tier, a proof or a retirement resolves against. False
/// exactly for a kind in [`NON_TARGET_KINDS`].
pub fn is_call_target(kind: Option<&str>) -> bool {
    kind.is_none_or(|k| !NON_TARGET_KINDS.contains(&k))
}

/// Whether a node of `kind` holds a grouping attachment of relation `rel`: a community's
/// `IN_COMMUNITY` edge only from a `file` or a `code-entity`, a concept's `REALIZES` from any
/// member. The fold detaches and revives by it, and the composed view joins the tree's groupings
/// by it.
pub fn holds_attachment(kind: &str, rel: &str) -> bool {
    rel != REL_IN_COMMUNITY || [KIND_FILE, KIND_CODE_ENTITY].contains(&kind)
}

/// A source file container node (spec 29a): the `<rel-path>` node that holds a file's top-level
/// extracted definitions through `CONTAINS`, each nested one hanging off its parent instead
/// (spec 119, CONTAINS IS STRUCTURE). Folded alongside the entities, so a query can reach a
/// file's structure the same way it reaches the decisions that govern the file.
pub const KIND_FILE: &str = "file";
/// A design-intent doc / doc-section node (spec 29b): a reference-architecture doc,
/// `architecture.md`, or an addendum (and its `##` sections) ingested as first-class design
/// knowledge. Folded from a `DocConceptExtracted` event, so the reference architecture becomes a
/// set of queryable nodes in the very graph it specifies. Its id is the doc's relative path (a
/// whole-doc node) or `<doc>#<section-slug>` (a section node); its attrs carry the title and the
/// source doc. This is the design half of the one graph (the RA / addenda / `architecture.md`).
pub const KIND_DESIGN_DOC: &str = "design-doc";
/// A load-bearing architecture-decision node (spec 29b): an ADR, a `design-intent-gaps` entry, or
/// any recorded decision that CONSTRAINS the code. Folded from a `DocConceptExtracted` event, so
/// an agent editing a subsystem reaches the load-bearing decision that binds it. Distinct from the
/// dev-loop `decision` kind (a `DecisionMade` from the run's own event stream): an `arch-decision`
/// is design knowledge ingested from a doc, keyed by its source path.
pub const KIND_ARCH_DECISION: &str = "arch-decision";
/// A handbook-rule node (spec 29b): a spec-shape or loop-discipline rule that GOVERNS authoring.
/// Folded from a `DocConceptExtracted` event, so a reviewer reaches the rule that governs a file.
pub const KIND_HANDBOOK_RULE: &str = "handbook-rule";
/// A rationale node (spec 29b): a `# WHY:` / `# NOTE:` inline comment attached to a code entity,
/// capturing the LOCAL design intent behind that code. Folded from a `DocConceptExtracted` event;
/// its id is `<file>#L<line>` (the comment's source site), so a later criterion can link it to the
/// entity it explains.
pub const KIND_RATIONALE: &str = "rationale";
/// A coupling-community node (spec 53): a derived subsystem - a set of code entities and files that
/// call and reference each other densely, regardless of directory - grouped by the offline,
/// deterministic community-detection pass. Its id is `community/<resolution>/<n>` (so distinct
/// resolution grains coexist as distinct communities); its attrs carry the `resolution`, the pass's
/// content `hash`, and a deterministic `label` (its highest-degree member's label). Folded from a
/// `CommunityAssigned` event, never computed at request time, so the `lens=code` view is a pure read
/// over an already-projected grouping.
pub const KIND_COMMUNITY: &str = "community";
/// A concept node (spec 54, the CONCEPTS lens): a derived IDEA the project is about - "the knowledge
/// graph", "review adjudication" - a connected region of the INTENT layer (design docs, handbook
/// rules, specs, rationale) plus the code that layer governs/specifies/constrains/explains, grouped
/// by the offline, deterministic derivation. Concepts cannot be read off ids or directories; they
/// span both. Its id is `concept/<resolution>/<n>` (so distinct resolution grains coexist as distinct
/// concepts); its attrs carry the `resolution`, the pass's content `hash`, and a deterministic
/// `label` (the title of its most-central document member). Folded from a `ConceptDerived` event,
/// never computed at request time, so the `lens=concepts` view is a pure read over an
/// already-projected grouping.
pub const KIND_CONCEPT: &str = "concept";

// Edge relationships.
pub const REL_DECIDED: &str = "DECIDED";
pub const REL_SUPERSEDES: &str = "SUPERSEDES";
pub const REL_TOUCHES: &str = "TOUCHES";
pub const REL_GOVERNS: &str = "GOVERNS";
pub const REL_GATED_BY: &str = "GATED_BY";
pub const REL_ABOUT: &str = "ABOUT";
pub const REL_BLOCKS: &str = "BLOCKS";
pub const REL_ASSIGNED_TO: &str = "ASSIGNED_TO";
/// The acting reviewer raised this finding (a DECIDED-style provenance link from
/// the `by` agent to the finding node).
pub const REL_RAISED: &str = "RAISED";
/// A definition's parent CONTAINS it (spec 29a; spec 119, CONTAINS IS STRUCTURE): the structural
/// edge from an enum to its variant, a struct, union or variant to its field, an impl or trait
/// to its associated item, an inline mod or enclosing fn to its item, and from a `file` node to
/// each `code-entity` node folded from a definition of that file with no parent; and from a
/// `mod x;` node to the file its module row resolves to (spec 117, MODULE ROOTS AT READ), which
/// declares a module and couples nothing ([`declares_a_module`]).
pub const REL_CONTAINS: &str = "CONTAINS";
/// A file REFERENCES a code symbol (spec 29a): the structural edge folded from a call reference's
/// `EdgeInferred` event (one with no `ref_kind`; a tagged one folds none, spec 117), from the
/// referencing `file` node to the referenced symbol's file-scoped `code-entity` id. A confidence
/// tier is layered onto this edge by a later criterion; this criterion only makes the structural
/// edge exist.
pub const REL_REFERENCES: &str = "REFERENCES";
/// A caller-attributed call edge (spec 37): `<file>::<caller> --CALLS--> <callee>` from the
/// definition enclosing the call, or `<file> --CALLS--> <callee>` from the file when the call sits
/// outside every definition (a module-level call), so every call has a caller. A tagged reference
/// (a top-level `use`/import) folds no CALLS edge (spec 117).
/// It is added ALONGSIDE the file-level [`REL_REFERENCES`] edge (purely additive; the same callee
/// resolution the REFERENCES edge uses), so one `subgraph` around a symbol answers "who calls it" by
/// function or module, not merely "referenced from which file". Re-extraction supersedes a file's
/// CALLS edges under the same `fresh` batch boundary as its other structural edges (spec 29a).
pub const REL_CALLS: &str = "CALLS";
/// A `design-doc` SPECIFIES (designs) a code node (spec 29b): the design-intent edge from a
/// reference-architecture / `architecture.md` / addendum node to the subsystem it designs, so a
/// `subgraph` traversal from a touched file reaches the RA section that designed it. Folded from a
/// `DocLinkExtracted` event at [`TIER_EXTRACTED`] (an explicit design fact recorded on the log).
pub const REL_SPECIFIES: &str = "SPECIFIES";
/// An `arch-decision` CONSTRAINS a code node (spec 29b): the design-intent edge from a
/// load-bearing decision / ADR / `design-intent-gaps` entry to the code it binds, so an agent
/// editing a subsystem reaches the decision that constrains it. Folded from a `DocLinkExtracted`
/// event at [`TIER_EXTRACTED`]. A `handbook-rule` reuses [`REL_GOVERNS`] for its rule-governs-code
/// edge (no second governs relation is minted).
pub const REL_CONSTRAINS: &str = "CONSTRAINS";
/// A `rationale` EXPLAINS a code node (spec 29b): the design-intent edge from a `# WHY:` / `# NOTE:`
/// comment site to the code it explains (its file), so a traversal reaches the local intent behind
/// an entity. Folded from a `DocLinkExtracted` event at [`TIER_EXTRACTED`]. Lower-case by spec, to
/// read as a design-intent relation distinct from the upper-case dev-loop / code rels.
pub const REL_EXPLAINS: &str = "explains";
/// A `design-doc` REFERENCES another doc / code node (spec 29b): the design-intent edge folded from
/// a markdown link / ADR citation (doc->doc or doc->code), so a cited addendum or subsystem is
/// reachable from the doc that cites it. Folded from a `DocLinkExtracted` event at
/// [`TIER_EXTRACTED`]. Lower-case `references` (a doc citation) is deliberately distinct from the
/// upper-case [`REL_REFERENCES`] code-symbol structural edge (spec 29a) - two relations, two id
/// spaces, never conflated.
pub const REL_DOC_REFERENCES: &str = "references";
/// A code node is `IN_COMMUNITY` a derived coupling community (spec 53): the membership edge from a
/// code entity / file node to its [`KIND_COMMUNITY`] super-node, folded from a `CommunityAssigned`
/// event. Every node carries at most ONE live membership per resolution grain (a re-run at a
/// resolution supersedes that grain's prior memberships; other grains stay live), so the
/// `lens=code` view buckets each member by its one live community. Folded at [`TIER_INFERRED`] - a
/// derived grouping, one confidence step below the explicit structural edges it is detected over.
pub const REL_IN_COMMUNITY: &str = "IN_COMMUNITY";
/// A test entity TESTS the community or concept whose product it proves (the code store's test
/// views): the edge from the test entity to the cluster holding the plurality of the product
/// definitions it proves, drawn as that cluster's "tests" group. It is never membership: a
/// cluster's members stay product code under every filter. Present only when tests are shown.
pub const REL_TESTS: &str = "TESTS";
/// A node REALIZES a derived concept (spec 54): the membership edge from a member node (a design-doc,
/// handbook-rule, spec, rationale, or the code entity / file the intent layer attaches to) to its
/// [`KIND_CONCEPT`] super-node, folded from a `ConceptRealized` event. Direction: the concept is
/// realized BY its members (`<member> --REALIZES--> <concept>`), recorded in ONE direction
/// consistently so the projection queries it uniformly. Every node carries at most ONE live
/// membership per resolution grain (a re-run at a resolution supersedes that grain's prior
/// memberships; other grains stay live), so the `lens=concepts` view buckets each member by its one
/// live concept. Folded at [`TIER_INFERRED`] - a derived grouping, one confidence step below the
/// explicit intent edges it is detected over, mirroring the 53 `IN_COMMUNITY` split.
pub const REL_REALIZES: &str = "REALIZES";
/// A workflow `stage` NEEDS another stage (spec 92 criterion 2): the dependency edge folded from a
/// stage's `needs:` list in `.rigger/workflow.yml` (`stage:implement --NEEDS--> stage:plan-critique`),
/// so "how is a stage's needs satisfied" has both this definition edge and the conductor's
/// `need_satisfied` function on one page. Folded from a `DocLinkExtracted` event at
/// [`TIER_EXTRACTED`], mirroring the design-intent relations - a definitional fact, not a derived
/// grouping.
pub const REL_NEEDS: &str = "NEEDS";
/// A workflow `stage` RUNS a gate or its assigned agent (spec 92 criterion 2): the edge folded from
/// a stage's `gates:` list (`stage:checkin --RUNS--> gate:<name>`) and from its `agent:` /
/// `agents:` field (`stage:implement --RUNS--> agent:rust-engineer`) - both read as "this stage's
/// execution runs X". Folded from a `DocLinkExtracted` event at [`TIER_EXTRACTED`].
pub const REL_RUNS: &str = "RUNS";
/// An `agent` REVIEWS a workflow stage (spec 92 criterion 2): the edge from a reviewer role to the
/// stage its verdict gates - a standalone stage's own `adversary:` / `adjudicator:` fields (e.g.
/// `plan-critique`), or a per-unit stage's effective review panel's OWN top-level roster
/// (`defaults.review`, or its own `review:` override) - lenses, adversary, and adjudicator alike.
/// Deliberately EXCLUDES a panel's opt-in `tiers.light` reduced roster (see
/// [`REL_REVIEWS_LIGHT`]): a real run routes each unit to the light OR the full panel exclusively
/// by observable risk (`config::Workflow::tiers` doc), never both, so this edge must name only the
/// roster a unit at this edge's stage actually gets when it is NOT routed light. Folded from a
/// `DocLinkExtracted` event at [`TIER_EXTRACTED`].
pub const REL_REVIEWS: &str = "REVIEWS";
/// An `agent` REVIEWS a workflow stage under its `tiers.light` REDUCED roster only (spec 92
/// criterion 2, spec 03 "adaptive review depth"): the edge from a light-tier-only reviewer role to
/// the stage a LOW-risk unit routes it to. Kept as a DISTINCT relation from [`REL_REVIEWS`] on
/// purpose - `config::ReviewPanel::agent_ids()` unions this roster with the full panel's for
/// REFERENTIAL VALIDATION (a different question: "does this id resolve to a real agent"), but
/// folding both into one undistinguished edge would assert that a light-only agent reviews a
/// HIGH-risk unit at that stage (and the reverse for a full-panel-only agent under a LOW-risk
/// routing) - a real accuracy defect this relation exists to avoid. Folded from a
/// `DocLinkExtracted` event at [`TIER_EXTRACTED`].
pub const REL_REVIEWS_LIGHT: &str = "REVIEWS_LIGHT";

// Edge confidence tiers (spec 29a, addendum 6.2). Every folded edge carries one, the
// `precise`/`safe` split of the two-view blast radius made a first-class edge attribute. The
// three tiers partition the call-reference set, so the graph keeps EVERY call reference but one
// a path qualifier naming no product type or trait gives no link (spec 117, RESOLVER AT READ; a
// tagged reference, one carrying a `ref_kind`, folds no edge - spec 117): a later traversal
// reads the EXTRACTED sub-graph as the precise prompt seed and the structural reach
// EXTRACTED u INFERRED as the blast radius's safe view (addendum 2.4).
/// An explicit-in-source structural fact: a definition's containment, a reference resolved to
/// its ONE same-file call-target candidate ([`is_call_target`]) (a call / import / inherit of a
/// known local symbol; a data member or a declaration of the name is no candidate), or a
/// qualified reference resolved to the ONE candidate its qualifier narrows to, in any file. The
/// highest confidence tier - the precise seed. Every non-code dev-loop edge (DECIDED / GOVERNS /
/// ABOUT / SUPERSEDES / ...) also folds EXTRACTED: they are explicit facts recorded on the log.
pub const TIER_EXTRACTED: &str = "extracted";
/// A derived / transitive link: a reference landed on its file's placeholder `<file>::%<name>` -
/// its file holding no ONE call-target candidate ([`is_call_target`]) of the name when it folded,
/// or its qualifier narrowing it to several - whose name some call target the graph knows DOES
/// define: in another file, more than once in its own, or once in its own when that definition
/// folded after the reference (the definition arm's upgrade promotes it). The reference is
/// inferred to reach a definition - real, but one confidence step below an EXTRACTED reference.
/// A tagged reference lands on the definition itself (spec 117, RESOLVER AT READ): the one
/// candidate of its tag's kinds in the view, which lies in another file, or, for a `field`
/// reference, the one field or property in the view, its own file included.
pub const TIER_INFERRED: &str = "inferred";
/// A text-only occurrence: a reference whose name no call target ([`is_call_target`]) defines
/// ANYWHERE the graph knows - a macro body, a reflection string, a dynamic name, an external
/// symbol, or a name only a data member or a declaration carries. It is kept on the graph,
/// dropped only when a path qualifier naming no product type or trait gives it no link (spec 117,
/// RESOLVER AT READ), but tiered lowest: the structural pass cannot confirm it resolves to any
/// definition, so the blast radius never crosses it (addendum 2.4).
pub const TIER_AMBIGUOUS: &str = "ambiguous";

/// The metadata key carrying the acting agent on an event (the DECIDED source).
pub const META_ACTOR: &str = "actor";

/// A node in the graph: a decision, artifact, agent, gate, unit, or lesson.
///
/// `Serialize`/`Deserialize` (spec 93 criterion 5): the wire form [`query::graph_load`] parses a
/// [`Graph`] payload from and the future console page would send - additive, since nothing
/// previously depended on these types NOT round-tripping through JSON.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub kind: String,
    pub attrs: BTreeMap<String, String>,
}

/// A typed, bi-temporal edge. `valid_to == None` means it currently holds; a set
/// value means it was invalidated (superseded) and is never deleted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub rel: EdgeTerm,
    pub valid_from: i64,
    pub valid_to: Option<i64>,
    pub source: Position,
    /// The confidence tier this edge was folded at: one of [`TIER_EXTRACTED`], [`TIER_INFERRED`],
    /// [`TIER_AMBIGUOUS`] (spec 29a, addendum 6.2). The `precise`/`safe` blast-radius split made a
    /// first-class edge attribute; a later traversal filters on it.
    pub tier: EdgeTerm,
}

/// An edge's relation or tier: a constant every edge naming it shares, or the string a record
/// edge was read with. It reads, compares, prints and serializes as its text.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EdgeTerm(std::borrow::Cow<'static, str>);

impl EdgeTerm {
    /// The term's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::ops::Deref for EdgeTerm {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for EdgeTerm {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for EdgeTerm {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for EdgeTerm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&'static str> for EdgeTerm {
    fn from(term: &'static str) -> Self {
        Self(std::borrow::Cow::Borrowed(term))
    }
}

impl From<String> for EdgeTerm {
    fn from(term: String) -> Self {
        Self(std::borrow::Cow::Owned(term))
    }
}

impl From<EdgeTerm> for String {
    fn from(term: EdgeTerm) -> Self {
        term.0.into_owned()
    }
}

impl PartialEq<str> for EdgeTerm {
    fn eq(&self, other: &str) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&str> for EdgeTerm {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<String> for EdgeTerm {
    fn eq(&self, other: &String) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<EdgeTerm> for &str {
    fn eq(&self, other: &EdgeTerm) -> bool {
        **self == *other.0
    }
}

impl PartialEq<EdgeTerm> for str {
    fn eq(&self, other: &EdgeTerm) -> bool {
        *self == *other.0
    }
}

impl PartialEq<EdgeTerm> for String {
    fn eq(&self, other: &EdgeTerm) -> bool {
        **self == *other.0
    }
}

/// A set of nodes and the edges among them (e.g. a Subgraph result).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Graph {
    /// Each node's kind by its id.
    pub fn kinds(&self) -> BTreeMap<&str, &str> {
        self.nodes
            .iter()
            .map(|n| (n.id.as_str(), n.kind.as_str()))
            .collect()
    }
}

/// The direction of a directed `CALLS` traversal (spec 52). `Down` follows CALLEES - the
/// EXECUTION PATH, "what does this call, transitively"; `Up` follows CALLERS - the CALL SITES,
/// "who calls this". A [`ContextGraph::calls`] walk is depth-bounded and layered in exactly one
/// direction, over the caller-attributed `CALLS` edges (spec 37) the undirected
/// [`subgraph`](ContextGraph::subgraph) can only reach neighbor-wise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Callees: the transitive execution path out of the seed.
    Down,
    /// Callers: the transitive call sites into the seed.
    Up,
}

/// One node in a [`CallGraph`] (spec 52): the underlying graph [`Node`] plus its traversal
/// metadata. `layer` is the node's hop distance from the seed (the seed is layer 0), which the
/// left-to-right renderer maps to an x position. `frontier`, when `Some`, marks a multi-candidate
/// cross-file hop the walk did NOT descend, carrying its SORTED candidate definition ids - the
/// human re-seeds on one to continue, so the view stays honest (it may be INCOMPLETE but is never
/// confidently wrong). `None` is a fully-resolved node the walk reached normally.
#[derive(Clone, Debug)]
pub struct CallNode {
    pub node: Node,
    pub layer: i64,
    pub frontier: Option<Vec<String>>,
}

/// One edge in a [`CallGraph`] (spec 52): the underlying graph [`Edge`] plus `back`, set when the
/// edge points at a node whose layer is NOT deeper than the edge's source - a recursion / mutual
/// call the walk marks rather than following a second time (reached nodes dedup into a DAG, so a
/// cycle terminates instead of duplicating).
#[derive(Clone, Debug)]
pub struct CallEdge {
    pub edge: Edge,
    pub back: bool,
}

/// The result of a directed `CALLS` traversal (spec 52): a layered DAG of code entities reachable
/// from the seed by following `CALLS` edges in one [`Direction`], deduped under cycles. A `Down`
/// walk is the execution path; an `Up` walk is the call sites. Shaped like a [`Graph`] but with
/// per-node `layer`/`frontier` and per-edge `back` metadata the neighborhood view does not carry.
///
/// `referenced_not_called` is the UP direction's flat, NON-traversed sidecar (empty for `Down`): the
/// FILE nodes that reference the seed's leaf at file level or from a definition within them (a
/// `REFERENCES` edge whose target binds the leaf, [`query::node_leaf`], a staged reference's from
/// the fn that reads it, spec 117) but carry NO caller-attributed `CALLS` edge to it from within
/// the file - the imports / uses and definitions' references a "who-uses-this" reader cares about,
/// which the layered caller DAG (functions that CALL the seed) deliberately does not include.
/// Sorted by id, deterministic across polls.
#[derive(Clone, Debug, Default)]
pub struct CallGraph {
    pub nodes: Vec<CallNode>,
    pub edges: Vec<CallEdge>,
    pub referenced_not_called: Vec<Node>,
}

/// The resolution of a `rigger graph --show <entity>` query (spec 58, the TEXT half of lookup). A
/// domain-owned type, so [`ContextGraph::locate`] returns the same kind of type every sibling
/// `ContextGraph` method does, never a concrete adapter's own type:
/// [`crate::composed::locate`] resolves the query for the show surfaces (`rigger graph --show` and
/// `rigger_graph`'s `show`) and the around surfaces' seed - a full `<file>::<path>` node id,
/// a bare name matched as a definition's leaf, a path by its id suffix or a flat `<file>::<name>`
/// as a leaf in that file (spec 119, A BARE SHOW FINDS A LEAF OR PATH), else a path-qualified term
/// as the definitions of its leaf its qualifier keeps ([`ContextGraph::qualified_ids`], spec 161),
/// where an `--around` term is first resolved from an alias to its canonical id (spec 117) and
/// then located the same way ([`locate_seed`]) - and returns one of three honest outcomes, never a guess among candidates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Located {
    /// Exactly one entity resolved: its definition site and graph facts, from which the CLI reads
    /// the line-numbered body out of the working tree.
    One(EntitySite),
    /// An ambiguous query (several definitions answer one bare name, path, flat
    /// `<file>::<name>` or qualified term): the SORTED candidate sites the caller picks from. The show surfaces
    /// print these and NO body, and the around surfaces these and NO walk ([`around_answer`])
    /// (the call-views honesty rule).
    Many(Vec<Candidate>),
    /// Nothing in the graph matched the query.
    None,
}

/// A single located node (spec 58; spec 119, SHOW IS ONE RENDERER): where it lives, how it sits in
/// the graph and the attrs it carries, which [`entity_site`] alone reads off a node, so every show surface
/// prints the entries [`site_fields`] gives, the MCP `around` less its `summary`, and the CLI
/// bounds the body it reads from the working tree. Only the adapter's site read fills its
/// [`unresolved`](EntitySite::unresolved) leaves, and only the composed graph's
/// [`ContextGraph::locate`] its [`doc_comment`](EntitySite::doc_comment) and
/// [`referrers`](EntitySite::referrers) (spec 117, READERS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntitySite {
    /// The node id (`<file>::<path>` for a definition).
    pub id: String,
    /// The definition kind (`function`, `type`, ...), from the node's `kind` attr; falls back to
    /// the node's graph kind when the attr is absent or empty, so it is always given.
    pub kind: String,
    /// The file the node names ([`query::node_file`]), the working-tree path the body reads; `None`
    /// for a node naming no file (a finding, a decision), which has no `line` either.
    pub file: Option<String>,
    /// The 1-based line of the definition site, from the node's `line` attr (`0` when absent or
    /// unparseable, meaning unknown).
    pub line: u32,
    /// The node's degree: the count of live edges incident to it in the graph it was read from,
    /// so the reader knows how connected it is.
    pub degree: usize,
    /// The node's attrs, whole, and for a question, an answer to one or a claim on one
    /// [`ATTR_QUESTION`], which no node holds and its by-id show adds; [`site_fields`] gives the
    /// closed list of them a surface prints.
    pub attrs: BTreeMap<String, String>,
    /// A `file` node's unresolved reference leaves (spec 117, READERS), as
    /// [`Neighbors::unresolved`] answers them at its site read; empty for any other node and for a
    /// site [`entity_site`] builds. No half records reference rows, so every half answers none.
    pub unresolved: Vec<String>,
    /// The node's doc (spec 117, READERS), as [`ContextGraph::doc`] reads it at the composed
    /// graph's [`ContextGraph::locate`]: a definition's doc comment or a file's leading doc,
    /// stripped of its markers. `None` for a node with none and for a site [`entity_site`] builds.
    pub doc_comment: Option<String>,
    /// The node's referrers (spec 117, READERS), as [`ContextGraph::referrers`] reads them at the
    /// composed graph's [`ContextGraph::locate`] under the tests mode the graph was opened under;
    /// empty for a site [`entity_site`] builds.
    pub referrers: Vec<Referrer>,
}

/// The one separator a list-valued [`site_fields`] entry joins its items by (spec 117), so a
/// surface prints a list one way.
pub const LIST_SEP: &str = ", ";

/// The first `cap` of `items`, each as `text` writes it, joined by `sep`, then ` (+N more)` for
/// the `N` left out: the one spelling of a capped list a surface prints.
pub fn capped<T>(items: &[T], cap: usize, sep: &str, text: impl Fn(&T) -> String) -> String {
    let shown = items.len().min(cap);
    let mut listed = items[..shown]
        .iter()
        .map(text)
        .collect::<Vec<_>>()
        .join(sep);
    if items.len() > shown {
        listed.push_str(&format!(" (+{} more)", items.len() - shown));
    }
    listed
}

/// The attrs [`site_fields`] gives after the site entries, in their order: the closed list a show
/// surface prints (`title` and `doc` a knowledge node's, `by`, `unit` and `summary` a finding's,
/// [`ATTR_QUESTION`] a question's, an answer's or a claim's, `partial` a degraded parse's; the MCP
/// `around` drops `summary`); an attr outside it is never printed.
const SITE_ATTRS: [&str; 9] = [
    "name",
    crate::code_graph::LANG_ATTR,
    "title",
    "doc",
    "by",
    "unit",
    "summary",
    ATTR_QUESTION,
    "partial",
];

/// The attr a show surface puts a question about a spec under, whole with its answers
/// and claims ([`crate::questions::line`]), for the question's id and for an answer's or a claim's:
/// read from the log at the show, since the graph keeps no asker, no answerer, no claimant and no
/// time, so no node holds it.
pub const ATTR_QUESTION: &str = "question";

/// The [`EntitySite`] of `node` at `degree` (spec 119, SHOW IS ONE RENDERER): the ONE rule set
/// every show surface applies to a node - its file by [`query::node_file`], its `line` attr parsed
/// (`0` when absent or unparseable), its `kind` attr when non-empty else its graph kind, and its
/// attrs whole. The adapter's `site_of` calls it over the row it read with that row's one-hop
/// degree, and the MCP `around` over each node of the `Graph` it loaded with the node's edge count
/// there, so neither reads a node twice. It lists no unresolved leaf, which the adapter's site read
/// alone adds, and no doc and no referrer, which the composed graph's [`ContextGraph::locate`]
/// alone adds (spec 117).
pub fn entity_site(node: &Node, degree: usize) -> EntitySite {
    let attr = |key: &str| node.attrs.get(key).map(String::as_str);
    EntitySite {
        id: node.id.clone(),
        kind: attr("kind")
            .filter(|kind| !kind.is_empty())
            .unwrap_or(&node.kind)
            .to_string(),
        file: query::node_file(&node.kind, &node.id).map(str::to_string),
        line: attr("line").and_then(|line| line.parse().ok()).unwrap_or(0),
        degree,
        attrs: node.attrs.clone(),
        unresolved: Vec::new(),
        doc_comment: None,
        referrers: Vec::new(),
    }
}

/// The ordered closed list of entries a show surface prints for `site` (spec 119, SHOW IS ONE
/// RENDERER): `file`, `line`, `kind`, `degree`, then [`SITE_ATTRS`]' order, then `doc_comment`,
/// `unresolved` and one `referenced by <label>` entry per [`REFERRER_LABELS`] label in its order
/// (spec 117) - `line` and `degree` JSON numbers, `unresolved` the site's unresolved leaves joined
/// by [`LIST_SEP`], a `referenced by` entry the label's first [`REFERRERS_SHOWN`] referrers as the
/// lookup lists them, joined by [`LIST_SEP`], then `(+N more)` for the rest ([`capped`]), and
/// every other entry its recorded value verbatim. A node with no `file` has no `line` entry
/// either; `kind` and `degree` are always given; an attr whose value is empty, an absent or empty
/// doc, an empty unresolved list and a label no referrer is under give no entry. The CLI prints it
/// (its live healed line and a value's newlines collapsed at print only), the MCP `show` carries
/// it as keys beside the node's `id`, and the MCP `around` the same less its `summary` entry.
pub fn site_fields(site: &EntitySite) -> Vec<(&'static str, serde_json::Value)> {
    let located = site.file.iter().flat_map(|file| {
        [
            ("file", serde_json::Value::from(file.as_str())),
            ("line", serde_json::Value::from(site.line)),
        ]
    });
    let graph = [
        ("kind", serde_json::Value::from(site.kind.as_str())),
        ("degree", serde_json::Value::from(site.degree)),
    ];
    let attrs = SITE_ATTRS.into_iter().filter_map(|key| {
        site.attrs
            .get(key)
            .filter(|value| !value.is_empty())
            .map(|value| (key, serde_json::Value::from(value.as_str())))
    });
    let doc = (site.doc_comment.as_deref())
        .filter(|doc| !doc.is_empty())
        .map(|doc| ("doc_comment", doc.into()));
    let unresolved = (!site.unresolved.is_empty())
        .then(|| ("unresolved", site.unresolved.join(LIST_SEP).into()));
    let referred = REFERRER_LABELS
        .iter()
        .zip(REFERRED_BY)
        .filter_map(|((_, label), key)| {
            let listed: Vec<&Referrer> = (site.referrers.iter())
                .filter(|r| r.label == *label)
                .collect();
            if listed.is_empty() {
                return None;
            }
            let text = capped(&listed, REFERRERS_SHOWN, LIST_SEP, |r| referrer_text(r));
            Some((key, text.into()))
        });
    located
        .chain(graph)
        .chain(attrs)
        .chain(doc)
        .chain(unresolved)
        .chain(referred)
        .collect()
}

/// The most referrers a `referenced by` entry of [`site_fields`] lists (spec 117, READERS).
const REFERRERS_SHOWN: usize = 50;

/// One disambiguation candidate for an ambiguous query (spec 58): the full node id and its file.
/// [`crate::composed::locate`] returns these SORTED by id, so the listing is deterministic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The candidate's full `<file>::<path>` node id.
    pub id: String,
    /// The candidate's file: the file a code-entity id names ([`query::node_file`]).
    pub file: String,
}

/// The decision a `DecisionMade`'s `supersedes` names: `None` for an empty one, as an absent
/// `supersedes` reads, so it never names a decision whose id is empty. The one rule both folds of
/// the record read: the graph's `SUPERSEDES` edge and the fold of what is owed
/// ([`crate::obligations::Ledger`]).
pub fn superseded(supersedes: &str) -> Option<&str> {
    (!supersedes.is_empty()).then_some(supersedes)
}

/// The id the decision `event` of the id `id` supersedes: the one its `supersedes` names where that is a
/// string [`superseded`] admits. An empty `id` supersedes nothing.
pub fn supersedes(id: &str, event: &Event) -> Option<String> {
    let payload: serde_json::Value = event.decode().filter(|_| !id.is_empty())?;
    superseded(payload["supersedes"].as_str()?).map(str::to_string)
}

/// WHICH DECISIONS REPLACED WHICH, the one rule of it: for each id, the decisions gathered whose
/// `supersedes` names it, each by its position and its own id, in the order they were gathered.
#[derive(Clone, Debug, Default)]
pub struct Superseders(BTreeMap<String, Vec<(Position, String)>>);

impl Superseders {
    /// Gather the decision `event` of the id `id`, the next of the log.
    pub fn gather(&mut self, id: &str, event: &Event) {
        if let Some(named) = supersedes(id, event) {
            let by = (event.position, id.to_string());
            self.0.entry(named).or_default().push(by);
        }
    }

    /// Every decision gathered that was recorded after `at` and supersedes `id`, the earliest first: the
    /// first of them is what replaced a record of that id made at `at`, so a decision naming its own id
    /// replaces only its earlier records.
    pub fn after(&self, id: &str, at: Position) -> impl Iterator<Item = (Position, &str)> {
        let named = self.0.get(id).into_iter().flatten();
        let gathered = named.map(|(position, by)| (*position, by.as_str()));
        gathered.filter(move |(position, _)| *position > at)
    }
}

/// The field a payload parse error's `path` names: `None` at the payload's root, which
/// `serde_path_to_error` prints as `.`. The one reading the fold's shape judge
/// (`check_fold_payload`) and [`object_of`] each word their refusal around.
pub fn path_field(path: &serde_path_to_error::Path) -> Option<String> {
    let field = path.to_string();
    (field != ".").then_some(field)
}

/// `value`, what a record carries under a key of its own, as a `T`: the one shape check the emit
/// guard's steps for an obligation, an account, an account's answer about a file and a landing share,
/// its error naming the field it met when it met one. It holds `value` to a JSON object before it builds `T`, whose derived parse would also
/// read an array by position.
pub(crate) fn object_of<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
) -> Result<T, String> {
    let object: serde_json::Map<String, serde_json::Value> =
        serde_json::from_value(value).map_err(|e| e.to_string())?;
    serde_path_to_error::deserialize(serde_json::Value::Object(object)).map_err(
        |e| match path_field(e.path()) {
            None => e.inner().to_string(),
            Some(field) => format!("`{field}`: {}", e.inner()),
        },
    )
}

// Event type discriminators carried in Event.type_.
pub const TYPE_DECISION_MADE: &str = "DecisionMade";
pub const TYPE_FILE_TOUCHED: &str = "FileTouched";
pub const TYPE_GATE_VERDICT: &str = "GateVerdict";
pub const TYPE_UNIT_STARTED: &str = "UnitStarted";
pub const TYPE_UNIT_INTEGRATED: &str = "UnitIntegrated";
pub const TYPE_LESSON_LEARNED: &str = "LessonLearned";
pub const TYPE_ALIAS_DEFINED: &str = "AliasDefined";
pub const TYPE_ALIAS_UNRESOLVED: &str = "AliasUnresolved";
/// A review finding a lens / adversary raised about a unit's files. Folded into a
/// KIND_FINDING node ABOUT each file it cites (a `path:line` citation names its file), the
/// acting reviewer kept as the node's `by` attribute, never a RAISED edge (spec 43).
pub const TYPE_REVIEW_FINDING: &str = "ReviewFinding";
/// One definition extracted from a source file (spec 29a): the extraction pass emits one per
/// path (spec 119, ONE PATH, ONE EVENT), and the fold turns it into a
/// `code-entity` node plus a `CONTAINS` edge from its parent, the file container node when it has
/// none (spec 119).
pub const TYPE_CODE_ENTITY_EXTRACTED: &str = "CodeEntityExtracted";
/// One reference extracted from a source file (spec 29a): the extraction pass emits one per
/// reference, and the fold turns a call reference into a `REFERENCES` structural
/// edge from the file container node to the referenced symbol's code-entity id; a tagged one
/// (`ref_kind`, spec 117) folds its file container node alone.
pub const TYPE_EDGE_INFERRED: &str = "EdgeInferred";
/// One design-intent concept extracted from a doc (spec 29b): the design-intent extraction pass
/// emits one per concept, and the fold turns it into a `design-doc` /
/// `arch-decision` / `handbook-rule` / `rationale` node.
pub const TYPE_DOC_CONCEPT_EXTRACTED: &str = "DocConceptExtracted";
/// One design-intent link extracted from a doc (spec 29b): the design-intent extraction pass emits
/// one per link, and the fold turns it into a typed design-intent edge -
/// `design-doc --SPECIFIES--> code`, `arch-decision --CONSTRAINS--> code`,
/// `handbook-rule --GOVERNS--> code` (reusing `REL_GOVERNS`), `rationale --explains--> code`, and
/// `design-doc --references--> doc`.
pub const TYPE_DOC_LINK_EXTRACTED: &str = "DocLinkExtracted";

/// Whether folding a batch of `type_` SUPERSEDES the subject's prior assertions (retiring them and
/// re-asserting at the new batch's valid-time) rather than RE-ASSERTING them in place.
///
/// The two halves of the derived index fold differently, and this is the ONE statement of which is
/// which. The CODE half (`CodeEntityExtracted` / `EdgeInferred`) carries a `fresh` batch head that
/// retires the file's prior structural edges before the batch folds its own (spec 29a criterion
/// 3), so a re-extraction REPLACES: the live edge's valid-time is the LATEST batch's. The DESIGN
/// half (`DocLinkExtracted` / `DocConceptExtracted`) RE-ASSERTS: a newer generation of the file
/// (see `ingest::derived_generation`) retires the links the prior generation asserted, and each link
/// the newer generation asserts again is revived in place, keeping the EARLIEST valid-time (spec
/// 40: the fact has held since it first became true). A link a generation DROPPED and a later one
/// asserts again is a new fact from its return: only an unbroken run of generations carries a
/// date.
///
/// It lives HERE, beside the type constants and the fold that implements it, because it is a FACT
/// ABOUT THE FOLD. It is published because log MAINTENANCE has to respect it: a compaction that
/// deletes a key's earlier recordings must carry the earliest valid-time onto the survivor for the
/// re-asserting half (or silently re-date the fact) and must NOT for the superseding half (whose
/// live valid-time is the surviving recording's own). One predicate, so the fold and the
/// maintenance can never come to disagree about which half a type is in.
pub fn refold_supersedes_prior_edges(type_: &str) -> bool {
    matches!(type_, TYPE_CODE_ENTITY_EXTRACTED | TYPE_EDGE_INFERRED)
}
/// One community membership the offline detection pass emits (spec 53): the pass records one
/// `CommunityAssigned` per member node, and the fold turns it into a `KIND_COMMUNITY`
/// super-node plus a live `IN_COMMUNITY` membership edge.
pub const TYPE_COMMUNITY_ASSIGNED: &str = "CommunityAssigned";
/// One concept the offline intent-derivation pass emits (spec 54): the pass records one
/// `ConceptDerived` per derived concept, and the fold turns it into a
/// [`KIND_CONCEPT`] super-node carrying the pass-computed `label`. The FIRST event of a
/// pass carries `fresh`, the supersession boundary the fold retires the grain's prior membership on.
pub const TYPE_CONCEPT_DERIVED: &str = "ConceptDerived";
/// One concept membership the offline intent-derivation pass emits (spec 54): the pass records one
/// `ConceptRealized` per member, and the fold turns it into a live
/// `<member> --REALIZES--> <concept>` edge.
pub const TYPE_CONCEPT_REALIZED: &str = "ConceptRealized";

/// The `CommunityAssigned` payload (spec 53): one membership the offline community-detection pass
/// emits. Like the 29a/29b payloads it is the ONE serialization contract shared by both sides of the
/// log - the detection pass (a later unit) constructs and serializes it, and this
/// fold deserializes it - so the field names can never drift between emitter and
/// folder. The fold projects it into a [`KIND_COMMUNITY`] node plus a live
/// `<node> --IN_COMMUNITY--> <community>` edge; the community node's deterministic `label` is
/// computed BY the fold (the highest-degree live member), so nothing waits on a model and a rebuild
/// re-derives it byte-identically.
#[derive(Serialize, Deserialize)]
pub struct CommunityAssigned {
    /// The member node id being assigned: an existing code-entity (`<file>::<path>`) or file node.
    pub node: String,
    /// The community id this member joins: `community/<resolution>/<n>`. Encodes the resolution
    /// grain, so distinct grains coexist as distinct communities and the `fresh` reset can scope
    /// itself to one grain by the `community/<resolution>/` prefix.
    pub community: String,
    /// The resolution grain this pass ran at (default 1.0). Folded onto the community node's
    /// `resolution` attr so the `lens=code` view can select a grain.
    #[serde(default)]
    pub resolution: f64,
    /// The pass's content hash (a deterministic digest of the input coupling graph + resolution).
    /// Folded onto the community node's `hash` attr, so a consumer can tell which pass produced a
    /// grouping without re-running detection.
    #[serde(default)]
    pub hash: String,
    /// Set `true` on the FIRST event of a pass (mirrors [`CodeEntityExtracted::fresh`]). It marks
    /// the pass boundary: the fold SUPERSEDES (sets `valid_to` on, never deletes) every live
    /// `IN_COMMUNITY` edge of THIS resolution grain before folding this pass's memberships, so a
    /// re-run at a resolution REPLACES that grain's assignment set rather than accreting - and
    /// leaves every OTHER resolution grain's memberships live. On the first-ever pass it supersedes
    /// nothing. Rides the existing event and defaults `false`, so a pre-field log folds as
    /// non-boundary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
}

/// The `ConceptDerived` payload (spec 54): one concept the offline intent-derivation pass emits. Like
/// the 53 `CommunityAssigned` payload it is the ONE serialization contract shared by both sides of
/// the log - the derivation pass (`concepts`) constructs and serializes it, and this
/// fold deserializes it - so the field names can never drift between emitter and
/// folder. The fold projects it into a [`KIND_CONCEPT`] super-node carrying the pass-computed
/// `label`. Unlike the community fold (which computes a label from the folded members), a concept's
/// label rides on the event because it comes from the INTENT layer (a document title), which the pass
/// reads once and pins here - so nothing waits on a model and a rebuild re-derives it byte-identically
/// from the recorded events.
#[derive(Serialize, Deserialize)]
pub struct ConceptDerived {
    /// The concept id: `concept/<resolution>/<n>`. Encodes the resolution grain, so distinct grains
    /// coexist as distinct concepts and the `fresh` reset scopes itself to one grain by the
    /// `concept/<resolution>/` prefix.
    pub concept: String,
    /// The concept's deterministic label: the title of its most-central document member (highest
    /// intent-degree, ties lexicographic), or its most-central member's label if it has no document
    /// member. Folded onto the concept node's `label` attr.
    #[serde(default)]
    pub label: String,
    /// The resolution grain this pass ran at (default 1.0). Folded onto the concept node's
    /// `resolution` attr so the `lens=concepts` view can select a grain.
    #[serde(default)]
    pub resolution: f64,
    /// The pass's content hash (a deterministic digest of the input intent layer + resolution).
    /// Folded onto the concept node's `hash` attr, so a consumer can tell which pass produced a
    /// grouping without re-running the derivation.
    #[serde(default)]
    pub hash: String,
    /// Set `true` on the FIRST event of a pass (mirrors [`CommunityAssigned::fresh`]). It marks the
    /// pass boundary: the fold SUPERSEDES (sets `valid_to` on, never deletes) every live `REALIZES`
    /// edge of THIS resolution grain and drops the grain's now-orphan concept nodes before folding
    /// this pass's concepts, so a re-run at a resolution REPLACES that grain's grouping rather than
    /// accreting - and leaves every OTHER resolution grain's memberships live. On the first-ever pass
    /// it supersedes nothing. Rides the event and defaults `false`, so a pre-field log folds as
    /// non-boundary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
}

/// The `ConceptRealized` payload (spec 54): one concept membership the offline intent-derivation pass
/// emits. The ONE serialization contract shared by both sides of the log - the pass constructs it,
/// this fold deserializes it - so the field names can never drift. The fold projects
/// it into a live `<node> --REALIZES--> <concept>` edge at [`TIER_INFERRED`].
#[derive(Serialize, Deserialize)]
pub struct ConceptRealized {
    /// The member node id joining the concept: a design-doc / handbook-rule / spec / rationale node,
    /// or the code entity (`<file>::<path>`) / file the intent layer attaches to.
    pub node: String,
    /// The concept id this member realizes: `concept/<resolution>/<n>`.
    pub concept: String,
    /// The resolution grain this pass ran at (default 1.0), carried so a consumer reading the event
    /// stream can attribute the membership to its grain without joining to the concept node.
    #[serde(default)]
    pub resolution: f64,
    /// The pass's content hash, carried for provenance symmetry with [`ConceptDerived`].
    #[serde(default)]
    pub hash: String,
}

#[derive(Debug, thiserror::Error)]
#[error("graph: {0}")]
pub struct Error(pub String);

/// What became of folding events already durably on the log into the context graph: the one
/// outcome every append-then-fold surface reports, so none can claim a fold that did not happen.
#[must_use = "a fold that is not reported is a fold that can be silently lost"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fold {
    /// The events are in the graph.
    Folded,
    /// The events are not in the graph, for this reason: the graph could not be had (unopenable,
    /// not wired), owes its rebuild ([`REBUILD_OWED`]), or did not fold them - its fold failed, or
    /// another writer's write lock or its catch-up held them past the appender's ceiling (spec
    /// 124). A projection that records positions it passed over may also answer here an
    /// event of its own recorded passed over, before or by this fold, with that position's cause:
    /// that event is not in the graph, and which of its batch's other events are committed when
    /// it answers is the projection's transaction cadence ([`RecordFold::apply_batch`]).
    NotFolded(String),
}

/// The permission to fold into a [`RecordFold`] through [`RecordFold::apply`] and
/// [`RecordFold::apply_batch`]: its field is private to this module, so only [`Fold::of`] and
/// [`Fold::of_batch`] can hand one over, and every fold through them is therefore one whose
/// outcome is reported.
#[derive(Debug, Clone, Copy)]
pub struct FoldAccess(());

impl Fold {
    /// Fold `event` into `graph`, or say why it was not folded.
    pub fn of<'g, G: std::ops::Deref<Target = dyn RecordFold + 'g>>(
        graph: Result<G, Error>,
        event: &Event,
    ) -> Self {
        Self::settle(graph.and_then(|g| g.apply(event, FoldAccess(()))))
    }

    /// Fold `events` into the graph `graph` yields through [`RecordFold::apply_batch`], or say why
    /// they were not folded - the graph could not be had, or refused them, or one of them is a
    /// position the graph recorded passed over, whose cause is answered: which of the batch's
    /// other events the graph has committed when it answers is its transaction cadence, as
    /// [`RecordFold::apply_batch`] says. No events is nothing to fold, so it is folded without
    /// opening the graph.
    pub fn of_batch<'g, G: std::ops::Deref<Target = dyn RecordFold + 'g>>(
        graph: impl FnOnce() -> Result<G, Error>,
        events: &[Event],
    ) -> Self {
        if events.is_empty() {
            return Fold::Folded;
        }
        Self::settle(graph().and_then(|g| g.apply_batch(events, FoldAccess(()))))
    }

    /// The outcome of a fold that answered `folded`: folded, or not folded for the error's reason.
    pub fn settle(folded: Result<(), Error>) -> Self {
        match folded {
            Ok(()) => Fold::Folded,
            Err(e) => Fold::NotFolded(e.to_string()),
        }
    }
}

/// The graph a surface was wired with, as a fold takes it: a surface wired with none folds
/// nothing and says so.
pub fn wired(graph: Option<&dyn RecordFold>) -> Result<&dyn RecordFold, Error> {
    graph.ok_or_else(|| Error("no context graph is wired".to_string()))
}

/// The one spelling of events on the log that the context graph does not hold, and why.
pub fn not_folded(why: &str) -> String {
    format!("not folded into the context graph: {why}")
}

/// What a command that appended an event adds to its own report line about that event's fold,
/// so no command claims a fold that did not happen or stays silent about one that failed.
pub fn fold_clause(fold: &Fold) -> String {
    match fold {
        Fold::Folded => " and folded it into the context graph".to_string(),
        Fold::NotFolded(_) => fold_loss_clause(fold),
    }
}

/// What a report line that already names the graph it wrote adds about the fold: nothing when it
/// folded, and the fold it could not make, with the reason, when it did not.
pub fn fold_loss_clause(fold: &Fold) -> String {
    match fold {
        Fold::Folded => String::new(),
        Fold::NotFolded(why) => format!("; {}", not_folded(why)),
    }
}

/// The one spelling of [`OWED_OLDER_RULE`], a literal so [`REBUILD_OWED`] is composed from it.
macro_rules! owed_older_rule {
    () => {
        "it was folded under an older fold rule"
    };
}

/// Why a graph owes its rebuild ([`RecordFold::rebuild_owed`]): it records an older fold rule.
pub const OWED_OLDER_RULE: &str = owed_older_rule!();

/// The one spelling of [`OWED_LOST_FOLD`], a literal so [`REBUILD_OWED_FOR_LOST_FOLD`] is composed
/// from it.
macro_rules! owed_lost_fold {
    () => {
        "it misses an event the log holds"
    };
}

/// The one spelling of the refusal of a graph that owes one rebuild for the cause its tokens name,
/// a literal frame each such refusal is composed from ([`REBUILD_OWED`],
/// [`REBUILD_OWED_FOR_LOST_FOLD`]), naming the one command that pays it.
macro_rules! rebuild_owed_for {
    ($($cause:tt)*) => {
        concat!(
            "graph.db owes one rebuild from the event log (",
            $($cause)*,
            ") - run `rigger setup` to rebuild it"
        )
    };
}

/// Why `rigger setup` rebuilds a graph from the log when the seeding of its catch-up cursor finds
/// the prefix it folded violated (spec 124): it misses an event of the log that only a rebuild
/// folds in order, or its record of what it folded runs past the log's end, as when the log is
/// replaced beneath it, or that record is of another log, as when the event store is switched
/// beneath it. Never a cause the graph records: the graph owes no rebuild for it
/// ([`RecordFold::rebuild_owed`]), and the one fold refused for it is one meeting a record of
/// another log ([`REBUILD_OWED_FOR_LOST_FOLD`]).
pub const OWED_LOST_FOLD: &str = owed_lost_fold!();

/// What a projection that owes its rebuild ([`RecordFold::rebuild_owed`]) answers in place of a
/// fold, and what every command that depends on the fold says when it refuses: the one spelling of
/// the refusal, naming the one cause the graph records a rebuild owed for, the older fold rule
/// ([`OWED_OLDER_RULE`]), and the one command that pays it.
pub const REBUILD_OWED: &str = rebuild_owed_for!(owed_older_rule!());

/// What a fold answers in place of folding when the graph's record of what it folded is of
/// another log than the one the fold reads, or of a log it cannot name (spec 124, A LOG SWITCHED
/// UNDER A STANDING GRAPH): the refusal naming the lost fold ([`OWED_LOST_FOLD`]) that the next
/// `rigger setup`'s seeding finds and pays with the rebuild.
pub const REBUILD_OWED_FOR_LOST_FOLD: &str = rebuild_owed_for!(owed_lost_fold!());

/// The refusal `command`, whose answer depends on the fold, gives while the graph owes its
/// rebuild.
pub fn rebuild_owed_refusal(command: &str) -> String {
    format!("{command}: {REBUILD_OWED}")
}

/// The record fold: folds the event log's records into the record graph (graph.db).
pub trait RecordFold: Send + Sync {
    /// Fold a single event into the graph, idempotently per global position. Reached only through
    /// [`Fold::of`], which holds the [`FoldAccess`] it takes.
    fn apply(&self, e: &Event, access: FoldAccess) -> Result<(), Error>;

    /// Fold a whole batch of events into the graph, idempotently per global position - the
    /// batched analogue of [`apply`](RecordFold::apply). The graph it leaves is exactly what
    /// applying each event in order would produce; the only difference is transaction CADENCE,
    /// which the implementation chooses. One exception to the answer: an implementation that
    /// records positions passed over may meet one of the batch's own positions recorded so, and
    /// then answers the first such position's cause where the default loop stops at it; which of
    /// the batch's other events it has committed when it answers is its transaction cadence, which
    /// the sqlite `Projector`'s own `apply_batch` doc states for each of its paths.
    ///
    /// The default folds each event through [`apply`](RecordFold::apply) (one transaction per
    /// event), so an implementation with no cheaper batch path is unaffected and every `apply`
    /// still runs. The sqlite `rigger_graph::contextgraph::sqlite::Projector` OVERRIDES it,
    /// at the transaction cadence its own `apply_batch` doc states: folding many events per commit
    /// rather than one per event is what spec 49 needed, the measured cold-build throughput being
    /// transaction-cadence bound, not parse-bound.
    fn apply_batch(&self, events: &[Event], access: FoldAccess) -> Result<(), Error> {
        for e in events {
            self.apply(e, access)?;
        }
        Ok(())
    }

    /// Whether this projection says, without reading the log, that it owes one rebuild from it
    /// (spec 101) - it was folded under an older fold rule: until `rigger setup` pays it nothing
    /// folds into it, and nothing whose answer depends on the fold may answer from it - it refuses
    /// with [`REBUILD_OWED`]. A fold that fails never makes it owe one (spec 124): an event it
    /// misses is found by `rigger setup`, or by the next fold through a folding store, which read
    /// the projection's record of what it folded against the log.
    fn rebuild_owed(&self) -> Result<bool, Error>;
}

/// The context graph a reader queries: the record graph and the tree's code view read as one
/// ([`crate::composed::Composed`]). Every answer holds only currently valid edges.
pub trait ContextGraph: Send + Sync {
    /// The connected subgraph reachable from any seed within depth hops (the FEED arc / an
    /// agent's blast radius), following only currently valid edges and THE MEMBER RULE's two
    /// hops (spec 119): a reached file reaches its members ([`query::member_file`]) and a reached
    /// member its file, each one hop on.
    fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, Error>;

    /// A directed, depth-bounded traversal over the caller-attributed `CALLS` edges (spec 52),
    /// beside the undirected [`subgraph`](ContextGraph::subgraph). `direction` picks callees
    /// ([`Direction::Down`] - the execution path) or callers ([`Direction::Up`] - the call sites);
    /// `depth` clamps the hop distance; `tier_floor` is the LOWEST edge confidence tier the walk
    /// follows - [`TIER_INFERRED`] (the default the route passes) excludes the unresolved
    /// [`TIER_AMBIGUOUS`] tier, and passing [`TIER_AMBIGUOUS`] opts it in. A hop that lands on a
    /// BARE placeholder node, or on a named field, property or declaration, resolves by the leaf
    /// its id names onto the call-target definition(s) of that leaf alone ([`is_call_target`]), a
    /// placeholder keyed by a qualified name onto those of its leaf the resolver's narrowed
    /// down-hop keeps: a hop with EXACTLY ONE is auto-followed, a hop with more becomes a marked
    /// frontier the walk does NOT descend (honest by construction). Reached nodes dedup into a
    /// layered DAG; a recursion edge is marked ([`CallEdge::back`]) rather than duplicated.
    ///
    /// The default returns an empty [`CallGraph`], so a graph with no directed-walk support (a
    /// test double) degrades to an empty view rather than erroring;
    /// [`Composed`](crate::composed::Composed) overrides it with the real walk
    /// ([`crate::composed::calls`]). Read-only; an empty graph or a seed with no calls yields an
    /// empty [`CallGraph`], never an error.
    fn calls(
        &self,
        _seed: &[String],
        _direction: Direction,
        _depth: i64,
        _tier_floor: &str,
    ) -> Result<CallGraph, Error> {
        Ok(CallGraph::default())
    }

    /// Map a mention to a canonical node id, falling back to a direct id match.
    fn resolve(&self, mention: &str) -> Result<Option<String>, Error>;

    /// Resolve `entity` by name/id in the CURRENT tree (spec 92, criterion 4's fix round): the
    /// `graph --show <entity>` / `rigger_graph`'s `show` selector lookup, and the around surfaces'
    /// seed lookup through [`locate_seed`], put on the trait so a
    /// caller holding only `&dyn ContextGraph` (the MCP server, the CLI) serves it without
    /// reaching for a concrete adapter across the crate boundary. A full `<file>::<path>` id resolves directly (a nameless code entity's or artifact's only once
    /// nothing else does); else a bare name matches as a definition's leaf, a path (`Struct.field`)
    /// by its id suffix and a flat `<file>::<name>` as a leaf in that file (spec 119, A BARE SHOW
    /// FINDS A LEAF OR PATH), and, when none of those names a definition, a path-qualified term
    /// (`T::new`) as the definitions of its leaf [`Self::qualified_ids`] answers (spec 161, A
    /// QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS); and the three outcomes ([`Located`]) are
    /// never a guess among candidates. The default returns `Located::None`, so a graph with no locate support (a test
    /// double) degrades honestly rather than erroring;
    /// [`Composed`](crate::composed::Composed) overrides it ([`crate::composed::locate`]), its one
    /// site carrying the node's doc ([`Self::doc`]) and its referrers ([`Self::referrers`]) under
    /// the tests mode the graph was opened under (spec 117, READERS).
    fn locate(&self, _entity: &str) -> Result<Located, Error> {
        Ok(Located::None)
    }

    /// The last line of the definition `site` locates, as the file facts this graph was read from
    /// bound it ([`crate::code_facts::Recorded::widest_end`], the rule the extractor bounds by),
    /// when those facts describe the caller's tree: what `graph --show` bounds a body by without
    /// parsing the file again. `None` when the graph read no such fact or withholds its code
    /// facts, and for a definition the language marks test-only, of which [`Self::doc`] reads no
    /// comment either; the caller then bounds the body itself. The default answers `None`.
    fn definition_end(&self, _site: &EntitySite) -> Result<Option<u32>, Error> {
        Ok(None)
    }

    /// The code view this graph was read from, when it describes the caller's tree: what a reader of
    /// the groups and the concepts as they are stored reads them off
    /// ([`Parts`](crate::run::part_accounts::parts::Parts)), since the concepts of the graph hold
    /// records besides. The default answers `None`.
    fn code_view(&self) -> Option<&dyn CodeView> {
        None
    }

    /// The doc comment of `node`, a code file or the production definition a code entity records
    /// (one the language marks test-only reads none), when the file facts this graph was read
    /// from hold its doc span and describe the caller's tree: the span's lines read from the
    /// caller's worktree ([`crate::code_view::SourceLines`]) as the extractor the store was opened
    /// with gives their text ([`crate::code_view::Extract::doc_text`]). `None` when the graph
    /// read no such span, withholds its code facts or reads no doc, and when the span reaches past
    /// the file's end or the file cannot be opened. The default answers `None`.
    fn doc(&self, _node: &Node) -> Option<String> {
        None
    }

    /// The referrers of the code entity `id` (spec 117, READERS): one per mention whose own rule
    /// lists it under `id`, in path then mention order (the order a file's extraction lists its
    /// mentions, which need not be line order), a test mention only when `tests` shows tests
    /// (include or only) and a product mention under every setting. None when the graph withholds
    /// its code facts, and by default (a graph that holds no code, a test double).
    fn referrers(&self, _id: &str, _tests: Tests) -> Vec<Referrer> {
        Vec::new()
    }

    /// What the code entity or the file `id` uses (spec 303): one per mention of its own that a
    /// referrer is made of, in mention order, test mentions too, each tied by the rule that lists
    /// it under what it mentions ([`Self::referrers`]). So `a` uses `b` and `b` alone exactly when
    /// `a` is a referrer of `b` that is not ambiguous. None when the graph withholds its code
    /// facts or was resolved whole, which no read asks it of, and by default (a graph that holds no
    /// code, a test double).
    fn uses(&self, _id: &str) -> Vec<Use> {
        Vec::new()
    }

    /// Every node of `kind` this graph holds, ordered by id: the names the combined lookup
    /// resolves a term against (`code-entity`) and the records it ranks as prose (`decision`,
    /// `lesson`, `finding`). A projection that holds no node of `kind` answers an empty set.
    fn nodes_of_kind(&self, kind: &str) -> Result<Vec<Node>, Error>;

    /// Every node and edge of the graph, nodes in id order.
    fn whole(&self) -> Result<Graph, Error>;

    /// The test code entities the graph's `tests` filter hides, ordered by id and less any the
    /// caller's worktree puts in doubt: what a reader counts as test hits it does not show. None
    /// when tests are shown, and by default (a graph that holds no code, a test double).
    fn hidden_tests(&self) -> Result<Vec<Node>, Error> {
        Ok(Vec::new())
    }

    /// Every distinct name a code entity of this graph may carry, shown or hidden, in order: the
    /// names the combined lookup resolves a term against. A name listed may answer no entity
    /// ([`Self::entities_named`] and [`Self::hidden_tests_named`] read which do), so a graph may
    /// list names it would read too dearly to rule out. By default the names of
    /// [`Self::nodes_of_kind`]'s code entities and of [`Self::hidden_tests`].
    fn entity_names(&self) -> Result<Vec<String>, Error> {
        let shown = self.nodes_of_kind(KIND_CODE_ENTITY)?;
        let hidden = self.hidden_tests()?;
        let mut names: Vec<String> = (shown.iter().chain(&hidden))
            .filter_map(query::node_name)
            .map(str::to_string)
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// The distinct test entities the graph's `tests` filter hides that prove a node of `ids`,
    /// in id order, read from the proofs read for those nodes: what an answer showing them says
    /// it leaves out. None when tests are shown, the worktree cannot be compared, or by default
    /// (a graph that holds no code, a test double).
    fn hidden_provers(&self, _ids: &[String]) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }

    /// The distinct test entities the graph's `tests` filter hides whose calls land on a
    /// placeholder bound to the leaf of a definition of `ids`, a placeholder keyed by a qualified
    /// name only when its narrowed down-hop holds that definition, in id order: the hidden tests
    /// a callers walk stepping from those nodes reaches through a placeholder rather than by a
    /// proof. None when tests are shown, the worktree cannot be compared, or by default (a graph
    /// that holds no code, a test double).
    fn hidden_placeholder_callers(&self, _ids: &[String]) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }

    /// The code entities named `name` this graph answers, ordered by id: those of
    /// [`Self::nodes_of_kind`] named `name`, read near the name. A hit it withholds is counted
    /// in its label as every withheld hit is.
    fn entities_named(&self, name: &str) -> Result<Vec<Node>, Error> {
        let mut nodes = self.nodes_of_kind(KIND_CODE_ENTITY)?;
        nodes.retain(|n| query::node_name(n) == Some(name));
        Ok(nodes)
    }

    /// The ids of the definitions, shown and hidden, the path-qualified `term` locates by what its
    /// qualifier keeps ([`crate::resolve::Resolver::qualified_ids`]), when no definition's leaf,
    /// id suffix or file names it among every definition (spec 161, A QUALIFIED TERM LOCATES WHAT
    /// ITS QUALIFIER KEEPS): one decision per term, which [`Self::locate`] and the hidden tests a
    /// show counts ([`show_tests_hidden`]) each read over their own definitions. The default
    /// answers none; [`Composed`](crate::composed::Composed) answers its code half's
    /// ([`crate::composed::CodeHalf::qualified_ids`]).
    fn qualified_ids(&self, _term: &str) -> Vec<String> {
        Vec::new()
    }

    /// The test entities named `name` the graph's `tests` filter hides: those of
    /// [`Self::hidden_tests`] named `name`, read near the name.
    fn hidden_tests_named(&self, name: &str) -> Result<Vec<Node>, Error> {
        let mut nodes = self.hidden_tests()?;
        nodes.retain(|n| query::node_name(n) == Some(name));
        Ok(nodes)
    }

    /// The honesty label (spec 6.1): the tree the answers describe and how the caller's worktree
    /// differs from it, with the count of nodes withheld so far for differing.
    fn stamp_label(&self) -> crate::composed::Label;

    /// [`Self::whole`], the count of [`Self::hidden_tests`] and then [`Self::stamp_label`], read
    /// by consuming the graph so a graph that holds its nodes may move them into the answer rather
    /// than copy them; a graph that withholds nothing has no withheld part.
    fn into_whole(self: Box<Self>) -> Result<crate::composed::WholeRead, Error> {
        Ok(crate::composed::WholeRead {
            graph: self.whole()?,
            withheld: Graph::default(),
            tests_hidden: self.hidden_tests()?.len(),
            label: self.stamp_label(),
        })
    }
}

/// Opens the context graph a reader reads (7.3): the record graph composed with the code view of
/// the head, compared with the reader's worktree. The composition root implements it. A reader that
/// lives across merges opens once per read, so each answer describes the store as it stands then.
pub trait OpenGraph: Send + Sync {
    /// The code view of the head the graph composes its code half over, as it stands now and
    /// compared with the reader's worktree, or why it cannot be read: the one open a reader that
    /// reads the head beside the graph hands both reads.
    fn head(&self) -> Result<Head, String>;

    /// [`head`](OpenGraph::head) compared with `worktree` rather than the reader's own: the open a
    /// reader makes for work done in another worktree of the project, such as a unit's.
    fn head_in(&self, worktree: &Path) -> Result<Head, String>;

    /// The graph composed over `head`, a view [`head`](OpenGraph::head) opened, under `filter`, or
    /// why it cannot be read: a reader that also reads `head` itself reads one tree in both.
    fn open_on(&self, head: &Head, filter: ViewFilter)
        -> Result<Box<dyn ContextGraph + '_>, Error>;

    /// The graph as it stands now under `filter`, or why it cannot be read: the graph composed
    /// over the head as it is opened now.
    fn open(&self, filter: ViewFilter) -> Result<Box<dyn ContextGraph + '_>, Error> {
        self.open_on(&self.head().map_err(Error)?, filter)
    }

    /// Hands `ask` the graph as it stands now under `filter` for one answer, or answers why it
    /// cannot be read. The graph lives only while `ask` runs, so the composition root may resolve
    /// its code half near the ids `ask` reads (spec 6.3) rather than whole; by default it is the
    /// graph [`open`](OpenGraph::open) answers.
    fn answer(
        &self,
        filter: ViewFilter,
        ask: &mut dyn FnMut(&dyn ContextGraph) -> Result<(), Error>,
    ) -> Result<(), Error> {
        ask(self.open(filter)?.as_ref())
    }
}

/// What `ask` answers from the graph `read` hands it under `filter` ([`OpenGraph::answer`]), or
/// why the graph cannot be read.
pub fn answered<T, E: From<Error>>(
    read: &dyn OpenGraph,
    filter: ViewFilter,
    ask: impl FnOnce(&dyn ContextGraph) -> Result<T, E>,
) -> Result<T, E> {
    answered_or_why(read, filter, |graph| match graph {
        Ok(graph) => ask(graph),
        Err(e) => Err(e.into()),
    })
}

/// What `ask` answers from the graph `read` hands it under `filter`, or from why there is none:
/// `ask` runs once either way, so a reader with other halves still answers when the graph cannot
/// be read.
pub fn answered_or_why<T>(
    read: &dyn OpenGraph,
    filter: ViewFilter,
    ask: impl FnOnce(Result<&dyn ContextGraph, Error>) -> T,
) -> T {
    let mut ask = Some(ask);
    let mut out = None;
    let read = read.answer(filter, &mut |graph| {
        if let Some(ask) = ask.take() {
            out = Some(ask(Ok(graph)));
        }
        Ok(())
    });
    match (out, ask) {
        (Some(out), _) => out,
        (None, Some(ask)) => ask(Err(read
            .err()
            .unwrap_or_else(|| Error("the graph answered without reading".to_string())))),
        (None, None) => unreachable!("an ask that ran stored its answer"),
    }
}

/// [`answered_or_why`] for a reader whose answer depends on the fold: `ask` reads why there is no
/// graph when `fold` owes its rebuild ([`REBUILD_OWED`]), as [`open_unowed`] refuses.
pub fn answer_unowed<T>(
    fold: &dyn RecordFold,
    read: &dyn OpenGraph,
    filter: ViewFilter,
    ask: impl FnOnce(Result<&dyn ContextGraph, Error>) -> T,
) -> T {
    match fold.rebuild_owed() {
        Ok(false) => answered_or_why(read, filter, ask),
        Ok(true) => ask(Err(Error(REBUILD_OWED.to_string()))),
        Err(e) => ask(Err(e)),
    }
}

/// The graph `read` opens for a reader whose answer depends on the fold, or why there is none:
/// `fold` owes its rebuild ([`REBUILD_OWED`]), or the graph cannot be opened.
pub fn open_unowed<'a>(
    fold: &dyn RecordFold,
    read: &'a dyn OpenGraph,
    filter: ViewFilter,
) -> Result<Box<dyn ContextGraph + 'a>, Error> {
    if fold.rebuild_owed()? {
        return Err(Error(REBUILD_OWED.to_string()));
    }
    read.open(filter)
}

/// One half of the context graph as a breadth-first search steps through it: the record graph
/// (graph.db) or the code half a code view resolves to. Every read answers only live edges. The
/// one search over both halves ([`crate::composed::Composed`]) is written over this interface.
pub trait Neighbors: Send + Sync {
    /// The node `id`, or `None` when this half holds none.
    fn node(&self, id: &str) -> Result<Option<Node>, Error>;
    /// The live edges from `id`.
    fn out(&self, id: &str) -> Result<Vec<Edge>, Error>;
    /// The live edges into `id`.
    fn incoming(&self, id: &str) -> Result<Vec<Edge>, Error>;
    /// The live edges from `id` to an id of `within`: what a walk's last level reads, whose ends
    /// past it the walk never reaches, so a graph that withholds asks of no other end whether it
    /// withholds it.
    fn out_within(&self, id: &str, within: &BTreeSet<String>) -> Result<Vec<Edge>, Error> {
        Ok(edges_to(self.out(id)?, within))
    }
    /// The nodes whose [`query::member_file`] is `file` (THE MEMBER RULE).
    fn members(&self, file: &str) -> Result<Vec<Node>, Error>;
    /// The nodes a leaf binds: those whose [`query::node_name`] is `leaf`, and those whose id's
    /// text after its first `::` is `leaf` or a name behind the [`PLACEHOLDER_SIGIL`] that is
    /// `leaf` or whose leaf ([`query::path_leaf`]) is: a placeholder keyed by a qualified name
    /// (`<file>::%T.leaf`) binds its leaf.
    fn leaf_nodes(&self, leaf: &str) -> Result<Vec<Node>, Error>;
    /// Every node of `kind`, ordered by id.
    fn of_kind(&self, kind: &str) -> Result<Vec<Node>, Error>;
    /// The sorted unresolved reference leaves of the `file` node `node` (spec 117); none for any
    /// other node.
    fn unresolved(&self, node: &Node) -> Result<Vec<String>, Error>;
    /// Every recorded alias, as (alias, canonical id).
    fn aliases(&self) -> Result<Vec<(String, String)>, Error>;
    /// Every node and live edge of this half.
    fn whole(&self) -> Result<Graph, Error>;
    /// The rows of each of `ids`, in their order: what [`Self::node`], [`Self::out`] and
    /// [`Self::incoming`] answer at it. A half read by query reads them together, one read per
    /// relation for all of `ids`.
    fn rows(&self, ids: &[&str]) -> Result<Vec<Rows>, Error> {
        (ids.iter())
            .map(|id| {
                Ok(Rows {
                    node: self.node(id)?,
                    out: self.out(id)?,
                    incoming: self.incoming(id)?,
                })
            })
            .collect()
    }
    /// The ids a walk reads next, told ahead of its reads of them: a graph over a half read by
    /// query reads their rows there together ([`Self::rows`]). It answers nothing; the reads
    /// that follow answer as they would without it.
    fn read_ahead(&self, _ids: &[String]) -> Result<(), Error> {
        Ok(())
    }
}

/// The edges of `out` that lead to an id of `within`.
pub(crate) fn edges_to(mut out: Vec<Edge>, within: &BTreeSet<String>) -> Vec<Edge> {
    out.retain(|e| within.contains(&e.to));
    out
}

/// One id's rows in a half ([`Neighbors::rows`]): its node and its live edges each way.
#[derive(Debug, Default, Clone)]
pub struct Rows {
    /// [`Neighbors::node`] at the id.
    pub node: Option<Node>,
    /// [`Neighbors::out`] at the id.
    pub out: Vec<Edge>,
    /// [`Neighbors::incoming`] at the id.
    pub incoming: Vec<Edge>,
}

/// How many test hits a show of `entity` that located `located` leaves out under a filter that
/// hides tests, each counted once: the hidden tests the query names, by the rule
/// [`crate::composed::locate`] names a shown definition by, and those proving the one node it
/// locates ([`ContextGraph::hidden_provers`]). What `rigger graph --show` and the `rigger_graph` tool's
/// `show` count under their label, as do `rigger graph --around` and the tool's `around` when they
/// answer a term's candidates or show's not-found; none when tests are shown.
pub fn show_tests_hidden(
    graph: &dyn ContextGraph,
    entity: &str,
    located: &Located,
) -> Result<usize, Error> {
    let mut hidden = crate::composed::hidden_named(graph, entity)?;
    if let Located::One(site) = located {
        hidden.extend(graph.hidden_provers(std::slice::from_ref(&site.id))?);
    }
    hidden.sort_unstable();
    hidden.dedup();
    Ok(hidden.len())
}

/// The neighbourhood [`around`] answers.
#[derive(Debug)]
pub struct Around {
    /// The nodes and edges it shows.
    pub graph: Graph,
    /// How many test hits it leaves out under a filter that hides tests, each counted once: the
    /// hidden tests proving a node it shows ([`ContextGraph::hidden_provers`]) and those its
    /// callers walk reaches through a placeholder from a node it steps from
    /// ([`ContextGraph::hidden_placeholder_callers`]). The walk never steps from a hidden test,
    /// so a test reaching a shown node only through another hidden test is not counted. What
    /// `rigger graph --around` and the `rigger_graph` tool's `around` count under their label
    /// when they answer a subgraph; none when tests are shown.
    pub tests_hidden: usize,
}

/// The seed [`around_answer`] locates for `term`: the term's canonical id when an alias names it
/// ([`ContextGraph::resolve`]), else the term as typed, paired with what [`ContextGraph::locate`]
/// finds for that string.
pub fn locate_seed(graph: &dyn ContextGraph, term: &str) -> Result<(String, Located), Error> {
    let seed = graph.resolve(term)?.unwrap_or_else(|| term.to_string());
    let located = graph.locate(&seed)?;
    Ok((seed, located))
}

/// What `rigger graph --around` and the `rigger_graph` tool's `around` answer for a term
/// ([`around_answer`]); each surface renders it under the label it reads after.
#[derive(Debug)]
pub enum AroundAnswer {
    /// The seed locates several definitions: show's candidates, and no walk.
    Candidates {
        /// The candidates [`ContextGraph::locate`] answers for the seed.
        candidates: Vec<Candidate>,
        /// [`show_tests_hidden`] over the seed.
        tests_hidden: usize,
    },
    /// The walk holds no node: show's not-found.
    NotFound {
        /// [`show_tests_hidden`] over the seed and what it locates.
        tests_hidden: usize,
    },
    /// The walk holds a node: the neighbourhood of the id walked.
    Walked {
        /// The id walked: the one site's id when the seed locates one, else the seed.
        seed: String,
        /// The one site's [`EntitySite::unresolved`] leaves; none when the seed locates nothing.
        unresolved: Vec<String>,
        /// The neighbourhood [`around`] answers from `seed`.
        around: Around,
    },
}

/// What `rigger graph --around` and the `rigger_graph` tool's `around` answer for `term` at
/// `depth` (spec 152): the seed [`locate_seed`] finds is walked by [`around`] from the one site's
/// id when it locates one, else from the seed itself; when it locates several it is not walked
/// and the answer is show's candidates; and when the walk holds no node the answer is show's
/// not-found. Both count [`show_tests_hidden`] over the seed, never over the term as typed.
pub fn around_answer(
    graph: &dyn ContextGraph,
    term: &str,
    depth: i64,
) -> Result<AroundAnswer, Error> {
    let (seed, located) = locate_seed(graph, term)?;
    let walk = match &located {
        Located::One(site) => Some((site.id.clone(), site.unresolved.clone())),
        Located::None => Some((seed.clone(), Vec::new())),
        Located::Many(_) => None,
    };
    if let Some((walked, unresolved)) = walk {
        let neighbourhood = around(graph, std::slice::from_ref(&walked), depth)?;
        if !neighbourhood.graph.nodes.is_empty() {
            return Ok(AroundAnswer::Walked {
                seed: walked,
                unresolved,
                around: neighbourhood,
            });
        }
    }
    let tests_hidden = show_tests_hidden(graph, &seed, &located)?;
    Ok(match located {
        Located::Many(candidates) => AroundAnswer::Candidates {
            candidates,
            tests_hidden,
        },
        _ => AroundAnswer::NotFound { tests_hidden },
    })
}

/// The neighborhood `rigger graph --around` and the `rigger_graph` tool's `around` serve: the
/// undirected [`ContextGraph::subgraph`] within `depth` hops of `seed`, plus the seed's CALLERS up to
/// the same depth ([`ContextGraph::calls`] `Up`, at the [`TIER_INFERRED`] floor), each node and edge
/// once. The subgraph alone never reaches a caller in another file - that caller's `CALLS` edge
/// lands on a placeholder in its OWN file's namespace - so without the callers walk "who calls
/// this" had no answer from the neighborhood (gap 104). The callers walk resolves those
/// placeholders by name and stops at an ambiguous name rather than guessing.
pub fn around(p: &dyn ContextGraph, seed: &[String], depth: i64) -> Result<Around, Error> {
    let mut g = p.subgraph(seed, depth)?;
    let callers = p.calls(seed, Direction::Up, depth, TIER_INFERRED)?;
    let stepped: Vec<String> = (callers.nodes.iter())
        .filter(|c| c.layer < depth && c.frontier.is_none())
        .map(|c| c.node.id.clone())
        .collect();
    let mut node_ids: std::collections::BTreeSet<String> =
        g.nodes.iter().map(|n| n.id.clone()).collect();
    for c in callers.nodes {
        if node_ids.insert(c.node.id.clone()) {
            g.nodes.push(c.node);
        }
    }
    let mut edge_keys: std::collections::BTreeSet<(String, String, EdgeTerm)> = g
        .edges
        .iter()
        .map(|e| (e.from.clone(), e.to.clone(), e.rel.clone()))
        .collect();
    for c in callers.edges {
        let e = c.edge;
        if edge_keys.insert((e.from.clone(), e.to.clone(), e.rel.clone())) {
            g.edges.push(e);
        }
    }
    let shown: Vec<String> = node_ids.into_iter().collect();
    let mut hidden = p.hidden_provers(&shown)?;
    hidden.extend(p.hidden_placeholder_callers(&stepped)?);
    hidden.sort_unstable();
    hidden.dedup();
    Ok(Around {
        graph: g,
        tests_hidden: hidden.len(),
    })
}

/// The `CodeEntityExtracted` payload (spec 29a): one definition the extraction pass emits. It
/// is the ONE serialization contract shared by both sides of the log - the emit
/// pass (`grounder::symbols`) constructs and serializes it, and the fold
/// deserializes it - so the field names can never drift between emitter and folder.
#[derive(Serialize, Deserialize)]
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // consumed only by contextgraph::sqlite's fold, gated out under core-only
pub struct CodeEntityExtracted {
    /// The definition's file, as a normalized relative path (the file container node id).
    pub file: String,
    /// The defined symbol's name, its leaf.
    pub name: String,
    /// Spec 119 (IDS FOLLOW THE LANGUAGE'S PATH): the definition's id path in its file when it
    /// differs from `name` (`T::new`, `S.field`), so its node is `<file>::<path>`. Absent or empty
    /// reads as `name` ([`CodeEntityExtracted::id_path`]), the form every event recorded before
    /// the field existed replays as; serde-defaulted and omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Spec 119 (CONTAINS IS STRUCTURE): the id path of the definition this one's `CONTAINS`
    /// comes from (`E` for the variant `E::A`), absent at file level, where the file contains it.
    /// Absent, empty or naming the definition's own [`CodeEntityExtracted::id_path`] reads as none
    /// ([`CodeEntityExtracted::parent_path`]), the file containing it; serde-defaulted and omitted
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The rigger `Kind` of the definition, lowercased (e.g. `function`, `type`, `module`).
    pub kind: String,
    /// The 1-based line of the definition site.
    pub line: u32,
    /// The language the file was parsed as, lowercased (e.g. `rust`).
    #[serde(default)]
    pub lang: String,
    /// Set `true` on the FIRST event of a file's extraction batch (spec 29a criterion 3). It marks
    /// the batch boundary: the fold SUPERSEDES (sets `valid_to` on, never deletes) the file's prior
    /// live structural edges before folding this batch, so re-extracting a changed file REPLACES
    /// its structural edges rather than accreting duplicates. On the initial extraction it
    /// supersedes nothing (the file has no prior edges); on a later re-extraction it retires the
    /// previous pass. Rides the existing event - the batch boundary is a property of the extraction
    /// pass, not a fact meriting its own event type - and defaults `false`, so a historical event
    /// recorded before the field existed folds as a non-boundary event.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    /// Spec 92 criterion 2 round 4 (review REJECT `adj-u2c2-r3-verdict-reject`, finding
    /// `adv-u2c2-partial-marker-unimplemented`): mirrors
    /// [`crate::grounder::symbols::model::FileSymbols::partial`] - whether this file's parse hit a
    /// tree-sitter ERROR node, so its extracted structure only covers as far as the parse reached.
    /// The fold stamps this onto the `KIND_FILE` node's own `partial` attrs key (through the SAME
    /// `ensure_node` attrs authority it already uses for `lang`/`title`, never a second
    /// attrs-writing path) whenever ANY event of the file's batch carries it, so a degraded parse is
    /// visible on the node rather than silently presented as complete. Serde-defaulted and omitted
    /// when `false`, so the overwhelmingly common well-formed file's wire form is byte-identical to
    /// before this field existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // read only by contextgraph::sqlite's fold, gated out under core-only
impl CodeEntityExtracted {
    /// The definition's id path in its file (spec 119, IDS FOLLOW THE LANGUAGE'S PATH): `path`
    /// when it is present and non-empty, else `name`.
    pub fn id_path(&self) -> &str {
        self.path
            .as_deref()
            .filter(|path| !path.is_empty())
            .unwrap_or(&self.name)
    }

    /// The id path of the definition this one's `CONTAINS` comes from (spec 119, CONTAINS IS
    /// STRUCTURE): `parent` when it is present, non-empty and not the definition's own
    /// [`CodeEntityExtracted::id_path`]; `None` otherwise, the file containing it.
    pub fn parent_path(&self) -> Option<&str> {
        self.parent
            .as_deref()
            .filter(|parent| !parent.is_empty() && *parent != self.id_path())
    }
}

/// The [`EdgeInferred::ref_kind`] of a TYPE reference (spec 117): a Rust type name, an uppercase
/// path segment, or a struct literal's or pattern's name, and, in any language, a
/// `@reference.class`, `@reference.type` or `@reference.interface` capture of its tags query.
pub const REF_KIND_TYPE: &str = "type";
/// The [`EdgeInferred::ref_kind`] of a CONST read (spec 117): an all-caps Rust identifier, or the
/// final identifier of a whole path, read in expression position or matched in a refutable
/// pattern, or a format string's inline capture so spelled, and, in any language, a
/// `@reference.constant` capture of its tags query.
pub const REF_KIND_CONST: &str = "const";
/// The [`EdgeInferred::ref_kind`] of a USE (spec 117): one imported leaf of a Rust `use`, and, in
/// any language, a `@reference.import` capture of its tags query.
pub const REF_KIND_USE: &str = "use";
/// The [`EdgeInferred::ref_kind`] of a FIELD reference (spec 117, NEW TAGS): a member read or
/// written without a call.
pub const REF_KIND_FIELD: &str = "field";
/// The [`EdgeInferred::ref_kind`] of a VARIANT reference (spec 117, NEW TAGS): an enum variant
/// named outside a call.
pub const REF_KIND_VARIANT: &str = "variant";
/// The [`EdgeInferred::ref_kind`] of an IMPL reference (spec 117, NEW TAGS): a trait or type an
/// implementation header names.
pub const REF_KIND_IMPL: &str = "impl";
/// The [`EdgeInferred::ref_kind`] of a MODULE row (spec 117, MODULE ROOTS AT READ): one Rust
/// `mod x;`, its `name` the candidate files of the declaration joined by
/// [`MODULE_CANDIDATE_SEPARATOR`].
pub const REF_KIND_MODULE: &str = "module";

/// What a module row's `name` joins its candidate files by ([`REF_KIND_MODULE`]): a newline. The
/// log carries it, so its spelling is fixed.
pub const MODULE_CANDIDATE_SEPARATOR: &str = "\n";

/// The definition kinds a reference of `ref_kind` resolves onto (spec 117, RESOLVER AT READ): a
/// [`REF_KIND_TYPE`] or a [`REF_KIND_IMPL`] a type or a trait, a [`REF_KIND_CONST`] a constant,
/// a static or a variant, a [`REF_KIND_FIELD`] a field or a property besides what a const reads,
/// a [`REF_KIND_VARIANT`] a variant alone, a [`REF_KIND_USE`] every kind of
/// [`CODE_KIND_PRECEDENCE`] a `use` can import - all but a method and the [`NON_TARGET_KINDS`] -
/// and any other value none: a [`REF_KIND_MODULE`] row, which resolves onto a `file` node
/// instead, and a call.
pub fn reference_candidate_kinds(ref_kind: &str) -> Vec<&'static str> {
    match ref_kind {
        REF_KIND_TYPE | REF_KIND_IMPL => vec![CODE_KIND_TYPE, CODE_KIND_TRAIT],
        REF_KIND_CONST => vec![CODE_KIND_CONSTANT, CODE_KIND_STATIC, CODE_KIND_VARIANT],
        REF_KIND_FIELD => [CODE_KIND_FIELD, CODE_KIND_PROPERTY]
            .into_iter()
            .chain(reference_candidate_kinds(REF_KIND_CONST))
            .collect(),
        REF_KIND_VARIANT => vec![CODE_KIND_VARIANT],
        REF_KIND_USE => CODE_KIND_PRECEDENCE
            .into_iter()
            .filter(|kind| *kind != CODE_KIND_METHOD && !NON_TARGET_KINDS.contains(kind))
            .collect(),
        _ => Vec::new(),
    }
}

/// The label a referrer is listed under, by its mention's tag (spec 117, READERS): one row per
/// tag, in the spec's order, a call carrying no tag (`None`, as an [`EdgeInferred::ref_kind`] is
/// absent for one).
pub const REFERRER_LABELS: [(Option<&str>, &str); 8] = [
    (None, "called by"),
    (Some(REF_KIND_CONST), "reads"),
    (Some(REF_KIND_TYPE), "type use"),
    (Some(REF_KIND_IMPL), "implemented by"),
    (Some(REF_KIND_FIELD), "field use"),
    (Some(REF_KIND_VARIANT), "variant use"),
    (Some(REF_KIND_USE), "imported by"),
    (Some(REF_KIND_MODULE), "declared by"),
];

/// The [`site_fields`] key of each [`REFERRER_LABELS`] label, `referenced by <label>`, in the
/// table's order (spec 117, READERS); a unit test holds each to its label.
const REFERRED_BY: [&str; REFERRER_LABELS.len()] = [
    "referenced by called by",
    "referenced by reads",
    "referenced by type use",
    "referenced by implemented by",
    "referenced by field use",
    "referenced by variant use",
    "referenced by imported by",
    "referenced by declared by",
];

/// The label a referrer whose mention is of `kind` is listed under ([`REFERRER_LABELS`]); `None`
/// for a tag the table holds no row for.
pub fn referrer_label(kind: &MentionKind) -> Option<&'static str> {
    REFERRER_LABELS
        .iter()
        .find(|(row, _)| *row == kind.tag())
        .map(|(_, label)| *label)
}

/// One referrer of a code entity (spec 117, READERS): a mention whose own rule lists it under the
/// entity ([`crate::resolve::Resolver::referrers`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Referrer {
    /// The id of the definition the mention sits in, or of its file when none encloses it.
    pub site: String,
    /// The kind of the definition that settles `site`, or [`KIND_FILE`] for a file.
    pub kind: String,
    /// The label it is listed under, by its mention's tag ([`referrer_label`]).
    pub label: &'static str,
    /// The mention's own line.
    pub line: u32,
    /// Whether the mention is test code, by its own mark, its file's scope or the test-module
    /// closure: what the view filter hides a code edge by.
    pub test: bool,
    /// Whether the mention gave the entity no single edge: it lists under each of several
    /// candidates, which the lookup marks `?`.
    pub ambiguous: bool,
}

/// One use a code entity or a file makes (spec 303): a mention of its own, read the other way than
/// a [`Referrer`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    /// The name as the code gives it.
    pub name: String,
    /// Whether the mention is test code, as [`Referrer::test`] says it.
    pub test: bool,
    pub tie: Tie,
}

/// What the graph ties a [`Use`] to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tie {
    /// The one definition the mention resolves to.
    One {
        id: String,
        kind: String,
        test: bool,
    },
    /// No single one of the several definitions it may name ([`Referrer::ambiguous`]).
    Several,
    /// No definition of the project.
    Nothing,
}

/// `referrer` as a `referenced by` entry of [`site_fields`] lists it, the line the lookup prints
/// for it ([`site_text`]), its file the one its site id names.
fn referrer_text(referrer: &Referrer) -> String {
    let file = query::split_id(&referrer.site).0;
    let (site, kind) = (&referrer.site, &referrer.kind);
    site_text(
        Some((file, referrer.line)),
        site,
        kind,
        referrer.test,
        referrer.ambiguous,
    )
}

/// Where a site stands as a surface says it: `<file>:<line>`, the `:<line>` left out at line 0.
pub fn place_text(file: &str, line: u32) -> String {
    match line {
        0 => file.to_string(),
        line => format!("{file}:{line}"),
    }
}

/// A site as a surface lists it: `<place> <id> (<kind>)`, the place as [`place_text`] says it
/// and the `<file> ` when the site names no file, then ` [test]` for test code and ` ?` for a
/// referrer whose mention gave the entity no single edge: the one spelling a `referenced by`
/// entry ([`referrer_text`]) and the lookup's referrer and callee lines print a site by.
pub fn site_text(
    file: Option<(&str, u32)>,
    id: &str,
    kind: &str,
    test: bool,
    ambiguous: bool,
) -> String {
    let at = match file {
        Some((file, line)) => format!("{} ", place_text(file, line)),
        None => String::new(),
    };
    let test = if test { " [test]" } else { "" };
    let ambiguous = if ambiguous { " ?" } else { "" };
    format!("{at}{id} ({kind}){test}{ambiguous}")
}

/// Whether a `rel` edge onto a node of kind `target_kind` declares a module (spec 117, MODULE
/// ROOTS AT READ): a [`REL_CONTAINS`] onto a [`KIND_FILE`] node, the edge a `mod x;` reaches its
/// file by. A declaration is not coupling, so no community or label degree counts it,
/// and the blast radius's reachability walk never crosses it, though the subgraph that walk runs
/// over may hold the module file.
pub fn declares_a_module(rel: &str, target_kind: Option<&str>) -> bool {
    rel == REL_CONTAINS && target_kind == Some(KIND_FILE)
}

/// The `EdgeInferred` payload (spec 29a): one reference the extraction pass emits. Shares the
/// same one-contract discipline as [`CodeEntityExtracted`]: emitted by the extraction pass,
/// folded by its own arm.
#[derive(Serialize, Deserialize)]
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // consumed only by contextgraph::sqlite's fold, gated out under core-only
pub struct EdgeInferred {
    /// The referencing file, as a normalized relative path (the edge's `from` node id).
    pub file: String,
    /// The referenced symbol's name.
    pub name: String,
    /// The language the file was parsed as, lowercased (e.g. `rust`).
    #[serde(default)]
    pub lang: String,
    /// The extraction-batch boundary marker; see [`CodeEntityExtracted::fresh`]. A refs-only file
    /// (no definitions) carries it on its first reference instead, so every re-extracted file
    /// supersedes its prior edges regardless of whether it defines anything.
    ///
    /// Spec 86 criterion 2 (round 2) double duty: on a TEST-ORIGIN event (`is_test`), this same
    /// flag instead marks the boundary of the referencing file's own EVIDENCE batch (stamped by
    /// the evidence pass that wrote it, never the structural pass), and the fold
    /// reads it as `supersede_file_proof`'s trigger rather than `supersede_file_edges`'s - the two
    /// concerns share the field because they share the same "first event of this file's re-emitted
    /// batch" shape, never because one is defined in terms of the other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    /// The enclosing definition this reference was attributed to during extraction (spec 37): the
    /// caller's path in its file (spec 119 criterion 8: `T::new`; a payload recorded before
    /// paths carries its leaf, folding to that flat id as its definition then did; a `ts-tags-v3`
    /// index persisted before criterion 8 lowers none, loading as absent since criterion 9 bumped
    /// the index version to `ts-tags-v4`), same-file, the innermost
    /// enclosing function before any other definition (spec 116). `None` for a top-level
    /// reference outside every definition (an import or a module-level call; an impl header's
    /// `impl` mentions of its trait and self type attribute to the impl block, a definition of its
    /// own, even inside a function, spec 117 RUST TAGS IMPL HEADERS). The emit pass carries what
    /// extraction attributed onto the `SymRef`; the fold,
    /// when it is present on a call reference (no `ref_kind`), adds a `<file>::<caller> --CALLS-->
    /// <callee>` edge ALONGSIDE the existing file-level `REFERENCES` edge (a later criterion owns
    /// that fold). Serde-defaulted and omitted when `None`, so a pre-37 log folds as caller-less
    /// and a caller-less reference serializes byte-identically to before - the CALLS edge is purely
    /// additive to the code layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    /// The reference's 1-based source line (spec 86 criterion 2). Unused by a STRUCTURAL reference
    /// (the REFERENCES/CALLS edges it folds carry no line today) so the production emit for an
    /// ordinary reference leaves this `0`; the evidence pass that wrote a test-origin event is the
    /// one writer that populated it for real, since a `proven_by` evidence entry needs the exact
    /// call site. Serde-defaulted and omitted when `0` (never a real 1-based line), so an ordinary
    /// reference's wire form stays byte-identical to before this criterion.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub line: u32,
    /// Spec 86 criterion 2: marks this event as TEST-ORIGIN EVIDENCE rather than a structural fact -
    /// written only by the evidence pass, never by the ordinary structural pass. The fold reads it FIRST in the `TYPE_EDGE_INFERRED` arm and,
    /// when set, never creates a `file` node or a `REFERENCES`/`CALLS` edge (criterion 1's "never a
    /// node and never an edge on the canvas" promise extends to evidence too) - it instead folds the
    /// reference onto the referenced entity's `proven_by` count / evidence list. Serde-defaulted and
    /// omitted when `false`, so an ordinary reference's wire form is unaffected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_test: bool,
    /// The `EdgeInferred` twin of [`CodeEntityExtracted::partial`] - see that field's own doc. A
    /// refs-only file (no definitions) carries its parse-degraded marker here instead, mirroring how
    /// `fresh` already rides whichever event happens to be the file's batch boundary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// Spec 117 (NEW TAGS): the kind of a non-call reference, a type reference, const read,
    /// imported leaf, member read or write, variant named outside a call or trait or type an
    /// implementation header names ([`REF_KIND_TYPE`], [`REF_KIND_CONST`], [`REF_KIND_USE`],
    /// [`REF_KIND_FIELD`], [`REF_KIND_VARIANT`] or [`REF_KIND_IMPL`]), or a module row
    /// ([`REF_KIND_MODULE`]); absent for a call, which folds as before the field existed. The
    /// event arm runs a tagged event's structural head alone (the `fresh` supersede and the file
    /// node) and folds nothing else from it.
    /// Serde-defaulted and omitted when absent, so a call's wire form is byte-identical to
    /// before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_kind: Option<String>,
}

/// Serde `skip_serializing_if` predicate: an `EdgeInferred::line` of `0` is never a real 1-based
/// source line, so an ordinary (non-evidence) reference - which leaves `line` at its default -
/// serializes byte-identically to before this field existed.
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // consumed only by contextgraph::sqlite's fold, gated out under core-only
fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

/// The `DocConceptExtracted` payload: one entity a DEFINITION-extraction pass emits, either the
/// design-intent pass (spec 29b: a reference-architecture doc, an ADR, a handbook rule, or an
/// inline rationale comment) or the workflow-definition pass (spec 92 criterion 2: a
/// `.rigger/workflow.yml` stage, gate, or agent role). Both are the SAME shape - a document parsed
/// into typed, identified concepts - so they share this ONE serialization contract rather than a
/// second entity-extraction event type (spec 92's no-new-event-type constraint): the
/// emit pass constructs and serializes it, and the fold deserializes it, so the
/// field names can never drift between emitter and folder. The fold ingests it into a node whose
/// kind is `kind` (one of the seven `KIND_*` the two passes produce, below); a payload carrying any
/// other kind string folds nothing.
#[derive(Serialize, Deserialize)]
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // consumed only by contextgraph::sqlite's fold, gated out under core-only
pub struct DocConceptExtracted {
    /// The node kind: [`KIND_DESIGN_DOC`], [`KIND_ARCH_DECISION`], [`KIND_HANDBOOK_RULE`], or
    /// [`KIND_RATIONALE`] from the design-intent pass; [`KIND_STAGE`], [`KIND_GATE`], or
    /// [`KIND_AGENT`] from the workflow-definition pass. The two passes together only ever produce
    /// these seven.
    pub kind: String,
    /// The stable node id: a doc's relative path (a `design-doc` whole-doc node), `<doc>#<slug>`
    /// (a section node), the source path of an ingested decision / rule doc, or `<file>#L<line>`
    /// (a `rationale` comment site).
    pub id: String,
    /// The concept's human-readable title / summary (the doc heading, the decision title, the rule
    /// text, or the rationale comment). Folded onto the node's `title` attr.
    #[serde(default)]
    pub title: String,
    /// The source doc / file this concept was extracted from. Folded onto the node's `doc` attr,
    /// so a later criterion (the design-intent EDGES) can key its links off the concept's origin.
    #[serde(default)]
    pub doc: String,
}

/// The `DocLinkExtracted` payload: one typed link a DEFINITION-extraction pass emits, mirroring
/// [`DocConceptExtracted`]'s two producers - the design-intent pass (spec 29b) or the
/// workflow-definition pass (spec 92 criterion 2: a stage's `needs:` / `gates:` / `agent:` /
/// review roster, read straight off `.rigger/workflow.yml`). One serialization contract, never a
/// second edge-extraction event type: the emit pass constructs and serializes it,
/// and the fold deserializes it, so the field names can never drift between
/// emitter and folder. The fold folds it into a typed edge whose relation is `rel` (one of the
/// nine relations the two passes produce, below); a payload carrying any other relation folds
/// nothing (defensive).
#[derive(Serialize, Deserialize)]
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // consumed only by contextgraph::sqlite's fold, gated out under core-only
pub struct DocLinkExtracted {
    /// The link's source node id (the node the edge emanates from): a doc's relative path (a
    /// `design-doc` / `arch-decision` / `handbook-rule` whole-doc node), a `<file>#L<line>`
    /// rationale comment site, or a `stage:<name>` / `agent:<name>` workflow-definition node.
    pub from: String,
    /// The link's target node id (the node the edge points at): a code file / entity path (a
    /// `SPECIFIES` / `CONSTRAINS` / `GOVERNS` / `explains` target), a cited doc / code path (a
    /// `references` target), or a `stage:<name>` / `gate:<name>` / `agent:<name>`
    /// workflow-definition node.
    pub to: String,
    /// The relation: from the design-intent pass, one of [`REL_SPECIFIES`] / [`REL_CONSTRAINS`] /
    /// [`REL_GOVERNS`] / [`REL_EXPLAINS`] / [`REL_DOC_REFERENCES`]; from the workflow-definition
    /// pass, one of [`REL_NEEDS`] / [`REL_RUNS`] / [`REL_REVIEWS`] / [`REL_REVIEWS_LIGHT`]. The
    /// two passes together only ever produce these nine; a payload carrying any other relation
    /// folds nothing.
    pub rel: String,
}

impl DocConceptExtracted {
    /// The node this concept asserts, as the fold asserts it: its id resolved through `resolve`
    /// (the name aliases the graph holds when it folds the recording).
    pub fn asserted(&self, resolve: &dyn Fn(&str) -> String) -> String {
        resolve(&self.id)
    }
}

impl DocLinkExtracted {
    /// The link this recording asserts, as the fold asserts it: `(from, rel, to)` with both
    /// endpoints resolved through `resolve` (the name aliases the graph holds when it folds the
    /// recording).
    pub fn asserted(&self, resolve: &dyn Fn(&str) -> String) -> (String, String, String) {
        (resolve(&self.from), self.rel.clone(), resolve(&self.to))
    }
}

/// The `AliasDefined` payload: `alias` names the node `canonical` names. The fold records the
/// latest definition of each alias and resolves every later mention of it through that one hop.
#[derive(Deserialize)]
pub struct AliasDefined {
    /// The name being defined.
    pub alias: String,
    /// The node id it resolves to.
    pub canonical: String,
}

/// `(alias, canonical)` of an `AliasDefined` payload, or `None` for one the fold cannot read (and
/// so never folds).
pub fn alias_definition(data: &[u8]) -> Option<(String, String)> {
    serde_json::from_slice::<AliasDefined>(data)
        .ok()
        .map(|a| (a.alias, a.canonical))
}

/// THE FACT a recording of a re-asserting type ([`refold_supersedes_prior_edges`] answers `false`)
/// asserts, keyed exactly as the fold keys it (spec 101): a `DocLinkExtracted` asserts its link's
/// resolved `(from, rel, to)` and a `DocConceptExtracted` its resolved node id, each through the
/// payload's own [`DocLinkExtracted::asserted`] / [`DocConceptExtracted::asserted`] the fold calls,
/// with names resolved through `resolve`. Two recordings assert the same fact exactly when their
/// keys are equal, however their payloads are spelled. A payload the fold cannot read asserts no
/// fact (`None`: it folds nothing). A recording of any other type - one the fold supersedes rather
/// than re-asserts - is keyed by its exact payload bytes: the fold revives nothing of it, so no
/// coarser identity is claimed, and a policy that wrongly declares such a type re-asserting still
/// carries between byte-identical recordings, as its declaration says.
///
/// Published because log MAINTENANCE has to agree with the fold on it: a compaction that carries a
/// re-asserted fact's earliest valid-time onto the recording it keeps must group recordings into
/// facts exactly as the fold revives them, or a rebuild of the compacted log re-dates the fact.
pub fn asserted_fact(
    type_: &str,
    data: &[u8],
    resolve: &dyn Fn(&str) -> String,
) -> Option<Vec<u8>> {
    match type_ {
        TYPE_DOC_LINK_EXTRACTED => serde_json::from_slice::<DocLinkExtracted>(data)
            .ok()
            .and_then(|l| serde_json::to_vec(&l.asserted(resolve)).ok()),
        TYPE_DOC_CONCEPT_EXTRACTED => serde_json::from_slice::<DocConceptExtracted>(data)
            .ok()
            .map(|c| c.asserted(resolve).into_bytes()),
        _ => Some(data.to_vec()),
    }
}

/// Periphery layer (spec 37 criterion 2): the round-trip + back-compat CONTRACT of the
/// [`EdgeInferred`] wire form now that it carries `caller`. This is the emit->log->fold seam,
/// not the emit pass itself: a recorded log holds the serialized event, and the always-compiled fold in
/// [`sqlite`] reads it straight back with `serde_json::from_slice::<EdgeInferred>` (see the
/// `TYPE_EDGE_INFERRED` arm). These tests pin the serialized form the two sides share, so they
/// are NOT feature-gated and run in BOTH lanes exactly like the fold they guard. They guard what
/// the emit unit test is structurally blind to: the deserialize direction, the byte-identical
/// omission of `caller` when it is `None`, and a pre-37 log's tolerance.
#[cfg(test)]
mod parent_path_rule {
    use super::CodeEntityExtracted;

    /// The method at id path `T::s` naming `parent`; [`CodeEntityExtracted::parent_path`] reads
    /// only its `path` and `parent`.
    fn method_naming(parent: Option<String>) -> CodeEntityExtracted {
        CodeEntityExtracted {
            file: String::new(),
            name: String::new(),
            path: Some("T::s".to_owned()),
            parent,
            kind: String::new(),
            line: 1,
            lang: String::new(),
            fresh: false,
            partial: false,
        }
    }

    #[test]
    fn a_parent_absent_empty_or_naming_its_own_path_reads_as_none() {
        let parents = [
            Some("T".to_owned()),
            None,
            Some(String::new()),
            Some("T::s".to_owned()),
        ];
        let read: Vec<Option<String>> = parents
            .into_iter()
            .map(|parent| method_naming(parent).parent_path().map(str::to_owned))
            .collect();
        assert_eq!(
            read,
            [Some("T".to_owned()), None, None, None],
            "only a non-empty parent other than the definition's own path is its parent"
        );
    }
}

#[cfg(test)]
mod kind_rank_rule {
    use super::{definition_precedence, kind_rank, CODE_KIND_FUNCTION, CODE_KIND_PRECEDENCE};
    use crate::graph_fixtures::UNLISTED_KIND;

    #[test]
    fn a_definition_ranks_by_its_kind_s_place_then_its_line() {
        assert_eq!(
            [
                definition_precedence(CODE_KIND_FUNCTION, 9),
                definition_precedence(UNLISTED_KIND, 2),
            ],
            [(3, 9), (15, 2)],
            "the kind's place in CODE_KIND_PRECEDENCE, then the line"
        );
    }

    #[test]
    fn a_listed_kind_ranks_at_its_place_and_an_unlisted_one_with_other_last() {
        let ranks: Vec<usize> = CODE_KIND_PRECEDENCE
            .into_iter()
            .chain([UNLISTED_KIND])
            .map(kind_rank)
            .collect();
        assert_eq!(
            ranks,
            (0..16).chain([15]).collect::<Vec<_>>(),
            "each listed kind at its place, an unlisted one with other"
        );
    }
}

/// Spec 117, RESOLVER AT READ: the definition kinds each reference kind resolves onto.
#[cfg(test)]
mod reference_candidate_kinds_rule {
    use super::*;

    /// The reference kinds each test below asks the rule about: the six it names candidates
    /// for, a module row's kind, a call's and the empty value.
    const ASKED: [&str; 9] = [
        "type", "impl", "const", "field", "variant", "use", "module", "call", "",
    ];

    #[test]
    fn each_reference_kind_names_its_candidate_kinds_and_any_other_none() {
        let candidates = ASKED.map(reference_candidate_kinds);
        assert_eq!(
            candidates,
            [
                vec!["type", "trait"],
                vec!["type", "trait"],
                vec!["constant", "static", "variant"],
                vec!["field", "property", "constant", "static", "variant"],
                vec!["variant"],
                vec![
                    "type",
                    "trait",
                    "impl",
                    "function",
                    "macro",
                    "constructor",
                    "variant",
                    "constant",
                    "static",
                    "variable",
                    "module",
                    "other",
                ],
                vec![],
                vec![],
                vec![],
            ],
            "a type and an impl name a type or a trait, a const a constant, a static or a \
             variant, a field a field or a property besides, a variant a variant alone, a use any \
             kind but a method, a field, a property or a declaration, and any other kind none"
        );
    }

    /// Every tag a stored mention may carry has a label: the kinds of [`ASKED`] the rule names
    /// candidates for, which the declared protocol accepts as tags, with a module row's tag and a
    /// call's absent one, are the tags [`REFERRER_LABELS`] holds a row for.
    #[test]
    fn every_tag_the_rule_resolves_has_a_referrer_label() {
        let resolved = ASKED
            .into_iter()
            .filter(|tag| !reference_candidate_kinds(tag).is_empty());
        let tags: std::collections::BTreeSet<Option<&str>> = [None, Some(REF_KIND_MODULE)]
            .into_iter()
            .chain(resolved.map(Some))
            .collect();
        assert_eq!(
            tags,
            REFERRER_LABELS.map(|(tag, _)| tag).into_iter().collect()
        );
    }

    /// A module is declared by a `CONTAINS` onto a `file` node alone: never by another relation
    /// onto one, nor by a `CONTAINS` onto a code entity or an absent node.
    #[test]
    fn a_contains_onto_a_file_node_alone_declares_a_module() {
        let declared = [REL_CONTAINS, REL_REFERENCES].map(|rel| {
            [Some(KIND_FILE), Some(KIND_CODE_ENTITY), None].map(|kind| declares_a_module(rel, kind))
        });
        assert_eq!(declared, [[true, false, false], [false, false, false]]);
    }

    /// The log joins a module row's candidates by a newline, so an event already on the log
    /// splits as it was joined.
    #[test]
    fn a_module_rows_candidates_are_newline_joined_on_the_log() {
        assert_eq!(MODULE_CANDIDATE_SEPARATOR, "\n");
    }
}

/// Spec 117, READERS: the label a referrer is listed under, by its mention's tag.
#[cfg(test)]
mod referrer_label_rule {
    use super::*;
    use crate::code_facts::MentionKind;

    /// Every tag has its label: the table holds one row per tag in the spec's order, a call
    /// carrying no tag; each tag's mention reads its row's label, and a tag the table holds no
    /// row for (a call's name spelled as a tag, the empty tag, a label) reads none.
    #[test]
    fn each_tag_has_its_label_in_the_readers_order_and_an_unlisted_tag_none() {
        let listed = [
            (None, "called by"),
            (Some("const"), "reads"),
            (Some("type"), "type use"),
            (Some("impl"), "implemented by"),
            (Some("field"), "field use"),
            (Some("variant"), "variant use"),
            (Some("use"), "imported by"),
            (Some("module"), "declared by"),
        ];
        assert_eq!(
            REFERRER_LABELS, listed,
            "one row per tag, in the spec's order"
        );
        let kind = MentionKind::from_tag;
        assert_eq!(
            listed.map(|(tag, _)| referrer_label(&kind(tag))),
            listed.map(|(_, label)| Some(label)),
            "each tag's mention reads its row's label"
        );
        assert_eq!(
            [Some("call"), Some(""), Some("reads")].map(|tag| referrer_label(&kind(tag))),
            [None, None, None],
            "a tag the table holds no row for reads no label"
        );
    }

    /// Each label's show entry ends with the label, in the table's order.
    #[test]
    fn each_label_names_its_referenced_by_entry() {
        for (entry, (_, label)) in REFERRED_BY.into_iter().zip(REFERRER_LABELS) {
            assert!(entry.ends_with(label), "{entry} ends with {label}");
        }
    }
}

#[cfg(test)]
mod graph_kinds {
    use super::*;
    use crate::test_support::{module_graph, DECLARING_FILE, MODULE_FILE, MOD_NODE};

    /// [`Graph::kinds`] maps each node's id to its kind.
    #[test]
    fn a_graphs_kinds_map_each_node_id_to_its_kind() {
        assert_eq!(
            module_graph().kinds(),
            BTreeMap::from([
                (DECLARING_FILE, KIND_FILE),
                (MOD_NODE, KIND_CODE_ENTITY),
                (MODULE_FILE, KIND_FILE),
            ])
        );
    }
}

#[cfg(test)]
mod edge_term_wire {
    use super::{Edge, EdgeTerm, REL_CALLS, TIER_INFERRED};

    fn edge(rel: EdgeTerm, tier: EdgeTerm) -> Edge {
        Edge {
            from: "a".into(),
            to: "b".into(),
            rel,
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier,
        }
    }

    /// A shared constant term and the same text read from a record are one term on the wire and
    /// in every comparison: the edge serializes to the bytes a string field gave, and reads back
    /// to an equal term.
    #[test]
    fn a_shared_term_and_a_read_one_are_the_same_text_on_the_wire() {
        let wire = r#"{"from":"a","to":"b","rel":"CALLS","valid_from":0,"valid_to":null,"source":0,"tier":"inferred"}"#;
        for (case, rel, tier) in [
            (
                "shared",
                EdgeTerm::from(REL_CALLS),
                EdgeTerm::from(TIER_INFERRED),
            ),
            (
                "read",
                EdgeTerm::from(REL_CALLS.to_string()),
                EdgeTerm::from(TIER_INFERRED.to_string()),
            ),
        ] {
            let e = edge(rel.clone(), tier.clone());
            assert_eq!(serde_json::to_string(&e).unwrap(), wire, "{case}");
            let back: Edge = serde_json::from_str(wire).unwrap();
            assert_eq!((back.rel, back.tier), (rel.clone(), tier), "{case}");
            assert_eq!(
                (rel == REL_CALLS, rel.as_str(), rel.to_string()),
                (true, REL_CALLS, REL_CALLS.to_string()),
                "{case}"
            );
        }
    }
}

#[cfg(test)]
mod caller_wire_contract {
    use super::EdgeInferred;

    /// The full wire round-trip: an attributed reference serializes its `caller` and the fold's
    /// exact read path (`from_slice::<EdgeInferred>`) recovers it. This is the emit->fold contract
    /// the implementer's raw-JSON emit test does not close - that test never deserializes back into
    /// an `EdgeInferred`, so nothing else proves the caller survives the deserialize direction the
    /// fold depends on.
    #[test]
    fn a_caller_carrying_reference_event_round_trips_through_the_fold_deserialize_path() {
        let edge = EdgeInferred {
            file: "src/combat.rs".to_string(),
            name: "G".to_string(),
            lang: "rust".to_string(),
            fresh: false,
            caller: Some("F".to_string()),
            line: 0,
            is_test: false,
            partial: false,
            ref_kind: None,
        };
        let wire = serde_json::to_vec(&edge).unwrap();
        let back: EdgeInferred = serde_json::from_slice(&wire).unwrap();
        assert_eq!(
            back.caller,
            Some("F".to_string()),
            "a caller-carrying reference preserves its caller across the emit->fold serde round-trip"
        );
    }

    /// A top-level reference (no enclosing definition) carries `caller: None`, and
    /// `skip_serializing_if = Option::is_none` keeps the key OFF the wire, so the event is
    /// byte-identical to the pre-37 `EdgeInferred` form - the CALLS layer is purely additive.
    /// The implementer's emit test only asserts `caller_of() == None`, which a stray `"caller":
    /// null` would also satisfy; this pins the key's ABSENCE by comparing the exact bytes.
    #[test]
    fn a_caller_less_reference_event_serializes_byte_identically_to_the_pre37_wire_form() {
        let edge = EdgeInferred {
            file: "src/combat.rs".to_string(),
            name: "std_thing".to_string(),
            lang: "rust".to_string(),
            fresh: false,
            caller: None,
            line: 0,
            is_test: false,
            partial: false,
            ref_kind: None,
        };
        let wire = String::from_utf8(serde_json::to_vec(&edge).unwrap()).unwrap();
        assert_eq!(
            wire, r#"{"file":"src/combat.rs","name":"std_thing","lang":"rust"}"#,
            "a caller-less reference at line 0 (unused by an ordinary structural reference) and \
             is_test false serializes byte-identically to the pre-37/pre-86 EdgeInferred form (no \
             caller/line/is_test key)"
        );
    }

    /// The fold reads historical logs with `from_slice::<EdgeInferred>`. A pre-37 event has NO
    /// `caller` key; it must still deserialize (serde tolerates the absent optional field) and fold
    /// as caller-less, so replaying an old log never errors on the new field. Guards the
    /// back-compat the fold at `sqlite.rs`'s `TYPE_EDGE_INFERRED` arm silently relies on.
    #[test]
    fn a_pre37_reference_event_without_a_caller_key_still_deserializes_folding_caller_less() {
        let pre37 = br#"{"file":"src/combat.rs","name":"G","lang":"rust"}"#;
        let edge: EdgeInferred = serde_json::from_slice(pre37).unwrap();
        assert_eq!(
            edge.caller, None,
            "a pre-37 reference event (no caller key) folds as caller-less"
        );
        // The pre-existing fields still deserialize unchanged (the new optional field is additive).
        assert_eq!(edge.name, "G");
        assert!(!edge.fresh);
        // Spec 86 criterion 2's two new fields are ALSO additive: a pre-86 log (no `line`/`is_test`
        // key either) folds as a non-evidence reference at line 0, never erroring or panicking.
        assert_eq!(edge.line, 0);
        assert!(!edge.is_test);
    }
}

/// Spec 101: the fact a re-asserting recording asserts, keyed as the fold keys it.
#[cfg(test)]
mod asserted_fact_tests {
    use super::{
        alias_definition, asserted_fact, TYPE_CODE_ENTITY_EXTRACTED, TYPE_DOC_CONCEPT_EXTRACTED,
        TYPE_DOC_LINK_EXTRACTED,
    };

    fn upper(name: &str) -> String {
        name.to_uppercase()
    }

    #[test]
    fn a_link_is_its_resolved_endpoints_and_relation_however_it_is_spelled() {
        let one = br#"{"from":"d.md","to":"a.rs","rel":"SPECIFIES"}"#;
        let respelled = br#"{"rel":"SPECIFIES","note":"x","to":"a.rs","from":"d.md"}"#;
        let key = asserted_fact(TYPE_DOC_LINK_EXTRACTED, one, &upper);
        assert_eq!(
            key.as_deref(),
            Some(br#"["D.MD","SPECIFIES","A.RS"]"#.as_slice()),
            "both endpoints resolve, the relation does not"
        );
        assert_eq!(
            asserted_fact(TYPE_DOC_LINK_EXTRACTED, respelled, &upper),
            key
        );
    }

    #[test]
    fn a_concept_is_its_resolved_id() {
        let concept = br#"{"kind":"design-doc","id":"d.md","title":"t"}"#;
        assert_eq!(
            asserted_fact(TYPE_DOC_CONCEPT_EXTRACTED, concept, &upper).as_deref(),
            Some(b"D.MD".as_slice())
        );
    }

    #[test]
    fn a_payload_the_fold_cannot_read_asserts_no_fact_and_another_type_is_its_bytes() {
        let link = br#"{"from":"d.md","to":"a.rs","rel":"SPECIFIES"}"#;
        assert_eq!(
            [
                asserted_fact(TYPE_DOC_LINK_EXTRACTED, br#"{"from":"d.md"}"#, &upper),
                asserted_fact(TYPE_DOC_CONCEPT_EXTRACTED, b"[]", &upper),
                asserted_fact(TYPE_CODE_ENTITY_EXTRACTED, link, &upper),
            ],
            [None, None, Some(link.to_vec())]
        );
    }

    #[test]
    fn an_alias_definition_reads_its_alias_and_canonical() {
        assert_eq!(
            [
                alias_definition(br#"{"alias":"x","canonical":"y"}"#),
                alias_definition(br#"{"alias":"x"}"#),
            ],
            [Some(("x".to_string(), "y".to_string())), None]
        );
    }
}

/// spec 92, criterion 4's fix round: [`ContextGraph::locate`]'s DEFAULT (the composed graph,
/// [`crate::composed::Composed`], is the one production implementor that overrides it) - proven
/// against a minimal double that
/// implements only the trait's REQUIRED methods, so it inherits the default rather than
/// re-declaring it.
#[cfg(test)]
mod locate_default {
    use super::{ContextGraph, Located};
    use crate::test_support::MinimalGraph;

    /// A projection with no locate support degrades HONESTLY to `Located::None` rather than
    /// erroring or panicking - the same honesty the composed graph's override promises for a
    /// genuinely unmatched query, just for every query on a projection that never indexed
    /// definitions at all.
    #[test]
    fn a_projection_with_no_override_reports_none_never_errors() {
        assert_eq!(MinimalGraph.locate("anything").unwrap(), Located::None);
    }
}

/// The one fold outcome and the report every append-then-fold surface renders from it.
#[cfg(test)]
mod fold_outcome {
    use super::{
        fold_clause, fold_loss_clause, rebuild_owed_refusal, wired, Error, Fold, FoldAccess,
        RecordFold, REBUILD_OWED,
    };
    use crate::eventstore::Event;
    use crate::test_support::MinimalFold;
    use std::sync::Mutex;

    /// A projection that refuses every fold with `graph: refused`.
    struct Refusing;

    impl RecordFold for Refusing {
        fn apply(&self, _e: &Event, _access: FoldAccess) -> Result<(), Error> {
            Err(Error("refused".to_string()))
        }
        crate::record_fold_owes_nothing!();
    }

    /// A projection recording the position of every event its default batch fold hands `apply`.
    #[derive(Default)]
    struct Recording(Mutex<Vec<u64>>);

    impl RecordFold for Recording {
        fn apply(&self, e: &Event, _access: FoldAccess) -> Result<(), Error> {
            self.0.lock().unwrap().push(e.position);
            Ok(())
        }
        crate::record_fold_owes_nothing!();
    }

    fn at(position: u64) -> Event {
        let mut e = Event::new("DecisionMade", b"{}".to_vec());
        e.position = position;
        e
    }

    #[test]
    fn no_events_are_folded_without_asking_the_graph_or_needing_one() {
        let recording = Recording::default();
        assert_eq!(
            Fold::of_batch(|| wired(Some(&recording)), &[]),
            Fold::Folded
        );
        assert_eq!(*recording.0.lock().unwrap(), Vec::<u64>::new());
        assert_eq!(Fold::of_batch(|| wired(Some(&Refusing)), &[]), Fold::Folded);
        assert_eq!(Fold::of_batch(|| wired(None), &[]), Fold::Folded);
        assert_eq!(
            Fold::of_batch(
                || -> Result<&dyn RecordFold, Error> { panic!("no events open no graph") },
                &[]
            ),
            Fold::Folded
        );
    }

    #[test]
    fn a_batch_with_no_graph_wired_is_not_folded_and_says_so() {
        assert_eq!(
            Fold::of_batch(|| wired(None), &[at(1)]),
            Fold::NotFolded("graph: no context graph is wired".to_string())
        );
    }

    #[test]
    fn a_batch_folds_every_event_in_order_or_reports_the_graphs_refusal() {
        let recording = Recording::default();
        assert_eq!(
            Fold::of_batch(|| wired(Some(&recording)), &[at(3), at(5)]),
            Fold::Folded
        );
        assert_eq!(*recording.0.lock().unwrap(), vec![3, 5]);
        assert_eq!(
            Fold::of_batch(|| wired(Some(&Refusing)), &[at(1)]),
            Fold::NotFolded("graph: refused".to_string())
        );
    }

    #[test]
    fn one_event_folds_or_reports_why_the_graph_could_not_be_had_or_refused() {
        let folded: Result<&dyn RecordFold, Error> = Ok(&MinimalFold);
        assert_eq!(Fold::of(folded, &at(1)), Fold::Folded);
        let refusing: Result<&dyn RecordFold, Error> = Ok(&Refusing);
        assert_eq!(
            Fold::of(refusing, &at(1)),
            Fold::NotFolded("graph: refused".to_string())
        );
        let unopened: Result<&dyn RecordFold, Error> = Err(Error("unopenable".to_string()));
        assert_eq!(
            Fold::of(unopened, &at(1)),
            Fold::NotFolded("graph: unopenable".to_string())
        );
    }

    /// An emit's line claims the fold only when it happened; a line that already names the graph
    /// adds nothing for a fold; both say why for a lost one.
    #[test]
    fn a_report_line_claims_a_fold_only_when_it_happened_and_otherwise_says_why() {
        let lost = Fold::NotFolded("graph: locked".to_string());
        assert_eq!(
            [fold_clause(&Fold::Folded), fold_loss_clause(&Fold::Folded)],
            [
                " and folded it into the context graph".to_string(),
                String::new()
            ]
        );
        let said = "; not folded into the context graph: graph: locked";
        assert_eq!([fold_clause(&lost), fold_loss_clause(&lost)], [said, said]);
    }

    #[test]
    fn the_owed_refusal_names_the_refusing_command_before_the_one_spelling() {
        assert_eq!(
            rebuild_owed_refusal("step"),
            format!("step: {REBUILD_OWED}")
        );
    }
}

/// Gap 104: the neighborhood `rigger graph --around` and the `rigger_graph` tool's `around` serve
/// carries the seed's callers resolved across files, not only the undirected subgraph (which never
/// reaches a caller in another file: that caller's `CALLS` edge lands on a placeholder in its own
/// file's namespace).
#[cfg(test)]
mod around_neighborhood {
    use super::*;
    use crate::test_support::{edge, plain as node};
    use std::sync::Mutex;

    /// A projection whose subgraph is the seed and its file, and whose `Up` walk finds one caller
    /// in another file; it records every `calls` request.
    struct CallerProjection {
        requests: Mutex<Vec<(Direction, i64, String)>>,
    }

    impl ContextGraph for CallerProjection {
        crate::context_graph_holds_no_tree!();
        fn nodes_of_kind(&self, _kind: &str) -> Result<Vec<Node>, Error> {
            Ok(Vec::new())
        }
        fn subgraph(&self, _seed: &[String], _depth: i64) -> Result<Graph, Error> {
            Ok(Graph {
                nodes: vec![
                    node("s.rs", KIND_FILE),
                    node("s.rs::open", KIND_CODE_ENTITY),
                ],
                edges: vec![edge("s.rs", "s.rs::open", REL_CONTAINS, TIER_EXTRACTED)],
            })
        }
        fn calls(
            &self,
            _seed: &[String],
            direction: Direction,
            depth: i64,
            tier_floor: &str,
        ) -> Result<CallGraph, Error> {
            self.requests
                .lock()
                .unwrap()
                .push((direction, depth, tier_floor.to_string()));
            let seed = CallNode {
                node: node("s.rs::open", KIND_CODE_ENTITY),
                layer: 0,
                frontier: None,
            };
            let caller = CallNode {
                node: node("c.rs::run", KIND_CODE_ENTITY),
                layer: 1,
                frontier: None,
            };
            Ok(CallGraph {
                nodes: vec![seed, caller],
                edges: vec![CallEdge {
                    edge: edge("c.rs::run", "s.rs::open", REL_CALLS, TIER_EXTRACTED),
                    back: false,
                }],
                referenced_not_called: Vec::new(),
            })
        }
        fn resolve(&self, _mention: &str) -> Result<Option<String>, Error> {
            Ok(None)
        }
    }

    #[test]
    fn around_carries_the_cross_file_callers_beside_the_subgraph() {
        let p = CallerProjection {
            requests: Mutex::new(Vec::new()),
        };
        let g = around(&p, &["s.rs::open".to_string()], 2).unwrap().graph;
        let ids: Vec<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, vec!["s.rs", "s.rs::open", "c.rs::run"], "got {ids:?}");
        assert!(
            g.edges
                .iter()
                .any(|e| e.from == "c.rs::run" && e.to == "s.rs::open" && e.rel == REL_CALLS),
            "the caller's CALLS edge rides the neighborhood; got {:?}",
            g.edges
        );
        assert_eq!(g.edges.len(), 2, "no edge is duplicated; got {:?}", g.edges);
        assert_eq!(
            *p.requests.lock().unwrap(),
            vec![(Direction::Up, 2, TIER_INFERRED.to_string())],
            "the callers walk runs up to the neighborhood's depth at the resolvable tier floor"
        );
    }
}

/// Spec 152: what [`around_answer`] answers for a term, the one rule both around surfaces render.
#[cfg(test)]
mod around_answers {
    use super::*;
    use crate::test_support::plain as node;
    use std::sync::Mutex;

    /// A graph whose terms reach each arm: `open` locates one site with an unresolved leaf,
    /// `dup` two candidates, `lalias` and `alias` are aliases of `loose`, which locates nothing,
    /// and of `x.rs::gone`, which locates one site; only `s.rs::open` and `loose` walk to a node.
    /// It records every walk it is asked for.
    struct SeedGraph {
        walks: Mutex<Vec<(String, i64)>>,
    }

    impl ContextGraph for SeedGraph {
        crate::context_graph_holds_no_tree!();
        fn nodes_of_kind(&self, _kind: &str) -> Result<Vec<Node>, Error> {
            Ok(Vec::new())
        }
        fn resolve(&self, mention: &str) -> Result<Option<String>, Error> {
            let canonical = match mention {
                "alias" => Some("x.rs::gone"),
                "lalias" => Some("loose"),
                _ => None,
            };
            Ok(canonical.map(str::to_string))
        }
        fn locate(&self, entity: &str) -> Result<Located, Error> {
            let site = |id: &str, unresolved: &[&str]| {
                Located::One(EntitySite {
                    unresolved: unresolved.iter().map(|leaf| leaf.to_string()).collect(),
                    ..entity_site(&node(id, KIND_CODE_ENTITY), 0)
                })
            };
            Ok(match entity {
                "open" => site("s.rs::open", &["helper"]),
                "x.rs::gone" => site("x.rs::gone", &[]),
                "dup" => Located::Many(
                    (["a.rs", "b.rs"].into_iter())
                        .map(|file| Candidate {
                            id: format!("{file}::dup"),
                            file: file.to_string(),
                        })
                        .collect(),
                ),
                _ => Located::None,
            })
        }
        fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, Error> {
            let seed = seed.join(",");
            let held: &[&str] = match seed.as_str() {
                "s.rs::open" => &["s.rs", "s.rs::open"],
                "loose" => &["loose"],
                _ => &[],
            };
            self.walks.lock().unwrap().push((seed, depth));
            Ok(Graph {
                nodes: (held.iter()).map(|id| node(id, KIND_CODE_ENTITY)).collect(),
                edges: Vec::new(),
            })
        }
        fn hidden_tests_named(&self, name: &str) -> Result<Vec<Node>, Error> {
            let held: &[&str] = match name {
                "gone" => &["x.rs::tests::gone"],
                "dup" => &["t.rs::dup"],
                "nothing" => &["t.rs::nothing"],
                _ => &[],
            };
            Ok((held.iter()).map(|id| node(id, KIND_CODE_ENTITY)).collect())
        }
        fn hidden_provers(&self, ids: &[String]) -> Result<Vec<String>, Error> {
            Ok((ids.iter())
                .filter_map(|id| match id.as_str() {
                    "s.rs::open" => Some("t.rs::proves_open".to_string()),
                    "x.rs::gone" => Some("t.rs::proves_gone".to_string()),
                    _ => None,
                })
                .collect())
        }
    }

    /// `answer` as one line: its arm and every value it carries.
    fn seen(answer: &AroundAnswer) -> String {
        match answer {
            AroundAnswer::Candidates {
                candidates,
                tests_hidden,
            } => {
                let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
                format!("candidates {ids:?}, {tests_hidden} hidden")
            }
            AroundAnswer::NotFound { tests_hidden } => format!("not found, {tests_hidden} hidden"),
            AroundAnswer::Walked {
                seed,
                unresolved,
                around,
            } => {
                let ids: Vec<&str> = (around.graph.nodes.iter()).map(|n| n.id.as_str()).collect();
                let hidden = around.tests_hidden;
                format!("walked {seed} {unresolved:?}: {ids:?}, {hidden} hidden")
            }
        }
    }

    /// ONE walks the site's id with its unresolved leaves, NONE the resolved term, MANY walks
    /// nothing and answers the candidates, and a walk that holds no node answers not-found; the
    /// candidates and not-found count the hidden tests of the resolved term, not of the term as
    /// typed (`alias` as typed names none and the site `x.rs::gone` names one).
    #[test]
    fn around_answer_walks_what_locate_seed_finds_else_answers_what_show_answers() {
        let rows: [(&str, &[&str], &str); 5] = [
            (
                "open",
                &["s.rs::open"],
                r#"walked s.rs::open ["helper"]: ["s.rs", "s.rs::open"], 1 hidden"#,
            ),
            (
                "lalias",
                &["loose"],
                r#"walked loose []: ["loose"], 0 hidden"#,
            ),
            (
                "dup",
                &[],
                r#"candidates ["a.rs::dup", "b.rs::dup"], 1 hidden"#,
            ),
            ("alias", &["x.rs::gone"], "not found, 2 hidden"),
            ("nothing", &["nothing"], "not found, 1 hidden"),
        ];
        for (term, walked, answered) in rows {
            let graph = SeedGraph {
                walks: Mutex::new(Vec::new()),
            };
            let answer = around_answer(&graph, term, 3).unwrap();
            let walks: Vec<(String, i64)> = (walked.iter()).map(|s| (s.to_string(), 3)).collect();
            assert_eq!(
                (seen(&answer), graph.walks.into_inner().unwrap()),
                (answered.to_string(), walks),
                "{term}: the answer and the walks it asked for"
            );
        }
    }
}

/// Spec 119, SHOW IS ONE RENDERER: the one rule set [`entity_site`] applies to a node and the one
/// ordered closed entry list [`site_fields`] gives every show surface, the MCP `around` dropping its
/// `summary` after.
#[cfg(test)]
mod site_renderer {
    use super::*;
    use crate::test_support::{node_with_attrs, plain};
    use serde_json::json;

    /// A node's site takes its file from the kind table, its `line` attr parsed (`0` when absent
    /// or unparseable), its `kind` attr when non-empty (the graph kind for an empty or absent
    /// one), the degree it is handed and its attrs whole, an attr outside the printed list
    /// (`proven_by`) included.
    #[test]
    fn entity_site_applies_the_file_line_and_kind_rules_to_a_node() {
        let all = node_with_attrs(
            "Makefile::all",
            KIND_CODE_ENTITY,
            &[
                ("name", "all"),
                ("kind", CODE_KIND_FUNCTION),
                ("line", "12"),
                ("proven_by", "1"),
            ],
        );
        assert_eq!(
            entity_site(&all, 3),
            EntitySite {
                id: "Makefile::all".to_string(),
                kind: CODE_KIND_FUNCTION.to_string(),
                file: Some("Makefile".to_string()),
                line: 12,
                degree: 3,
                attrs: all.attrs.clone(),
                unresolved: vec![],
                doc_comment: None,
                referrers: vec![],
            },
            "an extensionless file's definition names its file and keeps every attr"
        );
        let site = |node: &Node| {
            let s = entity_site(node, 0);
            (s.kind, s.file, s.line)
        };
        let named = |file: Option<&str>| file.map(str::to_string);
        assert_eq!(
            [
                node_with_attrs(
                    "src/a.rs::blank",
                    KIND_CODE_ENTITY,
                    &[("kind", ""), ("line", "x")]
                ),
                plain("src/a.rs::bare", KIND_CODE_ENTITY),
                node_with_attrs("f-1", KIND_FINDING, &[("line", "4")]),
                plain("docs/x.md#sec", KIND_DESIGN_DOC),
                plain("docs/decisions/one.md", KIND_ARCH_DECISION),
            ]
            .iter()
            .map(site)
            .collect::<Vec<_>>(),
            [
                (KIND_CODE_ENTITY.to_string(), named(Some("src/a.rs")), 0),
                (KIND_CODE_ENTITY.to_string(), named(Some("src/a.rs")), 0),
                (KIND_FINDING.to_string(), None, 4),
                (KIND_DESIGN_DOC.to_string(), named(Some("docs/x.md")), 0),
                (
                    KIND_ARCH_DECISION.to_string(),
                    named(Some("docs/decisions/one.md")),
                    0
                ),
            ],
            "an empty or absent kind attr gives the graph kind, an unparseable or absent line 0, \
             and a finding no file"
        );
    }

    /// Every entry of the closed list, in its order whatever order the attrs hold them: `file`,
    /// `line` and `degree` as JSON numbers, a value holding a newline verbatim, and an attr
    /// outside the list given nothing.
    #[test]
    fn site_fields_gives_the_closed_list_in_order_with_line_and_degree_as_numbers() {
        let node = node_with_attrs(
            "a.rs::f",
            KIND_CODE_ENTITY,
            &[
                ("partial", "true"),
                ("question", "q"),
                ("summary", "s"),
                ("unit", "u7"),
                ("by", "lens"),
                ("doc", "first\nsecond"),
                ("title", "t"),
                ("lang", "rust"),
                ("name", "f"),
                ("kind", CODE_KIND_FUNCTION),
                ("line", "7"),
                ("proven_by", "1"),
            ],
        );
        assert_eq!(
            site_fields(&entity_site(&node, 2)),
            [
                ("file", json!("a.rs")),
                ("line", json!(7)),
                ("kind", json!(CODE_KIND_FUNCTION)),
                ("degree", json!(2)),
                ("name", json!("f")),
                ("lang", json!("rust")),
                ("title", json!("t")),
                ("doc", json!("first\nsecond")),
                ("by", json!("lens")),
                ("unit", json!("u7")),
                ("summary", json!("s")),
                ("question", json!("q")),
                ("partial", json!("true")),
            ]
        );
    }

    /// Spec 117, READERS: a site's unresolved leaves give the entry `unresolved` after
    /// `partial`, joined by [`LIST_SEP`].
    #[test]
    fn site_fields_gives_the_unresolved_leaves_after_partial_joined_by_the_list_separator() {
        let file = node_with_attrs("src/lister.rs", KIND_FILE, &[("partial", "true")]);
        let mut site = entity_site(&file, 2);
        site.unresolved = vec!["Quill".to_string(), "Rook".to_string()];
        assert_eq!(
            site_fields(&site)[4..],
            [
                ("partial", json!("true")),
                ("unresolved", json!("Quill, Rook")),
            ]
        );
    }

    /// Spec 117, READERS: a site's doc gives the entry `doc_comment` after `partial` and before
    /// `unresolved`, verbatim. After `unresolved`, its referrers give one `referenced by <label>`
    /// entry per label holding any, in the label table's order whatever order they come in. Each
    /// entry lists its sites in their order, joined by [`LIST_SEP`], each as `<file>:<line> <id>
    /// (<kind>)`, the `:<line>` left out at line 0, and marked ` [test]` for a test referrer and
    /// ` ?` for an ambiguous one. It holds at most 50 sites, then `(+N more)` for the rest. An
    /// absent or empty doc, and a label with no referrer, give no entry.
    #[test]
    fn site_fields_gives_the_doc_before_unresolved_and_each_labels_referrers_after_it() {
        let referrer = |label: &'static str, line: u32, test: bool, ambiguous: bool| Referrer {
            site: format!("src/r.rs::f{line}"),
            kind: CODE_KIND_FUNCTION.to_string(),
            label,
            line,
            test,
            ambiguous,
        };
        let reading = |count: u32| -> Vec<Referrer> {
            (1..=count)
                .map(|line| referrer("reads", line, false, false))
                .collect()
        };
        let listed = |count: u32| -> String {
            (1..=count)
                .map(|line| format!("src/r.rs:{line} src/r.rs::f{line} (function)"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let partial = ("partial", json!("true"));
        let unresolved = ("unresolved", json!("Quill"));
        let reads = |text: String| ("referenced by reads", json!(text));
        // (case, the doc, the referrers, the entries from `partial` on)
        let cases = vec![
            (
                "no doc and no referrer",
                None,
                vec![],
                vec![partial.clone(), unresolved.clone()],
            ),
            (
                "an empty doc",
                Some(""),
                vec![],
                vec![partial.clone(), unresolved.clone()],
            ),
            (
                "a doc",
                Some("first\nsecond"),
                vec![],
                vec![
                    partial.clone(),
                    ("doc_comment", json!("first\nsecond")),
                    unresolved.clone(),
                ],
            ),
            (
                "labels in the table's order, sites in theirs",
                None,
                vec![
                    referrer("reads", 4, false, false),
                    referrer("called by", 9, false, false),
                    referrer("reads", 2, false, false),
                ],
                vec![
                    partial.clone(),
                    unresolved.clone(),
                    (
                        "referenced by called by",
                        json!("src/r.rs:9 src/r.rs::f9 (function)"),
                    ),
                    reads(
                        "src/r.rs:4 src/r.rs::f4 (function), src/r.rs:2 src/r.rs::f2 (function)"
                            .to_string(),
                    ),
                ],
            ),
            (
                "a test, an ambiguous, and a test ambiguous referrer",
                None,
                vec![
                    referrer("reads", 1, true, false),
                    referrer("reads", 2, false, true),
                    referrer("reads", 3, true, true),
                ],
                vec![
                    partial.clone(),
                    unresolved.clone(),
                    reads(
                        "src/r.rs:1 src/r.rs::f1 (function) [test], \
                         src/r.rs:2 src/r.rs::f2 (function) ?, \
                         src/r.rs:3 src/r.rs::f3 (function) [test] ?"
                            .to_string(),
                    ),
                ],
            ),
            (
                "a referrer at line 0",
                None,
                vec![referrer("reads", 0, false, false)],
                vec![
                    partial.clone(),
                    unresolved.clone(),
                    reads("src/r.rs src/r.rs::f0 (function)".to_string()),
                ],
            ),
            (
                "49 sites",
                None,
                reading(49),
                vec![partial.clone(), unresolved.clone(), reads(listed(49))],
            ),
            (
                "50 sites",
                None,
                reading(50),
                vec![partial.clone(), unresolved.clone(), reads(listed(50))],
            ),
            (
                "51 sites",
                None,
                reading(51),
                vec![
                    partial.clone(),
                    unresolved.clone(),
                    reads(format!("{} (+1 more)", listed(50))),
                ],
            ),
            (
                "53 sites",
                None,
                reading(53),
                vec![
                    partial.clone(),
                    unresolved.clone(),
                    reads(format!("{} (+3 more)", listed(50))),
                ],
            ),
        ];
        let file = node_with_attrs("src/lister.rs", KIND_FILE, &[("partial", "true")]);
        for (case, doc, referrers, from_partial) in cases {
            let mut site = entity_site(&file, 2);
            site.unresolved = vec!["Quill".to_string()];
            site.doc_comment = doc.map(str::to_string);
            site.referrers = referrers;
            assert_eq!(&site_fields(&site)[4..], from_partial.as_slice(), "{case}");
        }
    }

    /// A node with no file gives neither a `file` nor a `line` entry whatever its `line` attr, an
    /// empty attr gives no entry, and a node with a file but no line gives line 0.
    #[test]
    fn site_fields_gives_no_line_without_a_file_and_no_entry_for_an_empty_value() {
        let finding = node_with_attrs(
            "f-1",
            KIND_FINDING,
            &[
                ("line", "4"),
                ("by", "lens"),
                ("unit", ""),
                ("summary", "s"),
            ],
        );
        let section = node_with_attrs("docs/x.md#sec", KIND_DESIGN_DOC, &[("title", "Sec")]);
        assert_eq!(
            [
                site_fields(&entity_site(&finding, 1)),
                site_fields(&entity_site(&section, 0)),
            ],
            [
                vec![
                    ("kind", json!(KIND_FINDING)),
                    ("degree", json!(1)),
                    ("by", json!("lens")),
                    ("summary", json!("s")),
                ],
                vec![
                    ("file", json!("docs/x.md")),
                    ("line", json!(0)),
                    ("kind", json!(KIND_DESIGN_DOC)),
                    ("degree", json!(0)),
                    ("title", json!("Sec")),
                ],
            ]
        );
    }
}
