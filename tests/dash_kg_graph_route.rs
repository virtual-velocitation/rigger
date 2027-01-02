//! Periphery (integration) test for the dash's graph route (spec 30, criterion c5): the read-only
//! `GET /api/graph?seed=&depth=&tier=` returns the SEEDED NEIGHBORHOOD of a node (nodes + TIER-TAGGED
//! edges) as self-contained JSON.
//!
//! This runs OUTSIDE the crate, over the library's PUBLIC surface (`rigger::dash::serve_on`), and crosses
//! the REAL loopback HTTP socket a client hits. The implementer's inside-out
//! unit tests in `dash.rs` call the pure `route`/`neighborhood` IN-PROCESS: they are structurally
//! blind to the serve path (the `route` dispatch of `GET /api/graph` and the HTTP framing the socket
//! delivers). This layer proves the SERVED route - the bytes a client receives from the public
//! `serve` entrypoint - carries the c5 seeded neighborhood end-to-end.
//!
//! The member-rule test (spec 119) reads the same `route` dispatch in-process through the shared
//! `served_json`, since what it proves is which nodes the seed and card routes answer with, the
//! socket framing being the other tests' subject.
//!
//! Criterion 6 (query-path + god-node) and criterion 7 (explain provenance) EXTEND the same served
//! route, so their periphery guards live here too, each bound to its own mechanism; the c5 tests stay
//! scoped to the neighborhood shape (nodes + tier-tagged edges).
//!
//! `dash`, `contextgraph` are compiled on BOTH the default and the `--no-default-features` lane (none
//! feature-gated), so this guards the served boundary in both lanes.

use crate::common;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crate::common::fixtures::{KIND_UNIT, REL_DECIDED};
use common::fixtures::chain_graph;
use common::fixtures::edge;
use common::fixtures::star_graph;
use common::fixtures::summarized_node as node;
use common::fixtures::{file_half, member_graph, FILE_MATE, LEAF_PLACEHOLDER, NESTED_METHOD};
use common::served::body_of;
use common::served::fetch_served;
use common::served::served_json;
use rigger::contextgraph::query::path_leaf;
use rigger::contextgraph::{
    Edge, Graph, Node, KIND_CODE_ENTITY, KIND_DECISION, KIND_FILE, REL_IN_COMMUNITY,
    REL_REFERENCES, TIER_EXTRACTED, TIER_INFERRED,
};
use rigger::dash::{self, DashInputs};
use serde_json::json;

/// The node objects of a `rigger_graph` `around` answer, sorted by id.
fn around_nodes(answer: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut nodes = answer["nodes"].as_array().expect("a node list").clone();
    nodes.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    nodes
}

/// A tier-tagged fixture neighborhood: a unit `u1`, the decision `d1` that DECIDED it (extracted),
/// and a code entity `c1` the decision REFERENCES (inferred). A depth-2 walk from `u1` reaches all
/// three; the two edges among them carry two distinct confidence tiers, so the served JSON proves
/// tier-tagged edges cross the wire.
fn fixture_graph() -> Graph {
    Graph {
        nodes: vec![
            node("u1", KIND_UNIT, ""),
            node("d1", KIND_DECISION, "the d1 decision"),
            node("c1", "code-entity", ""),
        ],
        edges: vec![
            edge("d1", "u1", REL_DECIDED, TIER_EXTRACTED),
            edge("d1", "c1", REL_REFERENCES, TIER_INFERRED),
        ],
    }
}

/// The SERVED `/api/graph` route returns the seeded neighborhood as tier-tagged JSON over the real
/// `serve` socket: a well-formed `200 application/json` whose body is the neighborhood of the seed
/// (nodes + tier-tagged edges). Guards the serve/route/framing seam the pure in-process `route` test
/// is blind to.
#[test]
fn the_served_graph_route_returns_a_tier_tagged_seeded_neighborhood() {
    let graph = fixture_graph();
    let resp = fetch_served("/api/graph?seed=u1&depth=2", &graph);

    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "GET /api/graph returns 200 over the real serve socket:\n{resp}"
    );
    assert!(
        resp.contains("application/json"),
        "the served graph route is self-contained JSON:\n{resp}"
    );

    let json: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the served /api/graph body is valid JSON");
    assert_eq!(
        json["seed"], "u1",
        "the neighborhood echoes the seed: {json}"
    );

    // The depth-2 neighborhood of `u1` reaches all three fixture nodes.
    let ids: BTreeSet<&str> = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["u1", "d1", "c1"].into_iter().collect(),
        "the served neighborhood carries the reachable nodes: {json}"
    );
    // Every node carries its own label + kind (the decision's label is its summary).
    let d1 = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "d1")
        .unwrap();
    assert_eq!(
        d1["label"], "the d1 decision",
        "a node carries its label: {json}"
    );

    // The edges cross the wire TIER-TAGGED (extracted + inferred), the c5 charter.
    let edges = json["edges"].as_array().unwrap();
    assert_eq!(
        edges.len(),
        2,
        "both in-neighborhood edges are returned: {json}"
    );
    let tiers: BTreeSet<&str> = edges.iter().map(|e| e["tier"].as_str().unwrap()).collect();
    assert_eq!(
        tiers,
        [TIER_EXTRACTED, TIER_INFERRED].into_iter().collect(),
        "each served edge is tagged with its confidence tier: {json}"
    );
    assert!(
        edges
            .iter()
            .all(|e| e["from"].is_string() && e["to"].is_string() && e["rel"].is_string()),
        "each served edge carries from/to/rel: {json}"
    );
}

