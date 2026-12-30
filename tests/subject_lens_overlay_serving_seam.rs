//! Periphery (integration) test for the SERVING SEAM that delivers the spec 55 c4 unified-inspector
//! client seam to a browser: the LIVE ROUTER path (`GET /` -> `route` -> `live_page`). This criterion
//! OWNS the served page that carries the subject-sticky lens control, the rationale-overlay toggle,
//! and the re-projection renderer; this layer proves that page is actually DELIVERED, unregressed.
//!
//! The unit's own served-page test (`subject_lens_overlay_served_page.rs`) drives the client seam at
//! the SCRIPT altitude: a structural grep on the bytes of `dash::live_page()`, and a node-`vm` driver
//! that runs the extracted `<script>`. It calls `live_page()` DIRECTLY and never crosses the ROUTING
//! AUTHORITY (`route`) - the dispatch a browser's `GET /` hits, which frames the page as a READ-ONLY
//! `200 text/html` response and refuses every mutating method.
//!
//! `dash`, `contextgraph` compile on BOTH the default and the `--no-default-features` lane (neither is
//! feature-gated), so this guards the serving seam in both lanes.

use std::collections::HashMap;

use rigger::contextgraph::Graph;
use rigger::dash;

/// A minimal empty graph. The c4 client seam lives in the page CHROME - the static `#kghead` header
/// and the inline `<script>` - independent of any graph content, so an empty projection is the
/// tightest fixture that still exercises the full serving path (the seam ships whether or not a run
/// has produced a graph yet).
fn empty_graph() -> Graph {
    Graph {
        nodes: Vec::new(),
        edges: Vec::new(),
    }
}

/// The c4 client-seam anchors that must survive the serving seam: the static header the new
/// controls live in (`#kghead`), the subject-sticky lens control (`#kgsubjectlens`), the rationale-
/// overlay toggle (`#kgoverlaytoggle` + its `data-overlay` handle), and the three dispatch functions
/// that make them work (`onLensPick` subject-sticky, `reprojectSubject` re-request, `setOverlay`
/// toggle). Each token is bound to a c4 mechanism, so an unrelated substring cannot satisfy it.
const C4_SEAM_ANCHORS: &[&str] = &[
    "id=\"kghead\"",
    "id=\"kgsubjectlens\"",
    "id=\"kgoverlaytoggle\"",
    "data-overlay",
    "function onLensPick(",
    "function reprojectSubject(",
    "function setOverlay(",
];

/// Assert `html` carries every c4 seam anchor, naming which delivery produced it so a failure points
/// at the seam that dropped the control.
fn assert_carries_c4_seam(html: &str, whence: &str) {
    for anchor in C4_SEAM_ANCHORS {
        assert!(
            html.contains(anchor),
            "the {whence} must carry the spec 55 c4 client-seam anchor `{anchor}`"
        );
    }
}

/// The LIVE ROUTER SEAM (spec 55 c4): the dash's single routing authority - the dispatch a browser's
/// `GET /` actually hits - frames the c4 client seam as a READ-ONLY `200 text/html` response, and
/// serves the byte-for-byte `live_page()`. `/` and `/index.html` are the two aliases that serve it. A
/// NON-GET method is refused (`405`) and never yields the inspector, so the seam is reachable ONLY
/// over the read-only method contract the dash guarantees (it exposes no mutating endpoint). The
/// implementer's served-page test calls `live_page()` DIRECTLY, bypassing `route`; this proves the
/// routing authority delivers the seam and honors the HTTP contract around it. Dropping the c4 seam
/// from the served page, or serving it on a mutating method, reddens this driver.
#[test]
fn the_router_serves_the_c4_client_seam_as_read_only_html() {
    let graph = empty_graph();
    let ages: HashMap<String, u64> = HashMap::new();

    for path in ["/", "/index.html"] {
        let resp = dash::route(
            "GET",
            path,
            &[],
            &graph,
            &[],
            &ages,
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(
            resp.status, 200,
            "GET {path} must serve the live inspector page (200)"
        );
        assert_eq!(
            resp.content_type, "text/html; charset=utf-8",
            "GET {path} must be served as html so the browser runs the c4 client seam"
        );
        let body = String::from_utf8(resp.body).expect("the served page is utf-8");
        assert_carries_c4_seam(&body, &format!("GET {path} response body"));
        // The routing authority serves EXACTLY the live page - no divergence between what the
        // script-altitude test greps (`live_page()`) and what a browser receives from `route`.
        assert_eq!(
            body,
            dash::live_page(),
            "GET {path} must serve exactly live_page(), byte for byte"
        );
    }

    // The READ-ONLY contract holds for the seam-bearing page: a mutating method is refused (405) and
    // never serves the inspector - the c4 controls are read-only affordances, reachable only via GET.
    let refused = dash::route(
        "POST",
        "/",
        &[],
        &graph,
        &[],
        &ages,
        3,
        "rigger-run",
        "origin/main",
        &[],
    );
    assert_eq!(
        refused.status, 405,
        "a non-GET method on / must be refused (405), never serve the inspector"
    );
    let refused_body = String::from_utf8(refused.body).expect("the refusal is utf-8");
    assert!(
        !refused_body.contains("id=\"kghead\""),
        "a refused (405) request must NOT serve the c4 inspector seam"
    );
}
