//! Periphery (API / integration / contract) tests for spec 53's CODE LENS VIEW (criterion 4): the
//! pluggable `lens=` selector on the dash's overview / drill folds. `lens=code` buckets a graph node
//! by its DERIVED coupling-community membership at a resolution grain - the SAME whole-graph
//! overview / drill folds, a different bucket key - so the middle-altitude KG view groups the graph
//! by how the code WORKS TOGETHER, not where it sits on disk. `lens=files` (and an absent / unknown
//! lens) is the byte-identical spec-42 directory/kind fold.
//!
//! Amended by spec 63 criterion 1 (CODE-LENS PURITY, the subjects-only rule): the code lens's ONLY
//! admitted subject kind is `code-entity` - no file node, and no per-kind bucket for a
//! membership-less node, ever renders here, at EITHER zoom (the folded overview or a community
//! drill). This is narrower than spec 53's original whole-graph fold, which kept a membership-less
//! node's KIND bucket so the view stayed whole-graph; spec 63 deliberately drops that for the code
//! lens specifically, since a decision / design-doc / file node is a different taxonomy's subject.
//! The FILES lens keeps the original spec-42 whole-graph fold unchanged (criterion 3's purity fix is
//! its own unit), and the spec-55 subject x lens REPROJECTION matrix (`reproject`) is a distinct
//! code path this amendment does not touch: its own nothing-dropped contract (a membership-less leaf
//! subject keeps its kind bucket) still holds, pinned by `tests/subject_lens_reprojection_contract.rs`.
//!
//! These run OUTSIDE the crate, over the library's PUBLIC surface (`rigger::dash::{Lens, from_query,
//! clustered_overview, cluster_detail, route, ...}` + the default grain), so they guard the exact
//! boundaries the inside-out unit test (`crates/rigger-servers/src/dash.rs mod tests`, which reaches the same functions via
//! `super::` and calls the folds in-process) is structurally blind to:
//!
//!  - PUBLIC REACHABILITY. The unit test proves the code-lens BEHAVIOUR but never that `Lens`, its
//!    variants, `Lens::from_query`, the changed-signature `clustered_overview` / `cluster_detail`,
//!    the default grain (`community::grain(DEFAULT_RESOLUTION)`) and `CODE_LENS_UNDERIVED` are all
//!    `pub` and reachable as `rigger::...`. If any were accidentally crate-private, only a
//!    crate-external test fails to COMPILE - the inside-out test would stay green.
//!  - THE SERVED ROUTE END-TO-END. The unit test calls `clustered_overview` / `cluster_detail`
//!    directly and NEVER through `route`'s `lens=` / `resolution=` query parsing (`from_query` wired
//!    to `query_param` + `percent_decode`). A regression that forgot to thread the lens into the
//!    DRILL, or mis-parsed `resolution=`, is invisible in-process; here it reddens, because these
//!    drive the exact body-builder `serve` ships (serve delegates to `route`).
//!  - THE SERIALIZED WIRE-SHAPE back-compat. `Cluster.label` and `ClusterOverview.empty_state` are
//!    both `#[serde(skip_serializing_if = "Option::is_none")]`, so the files overview an external JS
//!    panel reads stays BYTE-IDENTICAL (no `label`, no `empty_state` key), while the code overview
//!    gains a community `label` and a grain nothing can be computed at gains `empty_state`. The unit test asserts
//!    Rust struct equality, never the JSON keys' presence / absence.
//!
//! `dash` + `contextgraph` compile on BOTH the default and the `--no-default-features` lane (neither
//! the route nor these DTOs is feature-gated), so this guards the served contract in both lanes.

use crate::common;

use std::collections::BTreeSet;

use common::fixtures::edge;
use common::fixtures::node_with_optional_attrs;
use common::fixtures::plain;
use common::lens::{
    assert_each_spelling_of_one_reads_grain_one, assert_not_a_grain_is_said, assert_overview_folds,
    assert_underived_grain_is_the_empty_state,
};
use common::served::served;
use common::served::served_json;
use rigger::community::{grain, DEFAULT_RESOLUTION};
use rigger::contextgraph::{
    Graph, Node, KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_DECISION, KIND_DESIGN_DOC, KIND_FILE,
    REL_CALLS, REL_IN_COMMUNITY, TIER_EXTRACTED, TIER_INFERRED,
};
use rigger::dash::{
    cluster_detail, clustered_overview, Cluster, ClusterEdge, Lens, CODE_LENS_UNDERIVED,
    WHOLE_GRAPH_FILES_UNRESOLVED,
};