/// The served `/api/graph` route's DEPTH query-param edges (spec 30 c5): `depth=` is
/// defaulted, clamped, and ECHOED on the wire. Over the real serve socket against a linear chain:
/// an omitted `depth` applies `DEFAULT_GRAPH_DEPTH` (2 hops); an over-large / hostile `depth` is
/// clamped to `MAX_GRAPH_DEPTH` (6 hops) so it can NEVER make the in-memory walk churn the whole
/// graph; a non-numeric `depth` falls back to the default (never a 500); and the response echoes the
/// EFFECTIVE depth. These are the two public depth
/// consts + the route's parse/clamp/default that the in-process route tests never exercise at the
/// wire. Expectations are hardcoded (2, 6), not read from the consts, so a change to either const
/// reddens this guard.
#[test]
fn the_served_graph_route_defaults_and_clamps_the_depth_and_echoes_it() {
    // A chain long enough to distinguish default(2), clamp(6), and beyond: n0..n8 (9 nodes), so a
    // clamp to 6 provably excludes n7/n8.
    let graph = chain_graph(9);

    let ids = |resp: &str| -> BTreeSet<String> {
        let json: serde_json::Value =
            serde_json::from_str(body_of(resp)).expect("the served body is valid JSON");
        json["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap().to_string())
            .collect()
    };
    let depth_of = |resp: &str| -> i64 {
        let json: serde_json::Value = serde_json::from_str(body_of(resp)).unwrap();
        json["depth"]
            .as_i64()
            .expect("the neighborhood echoes its depth")
    };

    // An omitted depth -> DEFAULT_GRAPH_DEPTH = 2: reaches exactly {n0,n1,n2}, echoes depth 2.
    let def = fetch_served("/api/graph?seed=n0", &graph);
    assert!(
        def.starts_with("HTTP/1.1 200 OK"),
        "the default-depth route is served 200: {def}"
    );
    assert_eq!(
        depth_of(&def),
        2,
        "an omitted depth defaults to DEFAULT_GRAPH_DEPTH: {def}"
    );
    assert_eq!(
        ids(&def),
        ["n0", "n1", "n2"].iter().map(|s| s.to_string()).collect(),
        "the default-depth neighborhood is the 2-hop reach: {def}"
    );

    // An over-large / hostile depth -> clamped to MAX_GRAPH_DEPTH = 6: reaches {n0..n6}, NEVER n7/n8,
    // and echoes the clamped 6 - the guard that a hostile `depth=` cannot churn the whole graph.
    let big = fetch_served("/api/graph?seed=n0&depth=99999", &graph);
    assert_eq!(
        depth_of(&big),
        6,
        "an over-large depth is clamped to MAX_GRAPH_DEPTH: {big}"
    );
    assert_eq!(
        ids(&big),
        (0..=6).map(|i| format!("n{i}")).collect(),
        "a hostile depth is clamped to 6 hops, never churning the whole chain: {big}"
    );

    // A non-numeric depth -> falls back to the default (never a 500).
    let bad = fetch_served("/api/graph?seed=n0&depth=notanumber", &graph);
    assert!(
        bad.starts_with("HTTP/1.1 200 OK"),
        "a non-numeric depth is a graceful 200, not a 500: {bad}"
    );
    assert_eq!(
        depth_of(&bad),
        2,
        "a non-numeric depth falls back to the default: {bad}"
    );

    // depth=0 -> the seed node alone (depth is honored down to zero).
    let zero = fetch_served("/api/graph?seed=n0&depth=0", &graph);
    assert_eq!(
        ids(&zero),
        ["n0"].iter().map(|s| s.to_string()).collect(),
        "depth=0 is the seed node alone: {zero}"
    );

    // A bare node's served label is its id (node_label's id fallback), so a reader always has a
    // handle to show even for a node with no summary / title / name.
    let json: serde_json::Value = serde_json::from_str(body_of(&def)).unwrap();
    let n1 = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "n1")
        .unwrap();
    assert_eq!(n1["label"], "n1", "a bare node's label is its id: {def}");
}

/// The served `/api/graph` percent-decodes a special-char seed that crossed the REAL socket (spec 30
/// c5 select-to-seed): a graph node id carries `#` (a rationale's `<file>#L<line>`), `::`, and `/`,
/// which the client `encodeURIComponent`s onto `?seed=`. Over the wire the request-line + query
/// parsing must preserve the escapes and the route must decode them back to the EXACT node id, or
/// selecting such a node would seed an empty neighborhood. The in-process route test decodes
/// in-memory; this proves the decode survives the HTTP framing end-to-end.
#[test]
fn the_served_graph_route_percent_decodes_a_special_char_seed_over_the_socket() {
    let raw_id = "src/conductor.rs#L19930";
    let node = |id: &str| Node {
        id: id.to_string(),
        kind: "rationale".to_string(),
        attrs: BTreeMap::new(),
    };
    let graph = Graph {
        nodes: vec![node(raw_id), node("src/conductor.rs")],
        edges: vec![Edge {
            from: raw_id.to_string(),
            to: "src/conductor.rs".to_string(),
            rel: "explains".into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        }],
    };
    // encodeURIComponent("src/conductor.rs#L19930") == "src%2Fconductor.rs%23L19930".
    let resp = fetch_served(
        "/api/graph?seed=src%2Fconductor.rs%23L19930&depth=1",
        &graph,
    );
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "the special-char seed is served 200: {resp}"
    );
    let json: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON");
    assert_eq!(
        json["seed"], raw_id,
        "the route percent-decodes the seed back to the exact id over the socket: {json}"
    );
    let ids: BTreeSet<&str> = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(raw_id) && ids.contains("src/conductor.rs"),
        "the decoded seed reaches its own node and its neighbor: {json}"
    );
}

/// The SERVED `/api/graph` route carries the c6 QUERY-PATH + GOD-NODE analysis over the real socket:
/// (a) a seeded neighborhood flags a high-degree hub as a god-node (with its in-neighborhood degree)
/// on every node, and a seed-only request omits the path; (b) a `from=&to=` request also returns the
/// shortest query-path between the two selected nodes. Guards the serve/route/framing seam the pure
/// in-process route test is blind to, and proves the c6 fields cross the wire in both feature lanes.
#[test]
fn the_served_graph_route_flags_god_nodes_and_returns_the_query_path() {
    // A hub wired to one more than the threshold's worth of spokes: strictly above the threshold, so
    // it crosses the wire flagged god. Expressed off the public const so a threshold change reddens.
    let spokes = dash::GOD_NODE_DEGREE_THRESHOLD + 1;
    let graph = star_graph("hub", spokes);
    let resp = fetch_served("/api/graph?seed=hub&depth=1", &graph);
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "the god-node neighborhood is served 200: {resp}"
    );
    let json: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON");

    let hub = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "hub")
        .unwrap();
    assert_eq!(
        hub["god"], true,
        "a high-degree hub crosses the wire flagged god: {json}"
    );
    assert_eq!(
        hub["degree"].as_u64().unwrap(),
        spokes as u64,
        "the hub's in-neighborhood degree crosses the wire: {json}"
    );
    let spoke = json["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "hub-s0")
        .unwrap();
    assert_eq!(
        spoke["god"], false,
        "a leaf spoke is not a god-node: {json}"
    );
    assert_eq!(
        spoke["degree"].as_u64().unwrap(),
        1,
        "a leaf spoke has degree 1: {json}"
    );
    // A seed-only request carries NO query path (a path is between two nodes).
    assert!(
        json.get("path").is_none(),
        "a seed-only neighborhood omits the query path: {json}"
    );

    // A from=&to= request returns the shortest query-path between the two selected nodes on the wire.
    let chain = chain_graph(5); // n0 -> n1 -> n2 -> n3 -> n4
    let resp2 = fetch_served("/api/graph?seed=n0&depth=4&from=n0&to=n3", &chain);
    assert!(
        resp2.starts_with("HTTP/1.1 200 OK"),
        "the query-path request is served 200: {resp2}"
    );
    let json2: serde_json::Value = serde_json::from_str(body_of(&resp2)).unwrap();
    let got: Vec<&str> = json2["path"]
        .as_array()
        .expect("a from+to request carries the query path over the wire")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        got,
        vec!["n0", "n1", "n2", "n3"],
        "the served route returns the shortest path between the two selected nodes: {json2}"
    );
}

/// The served `/api/graph` percent-decodes the c6 `from=`/`to=` PATH ENDPOINTS that crossed the REAL
/// socket, exactly as it does the seed (spec 30 c6). A node id carries `#` (a rationale's
/// `<file>#L<line>`) and `/`, which a client `encodeURIComponent`s onto `?from=&to=`. Over
/// the wire those escapes must survive the request-line + query parsing and the route must decode BOTH
/// endpoints back to the EXACT ids, or shift-clicking such a node would trace no path. Percent-decode
/// of `from`/`to` happens ONLY in the route arm - the unit `path`/`graph_json` tests pass plain ids and
/// are structurally blind to it - so this proves the decode end-to-end for the c6 endpoints.
#[test]
fn the_served_graph_route_percent_decodes_special_char_path_endpoints() {
    let from_id = "src/conductor.rs#L100";
    let mid_id = "mid";
    let to_id = "src/dash.rs#L200";
    let node = |id: &str| Node {
        id: id.to_string(),
        kind: "rationale".to_string(),
        attrs: BTreeMap::new(),
    };
    let edge = |from: &str, to: &str| Edge {
        from: from.to_string(),
        to: to.to_string(),
        rel: "explains".into(),
        valid_from: 0,
        valid_to: None,
        source: 0,
        tier: TIER_EXTRACTED.into(),
    };
    // A 3-node chain of special-char endpoints: from -> mid -> to, so the shortest path is all three.
    let graph = Graph {
        nodes: vec![node(from_id), node(mid_id), node(to_id)],
        edges: vec![edge(from_id, mid_id), edge(mid_id, to_id)],
    };
    // encodeURIComponent("src/conductor.rs#L100") == "src%2Fconductor.rs%23L100" (and likewise `to`).
    let resp = fetch_served(
        "/api/graph?seed=src%2Fconductor.rs%23L100&depth=2&from=src%2Fconductor.rs%23L100&to=src%2Fdash.rs%23L200",
        &graph,
    );
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "the special-char path request is served 200: {resp}"
    );
    let json: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON");
    let got: Vec<&str> = json["path"]
        .as_array()
        .expect("a from+to request with decodable endpoints carries the query path")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        got,
        vec![from_id, mid_id, to_id],
        "the route percent-decodes BOTH endpoints back to their exact ids and traces the path \
         between them over the socket: {json}"
    );
}

/// The served `/api/graph` returns the query path ONLY when BOTH endpoints are given AND a route
/// between them exists; otherwise the `path` key is OMITTED from the JSON entirely (never `[]`), so the
/// client's `g.path` is falsy (spec 30 c6). Four omission cases + one
/// control, all over the real socket: (1) `from=` alone, (2) `to=` alone, (3) both given but the target
/// is unreachable, (4) both given but an endpoint is absent - each a graceful 200 with NO path key; the
/// control (both given, reachable) DOES carry it. The `skip_serializing_if` omission is observable only
/// through serialization, so the unit `path` test (which returns a Vec) is blind to it.
#[test]
fn the_served_graph_route_omits_the_path_for_a_partial_or_unreachable_selection() {
    // A connected chain n0 -> n1 -> n2, plus an ISOLATED node with no edges: reachable within the
    // chain, never from it.
    let mut graph = chain_graph(3);
    graph.nodes.push(Node {
        id: "iso".to_string(),
        kind: KIND_UNIT.to_string(),
        attrs: BTreeMap::new(),
    });

    let has_path_key = |path: &str| -> bool {
        let resp = fetch_served(path, &graph);
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "{path} is a graceful 200: {resp}"
        );
        let json: serde_json::Value = serde_json::from_str(body_of(&resp)).unwrap();
        json.get("path").is_some()
    };

    // (1) from= alone and (2) to= alone: an incomplete two-node selection carries no path.
    assert!(
        !has_path_key("/api/graph?seed=n0&depth=4&from=n0"),
        "a from= without a to= omits the path key"
    );
    assert!(
        !has_path_key("/api/graph?seed=n0&depth=4&to=n2"),
        "a to= without a from= omits the path key"
    );
    // (3) both given, but iso is unreachable from n0: graceful-empty, path key omitted (not []).
    assert!(
        !has_path_key("/api/graph?seed=n0&depth=4&from=n0&to=iso"),
        "an unreachable target omits the path key rather than serializing []"
    );
    // (4) both given, but the target is not even a node: still a graceful 200 with no path key.
    assert!(
        !has_path_key("/api/graph?seed=n0&depth=4&from=n0&to=ghost"),
        "an absent endpoint omits the path key"
    );

    // Control: both given AND reachable -> the path IS present, so the omissions above are the
    // specific partial/unreachable behavior, not a route that never returns a path.
    let resp = fetch_served("/api/graph?seed=n0&depth=4&from=n0&to=n2", &graph);
    let json: serde_json::Value = serde_json::from_str(body_of(&resp)).unwrap();
    let got: Vec<&str> = json["path"]
        .as_array()
        .expect("a complete, reachable selection carries the path")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        got,
        vec!["n0", "n1", "n2"],
        "the control selection carries the shortest path over the wire: {json}"
    );
}