// The two default-grain community ids (`community/<resolution>/<n>`) the fixture derives.
const C0: &str = "community/1/0";
const C1: &str = "community/1/1";

/// The lens fixture. TWO coupling communities, each a pair of code entities in DIFFERENT directories
/// that call each other - so the code lens grouping demonstrably crosses directory lines, the whole
/// point of the lens: `community/1/0 = {foo(src/alpha), bar(src/beta)}`, `community/1/1 =
/// {baz(src/gamma), qux(src/delta)}`. Plus the two derived `KIND_COMMUNITY` super-nodes (each with a
/// deterministic `label`) and TWO membership-less non-code-entity nodes (a decision, a design-doc) -
/// spec 63 c1 EXCLUDES both from the code lens entirely (no per-kind bucket, unlike spec 53's
/// original whole-graph fold); they still exercise the FILES lens's unaffected kind-bucket fold in
/// other tests. Coupling: each community's pair calls internally (adds no cross-community weight);
/// TWO edges cross the communities (`foo->baz`, `bar->qux`), folding to one symmetric weight-2
/// super-edge. ONE graph drives every fold, exactly as the browser hits one live graph for the
/// overview and then a drill.
const FOO: &str = "src/alpha/a.rs::foo";
const BAR: &str = "src/beta/b.rs::bar";
const BAZ: &str = "src/gamma/c.rs::baz";
const QUX: &str = "src/delta/d.rs::qux";