/// The SERVED `/api/graph` route carries the c7 EXPLAIN PROVENANCE of the seed node over the real
/// socket: `explain(<seed>)` returns the events/decisions that produced the selected node as the
/// source-stamped edges incident to it. Over the wire against a graph whose seed's incident edges
/// carry DISTINCT source event positions and tiers, the served body's `explain` names the seed and
/// lists those provenance edges with their `source` positions - so a reader answers explain with no
/// new route param and no second query. Guards the serve/route/framing seam the pure route test is
/// blind to, and proves the c7 explain DTO crosses the wire in both feature lanes.
#[test]
fn the_served_graph_route_carries_the_seed_nodes_explain_provenance_over_the_socket() {
    let node = |id: &str, kind: &str| Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: BTreeMap::new(),
    };
    let edge = |from: &str, to: &str, rel: &str, tier: &str, source: u64| Edge {
        from: from.to_string(),
        to: to.to_string(),
        rel: rel.to_string().into(),
        valid_from: 0,
        valid_to: None,
        source,
        tier: tier.to_string().into(),
    };
    // The seed decision `d1` DECIDED `u1` (event 7, extracted) and REFERENCES `c1` (event 9,
    // inferred): its provenance is two edges folded by two DISTINCT events at two tiers.
    let graph = Graph {
        nodes: vec![
            node("d1", KIND_DECISION),
            node("u1", KIND_UNIT),
            node("c1", "code-entity"),
        ],
        edges: vec![
            edge("d1", "u1", REL_DECIDED, TIER_EXTRACTED, 7),
            edge("d1", "c1", REL_REFERENCES, TIER_INFERRED, 9),
        ],
    };
    let resp = fetch_served("/api/graph?seed=d1&depth=2", &graph);
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "the explain request is served 200: {resp}"
    );
    let json: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON");

    assert_eq!(
        json["explain"]["node"], "d1",
        "the served response explains the seed node: {json}"
    );
    let sources: BTreeSet<u64> = json["explain"]["sources"]
        .as_array()
        .expect("the explain provenance carries its sources over the wire")
        .iter()
        .map(|s| s["source"].as_u64().unwrap())
        .collect();
    assert_eq!(
        sources,
        [7, 9].into_iter().collect(),
        "the seed's provenance carries the distinct SOURCE EVENT positions that produced it: {json}"
    );
    let tiers: BTreeSet<&str> = json["explain"]["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["tier"].as_str().unwrap())
        .collect();
    assert_eq!(
        tiers,
        [TIER_EXTRACTED, TIER_INFERRED].into_iter().collect(),
        "each provenance edge carries its confidence tier over the wire: {json}"
    );
    assert!(
        json["explain"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["rel"].is_string() && s["from"].is_string() && s["to"].is_string()),
        "each provenance edge carries its relation + endpoints: {json}"
    );
}

/// The SERVED `/api/graph` route degrades the c7 EXPLAIN provenance GRACEFULLY over the real socket,
/// pinning the two graceful-empty boundaries the present-case test above cannot see. The `explain`
/// field is `Option<Explanation>` with `skip_serializing_if = "Option::is_none"`, so its omission is
/// observable ONLY through the wire serialization - the in-process `route` unit test asserts on
/// `r.body` and is blind to the serve/framing seam. Two cases + one control, all over the socket:
/// (A) an UNKNOWN seed (not a graph node) has nothing to explain -> the `explain` key is OMITTED
/// entirely from the JSON (never `null`), so the client's `g.explain` is falsy and it shows no
/// provenance section (the graceful-empty it degrades to); (B) a seed node that EXISTS but is
/// ISOLATED (no incident edges) is present-but-empty -> `explain` IS carried, names the seed, and its
/// `sources` is `[]` (distinct from the OMITTED unknown-seed case, so the two graceful states do not
/// collapse into one); and the control (a seed with real provenance) DOES carry non-empty sources.
/// Guards the skip_serializing_if omission end-to-end over the socket in both feature lanes.
#[test]
fn the_served_graph_route_omits_explain_for_an_unknown_seed_and_is_empty_for_an_isolated_node() {
    // A connected pair `d1 -> u1` (real provenance), plus an ISOLATED node `iso` that is a graph node
    // but carries no incident edges - so `iso` explains to an EMPTY sources list, while an id that is
    // not a node at all explains to NOTHING (the key omitted).
    let graph = Graph {
        nodes: vec![
            Node {
                id: "d1".to_string(),
                kind: KIND_DECISION.to_string(),
                attrs: BTreeMap::new(),
            },
            Node {
                id: "u1".to_string(),
                kind: KIND_UNIT.to_string(),
                attrs: BTreeMap::new(),
            },
            Node {
                id: "iso".to_string(),
                kind: KIND_UNIT.to_string(),
                attrs: BTreeMap::new(),
            },
        ],
        edges: vec![Edge {
            from: "d1".to_string(),
            to: "u1".to_string(),
            rel: REL_DECIDED.into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        }],
    };

    let served_json = |path: &str| -> serde_json::Value {
        let resp = fetch_served(path, &graph);
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "{path} is a graceful 200 (never an error for an unknown/isolated seed): {resp}"
        );
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON")
    };

    // (A) An unknown seed has no node to explain: the `explain` key is OMITTED, not serialized `null`.
    let unknown = served_json("/api/graph?seed=ghost&depth=2");
    assert!(
        unknown.get("explain").is_none(),
        "an unknown seed omits the explain key over the socket (skip_serializing_if), rather than \
         serializing null: {unknown}"
    );

    // (B) An isolated node IS explained, but with an EMPTY sources list - present-but-empty, the
    // distinct graceful state from the OMITTED unknown-seed case above.
    let isolated = served_json("/api/graph?seed=iso&depth=2");
    assert_eq!(
        isolated["explain"]["node"], "iso",
        "an isolated seed still carries an explanation naming it: {isolated}"
    );
    let iso_sources = isolated["explain"]["sources"]
        .as_array()
        .expect("an isolated node's explain carries an (empty) sources array, not a missing key");
    assert!(
        iso_sources.is_empty(),
        "an isolated node's provenance is present but empty over the socket: {isolated}"
    );

    // Control: a seed with real provenance carries a NON-empty sources list, so the omission/empty
    // above are the specific graceful-empty behaviors, not a route that never carries provenance.
    let control = served_json("/api/graph?seed=d1&depth=2");
    assert!(
        !control["explain"]["sources"]
            .as_array()
            .expect("a seed with provenance carries its sources")
            .is_empty(),
        "the control seed carries non-empty provenance over the socket: {control}"
    );
}

/// A two-file + decision + community fixture the EXPLORATION route (spec 42 c4) drills, overviews,
/// and seeds over the real socket. Under the DEFAULT (Files) lens (spec 63 c3, FILES-LENS PURITY): a
/// cluster IS A FILE, not a directory - the two `src/a/mod.rs` entities merge into ONE cluster there,
/// `src/b/mod.rs::baz` is a different file and its own cluster, and the decision node carries NO
/// cluster at all (a non-code-entity never folds under this lens). The DRILL dispatch below is
/// proven over `?lens=code`, where the same two `src/a/mod.rs` entities are ADDITIONALLY wired into
/// one coupling community, a many-member drill target; the OVERVIEW and SEED dispatch stay
/// proven over the default (lens-absent) request, unaffected by the added membership edges.
fn exploration_graph() -> Graph {
    let mut graph = common::fixtures::two_module_graph();
    for member in ["src/a/mod.rs::foo", "src/a/mod.rs::bar"] {
        graph.edges.push(edge(
            member,
            "community/1/0",
            REL_IN_COMMUNITY,
            TIER_INFERRED,
        ));
    }
    graph
}

/// The SERVED `/api/graph` route is ONE endpoint with THREE views selected by parameter (spec 42
/// c4), proven over the REAL `serve` socket: `cluster=<key>` returns the cluster DRILL, an empty
/// `seed` with no `cluster` returns the clustered OVERVIEW (the default KG view), and a non-empty
/// `seed` returns the spec-30 SEEDED neighborhood unchanged. The pure in-process `route` test in
/// `dash.rs` is blind to the serve/framing seam; this proves the exploration dispatch reaches the
/// browser end-to-end and self-discriminates by JSON shape.
#[test]
fn the_served_graph_route_dispatches_the_exploration_overview_drill_and_seed() {
    let graph = exploration_graph();

    let served = |path: &str| -> serde_json::Value {
        let resp = fetch_served(path, &graph);
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "GET {path} is served 200 over the real socket:\n{resp}"
        );
        assert!(
            resp.contains("application/json"),
            "the served exploration route is self-contained JSON:\n{resp}"
        );
        serde_json::from_str(body_of(&resp)).expect("the served body is valid JSON")
    };

    // DRILL: proven over `?lens=code` (see the fixture's module doc).
    // `cluster=community%2F1%2F0` (the `/` in the key is `encodeURIComponent`d) is decoded back and
    // returns the community's members as a neighborhood echoing the cluster key as its seed.
    let drill = served("/api/graph?lens=code&cluster=community%2F1%2F0");
    assert_eq!(
        drill["seed"], "community/1/0",
        "the served drill echoes the decoded cluster key as its seed: {drill}"
    );
    let drill_ids: BTreeSet<&str> = drill["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        drill_ids,
        ["src/a/mod.rs::foo", "src/a/mod.rs::bar"]
            .into_iter()
            .collect(),
        "the served drill returns exactly the community's members: {drill}"
    );

    // OVERVIEW: the no-argument request returns the whole-graph fold (clusters + total) under the
    // DEFAULT (Files) lens, NOT a neighborhood - the route's default view. Spec 63
    // c3 purity: a cluster is a FILE (the two src/a entities merge into one), and the decision node
    // carries no cluster at all.
    let overview = served("/api/graph");
    assert_eq!(
        overview["total"], 4,
        "the served overview reports the full node total: {overview}"
    );
    assert!(
        overview["nodes"].is_null(),
        "the served overview is an overview, not a neighborhood (no nodes key): {overview}"
    );
    let keys: BTreeSet<&str> = overview["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        ["src/a/mod.rs", "src/b/mod.rs"].into_iter().collect(),
        "the served overview folds the graph into its two FILE clusters; the decision carries none: {overview}"
    );

    // SEED: a non-empty seed returns the spec-30 neighborhood unchanged - depth-1 from `d1` reaches
    // {d1, foo}, the seed is echoed, and no overview/drill key rides the body.
    let seeded = served("/api/graph?seed=d1&depth=1");
    assert_eq!(
        seeded["seed"], "d1",
        "the served seeded route echoes the seed: {seeded}"
    );
    assert!(
        seeded["clusters"].is_null() && seeded["truncated"].is_null(),
        "the served seeded neighborhood carries no overview/drill keys: {seeded}"
    );
    let seeded_ids: BTreeSet<&str> = seeded["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        seeded_ids,
        ["d1", "src/a/mod.rs::foo"].into_iter().collect(),
        "the served depth-1 neighborhood of d1 is {{d1, foo}}: {seeded}"
    );
}