fn lens_graph() -> Graph {
    Graph {
        nodes: vec![
            plain(FOO, KIND_CODE_ENTITY),
            plain(BAR, KIND_CODE_ENTITY),
            plain(BAZ, KIND_CODE_ENTITY),
            plain(QUX, KIND_CODE_ENTITY),
            node_with_optional_attrs(C0, KIND_COMMUNITY, &[("label", Some("foo"))]),
            node_with_optional_attrs(C1, KIND_COMMUNITY, &[("label", Some("baz"))]),
            plain("d1", KIND_DECISION),
            plain("docs/x.md", KIND_DESIGN_DOC),
        ],
        edges: vec![
            // Live memberships at grain 1 (the c3 fold's IN_COMMUNITY spokes).
            edge(FOO, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(BAR, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(BAZ, C1, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(QUX, C1, REL_IN_COMMUNITY, TIER_INFERRED),
            // Intra-community coupling (adds NO cross-community weight).
            edge(FOO, BAR, REL_CALLS, TIER_EXTRACTED),
            edge(BAZ, QUX, REL_CALLS, TIER_EXTRACTED),
            // Cross-community coupling, twice -> one symmetric weight-2 super-edge.
            edge(FOO, BAZ, REL_CALLS, TIER_EXTRACTED),
            edge(BAR, QUX, REL_CALLS, TIER_EXTRACTED),
        ],
    }
}

/// The default code lens (the grain of `DEFAULT_RESOLUTION`), reachable as a public type.
fn code_default() -> Lens {
    Lens::Code {
        resolution: grain(DEFAULT_RESOLUTION),
    }
}

/// THE PUBLIC SELECTOR PARSER (`Lens::from_query`) at the crate boundary. An external caller (the
/// route) relies on it being TOTAL and INFALLIBLE: `lens=code` selects the code fold at `resolution=`
/// (defaulting to the grain of `DEFAULT_RESOLUTION` when absent OR empty), and every other value - an
/// explicit `files`, an unknown lens, or an absent one - falls back to the byte-identical
/// `Lens::Files`, so a hostile selector can never error the route. The inside-out test asserts the
/// same table via `super::`; this pins that `Lens`, its variants, `from_query`, and the default
/// grain are all reachable as `rigger::...` - a boundary a same-crate test cannot prove.
#[test]
fn lens_from_query_is_a_public_total_selector_that_falls_back_to_files() {
    assert_eq!(
        Lens::from_query(Some("code"), None),
        code_default(),
        "lens=code with no resolution selects the code fold at the DEFAULT grain"
    );
    assert_eq!(
        Lens::from_query(Some("code"), Some("")),
        code_default(),
        "an EMPTY resolution still defaults to the default grain (never an empty-string grain)"
    );
    assert_eq!(
        Lens::from_query(Some("code"), Some("1.5")),
        Lens::Code {
            resolution: "1.5".to_string()
        },
        "an explicit resolution grain is honoured verbatim"
    );
    assert_eq!(
        Lens::from_query(Some("code"), Some("1.0")),
        code_default(),
        "a grain is the number it names: 1.0 is the default grain 1, the spelling grouping ids carry"
    );
    assert_eq!(
        Lens::from_query(None, None),
        Lens::Files,
        "an ABSENT lens is the byte-identical Files default"
    );
    assert_eq!(
        Lens::from_query(Some("files"), None),
        Lens::Files,
        "an explicit lens=files is the Files default"
    );
    assert_eq!(
        Lens::from_query(Some("bogus"), Some("9")),
        Lens::Files,
        "an UNKNOWN lens falls back to Files (a hostile selector never errors), ignoring resolution"
    );
}

rigger::test_cases! {
    /// THE CODE-LENS OVERVIEW over the public crate boundary: `clustered_overview(graph, &Lens::Code)`
    /// buckets every membership-carrying CODE-ENTITY node by its coupling COMMUNITY - a subsystem grouped
    /// ACROSS directory lines - sizing each community super-node by MEMBER count, colouring it by its
    /// dominant member kind, and labelling it with the community node's deterministic `label`; only edges
    /// that CROSS two communities weight the symmetric super-edge (intra-community coupling and the
    /// membership spokes to the excluded super-node add none). Spec 63 criterion 1 (CODE-LENS PURITY,
    /// the subjects-only rule): the two membership-less non-code-entity nodes (a decision, a design-doc)
    /// carry NO cluster at all here - not even their own kind bucket - so the payload never surfaces a
    /// storage schema name as a cluster key or label. Every value is bound to the fixture so a renamed
    /// field or a mis-fold reddens here, not just in-process.
    code_lens_overview_buckets_code_entities_by_community_and_excludes_every_other_kind:
        assert_overview_folds(
            &lens_graph(),
            &code_default(),
            8,
            vec![
                // Each community: sized by MEMBER count (2, the excluded super-node never inflates
                // it), coloured by dominant member kind, labelled by the community node's
                // deterministic label.
                Cluster {
                    key: C0.to_string(),
                    count: 2,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: Some("foo".to_string()),
                tests: 0,
},
                Cluster {
                    key: C1.to_string(),
                    count: 2,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: Some("baz".to_string()),
                tests: 0,
},
                // NO cluster for the membership-less decision / design-doc nodes (spec 63 c1): the
                // code lens admits ONLY code-entity subjects, so they carry no bucket of any kind.
            ],
            vec![ClusterEdge {
                from: C0.to_string(),
                to: C1.to_string(),
                weight: 2,
            }],
            &[KIND_DECISION, KIND_DESIGN_DOC],
        );
}

/// THE CODE-LENS DRILL over the public boundary: `cluster_detail(graph, community_key, &Lens::Code)`
/// yields EXACTLY that community's member nodes and the coupling edges AMONG them. The excluded
/// super-node is not a member; a membership spoke to it is not an intra-community edge; and a
/// cross-community edge to a non-member is not among them - so none of the three render.
#[test]
fn code_lens_drill_yields_exactly_the_community_members_and_their_intra_edges() {
    let drill = cluster_detail(&lens_graph(), C0, &code_default());

    assert_eq!(drill.seed, C0, "the drill echoes the drilled community key");
    assert_eq!(drill.truncated, None, "a small community renders whole");

    let members: BTreeSet<&str> = drill.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(
        members,
        [FOO, BAR].into_iter().collect::<BTreeSet<&str>>(),
        "the community drills to exactly its member code entities: {drill:?}"
    );
    assert_eq!(
        drill.edges.len(),
        1,
        "only the intra-community coupling edge (foo->bar) renders; the membership spoke and the cross-community edge do not: {drill:?}"
    );
    assert!(
        drill.edges.iter().all(|e| e.rel == REL_CALLS
            && members.contains(e.from.as_str())
            && members.contains(e.to.as_str())),
        "every drill edge is intra-community coupling between two members: {drill:?}"
    );
    assert!(
        drill.nodes.iter().all(|n| n.kind == KIND_CODE_ENTITY),
        "spec 63 c1: every drilled node carries kind == code-entity, the lens's one subject taxonomy: {drill:?}"
    );
}

/// Spec 63 CRITERION 1 (CODE-LENS PURITY, the subjects-only rule): even a `KIND_FILE` node that
/// carries a LIVE community membership (a file can join a coupling community alongside the code
/// entities it defines, spec 53) must never render as a code-lens NODE - at the folded overview zoom
/// (it must not inflate the community's member count or become its dominant kind) nor at the drill
/// zoom (it must not appear among the community's rendered members). "No file nodes... at any zoom"
/// is a stronger claim than "no per-kind bucket": a file that already has a derived membership would
/// otherwise slip past a kind-only filter and fold as an ordinary community member.
#[test]
fn code_lens_excludes_a_file_node_even_when_it_carries_a_live_community_membership() {
    const FILE_MEMBER: &str = "src/alpha/mod.rs";
    let mut file_node = Node {
        id: FILE_MEMBER.to_string(),
        kind: KIND_FILE.to_string(),
        attrs: Default::default(),
    };
    file_node
        .attrs
        .insert("name".to_string(), FILE_MEMBER.to_string());
    let graph = Graph {
        nodes: vec![
            plain(FOO, KIND_CODE_ENTITY),
            plain(BAR, KIND_CODE_ENTITY),
            node_with_optional_attrs(C0, KIND_COMMUNITY, &[("label", Some("foo"))]),
            file_node,
        ],
        edges: vec![
            edge(FOO, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(BAR, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            // The FILE joins the SAME community as its two entities (spec 53: IN_COMMUNITY is not
            // restricted to code entities).
            edge(FILE_MEMBER, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(FOO, BAR, REL_CALLS, TIER_EXTRACTED),
        ],
    };

    let overview = clustered_overview(&graph, &code_default());
    assert_eq!(
        overview.clusters,
        vec![Cluster {
            key: C0.to_string(),
            count: 2,
            kind: KIND_CODE_ENTITY.to_string(),
            label: Some("foo".to_string()),
            tests: 0,
        }],
        "the community's member count stays 2 (foo, bar) - the file member never inflates it, and \
         no separate file cluster ever appears: {overview:?}"
    );

    let drill = cluster_detail(&graph, C0, &code_default());
    let members: BTreeSet<&str> = drill.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(
        members,
        [FOO, BAR].into_iter().collect::<BTreeSet<&str>>(),
        "the file node never appears among the drilled community members: {drill:?}"
    );
    assert!(
        !members.contains(FILE_MEMBER),
        "explicitly: the file node id is absent from the code-lens drill: {drill:?}"
    );
    assert!(
        drill.nodes.iter().all(|n| n.kind == KIND_CODE_ENTITY),
        "every drilled node is a code entity - no file node, at this or any other zoom: {drill:?}"
    );
}

/// Spec 63 CRITERION 1 (CODE-LENS PURITY, the subjects-only rule): a code-entity node with NO live
/// community membership must carry NO bucket at all under the code lens - not even its own
/// `code-entity` KIND bucket. This is the EXACT regression the spec's own motivating bug names (a
/// `code-entity (4280)` hub sibling to the `file`/`decision`/`design-doc` buckets): before this
/// criterion, every membership-less node - a stray code entity included - kept its KIND bucket so the
/// view stayed whole-graph, and a large corpus with many unattached entities folded them ALL into one
/// giant `code-entity` hub node. `whole_graph_lens_key` special-cases `Lens::Code` before falling
/// back to the shared `Buckets::key` precisely so a membership-less code entity loses its kind
/// fallback along with every other kind - proving that here (not just for a file / decision / design-
/// doc) closes the boundary the doc comment claims but no other test exercises.
#[test]
fn code_lens_excludes_a_membership_less_code_entity_entirely() {
    const LONER: &str = "src/loner/z.rs::orphan";
    let graph = Graph {
        nodes: vec![
            plain(FOO, KIND_CODE_ENTITY),
            plain(BAR, KIND_CODE_ENTITY),
            node_with_optional_attrs(C0, KIND_COMMUNITY, &[("label", Some("foo"))]),
            plain(LONER, KIND_CODE_ENTITY),
        ],
        edges: vec![
            edge(FOO, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(BAR, C0, REL_IN_COMMUNITY, TIER_INFERRED),
            edge(FOO, BAR, REL_CALLS, TIER_EXTRACTED),
            // LONER has no IN_COMMUNITY edge at all - it never joined any community.
        ],
    };

    let overview = clustered_overview(&graph, &code_default());
    assert_eq!(
        overview.total, 4,
        "total still counts the loner node, even though it folds into nothing"
    );
    assert_eq!(
        overview.clusters,
        vec![Cluster {
            key: C0.to_string(),
            count: 2,
            kind: KIND_CODE_ENTITY.to_string(),
            label: Some("foo".to_string()),
        tests: 0,
}],
        "the loner never spawns its own code-entity KIND bucket, and never inflates community/1/0's \
         member count either - the ONLY cluster is the real community: {overview:?}"
    );
    assert!(
        overview.clusters.iter().all(|c| c.key != KIND_CODE_ENTITY),
        "no code-entity KIND bucket - the exact 'code-entity (N) hub' regression this criterion \
         fixes - ever appears as a cluster key: {overview:?}"
    );

    let drill = cluster_detail(&graph, C0, &code_default());
    let members: BTreeSet<&str> = drill.nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(
        !members.contains(LONER),
        "the loner belongs to no community, so it never appears in a drill: {drill:?}"
    );
    assert_eq!(
        members,
        [FOO, BAR].into_iter().collect::<BTreeSet<&str>>(),
        "community/1/0 drills to exactly its two real members: {drill:?}"
    );
}

rigger::test_cases! {
    /// THE UNDERIVED-GRAIN empty state over the public boundary: a code lens at a resolution grain with
    /// NO derived assignments returns the documented `CODE_LENS_UNDERIVED` prompt - never an error and
    /// never a bare kind-bucket view - while `total` still reports the whole graph size.
    code_lens_at_an_underived_grain_carries_the_documented_empty_state_not_an_error:
        assert_underived_grain_is_the_empty_state(
            &lens_graph(),
            &Lens::Code {
                resolution: "2".to_string(),
            },
            "2",
            8,
            CODE_LENS_UNDERIVED,
        );
}

/// Spec 63 CRITERION 1, round 4: the SAME empty state above must ALSO carry when the grain is NOT
/// underived (a live community membership genuinely exists) but EVERY node carrying one is
/// purity-excluded (a non-code-entity, zero code entities anywhere in the graph). `Buckets::underived`
/// only asks whether ANY membership exists at all, so it reads `false` here; `whole_graph_lens_key`
/// then drops the sole member with no kind-bucket fallback, leaving the fold NOTHING to cluster. A bare
/// `empty_state: None` in that case would render a totally blank, unexplained canvas - directly
/// contradicting specs/63's own Notes/Degrade clause ("a lens whose grain the projection lacks...
/// renders a labeled empty state... never a blank canvas"). This is the whole-graph overview's sibling
/// of the already-fixed `reproject_derived` blanked-cell regression, at the OTHER call site.
#[test]
fn code_lens_overview_carries_the_empty_state_when_only_a_non_code_entity_carries_membership() {
    const FILE_MEMBER: &str = "src/alpha/mod.rs";
    let mut file_node = Node {
        id: FILE_MEMBER.to_string(),
        kind: KIND_FILE.to_string(),
        attrs: Default::default(),
    };
    file_node
        .attrs
        .insert("name".to_string(), FILE_MEMBER.to_string());
    let graph = Graph {
        nodes: vec![
            node_with_optional_attrs(C0, KIND_COMMUNITY, &[("label", Some("foo"))]),
            file_node,
        ],
        edges: vec![
            // The ONLY live community membership in the whole graph belongs to a file, not a code
            // entity - `Buckets::underived` (kind-blind) reads `false` even though the code lens's own
            // purity gate admits none of it.
            edge(FILE_MEMBER, C0, REL_IN_COMMUNITY, TIER_INFERRED),
        ],
    };

    let overview = clustered_overview(&graph, &code_default());
    assert_eq!(
        overview.total, 2,
        "total still counts both nodes, even though neither folds into a cluster"
    );
    assert!(
        overview.clusters.is_empty() && overview.edges.is_empty(),
        "the file's membership is purity-excluded, so the fold yields NO clusters: {overview:?}"
    );
    assert_eq!(
        overview.empty_state.as_deref(),
        Some(CODE_LENS_UNDERIVED),
        "a blank fold still carries the documented empty-state message, never a bare None: {overview:?}"
    );
}

/// THE SERIALIZED WIRE-SHAPE back-compat the external panel reads: this pins the JSON keys'
/// presence / absence, which the struct-equality inside-out test cannot. Both `Cluster.label` and
/// `ClusterOverview.empty_state` are `skip_serializing_if = Option::is_none`, so:
///   * the FILES overview JSON carries NO `label` key on any cluster, ever (byte-identical to before
///     spec 53 on THAT axis); but it DOES carry `empty_state` here, because this fixture's every
///     code entity carries no `name` attr (they model the CODE lens's own coupling members, which the files-lens honesty gate reads as bare placeholders -
///     spec 63 c3) and no real definition exists anywhere in the graph to resolve any of them to, so
///     the files fold admits NOTHING here and [`WHOLE_GRAPH_FILES_UNRESOLVED`] fires rather than a
///     bare `None` that would misreport this non-empty graph as blank;
///   * a CODE overview's community cluster DOES carry `label`, and an UNDERIVED code overview DOES
///     carry `empty_state`.
#[test]
fn the_serialized_overview_skips_label_and_carries_the_accurate_empty_state_off_the_files_lens() {
    let graph = lens_graph();

    // --- FILES lens: no label anywhere; empty_state IS present and accurate (spec 63 c3, the fold
    // admits nothing from this fixture's bare, unresolvable code entities) ---
    let files = serde_json::to_value(clustered_overview(&graph, &Lens::Files))
        .expect("the files overview serializes to JSON");
    assert_eq!(
        files.get("empty_state").and_then(|v| v.as_str()),
        Some(WHOLE_GRAPH_FILES_UNRESOLVED),
        "a non-empty graph whose files fold admits nothing carries the accurate empty_state key on \
         the wire, never a bare-blank omission: {files}"
    );
    let files_clusters = files["clusters"]
        .as_array()
        .expect("clusters is a JSON array");
    assert!(
        files_clusters.is_empty() && files_clusters.iter().all(|c| c.get("label").is_none()),
        "NO files-lens cluster carries a label key on the wire (byte-identical back-compat): {files}"
    );

    // --- CODE lens: a community cluster carries its label; a derived overview has no empty_state ---
    let code = serde_json::to_value(clustered_overview(&graph, &code_default()))
        .expect("the code overview serializes to JSON");
    assert!(
        code.get("empty_state").is_none(),
        "a DERIVED code overview carries no empty_state key: {code}"
    );
    let community_label = code["clusters"]
        .as_array()
        .expect("clusters is a JSON array")
        .iter()
        .find(|c| c["key"] == C0)
        .and_then(|c| c.get("label"))
        .and_then(|l| l.as_str());
    assert_eq!(
        community_label,
        Some("foo"),
        "the code overview's community cluster carries its deterministic label on the wire: {code}"
    );

    // --- UNDERIVED code lens: the empty_state key IS present and carries the documented message ---
    let underived = serde_json::to_value(clustered_overview(
        &graph,
        &Lens::Code {
            resolution: "2".to_string(),
        },
    ))
    .expect("the underived overview serializes to JSON");
    assert_eq!(
        underived.get("empty_state").and_then(|v| v.as_str()),
        Some(CODE_LENS_UNDERIVED),
        "an underived code overview carries the empty_state message key on the wire: {underived}"
    );
}

/// THE SERVED `/api/graph` ROUTE threads the `lens=` / `resolution=` selector END-TO-END into BOTH
/// the overview and the drill - the integration seam the in-process folds never cover:
///   * `?lens=code` folds the overview by community, carrying the community `label`;
///   * `?lens=code&cluster=<id>` drills that community to exactly its members (the lens reaches the
///     DRILL branch too, not just the overview);
///   * `?lens=code&resolution=` (empty) defaults to the same derived grain as an explicit `1`;
///   * `?lens=code&resolution=2` over a served graph that holds no membership at grain 2 and
///     has no code view to compute one from carries the `empty_state` prompt, never an error;
///   * an absent lens, `?lens=files`, and a hostile `?lens=bogus` are ALL byte-identical (the
///     spec-42 default the browser and every spec-30/42 request already receive).
#[test]
fn the_served_graph_route_threads_the_lens_selector_into_overview_and_drill() {
    // --- CODE overview via the route: community-bucketed, labelled ---
    let code_ov = served_json(&lens_graph(), "/api/graph?lens=code&resolution=1");
    let keys: Vec<&str> = code_ov["clusters"]
        .as_array()
        .expect("clusters array")
        .iter()
        .map(|c| c["key"].as_str().expect("cluster key is a string"))
        .collect();
    assert_eq!(
        keys,
        vec![C0, C1],
        "the served code overview buckets code entities by community only - spec 63 c1 excludes the \
         membership-less decision / design-doc nodes entirely, never a kind bucket: {code_ov}"
    );
    assert_eq!(
        code_ov["clusters"][0]["label"].as_str(),
        Some("foo"),
        "the served community cluster carries its label: {code_ov}"
    );

    // An EMPTY resolution defaults to grain 1: the body is identical to the explicit-grain request.
    assert_eq!(
        served(&lens_graph(), "/api/graph?lens=code&resolution=").body,
        served(&lens_graph(), "/api/graph?lens=code&resolution=1").body,
        "an empty resolution= defaults to the same derived grain as resolution=1"
    );

    // --- CODE drill via the route: the lens reaches the cluster= branch, drilling a community ---
    let drill = served_json(&lens_graph(), "/api/graph?lens=code&cluster=community/1/0");
    assert_eq!(
        drill["seed"].as_str(),
        Some(C0),
        "the served drill echoes the community key: {drill}"
    );
    let members: BTreeSet<&str> = drill["nodes"]
        .as_array()
        .expect("drill nodes array")
        .iter()
        .map(|n| n["id"].as_str().expect("node id is a string"))
        .collect();
    assert_eq!(
        members,
        [FOO, BAR].into_iter().collect::<BTreeSet<&str>>(),
        "the served community drill yields exactly its members: {drill}"
    );

    // --- A grain nothing can be computed at (a fixed graph, no code view) via the route: the
    // empty_state prompt, never a 500 ---
    let underived = served_json(&lens_graph(), "/api/graph?lens=code&resolution=2");
    assert_eq!(
        underived["empty_state"].as_str(),
        Some(CODE_LENS_UNDERIVED),
        "the served underived grain carries the empty-state prompt: {underived}"
    );

    // --- BACK-COMPAT: absent / files / hostile lens are all the byte-identical spec-42 default ---
    let default = served(&lens_graph(), "/api/graph").body;
    assert_eq!(
        served(&lens_graph(), "/api/graph?lens=files").body,
        default,
        "an explicit lens=files is byte-identical to the lens-absent default"
    );
    assert_eq!(
        served(&lens_graph(), "/api/graph?lens=bogus").body,
        default,
        "a hostile lens=bogus falls back byte-identical to the default (never a 500)"
    );
    // The files default is genuinely NOT the code view (proves the comparison above is meaningful).
    assert_ne!(
        default,
        served(&lens_graph(), "/api/graph?lens=code&resolution=1").body,
        "the code lens actually changes the served body (the back-compat equality is not vacuous)"
    );
}

/// A `resolution=` naming grain `1` in another spelling (`1.0`, `01`, `1e0`, `+1`) reads the derived
/// grain `1`: the served code overview, the drill of a community and its re-projection are those of
/// `resolution=1`, never the underived empty state.
#[test]
fn every_spelling_of_grain_one_reads_the_derived_community_grain() {
    assert_each_spelling_of_one_reads_grain_one(&lens_graph(), "code", C0, C0);
}

/// A `resolution=` that names no grain empties the served code overview, drill and re-projection
/// with the one sentence saying so, never the underived prompt to run a command that cannot change
/// it.
#[test]
fn a_resolution_that_is_not_a_grain_is_said_to_be_none() {
    assert_not_a_grain_is_said(&lens_graph(), "code", C0, C0);
}