/// The exploration dispatch's remaining API edges over the REAL `serve` socket (spec 42 c4). The
/// first served test pins the three normal views; this pins the two dispatch corners the route
/// alone decides, which neither the in-process `route` test nor the first served test exercises:
///
///   * PRECEDENCE - when a request carries BOTH `cluster` and a non-empty `seed`, the `cluster`
///     drill WINS and the seed is ignored. A browser never emits both, but a direct caller (curl,
///     another tool) can hit the raw route, so the endpoint must have one decided answer; this pins
///     it end-to-end so a later reorder that let `seed` win reddens here.
///   * GRACEFUL DEAD KEY - an empty `cluster=` or an unknown `cluster=<nope>` drills to an EMPTY
///     neighborhood: a 200 with zero members echoing the key, never a 500. This is the no-error
///     degradation the route promises for a dead drill key.
#[test]
fn the_served_graph_route_precedence_and_graceful_empty_cluster() {
    let graph = exploration_graph();

    let served = |path: &str| -> String {
        let resp = fetch_served(path, &graph);
        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "GET {path} is served 200 over the real socket (never a 500):\n{resp}"
        );
        assert!(
            resp.contains("application/json"),
            "the served exploration route is JSON:\n{resp}"
        );
        resp
    };

    // PRECEDENCE: `cluster=community%2F1%2F0` AND `seed=d1` are both present (over `?lens=code`, per
    // the fixture's module doc). The drill wins - the body echoes the community
    // key as its seed and carries the community's members, NOT the depth-1 seeded neighborhood of
    // `d1` (which would echo seed `d1` and carry {d1, foo}). Reordering the dispatch to check `seed`
    // before `cluster` would return the d1 neighborhood and redden both asserts.
    let resp = served("/api/graph?cluster=community%2F1%2F0&seed=d1&depth=1&lens=code");
    let drill: serde_json::Value =
        serde_json::from_str(body_of(&resp)).expect("the precedence body is valid JSON");
    assert_eq!(
        drill["seed"], "community/1/0",
        "cluster takes precedence: the body echoes the cluster key, not the seed d1: {drill}"
    );
    let drill_ids: BTreeSet<&str> = drill["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        drill_ids,
        ["src/a/mod.rs::foo", "src/a/mod.rs::bar"]
            .into_iter()
            .collect(),
        "the drill wins over the seed: exactly the community's members, not {{d1, foo}}: {drill}"
    );

    // GRACEFUL DEAD KEY: an empty `cluster=` and an unknown `cluster=nope` each drill to an EMPTY
    // neighborhood - 200, zero members, the key echoed as seed, no `clusters` overview key - never a
    // 500. The `served` closure already asserted 200/JSON; here we assert the empty-drill shape.
    for (path, key) in [
        ("/api/graph?cluster=", ""),
        ("/api/graph?cluster=nope", "nope"),
    ] {
        let resp = served(path);
        let body: serde_json::Value =
            serde_json::from_str(body_of(&resp)).expect("the graceful drill body is valid JSON");
        assert_eq!(
            body["seed"], key,
            "{path}: an empty/unknown cluster key echoes back as the drill seed: {body}"
        );
        assert!(
            body["nodes"].as_array().unwrap().is_empty(),
            "{path}: an empty/unknown cluster key drills to zero members, gracefully: {body}"
        );
        assert!(
            body["clusters"].is_null(),
            "{path}: the graceful drill is still a neighborhood, not an overview: {body}"
        );
    }
}

/// Spec 45, criterion 1 (the PROVIDER SPLIT) proven at the PUBLIC `serve` boundary over the real
/// loopback socket. `/api/graph` reads the whole graph through a SEPARATE, lazy `graph_provider`
/// that `serve` opens ONLY when a graph request arrives; every other `/api/*` path - the state
/// poll and the events feed - rides the cheap polled `provider` and must NEVER consult it, so the
/// poll no longer drags a whole-graph read. The implementer's inside-out test drives the PRIVATE
/// `handle_conn` in-process; this crosses the public `serve` entrypoint `cmd_dash` actually calls,
/// so it guards `serve`'s own wiring of the two providers into its connection loop - the seam the
/// in-process test is structurally blind to. A `serve` that forgot the graph provider, or threaded
/// the polled graph into `/api/graph`, would pass the in-process test and redden HERE.
///
/// The split is made OBSERVABLE by two graphs that SHARE a seed but diverge on its neighbor: both
/// carry `shared-seed`, but the lazy provider's neighbor is `lazy-neighbor` while the polled
/// tuple's decoy neighbor is `polled-neighbor`. A spy counts every consultation of the lazy
/// provider. After `/api/state` and `/api/events` the count is 0; a `/api/graph?seed=shared-seed`
/// request opens it EXACTLY once and the served depth-1 neighborhood carries `lazy-neighbor` and
/// NOT `polled-neighbor` - proving the route read the SEPARATE lazy provider, never the polled
/// tuple's graph. Reading the wrong provider flips BOTH neighbor asserts, so each is load-bearing.
///
/// `dash`/`contextgraph` are un-feature-gated, so this guards the served split in both lanes.
#[test]
fn the_served_graph_route_reads_the_lazy_provider_only_and_never_on_the_state_poll() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    // Two graphs sharing `shared-seed` but diverging on its depth-1 neighbor, so a served
    // neighborhood names which provider the route read.
    let build = |neighbor: &str| -> Graph {
        Graph {
            nodes: vec![
                Node {
                    id: "shared-seed".to_string(),
                    kind: KIND_UNIT.to_string(),
                    attrs: BTreeMap::new(),
                },
                Node {
                    id: neighbor.to_string(),
                    kind: KIND_UNIT.to_string(),
                    attrs: BTreeMap::new(),
                },
            ],
            edges: vec![Edge {
                from: "shared-seed".to_string(),
                to: neighbor.to_string(),
                rel: REL_REFERENCES.into(),
                valid_from: 0,
                valid_to: None,
                source: 0,
                tier: TIER_EXTRACTED.into(),
            }],
        }
    };

    // One serve instance drives THREE sequential requests, retried whole on a socket-level transient
    // - with fresh spy state per attempt so a lost attempt never leaks a count into the next try. The
    // bound listener is HANDED to `serve_on` for the same reason [`try_fetch_over`] does it: a port
    // this attempt never releases cannot be re-bound by a sibling test, so the counts read here are
    // always this attempt's own spy's.
    let attempt = || -> Option<(String, usize, String, usize, String, usize)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let addr = listener.local_addr().ok()?;

        // The polled provider: the cheap run-scoped inputs the state poll / events feed ride. The
        // state poll's run-seeded graph is a DECOY (`polled-neighbor`) the `/api/graph` route must
        // NOT read.
        let provider = |_instance: Option<&str>| -> Result<DashInputs, String> {
            Ok((
                Vec::new(),
                Vec::new(),
                HashMap::new(),
                dash::Questions::none(),
                None,
            ))
        };
        let polled_graph = build("polled-neighbor");
        let state_graph_provider =
            move |_instance: Option<&str>, _events: &[rigger::eventstore::Event]| {
                dash::GraphRead::from(polled_graph.clone())
            };

        // The SEPARATE lazy provider: it counts every consultation and yields the REAL neighbor
        // (`lazy-neighbor`) the served neighborhood must carry.
        let lazy_graph = build("lazy-neighbor");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_provider = Arc::clone(&hits);
        let graph_provider =
            move |_instance: Option<&str>, _tests: rigger::code_view::Tests, _: f64| -> Graph {
                hits_for_provider.fetch_add(1, Ordering::SeqCst);
                lazy_graph.clone()
            };
        let calls_provider = |_: Option<&str>,
                              _: &[String],
                              _: rigger::contextgraph::Direction,
                              _: i64,
                              _: &str,
                              _tests: rigger::code_view::Tests| {
            rigger::contextgraph::CallGraph::default()
        };
        let instances_provider = Vec::new;

        std::thread::spawn(move || {
            let _ = dash::serve_on(
                listener,
                provider,
                state_graph_provider,
                common::served::unmerged,
                graph_provider,
                calls_provider,
                instances_provider,
                common::served::runs_unread,
                common::served::owed_unread,
                common::served::run_unread,
                common::served::workflow_unread,
                common::served::words_unread,
                common::served::part_unread,
                common::served::memory_unread,
                common::served::places_unread,
                common::served::room_unread,
                common::served::messages_unread,
                common::served::matters_unread,
                common::served::record_unread,
                3,
                |_, _| "rigger-run".to_string(),
                "origin/main",
                common::served::PROJECT,
            );
        });

        // The FIRST connect retries within a budget for the accept handoff; a later connect/IO
        // failure aborts the whole attempt (None) so the caller rebuilds a fresh server + spy.
        let deadline = Instant::now() + Duration::from_millis(1500);
        let get = |path: &str, first: bool| -> Option<String> {
            let mut client = loop {
                match TcpStream::connect(addr) {
                    Ok(s) => break s,
                    Err(_) if first && Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return None,
                }
            };
            let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
            client.write_all(req.as_bytes()).ok()?;
            let mut resp = String::new();
            client.read_to_string(&mut resp).ok()?;
            Some(resp)
        };

        let state = get("/api/state", true)?;
        let after_state = hits.load(Ordering::SeqCst);
        let events = get("/api/events", false)?;
        let after_events = hits.load(Ordering::SeqCst);
        let graph = get("/api/graph?seed=shared-seed&depth=1", false)?;
        let after_graph = hits.load(Ordering::SeqCst);
        Some((state, after_state, events, after_events, graph, after_graph))
    };

    let (state, after_state, events, after_events, graph, after_graph) =
        (0..200).find_map(|_| attempt()).expect(
            "the dash served all three requests over the real socket after many fresh-port attempts",
        );

    // The state poll is served and NEVER opens the whole-graph projection.
    assert!(
        state.starts_with("HTTP/1.1 200 OK"),
        "the state poll is served: {state}"
    );
    assert_eq!(
        after_state, 0,
        "a /api/state request must NOT consult the lazy graph provider"
    );

    // Nor does the events feed.
    assert!(
        events.starts_with("HTTP/1.1 200 OK"),
        "the events feed is served: {events}"
    );
    assert_eq!(
        after_events, 0,
        "a /api/events request must NOT consult the lazy graph provider"
    );

    // A /api/graph request opens the lazy provider EXACTLY once...
    assert!(
        graph.starts_with("HTTP/1.1 200 OK"),
        "the graph route is served: {graph}"
    );
    assert_eq!(
        after_graph, 1,
        "a /api/graph request opens the lazy graph provider exactly once, never on the state poll"
    );

    // ...and the served depth-1 neighborhood is derived from the LAZY provider's graph
    // (`lazy-neighbor`), never the polled tuple's decoy (`polled-neighbor`).
    let body = body_of(&graph);
    assert!(
        body.contains("lazy-neighbor"),
        "the graph body is derived from the lazy provider's graph: {body}"
    );
    assert!(
        !body.contains("polled-neighbor"),
        "the graph route must NOT read the polled provider's decoy graph: {body}"
    );
}

/// Spec 119, THE MEMBER RULE at the graph routes: GIVEN [`member_graph`], which holds no
/// edge, so no `CONTAINS` reaches any node, WHEN a client asks `/api/graph?seed=` for a file,
/// THEN depth 0 serves the file alone and depth 1 adds its nested method and its file-mate, never
/// the placeholder, the bare parent or the `artifact` its id range holds; seeded at the nested
/// method, depth 1 serves its file beside it; seeded at the placeholder, depth 2 serves it alone;
/// and the file's `/api/graph?card=` lists the same two members as its `top_entities`.
#[test]
fn the_graph_routes_give_a_file_its_members_and_a_member_its_file_with_no_contains() {
    let graph = member_graph();
    let file = file_half(NESTED_METHOD);
    let card_ref =
        |id: &str, kind: &str, label: &str| json!({"id": id, "kind": kind, "label": label});
    let view = |id: &str, kind: &str, label: &str| {
        let mut node = card_ref(id, kind, label);
        node["degree"] = json!(0);
        node["god"] = json!(false);
        node
    };
    let member = |id: &str| view(id, KIND_CODE_ENTITY, path_leaf(id));
    let as_file = view(file, KIND_FILE, file);
    let placeholder = view(LEAF_PLACEHOLDER, KIND_CODE_ENTITY, LEAF_PLACEHOLDER);
    for (seed, depth, nodes) in [
        (file, 0, vec![as_file.clone()]),
        (
            file,
            1,
            vec![as_file.clone(), member(NESTED_METHOD), member(FILE_MATE)],
        ),
        (
            NESTED_METHOD,
            1,
            vec![as_file.clone(), member(NESTED_METHOD)],
        ),
        (LEAF_PLACEHOLDER, 2, vec![placeholder]),
    ] {
        let target = format!("/api/graph?seed={}&depth={depth}", seed.replace('%', "%25"));
        assert_eq!(
            around_nodes(&served_json(&graph, &target)),
            nodes,
            "{target}"
        );
    }
    let entity = |id: &str| card_ref(id, KIND_CODE_ENTITY, path_leaf(id));
    let card = served_json(&graph, &format!("/api/graph?card={file}"));
    assert_eq!(
        card["card"]["top_entities"],
        json!([entity(NESTED_METHOD), entity(FILE_MATE)]),
        "{card}"
    );
}

/// A product tree and its tests, one per way a test calls product code: a same-file test module, a
/// test file importing the entity, one naming it by path, and a Python test calling at file level
/// and inside a function; a test file calling its own helper while product code defines one of the
/// same name; and a product caller in another file.
const PROVED_TREE: &[(&str, &str)] = &[
    (
        "src/w.rs",
        "pub fn widget() {}\n\n#[cfg(test)]\nmod tests {\n    use super::widget;\n\n    #[test]\n    fn widget_works() {\n        widget();\n    }\n}\n",
    ),
    ("src/x.rs", "pub fn uses_widget() {\n    widget();\n}\n"),
    ("src/h.rs", "pub fn helper() {}\n"),
    (
        "tests/t.rs",
        "use w::widget;\n\n#[test]\nfn from_outside() {\n    widget();\n}\n",
    ),
    ("tests/path.rs", "#[test]\nfn by_path() {\n    w::widget();\n}\n"),
    (
        "tests/shadow.rs",
        "fn helper() {}\n\n#[test]\nfn uses_own_helper() {\n    helper();\n}\n",
    ),
    ("lib/p.py", "def gadget():\n    pass\n"),
    (
        "tests/test_p.py",
        "from lib.p import gadget\n\ngadget()\n\n\ndef test_gadget():\n    gadget()\n",
    ),
];

/// The edges of `edges` touching `id` on the side `into` names, as `(other end, rel, tier)`.
fn touching<'e>(
    edges: impl Iterator<Item = (&'e str, &'e str, &'e str, &'e str)>,
    id: &str,
    into: bool,
) -> BTreeSet<(String, String, String)> {
    edges
        .filter(|(from, _, _, to)| if into { *to == id } else { *from == id })
        .map(|(from, rel, tier, to)| {
            let other = if into { from } else { to };
            (other.to_string(), rel.to_string(), tier.to_string())
        })
        .collect()
}

/// An edge seen from one of its ends: the other end, the relation and the tier.
type Touch = (&'static str, &'static str, &'static str);

/// WITH TESTS SHOWN, A TEST'S CALLS ARE ITS EDGES: under `include` and `only`, a product entity's
/// neighbourhood holds every test entity that calls it, from its own file or another, by its CALLS
/// edge, and a call at a test file's top level by the file's CALLS edge beside its REFERENCES
/// edge; under `exclude` none.
/// A test calling its own helper keeps that edge, and a product caller's edge is the same under
/// every filter. Read through the store's walk and through the seeded route.
#[test]
fn a_product_entity_s_neighbourhood_holds_the_shown_tests_that_call_it() {
    use rigger::code_view::{Tests, ViewFilter};
    use rigger::contextgraph::ContextGraph;

    const IN: bool = true;
    const OUT: bool = false;
    let widget_in_by_tests: &[Touch] = &[
        ("src/w.rs", "REFERENCES", "extracted"),
        ("src/w.rs::tests", "REFERENCES", "extracted"),
        ("src/w.rs::tests::widget_works", "CALLS", "extracted"),
        ("tests/path.rs", "REFERENCES", "inferred"),
        ("tests/path.rs::by_path", "CALLS", "inferred"),
        ("tests/t.rs", "REFERENCES", "inferred"),
        ("tests/t.rs::from_outside", "CALLS", "inferred"),
    ];
    let gadget_in_by_tests: &[Touch] = &[
        ("tests/test_p.py", "CALLS", "inferred"),
        ("tests/test_p.py", "REFERENCES", "inferred"),
        ("tests/test_p.py::test_gadget", "CALLS", "inferred"),
    ];
    let contained = |file: &'static str| -> Vec<Touch> { vec![(file, "CONTAINS", "extracted")] };
    let with = |mut a: Vec<Touch>, b: &[Touch]| {
        a.extend_from_slice(b);
        a
    };
    let rows: Vec<(Tests, &str, bool, Vec<Touch>)> = vec![
        (
            Tests::Exclude,
            "src/w.rs::widget",
            IN,
            contained("src/w.rs"),
        ),
        (
            Tests::Include,
            "src/w.rs::widget",
            IN,
            with(contained("src/w.rs"), widget_in_by_tests),
        ),
        (
            Tests::Only,
            "src/w.rs::widget",
            IN,
            widget_in_by_tests.to_vec(),
        ),
        (
            Tests::Exclude,
            "lib/p.py::gadget",
            IN,
            contained("lib/p.py"),
        ),
        (
            Tests::Include,
            "lib/p.py::gadget",
            IN,
            with(contained("lib/p.py"), gadget_in_by_tests),
        ),
        (
            Tests::Only,
            "lib/p.py::gadget",
            IN,
            gadget_in_by_tests.to_vec(),
        ),
        (
            Tests::Include,
            "tests/shadow.rs::uses_own_helper",
            OUT,
            vec![("tests/shadow.rs::helper", "CALLS", "extracted")],
        ),
        (
            Tests::Include,
            "src/h.rs::helper",
            IN,
            contained("src/h.rs"),
        ),
        (
            Tests::Exclude,
            "src/x.rs::uses_widget",
            OUT,
            vec![("src/x.rs::%widget", "CALLS", "inferred")],
        ),
        (
            Tests::Include,
            "src/x.rs::uses_widget",
            OUT,
            vec![("src/x.rs::%widget", "CALLS", "inferred")],
        ),
    ];
    let records = rigger::contextgraph::sqlite::Projector::open(":memory:", "test").unwrap();
    let view = common::fixtures::files_view(&rigger_grounder::facts::FactsExtractor, PROVED_TREE);
    let mut wrong = Vec::new();
    for (tests, seed, into, want) in rows {
        let want: BTreeSet<(String, String, String)> = (want.iter())
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect();
        let honesty = rigger::composed::Honesty {
            worktree: "the worktree".to_string(),
            compared: rigger::code_view::Compared::Overlaid(0),
            behind: None,
        };
        let g = rigger::composed::Composed::new(&records, &view, ViewFilter { tests }, honesty)
            .expect("a view composes");
        let walked = ContextGraph::subgraph(&g, &[seed.to_string()], 1).unwrap();
        let walked = touching(
            (walked.edges.iter()).map(|e| {
                (
                    e.from.as_str(),
                    e.rel.as_str(),
                    e.tier.as_str(),
                    e.to.as_str(),
                )
            }),
            seed,
            into,
        );
        if walked != want {
            wrong.push(format!(
                "{tests:?} {seed}, the store's walk: {walked:?}, not {want:?}"
            ));
        }
        let whole = ContextGraph::whole(&g).unwrap();
        let served = served_json(&whole, &format!("/api/graph?seed={seed}&depth=1"));
        let edges = served["edges"].as_array().expect("an edge list");
        let served = touching(
            edges.iter().map(|e| {
                let s = |k: &str| e[k].as_str().expect("an edge field");
                (s("from"), s("rel"), s("tier"), s("to"))
            }),
            seed,
            into,
        );
        if served != want {
            wrong.push(format!(
                "{tests:?} {seed}, the seeded route: {served:?}, not {want:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
