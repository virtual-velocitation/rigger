//! `rigger dash` - an embedded, read-only observability page over the existing
//! projections (spec 11, unit 2).
//!
//! This module owns ALL of the dash's HTTP serving and rendering. It is a THIN
//! adapter: every number it shows is folded by an existing read-model
//! ([`crate::ledger::project`], [`crate::metrics::project`],
//! [`crate::spawn::step_result`], and the [`crate::contextgraph`] subgraph). There is
//! no new business logic here and, in particular, review verdicts are NOT re-derived -
//! they come straight from [`crate::metrics`]'s classification (there is no verdict
//! event type; it is inferred from `UnitStatus` transitions), so the dash and
//! `rigger stats` can never disagree.
//!
//! Two hard lines the spec draws, enforced structurally:
//!   - **No async runtime.** The HTTP layer is hand-rolled and synchronous over
//!     [`std::net::TcpListener`], loopback only. The default build gains no tokio/axum and
//!     no new dependency at all. Each connection's request is read on a plain `std::thread` of
//!     its own (never an async task - the hard line above is unaffected), so none waits for
//!     another to send one, and every request is then answered one at a time on the serving
//!     thread, with THREE exceptions. `GET /liveness` (spec 307) is answered where it was read,
//!     since it says inside a bound what stands of a record another request may be waiting for.
//!     `GET /api/console/stream` (spec 94, criterion 2) is a long-lived `text/event-stream`
//!     connection a console tab holds open for as long as it is open, and
//!     `GET /api/console/run/file` (spec 305) and `GET /api/console/understanding/file` (spec
//!     306) each make one file of a whole run or of the project's understanding, however large:
//!     `handle_conn` hands each of these to its own thread and returns immediately, so the
//!     serving thread keeps answering every other request - including a second open stream -
//!     without waiting on it.
//!   - **No write/control surface.** [`route`] answers only `GET`; every other method,
//!     on every path, is refused with `405`. The conductor stays the sole mutation
//!     authority - control goes through the CLI, never the dash.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rigger_process::whole_line;
use rigger_process::xml_text::xml_text;
use serde::Serialize;

use crate::console::theater::DeclaredStage;
use crate::console::unix_seconds;
use crate::contextgraph::{
    CallGraph, Direction, Graph, Node, KIND_CODE_ENTITY, KIND_DECISION, KIND_FILE, KIND_FINDING,
    REL_SUPERSEDES, TIER_INFERRED,
};
// THE QUERY ENGINE MOVES WITH THE OPS (spec 93 criterion 5): every one of these lived in this
// module until this criterion relocated the pure graph query engine into `contextgraph::query`
// (a `core` module the console core can also build for `wasm32-unknown-unknown`). Split into two
// imports by the ORIGINAL visibility each item already had, so nothing about this module's own
// public surface changes: the items that were already `pub fn`/`pub struct`/`pub const` here are
// `pub use`-re-exported below (a crate-external periphery test pins several of these at exactly
// `rigger::dash::...` - e.g. `tests/metadata_card_periphery.rs`, `tests/dash_graph_exploration_fold.rs`,
// `tests/subject_view_memory_rail_contract.rs` - so that boundary must survive the move), and the
// items that were already private stay a plain crate-internal `use`. This module still CALLS every
// one of them (in the code below and in `mod tests`'s `use super::*`), it just no longer DEFINES
// them.
use crate::contextgraph::groups::{self, code_groups, open_group, CodeGroups, OpenGroup};
use crate::contextgraph::query::{
    bucket_label_index, count_tests, defs_by_entity_suffix, fold_buckets, is_placeholder, is_test,
    member_set, memory_rail_of, neighborhood_of, node_file, node_label, placeholder_candidates,
    referenced_id, withheld_reached, Buckets,
};
pub use crate::contextgraph::query::{
    card, cluster_detail, cluster_key, clustered_overview, explain, memory_rail, neighborhood,
    node_rationale, path, Card, CardRef, Cluster, ClusterEdge, ClusterOverview, ConceptRef,
    Explanation, Lens, MemoryRail, Neighborhood, NeighborhoodEdge, NeighborhoodNode,
    ProvenanceEdge, RationaleLeaf, CLUSTER_RENDER_BUDGET, CLUSTER_ROOT, CODE_LENS_UNDERIVED,
    CONCEPTS_LENS_UNDERIVED, DEFAULT_GRAPH_DEPTH, GOD_NODE_DEGREE_THRESHOLD, MAX_GRAPH_DEPTH,
    REPROJECT_NO_COMMUNITY, REPROJECT_NO_CONCEPT, WHOLE_GRAPH_FILES_UNRESOLVED,
};
use crate::eventstore::{Event, Position};
use crate::progress::{self, AgentActivity};
use crate::sidecar::{self, Recorder, Remembered, ReplacedBy, Sidecar};
use crate::{blocker, ledger, metrics, run, spawn};
use rigger_domain::code_graph::LANG_ATTR;
use rigger_domain::code_view::{Compared, Tests};
use rigger_domain::composed::Label;
use rigger_domain::config::Workflow;
use rigger_domain::contextgraph::part::{self, Found, Listed, Standing};
use rigger_domain::obligations::{self, Obligation};
use rigger_domain::questions;
use rigger_domain::reply::one_line;
use rigger_domain::run::list::{runs_of, Archive, Count, SetOut};
use rigger_domain::run::opened::account::{account, Plan, Stood};
use rigger_domain::run::opened::feed::{self, FeedLine};
use rigger_domain::run::opened::story::{story_of, Told};
use rigger_domain::run::opened::OpenedRun;
use rigger_domain::wave::{first_stage_named, is_fan_out_template};
use rigger_driver::liveness;
use rigger_driver::sidecar::memory::{Narrowing, PartNamed, RecordedIn};
use rigger_grounder::lookup::Parts;
/// The handle a child's process tree is ended through, re-exported from `rigger-process` under its
/// historical path.
pub use rigger_process::child_tree::ReapedChild;

/// The single-file page, embedded at compile time (vanilla HTML/CSS/JS, no build step).
/// [`STATE_PLACEHOLDER`] is substituted with `null`: the page polls the JSON endpoints.
const PAGE_TEMPLATE: &str = include_str!("dash.html");

/// The token in [`PAGE_TEMPLATE`] replaced with `null`. It sits on the right of a JS assignment.
const STATE_PLACEHOLDER: &str = "__RIGGER_STATE__";

/// The console core's compiled WebAssembly module (spec 93 criterion 3, THE BUILD EMBEDS
/// IT): `build.rs` cross-compiles `crates/console-core` for `wasm32-unknown-unknown` and
/// writes the artifact into `OUT_DIR`; this embeds it at compile time, never fetched,
/// generated, or read from disk at runtime. Served as-is by the `/console/core.wasm` route
/// below. Deliberately private (never a `pub` accessor): its one out-of-crate verification
/// need - comparing it against an independently reproduced build - is proven from THIS
/// file's own `#[cfg(test)] mod tests` instead, which already has direct access; adding a
/// `pub fn` whose only real consumer is a test would itself be a dead-code candidate spec
/// 87's audit must disposition; see that test's own doc comment.
const CONSOLE_CORE_WASM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/console_core.wasm"));

/// The frame of the Mission Control page (spec 94 criterion 1, THE PAGE), embedded like
/// [`PAGE_TEMPLATE`] and served at `/`, `/index.html` and `/console` (spec 307): the header, tabs, dock, time slider and palette, and what a
/// view may use of them. The views stand where it says [`CONSOLE_VIEWS_PLACEHOLDER`].
const CONSOLE_PAGE: &str = include_str!("console.html");

/// The token in [`CONSOLE_PAGE`] that [`CONSOLE_VIEWS`] take the place of.
const CONSOLE_VIEWS_PLACEHOLDER: &str = "__CONSOLE_VIEWS__";

/// The token in [`CONSOLE_PAGE`] that stands for the saved copy the page holds ([`saved_copy`]), on the
/// right of a JS assignment: `null` in the page the dash serves.
const CONSOLE_COPY_PLACEHOLDER: &str = "__CONSOLE_COPY__";

/// The token in [`CONSOLE_PAGE`] that stands for the project's name, the text of the one option of
/// its header's selector.
const CONSOLE_PROJECT_PLACEHOLDER: &str = "__CONSOLE_PROJECT__";

/// The routes that answer about one run, a saved copy of which holds each answer under its route.
const RUN_ROUTE: &str = "/api/console/run";
const RUN_ACCOUNT_ROUTE: &str = "/api/console/run/account";
const RUN_STORY_ROUTE: &str = "/api/console/run/story";
const RUN_FEED_ROUTE: &str = "/api/console/run/feed";

/// The routes that answer about the project, a saved copy of whose understanding holds each answer under
/// what the page asks for it.
const RUNS_ROUTE: &str = "/api/console/runs";
const OWED_ROUTE: &str = "/api/console/owed";
const SYSTEM_ROUTE: &str = "/api/console/system";
const MEMORY_ROUTE: &str = "/api/console/memory";
const RECORD_ROUTE: &str = "/api/console/memory/record";

const GROUPS_ROUTE: &str = "/api/console/groups";

/// The route that says whether the dash can read its project's record ([`Response::liveness`]).
const LIVENESS_ROUTE: &str = "/liveness";

/// Where the page asks for its fonts, each a suffix of [`CONSOLE_FONTS`].
const CONSOLE_FONTS_ROUTE: &str = "/console/fonts/";

/// The seven views, in the order of the tabs, each one file holding its own markup, style and
/// script (spec 300).
const CONSOLE_VIEWS: [&str; 7] = [
    include_str!("console/fleet.html"),
    include_str!("console/theater.html"),
    include_str!("console/agents.html"),
    include_str!("console/court.html"),
    CONSOLE_MAP,
    include_str!("console/plan.html"),
    include_str!("console/brief.html"),
];

/// The Knowledge view's file, one of [`CONSOLE_VIEWS`].
const CONSOLE_MAP: &str = include_str!("console/map.html");

/// The open part of the code (spec 303), put inside the Knowledge view's section after the view's own
/// place.
const CONSOLE_PART: &str = include_str!("console/part.html");

/// The records of that part (spec 304), put right after it.
const CONSOLE_PART_RECORDS: &str = include_str!("console/part-records.html");

/// The project's memory (spec 304), put inside the Knowledge view's section after
/// [`CONSOLE_PART_RECORDS`].
const CONSOLE_MEMORY: &str = include_str!("console/memory.html");

/// A record of that memory on its own page (spec 304), put last inside the Knowledge view's section,
/// after [`CONSOLE_MEMORY`].
const CONSOLE_RECORD: &str = include_str!("console/record.html");

/// The opening tag of the Knowledge view's section, in its own file.
const CONSOLE_MAP_OPENING: &str = "<section class=\"view\" data-view=\"map\" hidden>";

/// The line about the whole system (spec 303), put first inside the Knowledge view's section.
const CONSOLE_SYSTEM_LINE: &str = include_str!("console/system.html");

/// One embedded console asset (spec 94 criterion 1, THE ASSETS): a
/// `(route suffix, content type, bytes)` triple served at `/console/fonts/<suffix>`,
/// matched against a fixed, closed set - no directory listing, no path traversal onto
/// the real filesystem. The three faces (Sora, Source Sans 3, JetBrains Mono) are
/// Latin-subset woff2 builds instanced from their upstream variable fonts; each family's
/// `OFL.txt` sits beside its own faces on disk (`crates/rigger-console/src/console/fonts/<family>/`) and is
/// served from the same route family, unmodified from the upstream release, so the
/// license the font ships under travels with the bytes.
const CONSOLE_FONTS: &[(&str, &str, &[u8])] = &[
    (
        "sora/Sora-400.woff2",
        "font/woff2",
        include_bytes!("../../rigger-console/src/console/fonts/sora/Sora-400.woff2"),
    ),
    (
        "sora/Sora-500.woff2",
        "font/woff2",
        include_bytes!("../../rigger-console/src/console/fonts/sora/Sora-500.woff2"),
    ),
    (
        "sora/Sora-600.woff2",
        "font/woff2",
        include_bytes!("../../rigger-console/src/console/fonts/sora/Sora-600.woff2"),
    ),
    (
        "sora/OFL.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../../rigger-console/src/console/fonts/sora/OFL.txt"),
    ),
    (
        "source-sans-3/SourceSans3-400.woff2",
        "font/woff2",
        include_bytes!(
            "../../rigger-console/src/console/fonts/source-sans-3/SourceSans3-400.woff2"
        ),
    ),
    (
        "source-sans-3/SourceSans3-600.woff2",
        "font/woff2",
        include_bytes!(
            "../../rigger-console/src/console/fonts/source-sans-3/SourceSans3-600.woff2"
        ),
    ),
    (
        "source-sans-3/SourceSans3-400italic.woff2",
        "font/woff2",
        include_bytes!(
            "../../rigger-console/src/console/fonts/source-sans-3/SourceSans3-400italic.woff2"
        ),
    ),
    (
        "source-sans-3/OFL.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../../rigger-console/src/console/fonts/source-sans-3/OFL.txt"),
    ),
    (
        "jetbrains-mono/JetBrainsMono-400.woff2",
        "font/woff2",
        include_bytes!(
            "../../rigger-console/src/console/fonts/jetbrains-mono/JetBrainsMono-400.woff2"
        ),
    ),
    (
        "jetbrains-mono/JetBrainsMono-500.woff2",
        "font/woff2",
        include_bytes!(
            "../../rigger-console/src/console/fonts/jetbrains-mono/JetBrainsMono-500.woff2"
        ),
    ),
    (
        "jetbrains-mono/OFL.txt",
        "text/plain; charset=utf-8",
        include_bytes!("../../rigger-console/src/console/fonts/jetbrains-mono/OFL.txt"),
    ),
];

/// Look up one `/console/fonts/<suffix>` asset in [`CONSOLE_FONTS`] - a plain linear scan
/// over eleven fixed entries, never a filesystem read, so an unmatched suffix (including
/// a path-traversal attempt) is a 404 exactly like any other unrouted path.
fn console_font_response(suffix: &str) -> Response {
    match CONSOLE_FONTS
        .iter()
        .copied()
        .find(|(name, _, _)| *name == suffix)
    {
        Some((_, content_type, bytes)) => Response::binary(200, content_type, bytes),
        None => Response::text(404, "not found"),
    }
}

/// The default loopback port for `rigger dash` when `--port` is not given.
pub const DEFAULT_PORT: u16 = 7420;

/// A loopback listener bound on the first free port at or above `start` (pass [`DEFAULT_PORT`]).
///
/// The always-on dash (spec 19b, unit 1) auto-starts on `DEFAULT_PORT` "or the next free
/// port so concurrent harnesses each get their own": the first harness binds `DEFAULT_PORT`,
/// a second finds it busy and takes the next free port, so two harnesses (e.g. two repos)
/// never fight over one port. The listener is returned still bound, so the process that searched
/// is the one that serves: no other process can claim the port between the choice and the bind.
/// `std`-only, so it is identical on the default and `--no-default-features` lanes.
pub fn bind_first_free_from(start: u16) -> io::Result<TcpListener> {
    for port in start..=u16::MAX {
        if let Ok(listener) = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))) {
            return Ok(listener);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "no free loopback port at or above the requested start port",
    ))
}

/// The HTTP response header every dash response carries (spec 50, criterion 1). A second
/// `rigger dash` invocation probes an already-bound port for this header to recognize an
/// already-serving SINGLETON and short-circuit - reporting the existing address instead of
/// binding a second one. Its PRESENCE is the signal; the value (the crate version) is
/// informational only. Adding the header keeps the dash read-only and introduces no new
/// endpoint - the recognition rides the root page every dash already serves.
pub const DASH_HEADER: &str = "X-Rigger-Dash";

/// Connects to loopback `port`, issues a bare `GET /`, and reads the response HEAD (the status
/// line and headers) into a buffer - the ONE probe-a-loopback-port-for-a-bounded-dash-response
/// implementation.
///
/// Bounded THREE independent ways so a dead, slow, or hostile holder can NEVER stall the caller:
///   * an overall wall-clock DEADLINE across the whole head - the per-read timeout is reset to
///     the REMAINING budget each iteration. This is the load-bearing bound: a holder that
///     dribbles bytes just under a fixed per-read timeout while NEVER sending a newline would
///     reset a per-read-only timeout forever and never complete a line, so only a bound on the
///     TOTAL read defeats it;
///   * a TOTAL byte cap - a real HTTP header block is small, so an endless within-a-line dribble
///     is bounded in volume (memory) even inside the deadline;
///   * the blank end-of-headers line ([`head_block_ended`]) - once the header block is fully read,
///     stop rather than keep reading a body, so a genuine non-dash conflict fails fast.
///
/// `stop_early` is consulted after every chunk arrives; the instant it returns `true` the
/// accumulated head is returned WITHOUT waiting for the rest of the header block - this is what
/// lets [`dash_serving_on`] short-circuit the moment it recognizes [`DASH_HEADER`].
///
/// Returns `Err(ProbeMiss::Silent)` when the port accepted the connection (or the connect itself
/// timed out) but no header block arrived before the deadline - a holder that is alive but busy,
/// never proof it is gone - `Err(ProbeMiss::Refused)` when the peer refused or tore down the
/// connection, and `Err(ProbeMiss::Failed)` when the probe itself failed; every step's error is
/// read by [`classify_probe_error`] alone. Returns `Ok(head)`
/// once EITHER `stop_early` fires, OR the header block ends, OR the byte cap is reached, OR the
/// peer closes the connection - in every one of those cases the caller inspects `head` itself to
/// decide what it found (mirroring each original function's own "decide on exactly what arrived"
/// handling of a peer close).
fn probe_dash_head(port: u16, stop_early: impl FnMut(&[u8]) -> bool) -> Result<Vec<u8>, ProbeMiss> {
    use std::io::Read;

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))
        .map_err(classify_probe_error)?;
    stream
        .set_write_timeout(Some(Duration::from_millis(500)))
        .map_err(classify_probe_error)?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(classify_probe_error)?;
    read_probe_head(
        |buf, remaining| {
            stream.set_read_timeout(Some(remaining))?;
            stream.read(buf)
        },
        stop_early,
    )
}

/// Reads the response head [`probe_dash_head`] asked for, inside its [`DASH_PROBE_WINDOW_MS`]
/// deadline and byte cap: `read_within` reads once, waiting at most the time it is handed. An
/// `Interrupted` read is read again inside the same deadline - a signal delivered to this thread
/// ends a read that has a receive timeout early whatever the signal, which says nothing about
/// the port.
fn read_probe_head(
    mut read_within: impl FnMut(&mut [u8], Duration) -> io::Result<usize>,
    mut stop_early: impl FnMut(&[u8]) -> bool,
) -> Result<Vec<u8>, ProbeMiss> {
    let deadline = std::time::Instant::now() + Duration::from_millis(DASH_PROBE_WINDOW_MS);
    const MAX_HEAD_BYTES: usize = 8 * 1024;
    let mut head: Vec<u8> = Vec::with_capacity(512);
    let mut buf = [0u8; 512];
    loop {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|r| !r.is_zero())
            .ok_or(ProbeMiss::Silent)?;
        match read_within(&mut buf, remaining) {
            Ok(0) => return Ok(head), // closed: caller decides on exactly what arrived
            Ok(n) => {
                head.extend_from_slice(&buf[..n]);
                if stop_early(&head) || head.len() >= MAX_HEAD_BYTES || head_block_ended(&head) {
                    return Ok(head);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(classify_probe_error(e)),
        }
    }
}

/// How [`probe_dash_head`] reads an error from any of its steps. Only an error the peer caused
/// is evidence about the port: a refusal, a reset, an abort or a broken pipe proves nothing
/// serves it, and a timeout is a holder that is alive but silent. Every other error is the probe
/// itself failing - no descriptor, file slot or source port left for it, no buffer space or
/// memory, a denied or interrupted call - which proves nothing about the dash either way.
fn classify_probe_error(e: io::Error) -> ProbeMiss {
    match e.kind() {
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => ProbeMiss::Refused,
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => ProbeMiss::Silent,
        _ => ProbeMiss::Failed(e.to_string()),
    }
}

/// Why [`probe_dash_head`] got no header block.
#[derive(Debug, PartialEq, Eq)]
enum ProbeMiss {
    /// Nothing listens on the port, or the peer reset the connection.
    Refused,
    /// Something holds the port but did not answer within the probe window.
    Silent,
    /// The probe itself failed before the port could answer; carries the error's text.
    Failed(String),
}

impl ProbeMiss {
    /// What this miss proves about the probed port.
    fn answer(self) -> DashAnswer {
        match self {
            ProbeMiss::Refused => DashAnswer::NotServing,
            ProbeMiss::Silent => DashAnswer::Unresponsive,
            ProbeMiss::Failed(error) => DashAnswer::ProbeFailed(error),
        }
    }
}

/// What a bounded probe of a loopback port found ([`dash_answer_on`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashAnswer {
    /// A rigger dash answered with its [`DASH_HEADER`].
    Serving,
    /// Something holds the port but did not answer within [`DASH_PROBE_WINDOW_MS`] - alive but
    /// busy (or hung), never proof the dash is gone.
    Unresponsive,
    /// Nothing listens there, the peer reset, or what answered is not a rigger dash.
    NotServing,
    /// The probe itself failed (the error's text) - the probing process ran out of a local
    /// resource or its call was denied - so nothing is known about the port: neither serving
    /// nor proof the dash is gone.
    ProbeFailed(String),
}

/// The overall wall-clock window [`probe_dash_head`] waits for a header block.
pub const DASH_PROBE_WINDOW_MS: u64 = 750;

/// Probe loopback `port` once and classify the answer ([`DashAnswer`]), so a caller can tell a
/// dash that is gone from one that is merely slow to answer. [`dash_serving_on`] is this probe
/// reduced to "is a dash serving".
pub fn dash_answer_on(port: u16) -> DashAnswer {
    let needle = format!("{DASH_HEADER}:").to_ascii_lowercase();
    match probe_dash_head(port, |head| head_has_header_line(head, needle.as_bytes())) {
        Ok(head) if head_has_header_line(&head, needle.as_bytes()) => DashAnswer::Serving,
        Ok(_) => DashAnswer::NotServing,
        Err(miss) => miss.answer(),
    }
}

/// Whether a rigger dash is ALREADY serving on loopback `port` (spec 50, criterion 1). Drives
/// one `GET /` (via [`probe_dash_head`]) and returns `true` only when the response carries the
/// [`DASH_HEADER`] response header, so an unrelated process that merely holds the port is NEVER
/// mistaken for a dash. Any connect / write / read failure, or a header-less response, returns
/// `false`. Bounded by short timeouts so a dead, slow, or silent holder cannot stall the caller.
/// `std`-only, so it is identical on the default and `--no-default-features` lanes.
///
/// Matching stays line-anchored and case-insensitive ([`head_has_header_line`]): only a line that
/// STARTS with the header name counts, so the marker cannot be spoofed by the same text inside
/// another header's value. The `stop_early` predicate passed to `probe_dash_head` IS this same
/// match test, so the probe returns the instant the header line is seen - this function never
/// waits out the rest of the header block once it already has its answer.
pub fn dash_serving_on(port: u16) -> bool {
    dash_answer_on(port) == DashAnswer::Serving
}

/// Whether any LINE of the HTTP response head in `head` BEGINS with `needle_lower` - the
/// lowercased header-name prefix (e.g. `x-rigger-dash:`). The match is case-insensitive and
/// ANCHORED to a line start (byte 0, or just after a `\n`), so the marker is recognized only as a
/// header NAME and can never be spoofed by the same text appearing inside another header's value.
fn head_has_header_line(head: &[u8], needle_lower: &[u8]) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let mut start = 0usize;
    loop {
        let line = &head[start..];
        if line.len() >= needle_lower.len()
            && line[..needle_lower.len()]
                .iter()
                .zip(needle_lower)
                .all(|(b, n)| b.to_ascii_lowercase() == *n)
        {
            return true;
        }
        match line.iter().position(|&b| b == b'\n') {
            Some(rel) => start += rel + 1,
            None => return false,
        }
        if start >= head.len() {
            return false;
        }
    }
}

/// Whether the HTTP header block in `head` has ENDED - a blank line (`\r\n\r\n`, or a bare `\n\n`)
/// separating the headers from the body. Once seen, no further header can appear, so the probe can
/// stop instead of draining a body.
fn head_block_ended(head: &[u8]) -> bool {
    head.windows(4).any(|w| w == b"\r\n\r\n") || head.windows(2).any(|w| w == b"\n\n")
}

/// The outcome of binding the dash's fixed address as a SINGLETON (spec 50, criterion 1).
#[derive(Debug)]
pub enum SingletonBind {
    /// The address was free; serve on this freshly-bound listener.
    Bound(TcpListener),
    /// A rigger dash is ALREADY serving this address, so the caller reports it and exits 0
    /// instead of binding a second one (the singleton is the point).
    AlreadyServing(SocketAddr),
}

/// Bind the dash's fixed `addr` as a SINGLETON (spec 50, criterion 1): bind it DIRECTLY, with
/// NO free-port search. When the port is already held:
///   * by another rigger dash (recognized via [`dash_serving_on`]) -> [`SingletonBind::AlreadyServing`],
///     so the caller reports the existing address and exits cleanly rather than starting a second
///     dash (the second invocation is a no-op that never binds a second port);
///   * by an UNRELATED process -> the `AddrInUse` error propagates - a genuine conflict the
///     operator resolves with an explicit `--port`, never a silent drift to another port.
///
/// This is the one place the fixed-address policy lives: the address in / the address out, or a
/// loud conflict; it never searches upward the way [`bind_first_free_from`] does. `std`-only, so it
/// holds identically on the default and `--no-default-features` lanes.
pub fn bind_singleton(addr: SocketAddr) -> io::Result<SingletonBind> {
    match TcpListener::bind(addr) {
        Ok(listener) => Ok(SingletonBind::Bound(listener)),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            if dash_serving_on(addr.port()) {
                Ok(SingletonBind::AlreadyServing(addr))
            } else {
                Err(e)
            }
        }
        Err(e) => Err(e),
    }
}

/// The per-project record of the run dashboard currently serving a project: the loopback
/// PORT it bound and the PID of its process. `rigger status` ([`dash_status`]) and `rigger watch`
/// read it to report whether that dash still answers. It sits alongside the
/// dash-url breadcrumb `rigger status` already reads, and is a plain `port\npid` text record - so
/// it round-trips with no serde and compiles identically in BOTH feature lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DashMarker {
    /// The loopback port the recorded dash bound.
    pub port: u16,
    /// The PID of the recorded dash process. Informational only for display (e.g. `rigger
    /// watch`'s dead-dash report naming which pid stopped answering) - every liveness
    /// decision made OVER a marker ([`dash_status`]) re-probes the marker's PORT, never this
    /// field, so a stale or unattributable value here can never fabricate a liveness verdict. May be
    /// [`UNATTRIBUTED_PID`] when the port was confirmed serving but the real serving process
    /// could not be identified - never a guessed real pid.
    pub pid: u32,
}

/// The documented sentinel [`DashMarker::pid`] value recorded when a dash is confirmed serving
/// a port but the real serving process's pid could not be attributed (spec 62 round 4,
/// adj-u62c1r3-verdict-reject-idempotency-regression). `0` is never a real OS pid (the kernel
/// reserves it; no process is ever assigned it), so it can never collide with, or be mistaken for,
/// an actual serving process, so a liveness check naturally reads it as not alive - the safe
/// direction. A reader filters it out rather than naming pid 0.
pub const UNATTRIBUTED_PID: u32 = 0;

/// The one shared filter for every DISPLAY site that renders a marker's raw pid (spec 62 round
/// 5, adj-u62c1r4-verdict-reject-sentinel-pid-leaks-to-status): maps [`UNATTRIBUTED_PID`] to
/// `None` so it renders identically to the already-correct no-matching-marker case, and passes
/// any other value through unchanged. This must be called ONLY at the point a pid is handed to
/// something that prints or serializes it ([`dash_status`]'s `NotServing` construction,
/// `watch_poll`'s three `watch::DashProbe::NotServing` construction sites in `src/cli/mod.rs`) -
/// NEVER upstream of a liveness/idempotency decision such as [`pid_if_port_matches`], whose
/// `Some`/`None` also drives which file's mtime `watch_poll` trusts for
/// `dash_breadcrumb_written_at`; filtering there would turn a genuinely port-matching sentinel
/// marker into an apparent mismatch and reintroduce the wrong-file's-mtime defect class closed
/// at round 9 (adv-u69c1-mismatched-marker-suppression-borrows-wrong-files-mtime). One function
/// for this one concern rather than four hand-rolled `.filter(|&p| p != UNATTRIBUTED_PID)`
/// copies, so a future fifth display site cannot forget it.
pub fn displayable_pid(pid: Option<u32>) -> Option<u32> {
    pid.filter(|&p| p != UNATTRIBUTED_PID)
}

impl DashMarker {
    /// Render the marker as its on-disk `port\npid\n` record.
    pub fn serialize(&self) -> String {
        format!("{}\n{}\n", self.port, self.pid)
    }

    /// Parse a marker from its on-disk record, or `None` when it is malformed. A corrupt or
    /// truncated marker reads as "no dash recorded" rather than trusting garbage - the safe
    /// direction (start-if-unsure never suppresses a real dash).
    pub fn parse(s: &str) -> Option<DashMarker> {
        let mut lines = s.lines();
        let port = lines.next()?.trim().parse().ok()?;
        let pid = lines.next()?.trim().parse().ok()?;
        Some(DashMarker { port, pid })
    }

    /// Read the marker at `path`, or `None` when it is absent, unreadable, or malformed
    /// (each of which means "no dash is recorded as serving here").
    pub fn read(path: &Path) -> Option<DashMarker> {
        Self::parse(&std::fs::read_to_string(path).ok()?)
    }

    /// Write the marker to `path`, overwriting any prior record. Best-effort at the call
    /// site: a failed write only means a later reader cannot discover this dash and a later
    /// start may start a second one, never a broken run.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        std::fs::write(path, self.serialize())
    }
}

/// The pid of the process HOLDING `port` on this machine right now (spec 62, criterion 3 -
/// HELD-PORT DIAGNOSIS), as the process interface finds its listener
/// ([`crate::os_process::listening_pid`]). The dash only ever binds IPv4 loopback (spec 62's own
/// loopback-only charter), and a listener bound to `0.0.0.0:<port>` reserves every interface
/// including loopback, so it is EXACTLY as much a conflict for [`bind_singleton`]'s loopback bind
/// as a same-address holder and is diagnosed the same way. Best-effort throughout: an OS the
/// interface cannot read, a process whose descriptors cannot be read, or a holder that exits
/// mid-scan all degrade to `None` - never a panic, never a guess.
fn pid_holding_port(port: u16) -> Option<u32> {
    crate::os_process::listening_pid(port)
}

/// The single-character process state of `pid` - `R` running, `S` sleeping, `T` stopped, `Z`
/// zombie, and so on - as the process interface reads it ([`crate::os_process::state`]). `None`
/// when the pid is gone or its state cannot be read - a graceful degrade, never a guess.
fn process_state(pid: u32) -> Option<char> {
    crate::os_process::state(pid)
}

/// Render the HELD-PORT DIAGNOSIS (spec 62, criterion 3) for a bind failure at `addr`, given
/// whatever [`pid_holding_port`]/[`process_state`] discovered about the holder - the PURE half,
/// kept separate from the process reads so the message text is directly testable without
/// spawning a process. ALWAYS names `addr` (spec 62 Notes: "other platforms still get the
/// held-address report" - a bind failure must never surface as a bare, unexplained exit). When
/// the holder's pid is known, names it; when its state is ALSO known, names that too. A `T`/`t`
/// (stopped) holder gets the explicit diagnosis this criterion exists for: a stopped listener
/// keeps the port bound - the kernel still completes the TCP handshake into its backlog - but
/// its process never calls `accept()`, so a client HANGS instead of getting a clean refusal;
/// naming the fix (resume or kill that pid) rather than leaving the operator to guess why the
/// port looks phantom-held.
fn format_held_port(addr: SocketAddr, holder: Option<(u32, Option<char>)>) -> String {
    match holder {
        None => format!("address {addr} is already in use (holding process not found)"),
        Some((pid, Some('T' | 't'))) => format!(
            "address {addr} is already in use by pid {pid}, which is STOPPED - a stopped \
             listener keeps the port bound but its process never accepts a connection; resume \
             or kill pid {pid} to free the port"
        ),
        Some((pid, Some(state))) => {
            format!("address {addr} is already in use by pid {pid} (state {state})")
        }
        Some((pid, None)) => {
            format!("address {addr} is already in use by pid {pid} (state not discoverable)")
        }
    }
}

/// The impure half of the HELD-PORT DIAGNOSIS (spec 62, criterion 3): discover whatever this
/// machine's process interface can prove about the process holding `addr`'s port, and render it
/// via [`format_held_port`]. `pub` - `cmd_dash` (`src/cli/dashboard.rs`) is the one production caller,
/// reporting THIS as the `Err` it surfaces when [`bind_singleton`] finds the address genuinely
/// held by a non-dash process (a real rigger dash already on this address resolves to
/// `AlreadyServing` instead, so a caller only ever reaches this on a genuine conflict). Because
/// that precondition already holds at the call site (the OS itself confirmed `AddrInUse`), a
/// `None` holder here is safe to render as [`format_held_port`]'s "already in use (holding
/// process not found)" - occupancy is already a given, the process interface has merely failed
/// to attribute it. Built on [`describe_held_port_if_confirmed`], whose `None` this arm is the
/// ONE place allowed to promote to that wording, precisely because this caller's precondition
/// licenses it and no other caller's does. Best-effort throughout: an OS the process interface
/// cannot read, or a holder that exits mid-scan, degrades to the "holding process not found"
/// report - never a panic and never a bare, unexplained exit (spec 62 Notes).
pub fn describe_held_port(addr: SocketAddr) -> String {
    describe_held_port_if_confirmed(addr).unwrap_or_else(|| format_held_port(addr, None))
}

/// The raw `(pid, rendered message)` pair [`describe_held_port_if_confirmed`] resolves from a
/// SINGLE process discovery - exposed separately (spec 62 round 4 fix,
/// adj-u62c3r3-verdict-reject-child-self-attribution) because a caller sometimes needs the
/// discovered pid ITSELF, not only the human-readable message about it: a caller that spawned
/// its own dash and saw no bind within its startup window must tell a genuinely competing
/// external process apart from its OWN just-spawned child having merely bound the port slower
/// than that window allows - a distinction only the raw pid (compared against the spawn's
/// already-known pid), never the rendered message text, can carry.
/// Splitting this out is also what lets [`describe_held_port_if_confirmed`] and this function
/// share the exact same discovery rather than each re-running [`pid_holding_port`] independently:
/// two scans of a live, mutable process table could in principle disagree (a holder can appear or
/// vanish between them); one discovery, consumed both ways, cannot.
///
/// `None` under the identical "nothing independently confirmed" gate as
/// [`describe_held_port_if_confirmed`] - see that function's doc for why an unconfirmed holder
/// must never be promoted to a claim.
pub fn held_port_holder(addr: SocketAddr) -> Option<(u32, String)> {
    let pid = pid_holding_port(addr.port())?;
    Some((pid, format_held_port(addr, Some((pid, process_state(pid))))))
}

/// A message-only view of [`held_port_holder`]'s `(pid, message)` pair - defined in terms of it
/// (round 4) so the two can never drift apart. This keeps the spec 62 round 3 fix
/// (adj-u62c3r2-verdict-reject-non-addrinuse-mislabel) gate intact: `None` when nothing can be
/// independently confirmed holding `addr`'s port through the process interface
/// ([`pid_holding_port`]), `Some` with
/// the full pid/state message when something can - never asserting occupancy [`held_port_holder`]
/// has not itself confirmed.
///
/// `pub` (cross-crate: `src/main.rs` is a separate binary crate that depends on this library) -
/// its production caller chain is [`describe_held_port`] -> `cmd_dash`'s manual `rigger dash` CLI
/// arm (`src/cli/dashboard.rs`), reached only AFTER `bind_singleton` has itself already confirmed a
/// genuine `AddrInUse` from that call's OWN bind attempt. The `None`-gates-a-claim discipline
/// lives in [`held_port_holder`], so a caller with no such upstream confirmation (a bind attempt
/// inside a detached child whose `io::Error` never reaches the parent, `Stdio::null()`, spec 44)
/// reaches the same gate by calling [`held_port_holder`] directly when it also needs the raw pid
/// (to rule out self-attribution; see [`held_port_holder`]'s own doc). This wrapper serves
/// [`describe_held_port`]'s already-confirmed case and any confirmed-precondition caller that
/// only needs the message, never the pid.
pub fn describe_held_port_if_confirmed(addr: SocketAddr) -> Option<String> {
    held_port_holder(addr).map(|(_, msg)| msg)
}

/// The loopback port embedded in a recorded dash URL (`http://127.0.0.1:<port>/`, the only
/// shape the dash-starting path writes - `src/cli/run.rs`'s `spawn_run_dashboard` formats it
/// this way). `None` for anything that does not
/// parse as `scheme://host:port...` with a valid `u16` port, so a malformed or foreign URL is
/// treated as unparseable rather than guessed at.
///
/// This is the ONE url-port parser shared by the library (`dash_status` below) and the `rigger`
/// binary's `watch_poll` (spec 69, round 11 architecture/adversary review,
/// `arch-u69c1-duplicate-url-port-parser`). `watch_poll` (`src/cli/mod.rs`) used to hand-roll a
/// second, DIVERGENT copy (`port_from_dash_url`, last-colon-in-the-whole-url) that only agreed
/// with this scheme-and-path-aware parser on the single documented no-path URL shape; it now
/// calls this fn directly instead. `pub`, not `pub(crate)`: the binary is a separate crate that
/// depends on this library crate, so a `pub(crate)` item here would be invisible to it.
pub fn url_port(url: &str) -> Option<u16> {
    let after_scheme = url.split("://").nth(1)?;
    let host_port = after_scheme.split('/').next().unwrap_or(after_scheme);
    host_port.rsplit_once(':')?.1.parse().ok()
}

/// The port-match-then-name-pid rule (spec 69, round 11 architecture/adversary review,
/// `arch-u69c1-pid-match-rule-duplicated-dash-status-watch-poll` /
/// `adv-u69c1-pid-match-duplication-verified-and-escalated`): a marker's `pid` is only ever
/// attributable to `port` when the marker's OWN port matches it - a marker naming some OTHER
/// dash's port carries a pid that belongs to an unrelated process, never this one's. `dash_status`
/// and `watch_poll` (`src/cli/mod.rs`) both need exactly this rule when deciding whether to name a
/// pid, so it is factored here as the crate's one implementation rather than each hand-rolling its
/// own copy (round 9's `adv-u69c1r9-watch-poll-dashprobe-diverges-from-dash-status-mismatch-
/// handling` was a real, adjudicator-upheld regression traced to exactly that duplication).
/// `pub`, not `pub(crate)`: `watch_poll` lives in the `rigger` BINARY, a separate crate from
/// this library, so `pub(crate)` here would not reach it.
pub fn pid_if_port_matches(marker: &DashMarker, port: u16) -> Option<u32> {
    (marker.port == port).then_some(marker.pid)
}

/// The truthful presentation of the dash breadcrumb `rigger status` shows (spec 69, criterion
/// 4: "`rigger status` never lies about the dash"). A recorded URL alone is not proof the dash
/// is still up - a crashed or killed process leaves the breadcrumb behind on disk - so this
/// weighs it against the per-project [`DashMarker`] and a serving predicate before deciding
/// what a caller may trust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DashStatus {
    /// No dash URL has ever been recorded for this project - nothing to show.
    Absent,
    /// A URL is recorded and shown: a probe of its own port PROVES something serves it, or it
    /// has no port to probe (not a URL rigger writes) and is left unverified.
    Serving(String),
    /// A probe PROVED the recorded URL's own port is not serving - the lie this criterion
    /// closes: the recorded URL is withheld, so an operator is never sent chasing it.
    NotServing {
        /// The pid a MATCHING marker names, when one is recorded (`Some`). A marker whose port
        /// names some OTHER dash never supplies this: its pid belongs to an unrelated process,
        /// not the one that used to serve this URL, so printing it would be a second lie in the
        /// other direction (round 3, adv-u69c4r2-mismatched-marker-still-trusts-a-dead-url).
        pid: Option<u32>,
    },
    /// Something holds the recorded URL's port but did not answer within the probe window: a
    /// busy dash, reported as such - never as dead, and never withheld as a stale breadcrumb.
    Unresponsive {
        /// The recorded URL.
        url: String,
        /// The pid a MATCHING marker names, as [`DashStatus::NotServing`] does.
        pid: Option<u32>,
    },
    /// The probe of the recorded URL's port failed on this side ([`DashAnswer::ProbeFailed`]):
    /// the failure is reported with its error - never as a busy dash and never as a dead one.
    ProbeFailed {
        /// The recorded URL.
        url: String,
        /// The pid a MATCHING marker names, as [`DashStatus::NotServing`] does.
        pid: Option<u32>,
        /// The probe's error text.
        error: String,
    },
}

/// Decide [`DashStatus`] from the two on-disk breadcrumbs and an injected port-serving probe
/// (spec 69, criterion 4). Pure, so both the trusted-URL and the caught-lie outcomes are
/// provable without a real dashboard process; the production caller (`rigger status`) injects
/// [`dash_answer_on`] directly.
///
/// The verdict always comes from probing the port embedded in `recorded_url`, marker or not:
/// `rigger run` removes its marker when it reaps its dash while the URL stays recorded. The
/// marker only supplies a pid to name, and only when its port matches the URL's (round 2,
/// adv-u69c4-dash-status-verifies-wrong-port): `dash.url` and `dash.marker` are separate
/// breadcrumbs, so a project can be left with breadcrumbs naming two different dashes.
///
/// Round 3 (adv-u69c4r2-mismatched-marker-still-trusts-a-dead-url): the round-2 fix stopped a
/// mismatched marker's OWN liveness standing in as proof about `recorded_url`, but then fell
/// back to filtering the marker to `None` and taking the SAME unconditional-trust branch a
/// genuinely absent marker then used - which is not "nothing to check": a marker that exists but
/// names a different dash is a positive signal something IS being tracked, it just cannot prove
/// THIS url. So a genuinely dead `recorded_url` paired with a mismatched-but-otherwise-live
/// marker sailed straight through as trusted, unverified.
pub fn dash_status(
    recorded_url: Option<String>,
    marker: Option<DashMarker>,
    port_serving: impl Fn(u16) -> DashAnswer,
) -> DashStatus {
    let Some(url) = recorded_url else {
        return DashStatus::Absent;
    };
    let Some(port) = url_port(&url) else {
        // A recorded URL this crate never wrote (foreign or malformed): no port to probe.
        return DashStatus::Serving(url);
    };
    // A pid is only ever named when the marker's port MATCHES this url's - a mismatched
    // marker's pid belongs to some other, unrelated dash and must never be printed as though it
    // were this url's. Shared with `watch_poll` (`src/cli/mod.rs`) via [`pid_if_port_matches`] so
    // the rule is implemented exactly once in the crate.
    let pid = marker.and_then(|m| pid_if_port_matches(&m, port));
    match port_serving(port) {
        DashAnswer::Serving => DashStatus::Serving(url),
        DashAnswer::Unresponsive => DashStatus::Unresponsive {
            url,
            pid: displayable_pid(pid),
        },
        DashAnswer::ProbeFailed(error) => DashStatus::ProbeFailed {
            url,
            pid: displayable_pid(pid),
            error,
        },
        DashAnswer::NotServing => {
            // Round 5 (adj-u62c1r4-verdict-reject-sentinel-pid-leaks-to-status): filtered HERE, at
            // the display construction site, never inside `pid_if_port_matches` itself, via the one
            // shared `displayable_pid` (see its doc for why). A pid of `UNATTRIBUTED_PID` names no
            // real process - a marker records it only to keep its PORT usable for idempotency, and
            // `UNATTRIBUTED_PID`'s doc says no reader may treat it as a real pid. Printing it
            // unfiltered here would render "marker names dead pid 0" for a process that was never
            // assigned that pid - a literal violation of spec 69 criterion 4's "never lies about
            // the dash" text.
            DashStatus::NotServing {
                pid: displayable_pid(pid),
            }
        }
    }
}

/// The self-reap decision for the machine-level SINGLETON dashboard (spec 50, criterion 5;
/// spec 62, criterion 5): given the count of registered instances currently LIVE, whether the
/// watcher has EVER observed a live instance, and whether a fresh AGENT liveness signal is
/// present, returns `true` iff the singleton should REAP ITSELF now - so a quiet machine leaves
/// no orphaned dash. This is the domain core the detached dash's watcher polls; the watcher owns
/// only the I/O (reading the machine-global instance registry, scanning the local project's
/// agent-liveness markers, sleeping, and exiting on `true`), so the DECISION is provable here
/// without a real dashboard process or a real run.
///
/// This RETARGETS spec 39's per-run trigger ("my run went idle") at the singleton ("NOTHING has
/// been registered or alive for the idle window"). The dash is no longer a per-run, per-project
/// process watching only its OWN run's liveness markers: it is one machine-level process that
/// serves every registered instance and outlives any single run, so its PRIMARY liveness signal
/// is the discovery [`crate::registry`], not one run's `agent-live` heartbeat. `live_instances`
/// is the length of [`crate::registry::read_live`], which already applies the idle window (an
/// instance counts as live only while its heartbeat is fresher than the window; a reader prunes
/// the rest), so "no live instance" means EVERY registered instance's heartbeat has aged past the
/// idle window and none was refreshed within it.
///
/// Spec 62 criterion 5 adds a SECOND, independent signal on top of that registry view: `rigger
/// progress` / `emit` / `result` couriers refresh the registry (spec 62 criterion 4), but an
/// agent's OWN liveness-marker touch (spec 10's heartbeat, e.g. mid-build with no courier call in
/// between) does not - so a registry that has genuinely aged out can still be sitting under a
/// project with a live, working agent. The idle judgment must see that agent, not just the
/// registry: it does, through `agent_live`.
///
/// - `live_instances`: how many registered instances are currently live (heartbeat within the idle
///   window). Greater than zero means at least one run - on THIS project or any other, local or a
///   shared store - is alive and needs the dash, so it keeps serving. This is what lets the
///   singleton SURVIVE one project's run ending while another's is still live: that other instance
///   keeps the count positive.
/// - `ever_seen_live`: whether the watcher has observed a live instance on any prior poll. This is
///   the startup-race guard, the direct analogue of spec 39's `run_started`: a singleton a run
///   just started reads zero live instances until that run writes its registry entry,
///   and it must NOT reap on those first empty polls before the entry lands. Once any live instance
///   has been seen, a return to zero is genuine machine idle and reaps. The safe direction on
///   uncertainty (never yet seen a live instance) is to keep serving. Scoped to the REGISTRY only
///   (unchanged by criterion 5): the agent-liveness signal has no analogous startup race to guard
///   (an absent marker degrades to `agent_live: false`, the same safe-to-check-again-next-poll
///   default the registry's own absent-directory read already uses).
/// - `agent_live`: whether the SAME liveness authority `rigger status` presents - a per-spawn
///   `agent-live` marker ([`rigger_driver::liveness::any_marker_fresh`]) - shows a fresh signal right now,
///   for the launching project OR (spec 62 criterion 5 round 2) ANY other currently- or
///   formerly-registered project the watcher has ever seen (`watch_and_self_reap_on_idle`'s own
///   doc comment covers the per-project derivation and its `known_roots` durability). `true`
///   withholds the reap even when the registry has genuinely gone quiet, because a live agent
///   working under a lapsed courier cadence - on this project or any other one the singleton
///   outlives - is still real work in flight. This function itself stays agnostic to WHERE the
///   signal came from; it takes one already-folded boolean.
///
/// A genuinely quiet machine - registry empty past the startup guard AND no fresh agent liveness
/// signal - reaps exactly as spec 50 criterion 5 always has.
pub fn should_reap_singleton(
    live_instances: usize,
    ever_seen_live: bool,
    agent_live: bool,
) -> bool {
    // Reap only once the watcher has seen a live instance, none remains live, AND no agent is
    // signalling liveness directly: a quiet machine. A positive count never reaps (a live run -
    // any project's - keeps the singleton serving); an empty registry that has never yet held a
    // live instance keeps serving (the startup guard); and a fresh agent liveness signal keeps
    // serving even once the registry itself has aged out (spec 62 criterion 5).
    ever_seen_live && live_instances == 0 && !agent_live
}

/// What the dash's data provider yields per request: the run's events, this run's progress
/// reports (spec 14), each in-flight spawn's liveness-marker age, what the log of questions
/// says of the run ([`Questions`]), and the repository root they were read at: the dash's own
/// project's, the attached instance's, or `None` for a selector that names no instance. A route
/// that reads the run branch reads it at that root over those run events ([`serve_on`]), never at
/// the root of a second resolve. The run's context subgraph is no part of it: only `/api/state`
/// draws one, through its own provider. Factored into a `type` so the provider signature stays
/// readable across the server, its callers, and the tests.
pub type DashInputs = (
    Vec<Event>,
    Vec<Event>,
    HashMap<String, u64>,
    Questions,
    Option<String>,
);

/// The questions open about the run's spec, whichever run asked them, `None` for a run with no
/// spec (spec 201). They fold over every run's questions, which no other view of the dash reads,
/// so they are answered only when called, by a run ready to merge
/// ([`ledger::RunState::release_ready`]), and never by a poll of an unfinished one.
pub type OpenQuestions = Box<dyn FnOnce() -> Option<Vec<questions::Asked>>>;

/// What the log of questions, read beside the run's own events, says of the run: the questions
/// open about its spec ([`OpenQuestions`]) and each piece waiting for a question that holds it,
/// or going on with its answer ([`questions::waiting`], spec 202). Both read every run's questions, one
/// asked before the run started and one another live run's record is to included, which the run's own
/// events do not hold; `asked_before` holds those records ([`questions::before_the_run`]), which the
/// console page's own fold reads with the run's, each in its place on the log.
pub struct Questions {
    pub open: OpenQuestions,
    pub waiting: BTreeMap<String, questions::Waiting>,
    pub asked_before: Vec<Event>,
}

impl Questions {
    /// The questions of a run read with no log of them beside it, which say nothing.
    pub fn none() -> Questions {
        Questions {
            open: Box::new(|| None),
            waiting: BTreeMap::new(),
            asked_before: Vec::new(),
        }
    }
}

/// What the dash says of a run beyond the run's own events: the ready-to-release handoff of a done
/// run (spec 38, criterion 3), from the run branch and the serving command's fallback
/// release-target base, what the log of questions says of the run ([`Questions`]), and whether the
/// run's work is merged into a base, which takes the handoff back (spec 206).
pub struct Release<'a> {
    pub run_branch: &'a str,
    pub base: &'a str,
    pub questions: Questions,
    /// Whether the run of these events is merged into this base, asked only of a done run.
    pub merged: &'a dyn Fn(&[Event], &str) -> bool,
}

impl<'a> Release<'a> {
    /// A release over a run read with no log of the questions beside it, which says nothing of
    /// them, and with no repository to find it merged in.
    pub fn unasked(run_branch: &'a str, base: &'a str) -> Release<'a> {
        Release {
            run_branch,
            base,
            questions: Questions::none(),
            merged: &|_, _| false,
        }
    }
}

/// One row of the dash's LANDING view (spec 50, criterion 3): a registered rigger instance the
/// operator can ATTACH to. It is the presentation projection of a [`crate::registry::Instance`],
/// carrying only what the page needs to label and select it - and CREDENTIAL-FREE by
/// construction, because the registry entry it is built from is already redacted (the shared
/// endpoint passed through [`crate::eventstore::endpoint_label`] at registration, never a raw
/// connection string). The `id` is the OPAQUE selector the client echoes back on
/// `?instance=<id>` to attach the run/graph views to this instance's stores.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceView {
    /// The registry entry's stable id - the token the client puts on `?instance=` to attach.
    pub id: String,
    /// The project's stream-namespace identity, shown as the instance's name.
    pub project: String,
    /// The project root on disk, so two same-named projects are still told apart.
    pub root: String,
    /// `local` (an embedded sqlite log) or `shared` (a server backend) - drives the label/icon.
    pub kind: String,
    /// The CREDENTIAL-FREE store label: the local sqlite path, or the bare `scheme://host:port`
    /// of a shared endpoint. Taken verbatim from the already-redacted registry entry.
    pub store: String,
    /// Whole seconds since this instance last heartbeat (0 when the stamp is in the future under
    /// clock skew) - the page shows it as freshness / sorts the live ones first.
    pub age_secs: u64,
    /// Whether this is the dash's own project, the one its console shows.
    pub open: bool,
}

/// Project the live registry entries into the landing view's rows (spec 50, criterion 3), sorted
/// deterministically (by project, then root) because its production caller's
/// [`crate::registry::read_live_no_prune`] (like its pruning sibling `read_live`) returns entries
/// in an unspecified filesystem order. Pure and credential-free: every field is copied from the
/// already-redacted [`crate::registry::Instance`], so no connection secret can reach the view.
/// `open` is the [`id`](crate::registry::Instance::id) of the dash's own project, over its folder
/// and store; no row is [`open`](InstanceView::open) where none of these entries has it.
pub fn instance_views(
    instances: &[crate::registry::Instance],
    now_ms: u64,
    open: &str,
) -> Vec<InstanceView> {
    use crate::registry::StoreIdentity;
    let mut views: Vec<InstanceView> = instances
        .iter()
        .map(|i| {
            let (kind, store) = match &i.store {
                StoreIdentity::Local { path } => ("local", path.clone()),
                StoreIdentity::Shared { endpoint } => ("shared", endpoint.clone()),
            };
            let id = i.id();
            InstanceView {
                open: id == open,
                id,
                project: i.project.clone(),
                root: i.root.clone(),
                kind: kind.to_string(),
                store,
                age_secs: now_ms.saturating_sub(i.heartbeat_ms) / 1000,
            }
        })
        .collect();
    views.sort_by(|a, b| a.project.cmp(&b.project).then_with(|| a.root.cmp(&b.root)));
    views
}

/// The `/api/instances` body (spec 50, criterion 3): the landing list of registered instances as
/// a JSON array of [`InstanceView`]. A tiny hand-built wrapper so the endpoint has no extra DTO,
/// mirroring [`events_json`].
pub fn instances_json(instances: &[InstanceView]) -> String {
    serde_json::json!({ "instances": instances }).to_string()
}

// ---------------------------------------------------------------------------
// View DTOs. These live HERE, not on the projection types: adding `Serialize` to
// `metrics::Metrics` / `ledger::RunState` / `contextgraph::Graph` would make the dash a
// co-owner of modules it only reads. Translating their public fields into these plain
// serde structs keeps the dash a thin adapter and the projections' blast radius clean.
// ---------------------------------------------------------------------------

/// The whole `/api/state` payload: one snapshot of the run, assembled from the four
/// projections. The page tails the run's events separately ([`events_json`]).
#[derive(Debug, Serialize)]
pub struct StateView {
    /// Unix seconds when this snapshot was built (client shows it as the freshness clock).
    pub generated_at: u64,
    /// The highest global event position folded into this snapshot - the cursor a live
    /// client can poll `/api/events?since=` from.
    pub position: Position,
    pub run: RunView,
    pub metrics: MetricsView,
    /// One current-blocker line per unfinished unit (spec 19a, unit 1). Folded by the SHARED
    /// [`blocker`] classifier that `rigger status` also renders, so the two surfaces show the
    /// SAME lines. Deterministically ordered (units lexically).
    pub blockers: Vec<BlockerView>,
    /// The live pending frontier + fixpoint/halt, reused verbatim from
    /// [`spawn::step_result`] (already `Serialize`).
    pub step: spawn::Step,
    /// The live per-agent view (spec 14): for each in-flight spawn, what it is doing now, how
    /// long since its last activity and heartbeat, and its last store milestone - the present
    /// view that fills the milestone-to-milestone blackout. Empty when nothing is in flight or
    /// no progress store was supplied.
    pub activity: Vec<AgentActivity>,
    pub graph: GraphView,
    /// The run-tree SPINE (spec 30 c3): the run projected as
    /// `spec -> unit -> stage -> role -> agent`, with the collapse/expand hints and live
    /// status the page renders. One root per spec (typically one).
    pub tree: Vec<TreeNode>,
    /// The ready-to-release handoff (spec 38, criterion 3): present ONLY when the run is done
    /// (every unit integrated, every deferred gate passed), naming the run branch, the
    /// release-target base, the integrated-unit count, the PR command, and the open questions about
    /// the run's spec - so the dash and `rigger status` surface the SAME handoff from the SAME
    /// authority ([`ledger::RunState::release_ready`]). Absent (`None`) for a run that is not done, so an
    /// unfinished run surfaces no release-ready signal here either, and for one whose work is
    /// merged into its base ([`Release::merged`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_ready: Option<ledger::ReleaseReady>,
}

/// The ledger projection, flattened for the wire.
#[derive(Debug, Serialize)]
pub struct RunView {
    pub spec_defect: bool,
    pub deferred_gate_failed: bool,
    pub units: Vec<UnitView>,
    /// Unit ids currently awaiting a human (a `ManualReview` with the unit not yet
    /// terminal) - the other half of the action-needed inbox alongside escalations. Read
    /// verbatim from [`ledger::RunState::manual_review`]; the dash does not fold it.
    pub manual_review: Vec<String>,
}

/// One current-blocker line (spec 19a, unit 1), from the shared [`blocker::Blocker`].
/// `line` is the exact one-liner `rigger status` also prints, so the two surfaces cannot
/// drift; `subject` and `kind` are the same value pre-split for the page's table + styling.
#[derive(Debug, Serialize)]
pub struct BlockerView {
    /// The subject: a unit id.
    pub subject: String,
    /// A short kind tag for grouping/styling (e.g. `building`, `escalated`).
    pub kind: String,
    /// The kind's description, without the subject prefix.
    pub detail: String,
    /// The full shared render (`<subject>: <detail>`) - identical to the `rigger status`
    /// line for the same blocker.
    pub line: String,
}

/// One unit's lifecycle, from [`ledger::Unit`].
#[derive(Debug, Serialize)]
pub struct UnitView {
    pub id: String,
    pub spec_criterion: String,
    pub status: String,
    pub depends_on: Vec<String>,
    pub attempts: u32,
    pub commit: String,
    pub branch: String,
    pub evidence: BTreeMap<String, String>,
    /// The spec-defect stop this unit carries ([`ledger::Unit::spec_defect_reason`], spec 112
    /// criterion 5), empty for every other unit: the reason the page's spec-defect block prints.
    pub spec_defect_reason: String,
    /// What a unit waiting for a question waits on, or who answered one that went on
    /// ([`questions::Waiting::line`], spec 202), empty for every other unit: the line the page's
    /// inbox prints for a unit handed back.
    pub waiting: String,
}

/// The metrics projection, with the two derived ratios materialized for the client.
#[derive(Debug, Serialize)]
pub struct MetricsView {
    pub units_started: u64,
    pub first_pass_clean: u64,
    pub units_escalated: u64,
    /// Reviews classified as APPROVE by [`metrics::project`] (a `reviewed` transition).
    pub review_approve: u64,
    /// Reviews classified as REJECT by [`metrics::project`] (a loop-back `UnitFailed`).
    pub review_reject: u64,
    /// `grep-fallback:` progress lines recorded during this run, counted by
    /// [`metrics::grep_fallbacks`] over the run's progress slice (spec 58): the standing signal
    /// of how often an agent still reached for grep over the graph. Carried in the
    /// review-outcomes data so the fallback rate is visible run-over-run.
    pub grep_fallbacks: u64,
    pub first_pass_yield: f64,
    pub escalation_rate: f64,
    pub gates: Vec<GateView>,
}

/// One gate's remediation tally (fail is the remediation signal).
#[derive(Debug, Serialize)]
pub struct GateView {
    pub gate: String,
    pub pass: u64,
    pub fail: u64,
    pub total: u64,
}

/// The decisions and findings reachable in the context subgraph around the run.
#[derive(Debug, Serialize)]
pub struct GraphView {
    pub decisions: Vec<DecisionView>,
    pub findings: Vec<FindingView>,
    /// What the read these were drawn from describes (spec 6.1), or why it read no graph; absent
    /// when no store was opened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<GraphLabelView>,
}

/// A [`GraphLabel`] on the wire: `{"read": "<label>"}` or `{"unread": "<reason>"}`.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GraphLabelView {
    Read(String),
    Unread(String),
}

impl From<&GraphLabel> for GraphLabelView {
    fn from(label: &GraphLabel) -> Self {
        match label {
            GraphLabel::Read(l) => GraphLabelView::Read(l.to_string()),
            GraphLabel::Unread(reason) => GraphLabelView::Unread(reason.clone()),
        }
    }
}

/// A decision node; `superseded` is true when a currently-valid `SUPERSEDES` edge points
/// at it (so the page strikes it through), read straight from the context graph rather
/// than re-folding supersession here.
#[derive(Debug, Serialize)]
pub struct DecisionView {
    pub id: String,
    pub summary: String,
    pub superseded: bool,
}

/// A review-finding node from the context graph.
#[derive(Debug, Serialize)]
pub struct FindingView {
    pub id: String,
    pub summary: String,
    pub by: String,
    pub unit: String,
}

/// The rationale leaves attached to ONE node (spec 55): the node id echoed, and its leaves sorted
/// deterministically. Only ever produced for a node that carries AT LEAST ONE leaf - a node with no
/// rationale is absent from the batch (the client badges only the nodes that have any; spec 55
/// "batched per request for the visible nodes that have any"), so this shape never carries an empty
/// `leaves`.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct NodeRationale {
    /// The node whose rationale these leaves are (echoed so the client keys the badge to it).
    pub node: String,
    /// The node's rationale leaves, sorted by `(kind, id)` so the same graph yields byte-identical
    /// output every request. Always non-empty (see [`NodeRationale`]).
    pub leaves: Vec<RationaleLeaf>,
}

/// The `/api/graph?explain=<id>[,<id>...]` batch body (spec 55, the rationale overlay data path): the
/// per-node rationale for the VISIBLE nodes the client asked about, in ONE request. Only the nodes
/// that carry any rationale appear, ordered by node id - so the client renders a "why" badge exactly
/// on the nodes that have leaves and nowhere else. A distinct response shape from the neighborhood /
/// overview / drill, served over the SAME lazy whole-graph provider `/api/graph` already reads, never
/// the state poll. Built by [`rationale_batch`], a pure read over the already-projected graph.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RationaleBatch {
    /// The nodes that carry rationale, ordered by node id (deterministic). Empty when NONE of the
    /// requested nodes carries a decision / finding / lesson - the graceful empty a project with no
    /// decisions degrades to, never an error.
    pub nodes: Vec<NodeRationale>,
}

/// The SUBJECT x LENS re-projection body (spec 55 c1): a SELECTED subject re-grained at a lens's
/// altitude, in place, rather than switched to a whole-graph overview. Built by [`reproject`] from
/// the subject's MEMBER SET (a concept's `REALIZES` members; a community's members; a file's
/// members by `query::member_file`; a single entity is its own set), re-bucketed under the requested lens - by
/// coupling community under [`Lens::Code`], by derived concept under [`Lens::Concepts`], by DISTINCT
/// DEFINING FILE under [`Lens::Files`]. A pure read over the already-projected graph: no store touch,
/// no new event type. Deterministic by construction, so the same graph + subject + lens yield a
/// byte-identical body.
#[derive(Debug, Serialize, PartialEq, Eq, Default)]
pub struct Reprojection {
    /// The re-grained subject's id, echoed so the panel labels the view and its back link (the
    /// re-projection's analogue of [`Neighborhood::seed`]).
    pub subject: String,
    /// The re-bucketed member set as [`Cluster`] super-nodes, ordered deterministically by
    /// [`Cluster::key`]: coupling-community buckets under [`Lens::Code`], concept buckets under
    /// [`Lens::Concepts`], and DISTINCT DEFINING FILE buckets under [`Lens::Files`] (the same
    /// renderer draws them as the whole-graph overview's clusters).
    pub clusters: Vec<Cluster>,
    /// The symmetric cross-bucket coupling edges AMONG the member set (the same [`ClusterEdge`] fold
    /// the overview uses, restricted to member-to-member edges), ordered by `(from, to)`.
    pub edges: Vec<ClusterEdge>,
    /// The member-set size (every member, resolved or not), so the panel reports the re-grain size -
    /// NOT the whole-graph node count.
    pub total: usize,
    /// The MARKED-UNRESOLVED members (spec 55 c1 honesty rule, extended by spec 63 c3's FILES-LENS
    /// PURITY), set only under [`Lens::Files`]: a bare placeholder member whose name resolves to
    /// MORE THAN ONE call-target definition (or to none) cannot be attributed to a single defining
    /// file, so it is surfaced here - each carrying its SORTED candidate definition ids - rather
    /// than folded into the WRONG file bucket its (referencing-file) id would encode; a member
    /// naming NO file under its kind's arm of `node_file` is surfaced here too, with an EMPTY
    /// candidate frontier, rather than folded into its raw storage-schema KIND as a cluster label.
    /// Ordered by member id. Empty (and omitted from the JSON) under [`Lens::Code`] /
    /// [`Lens::Concepts`] and for a fully-resolvable FILES re-grain, so those bodies stay lean.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unresolved: Vec<UnresolvedMember>,
    /// The member ids flagged SHARED (spec 55 c2): a member realizing MORE THAN ONE concept folds
    /// under its PRIMARY concept (criterion 1, so it appears ONCE) and is listed here, so the panel
    /// marks a multi-bucket member rather than silently duplicating or hiding it - the re-projection's
    /// twin of the drill's per-node `shared` flag. Sorted by member id. Always empty (and omitted from
    /// the JSON) under [`Lens::Code`] (a node carries at most one community) and [`Lens::Files`] (files
    /// never share), so those bodies stay lean.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<String>,
    /// The full BUCKET count when a WIDE re-grain was capped to [`CLUSTER_RENDER_BUDGET`] (spec 55 c2):
    /// the largest buckets are kept (ties by key), the cross-bucket edges are pruned to the kept set,
    /// and this carries M so the panel captions "showing N of M". Absent (`None`, omitted from the
    /// JSON) for an at/under-budget re-grain, so a present `truncated` unambiguously means the cell was
    /// capped - mirroring [`Neighborhood::truncated`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<usize>,
    /// The documented empty-CELL message (spec 55 c2), set under a DERIVED lens when the member set
    /// folds into NO bucket at all: [`REPROJECT_NO_COMMUNITY`] under [`Lens::Code`] (the criterion-1
    /// kind-fallback clusters still render, so this caption is ADDITIVE there - the defined-but-empty
    /// cell is explained, never blanked), [`REPROJECT_NO_CONCEPT`] under [`Lens::Concepts`] (criterion
    /// 4's purity is TOTAL - no own-kind fallback - so whenever this fires `clusters` is genuinely
    /// empty, the caption the ONLY explanation for the blank cell there, not merely additive), or
    /// [`REPROJECT_FILES_UNRESOLVED`] under [`Lens::Files`] (spec 63 c3, when every member is
    /// unresolvable and `clusters` is genuinely empty). Under a derived lens whose grain text names no
    /// grain, [`rigger_domain::community::NotAGrain`]'s sentence, with no cluster, whatever the
    /// subject. Otherwise absent (`None`, omitted from the JSON) whenever any member DID fold into a
    /// bucket, and for an UNKNOWN subject (an empty member set) under every lens - a different,
    /// already-documented degenerate-but-defined cell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<String>,
    /// The grain a derived lens displays ([`Lens::grain`]), as the overview states it; absent under
    /// [`Lens::Files`] and when the lens's text names no grain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grain: Option<String>,
}

/// One MARKED-UNRESOLVED member of a FILES re-projection (spec 55 c1): a bare placeholder
/// whose entity-name has NOT exactly one call-target definition, so it cannot be honestly attributed
/// to a single defining file. `candidates` carries the SORTED ids of the call-target definitions
/// sharing the name (empty when no call target of the name is known to the graph) - the frontier a human re-seeds on, never a silent
/// wrong attribution. Mirrors the directed-call view's frontier honesty (spec 52), applied to
/// re-projection.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct UnresolvedMember {
    /// The bare placeholder member's id (the call target in its referencing file's namespace).
    pub id: String,
    /// The SORTED ids of the call-target definitions sharing the member's entity-name: MORE THAN
    /// ONE (the ambiguous case) or ZERO (no call target of the name the graph knows).
    pub candidates: Vec<String>,
}

/// One node in the run-tree SPINE (spec 30 c3): the run projected as
/// `spec -> unit -> stage -> role -> agent`, each node carrying its live status plus the
/// collapse/expand hints the client renders. It is a plain serde DTO built HERE from the
/// existing projections; dash.html renders the tree HTML client-side and `dash.rs` never
/// emits it (the spec-30 render boundary: `dash.rs` ships JSON, the page draws it).
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct TreeNode {
    /// The node's display label (spec id, unit id, stage name, role, or agent handle).
    pub label: String,
    /// The spine level: `spec` | `unit` | `stage` | `role` | `agent` | `driver`. A `driver`
    /// node is the single collapsed line for a stage the driver runs itself (Gates, Integrate).
    pub kind: String,
    /// The node's live status, rolled up from its subtree (`running` / `done` / `failed`
    /// for the machinery levels; the unit's own live status - `building` / `reviewing` /
    /// `reject-recurrence` / `integrated` / `escalated` / `waiting` / ... - for a unit node).
    pub status: String,
    /// True when this level has exactly one child, so the client renders it collapsed: a
    /// single-child level carries no navigational choice.
    pub auto_collapse: bool,
    /// True when this node lies on the path to a RUNNING leaf (a spawn parked without a
    /// result), so the client auto-expands it and the operator lands on the live work.
    pub auto_expand: bool,
    /// The live courier "doing" line for a RUNNING agent with no recorded result (spec 14's
    /// `latest_activity`), folded onto its tree node so the spine subsumes the old
    /// live-agent-activity panel without losing it; [`progress::STARTING`] while the agent has
    /// no such line. An agent whose latest result is a liveness fault runs without one. A unit
    /// waiting for a question carries the questions it waits on here instead, and one that went
    /// on who answered them (spec 202). Absent on every other node.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    pub children: Vec<TreeNode>,
}

/// One event on the `/api/events` feed: a generic, per-type-agnostic view (position,
/// type, and a truncated payload) so the feed adapts over the raw log with no
/// event-specific logic.
#[derive(Debug, Serialize)]
pub struct EventView {
    pub position: Position,
    #[serde(rename = "type")]
    pub type_: String,
    pub summary: String,
}

/// The `/api/console/definition` fold (spec 94, criterion 2, Design's "the definition's
/// stage and gate names"): the distinct workflow stage names this run's own
/// `SpawnRequested` events actually used, and the distinct gate names this run's own
/// `GateVerdict`s actually recorded (the same names [`MetricsView::gates`] aggregates) -
/// both READ from this run's own recorded events, never from a loaded `workflow.yml`
/// (see `d-u94c2-definition-names`: this endpoint's provider chain carries no `Config`).
/// Sorted, so the wire shape is deterministic regardless of recording order.
#[derive(Debug, Serialize)]
pub struct ConsoleDefinitionView {
    pub stages: Vec<String>,
    pub gates: Vec<String>,
}

/// One progress line on `/api/console/snapshot` (Design, THE SNAPSHOT: "its progress lines
/// with times"). `position` is this line's own position in the SEPARATE progress store (not
/// a console-event position), which [`serve_console_stream`]'s own delta tracking reuses so
/// a reconnect never resends a line the snapshot already carried.
#[derive(Debug, Serialize)]
pub struct ConsoleProgressView {
    pub id: String,
    pub activity: String,
    pub position: Position,
    pub recorded_at: u64,
}

/// The `/api/console/snapshot` body (spec 94, criterion 2: THE SNAPSHOT AND THE STREAM).
/// `events` is [`CONSOLE_EVENT_TYPES`]-filtered and carries console-core's own wire shape
/// (`d-u94c2-wire-event-shape`: `{"type":..,"data":..,"position":..}`), so the served page
/// hands this list straight to the wasm core's `fold_reset` with no reshaping. Deliberately
/// absent (see `d-u94c2-snapshot-field-scope`, never fabricated): per-spawn usage totals and
/// turn counts (no transcript ingestion exists in this codebase yet - spec 99), a per-serve
/// action token (spec 97's guarded actions do not exist yet), and a liveness/wall-clock
/// bound (would need `Config` threaded into the dash's provider chain).
#[derive(Debug, Serialize)]
pub struct ConsoleSnapshotView {
    pub run_id: String,
    pub spec: String,
    pub base: String,
    pub events: Vec<serde_json::Value>,
    /// The records of questions of other runs ([`Questions::asked_before`]) in the shape of `events`,
    /// which the page hands `fold_reset` to read with them (spec 202).
    pub asked_before: Vec<serde_json::Value>,
    pub progress: Vec<ConsoleProgressView>,
    pub liveness: HashMap<String, u64>,
    pub definition: ConsoleDefinitionView,
    /// The highest position among `events` (0 for an empty run) - the cursor a client
    /// passes straight to `GET /api/console/stream?since=` to resume with no gap.
    pub head: Position,
    /// The highest position on the run's progress stream, its records of other types than a
    /// `progress` line included (0 for an empty run) - the cursor a client
    /// passes straight to `GET /api/console/stream?progress_since=` to resume with no gap,
    /// mirroring `head`/`since=` (`adj-u94c2-verdict-reject-progress-floor-race`: the
    /// stream's own floor MUST come from this cursor, never from whatever its first live
    /// poll happens to observe, or a line recorded between this snapshot and that poll is
    /// silently lost).
    pub progress_head: Position,
}

/// The `/api/console/agents` body (spec 302): the agents at work now in the current run, as
/// `rigger status` lists them, and the moment their ages are counted back from, in Unix seconds.
#[derive(Debug, Serialize)]
pub struct AgentsView {
    pub as_of: u64,
    pub agents: Vec<AgentView>,
}

/// One agent of [`AgentsView`]: what `rigger status --json` prints of it, and the role its id names
/// ([`spawn::spawn_role`]), which its `stage` need not say.
#[derive(Debug, Serialize)]
pub struct AgentView {
    pub role: String,
    #[serde(flatten)]
    pub activity: AgentActivity,
}

impl AgentsView {
    /// The agents at work at `now` in the run of `events`, by the fold `rigger status` prints
    /// ([`progress::consolidate`]). `liveness_ages` are the wall-clock ages the dash's provider
    /// reads ([`DashInputs`]); each is shown as status shows it, the part of it outside the run's
    /// holds.
    pub fn of(
        events: &[Event],
        progress_events: &[Event],
        liveness_ages: &HashMap<String, u64>,
        now: SystemTime,
    ) -> Result<Self, serde_json::Error> {
        let holds = liveness::hold_intervals(events, now);
        let outside_holds = (liveness_ages.iter())
            .map(|(id, age)| {
                let touched = now - Duration::from_secs(*age);
                let silent = liveness::silent_time(touched, now, &holds, &[], None);
                (id.clone(), silent.as_secs())
            })
            .collect();
        let agents = progress::consolidate(events, progress_events, &outside_holds, now)?;
        Ok(AgentsView {
            as_of: unix_seconds(now),
            agents: (agents.into_iter())
                .map(|activity| AgentView {
                    role: spawn::spawn_role(&activity.id).to_string(),
                    activity,
                })
                .collect(),
        })
    }
}

/// The `/api/console/runs` body (spec 212): the project's runs, latest first, and what stands of
/// the episode archive their plans were read from.
#[derive(Debug, Serialize)]
pub struct RunsView {
    pub archive: Archive,
    pub runs: Vec<RunRowView>,
}

/// One run of [`RunsView`]: a [`RunRow`](rigger_domain::run::list::RunRow) whose start is in Unix
/// seconds, which the page reads out in its reader's own zone.
#[derive(Debug, Serialize)]
pub struct RunRowView {
    pub id: Option<String>,
    pub set_out: SetOut,
    pub started: u64,
    pub count: Count,
}

impl RunsView {
    /// The runs `events` holds, `archive` being what stands of the archive that read was joined
    /// with.
    pub fn of(events: &[Event], archive: Archive) -> Self {
        let runs = runs_of(events, &archive).into_iter().map(|row| RunRowView {
            id: row.id,
            set_out: row.set_out,
            started: unix_seconds(row.started),
            count: row.count,
        });
        RunsView {
            runs: runs.collect(),
            archive,
        }
    }
}

/// The `/api/console/workflow` body (spec 302): the workflow the project declares, as much of it as
/// the Theater draws a run in, its stages in the order of their names.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowView {
    pub stages: Vec<DeclaredStage>,
}

impl WorkflowView {
    /// `workflow`, the stage that fans out being the one the conductor expands into pieces.
    pub fn of(workflow: &Workflow) -> Self {
        let template = first_stage_named(&workflow.stages, is_fan_out_template);
        let stages = (workflow.stages.iter())
            .map(|(name, stage)| DeclaredStage {
                name: name.clone(),
                needs: stage.needs.clone(),
                fans_out: template.as_ref() == Some(name),
            })
            .collect();
        WorkflowView { stages }
    }
}

/// The `/api/console/run` body (spec 301), the heading of an open run: whether it is its
/// clone's latest run, and the list of runs ([`RunsView`]) with that run alone, so its row and its heading
/// agree, but that the latest run's count never waits on the archive ([`OpenedRun::may_hold_more`]).
#[derive(Debug, Serialize)]
pub struct OpenedRunView {
    pub latest: bool,
    #[serde(flatten)]
    pub list: RunsView,
}

impl OpenedRunView {
    pub fn of(run: &OpenedRun) -> Self {
        OpenedRunView {
            latest: run.latest,
            list: RunsView {
                archive: run.archive.clone(),
                ..RunsView::of(&run.events, run.may_hold_more().clone())
            },
        }
    }
}

/// The `/api/console/run/account` body (spec 301): the short account of an open run
/// ([`rigger_domain::run::opened::account`]), beside whether it is its clone's latest run and what
/// stands of the archive.
#[derive(Debug, Serialize)]
pub struct AccountView {
    pub latest: bool,
    pub archive: Archive,
    pub asked: SetOut,
    pub plan: Plan,
    /// How many of the run's records the account is told from do not decode, so that it leaves them
    /// out.
    pub unread: usize,
    pub pieces: Vec<PieceView>,
}

/// One piece of [`AccountView`], its time in Unix seconds, `null` where nothing moved it.
#[derive(Debug, Serialize)]
pub struct PieceView {
    pub id: String,
    pub own_step: bool,
    pub stood: Stood,
    pub at: Option<u64>,
}

impl AccountView {
    pub fn of(run: &OpenedRun) -> Self {
        let account = account(run);
        let pieces = account.pieces.into_iter().map(|piece| PieceView {
            id: piece.id,
            own_step: piece.own_step,
            stood: piece.stood,
            at: piece.at.map(unix_seconds),
        });
        AccountView {
            latest: run.latest,
            archive: run.archive.clone(),
            asked: account.asked,
            plan: account.plan,
            unread: account.unread,
            pieces: pieces.collect(),
        }
    }
}

/// The `/api/console/run/story` body (spec 301): what happened in an open run, in order
/// ([`story_of`]), with whether it is its clone's latest run and what stands of the archive its
/// records were read from.
#[derive(Debug, Serialize)]
pub struct RunStoryView {
    pub latest: bool,
    pub archive: Archive,
    pub plan_recorded: bool,
    pub unread: usize,
    pub lines: Vec<StoryLineView>,
}

/// One line of [`RunStoryView`], its time in Unix seconds, which the page reads out in its reader's
/// own zone.
#[derive(Debug, Serialize)]
pub struct StoryLineView {
    pub at: u64,
    #[serde(flatten)]
    pub told: Told,
}

impl RunStoryView {
    pub fn of(run: &OpenedRun) -> Self {
        let story = story_of(&run.events);
        let lines = story.lines.into_iter().map(|line| StoryLineView {
            at: unix_seconds(line.at),
            told: line.told,
        });
        RunStoryView {
            latest: run.latest,
            archive: run.archive.clone(),
            plan_recorded: story.plan_recorded,
            unread: story.unread,
            lines: lines.collect(),
        }
    }
}

/// The `/api/console/run/feed` body (spec 301): a part of an open run's feed ([`feed::part`]), beside
/// whether the run is its clone's latest and what stands of the archive.
#[derive(Debug, Serialize)]
pub struct FeedView {
    pub latest: bool,
    pub archive: Archive,
    pub lines: Vec<FeedLineView>,
    pub more: bool,
}

/// One line of [`FeedView`], its time in Unix seconds.
#[derive(Debug, Serialize)]
pub struct FeedLineView {
    pub at: u64,
    #[serde(flatten)]
    pub line: FeedLine,
    /// All the words of its record, in a saved copy alone and where the line is cut.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
}

impl FeedView {
    /// The lines of `run`'s feed past the position `after` that hold `text`.
    pub fn of(run: &OpenedRun, after: Option<Position>, text: &str) -> Self {
        let part = feed::part(run, after, text);
        let lines = part.lines.into_iter().map(|line| (line, None));
        Self::holding(run, lines, part.more)
    }

    /// Every line of `run`'s feed, each one that is cut with all its words.
    fn whole(run: &OpenedRun) -> Self {
        let lines = feed::every_line(run).map(|(line, words)| {
            let words = line.cut.then_some(words);
            (line, words)
        });
        Self::holding(run, lines, false)
    }

    fn holding(
        run: &OpenedRun,
        lines: impl Iterator<Item = (FeedLine, Option<String>)>,
        more: bool,
    ) -> Self {
        let lines = lines.map(|(line, words)| FeedLineView {
            at: unix_seconds(line.at),
            line,
            words,
        });
        FeedView {
            latest: run.latest,
            archive: run.archive.clone(),
            lines: lines.collect(),
            more,
        }
    }
}

/// The `/api/console/owed` body (spec 213): the project's open obligations, oldest first, as they
/// stood at `as_of`, in Unix seconds, `bound`, the line that says past what age one is overdue or
/// why none is marked, and `questions`, how many questions about a spec are open.
#[derive(Debug, Serialize)]
pub struct OwedView {
    pub as_of: u64,
    pub bound: String,
    pub questions: usize,
    pub obligations: Vec<OwedRowView>,
}

/// One open obligation of [`OwedView`]: what is owed, by whom, why, what closes it, its age in
/// whole seconds, and whether it is overdue.
#[derive(Debug, Serialize)]
pub struct OwedRowView {
    pub id: String,
    pub summary: String,
    pub owner: String,
    pub reason: String,
    pub closes: String,
    pub age: u64,
    pub overdue: bool,
}

impl OwedView {
    /// `open`, folded at `now`, each judged against `bound`, which `bound_line` says, beside
    /// `questions` open.
    pub fn of(
        open: Vec<Obligation>,
        questions: usize,
        now: SystemTime,
        bound: Option<Duration>,
        bound_line: String,
    ) -> Self {
        let rows = open.into_iter().map(|obligation| OwedRowView {
            overdue: obligations::overdue(obligation.age, bound),
            age: obligation.age.as_secs(),
            id: obligation.id,
            summary: obligation.summary,
            owner: obligation.owed.owner,
            reason: obligation.owed.reason,
            closes: obligation.owed.closes,
        });
        OwedView {
            as_of: unix_seconds(now),
            bound: bound_line,
            questions,
            obligations: rows.collect(),
        }
    }
}

/// What a request asks of the memory's list (spec 304).
#[derive(Debug, Default)]
pub struct MemoryAsked {
    pub narrowing: Narrowing,
    /// How many rows the page shows already, which the answer lists beside the next.
    pub shown: usize,
}

impl MemoryAsked {
    /// What the query of `target` asks. A key that stands for one choice alone counts whatever its value.
    fn of(target: &str) -> Self {
        let named = |key| query_param(target, key).map(percent_decode);
        let chosen = |key| query_param(target, key).is_some();
        let narrowing = Narrowing {
            historical: chosen("historical"),
            kind: named("kind"),
            run: (named("run").map(|id| RecordedIn::Run { id }))
                .or_else(|| chosen("outside").then_some(RecordedIn::Outside))
                .or_else(|| chosen("unrecorded").then_some(RecordedIn::NotRecorded)),
            part: (named("part").map(PartNamed::Within))
                .or_else(|| chosen("no_part").then_some(PartNamed::Nowhere)),
        };
        MemoryAsked {
            narrowing,
            shown: named("shown").and_then(|n| n.parse().ok()).unwrap_or(0),
        }
    }
}

/// The `/api/console/memory` body (spec 304): of the project's decisions, lessons and findings, those a
/// request asks for ([`MemoryAsked`]), newest first and [`groups::LISTED`] more than the page shows already.
#[derive(Debug, Serialize)]
pub struct MemoryView {
    pub records: Vec<MemoryRowView>,
    /// How many records fit, listed or not.
    pub fit: usize,
    /// How many would, asked for no kind, no run and no part.
    pub of: usize,
    /// How many of the memory's records are in force, and how many are historical.
    pub in_force: usize,
    pub historical: usize,
    /// The runs the memory's records name, the one with the newest record first.
    pub runs: Vec<String>,
}

/// One record as a list of the memory shows it: its kind, its id, its whole summary, when it was
/// recorded, in Unix seconds, the run it is of, and why it is historical, `null` for one in force.
#[derive(Debug, Serialize)]
pub struct MemoryRowView {
    pub kind: &'static str,
    pub id: String,
    pub summary: String,
    pub at: u64,
    pub run: RecordedIn,
    pub mark: Option<MarkView>,
}

/// Why a record is historical, in the words `rigger peers` gives ([`sidecar::Label`]), and the decision
/// that superseded it, `null` where those words name none.
#[derive(Debug, Serialize)]
pub struct MarkView {
    pub reason: String,
    pub by: Option<ReplacedBy>,
}

impl MemoryView {
    pub fn of(memory: &Sidecar, asked: &MemoryAsked) -> Self {
        let narrowed = memory.narrowed(&asked.narrowing);
        let most = asked.shown.saturating_add(groups::LISTED);
        let Listed { total, shown } = Listed::first(narrowed.records, most);
        MemoryView {
            records: shown.into_iter().map(MemoryRowView::of).collect(),
            fit: total,
            of: narrowed.of,
            in_force: narrowed.in_force,
            historical: narrowed.historical,
            runs: narrowed.runs,
        }
    }
}

impl MemoryRowView {
    pub fn of(record: Remembered<'_>) -> Self {
        let mark = match record.peer.label {
            sidecar::Label::Live => None,
            sidecar::Label::Historical(reason) => Some(MarkView {
                reason,
                by: record.replaced_by,
            }),
        };
        MemoryRowView {
            kind: record.peer.noun,
            id: record.peer.id,
            summary: record.peer.summary,
            at: unix_seconds(record.event.recorded_at),
            run: RecordedIn::of(record.event),
            mark,
        }
    }
}

/// The `/api/console/memory/record` body (spec 304): every record of the memory whose id is `id`, the
/// newest first, none where no record carries it.
#[derive(Debug, Serialize)]
pub struct RecordView {
    pub id: String,
    pub records: Vec<RecordedView>,
}

/// One record as its own page shows it: what a list says of it, who recorded it, the steps to its
/// latest replacement and the other decisions that replaced it ([`sidecar::Replacements`]), what it
/// replaced, `null` where it says it replaced nothing, and the places it names.
#[derive(Debug, Serialize)]
pub struct RecordedView {
    #[serde(flatten)]
    pub row: MemoryRowView,
    #[serde(flatten)]
    pub recorder: Recorder,
    pub steps: Vec<RecordRefView>,
    pub others: Vec<RecordRefView>,
    pub replaces: Option<RecordRefView>,
    pub places: Vec<PlaceView>,
}

/// Another record, by its id, and whether the memory holds one of that id.
#[derive(Debug, Serialize)]
pub struct RecordRefView {
    pub id: String,
    pub listed: bool,
}

/// A place a record names: as it writes it, the id that names ([`referenced_id`]), and where that
/// stands in the code, `null` for the id of a record of the memory.
#[derive(Debug, Serialize)]
pub struct PlaceView {
    pub named: String,
    pub id: String,
    pub code: Option<Standing>,
}

impl RecordView {
    /// The records of `memory` whose id is `id`. `places` says where each place of the ids it is handed
    /// stands in the code, or why none can be told, and is asked once for all the places these records
    /// name that are no record's id, and not at all where there is none.
    pub fn of(
        memory: &Sidecar,
        id: &str,
        places: impl FnOnce(&[String]) -> Result<Vec<Standing>, String>,
    ) -> Self {
        let all = memory.memory();
        let held: HashSet<String> = all.iter().map(|r| r.peer.id.clone()).collect();
        let records: Vec<Remembered> = all.into_iter().filter(|r| r.peer.id == id).collect();
        let (stand, _) = standings_of(&records, &held, places);
        Self::told(memory, &held, &stand, id.to_string(), records)
    }

    /// The records of every id `memory` holds, each as [`Self::of`] answers them. `places` is asked once
    /// for all of them; where it cannot tell, why is the answer.
    fn of_each(
        memory: &Sidecar,
        places: impl FnOnce(&[String]) -> Result<Vec<Standing>, String>,
    ) -> Result<Vec<Self>, String> {
        let all = memory.memory();
        let held: HashSet<String> = all.iter().map(|r| r.peer.id.clone()).collect();
        let (stand, untold) = standings_of(&all, &held, places);
        if let Some(why) = untold {
            return Err(why);
        }
        let mut of_id: BTreeMap<String, Vec<Remembered>> = BTreeMap::new();
        for record in all {
            let of_its_id = of_id.entry(record.peer.id.clone()).or_default();
            of_its_id.push(record);
        }
        let told = |(id, records)| Self::told(memory, &held, &stand, id, records);
        Ok(of_id.into_iter().map(told).collect())
    }

    /// `records`, those of `memory` whose id is `id`: `held` are the ids it holds, and `stand` says where
    /// each place they name that is none of those stands in the code.
    fn told(
        memory: &Sidecar,
        held: &HashSet<String>,
        stand: &HashMap<String, Standing>,
        id: String,
        records: Vec<Remembered>,
    ) -> Self {
        let refer = |id: String| RecordRefView {
            listed: held.contains(&id),
            id,
        };
        let recorded = |record: Remembered<'_>| {
            let replaced = memory.replacements(&record);
            let place = |named: &str| {
                let id = referenced_id(named);
                PlaceView {
                    named: named.to_string(),
                    id: id.to_string(),
                    code: stand.get(id).cloned(),
                }
            };
            RecordedView {
                recorder: record.recorder(),
                steps: replaced.steps.into_iter().map(refer).collect(),
                others: replaced.others.into_iter().map(refer).collect(),
                replaces: record.replaces.clone().map(refer),
                places: places_of(&record).into_iter().map(place).collect(),
                row: MemoryRowView::of(record),
            }
        };
        RecordView {
            id,
            records: records.into_iter().map(recorded).collect(),
        }
    }
}

/// The ids `records` name as places that are none of `held`, the ids of the memory's records, each once.
fn places_to_tell(records: &[Remembered], held: &HashSet<String>) -> Vec<String> {
    let mut named = HashSet::new();
    (records.iter().flat_map(places_of))
        .map(referenced_id)
        .filter(|place| !held.contains(*place) && named.insert(*place))
        .map(str::to_string)
        .collect()
}

/// Where each place `records` name that is none of `held` ([`places_to_tell`]) stands in the code, as
/// `places` says, which is not asked where there is none. Where it cannot tell, each stands untold, and
/// why is given beside them.
fn standings_of(
    records: &[Remembered],
    held: &HashSet<String>,
    places: impl FnOnce(&[String]) -> Result<Vec<Standing>, String>,
) -> (HashMap<String, Standing>, Option<String>) {
    let asked = places_to_tell(records, held);
    if asked.is_empty() {
        return (HashMap::new(), None);
    }
    let (stand, untold) = match places(&asked) {
        Ok(stand) => (stand, None),
        Err(why) => {
            let each = Standing::Untold { why: why.clone() };
            (vec![each; asked.len()], Some(why))
        }
    };
    (asked.into_iter().zip(stand).collect(), untold)
}

/// The places `record` names, as it writes them, each once, a blank one left out.
fn places_of<'r>(record: &'r Remembered<'_>) -> Vec<&'r str> {
    let mut places: Vec<&str> = Vec::new();
    for place in record.places.iter().filter(|p| !p.trim().is_empty()) {
        if !places.contains(&place.as_str()) {
            places.push(place);
        }
    }
    places
}

/// One record as a part's page lists it.
#[derive(Debug, Serialize)]
pub struct PartRecordView {
    #[serde(flatten)]
    pub record: MemoryRowView,
    /// Whether it names the part itself.
    pub names_part: bool,
}

impl PartRecordView {
    /// The `/api/console/part/records` body (spec 304): the records of `memory` that concern the part
    /// `id` ([`Sidecar::of_part`]), as many as the `shown` the page has and [`part::LISTED`] more, and how
    /// many do.
    pub fn listed(memory: &Sidecar, id: &str, shown: usize) -> Listed<Self> {
        let records = memory.of_part(id);
        let rows = records
            .into_iter()
            .map(|(names_part, record)| PartRecordView {
                record: MemoryRowView::of(record),
                names_part,
            });
        Listed::first(rows, shown.saturating_add(part::LISTED))
    }
}

// ---------------------------------------------------------------------------
// Builders: projections -> view DTOs.
// ---------------------------------------------------------------------------

/// Assemble the `/api/state` snapshot from an ordered slice of run events and a
/// pre-fetched context [`Graph`]. Pure and side-effect free, so it is unit-testable
/// against a seeded slice with no socket, store, or repo.
///
/// `configured_max_retries` is `defaults.max_retries` (the caller's config, unresolved): the
/// `#n/max` bound a `reject-recurrence` current-blocker line names when the unit's failure
/// carries no stamped bound (one an older binary wrote); every failure the conductor records
/// carries the bound it escalates that unit at, which the line names. `release` is what the
/// ready-to-release handoff names (spec 38, criterion 3), threaded from the serving command, with
/// the pieces waiting for a question, which read as waiting on it, and those that went on with
/// its answer, which read as answered (spec 202).
#[allow(clippy::too_many_arguments)]
pub fn build_state(
    events: &[Event],
    graph: &Graph,
    graph_label: Option<&GraphLabel>,
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    configured_max_retries: u32,
    release: Release<'_>,
) -> Result<StateView, serde_json::Error> {
    let run = ledger::project(events)?;
    // The ready-to-release handoff (spec 38, criterion 3): `Some` only on a done run whose work is
    // not merged (spec 206), from the SAME authority `rigger status` reads, so the two surfaces
    // cannot drift. The release-target
    // base is the one PERSISTED on this run's RunStarted (read from the same `events`), so the
    // dash names the base the run actually anchored on - the auto-started dash inherits only the
    // environment and so cannot see the run's `--base` flag. `release.base` (the serving command's
    // env/default resolution) is the fallback for a run started before base persistence existed.
    let effective_base =
        crate::run::current_run_base(events).unwrap_or_else(|| release.base.to_string());
    let Questions { open, waiting, .. } = release.questions;
    let release_ready = run
        .release_ready(release.run_branch, &effective_base, open)
        .filter(|_| !(release.merged)(events, &effective_base));
    let m = metrics::project(events);
    let step = spawn::step_result(events)?;
    // The live per-agent view, folded from the frontier + this run's progress + the marker
    // ages the caller read. `now` is the wall clock (like `generated_at` below), so the
    // snapshot's activity ages are as of when it was built.
    let activity =
        progress::consolidate(events, progress_events, liveness_ages, SystemTime::now())?;

    let units = run
        .units
        .values()
        .map(|u| UnitView {
            id: u.id.clone(),
            spec_criterion: u.spec_criterion.clone(),
            status: u.status.as_str().to_string(),
            depends_on: u.depends_on.clone(),
            attempts: u.attempts,
            commit: u.commit.clone(),
            branch: u.branch.clone(),
            evidence: u.evidence.clone(),
            spec_defect_reason: u.spec_defect_reason().unwrap_or_default().to_string(),
            waiting: waiting
                .get(&u.id)
                .map(questions::Waiting::line)
                .unwrap_or_default(),
        })
        .collect();

    let gates = m
        .gates
        .iter()
        .map(|(gate, c)| GateView {
            gate: gate.clone(),
            pass: c.pass,
            fail: c.fail,
            total: c.total(),
        })
        .collect();

    let metrics_view = MetricsView {
        units_started: m.units_started,
        first_pass_clean: m.first_pass_clean,
        units_escalated: m.units_escalated,
        review_approve: m.review_approve,
        review_reject: m.review_reject,
        // Counted off the SEPARATE progress slice (the same one the live activity view folds),
        // never the run stream - so the run-stream projections stay byte-identical (spec 58).
        grep_fallbacks: metrics::grep_fallbacks(progress_events),
        first_pass_yield: m.first_pass_yield(),
        escalation_rate: m.escalation_rate(),
        gates,
    };

    // The current-blocker lines, from the SHARED classifier `rigger status` also renders
    // (over the same projected run). `from_state` reuses the `run` we
    // already projected above rather than re-projecting. The raw blockers are also the run
    // tree's live-status source, so we classify ONCE and reuse (no second derivation).
    let raw_blockers = blocker::from_state(&run, configured_max_retries, &waiting);
    let blockers = raw_blockers
        .iter()
        .map(|b| BlockerView {
            subject: b.subject().to_string(),
            kind: b.kind_tag().to_string(),
            detail: b.line(),
            line: b.full_line(),
        })
        .collect();

    // The run-tree spine (spec 30 c3): projected from the same `run`, the same live blocker
    // classification, the recorded spawns, and the same live agent activity (folded onto
    // running agents) - a thin adapter, no re-derivation.
    let tree = build_run_tree(events, &run, &raw_blockers, &activity)?;

    Ok(StateView {
        generated_at: now_unix(),
        position: events.iter().map(|e| e.position).max().unwrap_or(0),
        run: RunView {
            spec_defect: run.spec_defect,
            deferred_gate_failed: run.deferred_gate_failed,
            units,
            // Read straight from the ledger projection (folded by `ledger::project`); the
            // dash does not re-derive the inbox, keeping this a thin adapter.
            manual_review: run.manual_review,
        },
        metrics: metrics_view,
        blockers,
        step,
        activity,
        graph: GraphView {
            label: graph_label.map(GraphLabelView::from),
            ..build_graph_view(graph)
        },
        tree,
        release_ready,
    })
}

/// Translate a context [`Graph`] into the decisions/findings the page renders. A decision
/// is marked `superseded` when a currently-valid `SUPERSEDES` edge targets it - the graph
/// keeps such edges valid (only the superseded decision's GOVERNS edges are invalidated),
/// so this is a faithful read of the graph's own supersession, not a re-derivation.
fn build_graph_view(graph: &Graph) -> GraphView {
    let superseded: std::collections::BTreeSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.rel == REL_SUPERSEDES)
        .map(|e| e.to.as_str())
        .collect();

    let mut decisions = Vec::new();
    let mut findings = Vec::new();
    for n in &graph.nodes {
        match n.kind.as_str() {
            KIND_DECISION => decisions.push(DecisionView {
                id: n.id.clone(),
                summary: n.attrs.get("summary").cloned().unwrap_or_default(),
                superseded: superseded.contains(n.id.as_str()),
            }),
            KIND_FINDING => findings.push(FindingView {
                id: n.id.clone(),
                summary: n.attrs.get("summary").cloned().unwrap_or_default(),
                by: n.attrs.get("by").cloned().unwrap_or_default(),
                unit: n.attrs.get("unit").cloned().unwrap_or_default(),
            }),
            _ => {}
        }
    }
    decisions.sort_by(|a, b| a.id.cmp(&b.id));
    findings.sort_by(|a, b| a.id.cmp(&b.id));
    GraphView {
        decisions,
        findings,
        label: None,
    }
}

/// The documented empty-CELL message a [`Lens::Files`] RE-PROJECTION (spec 63 c3, FILES-LENS PURITY)
/// carries when the member set is non-empty but resolves to NO file bucket at all - every member
/// either carries no file identity or is an unresolvable bare placeholder, so
/// `reproject_files` marks each one unresolved rather than mis-labeling it, and this caption explains
/// the resulting empty canvas instead of leaving it blank (mirroring [`REPROJECT_NO_COMMUNITY`] /
/// [`REPROJECT_NO_CONCEPT`]'s "never blanked" contract for the derived lenses). `unresolved` still
/// names every excluded member; this message is additive. `None` (the pre-existing cell) for an
/// UNKNOWN subject (an empty member set) - a different, already-documented degenerate-but-defined cell.
pub const REPROJECT_FILES_UNRESOLVED: &str = "no member resolves to a file";

/// Re-grain a SELECTED subject at a lens's altitude, in place (spec 55 c1): the SUBJECT x LENS
/// re-projection. Rather than switching to a whole-graph overview, this resolves the subject's MEMBER
/// SET at its own grain and re-buckets that set under the requested lens - so a concept flipped to the
/// Code lens shows its members grouped by coupling community, and flipped to Files shows the DISTINCT
/// DEFINING FILES those members resolve to. The two controls compose freely; a single entity is its
/// own member set, so the instrument composes rather than modes.
///
/// The MEMBER SET is read at the subject's grain from its OWN node kind: a [`KIND_CONCEPT`] resolves
/// to the nodes that `REALIZES` it; a [`KIND_COMMUNITY`] to the nodes `IN_COMMUNITY` it; a
/// [`KIND_FILE`] to its members, the named code entities `query::member_file` gives it; any other node (a single code entity / doc) is its own
/// singleton set; an unknown subject is the empty set (the documented empty cell, spec 55 c2). The
/// RE-BUCKET is the shared [`fold_buckets`] authority: coupling community under [`Lens::Code`],
/// derived concept under [`Lens::Concepts`], and the DISTINCT DEFINING FILE under [`Lens::Files`].
///
/// Under [`Lens::Files`] the fold resolves CROSS-GRAIN honestly ([`Reprojection::unresolved`]): a
/// member that is a real definition (or a doc / file path) folds under its own file; a BARE
/// cross-file placeholder (no `name` attr) resolves by its leaf to the call-target DEFINITION of
/// that leaf, of those its down-hop keeps when it is keyed by a qualified name - EXACTLY ONE
/// folds under that definition's file (standing in for it, not counted
/// again, when that definition is itself a member), MORE THAN ONE (or zero) is surfaced
/// as a marked-unresolved entry carrying the sorted candidate ids, never a wrong attribution to the
/// referencing file its id encodes; a member naming NO file under its kind's arm of [`node_file`]
/// is marked unresolved with an EMPTY frontier too, never folded to its raw storage-schema KIND
/// (spec 63 c3, FILES-LENS PURITY) - a member set that resolves to no file bucket at all carries
/// [`REPROJECT_FILES_UNRESOLVED`] rather than a blank canvas. A pure read over the
/// already-projected graph: no store touch, no new event type, and deterministic by construction.
pub fn reproject(graph: &Graph, subject: &str, lens: &Lens) -> Reprojection {
    let members = member_set(graph, subject);
    let mut re = match lens {
        Lens::Files => reproject_files(graph, subject, &members),
        Lens::Code { .. } | Lens::Concepts { .. } => {
            reproject_derived(graph, subject, lens, &members)
        }
    };
    // Spec 55 c2, the WIDE cell: cap the bucket list to the render budget UNIFORMLY across lenses, so
    // a re-grain over a huge subject (e.g. a concept whose members span hundreds of files) renders at
    // any size. `total` (the member-set size) is untouched; `truncated` carries the full bucket count.
    re.truncated = cap_clusters(&mut re.clusters, &mut re.edges);
    re.grain = lens.grain();
    re
}

/// Cap a re-projection's bucket list to [`CLUSTER_RENDER_BUDGET`] (spec 55 c2, the WIDE cell): keep
/// the LARGEST buckets (ties broken by key ascending, for a pick stable across polls), and PRUNE every
/// cross-bucket edge that touches a dropped bucket so none dangles. Returns `Some(full bucket count)`
/// for the panel's "showing N of M" caption when the cap fired, `None` when the re-grain already fit.
/// The kept buckets keep their by-key sort order ([`fold_buckets`] emits them sorted), so the capped
/// body is deterministic. Mirrors the [`cluster_detail`] drill's degree cap, at the bucket grain.
fn cap_clusters(clusters: &mut Vec<Cluster>, edges: &mut Vec<ClusterEdge>) -> Option<usize> {
    let total = clusters.len();
    if total <= CLUSTER_RENDER_BUDGET {
        return None;
    }
    // The kept keys: the budget's worth of largest buckets, ties by key ascending. Collected as owned
    // strings so the immutable borrow ends before the retains below mutate `clusters` / `edges`.
    let kept: BTreeSet<String> = {
        let mut ranked: Vec<&Cluster> = clusters.iter().collect();
        ranked.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
        ranked
            .into_iter()
            .take(CLUSTER_RENDER_BUDGET)
            .map(|c| c.key.clone())
            .collect()
    };
    clusters.retain(|c| kept.contains(&c.key));
    edges.retain(|e| kept.contains(&e.from) && kept.contains(&e.to));
    Some(total)
}

/// The RE-PROJECTION lens fold key for one node (spec 63 c1/c4, CODE-LENS and CONCEPTS-LENS PURITY,
/// the subjects-only rule, carried onto the [`reproject_derived`] surface - a DIFFERENT code path
/// from [`clustered_overview`] / [`cluster_detail`], which [`whole_graph_lens_key`] already gates):
/// under [`Lens::Code`] a node OUTSIDE [`KIND_CODE_ENTITY`] (a decision, a design-doc, ...) is
/// excluded outright (`None`) - a storage-schema kind name must never become a re-projected cluster
/// key either, exactly as it never becomes a whole-graph one. UNLIKE [`whole_graph_lens_key`], a
/// membership-less CODE entity keeps [`Buckets::key`]'s own kind-bucket fallback here: spec 55 c2's
/// nothing-dropped re-projection contract (a lone code-entity subject re-grained under the code lens
/// still renders its one `code-entity` bucket) is a distinct, already-settled requirement this purity
/// gate must not regress. Under [`Lens::Concepts`], by contrast, the gate is TOTAL - the same as
/// [`whole_graph_lens_key`]'s Concepts arm, and with NO own-kind fallback at all: a node folds ONLY
/// through genuine [`Buckets::membership`], regardless of its own kind, because kind is never a
/// filtering axis for concept membership (any kind may realize a concept), so there is no "own kind"
/// for Concepts to grandfather the way Code's code-entity fallback does. A membership-less node under
/// [`Lens::Concepts`] (any kind - a code entity, a decision, ...) therefore gets NO bucket here
/// either, exactly mirroring criterion 4's whole-graph fix.
fn reprojection_lens_key(buckets: &Buckets, node: &Node) -> Option<String> {
    if matches!(buckets.lens, Lens::Concepts { .. }) {
        return buckets
            .membership
            .get(node.id.as_str())
            .map(|b| (*b).to_string());
    }
    if matches!(buckets.lens, Lens::Code { .. }) && node.kind != KIND_CODE_ENTITY {
        return None;
    }
    buckets.key(node)
}

/// Re-bucket a member set under a DERIVED lens ([`Lens::Code`] / [`Lens::Concepts`]): fold each
/// member by its coupling community / derived concept through the shared [`fold_buckets`] authority,
/// restricted to the member set so cross-bucket edges among members weight the super-edges. `total`
/// is the member-set size, not the whole graph.
fn reproject_derived(graph: &Graph, subject: &str, lens: &Lens, members: &[&Node]) -> Reprojection {
    let buckets = Buckets::new(graph, lens);
    let bucket_label = bucket_label_index(graph, &buckets);
    // A grain text that names no grain folds no member; the empty state says why.
    let not_a_grain = lens.not_a_grain();
    let folded: &[&Node] = if not_a_grain.is_some() { &[] } else { members };
    let (mut clusters, edges) = fold_buckets(
        folded.iter().copied(),
        &graph.edges,
        |n| reprojection_lens_key(&buckets, n),
        // Every node of the subject's member set is a member of the bucket it folds to.
        |_| true,
        &bucket_label,
    );
    count_tests(&mut clusters, graph, &buckets);
    // Spec 55 c2, the EMPTY cell: when NO member folds into a derived (community/concept) bucket, the
    // cell is defined-but-empty. The kind-fallback clusters above still render (criterion 1, nothing
    // dropped); this message is the additive caption the panel shows. A single member with a derived
    // membership makes the cell full and clears the message - PROVIDED that membership actually landed
    // a cluster: a member `reprojection_lens_key` purity-excludes (spec 63 c1, a non-code-entity kind
    // under `Lens::Code`) contributes NO cluster at all, so its raw `buckets.membership` entry must not
    // count here either, or a sole purity-excluded realizer's genuine membership would wrongly read as
    // "full" while `clusters` stays empty - a blank, unexplained cell (round 2's own regression).
    let has_derived_bucket = folded.iter().any(|m| {
        reprojection_lens_key(&buckets, m).is_some()
            && buckets.membership.contains_key(m.id.as_str())
    });
    let empty_state = match not_a_grain {
        Some(bad) => Some(bad.to_string()),
        None => (!has_derived_bucket)
            .then(|| buckets.derived_texts().map(|t| t.no_membership.to_string()))
            .flatten(),
    };
    // Spec 55 c2, the SHARED member: a member realizing MORE THAN ONE concept folds under its PRIMARY
    // bucket above (appears once) and is flagged here. `members` is ascending-id ordered (member_set),
    // so the flagged list is sorted by construction; only the concepts lens ever populates it.
    let shared: Vec<String> = folded
        .iter()
        .filter(|m| buckets.is_shared(m.id.as_str()))
        .map(|m| m.id.clone())
        .collect();
    Reprojection {
        subject: subject.to_string(),
        clusters,
        edges,
        total: members.len(),
        unresolved: Vec::new(),
        shared,
        // The wide-cell cap and the grain are set once, uniformly, in `reproject`.
        truncated: None,
        empty_state,
        grain: None,
    }
}

/// Re-bucket a member set under [`Lens::Files`] to its DISTINCT DEFINING FILES, resolving cross-grain
/// honestly (spec 55 c1). Each member is resolved to a file key, or surfaced as marked-unresolved -
/// NEVER folded to a raw storage-schema name (spec 63 c3, FILES-LENS PURITY):
///
/// - a member that IS a definition (a non-empty `name` attr, [`node_name`]) or a doc / file
///   node folds under its OWN file ([`node_file`], read by its kind);
/// - a BARE cross-file code-entity placeholder (no `name` attr, or an empty one) resolves by its
///   leaf ([`node_leaf`](crate::contextgraph::query::node_leaf)) over the call-target DEFINITION
///   nodes sharing it (never a data member or a declaration, which folds under its own file as
///   every definition does), those its down-hop keeps for one keyed by a qualified name
///   ([`placeholder_candidates`]): EXACTLY ONE folds under that definition's file, and when that
///   definition is itself a member the placeholder stands in for it, carrying its edges but not
///   counted again; MORE THAN ONE (or zero) is marked-unresolved with the sorted candidate ids;
/// - a member naming NO file under its kind's arm of [`node_file`] (a decision, or a `::`-less code
///   entity) is marked unresolved too, with an EMPTY candidate frontier - the same honesty shape a
///   zero-candidate bare placeholder already carries - rather than falling back to its raw KIND as
///   a cluster/group label: no storage-schema name is ever a cluster key here, mirroring
///   [`whole_graph_lens_key`]'s identical rule for the whole-graph fold. Nothing is silently
///   DROPPED (`total` still counts it, and `unresolved` still names it), only never mis-labeled.
///
/// The resolved keys feed the shared [`fold_buckets`] authority (no bucket label under files), so the
/// file buckets are sized, dominant-kind coloured, and cross-file coupling edges weighted exactly as
/// every other lens. `total` is the member-set size (resolved or not).
fn reproject_files(graph: &Graph, subject: &str, members: &[&Node]) -> Reprojection {
    // Index every call-target code-entity DEFINITION by its leaf, for the conservative cross-file
    // resolution - the SAME index [`whole_graph_lens_key`] reads for the whole-graph fold.
    let defs_by_suffix = defs_by_entity_suffix(graph);

    // Resolve each member to a file key (or mark it unresolved). `resolved` is member-id -> file key
    // the fold reads back; `unresolved` collects the marked-unresolved frontiers; `stand_ins` holds
    // the placeholders whose one definition is itself a member.
    let member_ids: BTreeSet<&str> = members.iter().map(|m| m.id.as_str()).collect();
    let mut resolved: BTreeMap<&str, String> = BTreeMap::new();
    let mut unresolved: Vec<UnresolvedMember> = Vec::new();
    let mut stand_ins: BTreeSet<&str> = BTreeSet::new();
    for m in members {
        if is_placeholder(m) {
            // A bare placeholder resolves by its leaf, keeping those its down-hop keeps when it
            // is keyed by a qualified name; the honesty rule decides.
            let cands = placeholder_candidates(m, &defs_by_suffix);
            match cands.as_slice() {
                [only] => {
                    if let Some(file) = node_file(KIND_CODE_ENTITY, only) {
                        resolved.insert(m.id.as_str(), file.to_string());
                        if member_ids.contains(only) {
                            stand_ins.insert(m.id.as_str());
                        }
                        continue;
                    }
                    // A definition whose id names no file cannot attribute one: unresolved.
                    unresolved.push(UnresolvedMember {
                        id: m.id.clone(),
                        candidates: vec![(*only).to_string()],
                    });
                }
                _ => unresolved.push(UnresolvedMember {
                    id: m.id.clone(),
                    candidates: cands.iter().map(|c| (*c).to_string()).collect(),
                }),
            }
            continue;
        }
        // A definition / doc / file-path member folds under its OWN file; a member naming NO file
        // under its kind's arm of `node_file` is marked unresolved with an EMPTY frontier - the
        // honesty shape a zero-candidate bare placeholder already uses - never its raw KIND as a
        // cluster label (spec 63 c3: no storage-schema name is ever a cluster key or group label
        // here).
        match node_file(&m.kind, &m.id) {
            Some(file) => {
                resolved.insert(m.id.as_str(), file.to_string());
            }
            None => {
                unresolved.push(UnresolvedMember {
                    id: m.id.clone(),
                    candidates: Vec::new(),
                });
            }
        }
    }

    // Fold the resolved members into their file buckets through the shared authority; a member marked
    // unresolved has no key, so it is excluded from every bucket and edge. Files name themselves, so
    // there is no bucket label.
    let empty_label: BTreeMap<&str, &str> = BTreeMap::new();
    let (clusters, edges) = fold_buckets(
        members.iter().copied(),
        &graph.edges,
        |n| resolved.get(n.id.as_str()).cloned(),
        // Spec 119's member rule, within the subject: a placeholder whose one definition is itself
        // a member stands in for it, carrying its edges but not counted again. A placeholder whose
        // definition lies outside the subject is the subject's only hold on that file, so it
        // counts there, as every other resolved member counts in its file's bucket.
        |n| !stand_ins.contains(n.id.as_str()),
        &empty_label,
    );
    unresolved.sort_by(|a, b| a.id.cmp(&b.id));
    // Spec 63 c3's own "never blanked" re-check, mirroring `clustered_overview`'s round-4 post-fold
    // audit and `reproject_derived`'s `has_derived_bucket` gate at their own call sites: a NON-EMPTY
    // member set that resolves to NO file bucket at all (every member either carries no file identity
    // or is an unresolvable bare placeholder) would otherwise render a blank, unexplained canvas -
    // `unresolved` still names every excluded member, but the caption makes the empty canvas legible
    // without it. An EMPTY member set (the pre-existing spec 55 c2 unknown-subject cell) stays `None`:
    // that cell is defined-but-empty for a different, already-documented reason.
    let empty_state = (!members.is_empty() && clusters.is_empty())
        .then_some(REPROJECT_FILES_UNRESOLVED.to_string());
    Reprojection {
        subject: subject.to_string(),
        clusters,
        edges,
        total: members.len(),
        unresolved,
        // A files re-grain never shares, so the spec 55 c2 shared flag never applies here; the
        // wide-cell cap and the grain are set once, uniformly, in `reproject`.
        shared: Vec::new(),
        truncated: None,
        empty_state,
        grain: None,
    }
}

/// The RATIONALE OVERLAY BATCH (spec 55): the per-node rationale for a set of visible `nodes`, in one
/// pass over the graph. The requested ids are DEDUPED and iterated in sorted order (so the response
/// is deterministic regardless of the request's id order or repeats), and only the nodes that carry
/// AT LEAST ONE leaf appear - "the visible nodes that have any" - so the client badges exactly those.
/// Each node's leaves come from [`node_rationale`]. Pure over the already-projected `graph`.
pub fn rationale_batch(graph: &Graph, nodes: &[String]) -> Vec<NodeRationale> {
    // Dedup + deterministically order the requested ids (a `BTreeSet`), then attach each node's
    // leaves, keeping ONLY the nodes that carry any (the client badges only those).
    let requested: BTreeSet<&str> = nodes.iter().map(String::as_str).collect();
    requested
        .into_iter()
        .filter_map(|id| {
            let leaves = node_rationale(graph, id);
            (!leaves.is_empty()).then(|| NodeRationale {
                node: id.to_string(),
                leaves,
            })
        })
        .collect()
}

/// The `/api/graph?card=<id>` response body (spec 63 c2): the requested subject's [`Card`], or
/// `None` (serialized `null`) for an id the graph does not know - a distinct response shape from
/// the neighborhood / overview / drill / rationale-batch bodies, served over the SAME lazy
/// whole-graph provider `/api/graph` already reads, never the state poll.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CardResponse {
    pub card: Option<Card>,
}

/// A body the explorer draws graph nodes from, by the ids of the nodes it draws.
trait DrawsNodes: Serialize {
    fn drawn(&self) -> Vec<&str>;
}

/// A neighborhood, a drill or a call walk draws its `nodes` and its `referenced_not_called` sidecar.
impl DrawsNodes for Neighborhood {
    fn drawn(&self) -> Vec<&str> {
        (self.nodes.iter().chain(&self.referenced_not_called))
            .map(|n| n.id.as_str())
            .collect()
    }
}

/// A re-projection draws its unresolved and shared members as rows; its buckets are groups.
impl DrawsNodes for Reprojection {
    fn drawn(&self) -> Vec<&str> {
        (self.unresolved.iter().map(|u| u.id.as_str()))
            .chain(self.shared.iter().map(String::as_str))
            .collect()
    }
}

/// A card draws its subject, the file it names and its member chips.
impl DrawsNodes for CardResponse {
    fn drawn(&self) -> Vec<&str> {
        let Some(card) = &self.card else {
            return Vec::new();
        };
        let members = card.top_entities.iter().chain(&card.top_evidence);
        std::iter::once(card.id.as_str())
            .chain(card.file.as_deref())
            .chain(members.map(|m| m.id.as_str()))
            .collect()
    }
}

/// A drawn view's body: the view, and the ids of its drawn nodes ([`DrawsNodes::drawn`]) that are
/// test code, so the page marks them apart from product code. Omitted when none is - always so
/// with tests hidden - leaving the body byte-identical.
#[derive(Serialize)]
struct MarkedView<'v, V> {
    #[serde(flatten)]
    view: &'v V,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    test_nodes: Vec<&'v str>,
}

/// Serialize `view` as a [`MarkedView`], naming its drawn nodes that are test code ([`is_test`]) by
/// the graph nodes its answer read (`read`).
fn view_json<'r>(
    view: &impl DrawsNodes,
    read: impl IntoIterator<Item = &'r Node>,
) -> serde_json::Result<String> {
    let tests: BTreeSet<&str> = (read.into_iter())
        .filter(|n| is_test(n))
        .map(|n| n.id.as_str())
        .collect();
    let test_nodes: BTreeSet<&str> = (view.drawn().into_iter())
        .filter(|id| tests.contains(id))
        .collect();
    let test_nodes = test_nodes.into_iter().collect();
    serde_json::to_string(&MarkedView { view, test_nodes })
}

/// The `/api/graph` response body: the seeded [`neighborhood`] as JSON. When BOTH `from` and `to`
/// are given (the operator selected two nodes), the body also carries the QUERY-PATH between them
/// (spec 30 c6); with either absent the path stays empty and is omitted. Pure over the pre-fetched
/// graph; serialization of these plain view DTOs cannot realistically fail, but the `Result` keeps
/// the route's error handling uniform with [`state_json`].
pub fn graph_json(
    graph: &Graph,
    requested_seed: &str,
    effective_seeds: &[String],
    depth: i64,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<String, serde_json::Error> {
    // `effective_seeds` is the seed the client asked for (a single-element slice) UNLESS the route
    // re-pointed a run-tree unit click off the (now-absent) unit node onto that unit's content nodes
    // (spec 43); either way the response echoes `requested_seed`, the id the client selected.
    let mut n = neighborhood_of(graph, effective_seeds, requested_seed, depth);
    if let (Some(from), Some(to)) = (from, to) {
        n.path = path(graph, from, to);
    }
    // The seed's provenance (spec 30 c7): the events/decisions that produced the selected node,
    // riding the existing response so `explain(<seed>)` needs no new route param. Absent (omitted)
    // when the seed is not a graph node (a re-pointed unit id is not) - graceful, never an error.
    n.explain = explain(graph, requested_seed);
    // The SUBJECT VIEW's docked memory rail (spec 63 c5): the requested seed's governing
    // decisions/findings/concepts, riding the existing response so the rail needs no new route
    // param either - a pure separate read, so listing them adds no node to `n.nodes` above.
    // Folds over `effective_seeds` (the SAME set `neighborhood_of` above already walked), never
    // the raw `requested_seed` alone: a re-pointed run-tree unit click (spec 43) leaves
    // `requested_seed` a non-node id, so a single-node read over it would match nothing and the
    // rail would silently degrade to an indistinguishable all-empty state
    // (adv-u63c5-rail-lies-empty-for-a-repointed-unit-seed) instead of surfacing the unit's own
    // governing memory through its content nodes. A plain node click is unaffected:
    // `effective_seeds` is exactly `[requested_seed]` in that case, so this is byte-identical to
    // the old single-node call.
    n.memory = Some(memory_rail_of(graph, effective_seeds));
    view_json(&n, &graph.nodes)
}

// ---------------------------------------------------------------------------
// The DIRECTED-CALL views (spec 52 c4): `/api/graph?view=calls&dir=down|up|both`. A second seeded
// branch beside the neighborhood, dispatching to the store-side directed traversal
// `ContextGraph::calls` through the SAME spec-45 lazy direct-projection provider - never the state
// poll, never a second traversal implementation. The response reuses the [`Neighborhood`] shape with
// the additive `layer`/`frontier`/`back`/`referenced_not_called`/`dir` fields, so the layered
// left-to-right renderer draws it; an absent `view` keeps the neighborhood byte-identical.
// ---------------------------------------------------------------------------

/// The direction of a `view=calls` request (spec 52 c4): the execution path (`Down` - callees),
/// the call sites (`Up` - callers), or the flow through a centered seed (`Both`). Parsed from the
/// `dir=` query param, defaulting to the execution path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallDir {
    Down,
    Up,
    Both,
}

/// Parse the `dir=` query value into a [`CallDir`] (spec 52 c4). `up` and `both` select those
/// directions; every other value - including an absent param and an unrecognized string - defaults
/// to `down` (the execution path, "what does this call"), so the view is always well-defined.
fn parse_call_dir(dir: Option<&str>) -> CallDir {
    match dir {
        Some("up") => CallDir::Up,
        Some("both") => CallDir::Both,
        _ => CallDir::Down,
    }
}

/// Map one directed-traversal [`CallGraph`] node into a [`NeighborhoodNode`] the layered renderer
/// draws (spec 52 c4). `sign` is the LAYER x-ordinate multiplier: `+1` for a DOWN (callee) walk so
/// the seed sits at the LEFT, `-1` for an UP (caller) walk so it sits at the RIGHT; the seed itself
/// is layer 0 either way. The multi-candidate `frontier` marker rides through verbatim, and `degree`
/// is filled later from the merged edge set (a call node is never a god-node - the DAG is drawn by
/// layer, not by hub degree).
fn call_node_view(cn: &crate::contextgraph::CallNode, sign: i64) -> NeighborhoodNode {
    NeighborhoodNode {
        id: cn.node.id.clone(),
        kind: cn.node.kind.clone(),
        label: node_label(&cn.node),
        degree: 0,
        god: false,
        layer: Some(sign * cn.layer),
        frontier: cn.frontier.clone(),
        // A directed-call node is not a lens fold, so it is never a shared concept member.
        shared: false,
    }
}

/// Map one directed-traversal [`CallGraph`] edge into a [`NeighborhoodEdge`] (spec 52 c4), carrying
/// the recursion `back` marker the renderer draws as a distinct return arc.
fn call_edge_view(ce: &crate::contextgraph::CallEdge) -> NeighborhoodEdge {
    NeighborhoodEdge {
        from: ce.edge.from.clone(),
        to: ce.edge.to.clone(),
        rel: ce.edge.rel.to_string(),
        tier: ce.edge.tier.to_string(),
        back: ce.back,
    }
}

/// A file that references the seed's name but never calls it (spec 52 c4 - the UP sidecar), as a
/// flat [`NeighborhoodNode`] with no traversal metadata (it is not a walked node - no layer, no
/// frontier, no degree).
fn ref_node_view(n: &Node) -> NeighborhoodNode {
    NeighborhoodNode {
        id: n.id.clone(),
        kind: n.kind.clone(),
        label: node_label(n),
        degree: 0,
        god: false,
        layer: None,
        frontier: None,
        // A referenced-not-called sidecar node is not a lens fold, so never a shared concept member.
        shared: false,
    }
}

/// Build the `view=calls` response body (spec 52 c4) from the directed traversal's `CallGraph`(s) as
/// a [`Neighborhood`]-shaped view the layered left-to-right renderer draws. `down` is the callee walk
/// (present for `dir=down` and `dir=both`), `up` the caller walk (present for `dir=up` and
/// `dir=both`); the direction echoed on the body is inferred from which are present.
///
/// LAYERS are the SIGNED x-ordinate: a callee sits at `+hop` (so a DOWN walk draws the seed at the
/// LEFT), a caller at `-hop` (so an UP walk draws the seed at the RIGHT), the seed at 0 - so a
/// `dir=both` walk lays both flows around ONE centered seed in a SINGLE node array the existing SVG
/// emitter draws with no per-node side flag. When a node appears on BOTH sides (a mutual call), the
/// DOWN/callee placement wins (first-writer), so an id is drawn once; edges dedup by
/// `(from, to, rel)`. Nodes emit in `(layer, id)` order and edges in `(from, to, rel)` order, so the
/// same traversal yields a byte-identical body across polls. The UP `referenced_not_called` sidecar
/// rides through; a DOWN-only walk carries none.
fn calls_view(
    down: Option<&CallGraph>,
    up: Option<&CallGraph>,
    seed: &str,
    depth: i64,
) -> Neighborhood {
    let dir = match (down.is_some(), up.is_some()) {
        (true, true) => "both",
        (false, true) => "up",
        _ => "down",
    };

    // Merge the nodes into one id-keyed map: DOWN (callee, +layer) first so a mutual-call node keeps
    // its callee placement; UP (caller, -layer) fills only ids the DOWN side did not already place.
    let mut node_by_id: BTreeMap<String, NeighborhoodNode> = BTreeMap::new();
    if let Some(cg) = down {
        for cn in &cg.nodes {
            node_by_id
                .entry(cn.node.id.clone())
                .or_insert_with(|| call_node_view(cn, 1));
        }
    }
    if let Some(cg) = up {
        for cn in &cg.nodes {
            node_by_id
                .entry(cn.node.id.clone())
                .or_insert_with(|| call_node_view(cn, -1));
        }
    }

    // Merge the edges, deduped by (from, to, rel) so a mutual call drawn from both walks is one edge.
    let mut edge_by_key: BTreeMap<(String, String, String), NeighborhoodEdge> = BTreeMap::new();
    for cg in [down, up].into_iter().flatten() {
        for ce in &cg.edges {
            edge_by_key
                .entry((
                    ce.edge.from.clone(),
                    ce.edge.to.clone(),
                    ce.edge.rel.to_string(),
                ))
                .or_insert_with(|| call_edge_view(ce));
        }
    }
    let edges: Vec<NeighborhoodEdge> = edge_by_key.into_values().collect();

    // The honest in-view degree of each node (incident merged edges, a self-loop once) - the same
    // measure the neighborhood reports, so a node's degree is of what the panel actually draws.
    let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
    for e in &edges {
        *degree.entry(e.from.as_str()).or_default() += 1;
        if e.to != e.from {
            *degree.entry(e.to.as_str()).or_default() += 1;
        }
    }
    let mut nodes: Vec<NeighborhoodNode> = node_by_id.into_values().collect();
    for n in &mut nodes {
        n.degree = degree.get(n.id.as_str()).copied().unwrap_or(0);
    }
    // Emit in (layer, id) order: the renderer places x by layer, and a stable order keeps the body
    // byte-identical across polls. A call node always carries a layer, so the unwrap_or is unreached.
    nodes.sort_by(|a, b| {
        a.layer
            .unwrap_or(0)
            .cmp(&b.layer.unwrap_or(0))
            .then_with(|| a.id.cmp(&b.id))
    });

    // The "referenced but not called" sidecar is an UP-direction concept; carry it from the UP walk,
    // as flat FILE nodes (already sorted by id by the traversal).
    let referenced_not_called: Vec<NeighborhoodNode> = up
        .map(|cg| cg.referenced_not_called.iter().map(ref_node_view).collect())
        .unwrap_or_default();

    Neighborhood {
        seed: seed.to_string(),
        depth,
        nodes,
        edges,
        path: Vec::new(),
        explain: None,
        truncated: None,
        empty_state: None,
        dir: Some(dir.to_string()),
        referenced_not_called,
        // A directed-call view is not the plain seeded neighborhood; no memory rail (spec 63 c5).
        memory: None,
    }
}

/// Dispatch a `/api/graph?view=calls` request to the store-side directed traversal (spec 52 c4),
/// returning `Some(Response)` for a call view and `None` for every other `/api/graph` request (so
/// the caller falls through to the byte-identical neighborhood / overview / drill path).
///
/// The traversal runs through `calls_provider` - the SAME spec-45 lazy direct-projection provider
/// the whole-graph views use, opened only on a graph request, never on the state poll - so this
/// never materializes a second traversal. `dir=` picks the direction (default `down`); `depth=` is
/// clamped like the neighborhood ([`DEFAULT_GRAPH_DEPTH`] / [`MAX_GRAPH_DEPTH`]); `tier=` is the
/// confidence FLOOR passed straight to the traversal ([`TIER_INFERRED`] by default, excluding the
/// unresolved `ambiguous` tier until the caller opts it in). The `seed` is percent-decoded like the
/// neighborhood seed (a code-entity id carries `::` and `/`); an empty or missing seed degrades to
/// an empty view (the traversal seeds on real nodes only), never an error. `instance` is the
/// spec-50 attach selector threaded to the provider so the walk opens the SELECTED instance's store.
fn calls_route<G, C>(instance: Option<&str>, target: &str, calls_provider: &G) -> Option<Response>
where
    G: Fn(Option<&str>, &[String], Direction, i64, &str, Tests) -> C,
    C: Into<CallsRead>,
{
    if query_param(target, "view").map(percent_decode).as_deref() != Some("calls") {
        return None;
    }
    let seed = query_param(target, "seed")
        .map(percent_decode)
        .unwrap_or_default();
    let seeds = [seed.clone()];
    let depth = query_param(target, "depth")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(DEFAULT_GRAPH_DEPTH)
        .clamp(0, MAX_GRAPH_DEPTH);
    // The confidence FLOOR: the traversal maps an absent / unrecognized value to the resolvable
    // `inferred` floor itself, so passing the raw `tier=` (or the default) is safe.
    let floor = query_param(target, "tier")
        .map(percent_decode)
        .unwrap_or_else(|| TIER_INFERRED.to_string());
    let dir = parse_call_dir(query_param(target, "dir").map(percent_decode).as_deref());
    // The caller refuses a malformed `tests=` before this runs.
    let tests = tests_param(target).unwrap_or_default();

    let walk = |direction| -> CallsRead {
        calls_provider(instance, &seeds, direction, depth, &floor, tests).into()
    };
    let down = matches!(dir, CallDir::Down | CallDir::Both).then(|| walk(Direction::Down));
    let up = matches!(dir, CallDir::Up | CallDir::Both).then(|| walk(Direction::Up));

    let view = calls_view(
        down.as_ref().map(|r| &r.calls),
        up.as_ref().map(|r| &r.calls),
        &seed,
        depth,
    );
    // The walks' own nodes and sidecar files are the graph nodes this answer read.
    let read = [&down, &up].into_iter().flatten().flat_map(|r| {
        (r.calls.nodes.iter().map(|c| &c.node)).chain(&r.calls.referenced_not_called)
    });
    let body = view_json(&view, read);
    let labels = [down, up].into_iter().flatten().filter_map(|r| r.label);
    // Serializing these plain view DTOs cannot realistically fail; degrade a serialization error to
    // a 500 with the same shape the neighborhood route uses, so the panel never sees a torn body.
    let response = match body {
        Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
        Err(e) => Response::text(500, &format!("dash: calls projection failed: {e}")),
    };
    Some(response.labelled(labels))
}

// ---------------------------------------------------------------------------
// The run-tree spine (spec 30 c3): project the run into
// spec -> unit -> stage -> role -> agent, with collapse/expand hints and each node's live
// status. A thin adapter over the ledger projection, the shared blocker classifier, and the
// recorded spawns - it derives nothing those authorities already own.
// ---------------------------------------------------------------------------

/// Project the run into the tree the dash renders as its SPINE. One root per spec (units
/// group by their id's spec prefix); under each unit its present lifecycle stages; under each
/// worker stage the roles; under each role its agents (one per recorded spawn). `Gates` and
/// `Integrate` are run by the driver itself (no worker agent), so each collapses to a single
/// `driver` line instead of a node per sub-step.
///
/// Pure and side-effect free: it reads the already-projected `run`, the already-classified
/// live `blockers` (so a unit's status is the SAME line `rigger status` shows, never
/// re-derived here), and the recorded spawns in `events`. A spawn with no result - or whose
/// LATEST result is a liveness fault (the host launches such a spawn again) - is RUNNING, and the
/// whole path down to it is marked auto-expand; its answered / errored state is read per-spawn from
/// `spawn::result_of` (last-write-wins), never a second fold over the raw event stream.
pub fn build_run_tree(
    events: &[Event],
    run: &ledger::RunState,
    blockers: &[blocker::Blocker],
    activity: &[AgentActivity],
) -> Result<Vec<TreeNode>, serde_json::Error> {
    let spawns = spawn::recorded(events)?;

    // The live courier "doing" line per spawn id (spec 14), folded onto running agents so the
    // tree subsumes the old live-agent-activity panel without losing its signal.
    let doing_by_id: HashMap<&str, &str> = activity
        .iter()
        .map(|a| (a.id.as_str(), a.latest_activity.as_str()))
        .collect();

    // Which recorded spawns have finished (ended by a real result), and which finished with an
    // error - so an agent leaf reads running / failed / done. Derived PER SPAWN from the one
    // spawn-has-ended rule `spawn::ended_by` (the SAME rule the replay driver answers by), never
    // a second parallel fold over the raw event stream:
    //   * a hung-then-recovered agent whose LATEST result is a success reads `done`, not the
    //     stale fault (last-write-wins), and
    //   * a step-synthesized LIVENESS fault is a re-park, not an end - the replay driver
    //     treats a still-hung agent as RUNNING - so it counts as neither answered nor errored
    //     here (no false failure rolled up).
    let mut answered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut errored: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for id in spawns.keys() {
        if let Some(res) = spawn::ended_by(events, id)? {
            answered.insert(id.clone());
            if res.is_error() {
                errored.insert(id.clone());
            }
        }
    }

    // A unit's live status: reuse the shared blocker classification for in-flight units
    // (building / reviewing / reject-recurrence / ...) and for one waiting on a question;
    // terminal units read their ledger status. Classified once by the caller and passed in.
    let blocker_of: HashMap<&str, &blocker::Blocker> =
        blockers.iter().map(|b| (b.subject(), b)).collect();

    // This unit's spawns, found in one pass.
    let mut spawns_by_unit: BTreeMap<&str, Vec<&spawn::SpawnRequest>> = BTreeMap::new();
    for req in spawns.values() {
        spawns_by_unit
            .entry(req.unit.as_str())
            .or_default()
            .push(req);
    }

    // Units grouped by spec (the id prefix) - each spec is a tree root.
    let mut by_spec: BTreeMap<String, Vec<&ledger::Unit>> = BTreeMap::new();
    for u in run.units.values() {
        by_spec.entry(spec_of(&u.id)).or_default().push(u);
    }

    let mut roots = Vec::new();
    for (spec_label, units) in by_spec {
        let mut unit_nodes = Vec::new();
        for u in units {
            let unit_spawns = spawns_by_unit
                .get(u.id.as_str())
                .cloned()
                .unwrap_or_default();
            // The unit's REAL gate outcome, read from the recorded gate verdict (the single
            // gate-outcome authority) rather than inferred from ledger status. `None` means the
            // unit's gates have not run yet.
            let gate_outcome = crate::conductor::recorded_gate_outcome(events, u.id.as_str());
            unit_nodes.push(unit_node(
                u,
                &unit_spawns,
                &answered,
                &errored,
                blocker_of.get(u.id.as_str()).copied(),
                &doing_by_id,
                gate_outcome,
            ));
        }
        let auto_expand = unit_nodes.iter().any(|n| n.auto_expand);
        // A terminal FAILURE must surface at the spec root, never be masked as "building" or
        // hidden behind a running sibling: a dead unit (escalated, or a lingering failed) rolls
        // its status up here so the operator sees the failure at the spec level instead of a
        // spec that renders "building" forever. A piece waiting for a question rolls up
        // the same way, as waiting.
        let status = if unit_nodes.iter().any(|n| n.status == "escalated") {
            "escalated"
        } else if unit_nodes.iter().any(|n| n.status == "waiting") {
            "waiting"
        } else if unit_nodes.iter().any(|n| n.status == "failed") {
            "failed"
        } else if auto_expand {
            "running"
        } else if !unit_nodes.is_empty() && unit_nodes.iter().all(|n| n.status == "integrated") {
            "integrated"
        } else {
            "building"
        };
        roots.push(TreeNode {
            label: spec_label,
            kind: "spec".into(),
            status: status.into(),
            auto_collapse: unit_nodes.len() == 1,
            auto_expand,
            doing: None,
            children: unit_nodes,
        });
    }
    Ok(roots)
}

/// Build one unit node: its present lifecycle stages, in the order a unit walks them.
/// `Implement`/`Review` carry worker roles + agents; `Gates`/`Integrate` collapse to a driver
/// line. A unit's own node carries its live status (the shared blocker classification), and a
/// unit waiting on questions, or that went on with their answers, its
/// [`questions::Waiting::line`] beside it.
fn unit_node(
    u: &ledger::Unit,
    spawns: &[&spawn::SpawnRequest],
    answered: &std::collections::BTreeSet<String>,
    errored: &std::collections::BTreeSet<String>,
    blocker: Option<&blocker::Blocker>,
    doing_by_id: &HashMap<&str, &str>,
    gate_outcome: Option<bool>,
) -> TreeNode {
    let advanced = advanced_past_gates(u.status);

    // Partition this unit's spawns into the implement stage and the review stage by role.
    let mut implement: Vec<&spawn::SpawnRequest> = Vec::new();
    let mut review: Vec<&spawn::SpawnRequest> = Vec::new();
    for req in spawns {
        match stage_of_role(spawn::spawn_role(&req.id)) {
            LifecycleStage::Implement => implement.push(req),
            LifecycleStage::Review => review.push(req),
            LifecycleStage::Other => {}
        }
    }

    let mut stages: Vec<TreeNode> = Vec::new();
    // Implement: present when there is implementer / sdet-author spawn evidence.
    if !implement.is_empty() {
        stages.push(role_stage(
            "Implement",
            &implement,
            answered,
            errored,
            doing_by_id,
        ));
    }
    // Gates: the driver-run local cargo gates. Present ONLY when the unit provably reached the
    // gates - it ADVANCED past them on the linear lifecycle (`advanced`, i.e. green+ reached by
    // PASSING them), OR a gate verdict is RECORDED, OR a SUCCESSFUL implementer finished (a gate
    // can run). The successful-implementer clause excludes a CRASHED implementer (`errored` is a
    // subset of `answered`, so an error result still answers the spawn). Crucially this does NOT
    // present a Gates node for a `Failed` / `Escalated` unit that a numeric rank would alias to
    // green's without passing the gates: a crash-to-exhaustion unit (implementer crashed every attempt,
    // the gate block skipped on `spawn_err`, NO gate ran, NO recorded verdict) is off the linear
    // path (`advanced` false) with no successful implementer and no verdict, so it renders NO phantom
    // Gates line - which, read from a `None` verdict on the aliased rank, would fabricate a `passed`
    // for gates that never ran - and surfaces its failure at Implement. When present, this collapses
    // to one driver line whose status is the unit's REAL gate outcome, read from the RECORDED gate
    // verdict (a gate-failed / escalated unit with a recorded failing verdict renders `failed`; a
    // review-rejected unit whose gates passed renders `passed`, never a fabricated failure).
    if advanced
        || gate_outcome.is_some()
        || implement
            .iter()
            .any(|r| answered.contains(&r.id) && !errored.contains(&r.id))
    {
        stages.push(driver_stage("Gates", gates_status(gate_outcome, advanced)));
    }
    // Review: present when there is a lens / adversary / adjudicator spawn.
    if !review.is_empty() {
        stages.push(role_stage(
            "Review",
            &review,
            answered,
            errored,
            doing_by_id,
        ));
    }
    // Integrate: driver-run (the conductor folds integration - there is no integrator spawn),
    // present once the unit landed. One driver line.
    if matches!(u.status, ledger::Status::Integrated) {
        stages.push(driver_stage("Integrate", "integrated"));
    }

    let auto_expand = stages.iter().any(|s| s.auto_expand);
    // A unit waiting for a question shows the questions it waits on beside its status, and one
    // that went on who answered them.
    let waiting = blocker.and_then(|b| match &b.kind {
        blocker::Kind::Waiting(waits) => Some(waits.line()),
        _ => None,
    });
    TreeNode {
        label: u.id.clone(),
        kind: "unit".into(),
        status: unit_live_status(u, blocker),
        auto_collapse: stages.len() == 1,
        auto_expand,
        doing: waiting,
        children: stages,
    }
}

/// A worker stage (`Implement` / `Review`): group its spawns by role, each role its agents,
/// deterministically ordered so the render is stable.
fn role_stage(
    label: &str,
    spawns: &[&spawn::SpawnRequest],
    answered: &std::collections::BTreeSet<String>,
    errored: &std::collections::BTreeSet<String>,
    doing_by_id: &HashMap<&str, &str>,
) -> TreeNode {
    let mut by_role: BTreeMap<String, Vec<TreeNode>> = BTreeMap::new();
    for req in spawns {
        let (role_label, agent_label) = role_and_agent(&req.id);
        let status = if !answered.contains(&req.id) {
            "running"
        } else if errored.contains(&req.id) {
            "failed"
        } else {
            "done"
        };
        by_role.entry(role_label).or_default().push(TreeNode {
            label: agent_label,
            kind: "agent".into(),
            status: status.into(),
            auto_collapse: false,
            auto_expand: status == "running",
            // The live courier doing-line, folded onto the agent (subsumes the activity panel).
            doing: doing_by_id.get(req.id.as_str()).map(|d| d.to_string()),
            children: Vec::new(),
        });
    }

    let mut roles: Vec<TreeNode> = by_role
        .into_iter()
        .map(|(role_label, mut agents)| {
            agents.sort_by(|a, b| a.label.cmp(&b.label));
            let auto_expand = agents.iter().any(|a| a.auto_expand);
            let status = rollup(&agents);
            TreeNode {
                label: role_label,
                kind: "role".into(),
                status,
                auto_collapse: agents.len() == 1,
                auto_expand,
                doing: None,
                children: agents,
            }
        })
        .collect();
    roles.sort_by(|a, b| a.label.cmp(&b.label));

    let auto_expand = roles.iter().any(|r| r.auto_expand);
    let status = rollup(&roles);
    TreeNode {
        label: label.into(),
        kind: "stage".into(),
        status,
        auto_collapse: roles.len() == 1,
        auto_expand,
        doing: None,
        children: roles,
    }
}

/// A driver-run stage (`Gates` / `Integrate`): the driver runs it with no worker agent, so it
/// collapses to a SINGLE `driver` line rather than one node per sub-step (spec 30).
fn driver_stage(label: &str, driver_status: &str) -> TreeNode {
    let driver = TreeNode {
        label: "driver".into(),
        kind: "driver".into(),
        status: driver_status.into(),
        auto_collapse: false,
        auto_expand: false,
        doing: None,
        children: Vec::new(),
    };
    TreeNode {
        label: label.into(),
        kind: "stage".into(),
        status: driver_status.into(),
        auto_collapse: true,
        auto_expand: false,
        doing: None,
        children: vec![driver],
    }
}

/// Roll a node's status up from its children: running if any descendant runs, else failed if
/// any child failed, else done.
fn rollup(children: &[TreeNode]) -> String {
    if children.iter().any(|c| c.status == "running") {
        "running".into()
    } else if children.iter().any(|c| c.status == "failed") {
        "failed".into()
    } else {
        "done".into()
    }
}

/// Which lifecycle stage a review/implement ROLE belongs to.
#[derive(Debug, PartialEq, Eq)]
enum LifecycleStage {
    Implement,
    Review,
    Other,
}

/// Map a spawn's role token to its lifecycle stage. The implementer and the SDET periphery
/// author write at the build seam (Implement); every step of the lenses, adversary, and
/// adjudicator reviews (Review). Anything else is not a spine leaf.
fn stage_of_role(role: &str) -> LifecycleStage {
    if role == spawn::ROLE_IMPLEMENTER || role == spawn::ROLE_SDET_AUTHOR {
        LifecycleStage::Implement
    } else if spawn::review_step_of(role).is_some() {
        LifecycleStage::Review
    } else {
        LifecycleStage::Other
    }
}

/// The (role-group label, agent label) for a spawn id. A review token groups under its kind's
/// tier, so a `lens:X` spawn sits under the `lens` role with agent `X` (e.g. sdet / arch) and an
/// `adversary@2` under `adversary`; every other role keeps its token. Anything but a lens labels
/// the agent by its remediation attempt (`attempt#N`). A later review step appends ` step K` so
/// two steps of one kind stay apart, a first step adding nothing. A Gap-18 reviewer RESPAWN
/// carries a `~retryN` suffix that shares the original's attempt ordinal, so the agent label ends
/// with a ` retryN` marker - otherwise a respawn and its original would collapse to the IDENTICAL
/// label (an indistinguishable pair precisely on the remediation path an operator inspects).
fn role_and_agent(id: &str) -> (String, String) {
    let role = spawn::spawn_role(id);
    // The attempt / retry ordinals are read from spawn.rs, the single owner of the spawn-id
    // grammar (it both mints and parses `#{attempt}` / `~retry{n}`), so this view adapter never
    // re-parses the id structure and cannot drift if the separators move with the struct.
    let retry = spawn::retry_of(id);
    let attempt = format!("attempt#{}", spawn::attempt_of(id));
    let (group, who, k) = match spawn::review_step_of(role) {
        Some((kind, k)) => (
            kind.tier(),
            spawn::lens_agent_of(role).map_or(attempt, str::to_string),
            k,
        ),
        None => (role, attempt, 1),
    };
    let step = if spawn::is_later_step(k) {
        format!(" step {k}")
    } else {
        String::new()
    };
    let retry = if retry > 0 {
        format!(" retry{retry}")
    } else {
        String::new()
    };
    (group.to_string(), format!("{who}{step}{retry}"))
}

/// The Gates driver line's live outcome for a unit (spec 30 c3), read from the RECORDED gate
/// verdict ([`conductor::recorded_gate_outcome`](crate::conductor::recorded_gate_outcome)), NOT
/// inferred from `ledger::Status`. This is what makes the Gates node - the only driver-run place
/// a gate failure surfaces in the spine - carry the unit's REAL gate outcome:
///
/// - `Some(true)` -> `passed`, `Some(false)` -> `failed`: the recorded verdict is authoritative.
///   A gate FAILURE surfaces here ONLY from a recorded FAILING verdict, so a `red` / escalated
///   unit whose gate ran and failed reads `failed`, while a review-REJECTED unit (`Failed` =
///   reject-recurrence) whose last gate PASSED reads `passed` - the reject is a unit/review-level
///   status surfaced there, never a fabricated gate failure that masks it.
/// - `None` (no recorded verdict): the gates have not produced an outcome, so this can NEVER
///   render `failed` - and never a fabricated `passed` off the linear path. The `advanced` flag
///   ([`advanced_past_gates`]) is TRUE only when the ledger advanced the unit to green or beyond,
///   which it does ONLY after the gates PASS, so `passed` is honest there (gates-ALREADY-CLEARED,
///   e.g. a windowed / pruned slice). It is FALSE for a pre-green between-steps window (implementer
///   answered but no gate has run yet -> `running`) AND for the OFF-LINEAR terminals `Failed` /
///   `Escalated`: those reached green's *rank* by FAILING, not by clearing the gates, so a
///   verdict-less off-linear unit must never read `passed` (that is the fabricate-from-status
///   defect). With `advanced` false, status can only choose `running`, never `passed` or a failure.
fn gates_status(gate_outcome: Option<bool>, advanced: bool) -> &'static str {
    match gate_outcome {
        Some(true) => "passed",
        Some(false) => "failed",
        None if advanced => "passed",
        None => "running",
    }
}

/// True iff the unit ADVANCED along the LINEAR lifecycle to green or beyond - the ledger moves a
/// unit past the gates ONLY after they PASS, so this is the honest "gates ALREADY CLEARED" signal.
/// `Failed` / `Escalated` are OFF the linear path (a mid-remediation reject-recurrence or an
/// exhausted-remediation terminal) and did NOT necessarily run - let alone pass - the gates, so
/// they are EXCLUDED even though a numeric rank would alias them to green's position: a
/// crash-to-exhaustion unit escalates with ZERO gate verdicts, and inferring a gate PASS from its
/// status would fabricate an outcome that never happened. Both the Gates node's PRESENCE and its
/// `None`-verdict outcome key off this predicate, never a rank that conflates the off-linear
/// terminals with a genuine linear advance.
fn advanced_past_gates(s: ledger::Status) -> bool {
    use ledger::Status::*;
    matches!(s, Green | Verified | Reviewed | Integrated)
}

/// The live status a unit node carries: terminal units read their ledger status, save a unit
/// waiting for a question that holds it, which reads `waiting` (spec 202); in-flight units
/// read the SHARED blocker classification (`building` / `reviewing` / `reject-recurrence` /
/// `answered` / ...)
/// so the tree and `rigger status` cannot drift.
fn unit_live_status(u: &ledger::Unit, blocker: Option<&blocker::Blocker>) -> String {
    let waits = blocker.is_some_and(|b| matches!(b.kind, blocker::Kind::Waiting(_)));
    match u.status {
        ledger::Status::Integrated => "integrated".to_string(),
        ledger::Status::Escalated if !waits => "escalated".to_string(),
        _ => blocker.map_or_else(
            || u.status.as_str().to_string(),
            |b| b.kind_tag().to_string(),
        ),
    }
}

/// The spec bucket a unit id belongs to: strip a leading `u`, take the leading run of ASCII
/// digits, and render `spec <N>` (so `u30-c1` groups under `spec 30`). An id with no leading
/// spec number falls into a single generic `spec` bucket.
fn spec_of(unit_id: &str) -> String {
    let rest = unit_id.strip_prefix('u').unwrap_or(unit_id);
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        "spec".to_string()
    } else {
        format!("spec {digits}")
    }
}

/// The node ids the state request reads the decisions and findings two hops around: every decision
/// and finding the run produced, plus the files those decisions GOVERN and those findings are ABOUT.
/// De-noise (spec 43): the graph no longer carries a KIND_UNIT node, so a unit-id seed would land
/// nowhere; the seeds are therefore the content and file nodes the run actually produced
/// (which remain in the graph). Seeding by the ids the run actually produced (rather than a
/// blast-radius file walk) lets the read return their authoritative nodes and the valid
/// SUPERSEDES edges among them at a shallow depth, independent of whether the run emitted the file
/// edges that connect them. The per-UNIT click re-point (a run-tree unit click lands on that unit's
/// content) is the route's job, via [`repoint_seed`] / [`unit_seeds`] over the graph a graph request
/// reads, so both seed views share ONE derivation ([`event_seed_ids`]) and never drift.
pub fn graph_seeds(events: &[Event]) -> Vec<String> {
    let mut seeds: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in events {
        for id in event_seed_ids(e) {
            seeds.insert(id);
        }
    }
    seeds.into_iter().collect()
}

/// The seed ids a single content event contributes to a context subgraph: the content node's own
/// id (a decision / finding) plus the files it GOVERNS / is ABOUT. De-noise (spec 43): a unit is no
/// longer a graph node, so a content event contributes its content id and the files it concerns,
/// never a unit id. The ONE derivation both the run-scoped [`graph_seeds`] and the
/// unit-scoped [`unit_seeds`] click re-point share, so the two seed views never drift.
fn event_seed_ids(e: &Event) -> Vec<String> {
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_REVIEW_FINDING};
    let files_key = match e.type_.as_str() {
        TYPE_DECISION_MADE => "governs",
        TYPE_REVIEW_FINDING => "about",
        _ => return Vec::new(),
    };
    let mut ids: Vec<String> = Vec::new();
    // The content node id (the decision / finding itself) - always a graph node.
    if let Some(id) = field_str(e, "id") {
        if !id.is_empty() {
            ids.push(id);
        }
    }
    // The files it concerns - the code the unit produced - each read as the node id it names
    // ([`referenced_id`]), so a `path:line` citation seeds its file: the citation names no node,
    // and a seed naming none is dropped where a consumer keeps real nodes (the unit click's
    // re-point) and leaves the file one hop further from the seeds (the run's two-hop read).
    // A spelling the fold canonicalizes to another id seeds nothing either; its file is still
    // reached through the content node's GOVERNS / ABOUT edge.
    for f in field_str_array(e, files_key) {
        if !f.is_empty() {
            ids.push(referenced_id(&f).to_string());
        }
    }
    ids
}

/// The seed ids for ONE unit's content (spec 43, the run-tree click-to-seed re-point): the
/// decisions that unit's agents made and the findings drawn about it, plus the files each concerns.
/// A unit is no longer a graph node, so the run-tree's click - which passes the unit id - must
/// re-point onto these content nodes (which remain). BOTH a `DecisionMade` and a `ReviewFinding` are
/// attributed to their unit the SAME single way: by the emitting spawn stamped in `meta`
/// (`spawn::unit_of` of the `META_SPAWN` value, exactly the id `rigger emit --spawn` records - a
/// reviewer emits its finding through that same path, so the stamp is always present). As production
/// emits it a finding carries NO `unit` event field; the `$.unit` disposition-expiry keys on is the
/// finding NODE's attribute the adjudication fold stamps (and the integration fold reads to expire
/// it), not a field on the raw event. Deterministically ordered (a sorted set).
pub fn unit_seeds(events: &[Event], unit: &str) -> Vec<String> {
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_REVIEW_FINDING};
    let mut seeds: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for e in events {
        // A decision and a finding are both content the unit's spawns emitted, so both attribute to
        // the unit by their emitting spawn's `meta.spawn` - one derivation, never a second parallel
        // one keyed on an event field production does not carry.
        let belongs = match e.type_.as_str() {
            TYPE_DECISION_MADE | TYPE_REVIEW_FINDING => {
                e.meta
                    .get(crate::conductor::META_SPAWN)
                    .and_then(|s| crate::spawn::unit_of(s))
                    == Some(unit)
            }
            _ => false,
        };
        if belongs {
            for id in event_seed_ids(e) {
                seeds.insert(id);
            }
        }
    }
    seeds.into_iter().collect()
}

/// Resolve a `/api/graph` seed to the EFFECTIVE seed set the neighborhood BFS walks (spec 43, the
/// click-to-seed re-point):
///
/// - A seed that IS a node in the pre-fetched `graph` (a content or code node the operator clicked)
///   is returned unchanged - the spec 30 seeded panel, so a normal node click never regresses.
/// - A seed that is NOT a node is a run-tree UNIT click (the unit node was de-noised away, spec 43):
///   re-point it onto that unit's content nodes ([`unit_seeds`]), keeping ONLY the ones that are
///   real nodes in the graph. Filtering to present nodes is the canonicalization guard
///   (arch-u43c1-graphseeds-raw-vs-canonical-path): a raw, uncanonicalized file path that never
///   became a node is dropped rather than seeded best-effort, and its file is still reached through
///   the content node's GOVERNS / ABOUT edge.
/// - When that yields nothing (a genuinely unknown seed, no unit content in the graph), fall back to
///   the seed itself so the neighborhood degrades to the graceful empty the panel already handles.
pub fn repoint_seed(events: &[Event], graph: &Graph, seed: &str) -> Vec<String> {
    seed_node(graph, seed).unwrap_or_else(|| unit_content_seeds(events, graph, seed))
}

/// The seed itself when it is a node of `graph`: [`repoint_seed`]'s first case, which reads no
/// event.
fn seed_node(graph: &Graph, seed: &str) -> Option<Vec<String>> {
    (graph.nodes.iter().any(|n| n.id == seed)).then(|| vec![seed.to_string()])
}

/// The content nodes of the unit `seed` that are nodes of `graph`, or the seed itself when there
/// are none: [`repoint_seed`] for a seed that is no node.
fn unit_content_seeds(events: &[Event], graph: &Graph, seed: &str) -> Vec<String> {
    let repointed: Vec<String> = unit_seeds(events, seed)
        .into_iter()
        .filter(|id| graph.nodes.iter().any(|n| &n.id == id))
        .collect();
    if repointed.is_empty() {
        vec![seed.to_string()]
    } else {
        repointed
    }
}

/// The run-lifecycle event types the console recognizes (spec 94, criterion 2; the addendum
/// `docs/architecture-addendum-mission-control.md` section 2's own list, verbatim) - the ONLY types
/// that count toward the console's position N, and the ONLY types `/api/console/snapshot`'s
/// `events` and `/api/console/stream`'s `event` frame ever carry. An ALLOW-list, so the
/// graph-extraction types sharing the same run stream (`CodeEntityExtracted`, `EdgeInferred`,
/// `DocLinkExtracted`, `DocConceptExtracted`) and this project's own `AgentProgress` (a
/// separate store regardless) are excluded by construction, never by a second, hand-kept deny
/// list. `StepTaken` is spec 99's own new event type (`specs/99-the-agents-session-is-in-the-
/// log.md`, "the one new run-stream event type in the Mission Control set") - no unit emits it
/// yet, so this entry currently matches nothing; recognizing it now costs nothing and spec 99
/// need not touch this filter when it starts emitting it. `DefinitionSuperseded` is likewise
/// not a distinct type anywhere in this codebase today - a `--rebase-definition` supersession
/// rides the existing `DecisionMade` vocabulary instead (`run_store::record_rebase`'s own doc:
/// "no new event type - the spec-13 global constraint"), so it is already covered by
/// `TYPE_DECISION_MADE` below and this literal entry is a forward-compatible no-op. Spec 105's
/// `RunHeld` and `RunReleased` are on the list, so the page's fold sees the run's hold, and
/// `DagRecorded`, `SpecDefect` and `DeferredGateFailed`, so it folds the units the run
/// owes, its spec-defect stop and a failed deferred gate as `rigger status` does. `ManualReview` is
/// on it for the story of an open run, which it is a line of.
const CONSOLE_EVENT_TYPES: &[&str] = &[
    run::TYPE_RUN_STARTED,
    crate::conductor::TYPE_UNIT_PROPOSED,
    ledger::TYPE_UNIT_STARTED,
    ledger::TYPE_UNIT_STATUS,
    ledger::TYPE_UNIT_INTEGRATED,
    ledger::TYPE_UNIT_FAILED,
    ledger::TYPE_UNIT_ESCALATED,
    ledger::TYPE_UNIT_RESUMED,
    spawn::TYPE_SPAWN_REQUESTED,
    spawn::TYPE_SPAWN_RESULT,
    "StepTaken",
    crate::contextgraph::TYPE_GATE_VERDICT,
    crate::contextgraph::TYPE_REVIEW_FINDING,
    crate::contextgraph::TYPE_DECISION_MADE,
    crate::contextgraph::TYPE_LESSON_LEARNED,
    metrics::TYPE_BLAST_RADIUS_COMPUTED,
    crate::contextgraph::TYPE_FILE_TOUCHED,
    "DefinitionSuperseded",
    run::TYPE_RUN_HELD,
    run::TYPE_RUN_RELEASED,
    ledger::TYPE_DAG_RECORDED,
    ledger::TYPE_SPEC_DEFECT,
    ledger::TYPE_DEFERRED_GATE_FAILED,
    ledger::TYPE_MANUAL_REVIEW,
];

/// Whether `e` is one of [`CONSOLE_EVENT_TYPES`] - the one membership test both
/// `console_snapshot_json` and `serve_console_stream` filter through, so the snapshot's
/// initial list and the stream's later deltas can never recognize a different set of types.
fn is_console_event(e: &Event) -> bool {
    CONSOLE_EVENT_TYPES.contains(&e.type_.as_str())
}

/// One console event as console-core's own `WireEvent` (`crates/console-core/src/lib.rs`)
/// deserializes it: `{"type":..,"data":..,"position":..,"recorded_at":..}` (the first three
/// fields are `d-u94c2-wire-event-shape`; `recorded_at` is `d-u94c3-wire-event-recorded-at`'s
/// additive fourth - the wall-clock second `console::scrub_track`'s hour ticks need, since a
/// core-built `Event` has no clock of its own and reads its time off exactly this wire field),
/// and, each on a record that says it, `spawn`, its [`spawn::META_SPAWN`] stamp, which tells the page's
/// fold the piece a claim holds (spec 202), and `run`, `clone` and `host`, whose the record is, which
/// tell it another run's claim from this run's (spec 215).
/// `data` is the event's own JSON body embedded whole (parsed once here, never re-derived into
/// a truncated summary like [`event_view`]'s `EventView`) so the served page hands this value
/// straight to `fold_reset`/`fold_push` with zero reshaping, but for the spec of a run's start,
/// which the page's header writes: it is told with no path on this machine ([`spec_by_name`]), by its
/// place in the project's folder at `root`, "" where that is not known (spec 308). A malformed body (never produced
/// by this codebase's own writers, but never trusted blindly either) degrades to `null`
/// rather than failing the whole feed.
fn console_event_wire(e: &Event, root: &str) -> serde_json::Value {
    let mut data: serde_json::Value =
        serde_json::from_slice(&e.data).unwrap_or(serde_json::Value::Null);
    if e.type_ == run::TYPE_RUN_STARTED {
        if let Some(serde_json::Value::String(spec)) = data.get_mut("spec") {
            *spec = spec_by_name(spec, root, "");
        }
    }
    let mut wire = serde_json::json!({
        "type": e.type_,
        "data": data,
        "position": e.position,
        "recorded_at": unix_seconds(e.recorded_at),
    });
    for (key, stamp) in [
        ("spawn", spawn::META_SPAWN),
        ("run", run::META_RUN_ID),
        ("clone", run::stamp::META_CLONE),
        ("host", run::stamp::META_HOST),
    ] {
        if let Some(said) = e.meta.get(stamp) {
            wire[key] = serde_json::json!(said);
        }
    }
    wire
}

/// One progress line, an event [`progress::agent_progress_events`] yields, as the stream's
/// `progress` frame / the snapshot's `progress` list render it - the
/// [`AgentProgress`](progress::AgentProgress) payload plus this event's
/// own position (the progress store's own ordering, distinct from a console event's
/// position) and recorded time. A malformed body degrades to an empty id/activity rather
/// than dropping the line or failing the feed.
fn console_progress_wire(e: &Event) -> ConsoleProgressView {
    let ap: progress::AgentProgress = serde_json::from_slice(&e.data).unwrap_or_default();
    ConsoleProgressView {
        id: ap.id,
        activity: ap.activity,
        position: e.position,
        recorded_at: unix_seconds(e.recorded_at),
    }
}

/// A generic feed view of one event: position, type, and a bounded, per-type-agnostic
/// preview of the payload.
fn event_view(e: &Event) -> EventView {
    let raw = String::from_utf8_lossy(&e.data);
    let mut summary: String = raw.chars().take(160).collect();
    if raw.chars().count() > 160 {
        summary.push_str("...");
    }
    EventView {
        position: e.position,
        type_: e.type_.clone(),
        summary,
    }
}

/// Read a top-level string field from an event's JSON payload (best-effort).
fn field_str(e: &Event, key: &str) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(&e.data)
        .ok()?
        .get(key)?
        .as_str()
        .map(str::to_string)
}

/// Read a top-level array-of-strings field from an event's JSON payload (best-effort). An absent
/// field, a non-array value, or non-string elements yield an empty vec.
fn field_str_array(e: &Event, key: &str) -> Vec<String> {
    serde_json::from_slice::<serde_json::Value>(&e.data)
        .ok()
        .and_then(|v| v.get(key).cloned())
        .and_then(|v| v.as_array().cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn now_unix() -> u64 {
    unix_seconds(SystemTime::now())
}

// ---------------------------------------------------------------------------
// JSON endpoint bodies.
// ---------------------------------------------------------------------------

/// The `/api/state` body: the full projected snapshot as JSON. `progress_events` (this run's
/// slice of the separate progress store) and `liveness_ages` (marker ages the caller read)
/// feed the live per-agent `activity` view; both empty is fine (the view is then empty).
pub fn state_json(
    events: &[Event],
    graph: LabelledGraph<'_>,
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    configured_max_retries: u32,
    release: Release<'_>,
) -> Result<String, serde_json::Error> {
    serde_json::to_string(&build_state(
        events,
        graph.graph,
        graph.label,
        progress_events,
        liveness_ages,
        configured_max_retries,
        release,
    )?)
}

/// The `/api/events?since=<position>` body: every event whose global position is strictly
/// greater than `since` (the same exclusive convention as `EventStore::read_all`), so a
/// client polls forward from its last-seen cursor. `since = 0` returns the whole feed
/// (positions are 1-based).
pub fn events_json(events: &[Event], since: Position) -> String {
    let feed: Vec<EventView> = events
        .iter()
        .filter(|e| e.position > since)
        .map(event_view)
        .collect();
    // A tiny hand-built object so the endpoint has no dedicated wrapper DTO.
    serde_json::json!({ "events": feed }).to_string()
}

/// The `/api/console/snapshot` body (spec 94, criterion 2: THE SNAPSHOT). `events` is the
/// current run's slice (the provider chain already scopes it, like every other `/api/*`
/// route); `base` is the serving command's env/default fallback, exactly like
/// [`build_state`]'s own `effective_base` - the run's PERSISTED base
/// ([`run::current_run_base`]) wins when this run recorded one. `asked_before` is
/// [`Questions::asked_before`], the records of questions of other runs, and `root` the project's
/// folder, "" where that is not known ([`console_event_wire`]).
pub fn console_snapshot_json(
    events: &[Event],
    asked_before: &[Event],
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    base: &str,
    root: &str,
) -> Result<String, serde_json::Error> {
    let run_id = run::current_run_id(events).unwrap_or_default();
    let spec = run::current_run_spec_path(events);
    let effective_base = run::current_run_base(events).unwrap_or_else(|| base.to_string());

    let mut console_events: Vec<&Event> = events.iter().filter(|e| is_console_event(e)).collect();
    console_events.sort_by_key(|e| e.position);
    let head = console_events.last().map(|e| e.position).unwrap_or(0);
    let events_wire = console_events
        .iter()
        .map(|e| console_event_wire(e, root))
        .collect();

    let progress_head = progress_events
        .iter()
        .map(|e| e.position)
        .max()
        .unwrap_or(0);
    let progress = progress::agent_progress_events(progress_events)
        .map(console_progress_wire)
        .collect();

    // Definition names (Design's "the definition's stage and gate names"): read from THIS
    // run's own recorded events, never from a loaded `workflow.yml` Config - see
    // `d-u94c2-definition-names`.
    let m = metrics::project(events);
    let gates: Vec<String> = m.gates.keys().cloned().collect();
    let mut stages: BTreeSet<String> = BTreeSet::new();
    for e in events {
        if e.type_ == spawn::TYPE_SPAWN_REQUESTED {
            if let Ok(req) = serde_json::from_slice::<spawn::SpawnRequest>(&e.data) {
                if !req.stage.is_empty() {
                    stages.insert(req.stage);
                }
            }
        }
    }

    serde_json::to_string(&ConsoleSnapshotView {
        run_id,
        spec,
        base: effective_base,
        events: events_wire,
        asked_before: (asked_before.iter())
            .map(|e| console_event_wire(e, root))
            .collect(),
        progress,
        liveness: liveness_ages.clone(),
        definition: ConsoleDefinitionView {
            stages: stages.into_iter().collect(),
            gates,
        },
        head,
        progress_head,
    })
}

/// The live page: the template with the state placeholder resolved to `null`, so the
/// browser polls the JSON endpoints.
pub fn live_page() -> String {
    PAGE_TEMPLATE.replace(STATE_PLACEHOLDER, "null")
}

/// The Mission Control page as one document (spec 94 criterion 1, spec 300): [`CONSOLE_PAGE`]
/// with each of [`CONSOLE_VIEWS`] in its place, and [`CONSOLE_SYSTEM_LINE`], [`CONSOLE_PART`],
/// [`CONSOLE_PART_RECORDS`], [`CONSOLE_MEMORY`] and [`CONSOLE_RECORD`] inside the Knowledge view. All of
/// it is embedded at compile time, and it holds no run. Its header names `project`.
pub fn console_page(project: &str) -> String {
    filled(&console_page_unfilled(), project, "null")
}

/// `page` with `project`, as text, the name its header offers, and `copy` the saved copy it holds.
fn filled(page: &str, project: &str, copy: &str) -> String {
    // The project first: the copy's token stands ahead of the project's in the page, so nothing the
    // name or the copy says is taken for a part of it.
    page.replacen(CONSOLE_PROJECT_PLACEHOLDER, &xml_text(project), 1)
        .replacen(CONSOLE_COPY_PLACEHOLDER, copy, 1)
}

/// The run `id`, read as `run`, as one file (spec 305): the answers of the run's routes, saved
/// ([`saved_copy`]) as of `project` at `saved`.
/// An earlier run whose archive could not be read is not saved: `Err` is why it could not. The latest
/// run lacks nothing for want of the archive ([`OpenedRun::may_hold_more`]), and why that could not be
/// read names where the project is on disk, so the file holds that it was.
fn saved_run(
    mut run: OpenedRun,
    id: &str,
    project: &str,
    saved: SystemTime,
) -> Result<String, String> {
    if let Archive::Unreadable { reason } = run.may_hold_more() {
        return Err(reason.clone());
    }
    if let Archive::Unreadable { .. } = run.archive {
        run.archive = Archive::Read;
    }
    let answers = serde_json::json!({
        RUN_ROUTE: OpenedRunView::of(&run),
        RUN_ACCOUNT_ROUTE: AccountView::of(&run),
        RUN_STORY_ROUTE: RunStoryView::of(&run),
        RUN_FEED_ROUTE: FeedView::whole(&run),
    });
    Ok(saved_copy(Some(id), project, saved, answers))
}

/// The understanding of `project` as one file (spec 306), as the dash's providers of the whole graph, the
/// runs, what is owed, the memory and where places stand in the code read it, each of them once: what the
/// page asks of each part, saved ([`saved_copy`]) under the address it asks for it, its escapes undone.
/// Each list of the memory is whole, not cut as the page asks for it. Where the project is on disk stands
/// in the words of its records alone: elsewhere its folder's path is `project`, that folder's name, a
/// spec outside that folder is its file's name, and the reason an archive could not be read is left out.
/// A part that cannot be read is why there is no file, in the answer its own route gives.
fn understanding_file(
    graph: impl FnOnce(Option<&str>, Tests, f64) -> GraphRead,
    runs: impl FnOnce() -> Result<RunsView, String>,
    owed: impl FnOnce() -> Result<OwedView, String>,
    memory: impl FnOnce() -> Result<Sidecar, String>,
    places: impl FnOnce(&[String]) -> Result<Vec<Standing>, String>,
    project: &str,
) -> Result<String, Response> {
    let unread = |e: String| Response::store_unread(&e);
    let why = |why: String| Response::text(500, &why);
    // What the Knowledge view asks for its map as it first draws it: read by code, tests left out and no
    // group opened.
    let first_groups = format!("{GROUPS_ROUTE}?lens=code&tests=exclude");
    let mut path = String::new();
    let (system, groups) = {
        let mut read = graph(None, Tests::Exclude, request_resolution(&first_groups));
        if let Some(GraphLabel::Read(label)) = &mut read.label {
            path = std::mem::replace(&mut label.worktree, project.to_string());
            label.behind = (label.behind.take()).map(|why| by_name(&why, &path, project));
        }
        let groups = GroupsView::of(&first_groups, &read).map_err(why)?;
        (SystemView::of(&read), groups)
    };
    let mut runs = runs().map_err(unread)?;
    // The reason names where the project is on disk.
    if let Archive::Unreadable { reason } = &mut runs.archive {
        reason.clear();
    }
    for run in &mut runs.runs {
        if let SetOut::Spec { spec } = &mut run.set_out {
            *spec = spec_by_name(spec, &path, project);
        }
    }
    let owed = owed().map_err(unread)?;
    let memory = memory().map_err(unread)?;
    let mut answers = serde_json::json!({
        SYSTEM_ROUTE: system,
        first_groups: groups,
        RUNS_ROUTE: runs,
        OWED_ROUTE: owed,
    });
    for list in ["", "?historical=yes"].map(|asked| format!("{MEMORY_ROUTE}{asked}")) {
        let whole = MemoryAsked {
            shown: usize::MAX,
            ..MemoryAsked::of(&list)
        };
        answers[list] = serde_json::json!(MemoryView::of(&memory, &whole));
    }
    let places = |ids: &[String]| {
        let mut stand = places(ids)?;
        for standing in &mut stand {
            if let Standing::Untold { why } = standing {
                *why = by_name(why, &path, project);
            }
        }
        Ok(stand)
    };
    for record in RecordView::of_each(&memory, places).map_err(why)? {
        let asked = format!("{RECORD_ROUTE}?id={}", record.id);
        answers[asked] = serde_json::json!(record);
    }
    Ok(saved_copy(None, project, SystemTime::now(), answers))
}

/// `said` with the project's folder named `project` wherever it gives that folder's `path`, "" where that
/// is not known.
fn by_name(said: &str, path: &str, project: &str) -> String {
    match path {
        "" => said.to_string(),
        path => said.replace(path, project),
    }
}

/// The spec a run was started from, recorded as `spec`, with no path on this machine: one named by its
/// whole path is told by its place in the project's folder at `path`
/// ([`normalize_spec_path`](rigger_domain::review::normalize_spec_path)), under that folder's name
/// `project` or, where that is "", alone, or, outside it or where `path` is "", not known, by its
/// file's name alone.
fn spec_by_name(spec: &str, path: &str, project: &str) -> String {
    let at = Path::new(spec);
    if !at.is_absolute() {
        return spec.to_string();
    }
    let within = (!path.is_empty())
        .then(|| rigger_domain::review::normalize_spec_path(Path::new(path), spec))
        .flatten();
    match within {
        Some(within) if project.is_empty() => within,
        Some(within) => format!("{project}/{within}"),
        None => (at.file_name().unwrap_or_default().to_string_lossy()).into_owned(),
    }
}

/// [`console_page`] as one file that opens with no server: its core, its fonts and `answers`, what the
/// page finds in the place of asking for it, inside it. It says it is of `project`, of its run `run` or
/// with none of its understanding, and was saved at `saved`.
fn saved_copy(
    run: Option<&str>,
    project: &str,
    saved: SystemTime,
    answers: serde_json::Value,
) -> String {
    let copy = serde_json::json!({
        "project": project,
        "run": run,
        "saved": unix_seconds(saved),
        "core": base64(CONSOLE_CORE_WASM),
        "answers": answers,
    });
    let mut page = console_page_unfilled();
    for (name, content_type, bytes) in CONSOLE_FONTS {
        let inside = format!("url(\"data:{content_type};base64,{}\")", base64(bytes));
        page = page.replace(&format!("url(\"{CONSOLE_FONTS_ROUTE}{name}\")"), &inside);
    }
    // Last, so nothing a record says is taken for a part of the page.
    filled(&page, project, &escape_for_script(&copy.to_string()))
}

/// `bytes` in base64 (RFC 4648), padded, as a `data:` address and the page's `atob` read it.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |at| u32::from(chunk.get(at).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for digit in 0..4 {
            let sextet = (bits >> (18 - 6 * digit)) & 63;
            let held = digit <= chunk.len();
            out.push(if held {
                DIGITS[sextet as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

/// [`console_page`] with [`CONSOLE_PROJECT_PLACEHOLDER`] and [`CONSOLE_COPY_PLACEHOLDER`] still
/// standing in it.
fn console_page_unfilled() -> String {
    let opening = CONSOLE_MAP_OPENING;
    let end = "</section>";
    let inside =
        format!("{CONSOLE_PART}{CONSOLE_PART_RECORDS}{CONSOLE_MEMORY}{CONSOLE_RECORD}{end}");
    let map = CONSOLE_MAP
        .replacen(opening, &format!("{opening}{CONSOLE_SYSTEM_LINE}"), 1)
        .replacen(end, &inside, 1);
    let views = CONSOLE_VIEWS.concat().replacen(CONSOLE_MAP, &map, 1);
    CONSOLE_PAGE.replace(CONSOLE_VIEWS_PLACEHOLDER, &views)
}

/// Neutralize a serialized-JSON payload for safe inlining inside an HTML `<script>` element.
///
/// `serde_json` escapes none of `<`, `>`, `&`, so a string field carrying `</script>` - an
/// agent-authored `DecisionMade`/`ReviewFinding` summary, a unit `spec_criterion`, or any other
/// words of the record that a saved copy ([`saved_copy`]) holds - would close the script element
/// and inject executing markup into the shared file. Rewriting each to its `\uXXXX` JSON escape - plus the U+2028/U+2029 line separators, which are valid inside a
/// JSON string but terminate a JavaScript statement - keeps the value byte-identical once the
/// browser parses the object literal while making a `</script>` breakout impossible. These five
/// characters only ever occur inside JSON string content (structural JSON uses none of them), so
/// a blanket rewrite of the serialized form stays valid JSON.
fn escape_for_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// HTTP: a hand-rolled synchronous response + router. No async runtime, no dependency.
// ---------------------------------------------------------------------------

/// The content type of a served HTML page.
const HTML_CONTENT_TYPE: &str = "text/html; charset=utf-8";

/// The content type of a JSON API reply.
const JSON_CONTENT_TYPE: &str = "application/json";

/// A minimal HTTP response the router returns and the server writes.
#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// What the graph reads behind a graph view describe, one per open, which the response states
    /// in its [`GRAPH_LABEL_HEADER`] and [`GRAPH_ERROR_HEADER`] for the page's header to show.
    pub graph_labels: Vec<GraphLabel>,
    /// The project the response says it is of, in its `X-Rigger-Project` header as
    /// [`header_encode`] writes it: the file of a project's understanding alone says it.
    pub project: Option<String>,
}

impl Response {
    /// The one constructor every other shape below is a thin variant over.
    fn new(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Response {
            status,
            content_type,
            body,
            graph_labels: Vec::new(),
            project: None,
        }
    }
    /// A rendered text body of `content_type` ([`HTML_CONTENT_TYPE`] for a page,
    /// [`JSON_CONTENT_TYPE`] for an API reply).
    fn rendered(status: u16, content_type: &'static str, body: String) -> Self {
        Self::new(status, content_type, body.into_bytes())
    }
    fn text(status: u16, body: &str) -> Self {
        Self::new(
            status,
            "text/plain; charset=utf-8",
            body.as_bytes().to_vec(),
        )
    }
    /// The answer of a request whose read of the store failed with `e`.
    fn store_unread(e: &str) -> Self {
        Self::text(500, &format!("dash: reading the store failed: {e}"))
    }
    /// What `GET /liveness` answers (spec 307): `healthy` where the project's record was `read`, and
    /// otherwise what is wrong, on one line.
    fn liveness(read: Result<(), String>) -> Self {
        match read {
            Ok(()) => Self::text(200, "healthy"),
            Err(wrong) => Self::text(503, &one_line(&wrong)),
        }
    }
    /// The JSON of the list or the run `read` answers, or why the store it reads could not be read.
    fn listed<T: Serialize>(read: Result<T, String>) -> Self {
        Self::json_of(read).unwrap_or_else(|e| Self::store_unread(&e))
    }
    /// The JSON of what `read` answers, or a failure saying why there is none and nothing else.
    fn json_or_why<T: Serialize>(read: Result<T, String>) -> Self {
        Self::json_of(read).unwrap_or_else(|why| Self::text(500, &why))
    }
    /// The JSON of what `read` answers, or why there is none.
    fn json_of<T: Serialize>(read: Result<T, String>) -> Result<Self, String> {
        let body =
            read.and_then(|answer| serde_json::to_string(&answer).map_err(|e| e.to_string()));
        body.map(|body| Self::rendered(200, JSON_CONTENT_TYPE, body))
    }
    /// A binary asset served verbatim (spec 93 criterion 3: `/console/core.wasm` as
    /// `application/wasm`). Takes a `&'static [u8]` (an embedded artifact, never a runtime-
    /// generated buffer) so the single `.to_vec()` copy this hand-rolled responder needs is
    /// visibly the embed's own bytes, not a hidden allocation of something computed per
    /// request.
    fn binary(status: u16, content_type: &'static str, body: &'static [u8]) -> Self {
        Self::new(status, content_type, body.to_vec())
    }

    /// This response, stating what the graph reads behind it describe.
    fn labelled(mut self, labels: impl IntoIterator<Item = GraphLabel>) -> Self {
        self.graph_labels.extend(labels);
        self
    }

    /// This response, stating in its [`PROJECT_HEADER`] that it is of `project`.
    fn of_project(mut self, project: &str) -> Self {
        self.project = Some(header_encode(project));
        self
    }

    /// The graph-label header lines: the distinct labels of the reads that described the graph,
    /// and the reasons of those that could not read one, each percent-encoded as one line.
    fn graph_label_lines(&self) -> String {
        let mut described: Vec<String> = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        for label in &self.graph_labels {
            let (lines, text) = match label {
                GraphLabel::Read(l) => (&mut described, l.to_string()),
                GraphLabel::Unread(reason) => (&mut unread, reason.clone()),
            };
            if !lines.contains(&text) {
                lines.push(text);
            }
        }
        [
            (GRAPH_LABEL_HEADER, described),
            (GRAPH_ERROR_HEADER, unread),
        ]
        .into_iter()
        .filter(|(_, texts)| !texts.is_empty())
        .map(|(name, texts)| format!("{name}: {}\r\n", header_encode(&texts.join(" | "))))
        .collect()
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            410 => "Gone",
            431 => "Request Header Fields Too Large",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "OK",
        }
    }

    /// Write this response as HTTP/1.1 with `Connection: close`, so a bare client knows
    /// the body ends at the connection close (no keep-alive bookkeeping). Every response
    /// carries the [`DASH_HEADER`] marker so a second `rigger dash` invocation can recognize
    /// an already-serving singleton on the port (spec 50, criterion 1).
    fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        let header = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
             {}: {}\r\n{}{}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
            self.status,
            self.reason(),
            self.content_type,
            self.body.len(),
            DASH_HEADER,
            env!("CARGO_PKG_VERSION"),
            self.graph_label_lines(),
            (self.project.as_deref())
                .map(|name| format!("{PROJECT_HEADER}: {name}\r\n"))
                .unwrap_or_default(),
        );
        w.write_all(header.as_bytes())?;
        w.write_all(&self.body)?;
        w.flush()
    }
}

/// The single routing authority. Answers only `GET`; every other method - on every path -
/// is a `405`, which is the structural guarantee that the dash exposes NO mutating
/// endpoint. Pure over the projected inputs, so it is unit-testable without a socket.
/// `run_branch`/`base` name the release target for the ready-to-release handoff (spec 38,
/// criterion 3) the `/api/state` body carries on a done run, which says nothing of questions here:
/// the server answers them beside its events ([`DashInputs`]).
#[allow(clippy::too_many_arguments)]
pub fn route(
    method: &str,
    target: &str,
    events: &[Event],
    graph: &Graph,
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    configured_max_retries: u32,
    run_branch: &str,
    base: &str,
    instances: &[InstanceView],
) -> Response {
    route_hiding(
        method,
        target,
        events,
        graph,
        &Graph::default(),
        0,
        None,
        progress_events,
        liveness_ages,
        configured_max_retries,
        Release::unasked(run_branch, base),
        instances,
        "",
    )
}

/// The response header stating what a graph view describes: the label of each open that read it
/// (spec 6.1), percent-encoded.
pub const GRAPH_LABEL_HEADER: &str = "X-Rigger-Graph-Label";

/// The response header stating why a graph view holds no graph: the reason its store could not be
/// opened or read, percent-encoded.
pub const GRAPH_ERROR_HEADER: &str = "X-Rigger-Graph-Error";

/// The response header of the file of a project's understanding (spec 306) naming that project, which
/// the page names the file for, percent-encoded.
const PROJECT_HEADER: &str = "X-Rigger-Project";

/// `text` as one header value: every byte outside printable ASCII, and `%` itself, as `%XX`, which
/// the page reads back with `decodeURIComponent`.
fn header_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'%' => "%25".to_string(),
            0x20..=0x7e => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What a graph read describes (spec 6.1): the label of the open that read it, or why no graph
/// could be read, so an unopenable store is a stated error and never an empty graph alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphLabel {
    /// The label of the open the graph was read from.
    Read(Label),
    /// Why no graph could be read: none was built, or its store could not be opened or read.
    Unread(String),
}

/// What a whole-graph provider reads: the graph a read drew, how many test entities its `tests`
/// filter removed from it, which the graph itself does not hold, the part of the graph it
/// withheld, and what that read describes.
#[derive(Debug, Default)]
pub struct GraphRead {
    pub graph: Graph,
    pub tests_hidden: usize,
    /// The nodes the read withheld and the edges it dropped for an end it withheld, from which
    /// each view counts the withheld hits of its own answer; empty when nothing is withheld.
    pub withheld: Graph,
    /// What the read describes; `None` for a provider that opens no store.
    pub label: Option<GraphLabel>,
}

/// A provider that reads no hidden tests and opens no store answers a plain [`Graph`].
impl From<Graph> for GraphRead {
    fn from(graph: Graph) -> Self {
        GraphRead {
            graph,
            ..GraphRead::default()
        }
    }
}

/// A graph and what the read it came from describes, borrowed together for the run snapshot.
#[derive(Clone, Copy, Debug)]
pub struct LabelledGraph<'a> {
    pub graph: &'a Graph,
    /// What the read describes; `None` for a provider that opens no store.
    pub label: Option<&'a GraphLabel>,
}

/// A graph no store read describes.
impl<'a> From<&'a Graph> for LabelledGraph<'a> {
    fn from(graph: &'a Graph) -> Self {
        LabelledGraph { graph, label: None }
    }
}

/// What `GET /api/console/system` answers (spec 303): what a whole-graph read without tests says
/// of the whole system.
#[derive(Serialize)]
struct SystemView {
    /// How many code files the graph holds in each language; `None` where that cannot be told,
    /// since no graph was read or its code is withheld.
    languages: Option<BTreeMap<String, usize>>,
    /// Why no graph was read.
    unread: Option<String>,
    /// What the read says of itself.
    label: Option<SystemLabel>,
}

/// The fields of a read's [`Label`], as the page words them.
#[derive(Serialize)]
struct SystemLabel {
    describes: String,
    worktree: String,
    /// How many of the worktree's differing files are taken over the state described; `None` when
    /// the worktree cannot be compared with it.
    overlaid: Option<usize>,
    behind: Option<String>,
    withheld: usize,
}

impl SystemView {
    fn of(read: &GraphRead) -> Self {
        let (label, unread) = match read.label.clone() {
            Some(GraphLabel::Read(label)) => (Some(label), None),
            Some(GraphLabel::Unread(why)) => (None, Some(why)),
            None => (None, None),
        };
        let code_withheld = (label.as_ref()).is_some_and(|l| l.compared.withholds_code());
        let languages = (unread.is_none() && !code_withheld).then(|| {
            let mut languages = BTreeMap::new();
            let files = read.graph.nodes.iter().filter(|n| n.kind == KIND_FILE);
            for language in files.filter_map(|file| file.attrs.get(LANG_ATTR)) {
                *languages.entry(language.clone()).or_insert(0) += 1;
            }
            languages
        });
        SystemView {
            languages,
            unread,
            label: label.map(|label| SystemLabel {
                overlaid: match label.compared {
                    Compared::Overlaid(files) => Some(files),
                    Compared::Uncomparable => None,
                },
                describes: label.describes,
                worktree: label.worktree,
                behind: label.behind,
                withheld: label.withheld,
            }),
        }
    }
}

/// What a directed-call provider reads: the walk and what the read it came from describes.
#[derive(Debug, Default)]
pub struct CallsRead {
    pub calls: CallGraph,
    /// What the read describes; `None` for a provider that opens no store.
    pub label: Option<GraphLabel>,
}

/// A provider that opens no store answers a plain [`CallGraph`].
impl From<CallGraph> for CallsRead {
    fn from(calls: CallGraph) -> Self {
        CallsRead { calls, label: None }
    }
}

/// `graph` with the part a read withheld beside it, `withheld`, added back: the whole graph a
/// fold reads to count the withheld nodes it would have held.
fn unwithheld(graph: &Graph, withheld: &Graph) -> Graph {
    let mut whole = graph.clone();
    whole.nodes.extend(withheld.nodes.iter().cloned());
    whole.edges.extend(withheld.edges.iter().cloned());
    whole
}

/// How many distinct nodes of `withheld` are among the ids `held` gives, read only when
/// something was withheld.
fn count_withheld(withheld: &Graph, held: impl FnOnce() -> Vec<String>) -> usize {
    if withheld.nodes.is_empty() {
        return 0;
    }
    let ids: BTreeSet<String> = held().into_iter().collect();
    (withheld.nodes.iter())
        .filter(|n| ids.contains(&n.id))
        .count()
}

/// [`route`] over a graph read that withheld `withheld` beside `graph`, which each graph view
/// counts the withheld hits of its own answer from, that hid `tests_hidden` test entities, which
/// the overview reports, and that describes `graph_label`, which the run snapshot states and each
/// graph view states with its own count. `root` is the project's folder the events were read at, ""
/// where that is not known.
#[allow(clippy::too_many_arguments)]
fn route_hiding(
    method: &str,
    target: &str,
    events: &[Event],
    graph: &Graph,
    withheld: &Graph,
    tests_hidden: usize,
    graph_label: Option<&GraphLabel>,
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    configured_max_retries: u32,
    release: Release<'_>,
    instances: &[InstanceView],
    root: &str,
) -> Response {
    if method != "GET" {
        return Response::text(
            405,
            "rigger dash is read-only: it serves GET requests only and has no write or \
             control endpoint (the conductor is the sole mutation authority).",
        );
    }
    let path = target.split('?').next().unwrap_or(target);
    match path {
        "/" | "/index.html" => Response::rendered(200, HTML_CONTENT_TYPE, live_page()),
        // The LANDING list (spec 50, criterion 3): every registered rigger instance the operator
        // can attach to, read from the machine-global registry by the server's `instances`
        // provider. A registry projection, independent of any single instance's store - so it
        // serves even before this dash's own run has created a store.
        "/api/instances" => Response::rendered(200, JSON_CONTENT_TYPE, instances_json(instances)),
        // THE ROUTE (spec 93 criterion 3): the console core's compiled WebAssembly module,
        // embedded at compile time by `build.rs`'s nested cross-compile - served verbatim,
        // never generated or read from disk per request.
        "/console/core.wasm" => Response::binary(200, "application/wasm", CONSOLE_CORE_WASM),
        // THE ASSETS (spec 94 criterion 1): the embedded fonts and their OFL license
        // text, matched against the fixed [`CONSOLE_FONTS`] table - never a filesystem
        // read, so a path-traversal attempt is just an unmatched suffix (a 404).
        p if p.starts_with(CONSOLE_FONTS_ROUTE) => {
            console_font_response(p.trim_start_matches(CONSOLE_FONTS_ROUTE))
        }
        // THE SNAPSHOT (spec 94, criterion 2): the console's own bootstrap read - run
        // identity, the console-event feed, progress lines, liveness ages, and the
        // definition names this run's events actually recorded. See `console_snapshot_json`.
        "/api/console/snapshot" => {
            let asked_before = &release.questions.asked_before;
            match console_snapshot_json(
                events,
                asked_before,
                progress_events,
                liveness_ages,
                release.base,
                root,
            ) {
                Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
                Err(e) => Response::text(500, &format!("dash: console snapshot failed: {e}")),
            }
        }
        // WHO IS AT WORK NOW (spec 302), read by the same inputs as the snapshot.
        "/api/console/agents" => Response::listed(
            AgentsView::of(events, progress_events, liveness_ages, SystemTime::now())
                .map_err(|e| e.to_string()),
        ),
        "/api/state" => {
            match state_json(
                events,
                LabelledGraph {
                    graph,
                    label: graph_label,
                },
                progress_events,
                liveness_ages,
                configured_max_retries,
                release,
            ) {
                Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
                Err(e) => Response::text(500, &format!("dash: state projection failed: {e}")),
            }
        }
        "/api/events" => {
            let since = query_param(target, "since")
                .and_then(|v| v.parse::<Position>().ok())
                .unwrap_or(0);
            Response::rendered(200, JSON_CONTENT_TYPE, events_json(events, since))
        }
        // The unified-KG panel: ONE route, THREE views selected by parameter (spec 42 c4, extending
        // the spec 30 c5 seeded panel):
        //   * `cluster=<key>` -> the DRILL: `cluster_detail(key)` as a Neighborhood (the cluster's
        //     members, so the same renderer draws it). The key is the bucket key the lens folds to:
        //     under the files lens a FILE PATH, which drills to that file's members by spec 119's
        //     member rule; under a derived lens a community or concept id.
        //     `encodeURIComponent`d by the client like a seed id, it is percent-decoded back to the
        //     exact fold key; an empty / unknown key drills to an empty neighborhood (graceful),
        //     never an error.
        //   * an empty `seed` with no `cluster` -> the DEFAULT view: `clustered_overview`, the
        //     whole-graph fold the panel loads on open.
        //   * a non-empty `seed` -> the spec 30 seeded neighborhood, UNCHANGED. A spec-30 request never
        //     carries `cluster=`, so it always falls through to this branch; the c4 dispatch cannot
        //     regress the seeded panel.
        // The overview and drill bucket key is the pluggable `lens=` (spec 53 c4): `lens=code` folds
        // by coupling community at `resolution=` (default grain otherwise); an absent / other `lens`
        // is `Lens::Files`, byte-identical to today. The lens rides only the overview and drill (both
        // are whole-graph folds); the seeded neighborhood is a walk from a single node and takes none.
        // The seed branch is verbatim spec 30: `seed` is percent-decoded (the client encodes an id that
        // may carry `#` / `::` / `/`); `depth` defaults to two hops and is clamped so a hostile value
        // cannot make the walk churn; `tier=` is accepted but NOT filtered here (the neighborhood ships
        // every edge TIER-TAGGED and the c7 tier filter partitions visibility CLIENT-side over those
        // tags, per d30-tier-param-ownership); `from=`/`to=` (spec 30 c6) select two nodes whose
        // shortest QUERY-PATH rides the body when BOTH are present; and the body carries the seed's
        // EXPLAIN provenance (spec 30 c7), all built by `graph_json` over the neighborhood.
        "/api/graph" => graph_route(target, graph, withheld, tests_hidden, graph_label, || {
            Ok::<_, String>(events)
        }),
        _ => Response::text(404, "not found"),
    }
}

/// The `/api/graph` answer to `target` over the whole-graph read `graph`, its `withheld` nodes,
/// `tests_hidden` count and `graph_label`. The run's events are read by `run_events` only for a
/// seed that is no node of `graph`, re-pointed onto a unit's content ([`repoint_seed`]); every
/// other view answers from the graph alone, and a failed read of the run answers `500`.
fn graph_route<E: std::ops::Deref<Target = [Event]>>(
    target: &str,
    graph: &Graph,
    withheld: &Graph,
    tests_hidden: usize,
    graph_label: Option<&GraphLabel>,
    run_events: impl FnOnce() -> Result<E, String>,
) -> Response {
    // The RATIONALE OVERLAY batch (spec 55): `explain=<id>[,<id>...]` returns the decisions,
    // findings, and lessons attached to each requested node (content only, deterministically
    // ordered), for the visible nodes that carry any - the overlay's data path, in ONE
    // request. A distinct response shape from the neighborhood / overview / drill below,
    // served over the SAME lazy whole-graph provider this arm already reads (never the state
    // poll). The ids are comma-separated, each `encodeURIComponent`d by the client (an id
    // carries `#` / `::` / `/`), so the list is split on `,` FIRST and each piece is
    // percent-decoded. Checked before the lens/seed dispatch, and taken ONLY when `explain=`
    // is present, so every existing `/api/graph` view stays byte-identical.
    //
    // Each view states the read's label with its own answer's withheld count: a walk (the
    // seeded neighborhood, a card's one hop) the withheld nodes it reaches without stepping
    // from one, as the store's walk counts them; a fold (a drill, a re-projection, the
    // rationale batch) the withheld nodes it would have held had nothing been withheld; the
    // overview, a fold of the whole read, the read's own count.
    let labelled = |response: Response, withheld_hits: Option<usize>| {
        response.labelled(graph_label.map(|label| match (label, withheld_hits) {
            (GraphLabel::Read(l), Some(withheld)) => GraphLabel::Read(Label {
                withheld,
                ..l.clone()
            }),
            _ => label.clone(),
        }))
    };
    // A fold's count: the withheld nodes among `held`, the ids the fold computed over the
    // whole graph would have held.
    let unwithheld = || unwithheld(graph, withheld);
    if let Some(raw_explain) = query_param(target, "explain") {
        let ids: Vec<String> = raw_explain
            .split(',')
            .filter(|s| !s.is_empty())
            .map(percent_decode)
            .collect();
        let batch = RationaleBatch {
            nodes: rationale_batch(graph, &ids),
        };
        let hits = count_withheld(withheld, || {
            (rationale_batch(&unwithheld(), &ids).into_iter())
                .map(|r| r.node)
                .collect()
        });
        let response = match serde_json::to_string(&batch) {
            Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
            Err(e) => Response::text(500, &format!("dash: rationale projection failed: {e}")),
        };
        return labelled(response, Some(hits));
    }
    // The METADATA CARD (spec 63 c2): `card=<id>` returns ONE subject's card - content
    // only, on demand, mirroring `explain=`'s per-node shape (never riding every other
    // view's body). The id is `encodeURIComponent`d by the client like every other node
    // id param, so it is percent-decoded the same way. An id absent from the graph serves
    // `{"card":null}` at 200 (the graceful-empty contract every `/api/graph` read keeps),
    // never a 404/500. Checked alongside `explain=`, before the lens/seed dispatch, so
    // every existing `/api/graph` view stays byte-identical.
    if let Some(raw_card) = query_param(target, "card") {
        let subject = percent_decode(raw_card);
        let body = CardResponse {
            card: card(graph, &subject),
        };
        let hits = withheld_reached(graph, withheld, &[subject], 1);
        let response = match view_json(&body, &graph.nodes) {
            Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
            Err(e) => Response::text(500, &format!("dash: card projection failed: {e}")),
        };
        return labelled(response, Some(hits));
    }
    // The overview/drill bucket lens (spec 53 c4), resolved from `lens=` + `resolution=`.
    // Absent / unknown `lens` -> `Lens::Files` (byte-identical), so a spec-30/42 request is
    // untouched. The seeded neighborhood below is lens-independent and ignores it.
    let lens = request_lens(target);
    let (body, hits) = if let Some(raw_cluster) = query_param(target, "cluster") {
        let key = percent_decode(raw_cluster);
        let hits = count_withheld(withheld, || {
            (cluster_detail(&unwithheld(), &key, &lens).nodes.into_iter())
                .map(|n| n.id)
                .collect()
        });
        (
            view_json(&cluster_detail(graph, &key, &lens), &graph.nodes),
            Some(hits),
        )
    } else {
        let seed = query_param(target, "seed")
            .map(percent_decode)
            .unwrap_or_default();
        if seed.is_empty() {
            let mut overview = clustered_overview(graph, &lens);
            overview.tests_hidden = tests_hidden;
            (serde_json::to_string(&overview), None)
        } else if query_param(target, "lens").is_some() {
            // SUBJECT x LENS re-projection (spec 55 c1): a non-empty seed WITH an explicit
            // `lens=` re-grains THAT subject's member set at the chosen altitude, in place -
            // NOT a whole-graph overview and NOT the seeded neighborhood. The composition
            // fires only when a lens is explicitly present, so a lens-ABSENT seed request
            // stays the byte-identical spec-30 seeded neighborhood below (spec 55 c4's
            // composition-absent back-compat).
            let hits = count_withheld(withheld, || {
                (member_set(&unwithheld(), &seed).into_iter())
                    .map(|n| n.id.clone())
                    .collect()
            });
            (
                view_json(&reproject(graph, &seed, &lens), &graph.nodes),
                Some(hits),
            )
        } else {
            let depth = query_param(target, "depth")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(DEFAULT_GRAPH_DEPTH)
                .clamp(0, MAX_GRAPH_DEPTH);
            let from = query_param(target, "from").map(percent_decode);
            let to = query_param(target, "to").map(percent_decode);
            // De-noise (spec 43): a run-tree unit click passes a unit id, which is no longer
            // a graph node. Re-point it onto that unit's content nodes so the click lands on
            // a real neighborhood; a seed that already resolves to a node is unchanged.
            let seeds = match seed_node(graph, &seed) {
                Some(seeds) => seeds,
                None => match run_events() {
                    Ok(events) => unit_content_seeds(&events, graph, &seed),
                    Err(e) => return Response::store_unread(&e),
                },
            };
            let hits = withheld_reached(graph, withheld, &seeds, depth);
            (
                graph_json(graph, &seed, &seeds, depth, from.as_deref(), to.as_deref()),
                Some(hits),
            )
        }
    };
    let response = match body {
        Ok(body) => Response::rendered(200, JSON_CONTENT_TYPE, body),
        Err(e) => Response::text(500, &format!("dash: graph projection failed: {e}")),
    };
    labelled(response, hits)
}

/// The `/api/console/groups` body (spec 303): what `read` holds of the code as groups, beside how
/// many tests the read left out and, where the worktree cannot be compared and the code is so
/// withheld, the read's own label, which says so.
#[derive(Serialize)]
struct GroupsView {
    #[serde(flatten)]
    read: GroupsRead,
    tests_hidden: usize,
    code_withheld: Option<String>,
}

/// What a request for the code as groups reads: every group, or one opened on its parts.
#[derive(Serialize)]
#[serde(untagged)]
enum GroupsRead {
    All(CodeGroups),
    One(OpenGroup),
}

impl GroupsView {
    /// What `read`, a whole-graph read, holds of what `target`, a request for the code as groups, asks:
    /// the groups of the reading its `lens=` names ([`code_groups`]), or the one its `group=` names,
    /// opened ([`open_group`]). A graph that was not read answers why, never as a graph with no group.
    fn of(target: &str, read: &GraphRead) -> Result<Self, String> {
        let code_withheld = match &read.label {
            Some(GraphLabel::Unread(why)) => return Err(why.clone()),
            Some(GraphLabel::Read(label)) if label.compared.withholds_code() => {
                Some(label.to_string())
            }
            _ => None,
        };
        let (graph, lens) = (&read.graph, request_lens(target));
        Ok(GroupsView {
            read: match query_param(target, "group").map(percent_decode) {
                Some(key) => GroupsRead::One(open_group(graph, &key, &lens)),
                None => GroupsRead::All(code_groups(graph, &lens)),
            },
            tests_hidden: read.tests_hidden,
            code_withheld,
        })
    }
}

/// The `tests` filter a request names: `exclude` when it carries none, else the one
/// [`Tests`] parser's reading of `tests=`.
fn tests_param(target: &str) -> Result<Tests, String> {
    query_param(target, "tests")
        .map(percent_decode)
        .map_or(Ok(Tests::Exclude), |spelled| spelled.parse())
}

/// The overview/drill bucket lens a request names (spec 53 c4), from `lens=` and `resolution=`:
/// absent or unknown `lens` reads [`Lens::Files`], byte-identical.
fn request_lens(target: &str) -> Lens {
    Lens::from_query(
        query_param(target, "lens").map(percent_decode).as_deref(),
        query_param(target, "resolution")
            .map(percent_decode)
            .as_deref(),
    )
}

/// The grain a request's graph is read at ([`request_lens`]'s): the stored grain unless a derived
/// lens names another, which the read computes beside it.
fn request_resolution(target: &str) -> f64 {
    (request_lens(target).resolution())
        .and_then(Result::ok)
        .unwrap_or(rigger_domain::community::DEFAULT_RESOLUTION)
}

/// What `view` makes of the run `target` names by its `id` (spec 301), as JSON ([`of_run`]).
fn about_run<T: Serialize>(
    target: &str,
    run_provider: &impl Fn(&str) -> Result<Option<OpenedRun>, String>,
    view: impl FnOnce(&OpenedRun) -> T,
) -> Response {
    of_run(target, run_provider, |_, run| {
        Response::listed(Ok(view(&run)))
    })
}

/// The run `target` names by its `id` as the one file the dash of `project` makes of it now (spec
/// 305), whose length the answer's headers say ([`of_run`]), or why it could not be read whole.
fn run_file(
    target: &str,
    run_provider: &impl Fn(&str) -> Result<Option<OpenedRun>, String>,
    project: &str,
) -> Response {
    of_run(target, run_provider, |id, run| {
        match saved_run(run, id, project, SystemTime::now()) {
            Ok(file) => Response::rendered(200, HTML_CONTENT_TYPE, file),
            Err(e) => Response::store_unread(&e),
        }
    })
}

/// What `answer` makes of the run `target` names by its `id`, handed that id too: a 404 when the
/// project has no such run, told apart from a read of the store that failed.
fn of_run(
    target: &str,
    run_provider: &impl Fn(&str) -> Result<Option<OpenedRun>, String>,
    answer: impl FnOnce(&str, OpenedRun) -> Response,
) -> Response {
    let id = query_param(target, "id").map(percent_decode);
    let id = id.unwrap_or_default();
    match run_provider(&id) {
        Ok(None) => Response::text(404, "dash: no run of this project has that id"),
        Ok(Some(run)) => answer(&id, run),
        Err(e) => Response::store_unread(&e),
    }
}

/// Percent-decode a URL query value (`%XX` -> the byte; every other byte verbatim). The client
/// `encodeURIComponent`s a seed id before putting it on `/api/graph?seed=`, because graph node ids
/// carry `#` (a rationale's `<file>#L<line>`), `::` (a `<file>::<name>` entity), and `/` (a path);
/// the route decodes it back to the exact node id. `+` is NOT treated as a space:
/// `encodeURIComponent` emits `%20` for a space, so a literal `+` in an id round-trips unchanged. An
/// invalid or truncated escape is passed through verbatim, so decoding can never fail and the route
/// stays graceful.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first value of query parameter `key` in a request target (`/path?a=1&b=2`).
fn query_param<'a>(target: &'a str, key: &str) -> Option<&'a str> {
    let q = target.split_once('?')?.1;
    q.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

/// Parse the method and target out of an HTTP request line (`GET /path HTTP/1.1`).
/// Returns `None` for a malformed line, which the server answers with `400`.
fn parse_request_line(line: &str) -> Option<(String, String)> {
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    Some((method, target))
}

// ---------------------------------------------------------------------------
// The blocking server loop.
// ---------------------------------------------------------------------------

/// Say on `out` the address the dash serves at, `bound`, in one write ([`whole_line`]): a run's
/// dash shares the run's stderr, and the run says its own pointer to the dash there meanwhile.
fn announce_serving(out: &mut dyn Write, bound: SocketAddr) -> io::Result<()> {
    whole_line::write_line(
        out,
        format_args!("rigger dash: serving on http://{bound}/ (read-only; Ctrl-C to stop)"),
    )
}

/// Say on `out` the URL of the dash a run just started, `url`, in one write ([`whole_line`]): the
/// run's own pointer to its dash, said on the stderr the run shares with that dash while the dash
/// says its serving line there.
pub fn announce_run_serving(out: &mut dyn Write, url: &str) -> io::Result<()> {
    whole_line::write_line(out, format_args!("rigger dash: serving this run at {url}"))
}

/// Answer on `stream` with what `make` makes, on a thread of its own, for an answer that takes a while to
/// make: every other request waits on the serving thread. A failed write is reported.
fn answer_apart(mut stream: TcpStream, make: impl FnOnce() -> Response + Send + 'static) {
    std::thread::spawn(move || {
        if let Err(e) = make().write_to(&mut stream) {
            whole_line::on_stderr(|err| report_error(err, "connection", &e));
        }
    });
}

/// How long `GET /liveness` waits for the project's record: [`DASH_PROBE_WINDOW_MS`] less the third
/// that is left for the asker to connect and read the answer in.
const RECORD_WINDOW: Duration = Duration::from_millis(DASH_PROBE_WINDOW_MS * 2 / 3);

/// The read `GET /liveness` makes of the project's record, one at a time: a request that finds one
/// under way waits for that one, so a record that never answers holds one thread and not one for each
/// request.
struct RecordRead {
    read: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
    reads: Mutex<Reads>,
    /// Told each time a read ends.
    over: Condvar,
}

/// The reads a [`RecordRead`] has made.
struct Reads {
    under_way: bool,
    /// How many have ended.
    ended: usize,
    /// What the last one to end answered.
    last: Result<(), String>,
}

impl RecordRead {
    fn new(read: impl Fn() -> Result<(), String> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(RecordRead {
            read: Box::new(read),
            reads: Mutex::new(Reads {
                under_way: false,
                ended: 0,
                last: Ok(()),
            }),
            over: Condvar::new(),
        })
    }

    /// Whether the record was read, or what is wrong, in no longer than [`RECORD_WINDOW`].
    fn answer(self: Arc<Self>) -> Result<(), String> {
        let mut reads = self.reads.lock().unwrap();
        let before = reads.ended;
        if !reads.under_way {
            reads.under_way = true;
            let record = Arc::clone(&self);
            std::thread::spawn(move || {
                // A read that panics ends too, or every later request would wait for it.
                let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&record.read))
                    .unwrap_or_else(|_| Err("the read of it panicked".to_string()));
                let last = read.map_err(|e| format!("the record cannot be read: {e}"));
                let mut reads = record.reads.lock().unwrap();
                let ended = reads.ended + 1;
                *reads = Reads {
                    under_way: false,
                    ended,
                    last,
                };
                record.over.notify_all();
            });
        }
        let (reads, _) = (self.over)
            .wait_timeout_while(reads, RECORD_WINDOW, |reads| reads.ended == before)
            .unwrap();
        if reads.ended == before {
            let waited = RECORD_WINDOW.as_millis();
            return Err(format!("the record did not answer within {waited} ms"));
        }
        reads.last.clone()
    }
}

/// Say on `out` that the dash's `failed` step (`connection` or `accept`) failed with `error`, in
/// one write ([`whole_line`]), on the stderr a run's dash shares with the run.
fn report_error(
    out: &mut dyn Write,
    failed: &str,
    error: &dyn std::fmt::Display,
) -> io::Result<()> {
    whole_line::write_line(out, format_args!("rigger dash: {failed} error: {error}"))
}

/// Serve the dash on an ALREADY-BOUND `listener` until the process is stopped, re-reading
/// fresh projection inputs from `provider` on each request (the run advances while the dash
/// watches) - the singleton-aware entrypoint (spec 50, criterion 1). `cmd_dash` binds the
/// fixed address itself via [`bind_singleton`] (so the AddrInUse that decides the singleton
/// short-circuit is seen BEFORE any connection is accepted), then hands the bound listener here.
///
/// The graph is read by need (spec 45, criterion 1): `provider` yields the cheap run-scoped
/// inputs (events, progress, liveness) every `/api/*` request rides but those another provider
/// answers alone - including the 1.5s state poll and every console stream poll - what the log of questions says of the run, and the
/// repository root they were read at, while `state_graph_provider` draws the run-seeded graph
/// from those events for `/api/state` alone, `merged_provider` says for `/api/state` whether a done
/// run's work is merged into its base, and `graph_provider` opens the projection and reads
/// the whole graph LAZILY, consulted ONLY on a `/api/graph` request and on one for the console's
/// groups or its line about the whole system (`/api/console/groups` and `/api/console/system`,
/// spec 303), and for the project's understanding as one file (below). So no poll but the state
/// poll reads a graph, and none reads the whole one.
///
/// Connections are accepted, and the request of each read, off this thread, each connection on a
/// thread of its own ([`accept_on`]); this thread then answers one request at a time, synchronously,
/// but for the console's stream, a run made into one file and the project's understanding made into
/// one, each on a thread of its own, and the dash's liveness, which waits for neither this thread nor
/// another connection ([`take_conn`]): loopback single-operator traffic needs no more
/// concurrency, and answering serially keeps the sqlite reads and the whole server free of any
/// async runtime. Only the `/api/*` paths and `/liveness` consult a provider; the pages and the
/// method/not-found guards need no store read, so a page still serves before a run has
/// created the store. The header of the console's page (`/`, `/index.html` and `/console`) names
/// `project`, the name of the dash's own project's folder.
///
/// The ATTACH flow (spec 50, criterion 3) rides the SAME per-request providers: a request
/// carrying `?instance=<id>` is served against THAT registered instance's stores (the
/// providers open them read-only per request); an absent selector keeps serving the dash's own
/// local project (backward compatible). The `instances_provider` reads the machine-global
/// registry for the `/api/instances` landing list.
///
/// `runs_provider` reads every run of the dash's own project for the console's list (spec 212),
/// consulted ONLY on a `/api/console/runs` request, which reads nothing else: no poll and no
/// stream reads the runs before the current one. `owed_provider` reads what is owed across them
/// (spec 213) the same way, consulted ONLY on a `/api/console/owed` request. `run_provider` reads the
/// one run of that project with the id it is handed (spec 301), or none, consulted ONLY on a request
/// about one run (`/api/console/run` and the paths under it), one of which makes that run into one file
/// (spec 305) that says it is of `project`, the name of the dash's own project's folder. `workflow_provider` reads the workflow
/// the project declares today (spec 302), or why there is none to read, consulted ONLY on a
/// `/api/console/workflow` request. `words_provider` reads the parts of the code the words it is
/// handed name (spec 303), or why it names none, consulted ONLY on a `/api/console/words` request,
/// which hands it the words of the typed text. `part_provider` reads the part of that project's code
/// whose id it is handed (spec 303), as its graph stands now, consulted ONLY on a
/// `/api/console/part` request. `memory_provider` reads that project's decisions, lessons and findings as `rigger peers` reads them
/// in its folder (spec 304), consulted ONLY on a `/api/console/memory` request, on one for a part's
/// records (`/api/console/part/records`) and on one for the records of an id (`/api/console/memory/record`). `places_provider` says
/// where each of the ids it is handed stands in that project's code as it is now (spec 304), or why
/// none can be told, consulted ONLY on that last request.
///
/// `/api/console/understanding/file` makes that project's understanding into one file (spec 306), which
/// says it is of `project` too, and consults `graph_provider`, `runs_provider`, `owed_provider`,
/// `memory_provider` and `places_provider` beside the requests above, each once.
///
/// `record_provider` says whether the record of that project can be read, or why not (spec 307),
/// consulted ONLY on a `/liveness` request, by one read at a time, which the answer does not wait for
/// past the time its askers wait for it ([`RecordRead`]).
///
/// `run_branch` answers a run's branch from the repository root its inputs were read at
/// ([`DashInputs`]' last element) and its events (the first). A route that reads the branch -
/// `/api/state`, and any later one acting on it - calls it over the root and the run events of its
/// own one `provider` call, never a second resolve of the attach, which could answer another root
/// or none. No route that reads the branch is handed `""` for it.
#[allow(clippy::too_many_arguments)]
pub fn serve_on<F, S, M, G, R, H, L, O, P, W, D, K, E, A, V, I, C, B>(
    listener: TcpListener,
    provider: F,
    state_graph_provider: S,
    merged_provider: M,
    graph_provider: G,
    calls_provider: I,
    instances_provider: H,
    runs_provider: L,
    owed_provider: O,
    run_provider: P,
    workflow_provider: W,
    words_provider: D,
    part_provider: K,
    memory_provider: E,
    places_provider: A,
    record_provider: V,
    configured_max_retries: u32,
    run_branch: B,
    base: &str,
    project: &str,
) -> io::Result<()>
where
    F: Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
    S: Fn(Option<&str>, &[Event]) -> GraphRead,
    M: Fn(Option<&str>, &[Event], &str) -> bool,
    G: Fn(Option<&str>, Tests, f64) -> R + Send + Sync + 'static,
    R: Into<GraphRead>,
    H: Fn() -> Vec<InstanceView>,
    L: Fn() -> Result<RunsView, String> + Send + Sync + 'static,
    O: Fn() -> Result<OwedView, String> + Send + Sync + 'static,
    P: Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
    W: Fn() -> Result<WorkflowView, String>,
    D: Fn(&[String]) -> Result<Parts, String>,
    K: Fn(&str) -> Result<Found, String>,
    E: Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    A: Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
    V: Fn() -> Result<(), String> + Send + Sync + 'static,
    I: Fn(Option<&str>, &[String], Direction, i64, &str, Tests) -> C,
    C: Into<CallsRead>,
    B: Fn(Option<&str>, &[Event]) -> String,
{
    announce_serving(&mut io::stderr().lock(), listener.local_addr()?)?;
    // Shared so THE STREAM (spec 94 c2), a run made into one file (spec 305) and the project's
    // understanding made into one (spec 306) can each clone a handle onto its own thread per
    // connection (`d-u94c2-stream-threading`) without cloning a provider itself, which is not
    // generally `Clone` - see `handle_conn`'s own doc.
    let provider = Arc::new(provider);
    let run_provider = Arc::new(run_provider);
    let graph_provider = Arc::new(graph_provider);
    let runs_provider = Arc::new(runs_provider);
    let owed_provider = Arc::new(owed_provider);
    let memory_provider = Arc::new(memory_provider);
    let places_provider = Arc::new(places_provider);
    let record = RecordRead::new(record_provider);
    let (requests, taken) = channel();
    std::thread::spawn(move || accept_on(&listener, &record, &requests));
    for request in taken {
        if let Err(e) = handle_conn(
            request,
            &provider,
            &state_graph_provider,
            &merged_provider,
            &graph_provider,
            &calls_provider,
            &instances_provider,
            &runs_provider,
            &owed_provider,
            &run_provider,
            &workflow_provider,
            &words_provider,
            &part_provider,
            &memory_provider,
            &places_provider,
            configured_max_retries,
            &run_branch,
            base,
            project,
        ) {
            whole_line::on_stderr(|err| report_error(err, "connection", &e));
        }
    }
    Ok(())
}

/// The most bytes of a request head (request line and headers) a connection may send.
const MAX_REQUEST_HEAD: u64 = 16 * 1024;

/// Whether a `Host` header value names this machine's loopback: `localhost`, `127.0.0.1` or
/// `[::1]`, in any case, with or without a port.
fn is_loopback_host(value: &str) -> bool {
    let value = value.trim();
    let name = match value.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => value,
    };
    ["localhost", "127.0.0.1", "[::1]"]
        .iter()
        .any(|loopback| name.eq_ignore_ascii_case(loopback))
}

/// A request whose head was read, to be answered on `stream`.
struct Request {
    stream: TcpStream,
    /// Its method and target, `None` for a request line that names none ([`parse_request_line`]).
    parsed: Option<(String, String)>,
    /// The position its `Last-Event-ID` header gives.
    last_event_id: Option<Position>,
}

/// Read the head of the request on `stream`, or answer it here and hand back `None` where the head is
/// longer than [`MAX_REQUEST_HEAD`] or names a `Host` that is not this machine's loopback; `None` too
/// where the client closed before sending anything.
fn read_request(stream: TcpStream) -> io::Result<Option<Request>> {
    // Bound how long a slow or broken client can hold the thread that reads it.
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new((&stream).take(MAX_REQUEST_HEAD));

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(None); // client closed before sending anything
    }
    // Drain the remaining request headers (bounded) so the client's write completes before
    // we reply; we route on the request line alone (GET has no body) - except for
    // `Last-Event-ID` (`adj-u94c3-verdict-reject-stream-reconnect-duplicate-events`), THE
    // STREAM's own reconnect-resume signal: a real `EventSource`'s native retry sends it
    // automatically, current from the `id:` line `write_sse` stamps on each `event` frame,
    // so it reflects what the browser actually applied - unlike the URL's own `since=`,
    // which that same native retry reissues verbatim from whatever `connectStream(since)`
    // was called with at page-load and never re-evaluates.
    // A `Host` naming anything but this machine's loopback is refused (DNS rebinding: a page
    // on another origin resolving its own name to 127.0.0.1 must not read the dash).
    let mut header = String::new();
    let mut last_event_id: Option<Position> = None;
    let mut head_ended = false;
    let mut host_is_loopback = true;
    while reader.read_line(&mut header)? > 0 {
        if header == "\r\n" || header == "\n" {
            head_ended = true;
            break;
        }
        if let Some((name, value)) = header.trim_end_matches(['\r', '\n']).split_once(':') {
            if name.trim().eq_ignore_ascii_case("last-event-id") {
                last_event_id = value.trim().parse::<Position>().ok();
            }
            if name.trim().eq_ignore_ascii_case("host") {
                host_is_loopback &= is_loopback_host(value);
            }
        }
        header.clear();
    }
    let head_overran = !head_ended && reader.get_ref().limit() == 0;
    drop(reader);

    let mut stream = stream;
    if head_overran {
        Response::text(431, "request head too large").write_to(&mut stream)?;
        return Ok(None);
    }
    if !host_is_loopback {
        Response::text(403, "the dash answers only a loopback Host").write_to(&mut stream)?;
        return Ok(None);
    }
    Ok(Some(Request {
        stream,
        parsed: parse_request_line(request_line.trim_end()),
        last_event_id,
    }))
}

/// Take the connection `stream`: read its request, and answer it here where it asks for the dash's
/// liveness (spec 307), from `record`, or else hand it to `requests`, whose reader answers one at a time.
/// Each connection is taken on a thread of its own, so the liveness waits for no other connection: not
/// for one that has sent nothing, nor for a request whose read of the record never ends.
fn take_conn(
    stream: TcpStream,
    record: Arc<RecordRead>,
    requests: &Sender<Request>,
) -> io::Result<()> {
    let Some(mut request) = read_request(stream)? else {
        return Ok(());
    };
    let asked = (request.parsed.as_ref())
        .map(|(method, target)| (method.as_str(), target.split('?').next().unwrap_or(target)));
    if asked == Some(("GET", LIVENESS_ROUTE)) {
        return Response::liveness(record.answer()).write_to(&mut request.stream);
    }
    // Refused only once the reader is gone, and the dash with it.
    let _ = requests.send(request);
    Ok(())
}

/// Accept every connection on `listener`, each taken on a thread of its own ([`take_conn`]). One no
/// thread can be started for is closed and reported, and the next is accepted.
fn accept_on(listener: &TcpListener, record: &Arc<RecordRead>, requests: &Sender<Request>) {
    for stream in listener.incoming() {
        let taken = stream.map_err(|e| ("accept", e)).and_then(|stream| {
            let (record, requests) = (Arc::clone(record), requests.clone());
            let take = move || {
                if let Err(e) = take_conn(stream, record, &requests) {
                    whole_line::on_stderr(|err| report_error(err, "connection", &e));
                }
            };
            (std::thread::Builder::new().spawn(take)).map_err(|e| ("connection", e))
        });
        if let Err((failed, e)) = taken {
            whole_line::on_stderr(|err| report_error(err, failed, &e));
        }
    }
}

/// Route `request`, whose head [`take_conn`] read, and write the response. Splits the store read from the
/// pure [`route`] so a `provider` failure degrades only the `/api/*` paths (to `500`),
/// never the static page - and of `/api/graph` only a unit seed, the one graph view that
/// reads the run; every other graph view answers from the graph alone.
///
/// The graph is sourced by need (spec 45, criterion 1): every other `/api/*` path reads the
/// run-scoped inputs from `provider`, and of those only `/api/state` draws the run-seeded graph
/// through `state_graph_provider`, and asks `merged_provider` whether a done run's work is merged;
/// a `/api/graph` request opens the whole-graph projection through `graph_provider`, so the state
/// poll never rides a whole-graph read, and reads `provider` only for a unit seed it re-points. A
/// request for the console's groups, or for its line about the whole system (`/api/console/system`), opens it too,
/// and nothing else. A request for the project's understanding as one file opens it once, on a thread
/// of its own ([`understanding_file`]).
///
/// Which STORE the run/graph providers read is chosen HERE from the request's `?instance=<id>`
/// selector (spec 50, criterion 3): present, they open that registered instance's stores;
/// absent, the dash's own local project. `/api/instances` is served from the separate
/// `instances_provider` (the registry landing) and needs no store read at all. `/api/console/runs` is
/// answered from `runs_provider` alone, `/api/console/owed` from `owed_provider` alone,
/// `/api/console/run` and the paths under it from `run_provider` alone,
/// `/api/console/workflow` from `workflow_provider` alone, `/api/console/words` from
/// `words_provider` alone, `/api/console/part` from `part_provider` alone, `/api/console/memory` and
/// `/api/console/part/records` from `memory_provider` alone, `/api/console/memory/record` from
/// `memory_provider` and `places_provider` alone, and `/api/console/groups` from `graph_provider` alone,
/// before `provider` is consulted: the lists of the dash's own project's runs and of what is owed across
/// them, one of those runs, that project's workflow, the parts of its code that words name, one part of
/// its code, its memory, the records of one part, the records of one id, and its code as groups,
/// whatever instance the request names. So is `/api/console/understanding/file`, from the providers
/// [`serve_on`] names. `/liveness` never comes here: [`take_conn`] answers it.
///
/// `run_branch` is called once, for `/api/state`, over the root and the run events the one
/// `provider` call answered ([`serve_on`]). That route, and any later one acting on the branch,
/// never resolves the attach again for it and is never handed `""`, which the other arms that
/// hand a branch hand, to routes that read none.
#[allow(clippy::too_many_arguments)]
fn handle_conn<F, S, M, G, R, H, L, O, P, W, D, K, E, A, I, C, B>(
    request: Request,
    provider: &Arc<F>,
    state_graph_provider: &S,
    merged_provider: &M,
    graph_provider: &Arc<G>,
    calls_provider: &I,
    instances_provider: &H,
    runs_provider: &Arc<L>,
    owed_provider: &Arc<O>,
    run_provider: &Arc<P>,
    workflow_provider: &W,
    words_provider: &D,
    part_provider: &K,
    memory_provider: &Arc<E>,
    places_provider: &Arc<A>,
    configured_max_retries: u32,
    run_branch: B,
    base: &str,
    project: &str,
) -> io::Result<()>
where
    F: Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
    S: Fn(Option<&str>, &[Event]) -> GraphRead,
    M: Fn(Option<&str>, &[Event], &str) -> bool,
    G: Fn(Option<&str>, Tests, f64) -> R + Send + Sync + 'static,
    R: Into<GraphRead>,
    H: Fn() -> Vec<InstanceView>,
    L: Fn() -> Result<RunsView, String> + Send + Sync + 'static,
    O: Fn() -> Result<OwedView, String> + Send + Sync + 'static,
    P: Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
    W: Fn() -> Result<WorkflowView, String>,
    D: Fn(&[String]) -> Result<Parts, String>,
    K: Fn(&str) -> Result<Found, String>,
    E: Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    A: Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
    I: Fn(Option<&str>, &[String], Direction, i64, &str, Tests) -> C,
    C: Into<CallsRead>,
    B: Fn(Option<&str>, &[Event]) -> String,
{
    let Request {
        mut stream,
        parsed,
        last_event_id,
    } = request;

    // THE STREAM (spec 94, criterion 2; d-u94c2-stream-threading): a console tab's
    // `EventSource` holds this connection open for as long as the tab is - potentially the
    // whole life of a run - so it is special-cased HERE, before the request ever reaches
    // `route`, and handed to its OWN thread (no async runtime; see this module's own top
    // doc comment). Every other path below but the two files' is answered on THIS thread, and closed,
    // before the next request is.
    if let Some((method, target)) = &parsed {
        let path = target.split('?').next().unwrap_or(target);
        if method == "GET" && path == "/api/console/stream" {
            // `Last-Event-ID` wins over the query string when present (see the header
            // drain's own doc above): it is the one signal that survives an ordinary
            // dropped connection with the browser's actual last-applied position, where
            // `since=` in the URL is frozen at whatever `connectStream` was first called
            // with.
            let since = last_event_id.unwrap_or_else(|| {
                query_param(target, "since")
                    .and_then(|v| v.parse::<Position>().ok())
                    .unwrap_or(0)
            });
            // The snapshot's own `progress_head` (adj-u94c2-verdict-reject-progress-floor-
            // race): mirrors `since` exactly so the stream's progress floor is fixed at
            // connect time from the client's own cursor, never derived from whatever the
            // stream's first live poll happens to observe.
            let progress_since = query_param(target, "progress_since")
                .and_then(|v| v.parse::<Position>().ok())
                .unwrap_or(0);
            let instance = query_param(target, "instance")
                .map(percent_decode)
                .filter(|s| !s.is_empty());
            let provider = Arc::clone(provider);
            std::thread::spawn(move || {
                serve_console_stream(
                    stream,
                    provider.as_ref(),
                    instance.as_deref(),
                    since,
                    progress_since,
                );
            });
            return Ok(());
        }
        // A RUN AS ONE FILE (spec 305): read, made and written on a thread of its own, since a long
        // run takes a while and every other request waits on this thread.
        if method == "GET" && path == "/api/console/run/file" {
            let run_provider = Arc::clone(run_provider);
            let (target, project) = (target.clone(), project.to_string());
            answer_apart(stream, move || {
                run_file(&target, run_provider.as_ref(), &project)
            });
            return Ok(());
        }
        // THE PROJECT'S UNDERSTANDING AS ONE FILE (spec 306), on a thread of its own likewise.
        if method == "GET" && path == "/api/console/understanding/file" {
            let (graph, runs) = (Arc::clone(graph_provider), Arc::clone(runs_provider));
            let (owed, memory) = (Arc::clone(owed_provider), Arc::clone(memory_provider));
            let places = Arc::clone(places_provider);
            let project = project.to_string();
            answer_apart(stream, move || {
                let graph = |instance: Option<&str>, tests, resolution| {
                    graph(instance, tests, resolution).into()
                };
                let made = understanding_file(
                    graph,
                    runs.as_ref(),
                    owed.as_ref(),
                    memory.as_ref(),
                    places.as_ref(),
                    &project,
                );
                made.map_or_else(
                    |refused| refused,
                    |file| Response::rendered(200, HTML_CONTENT_TYPE, file).of_project(&project),
                )
            });
            return Ok(());
        }
    }

    // Every other path reads through the plain `&F` the pre-existing dispatch below always
    // expected - shadowed here so that body stays byte-identical to before this criterion - and
    // through each other plain provider likewise.
    let provider = provider.as_ref();
    let run_provider = run_provider.as_ref();
    let (graph_provider, runs_provider) = (graph_provider.as_ref(), runs_provider.as_ref());
    let (owed_provider, memory_provider) = (owed_provider.as_ref(), memory_provider.as_ref());
    let places_provider = places_provider.as_ref();
    // The graph a whole-graph read drew, freed once the answer is written and its connection
    // closed, so the answer never waits on the freeing. It is freed here, before the next
    // request is answered, not on a thread of its own: a freeing beside the next read contends
    // with that read's allocations and slows both, so requests made back to back would each pay
    // several times the freeing.
    let mut drawn = Graph::default();
    let response = match parsed {
        None => Response::text(400, "bad request"),
        Some((method, target)) => {
            let path = target.split('?').next().unwrap_or(&target);
            // The selected instance to ATTACH to (spec 50, criterion 3), decoded like a seed id
            // (the id is opaque). Absent/empty means the dash's own local project. Threaded to the
            // store providers so a per-request open lands on the right instance's stores.
            let instance = query_param(&target, "instance").map(percent_decode);
            let instance = instance.as_deref().filter(|s| !s.is_empty());
            if method == "GET" && path == "/api/instances" {
                // The LANDING list is a registry projection - no per-instance store read.
                let instances = instances_provider();
                route(
                    &method,
                    &target,
                    &[],
                    &Graph::default(),
                    &[],
                    &HashMap::new(),
                    configured_max_retries,
                    "",
                    base,
                    &instances,
                )
            } else if method == "GET" && path == RUNS_ROUTE {
                // Every run of the project, answered before the arm below reads the current one.
                Response::listed(runs_provider())
            } else if method == "GET" && path == OWED_ROUTE {
                Response::listed(owed_provider())
            } else if method == "GET" && path == SYSTEM_ROUTE {
                let resolution = rigger_domain::community::DEFAULT_RESOLUTION;
                let read: GraphRead = graph_provider(instance, Tests::Exclude, resolution).into();
                let answer = Response::listed(Ok(SystemView::of(&read)));
                drawn = read.graph;
                answer
            } else if method == "GET" && path == "/api/console/workflow" {
                Response::json_or_why(workflow_provider())
            } else if method == "GET" && path == "/api/console/part" {
                let id = query_param(&target, "id").map(percent_decode);
                Response::json_or_why(part_provider(&id.unwrap_or_default()))
            } else if method == "GET" && path == "/api/console/part/records" {
                let id = query_param(&target, "id").map(percent_decode);
                let id = id.unwrap_or_default();
                let shown = query_param(&target, "shown").and_then(|v| v.parse().ok());
                Response::listed(
                    memory_provider().map(|memory| {
                        PartRecordView::listed(&memory, &id, shown.unwrap_or_default())
                    }),
                )
            } else if method == "GET" && path == MEMORY_ROUTE {
                let asked = MemoryAsked::of(&target);
                Response::listed(memory_provider().map(|memory| MemoryView::of(&memory, &asked)))
            } else if method == "GET" && path == RECORD_ROUTE {
                let id = query_param(&target, "id").map(percent_decode);
                let id = id.unwrap_or_default();
                let read = memory_provider();
                Response::listed(read.map(|memory| RecordView::of(&memory, &id, places_provider)))
            } else if method == "GET" && path == "/api/console/words" {
                let text = query_param(&target, "text").map(percent_decode);
                let words: Vec<String> = (text.unwrap_or_default().split_whitespace())
                    .map(str::to_string)
                    .collect();
                Response::json_or_why(words_provider(&words))
            } else if method == "GET" && path == GROUPS_ROUTE {
                // The dash's own project's code, from the graph alone.
                match tests_param(&target) {
                    Err(refusal) => Response::text(400, &format!("dash: {refusal}")),
                    Ok(tests) => {
                        let read: GraphRead =
                            graph_provider(None, tests, request_resolution(&target)).into();
                        let answer = Response::json_or_why(GroupsView::of(&target, &read));
                        drawn = read.graph;
                        answer
                    }
                }
            } else if method == "GET" && path == RUN_ROUTE {
                about_run(&target, run_provider, OpenedRunView::of)
            } else if method == "GET" && path == RUN_ACCOUNT_ROUTE {
                about_run(&target, run_provider, AccountView::of)
            } else if method == "GET" && path == RUN_STORY_ROUTE {
                about_run(&target, run_provider, RunStoryView::of)
            } else if method == "GET" && path == RUN_FEED_ROUTE {
                let after = query_param(&target, "after").and_then(|v| v.parse().ok());
                let text = query_param(&target, "text").map(percent_decode);
                about_run(&target, run_provider, |run| {
                    FeedView::of(run, after, &text.unwrap_or_default())
                })
            } else if method == "GET" && path == "/api/console/run/feed/words" {
                let at = query_param(&target, "at").and_then(|v| v.parse().ok());
                about_run(&target, run_provider, |run| {
                    at.and_then(|at| feed::whole(run, at))
                })
            } else if method == "GET" && target.starts_with("/api/") {
                // The DIRECTED-CALL views (spec 52 c4) dispatch to the store-side traversal through
                // the SAME lazy provider - checked BEFORE the polled read so a `view=calls` request
                // opens only the calls provider, never the whole-graph read. `calls_route` returns
                // `None` for every other `/api/graph` request (and every non-graph path), so those
                // fall through to the byte-identical neighborhood / overview / drill path below.
                //
                // The graph's `tests=exclude|include|only` filter rides every `/api/graph` read, the
                // directed-call views included; a value that is none of the three is refused 400
                // before any provider is consulted.
                let tests = tests_param(&target);
                if let (true, Err(refusal)) = (path == "/api/graph", &tests) {
                    Response::text(400, &format!("dash: {refusal}"))
                } else if let Some(resp) = (path == "/api/graph")
                    .then(|| calls_route(instance, &target, calls_provider))
                    .flatten()
                {
                    resp
                } else if path == "/api/graph" {
                    // The whole-graph views read the projection through the SEPARATE lazy
                    // provider, opened HERE and never on the state poll (spec 45, criterion 1),
                    // from the SELECTED instance's store (spec 50, criterion 3). The polled run
                    // inputs are read only when the answer needs the run's events: a unit seed
                    // re-pointed onto its content ([`graph_route`]).
                    let read: GraphRead = graph_provider(
                        instance,
                        tests.unwrap_or_default(),
                        request_resolution(&target),
                    )
                    .into();
                    let answer = graph_route(
                        &target,
                        &read.graph,
                        &read.withheld,
                        read.tests_hidden,
                        read.label.as_ref(),
                        || provider(instance).map(|(events, ..)| events),
                    );
                    // A graph view states what its read describes in its headers (the route
                    // counts its own answer's withheld hits).
                    drawn = read.graph;
                    answer
                } else {
                    match provider(instance) {
                        Ok((events, progress, liveness, questions, root)) => {
                            // Only the run snapshot draws the run-seeded graph, and states what
                            // that read describes in its body, beside the decisions it draws, and
                            // only it names the run branch; every other `/api/*` path answers
                            // from the run inputs alone.
                            let (read, run_branch) = if path == "/api/state" {
                                (
                                    state_graph_provider(instance, &events),
                                    run_branch(root.as_deref(), &events),
                                )
                            } else {
                                (GraphRead::default(), String::new())
                            };
                            let answer = route_hiding(
                                &method,
                                &target,
                                &events,
                                &read.graph,
                                &read.withheld,
                                read.tests_hidden,
                                read.label.as_ref(),
                                &progress,
                                &liveness,
                                configured_max_retries,
                                Release {
                                    run_branch: &run_branch,
                                    base,
                                    questions,
                                    merged: &|events, base| merged_provider(instance, events, base),
                                },
                                &[],
                                root.as_deref().unwrap_or_default(),
                            );
                            drawn = read.graph;
                            answer
                        }
                        Err(e) => Response::store_unread(&e),
                    }
                }
            } else if method == "GET" && matches!(path, "/" | "/index.html" | "/console") {
                // THE PAGE (spec 94 criterion 1): the Mission Control shell, at the dashboard's own
                // address as at `/console` (spec 307). Answered here alone, since its header names
                // this dash's project (spec 308), which the router is not told; a query naming
                // another project is not read.
                Response::rendered(200, HTML_CONTENT_TYPE, console_page(project))
            } else {
                // The console's assets, 404, and the 405 read-only guard need no projection
                // input.
                route(
                    &method,
                    &target,
                    &[],
                    &Graph::default(),
                    &[],
                    &HashMap::new(),
                    configured_max_retries,
                    "",
                    base,
                    &[],
                )
            }
        }
    };
    let written = response.write_to(&mut stream);
    drop(stream);
    drop(drawn);
    written
}

/// Env override for [`serve_console_stream`]'s poll interval (milliseconds) - how often it
/// re-consults `provider` for new console events/progress lines. Tiny by default so the
/// spec's one-second delivery bound has ample margin; the crate's own tests can shrink it
/// further for a tight deadline, mirroring the binary's `main.rs` `DASH_REAP_POLL_ENV` pattern
/// for the same "real cadence in production, fast in tests" shape.
const DASH_STREAM_POLL_MS_ENV: &str = "RIGGER_DASH_STREAM_POLL_MS";
/// Env override for the `liveness` frame's cadence (milliseconds), matching Design's "every
/// 5 s while any spawn is live".
const DASH_STREAM_LIVENESS_MS_ENV: &str = "RIGGER_DASH_STREAM_LIVENESS_MS";
/// Env override for the `heartbeat` frame's cadence (milliseconds), matching Design's
/// "every 15 s".
const DASH_STREAM_HEARTBEAT_MS_ENV: &str = "RIGGER_DASH_STREAM_HEARTBEAT_MS";

/// Read an env-overridable millisecond duration, clamped to at least 1ms so a `0` override
/// can never spin a poll loop.
fn env_duration_ms(key: &str, default_ms: u64) -> Duration {
    let ms = std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default_ms)
        .max(1);
    Duration::from_millis(ms)
}

/// Write one SSE frame (`event: <name>\ndata: <json>\n\n`, or `event: <name>\nid: <id>\ndata:
/// <json>\n\n` when `id` is given) and flush it immediately - a stream client must see each
/// frame as it is produced, never buffered behind the next one.
///
/// `id` is `Some` ONLY for the `event` frame kind (`adj-u94c3-verdict-reject-stream-
/// reconnect-duplicate-events`'s fix): it is the position-carrying frame `connectStream`
/// resumes by, and the `id:` line is what keeps a real `EventSource`'s own `lastEventId`
/// current, so its native reconnect sends a meaningful `Last-Event-ID` request header
/// (`handle_conn` reads it back) instead of replaying from whatever `since=` the URL was
/// constructed with at page-load, which a browser's automatic retry never re-evaluates.
/// `progress`/`liveness`/`heartbeat` carry no `id:` - `progress` in particular lives in a
/// SEPARATE position space from `since=`'s (its own `progress_since` cursor already resumes
/// it), and stamping it here would corrupt `Last-Event-ID`'s meaning for the event feed.
fn write_sse(
    w: &mut impl Write,
    event: &str,
    id: Option<Position>,
    data: &serde_json::Value,
) -> io::Result<()> {
    match id {
        Some(id) => write!(w, "event: {event}\nid: {id}\ndata: {data}\n\n")?,
        None => write!(w, "event: {event}\ndata: {data}\n\n")?,
    }
    w.flush()
}

/// Write the retained-window refusal [`serve_console_stream`]'s own guard sends, and close
/// the connection - a real, parseable HTTP response (via the same [`Response::write_to`]
/// every other route answers through, so it carries the same [`DASH_HEADER`]
/// marker), never a bare socket drop. `410 Gone` names the position
/// itself as no longer obtainable (as opposed to `404`, which would say the RESOURCE - the
/// stream endpoint - does not exist, which is false) and points the reader at the recovery
/// this guard exists to trigger: re-fetch the snapshot and resume from its head.
fn write_retained_window_gone(stream: &mut TcpStream, since: Position, floor: Position) {
    let body = format!(
        "position {since} is older than the earliest position this store still retains \
         ({floor}); re-fetch /api/console/snapshot and resume the stream from its head"
    );
    let _ = Response::text(410, &body).write_to(stream);
}

/// Serve ONE `/api/console/stream` connection until the client disconnects (spec 94,
/// criterion 2: THE STREAM) - runs on its own thread ([`d-u94c2-stream-threading`],
/// [`handle_conn`]'s own doc), so it never holds up another request.
///
/// Carries `text/event-stream` frames, re-consulting the SAME per-request `provider` every
/// other route already reads on a short poll (never a store subscription - a second, parallel
/// read mechanism the rest of the dash does not have): `event` (one [`CONSOLE_EVENT_TYPES`]
/// event past `since`, in position order, of the run or of the questions of other runs,
/// [`Questions::asked_before`], so an answer given in another clone reaches the page as it lands), `progress` (one progress line past
/// `progress_since`, in position order - the snapshot's own `progress_head`, the client's
/// cursor into the SAME separate progress store, mirroring `since`/`head` exactly:
/// `adj-u94c2-verdict-reject-progress-floor-race`. The floor is fixed HERE, at connect time,
/// from that cursor - never derived from whatever the stream's own first live poll happens
/// to observe, or a line recorded between the snapshot fetch and that first poll would be
/// silently and permanently lost, in neither the snapshot (already fetched) nor the stream
/// (floored away)), `liveness` (all marker ages, every [`DASH_STREAM_LIVENESS_MS_ENV`] while
/// any spawn is live), and `heartbeat` (every [`DASH_STREAM_HEARTBEAT_MS_ENV`]
/// unconditionally). One comment line comes with the headers, since a browser says that the
/// stream opened only at the first byte of its body. A `provider` failure degrades to a silent retry on the next poll - the
/// same best-effort discipline every other `/api/*` route keeps, never a torn-down
/// connection with no explanation (the client's own health strip reads staleness from the
/// frame cadence, not from a socket close). BEFORE any of that: the retained-window guard
/// documented on its own `if` below, which may answer `410` and return without ever
/// writing the `200`/`text/event-stream` header at all.
fn serve_console_stream<F>(
    mut stream: TcpStream,
    provider: &F,
    instance: Option<&str>,
    since: Position,
    progress_since: Position,
) where
    F: Fn(Option<&str>) -> Result<DashInputs, String>,
{
    // THE STREAM's retained-window guard (spec 94 criterion 3's own CONSTRAINTS WALK,
    // "Stream drop": "a gap beyond the server's retained window triggers a snapshot
    // re-fetch" - `adj-u94c3-r2-verdict-reject-retained-window-gap-refetch`). A
    // reconnecting client's `since=`/`Last-Event-ID` names a position it has ALREADY
    // applied; if the store's own current floor - the smallest [`Position`] any row (of
    // ANY type, not just a console one) still occupies - has moved PAST that position,
    // something that once sat between them is gone (`rigger reset --derived` deletes every
    // derived row of the run stream; a later hygiene operation may cover more ground), and
    // resuming with `since` as though nothing had changed would
    // silently miss whatever stood there. `since == 0` is the "from the very start"
    // sentinel a fresh tab's first-ever connect always carries, never a stale cursor, so
    // it is exempt; an empty store (`floor` is `None` - no row anywhere yet) exempts
    // every `since` the same way, because there is nothing to have pruned.
    //
    // The refusal is a REAL, DISTINCT non-200 HTTP response ([`write_retained_window_gone`])
    // rather than a bare closed socket, because a real `EventSource` treats the two
    // completely differently: a network-level close is a "reestablish the connection"
    // per the SSE spec, so the browser's OWN built-in retry reopens this exact URL,
    // forever, at the identical stale `since=` - the very stall this guard exists to
    // end. A non-200 response is instead a "fail the connection": `readyState` is set to
    // `CLOSED` and `error` fires ONCE with no further auto-retry, which is the one signal
    // `connectStream`'s `onerror` handler (`crates/rigger-dash/src/console.html`) can act on to re-fetch
    // `/api/console/snapshot`, `fold_reset` onto the CURRENT state, and reopen the stream
    // from the fresh head - rather than replaying a position the store can never serve
    // again.
    if since > 0 {
        if let Ok((events, ..)) = provider(instance) {
            if let Some(floor) = events.iter().map(|e| e.position).min() {
                if since < floor {
                    write_retained_window_gone(&mut stream, since, floor);
                    return;
                }
            }
        }
    }

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\
         {}: {}\r\nConnection: close\r\n\r\n:\n",
        DASH_HEADER,
        env!("CARGO_PKG_VERSION"),
    );
    if stream.write_all(header.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    let poll = env_duration_ms(DASH_STREAM_POLL_MS_ENV, 200);
    let liveness_every = env_duration_ms(DASH_STREAM_LIVENESS_MS_ENV, 5_000);
    let heartbeat_every = env_duration_ms(DASH_STREAM_HEARTBEAT_MS_ENV, 15_000);

    let mut last_event = since;
    // Fixed at connect time from the client's own cursor (the snapshot's `progress_head`),
    // exactly like `last_event` above starts from `since` - never derived from whatever the
    // first live poll happens to observe (`adj-u94c2-verdict-reject-progress-floor-race`).
    let mut progress_floor = progress_since;
    let mut last_liveness = Instant::now()
        .checked_sub(liveness_every)
        .unwrap_or_else(Instant::now);
    let mut last_heartbeat = Instant::now();

    loop {
        if let Ok((events, progress_events, liveness_ages, questions, root)) = provider(instance) {
            let root = root.as_deref().unwrap_or_default();
            let mut new_events: Vec<&Event> = (events.iter().chain(&questions.asked_before))
                .filter(|e| is_console_event(e) && e.position > last_event)
                .collect();
            new_events.sort_by_key(|e| e.position);
            for e in new_events {
                if write_sse(
                    &mut stream,
                    "event",
                    Some(e.position),
                    &console_event_wire(e, root),
                )
                .is_err()
                {
                    return;
                }
                last_event = e.position;
            }

            let mut new_progress: Vec<&Event> = progress::agent_progress_events(&progress_events)
                .filter(|e| e.position > progress_floor)
                .collect();
            new_progress.sort_by_key(|e| e.position);
            for e in new_progress {
                let wire = console_progress_wire(e);
                let v = serde_json::to_value(&wire).unwrap_or(serde_json::Value::Null);
                if write_sse(&mut stream, "progress", None, &v).is_err() {
                    return;
                }
                progress_floor = e.position;
            }

            if !liveness_ages.is_empty() && last_liveness.elapsed() >= liveness_every {
                let v = serde_json::json!({ "ages": liveness_ages });
                if write_sse(&mut stream, "liveness", None, &v).is_err() {
                    return;
                }
                last_liveness = Instant::now();
            }
        }

        if last_heartbeat.elapsed() >= heartbeat_every {
            if write_sse(&mut stream, "heartbeat", None, &serde_json::json!({})).is_err() {
                return;
            }
            last_heartbeat = Instant::now();
        }

        std::thread::sleep(poll);
    }
}

// `crates/rigger-dash/build/console_wasm.rs` is `#[path]`-included here too (alongside `build.rs` and
// `tests/console_wasm_build_periphery.rs`), gated to `#[cfg(test)]` so the nested-cargo-
// invocation logic never compiles into the shipped binary - only `mod tests` below needs
// it, to reproduce `build.rs`'s own nested build independently. Declared at THIS nesting
// level (a sibling of `mod tests`, not nested inside it) because `#[path]` on an item
// nested inside an INLINE module (one with no file of its own, like `mod tests { .. }`)
// resolves against a synthetic `<dir>/<mod-name>/` segment for every enclosing inline
// module - real only when that module loaded from its own file, fictional here, so the
// OS's own directory traversal cannot walk through it no matter how many `../` follow.
#[cfg(test)]
#[path = "../build/console_wasm.rs"]
#[allow(dead_code)]
mod console_wasm;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{
        Edge, Node, KIND_AGENT, KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_CONCEPT, KIND_DESIGN_DOC,
        KIND_FILE, KIND_RATIONALE, KIND_UNIT, REL_CALLS, REL_DECIDED, REL_GOVERNS,
        REL_IN_COMMUNITY, REL_REALIZES, REL_REFERENCES, TIER_AMBIGUOUS, TIER_EXTRACTED,
        TIER_INFERRED,
    };
    use crate::eventstore::Event;
    use crate::spawn::SpawnEvent;
    use crate::test_support::assert_decisions_region_discloses_progressively;
    use crate::test_support::chain_graph;
    use crate::test_support::ev;
    use crate::test_support::positioned;
    use crate::test_support::star_graph;
    use rigger_domain::community::{grain, DEFAULT_RESOLUTION};
    use rigger_process::whole_line::writes_of;

    // GIVEN a line the dash, or the run that started it, says on the stderr they share, WHEN it
    // is said, THEN the line and its newline reach the stream in one write, which a pipe keeps
    // whole, so the other process's line written there meanwhile never lands inside it.
    crate::test_cases! {
        the_serving_line_reaches_its_stream_in_one_write: assert_eq!(
            writes_of(|out| announce_serving(out, "127.0.0.1:7421".parse().unwrap())),
            [b"rigger dash: serving on http://127.0.0.1:7421/ (read-only; Ctrl-C to stop)\n"]
        );
        the_runs_pointer_to_its_dash_reaches_its_stream_in_one_write: assert_eq!(
            writes_of(|out| announce_run_serving(out, "http://127.0.0.1:7421/")),
            [b"rigger dash: serving this run at http://127.0.0.1:7421/\n"]
        );
        a_connection_error_reaches_its_stream_in_one_write: assert_eq!(
            writes_of(|out| report_error(out, "connection", &"reset by peer")),
            [b"rigger dash: connection error: reset by peer\n"]
        );
        an_accept_error_reaches_its_stream_in_one_write: assert_eq!(
            writes_of(|out| report_error(out, "accept", &"too many open files")),
            [b"rigger dash: accept error: too many open files\n"]
        );
    }

    /// A `GET target` against the router with no run, graph, progress or instances - the
    /// static routes (the old page, the console's assets, an unknown path).
    fn get_static(target: &str) -> Response {
        route(
            "GET",
            target,
            &[],
            &Graph::default(),
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        )
    }

    /// The console page of a project, asserted to carry each `(needle, why)` - returned so a
    /// caller can check further.
    fn assert_console_page_carries(needles: &[(&str, &str)]) -> String {
        let body = console_page("rigger");
        for (needle, why) in needles {
            assert!(body.contains(needle), "{why}: {body}");
        }
        body
    }

    fn seeded_run() -> Vec<Event> {
        positioned(vec![
            ev(
                "UnitStarted",
                r#"{"id":"u1","spec_criterion":"do the thing"}"#,
            ),
            ev("UnitStatus", r#"{"id":"u1","status":"green"}"#),
            ev("GateVerdict", r#"{"gate":"cargo test","pass":true}"#),
            ev("GateVerdict", r#"{"gate":"cargo test","pass":false}"#),
            ev("UnitStatus", r#"{"id":"u1","status":"reviewed"}"#),
            ev("UnitIntegrated", r#"{"id":"u1","commit":"abc123"}"#),
        ])
    }

    fn local_instance(project: &str, root: &str, hb: u64) -> crate::registry::Instance {
        crate::registry::Instance {
            project: project.to_string(),
            root: root.to_string(),
            store: crate::registry::StoreIdentity::Local {
                path: format!("{root}/.rigger/events.db"),
            },
            heartbeat_ms: hb,
            writer: crate::registry::Writer::Driver,
        }
    }

    /// The landing projection (spec 50 c3): registry entries become sorted, credential-free
    /// [`InstanceView`] rows. Order is deterministic (by project then root) regardless of the
    /// registry's filesystem order, the `id` round-trips the registry entry's stable id (so the
    /// client can echo it back on `?instance=`), and a shared endpoint is carried VERBATIM from
    /// the already-redacted registry - the view never re-derives a label from a raw connection.
    #[test]
    fn instance_views_project_a_sorted_credential_free_landing() {
        let shared = crate::registry::Instance {
            project: "alpha".to_string(),
            root: "/home/dev/alpha".to_string(),
            // Already redacted at registration - the view must carry exactly this, no credential.
            store: crate::registry::StoreIdentity::Shared {
                endpoint: "kurrentdb://db.example:2113".to_string(),
            },
            heartbeat_ms: 4_000,
            writer: crate::registry::Writer::Driver,
        };
        // Registry order is unspecified; hand them in reverse of the expected sort.
        let insts = vec![
            local_instance("beta", "/home/dev/beta", 5_000),
            shared.clone(),
        ];
        let views = instance_views(&insts, 9_000, &shared.id());
        assert_eq!(
            views.iter().map(|v| v.open).collect::<Vec<_>>(),
            vec![true, false],
            "only the open project's entry is marked"
        );

        assert_eq!(
            views.iter().map(|v| v.project.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "beta"],
            "the landing is sorted by project, not by the registry's filesystem order"
        );
        let a = &views[0];
        assert_eq!(
            a.id,
            shared.id(),
            "the id round-trips the registry entry id"
        );
        assert_eq!(a.kind, "shared");
        assert_eq!(
            a.store, "kurrentdb://db.example:2113",
            "the shared endpoint is carried verbatim from the redacted registry entry"
        );
        assert_eq!(a.age_secs, 5, "age is (now - heartbeat) in whole seconds");
        let b = &views[1];
        assert_eq!(b.kind, "local");
        assert!(
            b.store.ends_with("/.rigger/events.db"),
            "a local instance labels with its sqlite path: {}",
            b.store
        );

        // Not one field of the serialized landing carries a credential fragment.
        let body = instances_json(&views);
        for secret in ["password", "admin", "hunter2", "user:"] {
            assert!(
                !body.contains(secret),
                "landing must be credential-free: {body}"
            );
        }
    }

    /// The landing's freshness clock never goes negative (spec 50 c3): under clock skew an instance's
    /// heartbeat stamp can be AHEAD of the reader's `now`, and `age_secs` is a `saturating_sub`, so it
    /// FLOORS at 0 (the "live" sentinel the page renders) rather than underflowing. The sorted-landing
    /// test only exercises PAST heartbeats; this pins the future-heartbeat edge.
    #[test]
    fn instance_view_age_floors_at_zero_for_a_future_heartbeat() {
        // heartbeat_ms strictly AFTER now (now=1_000ms, heartbeat=9_000ms - 8s in the future).
        let insts = vec![local_instance("alpha", "/home/dev/alpha", 9_000)];
        let views = instance_views(&insts, 1_000, "");
        assert_eq!(
            views[0].age_secs, 0,
            "a future heartbeat floors age at 0 (saturating_sub), never an underflow"
        );
    }

    /// `/api/instances` (spec 50 c3): the landing route renders the supplied instance list as a
    /// JSON array the page reads to populate its instance picker. It is a GET-only read like every
    /// other `/api/*` path, and needs no run/graph inputs (they are empty here) - the landing is a
    /// registry projection, independent of any single instance's store.
    #[test]
    fn api_instances_route_renders_the_landing_list() {
        let views = instance_views(
            &[
                local_instance("alpha", "/home/dev/alpha", 1_000),
                local_instance("beta", "/home/dev/beta", 1_000),
            ],
            1_000,
            "",
        );
        let r = route(
            "GET",
            "/api/instances",
            &[],
            &Graph::default(),
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &views,
        );
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "application/json");
        let body = String::from_utf8(r.body).unwrap();
        assert!(body.contains("\"instances\""), "wraps the list: {body}");
        assert!(
            body.contains("alpha") && body.contains("beta"),
            "lists every registered instance: {body}"
        );
        assert!(
            body.contains(&views[0].id),
            "carries the attach selector id: {body}"
        );
    }

    /// Spec 93 criterion 3, THE BUILD EMBEDS IT ("the bytes served at `/console/core.wasm`
    /// equal the artifact the nested build produced for this tree"): the route serves the
    /// SAME bytes `build.rs` embedded, as `application/wasm`, and never touches the run/
    /// graph inputs (empty here, like the other static routes above).
    #[test]
    fn console_core_wasm_route_serves_the_embedded_artifact_as_application_wasm() {
        let r = get_static("/console/core.wasm");
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "application/wasm");
        assert_eq!(r.body, CONSOLE_CORE_WASM);
    }

    /// Spec 93 criterion 3: "the artifact is under 3 MB". Cheap - inspects the already-
    /// embedded constant, no cross-compile.
    #[test]
    fn console_core_wasm_artifact_is_under_the_three_megabyte_budget() {
        const THREE_MB: usize = 3 * 1024 * 1024;
        assert!(
            !CONSOLE_CORE_WASM.is_empty(),
            "the embedded console-core wasm module must not be empty"
        );
        assert!(
            CONSOLE_CORE_WASM.len() < THREE_MB,
            "console-core's wasm artifact is {} bytes, over the 3 MB budget (spec 93 \
             criterion 3)",
            CONSOLE_CORE_WASM.len()
        );
    }

    /// Spec 93 criterion 3: "the bytes served at `/console/core.wasm` equal the artifact
    /// the nested build produced for this tree" - proven for real, not by construction:
    /// independently re-cross-compiles `console-core` for `wasm32-unknown-unknown` a
    /// SECOND time (never `build.rs`'s own already-embedded copy) and compares the two
    /// byte-for-byte. A real, permanent per-`cargo test` cost (a second wasm cross-
    /// compile), so - matching this codebase's own established shape for exactly this
    /// tradeoff (`tests/core_lane_purity_audit.rs`'s `RIGGER_CORE_LANE_VERIFY=1`,
    /// `crates/console-core/tests/exports.rs`'s `RIGGER_CONSOLE_CORE_ABI_VERIFY=1`) - it is
    /// skipped, not failed, unless `RIGGER_CONSOLE_WASM_EMBED_VERIFY=1` is set.
    #[test]
    fn embedded_artifact_matches_a_fresh_independent_nested_build() {
        if std::env::var("RIGGER_CONSOLE_WASM_EMBED_VERIFY").as_deref() != Ok("1") {
            eprintln!(
                "skipping embedded_artifact_matches_a_fresh_independent_nested_build: set \
                 RIGGER_CONSOLE_WASM_EMBED_VERIFY=1 to actually re-cross-compile console-core \
                 for wasm32-unknown-unknown a second time and compare it byte-for-byte \
                 against the artifact this crate's own build.rs already embedded (see this \
                 test's own doc comment for why it is opt-in)"
            );
            return;
        }
        let project_root = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        let scratch = tempfile::tempdir().expect("tempdir");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let artifact = console_wasm::build_wasm_artifact(
            &project_root,
            &cargo,
            "wasm32-unknown-unknown",
            scratch.path(),
        )
        .unwrap_or_else(|e| panic!("independent nested build failed: {e}"));
        let fresh_bytes = std::fs::read(&artifact)
            .unwrap_or_else(|e| panic!("reading {}: {e}", artifact.display()));
        assert_eq!(
            fresh_bytes, CONSOLE_CORE_WASM,
            "the artifact embedded at /console/core.wasm must equal what an independent \
             nested build produces for this exact tree"
        );
    }

    /// Spec 94 criterion 1, THE PAGE IS THE MOCK'S SHELL: the console page
    /// carries every named region (header, tab bar, health strip, the seven views, dock,
    /// scrubber, statusline) with the mock's own class names, plus the light-theme tokens
    /// on bare `:root` and the dark-theme tokens verbatim under BOTH the system media
    /// query and an explicit `[data-theme="dark"]` override (so a person's own choice
    /// always wins over the system default, in both directions). How the
    /// server answers it is `tests/console_shell_periphery.rs`'s.
    #[test]
    fn the_console_page_is_the_shell_with_mock_regions_and_both_theme_token_blocks() {
        let body = console_page("rigger");

        for region in [
            "id=\"app\"",
            "header class=\"top\"",
            "nav class=\"tabs\"",
            "id=\"health\"",
            "class=\"view\"",
            "aside class=\"dock\"",
            "footer class=\"scrub\"",
            "class=\"statusline",
        ] {
            assert!(
                body.contains(region),
                "missing shell region {region:?}: {body}"
            );
        }
        for view in [
            "fleet", "theater", "agents", "court", "map", "plan", "brief",
        ] {
            assert!(
                body.contains(&format!("data-view=\"{view}\"")),
                "missing the {view:?} view region: {body}"
            );
        }

        // The light tokens live on bare `:root`, unconditionally.
        assert!(
            body.contains(":root{")
                && body.contains("--bg:#F2F5F7")
                && body.contains("--accent:#B86F2E"),
            "light-theme tokens must be verbatim on bare :root: {body}"
        );
        // The dark tokens are verbatim under BOTH the system preference and the explicit
        // override, so an explicit choice always beats the system default either way.
        assert!(
            body.contains("prefers-color-scheme: dark")
                && body.contains(":root:not([data-theme=\"light\"])")
                && body.contains("--bg:#0C141B"),
            "dark tokens must apply under the system media query: {body}"
        );
        assert!(
            body.contains(":root[data-theme=\"dark\"]")
                && body.matches("--bg:#0C141B").count() >= 2,
            "dark tokens must ALSO apply verbatim under an explicit [data-theme=dark]: {body}"
        );
    }

    /// Spec 94 criterion 1: "no reference to a URL outside its own origin" - the served
    /// page loads its fonts from `/console/fonts/...` (this same origin), never from a
    /// network font host, and carries no other `http(s)://` reference anywhere.
    #[test]
    fn console_route_never_references_an_external_url() {
        let body = assert_console_page_carries(&[(
            "/console/fonts/sora/Sora-400.woff2",
            "fonts must be referenced from this page's own origin",
        )]);
        assert!(
            !body.contains("http://") && !body.contains("https://"),
            "the console shell must reference no URL outside its own origin: {body}"
        );
    }

    /// Spec 94 criterion 1, THE ASSETS: every embedded font and its family's OFL license
    /// text is served at `/console/fonts/<family>/<asset>`, byte-identical to the
    /// embedded artifact, with the correct content type - the woff2 files starting with
    /// the format's own magic, the license text naming the license it is.
    #[test]
    fn console_fonts_route_serves_each_embedded_font_and_its_license_text() {
        let woff2_routes = [
            "/console/fonts/sora/Sora-400.woff2",
            "/console/fonts/sora/Sora-500.woff2",
            "/console/fonts/sora/Sora-600.woff2",
            "/console/fonts/source-sans-3/SourceSans3-400.woff2",
            "/console/fonts/source-sans-3/SourceSans3-600.woff2",
            "/console/fonts/source-sans-3/SourceSans3-400italic.woff2",
            "/console/fonts/jetbrains-mono/JetBrainsMono-400.woff2",
            "/console/fonts/jetbrains-mono/JetBrainsMono-500.woff2",
        ];
        for target in woff2_routes {
            let r = get_static(target);
            assert_eq!(r.status, 200, "{target} must serve 200");
            assert_eq!(r.content_type, "font/woff2", "{target} content type");
            assert!(
                r.body.starts_with(b"wOF2"),
                "{target} must be a real woff2 asset (wOF2 magic): {:x?}",
                &r.body[..r.body.len().min(8)]
            );
        }

        let license_routes = [
            "/console/fonts/sora/OFL.txt",
            "/console/fonts/source-sans-3/OFL.txt",
            "/console/fonts/jetbrains-mono/OFL.txt",
        ];
        for target in license_routes {
            let r = get_static(target);
            assert_eq!(r.status, 200, "{target} must serve 200");
            let body = String::from_utf8(r.body).unwrap();
            assert!(
                body.contains("SIL OPEN FONT LICENSE"),
                "{target} must carry the OFL license text: {body}"
            );
        }
    }

    crate::test_cases! {
        /// An asset name the embedded set does not carry is a plain 404, like every other
        /// unmatched path - no directory listing, no path traversal onto the real filesystem.
        console_fonts_route_404s_for_an_unknown_asset:
            assert_eq!(get_static("/console/fonts/sora/../../../etc/passwd").status, 404);
        unknown_get_path_is_404: assert_eq!(get_static("/does/not/exist").status, 404);
    }

    /// Spec 94 criterion 1 OWNS "the theme toggle's persistence in the browser's
    /// storage": proven the same way this codebase already proves served-page JS
    /// contracts (`page.contains("fetch(...")`, elsewhere in this file) - the page's own
    /// script both READS the stored theme back on load and WRITES it on toggle, under
    /// the same key, so a choice actually round-trips across a reload.
    #[test]
    fn console_page_wires_the_theme_toggles_persistence_round_trip() {
        assert_console_page_carries(&[
            (
                "localStorage.getItem(THEME_KEY)",
                "must restore the persisted theme on load",
            ),
            (
                "localStorage.setItem(THEME_KEY, next)",
                "must persist the theme on toggle",
            ),
            ("themebtn", "the toggle button itself must be present"),
        ]);
    }

    #[test]
    fn root_serves_the_embedded_page_with_the_placeholder_resolved() {
        let r = get_static("/");
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "text/html; charset=utf-8");
        let body = String::from_utf8(r.body).unwrap();
        assert!(body.contains("rigger dash"), "serves the page");
        assert!(
            !body.contains(STATE_PLACEHOLDER),
            "the live page must resolve the state placeholder (to null), not leak the token"
        );
        assert!(
            body.contains("EMBEDDED_STATE = null"),
            "live serving inlines a null state so the page polls"
        );
    }

    /// [`gates_status`] chooses the Gates driver line's outcome from the RECORDED verdict, and on a
    /// `None` verdict it decides passed-vs-running from `advanced` ALONE - it must NEVER fabricate a
    /// `passed` for an off-linear terminal that only *aliases* to green's rank. A recorded verdict
    /// is authoritative (`Some(true)`->passed, `Some(false)`->failed) regardless of `advanced`; a
    /// `None` verdict reads `passed` ONLY when the unit genuinely advanced past the gates (green+),
    /// and `running` otherwise - so a `Failed` / `Escalated` unit with no verdict (`advanced` false)
    /// reads `running`, never a phantom `passed`. Dropping the `advanced` guard on the `None` arm
    /// (rendering `None`=>passed unconditionally) reddens the off-linear case below.
    #[test]
    fn gates_status_never_fabricates_passed_for_an_off_linear_unverdicted_unit() {
        // A recorded verdict is authoritative, independent of the lifecycle position.
        assert_eq!(gates_status(Some(true), false), "passed");
        assert_eq!(gates_status(Some(false), true), "failed");
        assert_eq!(gates_status(Some(false), false), "failed");

        // No verdict + genuinely advanced (green+, gates cleared by passing) => passed.
        assert_eq!(
            gates_status(None, true),
            "passed",
            "a gates-cleared (advanced) unit with no recorded verdict reads passed"
        );
        // No verdict + NOT advanced (pre-gate window, OR an off-linear Failed/Escalated whose rank
        // merely aliases to green) => running, NEVER a fabricated passed.
        assert_eq!(
            gates_status(None, false),
            "running",
            "no verdict off the linear-advance path reads running, never a phantom passed"
        );
        assert_ne!(
            gates_status(None, false),
            "passed",
            "an off-linear (Failed/Escalated) unit with no recorded verdict must never read Gates:passed"
        );

        // `advanced_past_gates` is TRUE only for the linear-advance ranks, FALSE for the off-linear
        // terminals a numeric rank would alias to green - the exact conflation the fix removes.
        for s in [
            ledger::Status::Green,
            ledger::Status::Verified,
            ledger::Status::Reviewed,
            ledger::Status::Integrated,
        ] {
            assert!(
                advanced_past_gates(s),
                "{s:?} is on the linear-advance path"
            );
        }
        for s in [
            ledger::Status::Pending,
            ledger::Status::Grounding,
            ledger::Status::Red,
            ledger::Status::Failed,
            ledger::Status::Escalated,
        ] {
            assert!(
                !advanced_past_gates(s),
                "{s:?} did not clear the gates by advancing, so it must not alias to green"
            );
        }
    }

    /// Spec 19b, unit 1 (always-on dash, "on `DEFAULT_PORT` or the next free port so
    /// concurrent harnesses each get their own"): the bind binds the requested start port when
    /// it is free, and SKIPS to the next free port when it is taken - so a second harness
    /// auto-starting its dash never collides with the first's.
    #[test]
    fn bind_first_free_from_binds_the_start_port_when_free_and_the_next_free_one_when_it_is_taken()
    {
        let bound_port = |start| {
            bind_first_free_from(start)
                .ok()
                .and_then(|listener| listener.local_addr().ok())
                .map(|addr| addr.port())
        };
        // Free: the requested start port is chosen as-is (a lone harness gets DEFAULT_PORT).
        // An ephemeral high port stands in for DEFAULT_PORT so the test never fights a real
        // dash. The retry loop absorbs the rare window where a PARALLEL test grabs the
        // just-released probe port between finding it free and binding it - it is the
        // CONTRACT (pick the requested port when free), not the OS scheduler, under test.
        let mut chose_start = false;
        for _ in 0..25 {
            let start = TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            // The probe listener is dropped, so `start` is free again for the bind.
            if bound_port(start) == Some(start) {
                chose_start = true;
                break;
            }
        }
        assert!(
            chose_start,
            "a free start port must be bound unchanged (a lone harness gets DEFAULT_PORT)"
        );

        // Taken: HOLD an ephemeral port (a first harness's dash), then ask for a dash starting
        // at that same port - it must SKIP the held port for a strictly higher free one, so
        // two concurrent harnesses never collide on one port. Robust because we hold the port
        // ourselves, so the bind can never land on it.
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        let next = bound_port(taken).unwrap();
        assert!(
            next > taken,
            "a busy start port is skipped for the next free one; got {next} for start {taken}"
        );
        drop(held);
    }

    /// Spec 50, criterion 1 (fixed address, no free-port search): `bind_singleton` binds the
    /// EXACT requested address when it is free, and NEVER drifts to another port when the port
    /// is held by an UNRELATED (non-dash) process - that is a genuine conflict surfaced as an
    /// `AddrInUse` error, the deliberate opposite of `bind_first_free_from`'s search-upward behavior.
    #[test]
    fn bind_singleton_binds_the_exact_port_and_never_searches() {
        // A free ephemeral port (learn it, release it): `bind_singleton` returns `Bound` on
        // exactly that address, never a drifted one. The learn-release-rebind window is a
        // TOCTOU under a busy machine (a live dash's poll churn recycles ephemeral ports fast
        // enough to steal the freed port), so interference retries with a FRESH port - the
        // assertion is about bind_singleton's behavior on a genuinely free port, not about
        // winning an OS port race.
        let mut bound_ok = false;
        for _ in 0..16 {
            let free = TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let addr = SocketAddr::from(([127, 0, 0, 1], free));
            match bind_singleton(addr) {
                Ok(SingletonBind::Bound(listener)) => {
                    assert_eq!(
                        listener.local_addr().unwrap().port(),
                        free,
                        "bind_singleton must bind the EXACT requested port, never drift to another"
                    );
                    bound_ok = true;
                    break;
                }
                // The freed port was re-taken in the race window - not our behavior under
                // test; learn a fresh port and try again.
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
                other => panic!("a free port must yield Bound on that exact port, got {other:?}"),
            }
        }
        assert!(
            bound_ok,
            "16 straight ephemeral-port races is not interference; investigate"
        );

        // A port HELD by an unrelated listener that never emits the dash header: a genuine
        // conflict -> AddrInUse, never a silent drift and never a false AlreadyServing.
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held_addr = SocketAddr::from(([127, 0, 0, 1], held.local_addr().unwrap().port()));
        match bind_singleton(held_addr) {
            Err(e) => assert_eq!(
                e.kind(),
                io::ErrorKind::AddrInUse,
                "a non-dash holder is a genuine conflict surfaced as AddrInUse, got {e:?}"
            ),
            Ok(other) => panic!("a non-dash holder must be a genuine conflict, not {other:?}"),
        }
        drop(held);
    }

    /// Spec 50, criterion 1 (singleton): when a rigger dash is ALREADY serving the address,
    /// `bind_singleton` short-circuits to `AlreadyServing(addr)` - recognizing it by the
    /// [`DASH_HEADER`] response header - instead of binding a second port. This is the behavior
    /// a second `rigger dash` invocation relies on to report the existing address and exit clean.
    /// Serialized with the other real-serving dash tests (the spec-44 discipline): this test
    /// brings a REAL dash up and polls it ready, and under a fully parallel suite the readiness
    /// window flakes on load - one dash-serving test at a time keeps the probe deterministic.
    #[test]
    #[serial_test::serial(dash_default_port)]
    fn bind_singleton_short_circuits_on_an_already_serving_rigger_dash() {
        use std::sync::mpsc;
        use std::time::Instant;

        // Bring a REAL dash up on an ephemeral port and wait until it answers as a dash.
        //
        // The port is discovered by binding it and is HELD by that same listener all the way into
        // `serve_on` - it is never released and re-bound. Discovering a port by binding it,
        // DROPPING the listener and re-binding the number is a time-of-check/time-of-use race:
        // in the window between the drop and the re-bind, any `bind(0)` on the machine (a sibling
        // test, or a second agent running this same suite in another worktree) can be handed the
        // just-freed port. `serve` then fails AddrInUse and this test, which only ever observes
        // the port, burns its whole deadline and reports a misleading "never came up".
        // `serve_on` is the same race-free seam production uses: `bind_singleton` returns the
        // listener it bound (`SingletonBind::Bound`) and the caller serves on THAT listener.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let provider = |_instance: Option<&str>| -> Result<DashInputs, String> {
            Ok((
                Vec::new(),
                Vec::new(),
                HashMap::new(),
                Questions::none(),
                None,
            ))
        };
        let graph_provider = |_instance: Option<&str>, _tests: Tests, _: f64| Graph::default();
        let instances_provider = Vec::new;
        let calls_provider =
            |_: Option<&str>,
             _: &[String],
             _: crate::contextgraph::Direction,
             _: i64,
             _: &str,
             _: Tests| { crate::contextgraph::CallGraph::default() };
        // A dash that FAILS instead of serving reports its error here, so the failure surfaces
        // LOUD and named (spec 19c) rather than as a silent stall that only shows up much later
        // as an unexplained deadline.
        let (serve_failed, serve_failure) = mpsc::channel();
        std::thread::spawn(move || {
            if let Err(e) = serve_on(
                listener,
                provider,
                no_state_graph,
                unmerged,
                graph_provider,
                calls_provider,
                instances_provider,
                runs_unread,
                owed_unread,
                run_unread,
                workflow_unread,
                words_unread,
                part_unread,
                memory_unread,
                places_unread,
                record_unread,
                3,
                |_, _| "rigger-run".to_string(),
                "origin/main",
                "a project",
            ) {
                let _ = serve_failed.send(e.to_string());
            }
        });

        // Condition-based readiness with a LOAD-PROOF bound: under the fully parallel suite
        // (863 tests saturating every core) the dash thread can starve for many seconds before
        // it answers, and a tight deadline flakes the whole lane. 60s is a bound on brokenness,
        // not an expectation - the loop exits the moment the dash answers (typically <100ms).
        let deadline = Instant::now() + Duration::from_secs(60);
        while !dash_serving_on(port) {
            if let Ok(e) = serve_failure.try_recv() {
                panic!("the dash on port {port} failed instead of serving: {e}");
            }
            assert!(
                Instant::now() < deadline,
                "the dash never came up on port {port} within the deadline"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        // The port is now held by a genuine rigger dash: bind_singleton must NOT bind a second
        // one - it reports the existing address.
        match bind_singleton(addr) {
            Ok(SingletonBind::AlreadyServing(reported)) => assert_eq!(
                reported, addr,
                "the reported address must be the fixed address the singleton already serves"
            ),
            other => {
                panic!("an already-serving rigger dash must short-circuit to AlreadyServing, got {other:?}")
            }
        }
    }

    /// A well-formed HTTP reply that carries NO dash header - any unrelated process holding
    /// the port.
    const NON_DASH_REPLY: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi";

    /// A loopback listener answering every connection with `reply`; returns its port.
    fn serve_reply(reply: impl Into<Vec<u8>>) -> u16 {
        let reply = reply.into();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let _ = s.write_all(&reply);
            }
        });
        port
    }

    /// A loopback holder that writes `prefix` to every connection, then dribbles one
    /// newline-less byte every 100ms forever; returns its port.
    fn serve_dribble(prefix: Vec<u8>) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                if s.write_all(&prefix).is_err() {
                    continue;
                }
                let _ = s.flush();
                loop {
                    if s.write_all(b"a").is_err() || s.flush().is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        port
    }

    /// `dash_serving_on(port)` on a worker thread guarded by a 2s `recv_timeout`, so a
    /// regression to an unbounded probe fails LOUD with `hang` instead of hanging the suite:
    /// the verdict and the wall-clock time it took.
    fn timed_dash_probe(port: u16, hang: &str) -> (bool, Duration) {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let start = Instant::now();
            let served = dash_serving_on(port);
            let _ = tx.send((served, start.elapsed()));
        });
        rx.recv_timeout(Duration::from_secs(2))
            .unwrap_or_else(|_| panic!("{hang}"))
    }

    /// Spec 50, criterion 1: `dash_serving_on` recognizes ONLY a rigger dash (by its
    /// [`DASH_HEADER`]). A raw listener that answers WITHOUT that header is not mistaken for a
    /// dash, so a genuine conflict with an unrelated process is never swallowed as a false
    /// singleton short-circuit.
    #[test]
    fn dash_serving_on_is_false_for_a_non_dash_listener() {
        assert!(
            !dash_serving_on(serve_reply(NON_DASH_REPLY)),
            "a non-dash listener must not be recognized as a rigger dash"
        );
    }

    /// Spec 50, criterion 1 + spec 19c (a hang always surfaces loud, never a stall): `dash_serving_on`
    /// must be bounded in WALL CLOCK against a holder that DRIBBLES bytes - one byte slower than any
    /// per-read timeout while NEVER sending a newline. A probe that bounds only each `read()` (so every
    /// byte resets the timeout) and caps only LINES would spin forever here: `read_line` never returns
    /// (no `\n`) so the line cap never fires. The probe carries an OVERALL deadline and a total-byte
    /// cap, so it returns `false` within a hard bound. The probe runs on a worker thread guarded by a
    /// `recv_timeout`, so a regression to the unbounded loop fails LOUD (the recv times out) instead of
    /// hanging the whole suite.
    #[test]
    fn dash_serving_on_is_bounded_against_a_byte_dribbling_holder() {
        // A plausible status-line start, then an endless newline-less dribble: one byte
        // every 100ms, faster than any single per-read timeout expires but never a `\n`.
        let port = serve_dribble(b"HTTP/1.1 200 OK\r\nX-Filler: ".to_vec());
        let (served, elapsed) = timed_dash_probe(
            port,
            "dash_serving_on HUNG against a byte-dribbling holder - it never returned within 2s \
             (the per-read-only timeout never bounds a newline-less dribble)",
        );
        assert!(
            !served,
            "a dribbling non-dash holder must never be recognized as a rigger dash"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "dash_serving_on must be bounded against a dribbler; it took {elapsed:?}"
        );
    }

    /// Spec 62 round 3 mutation-efficacy follow-up (probe_dash_head extraction,
    /// arch-u62c1-dash-serving-pid-on-duplicates-the-probe-read-loop): `probe_dash_head`'s
    /// `stop_early(&head) || head.len() >= MAX_HEAD_BYTES || head_block_ended(&head)` must fire
    /// `dash_serving_on`'s early exit the INSTANT `stop_early` (the `DASH_HEADER` match) is true,
    /// regardless of the other two conditions - a `||` -> `&&` flip on the FIRST operator ties
    /// the early exit to `head.len() >= MAX_HEAD_BYTES` too (virtually never true for a small
    /// response), silently falling back to waiting for `head_block_ended` (or the deadline) on
    /// every real dash. `dash_serving_on_is_bounded_against_a_byte_dribbling_holder` cannot catch
    /// this: its holder never sends `DASH_HEADER` at all, so `stop_early` is false there under
    /// EITHER version - the flip is invisible unless a holder sends the header FIRST and then
    /// never completes the header block, isolating whether recognition happens on the header
    /// line itself or only once the whole block (or the deadline) resolves.
    ///
    /// This holder does exactly that: it sends a genuine `DASH_HEADER` line immediately, then
    /// dribbles harmlessly forever WITHOUT ever sending the terminating blank line. Correct code
    /// recognizes the header and returns `true` almost immediately (well under the probe's own
    /// 750ms deadline); the mutated `&&` never short-circuits on a small response, so it falls
    /// through to `head_block_ended` (never true here) and idles out to `false` only once the
    /// full deadline elapses - both distinctly different from "fast `true`", so a generous
    /// wall-clock bound well under the deadline separates them without racing a specific millisecond.
    #[test]
    fn dash_serving_on_recognizes_the_header_fast_even_if_the_holder_never_finishes_the_block() {
        // The real dash header, sent whole, immediately - then an endless newline-less
        // dribble that never reaches the terminating blank line.
        let port =
            serve_dribble(format!("HTTP/1.1 200 OK\r\n{DASH_HEADER}: probe\r\n").into_bytes());
        let (served, elapsed) = timed_dash_probe(
            port,
            "dash_serving_on HUNG against a header-then-dribble holder - it never returned \
             within 2s",
        );
        assert!(
            served,
            "a genuine DASH_HEADER line must be recognized even though the holder never \
             finishes the header block"
        );
        assert!(
            elapsed < Duration::from_millis(500),
            "recognizing DASH_HEADER must short-circuit almost immediately, well under \
             the probe's own 750ms deadline - it took {elapsed:?}, which is only \
             possible if the early exit degraded into waiting out the block or the \
             deadline instead"
        );
    }

    /// The probe's read loop assembles a head larger than its fixed 512-byte read buffer: a
    /// ~2KB padding header ahead of the real [`DASH_HEADER`] line forces at least 4 `read` calls
    /// before the marker arrives, so a byte cap below ~2030 (or a flipped cap comparison) stops
    /// the loop short of the marker and the dash reads as not serving, while the real cap (8192)
    /// is never reached.
    #[test]
    fn dash_serving_on_assembles_a_head_that_spans_many_read_calls() {
        let reply = format!(
            "HTTP/1.1 200 OK\r\nX-Padding: {}\r\n{DASH_HEADER}: probe\r\nConnection: \
             close\r\n\r\n",
            "A".repeat(2000)
        );
        assert!(
            dash_serving_on(serve_reply(reply)),
            "a head spanning many read() calls must still be fully assembled - a premature \
             length-cap break truncates it before the DASH_HEADER line arrives"
        );
    }

    /// Spec 50, criterion 1 (cold-race loser): when two dashes bind the fixed address at once, the
    /// winner binds and the LOSER hits `AddrInUse`. Even when the loser probes during the winner's
    /// bind-THEN-accept window (the port is bound but the winner has not entered its accept loop yet),
    /// the probe's read budget spans that short window, so the loser resolves to a clean
    /// `AlreadyServing` - never the loud `AddrInUse` a genuine unrelated-process conflict raises.
    #[test]
    fn bind_singleton_cold_race_loser_resolves_across_the_accept_window() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        // WINNER: holds the fixed port but only begins accepting/answering after a short delay -
        // the bind-then-accept window a just-bound dash has before its serve loop runs. It then
        // answers as a real dash would, carrying the DASH_HEADER marker.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            for mut s in listener.incoming().flatten() {
                let _ = s.write_all(
                    format!("HTTP/1.1 200 OK\r\n{DASH_HEADER}: probe\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                );
            }
        });
        // LOSER: bind_singleton hits AddrInUse (the winner holds the port) and probes. The probe's
        // read budget (well over the 100ms window) sees the header once the winner starts serving,
        // so the loser resolves cleanly rather than surfacing a spurious AddrInUse.
        match bind_singleton(addr) {
            Ok(SingletonBind::AlreadyServing(reported)) => assert_eq!(
                reported, addr,
                "a cold-race loser must resolve to the exact address the winner already serves"
            ),
            other => panic!(
                "a cold-race loser probing inside the winner's accept window must be AlreadyServing, \
                 not {other:?}"
            ),
        }
    }

    /// Spec 19b c2 (responsive redesign): the page BODY must never scroll horizontally at
    /// narrow OR wide widths, and the decision history must wrap long text instead of pushing
    /// the body wide. Visual responsiveness is outside the gate set (rule 4), so this is a
    /// STRUCTURAL guard on the CSS mechanisms that deliver that behavior - it pins them so a
    /// later edit cannot silently reintroduce the `1fr` = `minmax(auto,1fr)` blowout, drop the
    /// `min-width:0` that lets grid children shrink, remove the body backstop, or un-wrap the
    /// decision cells. The adjudicator still demands the changed CSS/markup + a narrow/wide
    /// behavior description; this test guarantees they cannot regress unnoticed.
    #[test]
    fn the_page_layout_cannot_scroll_the_body_horizontally() {
        let page = live_page();

        // Grid tracks use `minmax(0, 1fr)`, never a bare `1fr`, so a wide child cannot force
        // the track (and thus the body) past the viewport - `1fr` alone is `minmax(auto, 1fr)`
        // whose `auto` minimum is the child's max-content.
        assert!(
            page.contains("minmax(0, 1fr)"),
            "grid columns must be minmax(0, 1fr) so a track can shrink below its content"
        );
        assert!(
            !page.contains("grid-template-columns: 1fr 1fr"),
            "the bare `1fr 1fr` blowout track must be gone (replaced by minmax(0, 1fr) pairs)"
        );

        // Grid children (the cards, the view sections) get `min-width: 0` so they honor the
        // shrinkable track instead of refusing to go below their content's min-content width.
        assert!(
            page.contains("min-width: 0"),
            "grid children need min-width: 0 to actually shrink into the minmax(0, 1fr) track"
        );

        // The body carries an overflow backstop (the one-screen shell hides page overflow entirely),
        // so a stray wide child is clipped, never turned into a body-level scrollbar.
        assert!(
            page.contains("overflow: hidden") || page.contains("overflow-x: hidden"),
            "the body needs an overflow backstop so it can never scroll"
        );

        // The decision history wraps long decision/finding text instead of scrolling it far
        // right - rendered as wrapped rows, breaking even an unbreakable token.
        assert!(
            page.contains("overflow-wrap: anywhere"),
            "decision/finding text must wrap (overflow-wrap: anywhere), not scroll horizontally"
        );
    }

    /// Spec 50 c3, the LANDING VIEW's operator-facing WIRING - the criterion-3 deliverable the
    /// backend endpoint/resolver only ENABLE. The done-when is "the dash's landing view LISTS
    /// registered instances, and SELECTING one serves THAT instance's run and graph views," so the
    /// served page must actually CONSUME the registry: fetch GET `/api/instances`, render the list,
    /// and thread the selected `?instance=<id>` into its store-reading polls. The cli wire-contract
    /// test pins the JSON the endpoint SHIPS; this pins that the page is not left un-wired (the exact
    /// regression that shipped criterion 3 with a complete backend but a dead-ended UI). Structural
    /// string-pins on the live page's JS, mirroring the sibling one-screen/layout page tests.
    #[test]
    fn the_landing_view_lists_instances_and_threads_the_attach_selector() {
        let page = live_page();

        // The page FETCHES the landing list from the registry projection, and renders it into a
        // container, tracking which instance is selected.
        assert!(
            page.contains("fetch(\"/api/instances\""),
            "the page must fetch the landing list from /api/instances"
        );
        assert!(
            page.contains("id=\"instances\"") && page.contains("selectedInstance"),
            "the page must render the instances list into a container and track the selection"
        );
        assert!(
            page.contains("function renderInstances") && page.contains("data-instance"),
            "the page must render selectable instance rows (data-instance carries the attach id)"
        );

        // It THREADS the selected instance into the STORE-READING polls via the apiUrl helper (which
        // appends `instance=<id>`), so selecting an instance switches the run and graph views to it.
        assert!(
            page.contains("function apiUrl") && page.contains("instance=\" + encodeURIComponent"),
            "the page must thread ?instance=<id> onto its store-reading API calls"
        );
        assert!(
            page.contains("apiUrl(\"/api/state\")")
                && page.contains("apiUrl(\"/api/events")
                && page.contains("graphFetch(\"/api/graph")
                && page.contains("await fetch(apiUrl(path), { cache: \"no-store\" })"),
            "each store-reading poll (state/events/graph) must go through apiUrl (attach-threaded), \
             a graph read through graphFetch, which builds its URL with apiUrl"
        );

        // The registry landing itself is NEVER threaded - it lists every instance regardless of the
        // current selection (a threaded /api/instances would only ever show the attached one).
        assert!(
            !page.contains("apiUrl(\"/api/instances"),
            "the /api/instances landing list must not be threaded with the attach selector"
        );
    }

    /// Return the CSS declaration block for `selector` (from the selector to its closing `}`),
    /// so an assertion can bind to one rule instead of the whole page. Panics if the selector is
    /// absent, which is itself a meaningful failure (the rule must exist to be checked).
    fn css_rule<'a>(page: &'a str, selector: &'a str) -> &'a str {
        let start = page
            .find(selector)
            .unwrap_or_else(|| panic!("CSS selector {selector:?} not found in the page"));
        let end = page[start..]
            .find('}')
            .map(|i| start + i + 1)
            .unwrap_or(page.len());
        &page[start..end]
    }

    /// Spec 30 c1, revised to the ONE-SCREEN dashboard: the page fits exactly one viewport with NO
    /// page scroll. The body is a full-height flex column (`height: 100vh` + `overflow: hidden`),
    /// the KG holds the top ~half for graph exploration, and the two columns hold the remaining half
    /// and scroll INTERNALLY so a content-heavy panel never overflows the page. `main` keeps no fixed
    /// `max-width`. Visual layout is outside the gate set (rule 4), so this is a STRUCTURAL guard on
    /// the CSS mechanisms that deliver the one-screen fit, pinning them so a later edit cannot re-cap
    /// the shell, let the page scroll, or drop the columns' internal scroll. It binds to specific
    /// rules so it cannot be satisfied by some other block.
    #[test]
    fn the_dashboard_fits_one_screen_with_internal_scroll() {
        let page = live_page();
        let main_rule = css_rule(&page, "main {");
        let body_rule = css_rule(&page, "body {");

        // No fixed max-width cap on the content region: it fills the whole viewport.
        assert!(
            !main_rule.contains("max-width"),
            "the content region (main) must not re-cap its width: {main_rule}"
        );

        // The body is a full-height flex column that never scrolls the page - the one-screen shell.
        assert!(
            body_rule.contains("height: 100vh")
                && body_rule.contains("flex-direction: column")
                && body_rule.contains("overflow: hidden"),
            "the body must be a full-height flex column with overflow: hidden (one screen, no page scroll): {body_rule}"
        );

        // main fills the remaining height as a flex column and hides its own overflow, so its
        // children (the KG and the columns) partition the viewport instead of overflowing the page.
        assert!(
            main_rule.contains("flex-direction: column") && main_rule.contains("overflow: hidden"),
            "main must be a flex column with overflow: hidden so its children partition the viewport: {main_rule}"
        );

        // The KG reserves ~half the viewport height for graph exploration.
        let kg_rule = css_rule(&page, "#kg {");
        assert!(
            kg_rule.contains("48%") || kg_rule.contains("50%"),
            "#kg must reserve ~half the viewport height (flex-basis ~48-50%): {kg_rule}"
        );

        // The columns scroll INTERNALLY so the bottom half contains its content without page scroll.
        let col_rule = css_rule(&page, ".columns > .col {");
        assert!(
            col_rule.contains("overflow-y: auto"),
            "the columns must scroll internally (overflow-y: auto) so the page never scrolls: {col_rule}"
        );

        // Narrow screens drop the fixed one-screen layout and allow normal page scroll.
        assert!(
            page.contains("body { height: auto; overflow: auto; }"),
            "a narrow-screen media query must let the body scroll normally when the one-screen layout won't fit"
        );
    }

    /// One element of the explorer section's markup: its tag, id and classes, whether it carries
    /// the `hidden` attribute, and the indices of its ancestors within the section, outermost
    /// first.
    struct Element {
        tag: String,
        id: String,
        classes: Vec<String>,
        hidden: bool,
        ancestors: Vec<usize>,
    }

    impl Element {
        /// An element outside the markup that carries only `class`, to read the rules naming it.
        fn of_class(class: &str) -> Self {
            Element {
                tag: String::new(),
                id: String::new(),
                classes: vec![class.to_string()],
                hidden: false,
                ancestors: Vec::new(),
            }
        }
    }

    /// The explorer section's (`#kg`) elements in document order, read by a tag scan of the served
    /// markup, which holds only container elements, text and comments there.
    fn explorer_markup(page: &str) -> Vec<Element> {
        let start = page
            .find(r#"<section class="view" id="kg">"#)
            .expect("the page holds the explorer section");
        let end = start
            + page[start..]
                .find("</section>")
                .expect("the section closes");
        markup_in(&page[start..end])
    }

    /// The explorer section's markup inside the page boxes its height comes from: the body, with
    /// the rows above `main` (read from the served markup) and `main`, holding the section and,
    /// after it, the columns, each of those two a box with no children.
    fn page_markup(page: &str) -> Vec<Element> {
        let rows = page.find("<body>").expect("the page has a body") + "<body>".len();
        let main = page.find("<main>").expect("the page has a main region");
        let (section, columns) = (
            page[main..].find(r#"<section class="view" id="kg">"#),
            page[main..].find(r#"<div class="columns">"#),
        );
        assert!(
            section.is_some() && section < columns,
            "main holds the explorer section and then the columns"
        );
        let bare = |tag: &str, class: &str, ancestors: Vec<usize>| Element {
            tag: tag.to_string(),
            id: String::new(),
            classes: class.split_whitespace().map(str::to_string).collect(),
            hidden: false,
            ancestors,
        };
        let adopt = |markup: &mut Vec<Element>, children: Vec<Element>, parents: &[usize]| {
            let from = markup.len();
            markup.extend(children.into_iter().map(|mut child| {
                child.ancestors = parents
                    .iter()
                    .copied()
                    .chain(child.ancestors.iter().map(|a| a + from))
                    .collect();
                child
            }));
        };
        let mut markup = vec![bare("body", "", Vec::new())];
        adopt(&mut markup, markup_in(&page[rows..main]), &[0]);
        markup.push(bare("main", "", vec![0]));
        let main = markup.len() - 1;
        adopt(&mut markup, explorer_markup(page), &[0, main]);
        markup.push(bare("div", "columns", vec![0, main]));
        markup
    }

    /// The elements of `html`, a run of container elements, text and comments, in document order.
    fn markup_in(html: &str) -> Vec<Element> {
        let attr = |tag: &str, name: &str| {
            let key = format!(" {name}=\"");
            tag.find(&key).map(|at| {
                let value = &tag[at + key.len()..];
                value[..value.find('"').expect("a quoted value")].to_string()
            })
        };
        let mut elements = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut rest = html;
        while let Some(at) = rest.find('<') {
            rest = &rest[at..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = &comment[comment.find("-->").expect("the comment closes") + 3..];
                continue;
            }
            let close = rest.find('>').expect("the tag closes");
            let tag = &rest[..=close];
            rest = &rest[close + 1..];
            if tag.starts_with("</") {
                open.pop();
                continue;
            }
            elements.push(Element {
                tag: tag[1..]
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                id: attr(tag, "id").unwrap_or_default(),
                classes: attr(tag, "class")
                    .map(|c| c.split_whitespace().map(str::to_string).collect())
                    .unwrap_or_default(),
                hidden: tag
                    .split_whitespace()
                    .any(|word| word.trim_end_matches('>') == "hidden"),
                ancestors: open.clone(),
            });
            open.push(elements.len() - 1);
        }
        elements
    }

    /// The CSS rules selecting `element` by its id or by one of its classes alone: each rule
    /// whose line opens with a selector list naming `#id` or `.class` as one of its selectors,
    /// from the selector list to its closing `}`.
    fn rules_of<'a>(page: &'a str, element: &Element) -> Vec<&'a str> {
        let names: Vec<String> = std::iter::once(format!("#{}", element.id))
            .filter(|_| !element.id.is_empty())
            .chain(element.classes.iter().map(|c| format!(".{c}")))
            .collect();
        rules_selecting(page, |selector| names.iter().any(|name| selector == name))
    }

    /// The top-level CSS rules whose selector list holds a selector `picks` accepts (each
    /// selector trimmed), from the selector list to its closing `}`. A rule inside an at-rule
    /// applies only under that rule's condition, so it is left to [`ExplorerLayout`], which
    /// reads conditions.
    fn rules_selecting(page: &str, picks: impl Fn(&str) -> bool) -> Vec<&str> {
        style_rules(page)
            .into_iter()
            .filter(|rule| rule.at.is_none() && rule.selectors.iter().any(|s| picks(s)))
            .map(|rule| rule.text)
            .collect()
    }

    /// One style rule of the served page's stylesheet: the prelude of the at-rule it sits in
    /// (`None` at the top level), its selectors, its declarations in source order (comments
    /// dropped) and its text from the selector list to its closing `}`.
    struct StyleRule<'a> {
        at: Option<&'a str>,
        selectors: Vec<&'a str>,
        declarations: Vec<(String, String)>,
        text: &'a str,
    }

    /// The served page's style rules in source order, read from its `<style>` block. A rule
    /// inside an at-rule carries that at-rule's prelude; a block nested any deeper panics, since
    /// the pins reading the rules model one level.
    fn style_rules(page: &str) -> Vec<StyleRule<'_>> {
        let start = page.find("<style>").expect("the page has a stylesheet") + "<style>".len();
        let end = start
            + page[start..]
                .find("</style>")
                .expect("the stylesheet closes");
        let mut rules = Vec::new();
        let mut at = None;
        let mut i = start;
        loop {
            let rest = &page[i..end];
            let next = rest.trim_start();
            i += rest.len() - next.len();
            if next.is_empty() {
                break;
            }
            if let Some(comment) = next.strip_prefix("/*") {
                i += 2 + comment.find("*/").expect("the comment closes") + 2;
            } else if next.starts_with('}') {
                assert!(
                    at.take().is_some(),
                    "a `}}` closes no block: {:?}",
                    &next[..40]
                );
                i += 1;
            } else {
                let open = i + next.find('{').expect("a rule opens its block");
                let prelude = page[i..open].trim();
                assert!(!prelude.contains("/*"), "a comment inside {prelude:?}");
                if prelude.starts_with('@') {
                    assert!(
                        at.replace(prelude).is_none(),
                        "{prelude:?} nests in an at-rule"
                    );
                    i = open + 1;
                    continue;
                }
                let close = open + page[open..].find('}').expect("the rule closes");
                let mut block = page[open + 1..close].to_string();
                while let Some(from) = block.find("/*") {
                    let to = from + block[from..].find("*/").expect("the comment closes") + 2;
                    block.replace_range(from..to, "");
                }
                assert!(
                    !block.contains('{'),
                    "the rule {prelude:?} holds a nested block"
                );
                rules.push(StyleRule {
                    at,
                    selectors: split_top(prelude, ','),
                    declarations: block
                        .split(';')
                        .filter_map(|declaration| declaration.split_once(':'))
                        .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
                        .collect(),
                    text: &page[i..=close],
                });
                i = close + 1;
            }
        }
        assert!(at.is_none(), "an at-rule never closes");
        rules
    }

    /// `text` split at each `separator` outside parentheses and brackets, each piece trimmed and
    /// empty pieces dropped.
    fn split_top(text: &str, separator: char) -> Vec<&str> {
        let mut pieces = Vec::new();
        let (mut depth, mut from) = (0usize, 0);
        for (i, c) in text.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                c if c == separator && depth == 0 => {
                    pieces.push(text[from..i].trim());
                    from = i + c.len_utf8();
                }
                _ => {}
            }
        }
        pieces.push(text[from..].trim());
        pieces.retain(|piece| !piece.is_empty());
        pieces
    }

    /// The compound selectors of one complex selector, left to right, each with the combinator
    /// before it (`' '` for a descendant, and for the first).
    fn compounds(selector: &str) -> Vec<(char, &str)> {
        let mut parts = Vec::new();
        let (mut depth, mut from, mut combinator) = (0usize, 0, ' ');
        for (i, c) in selector.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                ' ' | '>' | '~' | '+' if depth == 0 => {
                    if from < i {
                        parts.push((combinator, &selector[from..i]));
                        combinator = ' ';
                    }
                    if c != ' ' {
                        combinator = c;
                    }
                    from = i + 1;
                }
                _ => {}
            }
        }
        if from < selector.len() {
            parts.push((combinator, &selector[from..]));
        }
        parts
    }

    /// The simple selectors of one compound selector, each with its leading sigil (`#`, `.`,
    /// `[`, `:` or `::`), `*`, or a type name.
    fn simples(compound: &str) -> Vec<&str> {
        let name_end = |from: usize| {
            compound[from..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .map_or(compound.len(), |k| from + k)
        };
        let mut parts = Vec::new();
        let mut i = 0;
        while i < compound.len() {
            let rest = &compound[i..];
            let end = if rest.starts_with('[') {
                i + rest.find(']').expect("an attribute selector closes") + 1
            } else if rest.starts_with("::") {
                name_end(i + 2)
            } else if rest.starts_with(['#', '.', ':']) {
                let name = name_end(i + 1);
                if compound[name..].starts_with('(') {
                    let mut depth = 0usize;
                    let close = compound[name..]
                        .char_indices()
                        .find(|&(_, c)| {
                            match c {
                                '(' => depth += 1,
                                ')' => depth -= 1,
                                _ => {}
                            }
                            depth == 0
                        })
                        .expect("a pseudo-class's arguments close")
                        .0;
                    name + close + 1
                } else {
                    name
                }
            } else if rest.starts_with('*') {
                i + 1
            } else {
                name_end(i)
            };
            assert!(
                end > i,
                "{compound:?} holds a part the layout model cannot split: {rest:?}"
            );
            parts.push(&compound[i..end]);
            i = end;
        }
        parts
    }

    /// A selector's specificity: its id, class-like and type counts.
    type Weight = (usize, usize, usize);

    /// The specificity of a complex selector, a `:not()` or `:has()` counting as its argument.
    fn specificity(selector: &str) -> Weight {
        compounds(selector)
            .iter()
            .flat_map(|(_, compound)| simples(compound))
            .map(|simple| match simple {
                "*" => (0, 0, 0),
                s if s.starts_with(":not(") || s.starts_with(":has(") => specificity(
                    s[5..s.len() - 1]
                        .trim()
                        .trim_start_matches(['~', '>', '+'])
                        .trim(),
                ),
                s if s.starts_with("::") => (0, 0, 1),
                s if s.starts_with('#') => (1, 0, 0),
                s if s.starts_with(['.', '[', ':']) => (0, 1, 0),
                _ => (0, 0, 1),
            })
            .fold((0, 0, 0), |(a, b, c), (x, y, z)| (a + x, b + y, c + z))
    }

    /// The served stylesheet's rules and the explorer's markup inside the page boxes around it
    /// ([`page_markup`]), with, for each element, the rules holding a selector whose last compound
    /// names nothing the element lacks (an id, a class, a type): the only rules that can select
    /// it in any state.
    struct ExplorerStyle<'a> {
        rules: Vec<StyleRule<'a>>,
        markup: Vec<Element>,
        candidates: Vec<Vec<usize>>,
    }

    impl<'a> ExplorerStyle<'a> {
        fn read(page: &'a str) -> Self {
            let rules = style_rules(page);
            let markup = page_markup(page);
            let candidates = markup
                .iter()
                .map(|element| {
                    let named = |simple: &str| match simple {
                        s if s.starts_with('#') => element.id == s[1..],
                        s if s.starts_with('.') => element.classes.iter().any(|c| *c == s[1..]),
                        s if s.starts_with(|c: char| c.is_ascii_alphabetic()) => element.tag == s,
                        _ => true,
                    };
                    (0..rules.len())
                        .filter(|&r| {
                            rules[r].selectors.iter().any(|selector| {
                                compounds(selector)
                                    .last()
                                    .is_some_and(|(_, last)| simples(last).into_iter().all(&named))
                            })
                        })
                        .collect()
                })
                .collect();
            ExplorerStyle {
                rules,
                markup,
                candidates,
            }
        }

        /// The explorer laid out with the rail and the card shown or hidden as given, in a body
        /// `body` px wide.
        fn layout(&self, rail: bool, card: bool, body: f64) -> ExplorerLayout<'_, 'a> {
            let hidden = self
                .markup
                .iter()
                .map(|e| match e.id.as_str() {
                    "kgrail" => !rail,
                    "kgcard" => !card,
                    _ => e.hidden,
                })
                .collect();
            ExplorerLayout {
                style: self,
                hidden,
                body,
                viewport: None,
                values: Default::default(),
            }
        }

        /// The explorer laid out with the rail and the card shown or hidden as given, in a
        /// viewport `[width, height]` px holding a page that `overflows` it or fits it: the body
        /// is as wide as the viewport less the page's scrollbar ([`ExplorerLayout::scrollbar`])
        /// and the margin, border and padding of each box from the page's body down to the
        /// explorer body.
        fn layout_at(
            &self,
            rail: bool,
            card: bool,
            viewport: [f64; 2],
            overflows: bool,
        ) -> ExplorerLayout<'_, 'a> {
            let mut layout = self.layout(rail, card, f64::NAN);
            layout.viewport = Some(viewport);
            let body = layout.index_where(|e| e.classes.iter().any(|c| c == "kgbody"));
            let chain = self.markup[body].ancestors.iter().copied().chain([body]);
            layout.body = chain.fold(viewport[0] - layout.scrollbar(overflows), |width, at| {
                ["left", "right"].iter().fold(width, |width, side| {
                    width - layout.px(at, &format!("margin-{side}")) - layout.edge(at, side)
                })
            });
            // A container query reads the body's width, unknown until now.
            layout.values.get_mut().clear();
            layout
        }
    }

    /// The width a classic scrollbar takes beside what it scrolls (Firefox on Linux draws 12px,
    /// other platforms up to 17px); an overlay scrollbar takes none. The pins hold for any width.
    const SCROLLBAR: f64 = 12.0;

    /// The explorer laid out by the served stylesheet in one state - which panes show, and how
    /// wide the body (`.kgbody`, the panes' and the panel's parent) is, and, for the heights, the
    /// viewport - reading only what places the panes and the panel: the cascade of the rules
    /// selecting them (selectors, specificity, source order, container and media queries) and
    /// the lengths those rules declare. Anything it would have to read and cannot - a selector
    /// part, an at-rule, a length form - panics, so a pin built on it fails loudly instead of
    /// reading past a rule it does not understand.
    struct ExplorerLayout<'s, 'a> {
        style: &'s ExplorerStyle<'a>,
        hidden: Vec<bool>,
        body: f64,
        viewport: Option<[f64; 2]>,
        values: std::cell::RefCell<HashMap<(usize, String), Option<String>>>,
    }

    impl ExplorerLayout<'_, '_> {
        fn index(&self, id: &str) -> usize {
            explorer_index(&self.style.markup, id)
        }

        /// The elements after `at` sharing its parent, or before it when `before`.
        fn siblings(&self, at: usize, before: bool) -> Vec<usize> {
            let parent = &self.style.markup[at].ancestors;
            let range = if before {
                0..at
            } else {
                at + 1..self.style.markup.len()
            };
            range
                .filter(|&j| self.style.markup[j].ancestors == *parent)
                .collect()
        }

        fn selects(&self, selector: &str, at: usize) -> bool {
            let parts = compounds(selector);
            self.selects_from(&parts, parts.len() - 1, at)
        }

        fn selects_from(&self, parts: &[(char, &str)], k: usize, at: usize) -> bool {
            if !self.compound_selects(parts[k].1, at) {
                return false;
            }
            if k == 0 {
                return true;
            }
            let ancestors = &self.style.markup[at].ancestors;
            let candidates: Vec<usize> = match parts[k].0 {
                ' ' => ancestors.clone(),
                '>' => ancestors.last().copied().into_iter().collect(),
                '~' => self.siblings(at, true),
                '+' => self
                    .siblings(at, true)
                    .last()
                    .copied()
                    .into_iter()
                    .collect(),
                other => panic!("the layout model reads no {other:?} combinator"),
            };
            candidates
                .into_iter()
                .any(|c| self.selects_from(parts, k - 1, c))
        }

        fn compound_selects(&self, compound: &str, at: usize) -> bool {
            let element = &self.style.markup[at];
            let mut unread = None;
            for simple in simples(compound) {
                let read = match simple {
                    "*" => Some(true),
                    "[hidden]" => Some(self.hidden[at]),
                    ":root" | ":hover" | ":focus" | ":active" | ":visited" | ":focus-visible"
                    | ":focus-within" => Some(false),
                    s if s.starts_with("::") => Some(false),
                    s if s.starts_with('#') => Some(element.id == s[1..]),
                    s if s.starts_with('.') => Some(element.classes.iter().any(|c| *c == s[1..])),
                    s if s.starts_with(":not(") => {
                        Some(!self.compound_selects(&s[5..s.len() - 1], at))
                    }
                    s if s.starts_with(":has(") => {
                        s[5..s.len() - 1].trim().strip_prefix('~').map(|later| {
                            self.siblings(at, false)
                                .into_iter()
                                .any(|j| self.compound_selects(later.trim(), j))
                        })
                    }
                    s if s.starts_with(|c: char| c.is_ascii_alphabetic()) => Some(element.tag == s),
                    _ => None,
                };
                match read {
                    Some(false) => return false,
                    Some(true) => {}
                    None => unread = Some(simple),
                }
            }
            if let Some(simple) = unread {
                panic!(
                    "the layout model cannot read {simple:?} in {compound:?}, which may select \
                     #{} {:?}",
                    element.id, element.classes
                );
            }
            true
        }

        /// Whether `rule`'s at-rule holds for element `at`: always at the top level; under
        /// `@media`, when the viewport's width meets every condition; under `@container`, when
        /// the element's nearest query container of that name is the body and the body's width
        /// meets every condition.
        fn condition_holds(&self, rule: &StyleRule<'_>, at: usize) -> bool {
            let Some(prelude) = rule.at else {
                return true;
            };
            let element = &self.style.markup[at];
            if let Some(query) = prelude.strip_prefix("@media") {
                let [width, _] = self.viewport.unwrap_or_else(|| {
                    panic!(
                        "the layout model reads {prelude:?}, which may select #{} {:?}, only in \
                         a viewport",
                        element.id, element.classes
                    )
                });
                return width_meets(query.trim(), width, |v| self.length(at, v));
            }
            let query = prelude
                .strip_prefix("@container")
                .unwrap_or_else(|| {
                    panic!(
                        "the layout model reads no {prelude:?} rule, and one selects #{} {:?}",
                        element.id, element.classes
                    )
                })
                .trim();
            let (name, condition) = match query.split_once(' ') {
                Some((name, condition)) if !name.starts_with('(') => (Some(name), condition),
                _ => (None, query),
            };
            let container = element.ancestors.iter().rev().copied().find(|&a| {
                assert!(
                    self.value(a, "container-type").is_none()
                        && self.value(a, "container-name").is_none(),
                    "the layout model reads the container shorthand only"
                );
                self.value(a, "container").is_some_and(|declared| {
                    let (names, kind) = declared.split_once('/').unwrap_or(("", declared.as_str()));
                    kind.trim() != "normal"
                        && name.is_none_or(|n| names.split_whitespace().any(|m| m == n))
                })
            });
            let Some(container) = container else {
                return false;
            };
            assert!(
                self.style.markup[container]
                    .classes
                    .iter()
                    .any(|c| c == "kgbody"),
                "the layout model knows only the explorer body's width"
            );
            width_meets(condition, self.body, |v| self.length(container, v))
        }

        /// The value the cascade gives `property` on element `at`: the latest declaration of the
        /// most specific, then latest, rule selecting it whose at-rule holds. A shorthand counts
        /// toward each longhand it sets ([`longhand`]).
        fn value(&self, at: usize, property: &str) -> Option<String> {
            let key = (at, property.to_string());
            if let Some(known) = self.values.borrow().get(&key) {
                return known.clone();
            }
            let mut best: Option<(Weight, usize, usize, String)> = None;
            for &r in &self.style.candidates[at] {
                let rule = &self.style.rules[r];
                let declared: Vec<(usize, String)> = rule
                    .declarations
                    .iter()
                    .enumerate()
                    .filter_map(|(d, (name, value))| {
                        let set = longhand(name, value, property)?;
                        assert!(!value.contains("!important"), "an !important {name}");
                        Some((d, set))
                    })
                    .collect();
                if declared.is_empty() {
                    continue;
                }
                let Some(weight) = rule
                    .selectors
                    .iter()
                    .filter(|selector| self.selects(selector, at))
                    .map(|selector| specificity(selector))
                    .max()
                else {
                    continue;
                };
                if !self.condition_holds(rule, at) {
                    continue;
                }
                for (d, value) in declared {
                    if best
                        .as_ref()
                        .is_none_or(|b| (b.0, b.1, b.2) <= (weight, r, d))
                    {
                        best = Some((weight, r, d, value));
                    }
                }
            }
            let value = best.map(|(.., value)| value);
            self.values.borrow_mut().insert(key, value.clone());
            value
        }

        /// The element of the markup `picks` accepts first.
        fn index_where(&self, picks: impl Fn(&Element) -> bool) -> usize {
            self.style
                .markup
                .iter()
                .position(picks)
                .expect("the markup holds the element")
        }

        /// The px the length the cascade gives `property` on element `at` resolves to, 0 when
        /// nothing declares it.
        fn px(&self, at: usize, property: &str) -> f64 {
            self.value(at, property)
                .map_or(0.0, |value| self.length(at, &value))
        }

        /// The border and padding of element `at` on `side`.
        fn edge(&self, at: usize, side: &str) -> f64 {
            self.px(at, &format!("border-{side}-width")) + self.px(at, &format!("padding-{side}"))
        }

        /// The viewport the layout was made for.
        fn viewport(&self) -> [f64; 2] {
            self.viewport
                .expect("a viewport length is read only in a layout made for a viewport")
        }

        /// The value the stylesheet's last rule selecting the page's root (`html` or `:root`)
        /// whose at-rule holds declares for `property`: a top-level rule, or one under `@media`
        /// when the viewport's width meets it. The root is no box the layout model places, so a
        /// rule under any other at-rule declaring it panics.
        fn root(&self, property: &str) -> Option<String> {
            let body = self.index_where(|e| e.tag == "body");
            let mut value = None;
            for rule in &self.style.rules {
                if !rule
                    .selectors
                    .iter()
                    .any(|s| matches!(*s, "html" | ":root"))
                {
                    continue;
                }
                for (name, declared) in &rule.declarations {
                    if let Some(set) = longhand(name, declared, property) {
                        assert!(
                            rule.at.is_none_or(|at| at.starts_with("@media")),
                            "the layout model reads the root's {property} at the top level or \
                             under @media only: {:?}",
                            rule.text
                        );
                        if self.condition_holds(rule, body) {
                            value = Some(set);
                        }
                    }
                }
            }
            value
        }

        /// How the page's viewport scrolls: by the root's overflow, or by the body's when the
        /// root's is `visible` (the body's propagates), reading `visible` as `auto` and `clip` as
        /// `hidden`.
        fn viewport_overflow(&self) -> &'static str {
            let body = self.index_where(|e| e.tag == "body");
            let overflow = self
                .root("overflow-y")
                .filter(|o| o != "visible")
                .or_else(|| self.value(body, "overflow-y"))
                .unwrap_or_else(|| "visible".to_string());
            match overflow.as_str() {
                "scroll" => "scroll",
                "auto" | "visible" => "auto",
                "hidden" | "clip" => "hidden",
                other => panic!("the layout model reads no overflow {other:?} on the viewport"),
            }
        }

        /// The width the page's scrollbar takes from the viewport when the page `overflows` it or
        /// fits it: a classic scrollbar's [`SCROLLBAR`] when the viewport shows one (it scrolls
        /// by `scroll`, or by `auto` and the page overflows, [`Self::viewport_overflow`]) or when
        /// the root keeps the gutter (`scrollbar-gutter: stable`), and none otherwise.
        fn scrollbar(&self, overflows: bool) -> f64 {
            let shows = match self.viewport_overflow() {
                "scroll" => true,
                "auto" => overflows,
                _ => false,
            };
            let gutter = self.root("scrollbar-gutter");
            let kept = match gutter.as_deref() {
                None | Some("auto") => false,
                Some(stable) if stable.starts_with("stable") => true,
                Some(other) => panic!("the layout model reads no scrollbar-gutter {other:?}"),
            };
            if shows || kept {
                SCROLLBAR
            } else {
                0.0
            }
        }

        /// The border-box height of each box from the page's body down to the panel and of each
        /// box in flow beside them, when the panel holds `content` px of drawing or list and each
        /// stacked pane `content` px of rows, in the viewport the layout was made for (`None` for
        /// a box it does not place). The body takes
        /// its declared height, or else its content's; each box on the way down to the panel is a
        /// column flex container sharing its height among its children in flow ([`Self::flex`]);
        /// every other box is one row ([`Self::natural`]).
        fn heights(&self, content: f64) -> Vec<Option<f64>> {
            let body = self.style.markup[self.index("kgpanel")].ancestors[0];
            for bound in ["min-height", "max-height"] {
                assert!(
                    self.value(body, bound).is_none(),
                    "the layout model reads no {bound} on the page's body"
                );
            }
            let height = self
                .value(body, "height")
                .filter(|height| height != "auto")
                .map_or_else(
                    || self.natural(body, content),
                    |height| self.length(body, &height),
                );
            let mut used = vec![None; self.style.markup.len()];
            self.lay(body, height, content, &mut used);
            used
        }

        /// Gives element `at` the border-box height `height` and, on the way down to the panel,
        /// shares the room inside it among its children.
        fn lay(&self, at: usize, height: f64, content: f64, used: &mut [Option<f64>]) {
            used[at] = Some(height);
            if self.on_the_way_to_the_panel(at) {
                let room = height - self.vertical_edges(at);
                for (child, size) in self.flex(at, Some(room), content) {
                    self.lay(child, size, content, used);
                }
            }
        }

        fn on_the_way_to_the_panel(&self, at: usize) -> bool {
            self.style.markup[self.index("kgpanel")]
                .ancestors
                .contains(&at)
        }

        /// The border-box height element `at` takes from its content when nothing sizes it: on
        /// the way down to the panel, its children in flow at their hypothetical heights with the
        /// gaps and margins between them; any other box is one row of [`Self::nominal`] content
        /// height. Either way with its own border and padding.
        fn natural(&self, at: usize, content: f64) -> f64 {
            let edges = self.vertical_edges(at);
            if !self.on_the_way_to_the_panel(at) {
                return self.nominal(at, content) + edges;
            }
            let (children, sizes): (Vec<usize>, Vec<f64>) =
                self.flex(at, None, content).into_iter().unzip();
            sizes.iter().sum::<f64>() + self.spacing(at, &children) + edges
        }

        /// The border and padding of element `at` above and below.
        fn vertical_edges(&self, at: usize) -> f64 {
            self.edge(at, "top") + self.edge(at, "bottom")
        }

        /// The room the flex container `at` keeps between and around `children`: the gaps
        /// between them and their margins above and below.
        fn spacing(&self, at: usize, children: &[usize]) -> f64 {
            self.px(at, "row-gap") * children.len().saturating_sub(1) as f64
                + children.iter().map(|&c| self.margins(c)).sum::<f64>()
        }

        /// The content height of a box the layout model places as one row: `content` for the
        /// panel and for a stacked card or rail, and for every other box a nominal height of the
        /// rows it holds (the header's title, the instances strip, the explorer's title and its
        /// header's controls, the columns below the explorer). A box with none panics.
        fn nominal(&self, at: usize, content: f64) -> f64 {
            let element = &self.style.markup[at];
            match (element.tag.as_str(), element.id.as_str()) {
                (_, "kgpanel" | "kgcard" | "kgrail") => content,
                ("header", _) => 21.0,
                (_, "landing") => 23.0,
                ("h2", _) => 19.5,
                (_, "kghead") => 21.5,
                _ if element.classes.iter().any(|c| c == "columns") => 2400.0,
                _ => panic!(
                    "the layout model has no content height for <{}> #{} {:?}",
                    element.tag, element.id, element.classes
                ),
            }
        }

        /// The margins above and below element `at`.
        fn margins(&self, at: usize) -> f64 {
            self.px(at, "margin-top") + self.px(at, "margin-bottom")
        }

        /// Whether element `at` takes room in its parent's column: shown, displayed, and neither
        /// absolutely nor fixed positioned.
        fn in_flow(&self, at: usize) -> bool {
            let display = self.value(at, "display");
            if self.hidden[at] {
                assert!(
                    display.as_deref().is_none_or(|d| d == "none"),
                    "a hidden #{} hides",
                    self.style.markup[at].id
                );
                return false;
            }
            display.as_deref() != Some("none")
                && !matches!(
                    self.value(at, "position").as_deref(),
                    Some("absolute" | "fixed")
                )
        }

        /// The children in flow of the column flex container `at` with the border-box height
        /// each takes, by the flex layout algorithm, in `room` px (`None` when the container is
        /// sized by its content, where each takes its hypothetical height): each child's flex
        /// basis (a length, a percentage of a definite `room`, or its declared or content
        /// height) clamped by its minimum and maximum (a box that does not clip its content
        /// never shrinks below it), then grown or shrunk by its factors to fill `room`, freezing
        /// each child that its minimum or maximum stops.
        fn flex(&self, at: usize, room: Option<f64>, content: f64) -> Vec<(usize, f64)> {
            let markup = &self.style.markup;
            for (property, laid) in [("display", "flex"), ("flex-direction", "column")] {
                assert_eq!(
                    self.value(at, property).as_deref(),
                    Some(laid),
                    "the layout model lays out column flex containers only, not <{}> #{} {:?}",
                    markup[at].tag,
                    markup[at].id,
                    markup[at].classes
                );
            }
            assert!(
                self.value(at, "flex-wrap")
                    .is_none_or(|wrap| wrap == "nowrap"),
                "the layout model lays out single-line flex containers only"
            );
            let children: Vec<usize> = (at + 1..markup.len())
                .filter(|&j| markup[j].ancestors.last() == Some(&at) && self.in_flow(j))
                .collect();
            let height = |child: usize, value: &str| match value.strip_suffix('%') {
                Some(percent) => room.map(|room| {
                    percent.parse::<f64>().expect("a percentage is a number") * room / 100.0
                }),
                None => {
                    assert!(
                        !value.contains('%'),
                        "the layout model reads a height percentage only bare: {value:?}"
                    );
                    Some(self.length(child, value))
                }
            };
            let mut base = Vec::new();
            let mut least = Vec::new();
            let mut most = Vec::new();
            let mut grow = Vec::new();
            let mut shrink = Vec::new();
            for &child in &children {
                assert_eq!(
                    self.value(child, "box-sizing").as_deref(),
                    Some("border-box"),
                    "the layout model sizes border boxes"
                );
                let once = std::cell::OnceCell::new();
                let natural = || *once.get_or_init(|| self.natural(child, content));
                let declared = self
                    .value(child, "height")
                    .filter(|h| h != "auto")
                    .and_then(|h| height(child, &h));
                let basis = self.value(child, "flex-basis");
                base.push(match basis.as_deref().unwrap_or("auto") {
                    "auto" => declared.unwrap_or_else(natural),
                    "content" => natural(),
                    basis => height(child, basis).unwrap_or_else(natural),
                });
                let clips = ["overflow-x", "overflow-y"]
                    .iter()
                    .any(|axis| self.value(child, axis).is_some_and(|o| o != "visible"));
                let edges = self.vertical_edges(child);
                let max = match self.value(child, "max-height").as_deref() {
                    None | Some("none") => f64::INFINITY,
                    Some(max) => height(child, max).unwrap_or(f64::INFINITY),
                };
                // A box's automatic minimum is its content's height or its declared one, the
                // less, and never more than its maximum.
                let min = match self.value(child, "min-height").as_deref() {
                    None | Some("auto") if clips => 0.0,
                    None | Some("auto") => {
                        natural().min(declared.unwrap_or(f64::INFINITY)).min(max)
                    }
                    Some(min) => height(child, min).unwrap_or(0.0),
                };
                least.push(min.max(edges));
                most.push(max);
                let factor = |property: &str, otherwise: f64| {
                    self.value(child, property)
                        .map_or(otherwise, |f| f.parse().expect("a flex factor is a number"))
                };
                grow.push(factor("flex-grow", 0.0));
                shrink.push(factor("flex-shrink", 1.0));
            }
            let clamp = |i: usize, size: f64| size.min(most[i]).max(least[i]);
            let mut size: Vec<f64> = (0..children.len()).map(|i| clamp(i, base[i])).collect();
            let Some(room) = room else {
                return children.into_iter().zip(size).collect();
            };
            let room = room - self.spacing(at, &children);
            let growing = size.iter().sum::<f64>() < room;
            let factor = |i: usize| if growing { grow[i] } else { shrink[i] };
            let mut frozen: Vec<bool> = (0..children.len())
                .map(|i| {
                    factor(i) == 0.0
                        || (growing && base[i] > size[i])
                        || (!growing && base[i] < size[i])
                })
                .collect();
            let free = |frozen: &[bool], size: &[f64]| {
                room - (0..children.len())
                    .map(|i| if frozen[i] { size[i] } else { base[i] })
                    .sum::<f64>()
            };
            let initial = free(&frozen, &size);
            while frozen.contains(&false) {
                let open: Vec<usize> = (0..children.len()).filter(|&i| !frozen[i]).collect();
                let factors: f64 = open.iter().map(|&i| factor(i)).sum();
                let mut left = free(&frozen, &size);
                if factors < 1.0 && (initial * factors).abs() < left.abs() {
                    left = initial * factors;
                }
                let scaled = |i: usize| {
                    if growing {
                        grow[i]
                    } else {
                        shrink[i] * base[i]
                    }
                };
                let weights: f64 = open.iter().map(|&i| scaled(i)).sum();
                let mut violation = 0.0;
                let mut moved = Vec::new();
                for &i in &open {
                    let target = if weights > 0.0 {
                        base[i] + left * scaled(i) / weights
                    } else {
                        base[i]
                    };
                    size[i] = clamp(i, target);
                    violation += size[i] - target;
                    moved.push((i, size[i] - target));
                }
                for (i, by) in moved {
                    frozen[i] |= violation == 0.0
                        || (violation > 0.0 && by > 0.0)
                        || (violation < 0.0 && by < 0.0);
                }
            }
            children.into_iter().zip(size).collect()
        }

        /// The px a length declared on element `at` resolves to, a percentage of the body's
        /// width (the containing block of every box the model places) and a viewport unit of the
        /// viewport the layout was made for.
        fn length(&self, at: usize, value: &str) -> f64 {
            let value = value.trim();
            let call = |name: &str| {
                value
                    .strip_prefix(name)
                    .and_then(|v| v.strip_prefix('('))
                    .and_then(|v| v.strip_suffix(')'))
            };
            if value == "0" {
                0.0
            } else if let Some(px) = value.strip_suffix("px").and_then(|n| n.parse::<f64>().ok()) {
                px
            } else if let Some(pc) = value.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()) {
                pc * self.body / 100.0
            } else if let Some(vh) = value.strip_suffix("vh").and_then(|n| n.parse::<f64>().ok()) {
                vh * self.viewport()[1] / 100.0
            } else if let Some(vw) = value.strip_suffix("vw").and_then(|n| n.parse::<f64>().ok()) {
                vw * self.viewport()[0] / 100.0
            } else if let Some(args) = call("var") {
                let (name, fallback) = args
                    .split_once(',')
                    .map_or((args, None), |(n, f)| (n.trim(), Some(f.trim())));
                let found = std::iter::once(at)
                    .chain(self.style.markup[at].ancestors.iter().rev().copied())
                    .find_map(|a| self.value(a, name));
                let declared = found.as_deref().or(fallback);
                self.length(
                    at,
                    declared.unwrap_or_else(|| panic!("{name} is declared on no box it reads")),
                )
            } else if let Some(args) = call("min") {
                split_top(args, ',')
                    .into_iter()
                    .map(|a| self.length(at, a))
                    .fold(f64::INFINITY, f64::min)
            } else if let Some(args) = call("max") {
                split_top(args, ',')
                    .into_iter()
                    .map(|a| self.length(at, a))
                    .fold(f64::NEG_INFINITY, f64::max)
            } else if let Some(sum) = call("calc") {
                let terms = split_top(sum, ' ');
                terms[1..]
                    .chunks(2)
                    .fold(self.length(at, terms[0]), |total, pair| match pair {
                        ["+", term] => total + self.length(at, term),
                        ["-", term] => total - self.length(at, term),
                        _ => panic!("the layout model reads sums only: {sum:?}"),
                    })
            } else {
                panic!("the layout model cannot read the length {value:?}")
            }
        }

        /// Where the pane `id` sits: `None` hidden (no box), `Some(Some(column))` docked beside
        /// the panel - absolutely positioned, its column its width plus its inset on `side` - or
        /// `Some(None)` stacked in the body's column at the body's full width.
        fn pane(&self, id: &str, side: &str) -> Option<Option<f64>> {
            let at = self.index(id);
            assert!(
                self.value(at, "order").is_none(),
                "#{id} keeps its markup order"
            );
            if self.hidden[at] {
                assert_eq!(
                    self.value(at, "display").as_deref(),
                    Some("none"),
                    "#{id} hides"
                );
                return None;
            }
            let length = |property: &str| self.value(at, property).map(|v| self.length(at, &v));
            match self.value(at, "position").as_deref().unwrap_or("static") {
                "absolute" => Some(Some(
                    length("width").expect("a docked pane declares its width")
                        + length(side).unwrap_or(0.0),
                )),
                "static" | "relative" => {
                    let width = self.value(at, "width");
                    assert!(
                        width.as_deref().is_none_or(|w| w == "auto"),
                        "a stacked #{id} spans the body's column, not {width:?}"
                    );
                    Some(None)
                }
                other => panic!("the layout model places no {other:?} #{id}"),
            }
        }

        /// The panel's margin on `side`.
        fn panel_margin(&self, side: &str) -> f64 {
            let at = self.index("kgpanel");
            for sized in ["width", "min-width", "max-width"] {
                assert!(
                    self.value(at, sized).is_none(),
                    "the panel's {sized} is its column's"
                );
            }
            self.px(at, &format!("margin-{side}"))
        }
    }

    /// Whether a box `width` px wide meets `condition`, an `and`-joined run of parenthesised width
    /// features (`min-width:`, `max-width:` or a `width` range), each length read by `px`.
    fn width_meets(condition: &str, width: f64, px: impl Fn(&str) -> f64) -> bool {
        assert!(
            !condition.contains(" or ") && !condition.starts_with("not"),
            "the layout model reads `and`-joined width conditions only: {condition:?}"
        );
        condition.split(" and ").all(|feature| {
            let feature = feature
                .trim()
                .strip_prefix('(')
                .and_then(|f| f.strip_suffix(')'))
                .unwrap_or_else(|| panic!("a parenthesised feature: {feature:?}"));
            if let Some(v) = feature.strip_prefix("min-width:") {
                return width >= px(v);
            }
            if let Some(v) = feature.strip_prefix("max-width:") {
                return width <= px(v);
            }
            let range = feature
                .strip_prefix("width")
                .unwrap_or_else(|| panic!("a width feature: {feature:?}"))
                .trim();
            if let Some(v) = range.strip_prefix(">=") {
                width >= px(v)
            } else if let Some(v) = range.strip_prefix("<=") {
                width <= px(v)
            } else if let Some(v) = range.strip_prefix('>') {
                width > px(v)
            } else if let Some(v) = range.strip_prefix('<') {
                width < px(v)
            } else {
                panic!("the layout model cannot read the width feature {feature:?}")
            }
        })
    }

    /// What the declaration `name: value` sets the longhand `property` to: `value` when `name` is
    /// `property`; the part of a shorthand that sets it (a side of `margin`, `padding` or
    /// `border-width`; the width of `border` or `border-<side>`, nothing without a drawn style;
    /// `flex`'s factors and basis; `gap`'s row or column; `overflow`'s axis); `None` when the
    /// declaration does not set it.
    fn longhand(name: &str, value: &str, property: &str) -> Option<String> {
        if name == property {
            return Some(value.to_string());
        }
        let shorthand = matches!(
            name,
            "margin"
                | "padding"
                | "border"
                | "border-width"
                | "border-top"
                | "border-right"
                | "border-bottom"
                | "border-left"
                | "flex"
                | "gap"
                | "overflow"
        );
        if !shorthand {
            return None;
        }
        let values = split_top(value, ' ');
        let side = |values: &[&str], side: &str| {
            let pick = match (values.len(), side) {
                (1, _) => 0,
                (2 | 3, "left" | "right") => 1,
                (4, "right") => 1,
                (4, "left") => 3,
                (_, "top") => 0,
                (2, "bottom") => 0,
                _ => 2,
            };
            values[pick].to_string()
        };
        let sides = ["top", "right", "bottom", "left"];
        for shorthand in ["margin", "padding"] {
            let of = property
                .strip_prefix(shorthand)
                .and_then(|rest| rest.strip_prefix('-'));
            if let Some(at) = of.filter(|at| name == shorthand && sides.contains(at)) {
                return Some(side(&values, at));
            }
        }
        if let Some(at) = property
            .strip_prefix("border-")
            .and_then(|rest| rest.strip_suffix("-width"))
            .filter(|at| sides.contains(at))
        {
            if name == "border-width" {
                return Some(side(&values, at));
            }
            if name == "border" || name == format!("border-{at}") {
                let drawn = values.iter().any(|v| {
                    matches!(
                        *v,
                        "solid"
                            | "dashed"
                            | "dotted"
                            | "double"
                            | "groove"
                            | "ridge"
                            | "inset"
                            | "outset"
                    )
                });
                let width = values.iter().find(|v| {
                    v.ends_with("px") || **v == "0" || matches!(**v, "thin" | "medium" | "thick")
                });
                return Some(if drawn {
                    width.map_or("medium", |w| w).to_string()
                } else {
                    "0".to_string()
                });
            }
        }
        let number = |v: &str| v.parse::<f64>().is_ok();
        match (name, property) {
            ("flex", "flex-grow" | "flex-shrink" | "flex-basis") => {
                let [grow, shrink, basis] = match values.as_slice() {
                    ["none"] => ["0", "0", "auto"],
                    ["auto"] => ["1", "1", "auto"],
                    ["initial"] => ["0", "1", "auto"],
                    [grow] if number(grow) => [*grow, "1", "0"],
                    [basis] => ["1", "1", *basis],
                    [grow, shrink] if number(shrink) => [*grow, *shrink, "0"],
                    [grow, basis] => [*grow, "1", *basis],
                    [grow, shrink, basis] => [*grow, *shrink, *basis],
                    _ => panic!("the layout model cannot read flex: {value}"),
                };
                Some(
                    match property {
                        "flex-grow" => grow,
                        "flex-shrink" => shrink,
                        _ => basis,
                    }
                    .to_string(),
                )
            }
            ("gap", "row-gap") => values.first().map(|v| v.to_string()),
            ("gap", "column-gap") | ("overflow", "overflow-y") => {
                values.last().map(|v| v.to_string())
            }
            ("overflow", "overflow-x") => values.first().map(|v| v.to_string()),
            _ => None,
        }
    }

    /// The value `rules` last declare for `property`, as the cascade reads them.
    fn declared(rules: &[&str], property: &str) -> Option<String> {
        rules
            .iter()
            .flat_map(|rule| rule[rule.find('{').map_or(0, |i| i + 1)..].split(';'))
            .filter_map(|declaration| declaration.split_once(':'))
            .filter(|(name, _)| name.trim() == property)
            .map(|(_, value)| value.trim().trim_end_matches('}').trim().to_string())
            .next_back()
    }

    /// The explorer element whose id is `id`, by its index in [`explorer_markup`].
    fn explorer_index(markup: &[Element], id: &str) -> usize {
        markup
            .iter()
            .position(|e| e.id == id)
            .unwrap_or_else(|| panic!("the explorer holds #{id}"))
    }

    /// GIVEN the served page, WHEN the explorer docks its memory rail and its metadata card (a body
    /// with room for both), THEN each is absolutely positioned against a box that does not hold
    /// the explorer's header, so neither covers the header or its controls (the lens control, the
    /// label, the toggles and the tests state) in any view. Layout is outside what the page
    /// harness can run, so this pins the box each docks against.
    #[test]
    fn the_rail_and_the_card_dock_below_the_explorer_header() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        let wide = style.layout(true, true, 1400.0);
        let markup = &style.markup;
        let positioned = |e: &Element, how: &[&str]| {
            rules_of(&page, e).iter().any(|rule| {
                how.iter()
                    .any(|value| rule.contains(&format!("position: {value}")))
            })
        };
        let header = explorer_index(markup, "kghead");
        for (docked, side) in [("kgrail", "right"), ("kgcard", "left")] {
            let at = explorer_index(markup, docked);
            assert!(
                matches!(wide.pane(docked, side), Some(Some(_))),
                "#{docked} docks absolutely in a body with room for it"
            );
            let block = markup[at]
                .ancestors
                .iter()
                .rev()
                .copied()
                .find(|&a| positioned(&markup[a], &["relative", "absolute", "fixed", "sticky"]))
                .unwrap_or_else(|| panic!("#{docked} has a positioned box to dock against"));
            assert!(
                !markup[header].ancestors.contains(&block),
                "#{docked} docks against #{} {:?}, which holds the header it would cover",
                markup[block].id,
                markup[block].classes
            );
        }
    }

    /// GIVEN the served page, WHEN the explorer's header wraps (a long label, a narrow window),
    /// THEN the tests state stays beside the tests toggle: it is the toggle's next sibling, in a
    /// box of its own that does not wrap, so a wrap never carries it away from the toggle.
    #[test]
    fn the_tests_state_stays_beside_the_tests_toggle() {
        let page = live_page();
        let markup = explorer_markup(&page);
        let toggle = explorer_index(&markup, "kgteststoggle");
        let state = explorer_index(&markup, "kgtestsstate");
        assert_eq!(
            (state, &markup[state].ancestors),
            (toggle + 1, &markup[toggle].ancestors),
            "the tests state is the tests toggle's next sibling"
        );
        let pair = &markup[*markup[toggle].ancestors.last().expect("a parent")];
        let rules = rules_of(&page, pair);
        assert!(
            rules.iter().any(|r| r.contains("white-space: nowrap"))
                && !rules.iter().any(|r| r.contains("flex-wrap: wrap")),
            "the box holding the toggle and its state, #{} {:?}, does not wrap: {rules:?}",
            pair.id,
            pair.classes
        );
    }

    /// GIVEN the served page, WHEN the memory rail or the metadata card docks beside the panel
    /// (alone or together, at every body width that docks it), THEN the pane's column runs the
    /// body's whole height: its top and its bottom are its own inset on its side, so it starts at
    /// the top of the body, leaves no band above it and moves with no control row the panel
    /// draws. Layout is outside what the page harness can run, so this reads each docked pane's
    /// top and bottom through the page's own stylesheet.
    #[test]
    fn a_docked_pane_s_column_runs_the_body_s_whole_height() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        let mut docked = 0;
        for width in 280..=1400 {
            let width = f64::from(width);
            for (rail, card) in [(true, false), (false, true), (true, true)] {
                let layout = style.layout(rail, card, width);
                for (pane, side) in [("kgrail", "right"), ("kgcard", "left")] {
                    if !matches!(layout.pane(pane, side), Some(Some(_))) {
                        continue;
                    }
                    docked += 1;
                    let at = layout.index(pane);
                    let inset = |property: &str| {
                        layout
                            .value(at, property)
                            .map(|value| layout.length(at, &value))
                    };
                    let edge = inset(side).unwrap_or(0.0);
                    assert_eq!(
                        (inset("top"), inset("bottom")),
                        (Some(edge), Some(edge)),
                        "a docked #{pane} in a {width}px body starts at the body's top and ends \
                         at its bottom, inset as on its {side}"
                    );
                }
            }
        }
        assert!(docked > 0, "some body width docks a pane");
    }

    /// GIVEN the served page, WHEN the metadata card carries more rows than the explorer's body
    /// has room for, THEN the card scrolls inside the body and never extends past its bottom:
    /// `#kgcard` is a dock inset at both ends, and the visible card inside it keeps its content
    /// height up to the dock's height and scrolls past that. Layout is outside what the page
    /// harness can run, so this pins the box each declares and that `renderCard` writes the card
    /// inside the dock.
    #[test]
    fn a_card_taller_than_the_explorer_body_scrolls_inside_it() {
        let page = live_page();
        let markup = explorer_markup(&page);
        let dock = rules_of(&page, &markup[explorer_index(&markup, "kgcard")]);
        let body = rules_of(&page, &Element::of_class("kgcard-body"));
        let read = |rules: &[&str], property: &str| declared(rules, property).unwrap_or_default();
        assert_eq!(
            (
                read(&dock, "bottom").is_empty(),
                read(&dock, "display"),
                read(&dock, "flex-direction"),
            ),
            (false, "flex".into(), "column".into()),
            "#kgcard is a column dock inset at its bottom: {dock:?}"
        );
        assert_eq!(
            (read(&body, "min-height"), read(&body, "overflow-y")),
            ("0".into(), "auto".into()),
            "the visible card shrinks to the dock and scrolls its rows: {body:?}"
        );
        assert!(
            page.contains(r#"box.innerHTML = '<div class="kgcard-body">'"#),
            "renderCard writes the card's rows inside the visible card"
        );
    }

    /// GIVEN the served page, WHEN the card, the rail or the call view's frontier list shows a
    /// name with no break opportunity in it (a long path, an id), THEN the name wraps inside it and
    /// never scrolls it, or the panel holding it, sideways: each wraps anywhere (`overflow-wrap:
    /// anywhere`, which every row, chip and candidate its renderer writes inside it inherits, and
    /// which, unlike `break-word`, lets an inline-block chip shrink to the pane's width), docked or
    /// stacked, and no rule styling a part one's renderer writes (a `kgcard-`, `kgrail-` or `kgfr`
    /// class) wraps it otherwise or keeps it on one line. The frontier list is a slot the page's
    /// script writes into the panel, so the rule wrapping it is read where it selects the slot's
    /// class, at the top level of the stylesheet. Layout is outside what the page harness can run,
    /// so this reads these rules through the page's own stylesheet.
    #[test]
    fn a_long_name_wraps_inside_the_card_the_rail_and_the_frontier_list() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        for body in [400.0, 1400.0] {
            let layout = style.layout(true, true, body);
            for pane in ["kgcard", "kgrail"] {
                assert_eq!(
                    layout.value(layout.index(pane), "overflow-wrap").as_deref(),
                    Some("anywhere"),
                    "#{pane} in a {body}px body wraps a long name anywhere, so every chip and row \
                     its renderer writes inside it wraps inside it"
                );
            }
        }
        let wraps_the_list = style_rules(&page).iter().any(|rule| {
            rule.at.is_none()
                && rule.selectors.contains(&".kgfrontier")
                && rule
                    .declarations
                    .iter()
                    .any(|(name, value)| name == "overflow-wrap" && value == "anywhere")
        });
        assert!(
            wraps_the_list,
            "the frontier list (.kgfrontier) wraps a long name anywhere, so every candidate its \
             renderer writes inside it wraps inside the panel"
        );
        let mut parts = 0;
        for rule in style_rules(&page) {
            let styles_a_part = rule
                .selectors
                .iter()
                .any(|s| s.contains(".kgcard-") || s.contains(".kgrail-") || s.contains(".kgfr"));
            if !styles_a_part {
                continue;
            }
            parts += 1;
            for (name, value) in &rule.declarations {
                let keeps_a_line = match name.as_str() {
                    "overflow-wrap" | "word-wrap" => value != "anywhere",
                    "white-space" => matches!(value.as_str(), "nowrap" | "pre"),
                    "word-break" => value == "keep-all",
                    _ => false,
                };
                assert!(
                    !keeps_a_line,
                    "{:?} sets {name}: {value} on a part of a pane, so a long name there does \
                     not wrap as the pane does",
                    rule.text
                );
            }
        }
        assert!(parts > 0, "some rule styles a part of a pane");
    }

    /// GIVEN the served page, WHEN the explorer draws, THEN no rule that may select the drawing's
    /// svg (`<svg class="kgsvg">`, which the page's script writes into the panel) gives it a border
    /// or padding, so its box is the drawing's surface: `kgDims` draws at that box's width, the
    /// drawing is seen at a scale of 1, and the page harnesses' DOM shims hold the svg's box as
    /// its surface. A rule may select it unless its last compound names another id, class or tag,
    /// or a pseudo-element.
    #[test]
    fn the_drawing_svg_takes_no_border_or_padding() {
        let page = live_page();
        let may_select = |simple: &str| match simple {
            s if s.starts_with('#') || s.starts_with("::") => false,
            s if s.starts_with('.') => s == ".kgsvg",
            s if s.starts_with(|c: char| c.is_ascii_alphabetic()) => s == "svg",
            _ => true,
        };
        let mut styled = 0;
        for rule in style_rules(&page) {
            let selects = rule.selectors.iter().any(|selector| {
                compounds(selector)
                    .last()
                    .is_some_and(|(_, last)| simples(last).into_iter().all(may_select))
            });
            if !selects {
                continue;
            }
            styled += 1;
            for side in ["top", "right", "bottom", "left"] {
                for property in [format!("border-{side}-width"), format!("padding-{side}")] {
                    for (name, value) in &rule.declarations {
                        if let Some(set) = longhand(name, value, &property) {
                            assert!(
                                matches!(set.as_str(), "0" | "0px"),
                                "{:?} gives the drawing's svg {property} {set}, so its box is \
                                 larger than the surface the drawing shows on",
                                rule.text
                            );
                        }
                    }
                }
            }
        }
        assert!(styled > 0, "some rule styles the drawing's svg");
    }

    /// The narrowest content box, the drawing's surface, a docked pane leaves the panel while it
    /// shows no scrollbar of its own: where the panes' columns would leave less, they stack above
    /// the panel. A scrollbar the panel shows when what it holds overflows takes its width from
    /// that box, and `kgDims` makes the drawing at whatever width is left.
    const LEAST_DOCKED_CONTENT: f64 = 320.0;

    /// GIVEN the served page, WHEN the memory rail, the metadata card, both or neither show in an
    /// explorer body of any width from a phone's to a wide screen's, THEN the panel keeps its
    /// content box at least `LEAST_DOCKED_CONTENT`: shown panes dock
    /// beside the panel (absolutely positioned, each taking exactly its own column and inset from
    /// the panel's margin on its side) wherever their columns leave the panel's content box that
    /// width, and everywhere else every shown pane stacks above the panel at the body's full width
    /// and the panel reserves no margin. Layout is outside what the page harness can run, so this
    /// lays the explorer out by the page's own stylesheet (selectors, cascade, container queries
    /// and lengths) at each width from 280px to 1400px.
    #[test]
    fn the_panel_keeps_the_drawing_width_beside_the_rail_and_the_card() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        let panel = explorer_index(&style.markup, "kgpanel");
        let body = *style.markup[panel]
            .ancestors
            .last()
            .expect("the panel has a parent");
        for pane in ["kgrail", "kgcard"] {
            let at = explorer_index(&style.markup, pane);
            assert!(
                at < panel && style.markup[at].ancestors == style.markup[panel].ancestors,
                "#{pane} precedes #kgpanel as its sibling, so it stacks above the panel"
            );
        }
        assert_eq!(
            declared(&rules_of(&page, &style.markup[body]), "flex-direction").as_deref(),
            Some("column"),
            "the body lays its children out top to bottom"
        );
        let mut columns: HashMap<&str, f64> = HashMap::new();
        let mut laid_out = Vec::new();
        for width in 280..=1400 {
            let width = f64::from(width);
            for (shown, rail, card) in PANE_STATES {
                let layout = style.layout(rail, card, width);
                let (left, right) = (layout.panel_margin("left"), layout.panel_margin("right"));
                // The panel's content box before any scrollbar of its own: its width less its
                // margins, and its own border and padding on each side.
                let edges = layout.edge(panel, "left") + layout.edge(panel, "right");
                let content = width - left - right - edges;
                let mut docked = Vec::new();
                for (pane, side, margin) in [("kgcard", "left", left), ("kgrail", "right", right)] {
                    match layout.pane(pane, side) {
                        None => assert_eq!(margin, 0.0, "a hidden #{pane} reserves no margin"),
                        Some(None) => {
                            docked.push(false);
                            assert_eq!(
                                margin, 0.0,
                                "a stacked #{pane} reserves no margin at a {width}px body"
                            );
                        }
                        Some(Some(column)) => {
                            docked.push(true);
                            assert_eq!(
                                margin, column,
                                "a docked #{pane} takes exactly its column from the panel at a \
                                 {width}px body"
                            );
                            let fixed = *columns.entry(pane).or_insert(column);
                            assert_eq!(column, fixed, "a docked #{pane}'s column is fixed");
                        }
                    }
                }
                assert!(
                    docked.iter().all(|&d| d) || docked.iter().all(|&d| !d),
                    "with {shown} shown in a {width}px body every shown pane docks or every one \
                     stacks: {docked:?}"
                );
                if docked.first() == Some(&true) {
                    assert!(
                        content >= LEAST_DOCKED_CONTENT,
                        "with {shown} shown in a {width}px body the panel's content box keeps \
                         {content}px, less than the {LEAST_DOCKED_CONTENT}px a docked pane leaves it"
                    );
                }
                laid_out.push((shown, rail, card, width, edges, docked.first().copied()));
            }
        }
        for (shown, rail, card, width, edges, docked) in laid_out {
            let Some(docked) = docked else { continue };
            let column = |pane: &str, on: bool| {
                if on {
                    *columns
                        .get(pane)
                        .unwrap_or_else(|| panic!("#{pane} docks at some width"))
                } else {
                    0.0
                }
            };
            let needs =
                LEAST_DOCKED_CONTENT + edges + column("kgrail", rail) + column("kgcard", card);
            assert_eq!(
                docked,
                width >= needs,
                "with {shown} shown in a {width}px body the panes dock exactly where their \
                 columns leave the panel's content box {LEAST_DOCKED_CONTENT}px (from {needs}px)"
            );
        }
    }

    /// The explorer's panes in each state a subject can leave them: what shows, the rail shown,
    /// the card shown.
    const PANE_STATES: [(&str, bool, bool); 4] = [
        ("neither pane", false, false),
        ("the rail", true, false),
        ("the card", false, true),
        ("the rail and the card", true, true),
    ];

    /// GIVEN the served page, WHEN the explorer's panel holds a drawing or a list of any length (a
    /// well-connected seed's neighbour columns run to hundreds of thousands of px) in a viewport of
    /// any width from a phone's to a wide screen's, with the rail, the card, both or neither shown,
    /// THEN the panel keeps one height whatever it holds, no taller than the viewport, and scrolls
    /// what does not fit inside it: the height `kgDims` reads from the panel, which the next view
    /// draws at, is the panel's own and never the length of what the last view drew. Layout is
    /// outside what the page harness can run, so this lays the page out by its own stylesheet (the
    /// flex rules from the body down to the panel, media and container queries, lengths) at each
    /// viewport width from 320px to 1600px.
    #[test]
    fn the_panel_keeps_one_height_whatever_it_holds_at_every_viewport_width() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        let panel = explorer_index(&style.markup, "kgpanel");
        for tall in [640, 900] {
            let tall = f64::from(tall);
            for wide in 320..=1600 {
                let wide = f64::from(wide);
                for (shown, rail, card) in PANE_STATES {
                    let layout = style.layout_at(rail, card, [wide, tall], true);
                    let [short, long] = [200.0, 333_000.0]
                        .map(|held| layout.heights(held)[panel].expect("the panel is laid out"));
                    // One height to a browser's layout unit (1/64 px): the flex arithmetic rounds
                    // differently with a long list than with a short one.
                    assert!(
                        (short - long).abs() < 1.0 / 64.0,
                        "with {shown} shown in a {wide}x{tall} viewport the panel keeps one height \
                         whatever it holds: {short}px holding 200px, {long}px holding 333000px"
                    );
                    assert!(
                        short > 0.0 && short <= tall,
                        "with {shown} shown in a {wide}x{tall} viewport the panel ({short}px) fits \
                         the viewport"
                    );
                    assert!(
                        matches!(
                            layout.value(panel, "overflow-y").as_deref(),
                            Some("auto" | "scroll")
                        ),
                        "the panel scrolls what does not fit inside it"
                    );
                }
            }
        }
    }

    /// GIVEN the served page, WHEN the rail, the card or both stack above the panel (a body too
    /// narrow to dock them) holding rows of any length, in a viewport of any width from a phone's
    /// to a wide screen's, THEN each stacked pane keeps the height of its rows up to the height a
    /// docked pane's column runs, the body's height with no pane in its flow, and no more, so the
    /// panel never sits more than that height per stacked pane below the explorer's header; the
    /// rows past it scroll inside the pane (the rail's own overflow, the card's as
    /// `a_card_taller_than_the_explorer_body_scrolls_inside_it` pins). Layout is outside what the
    /// page harness can run, so this lays the page out by its own stylesheet at each viewport
    /// width from 320px to 1600px.
    #[test]
    fn a_stacked_pane_is_capped_at_the_height_a_docked_one_spans() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        let mut stacked = 0;
        for tall in [640, 900] {
            let tall = f64::from(tall);
            for wide in 320..=1600 {
                let viewport = [f64::from(wide), tall];
                let bare = style.layout_at(false, false, viewport, true);
                let body = bare.index_where(|e| e.classes.iter().any(|c| c == "kgbody"));
                let layouts = PANE_STATES.map(|(shown, rail, card)| {
                    (shown, style.layout_at(rail, card, viewport, true))
                });
                for held in [200.0, 333_000.0] {
                    let column = bare.heights(held)[body].expect("the body is laid out");
                    for (shown, layout) in &layouts {
                        let heights = layout.heights(held);
                        for (pane, side) in [("kgrail", "right"), ("kgcard", "left")] {
                            if layout.pane(pane, side) != Some(None) {
                                continue;
                            }
                            stacked += 1;
                            let at = layout.index(pane);
                            let height = heights[at].expect("a stacked pane is laid out");
                            let rows = held + layout.vertical_edges(at);
                            assert!(
                                (height - rows.min(column)).abs() < 1.0 / 64.0,
                                "with {shown} shown in a {wide}x{tall} viewport a stacked #{pane} \
                                 holding {held}px of rows takes {height}px, not its rows' {rows}px \
                                 capped at the {column}px a docked pane's column runs"
                            );
                        }
                    }
                }
            }
        }
        assert!(stacked > 0, "some viewport stacks a pane");
    }

    /// GIVEN the served page, WHEN it lays out in a viewport of any width from a phone's to a wide
    /// screen's, with the rail, the card, both or neither shown, on a platform whose scrollbar
    /// takes room beside what it scrolls ([`SCROLLBAR`]), THEN the explorer body's width, and
    /// with it where each pane sits, is the same whether the page fits the viewport or overflows
    /// it: where the page scrolls (the narrow layout, whose stacked panes can make it overflow)
    /// the body's width is one function of the viewport's, so whether the panes dock never
    /// depends on whether stacked panes made the page overflow, nor on the order a view and a
    /// resize arrived in; and where the page never scrolls (the wide layout, 1400px among it) it
    /// keeps no gutter for a scrollbar it never shows, so the page reads the whole viewport. The
    /// media query choosing the layout reads the viewport's width with any scrollbar in it, so
    /// the gutter one side of it keeps cannot move a viewport across it: the widths either side
    /// of the boundary are among those laid out. Layout is outside what the page harness can
    /// run, so this lays the page out by its own stylesheet at each viewport width from 320px
    /// to 1600px.
    #[test]
    fn where_a_pane_sits_does_not_depend_on_whether_the_page_overflows() {
        let page = live_page();
        let style = ExplorerStyle::read(&page);
        for tall in [640, 900] {
            let tall = f64::from(tall);
            for wide in 320..=1600 {
                let wide = f64::from(wide);
                for (shown, rail, card) in PANE_STATES {
                    let [fits, overflows] = [false, true].map(|overflows| {
                        let layout = style.layout_at(rail, card, [wide, tall], overflows);
                        let sits = (
                            layout.pane("kgrail", "right"),
                            layout.pane("kgcard", "left"),
                        );
                        let scrolls = layout.viewport_overflow() != "hidden";
                        (layout.body, sits, scrolls, layout.scrollbar(overflows))
                    });
                    assert_eq!(
                        fits, overflows,
                        "with {shown} shown in a {wide}x{tall} viewport the explorer body's width \
                         and where its panes sit are the same whether the page fits the viewport \
                         or overflows it"
                    );
                    let (.., scrolls, scrollbar) = fits;
                    assert!(
                        scrolls || scrollbar == 0.0,
                        "with {shown} shown in a {wide}x{tall} viewport the page never scrolls, so \
                         it keeps no gutter: it reads {} of the viewport's {wide}px",
                        wide - scrollbar
                    );
                    assert!(
                        wide != 1400.0 || (!scrolls && wide - scrollbar == 1400.0),
                        "with {shown} shown in a 1400x{tall} viewport the wide layout never \
                         scrolls and the page reads all 1400px, not {}",
                        wide - scrollbar
                    );
                }
            }
        }
    }

    /// Spec 30 c2 (CELLS FIT OR WRAP): id and long-text table cells must SIZE-TO-CONTENT or
    /// WRAP at their hyphen/slash break opportunities - never one char per line, never forcing a
    /// page-level horizontal scrollbar - and the genuinely-wide cells (the event-feed JSON and
    /// the agent doing-line) must live inside an in-cell `overflow-x:auto` scroll/wrap container
    /// so any residual width scrolls INSIDE the cell, never the page body. Visual layout is
    /// outside the gate set (rule 4), so this is a STRUCTURAL guard on the CSS mechanisms that
    /// deliver fit-or-wrap: it pins them so a later edit cannot silently re-`nowrap` the cells
    /// (reintroducing the char-by-char / body-scroll blowout) or drop the in-cell scroll
    /// container. This criterion OWNS cell fit/wrap; the shell (`main {}`) is criterion 1's, so
    /// the test binds the CELL-level CSS rules (`th, td` / `.scroll` / `.feed`), not the markup
    /// ids the concurrent tree/panel units restructure.
    #[test]
    fn cells_fit_or_wrap_and_wide_cells_scroll_in_their_own_container() {
        let page = live_page();

        // (a) id + long-text cells wrap / size-to-content: the default table cell must NOT pin
        // `white-space: nowrap` (which keeps a long id on one line and forces the table - and,
        // without containment, the body - wide) and it carries `overflow-wrap` so a long id
        // breaks at its hyphen/slash opportunities and even a token with no break opportunity
        // breaks INSIDE the cell rather than rendering one char per line.
        let cell_rule = css_rule(&page, "th, td {");
        assert!(
            !cell_rule.contains("nowrap"),
            "table cells must not be white-space:nowrap or a long id cannot wrap at its hyphens: {cell_rule}"
        );
        assert!(
            cell_rule.contains("overflow-wrap"),
            "table cells need overflow-wrap so an unbreakable id breaks inside the cell, not char-by-char: {cell_rule}"
        );

        // (b) the wide cells scroll INSIDE their cell: `.scroll` is the in-cell overflow-x:auto
        // container the wide tables (the agent doing-line, the event/dag tables) render into, so
        // a genuinely-wide row scrolls within its card and never drags the page body horizontally.
        let scroll_rule = css_rule(&page, ".scroll {");
        assert!(
            scroll_rule.contains("overflow-x: auto"),
            "the in-cell wide-cell container (.scroll) must be overflow-x: auto: {scroll_rule}"
        );

        // (b) the event-feed cell (the widest, raw event JSON) is its OWN overflow container, so a
        // long JSON summary stays inside the feed panel instead of widening the body.
        let feed_rule = css_rule(&page, ".feed {");
        assert!(
            feed_rule.contains("overflow"),
            "the event feed (event JSON) must be its own overflow container so it stays in-cell: {feed_rule}"
        );
    }

    /// Spec 30 c4 (DECISION PREVIEW/EXPAND): the decision history must render as PROGRESSIVE
    /// DISCLOSURE - each decision a native `<details>` whose `<summary>` previews `id + a
    /// one-line summary` and whose expandable body carries the FULL reasoning, so a multi-KB
    /// decision never dumps inline (the dash charter: no framework, no inline multi-KB dumps).
    /// Interactive expand/collapse is a browser behavior outside the gate set (rule 4), so this
    /// is a STRUCTURAL guard on the render mechanisms that deliver it: it binds to the decisions
    /// render region (`el("decisions")` .. the empty-state sentinel) so it cannot be satisfied by
    /// a `<details>` some other panel emits, and it pins that the old flat `<table>` dump is gone,
    /// the `<summary>` carries `id + preview(summary)`, the body carries the full `summary`, the
    /// `preview()` helper collapses to ONE line, and superseded entries stay struck. This
    /// criterion OWNS progressive disclosure; the tree section is criterion 3's, so the test does
    /// NOT touch the tree render.
    #[test]
    fn the_decision_history_renders_each_decision_as_a_native_details_with_preview_and_full_body() {
        assert_decisions_region_discloses_progressively(&live_page());
    }

    #[test]
    fn state_endpoint_projects_the_seeded_run() {
        let events = seeded_run();
        let r = route(
            "GET",
            "/api/state",
            &events,
            &Graph::default(),
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "application/json");
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();

        assert_eq!(v["run"]["units"][0]["id"], "u1");
        assert_eq!(v["run"]["units"][0]["status"], "integrated");
        // Metrics folds are present and reflect the seeded gate verdicts.
        assert_eq!(v["metrics"]["units_started"], 1);
        let gates = v["metrics"]["gates"].as_array().unwrap();
        assert_eq!(gates[0]["gate"], "cargo test");
        assert_eq!(gates[0]["pass"], 1);
        assert_eq!(gates[0]["fail"], 1);
        // The live /api/state does not inline the event feed (the page tails it separately).
        assert!(v.get("events").is_none() || v["events"].is_null());
    }

    /// Spec 94, criterion 2 (THE SNAPSHOT AND THE STREAM): the console-event allow-list
    /// admits exactly the run-lifecycle types the addendum §2 names, spec 105's `RunHeld`
    /// and `RunReleased`, and `DagRecorded`, `SpecDefect`, `DeferredGateFailed` and `ManualReview`,
    /// and excludes the graph-extraction types that share the same stream
    /// plus this project's own `AgentProgress` (a separate store regardless).
    #[test]
    fn console_event_filter_admits_only_the_named_run_lifecycle_types() {
        for t in [
            "RunStarted",
            "UnitProposed",
            "UnitStarted",
            "UnitStatus",
            "UnitIntegrated",
            "UnitFailed",
            "UnitEscalated",
            "UnitResumed",
            "SpawnRequested",
            "SpawnResult",
            "StepTaken",
            "GateVerdict",
            "ReviewFinding",
            "DecisionMade",
            "LessonLearned",
            "BlastRadiusComputed",
            "FileTouched",
            "DefinitionSuperseded",
            "RunHeld",
            "RunReleased",
            "DagRecorded",
            "SpecDefect",
            "DeferredGateFailed",
            "ManualReview",
        ] {
            assert!(
                is_console_event(&ev(t, "{}")),
                "{t} must count as a console event"
            );
        }
        for t in [
            "CodeEntityExtracted",
            "EdgeInferred",
            "DocLinkExtracted",
            "DocConceptExtracted",
            "GenerationIngested",
            "AgentProgress",
            "SomethingElseEntirely",
        ] {
            assert!(
                !is_console_event(&ev(t, "{}")),
                "{t} must NOT count as a console event"
            );
        }
    }

    /// Every type the Briefing asks one of its runs' readings again on is streamed to it.
    #[test]
    fn each_type_a_reading_of_a_run_is_told_from_is_a_console_event() {
        use rigger_domain::run::list::RUN_LIST_TYPES;
        use rigger_domain::run::opened::{account::ACCOUNT_TYPES, story::STORY_TYPES};
        for t in (RUN_LIST_TYPES.iter())
            .chain(&ACCOUNT_TYPES)
            .chain(&STORY_TYPES)
        {
            assert!(is_console_event(&ev(t, "{}")), "{t} must be streamed");
        }
    }

    /// `console_event_wire` matches console-core's own `WireEvent` shape verbatim
    /// (d-u94c2-wire-event-shape): `{"type":..,"data":..,"position":..}`, with `data` the
    /// event's own JSON body embedded whole (never a re-stringified summary).
    #[test]
    fn console_event_wire_matches_console_cores_wire_event_shape() {
        let mut e = ev("UnitIntegrated", r#"{"id":"u1","commit":"abc123"}"#);
        e.position = 42;
        let v = console_event_wire(&e, "");
        assert_eq!(v["type"], "UnitIntegrated");
        assert_eq!(v["position"], 42);
        assert_eq!(v["data"]["id"], "u1");
        assert_eq!(v["data"]["commit"], "abc123");
    }

    /// `console_event_wire` also carries `recorded_at` (unix seconds) - additive to
    /// `d-u94c2-wire-event-shape` (d-u94c3-wire-event-recorded-at), the wall-clock second
    /// `console::scrub_track`'s hour ticks need, threaded through console-core's `WireEvent`
    /// on the page side. Additive means the ORIGINAL three fields are unchanged (proven by
    /// the test above still passing verbatim); this test pins the fourth.
    #[test]
    fn console_event_wire_carries_recorded_at() {
        let mut e = ev("UnitIntegrated", r#"{"id":"u1","commit":"abc123"}"#);
        e.position = 42;
        e.recorded_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let v = console_event_wire(&e, "");
        assert_eq!(v["recorded_at"], 1_700_000_000);
    }

    /// `console_event_wire` carries a record's spawn stamp as `spawn` (spec 202), which
    /// console-core's `WireEvent` restores so the page's fold sees the piece a claim holds, and
    /// leaves the key out of an unstamped record's wire.
    #[test]
    fn console_event_wire_carries_a_spawn_stamp_and_only_a_stamped_records() {
        let claim = ev(crate::contextgraph::TYPE_DECISION_MADE, r#"{"id":"c-1"}"#);
        let stamped = claim
            .clone()
            .with_meta(spawn::META_SPAWN, "u/implementer#0");
        for (case, e, want) in [
            ("stamped", stamped, serde_json::json!("u/implementer#0")),
            ("unstamped", claim, serde_json::Value::Null),
        ] {
            let v = console_event_wire(&e, "");
            assert_eq!(
                v.get("spawn").cloned().unwrap_or_default(),
                want,
                "{case}: {v}"
            );
        }
    }

    /// `console_event_wire` carries whose a record is (spec 215): its run, its clone and its host, each
    /// a record names, which console-core's `WireEvent` restores so the page's fold tells another run's
    /// question, answer or claim from the run's own, and none a record does not.
    #[test]
    fn console_event_wire_carries_the_run_the_clone_and_the_host_a_record_names() {
        let decided = || ev(crate::contextgraph::TYPE_DECISION_MADE, r#"{"id":"c-1"}"#);
        let of_a_run = crate::test_support::stamped(decided(), ["r1", "/work/a", "host", "engine"]);
        let of_a_clone = decided().with_meta(run::stamp::META_CLONE, "/work/a");
        for (case, e, want) in [
            (
                "of a run",
                of_a_run,
                [Some("r1"), Some("/work/a"), Some("host")],
            ),
            (
                "of a clone alone",
                of_a_clone,
                [None, Some("/work/a"), None],
            ),
            ("from before the stamps", decided(), [None; 3]),
        ] {
            let v = console_event_wire(&e, "");
            let said = ["run", "clone", "host"].map(|key| v.get(key).cloned());
            let want = want.map(|value| value.map(|value| serde_json::json!(value)));
            assert_eq!(said, want, "{case}: {v}");
        }
    }

    /// `console_event_wire`'s documented degrade-not-fail sentinel: a body that is not valid
    /// JSON (never produced by this codebase's own writers, but never trusted blindly either)
    /// yields `data: null` rather than panicking or dropping the frame.
    #[test]
    fn console_event_wire_with_a_malformed_body_degrades_to_null_data() {
        let mut e = ev("UnitIntegrated", "not json at all");
        e.position = 7;
        let v = console_event_wire(&e, "");
        assert_eq!(v["type"], "UnitIntegrated");
        assert_eq!(v["position"], 7);
        assert_eq!(v["data"], serde_json::Value::Null);
    }

    /// `console_progress_wire`'s documented degrade-not-fail sentinel: a body that fails to
    /// deserialize as `AgentProgress` yields an empty id/activity (never a panic or a
    /// dropped line) while the event's own position and recorded time still come through.
    #[test]
    fn console_progress_wire_with_a_malformed_body_degrades_to_empty_id_and_activity() {
        let mut e = ev("AgentProgress", "not json at all");
        e.position = 9;
        let v = console_progress_wire(&e);
        assert_eq!(v.id, "");
        assert_eq!(v.activity, "");
        assert_eq!(v.position, 9);
    }

    #[test]
    fn console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions() {
        let mut events = positioned(vec![
            ev(
                "RunStarted",
                r#"{"run":"r1","spec":"specs/94-the-console-shell-and-the-live-data-plane.md"}"#,
            ),
            ev(
                "SpawnRequested",
                r#"{"id":"u1/implementer#0","unit":"u1","stage":"implement","prompt":"do it"}"#,
            ),
            ev("GateVerdict", r#"{"gate":"cargo test","pass":true}"#),
            // A ledger entry of perception sharing the same stream: must NOT appear in `events`.
            ev(
                "GenerationIngested",
                r#"{"prefix":"gc","file":"src/dash.rs","generation":"h1","blob":"","excluded":false}"#,
            ),
        ]);
        // RunStarted carries the run id in META_RUN_ID like every real one does, so
        // `run::current_run_base`/`current_run_id` (scoped by that meta) resolve normally.
        for e in &mut events {
            if e.type_ == "RunStarted" {
                e.meta
                    .insert(crate::run::META_RUN_ID.to_string(), "r1".to_string());
            }
        }

        let progress = positioned(vec![
            ev(
                "AgentProgress",
                r#"{"id":"u1/implementer#0","activity":"reading spec"}"#,
            ),
            // A retry record sharing the progress stream: never a progress row.
            ev(
                crate::progress::TYPE_API_RETRY,
                r#"{"spawn":"u1/implementer#0","delay_ms":618,"category":"rate_limit"}"#,
            ),
        ]);
        let liveness = HashMap::from([("u1/implementer#0".to_string(), 12u64)]);

        let r = route(
            "GET",
            "/api/console/snapshot",
            &events,
            &Graph::default(),
            &progress,
            &liveness,
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200);
        assert_eq!(r.content_type, "application/json");
        let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();

        assert_eq!(v["run_id"], "r1");
        assert_eq!(
            v["spec"],
            "specs/94-the-console-shell-and-the-live-data-plane.md"
        );
        let feed = v["events"].as_array().unwrap();
        assert_eq!(feed.len(), 3, "the ledger entry must be excluded: {feed:?}");
        assert!(
            feed.iter().all(|e| e["type"] != "GenerationIngested"),
            "{feed:?}"
        );
        assert_eq!(feed[0]["type"], "RunStarted");
        assert_eq!(feed[2]["type"], "GateVerdict");
        // `head` is the highest position among CONSOLE events only - the 4th (excluded)
        // event's own position (4) must never leak into it.
        assert_eq!(v["head"], 3);

        let progress_out = v["progress"].as_array().unwrap();
        assert_eq!(progress_out.len(), 1);
        assert_eq!(progress_out[0]["id"], "u1/implementer#0");
        assert_eq!(progress_out[0]["activity"], "reading spec");
        // `progress_head` mirrors `head`, but over the separate progress store: the cursor a
        // client threads into `?progress_since=` to resume with no gap, past the retry record.
        assert_eq!(v["progress_head"], 2);

        assert_eq!(v["liveness"]["u1/implementer#0"], 12);

        assert_eq!(v["definition"]["stages"], serde_json::json!(["implement"]));
        assert_eq!(v["definition"]["gates"], serde_json::json!(["cargo test"]));
    }

    /// Only the spec a run's start records is told with no path on this machine: one within the
    /// project, one empty and one of no record stand as they are, and another record's field of
    /// that name is sent as it was made.
    #[test]
    fn the_snapshot_tells_the_spec_of_a_runs_start_alone_with_no_path_on_this_machine() {
        let whole = r#"{"id":"u","spec":"/w/p/specs/1-a.md"}"#;
        // (the record, the spec the snapshot sends of it)
        let cases = [
            (
                ev("RunStarted", r#"{"run":"r","spec":"/w/p/specs/1-a.md"}"#),
                serde_json::json!("1-a.md"),
            ),
            (
                ev("RunStarted", r#"{"run":"r","spec":"./specs/1-a.md"}"#),
                serde_json::json!("./specs/1-a.md"),
            ),
            (
                ev("RunStarted", r#"{"run":"r","spec":""}"#),
                serde_json::json!(""),
            ),
            (ev("RunStarted", r#"{"run":"r"}"#), serde_json::Value::Null),
            (
                ev("UnitStarted", whole),
                serde_json::json!("/w/p/specs/1-a.md"),
            ),
        ];
        for (record, told) in cases {
            let r = route(
                "GET",
                "/api/console/snapshot",
                &positioned(vec![record.clone()]),
                &Graph::default(),
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!(v["events"][0]["data"]["spec"], told, "{record:?}: {v}");
        }
    }

    #[test]
    fn state_carries_the_live_agent_activity() {
        // spec 14, unit 4: the present view carries each in-flight agent's live activity +
        // ages, folded by the consolidator from the frontier + this run's progress + the
        // marker ages the caller read, and it appears in the /api/state body the page consumes.
        let req = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        // A run: a unit started, its implementer parked (in-flight, no result).
        let events = positioned(vec![
            ev("UnitStarted", r#"{"id":"u"}"#),
            req.to_event().unwrap(),
        ]);
        // A recent progress report (small age) + a known marker age.
        let ap = progress::AgentProgress {
            id: req.id.clone(),
            activity: "grep #12: conductor.rs".into(),
            revision: None,
        };
        let mut prog = Event::new(
            progress::TYPE_AGENT_PROGRESS,
            serde_json::to_vec(&ap).unwrap(),
        );
        prog.recorded_at = SystemTime::now();
        let progress_events = vec![prog];
        let liveness = HashMap::from([(req.id.clone(), 15u64)]);

        let state = build_state(
            &events,
            &Graph::default(),
            None,
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert_eq!(
            state.activity.len(),
            1,
            "the one in-flight agent appears in the present view"
        );
        let a = &state.activity[0];
        assert_eq!(a.id, req.id);
        assert_eq!(a.stage, "u");
        assert_eq!(a.latest_activity, "grep #12: conductor.rs");
        assert_eq!(a.liveness_age_s, Some(15));
        assert_eq!(a.last_milestone.as_deref(), Some("UnitStarted"));

        // And the activity serializes into the /api/state body the page renders.
        let body = state_json(
            &events,
            LabelledGraph::from(&Graph::default()),
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(
            body.contains("grep #12: conductor.rs"),
            "the live activity appears in the emitted state"
        );
    }

    /// `/api/console/agents` holds each agent at work as `rigger status --json` prints it, in that
    /// order, with the role its id names and the moment the ages are counted back from: an agent
    /// that reported something, and one still starting. An answered spawn is not at work.
    #[test]
    fn the_agents_view_holds_each_agent_at_work_with_its_role() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let ago = |secs: u64| now - Duration::from_secs(secs);
        let implementer = crate::spawn::test_request("u", "build", "implementer", 0, "do it");
        let mut lens = crate::spawn::test_request("v", "build", "lens:sdet", 1, "judge it");
        lens.id = "v/lens:sdet#1~retry2".to_string();
        let done = crate::spawn::test_request("w", "build", "adjudicator", 0, "rule on it");
        let mut started = ev("UnitStarted", r#"{"id":"u"}"#);
        started.recorded_at = ago(300);
        let events = positioned(vec![
            started,
            implementer.to_event().unwrap(),
            lens.to_event().unwrap(),
            done.to_event().unwrap(),
            spawn::SpawnResult::ok(&done.id, "ruled")
                .to_event()
                .unwrap(),
        ]);
        let report = progress::AgentProgress {
            id: implementer.id.clone(),
            activity: "ran <b>the tests</b>".into(),
            revision: None,
        };
        let mut reported = Event::new(
            progress::TYPE_AGENT_PROGRESS,
            serde_json::to_vec(&report).unwrap(),
        );
        reported.recorded_at = ago(45);
        let liveness = HashMap::from([(implementer.id.clone(), 15)]);

        let view = AgentsView::of(&events, &[reported], &liveness, now).unwrap();
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({"as_of": 10_000, "agents": [
                {"id": "u/implementer#0", "unit": "u", "stage": "build", "role": "implementer",
                 "latest_activity": "ran <b>the tests</b>", "activity_age_s": 45,
                 "liveness_age_s": 15, "last_milestone": "UnitStarted", "milestone_age_s": 300},
                {"id": "v/lens:sdet#1~retry2", "unit": "v", "stage": "build", "role": "lens:sdet",
                 "latest_activity": "starting"},
            ]})
        );

        let none = AgentsView::of(&[], &[], &HashMap::new(), now).unwrap();
        assert_eq!(
            serde_json::to_value(&none).unwrap(),
            serde_json::json!({"as_of": 10_000, "agents": []})
        );
    }

    /// A sign of life on `/api/console/agents` is aged outside the run's holds, as `rigger status`
    /// ages it, where the ages the dash reads are wall clock.
    #[test]
    fn the_agents_view_ages_a_sign_of_life_outside_the_runs_holds() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let request = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        // (the case, each hold's start and its release in seconds ago, the marker's wall-clock age,
        // the age shown)
        type Case<'a> = (&'a str, &'a [(u64, Option<u64>)], Option<u64>, Option<u64>);
        let cases: [Case; 7] = [
            ("no hold", &[], Some(100), Some(100)),
            ("a released hold", &[(80, Some(30))], Some(100), Some(50)),
            ("an open hold", &[(60, None)], Some(100), Some(40)),
            (
                "a released hold and an open one",
                &[(80, Some(60)), (30, None)],
                Some(100),
                Some(50),
            ),
            ("touched in an open hold", &[(60, None)], Some(20), Some(0)),
            (
                "touched after a hold",
                &[(300, Some(200))],
                Some(100),
                Some(100),
            ),
            ("no marker", &[(60, None)], None, None),
        ];
        for (case, holds, wall_clock, shown) in cases {
            let at =
                |ty: &str, ago: u64| ev(ty, "{}").with_valid_from(now - Duration::from_secs(ago));
            let mut events = vec![request.to_event().unwrap()];
            for (held, released) in holds {
                events.push(at(run::TYPE_RUN_HELD, *held));
                events.extend(released.map(|ago| at(run::TYPE_RUN_RELEASED, ago)));
            }
            let liveness = wall_clock.map(|age| (request.id.clone(), age));
            let view = AgentsView::of(
                &positioned(events),
                &[],
                &liveness.into_iter().collect(),
                now,
            )
            .unwrap();
            let ages: Vec<Option<u64>> = (view.agents.iter())
                .map(|agent| agent.activity.liveness_age_s)
                .collect();
            assert_eq!(ages, [shown], "{case}");
        }
    }

    #[test]
    fn state_counts_grep_fallbacks_and_carries_them_in_the_review_outcomes_data() {
        // Spec 58, criterion 4: `grep-fallback:` progress lines recorded during the run are
        // counted by the metrics projection and carried in the dash's review-outcomes data.
        // The count reads the SEPARATE progress slice `build_state` already threads for the
        // live activity view - not the run stream - so ordinary narration does not count.
        let req = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        let events = positioned(vec![
            ev("UnitStarted", r#"{"id":"u"}"#),
            req.to_event().unwrap(),
        ]);
        let mkprog = |id: &str, activity: &str| {
            let ap = progress::AgentProgress {
                id: id.into(),
                activity: activity.into(),
                revision: None,
            };
            Event::new(
                progress::TYPE_AGENT_PROGRESS,
                serde_json::to_vec(&ap).unwrap(),
            )
        };
        let progress_events = vec![
            mkprog(
                &req.id,
                "grep-fallback: no --show for effective_max_retries",
            ),
            mkprog(&req.id, "cargo build green"), // ordinary narration - not counted
            mkprog("u/adversary#0", "grep-fallback: quoting Blocker body"),
        ];
        let liveness = HashMap::new();

        let state = build_state(
            &events,
            &Graph::default(),
            None,
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert_eq!(
            state.metrics.grep_fallbacks, 2,
            "the two grep-fallback lines are counted into the review-outcomes data"
        );
        assert_eq!(
            state.metrics.grep_fallbacks,
            metrics::grep_fallbacks(&progress_events),
            "the dash carries exactly the metrics projection's count"
        );

        // And the count serializes into the /api/state body the review-outcomes panel reads.
        let body = state_json(
            &events,
            LabelledGraph::from(&Graph::default()),
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(
            body.contains("\"grep_fallbacks\":2"),
            "the fallback count appears in the emitted state"
        );
    }

    /// Spec 30 c3 (the run-tree spine): `dash.rs` projects the run's events into a
    /// `spec -> unit -> stage -> role -> agent` tree with correct nesting; single-child
    /// levels are marked auto-collapse, the path to whatever is RUNNING is marked
    /// auto-expand, the driver-run steps (Gates, Integrate) collapse to a single "driver"
    /// line, and every node carries its live status. This is the criterion-3 OWNED
    /// projection; the tree HTML is rendered client-side in dash.html (the render boundary).
    #[test]
    fn run_tree_projects_the_spine_with_collapse_expand_and_driver_lines() {
        use crate::spawn::{
            lens_role, SpawnRequest, ROLE_ADJUDICATOR, ROLE_ADVERSARY, ROLE_IMPLEMENTER,
        };

        // A recorded RESULT answers a spawn (so it reads as done, not running).
        fn done(req: &SpawnRequest) -> Event {
            ev(
                "SpawnResult",
                &format!(r#"{{"id":"{}","output":"ok"}}"#, req.id),
            )
        }

        // Unit A (u30-c1): fully integrated - an implementer, four review agents, then
        // integration - so all four lifecycle stages appear with worker agents + driver lines.
        let a_impl =
            crate::spawn::test_request("u30-c1", "implement", ROLE_IMPLEMENTER, 0, "impl A");
        let a_sdet =
            crate::spawn::test_request("u30-c1", "review", &lens_role("sdet"), 0, "sdet A");
        let a_arch =
            crate::spawn::test_request("u30-c1", "review", &lens_role("arch"), 0, "arch A");
        let a_adv = crate::spawn::test_request("u30-c1", "review", ROLE_ADVERSARY, 0, "adv A");
        let a_adj = crate::spawn::test_request("u30-c1", "review", ROLE_ADJUDICATOR, 0, "adj A");
        // Unit B (u30-c2): in-flight, its implementer parked with NO result yet (running).
        let b_impl =
            crate::spawn::test_request("u30-c2", "implement", ROLE_IMPLEMENTER, 0, "impl B");

        let events = positioned(vec![
            ev(
                "UnitStarted",
                r#"{"id":"u30-c1","spec_criterion":"the shell"}"#,
            ),
            a_impl.to_event().unwrap(),
            done(&a_impl),
            ev("UnitStatus", r#"{"id":"u30-c1","status":"green"}"#),
            ev("UnitStatus", r#"{"id":"u30-c1","status":"verified"}"#),
            a_sdet.to_event().unwrap(),
            done(&a_sdet),
            a_arch.to_event().unwrap(),
            done(&a_arch),
            a_adv.to_event().unwrap(),
            done(&a_adv),
            a_adj.to_event().unwrap(),
            done(&a_adj),
            ev("UnitStatus", r#"{"id":"u30-c1","status":"reviewed"}"#),
            ev("UnitIntegrated", r#"{"id":"u30-c1","commit":"abc"}"#),
            ev(
                "UnitStarted",
                r#"{"id":"u30-c2","spec_criterion":"the cells"}"#,
            ),
            b_impl.to_event().unwrap(),
        ]);

        // A live "doing" report for unit B's running implementer, so the tree subsumes the
        // old live-agent-activity panel by folding the doing-line onto the running agent.
        let bp = progress::AgentProgress {
            id: b_impl.id.clone(),
            activity: "grep #7: dash.rs".into(),
            revision: None,
        };
        let mut bprog = Event::new(
            progress::TYPE_AGENT_PROGRESS,
            serde_json::to_vec(&bp).unwrap(),
        );
        bprog.recorded_at = SystemTime::now();
        let progress_events = vec![bprog];
        let liveness = HashMap::from([(b_impl.id.clone(), 5u64)]);

        let state = build_state(
            &events,
            &Graph::default(),
            None,
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        let tree = &state.tree;

        // One spec root groups both units (the id prefix `u30` maps to `spec 30`).
        assert_eq!(tree.len(), 1, "both units nest under one spec root");
        let spec = &tree[0];
        assert_eq!(spec.kind, "spec");
        assert_eq!(spec.label, "spec 30");
        assert_eq!(spec.children.len(), 2, "spec 30 carries both units");

        let unit_a = spec.children.iter().find(|n| n.label == "u30-c1").unwrap();
        let unit_b = spec.children.iter().find(|n| n.label == "u30-c2").unwrap();
        assert_eq!(unit_a.kind, "unit");
        assert_eq!(
            unit_a.status, "integrated",
            "a node carries its live status"
        );

        // Correct nesting: the four lifecycle stages in order.
        let stages: Vec<&str> = unit_a.children.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(stages, vec!["Implement", "Gates", "Review", "Integrate"]);
        assert!(unit_a.children.iter().all(|s| s.kind == "stage"));

        // Implement -> one role (implementer) -> one agent (attempt#0); single-child
        // levels auto-collapse.
        let implement = &unit_a.children[0];
        assert!(implement.auto_collapse, "a one-role stage auto-collapses");
        assert_eq!(implement.children.len(), 1);
        let impl_role = &implement.children[0];
        assert_eq!(
            (impl_role.kind.as_str(), impl_role.label.as_str()),
            ("role", "implementer")
        );
        assert!(impl_role.auto_collapse, "a one-agent role auto-collapses");
        assert_eq!(
            (
                impl_role.children[0].kind.as_str(),
                impl_role.children[0].label.as_str()
            ),
            ("agent", "attempt#0")
        );

        // Gates is driver-run: it collapses to a single "driver" line.
        let gates = &unit_a.children[1];
        assert_eq!(
            gates.children.len(),
            1,
            "the gate step collapses to one driver line"
        );
        assert_eq!(gates.children[0].kind, "driver");
        assert!(gates.auto_collapse);

        // Review -> the lens/adversary/adjudicator roles; the lens role groups sdet + arch.
        let review = &unit_a.children[2];
        let roles: Vec<&str> = review.children.iter().map(|r| r.label.as_str()).collect();
        assert!(
            roles.contains(&"lens")
                && roles.contains(&"adversary")
                && roles.contains(&"adjudicator")
        );
        let lens = review.children.iter().find(|r| r.label == "lens").unwrap();
        let lens_agents: Vec<&str> = lens.children.iter().map(|a| a.label.as_str()).collect();
        assert!(lens_agents.contains(&"sdet") && lens_agents.contains(&"arch"));
        assert!(lens.children.iter().all(|a| a.kind == "agent"));

        // Integrate is driver-run (the conductor folds it - no integrator spawn): one driver line.
        let integrate = &unit_a.children[3];
        assert_eq!(integrate.children[0].kind, "driver");

        // Unit B is in-flight with a RUNNING implementer: the whole path to it auto-expands.
        assert!(
            spec.auto_expand,
            "the spec on the running path auto-expands"
        );
        assert!(unit_b.auto_expand, "the in-flight unit auto-expands");
        let b_implement = &unit_b.children[0];
        assert!(b_implement.auto_expand, "the running stage auto-expands");
        let b_agent = &b_implement.children[0].children[0];
        assert_eq!(b_agent.kind, "agent");
        assert_eq!(
            b_agent.status, "running",
            "the parked-but-unanswered spawn is live"
        );
        assert!(b_agent.auto_expand);
        assert_eq!(
            b_agent.doing.as_deref(),
            Some("grep #7: dash.rs"),
            "the running agent folds in its live doing-line (subsumes the activity panel)"
        );

        // The fully-integrated unit is NOT on the running path.
        assert!(!unit_a.auto_expand, "a done unit is not auto-expanded");

        // The tree serializes into the /api/state body the page renders.
        let body = state_json(
            &events,
            LabelledGraph::from(&Graph::default()),
            &progress_events,
            &liveness,
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(
            body.contains("\"tree\""),
            "the run tree ships in the emitted state"
        );
        assert!(body.contains("u30-c1"));
    }

    /// Every spawn id reads as its review kind: the lifecycle stage, the role group it folds
    /// under and its agent label. A later step sits under its kind with ` step <k>` before any
    /// retry marker, a bare token keeps the label it always had, and a spelling `review_step_of`
    /// refuses is no review token, so it lands in `Other` under its whole role.
    #[test]
    fn every_step_token_reads_as_its_kind() {
        use LifecycleStage::{Implement, Other, Review};
        let cases: &[(&str, LifecycleStage, &str, &str)] = &[
            ("u/implementer#1", Implement, "implementer", "attempt#1"),
            ("u/sdet-author#0", Implement, "sdet-author", "attempt#0"),
            ("u/lens:c#0", Review, "lens", "c"),
            ("u/lens:c#0~retry1", Review, "lens", "c retry1"),
            ("u/adversary#2", Review, "adversary", "attempt#2"),
            (
                "u/adversary#2~retry1",
                Review,
                "adversary",
                "attempt#2 retry1",
            ),
            ("u/adjudicator#0", Review, "adjudicator", "attempt#0"),
            (
                "u/adjudicator#0~retry2",
                Review,
                "adjudicator",
                "attempt#0 retry2",
            ),
            ("u/lens:c@2#0", Review, "lens", "c step 2"),
            ("u/lens:c@2#0~retry1", Review, "lens", "c step 2 retry1"),
            ("u/lens:c@10#0", Review, "lens", "c step 10"),
            ("u/adversary@2#1", Review, "adversary", "attempt#1 step 2"),
            (
                "u/adversary@2#1~retry3",
                Review,
                "adversary",
                "attempt#1 step 2 retry3",
            ),
            (
                "u/adversary@4294967295#0",
                Review,
                "adversary",
                "attempt#0 step 4294967295",
            ),
            (
                "u/adversary@4294967296#0",
                Other,
                "adversary@4294967296",
                "attempt#0",
            ),
            ("u/adversary@1#0", Other, "adversary@1", "attempt#0"),
            ("u/adversary@01#0", Other, "adversary@01", "attempt#0"),
            ("u/adversary@x#0", Other, "adversary@x", "attempt#0"),
            ("u/lens:c@1#0", Other, "lens:c@1", "attempt#0"),
            ("u/lens:c@x#0", Other, "lens:c@x", "attempt#0"),
            ("u/adjudicator@2#0", Other, "adjudicator@2", "attempt#0"),
            ("u/custom#0", Other, "custom", "attempt#0"),
        ];
        for (id, stage, role, agent) in cases {
            assert_eq!(stage_of_role(spawn::spawn_role(id)), *stage, "{id}");
            assert_eq!(
                role_and_agent(id),
                (role.to_string(), agent.to_string()),
                "{id}"
            );
        }
    }

    /// The run tree folds a panel with a repeated kind into one Review group per kind, each later
    /// step an agent row under its kind, and a spelling no minter writes stays out of Review.
    #[test]
    fn the_run_tree_groups_every_step_under_its_kind() {
        let mut events = vec![ev(
            "UnitStarted",
            r#"{"id":"u30-c1","spec_criterion":"the shell"}"#,
        )];
        for role in [
            "lens:a",
            "adversary",
            "lens:a@2",
            "adversary@2",
            "adjudicator",
            "adversary@1",
        ] {
            let req = crate::spawn::test_request("u30-c1", "review", role, 0, role);
            events.push(req.to_event().unwrap());
        }
        let state = build_state(
            &positioned(events),
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        let unit = &state.tree[0].children[0];
        let stages: Vec<&str> = unit.children.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(stages, vec!["Review"]);
        let shape: Vec<(&str, Vec<&str>)> = unit.children[0]
            .children
            .iter()
            .map(|role| {
                let agents = role.children.iter().map(|a| a.label.as_str()).collect();
                (role.label.as_str(), agents)
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                ("adjudicator", vec!["attempt#0"]),
                ("adversary", vec!["attempt#0", "attempt#0 step 2"]),
                ("lens", vec!["a", "a step 2"]),
            ]
        );
    }

    /// Review verdicts on the wire are exactly `metrics::project`'s classification, never a
    /// second derivation in the dash. Locks the reuse the spec mandates.
    #[test]
    fn review_verdicts_come_straight_from_the_metrics_classification() {
        // A per-unit review reject: a `verified` transition then a loop-back UnitFailed.
        // And a separate approve: a `reviewed` transition.
        let events = positioned(vec![
            ev("UnitStarted", r#"{"id":"a","agent":"impl"}"#),
            ev("UnitStatus", r#"{"id":"a","status":"verified"}"#),
            ev("UnitFailed", r#"{"id":"a"}"#),
            ev("UnitStarted", r#"{"id":"b","agent":"impl"}"#),
            ev("UnitStatus", r#"{"id":"b","status":"reviewed"}"#),
        ]);
        let m = metrics::project(&events);
        let state = build_state(
            &events,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert_eq!(state.metrics.review_reject, m.review_reject);
        assert_eq!(state.metrics.review_approve, m.review_approve);
        assert_eq!(
            state.metrics.review_reject, 1,
            "the verified-then-failed loop-back classifies as one reject"
        );
        assert_eq!(state.metrics.review_approve, 1);
    }

    #[test]
    fn events_endpoint_is_since_exclusive() {
        let events = seeded_run();
        let all: serde_json::Value = serde_json::from_str(&events_json(&events, 0)).unwrap();
        assert_eq!(all["events"].as_array().unwrap().len(), events.len());

        let tail: serde_json::Value = serde_json::from_str(&events_json(&events, 4)).unwrap();
        let tail = tail["events"].as_array().unwrap();
        assert_eq!(tail.len(), 2, "since=4 returns only positions 5 and 6");
        assert_eq!(tail[0]["position"], 5);
        assert_eq!(tail[0]["type"], "UnitStatus");
    }

    /// The structural read-only pin: NO mutating endpoint exists. Every write-shaped method,
    /// on every path (including ones that look like write targets), is refused with 405 and
    /// mutates nothing.
    #[test]
    fn no_mutating_endpoint_exists() {
        let events = seeded_run();
        for method in ["POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"] {
            for path in [
                "/",
                "/api/state",
                "/api/events",
                "/api/units/u1",
                "/api/run",
                "/anything",
            ] {
                let r = route(
                    method,
                    path,
                    &events,
                    &Graph::default(),
                    &[],
                    &HashMap::new(),
                    3,
                    "rigger-run",
                    "origin/main",
                    &[],
                );
                assert_eq!(
                    r.status, 405,
                    "{method} {path} must be refused: the dash has no write surface"
                );
            }
        }
    }

    /// Regression (adjudicator-blocked stored XSS): words a person or an agent wrote, which flow
    /// verbatim into a saved copy, must never break out of the `<script>` container that holds it.
    /// `serde_json` escapes none of `< > &` nor the line separators U+2028 and U+2029, so a payload
    /// carrying `</script>` would close the script element and inject executing markup into the
    /// shared file.
    #[test]
    fn a_saved_copy_neutralizes_a_script_breakout_in_the_answers_it_holds() {
        let words = "</script><img src=x onerror=alert(1)>&\u{2028}\u{2029}";
        let answers = serde_json::json!({"/api/x": words});
        let page = saved_copy(None, "it", SystemTime::UNIX_EPOCH, answers);

        // No script closes in the copy but those that close in the served page.
        let closed = |page: &str| page.matches("</script>").count();
        assert_eq!(closed(&page), closed(&console_page("it")));
        // Neutralized, not dropped: each character is its JSON escape, and the browser parses the
        // copy back to the words as written.
        let (_, held) = page.split_once("var COPY = ").unwrap();
        let held = &held[..held.find(";\n").unwrap()];
        let escaped =
            r"\u003c/script\u003e\u003cimg src=x onerror=alert(1)\u003e\u0026\u2028\u2029";
        assert!(held.contains(&format!("\"{escaped}\"")));
        let copy: serde_json::Value = serde_json::from_str(held).unwrap();
        assert_eq!(copy["answers"]["/api/x"], words);
    }

    /// Base64 as RFC 4648 gives it (its own vectors), over each length a last group can have, and its
    /// last two digits.
    #[test]
    fn base64_is_the_padded_standard_one() {
        let cases: [(&[u8], &str); 8] = [
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff, 0xfe], "+//+"),
        ];
        for (bytes, text) in cases {
            assert_eq!(base64(bytes), text, "{bytes:?}");
        }
    }

    #[test]
    fn decision_view_strikes_through_superseded_entries() {
        let node = |id: &str, kind: &str, summary: &str| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: BTreeMap::from([("summary".to_string(), summary.to_string())]),
        };
        let graph = Graph {
            nodes: vec![
                node("d-new", KIND_DECISION, "the new call"),
                node("d-old", KIND_DECISION, "the old call"),
            ],
            edges: vec![Edge {
                from: "d-new".to_string(),
                to: "d-old".to_string(),
                rel: REL_SUPERSEDES.into(),
                valid_from: 0,
                valid_to: None,
                source: 0,
                tier: TIER_EXTRACTED.into(),
            }],
        };
        let view = build_graph_view(&graph);
        let old = view.decisions.iter().find(|d| d.id == "d-old").unwrap();
        let new = view.decisions.iter().find(|d| d.id == "d-new").unwrap();
        assert!(old.superseded, "a SUPERSEDES target is struck through");
        assert!(!new.superseded, "the superseding decision is not");
    }

    /// Spec 42 c1: [`cluster_key`] folds every node into ONE super-node bucket. A node whose id
    /// NAMES A FILE under its kind's arm of [`node_file`]'s table (a code entity `<file>::<name>`,
    /// a file's path, a rationale anchor `<file>#L<n>`, or a design-doc path whose last segment
    /// carries an extension) clusters by that file's DIRECTORY (its module); a directory-less
    /// repo-root path falls back to the [`CLUSTER_ROOT`] bucket; every node whose id names no file
    /// under its kind's arm - a dev-loop node among them - clusters by its KIND. The mapping is
    /// deterministic. This test OWNS the fold key; it does not exercise the overview/drill
    /// aggregations (c2, c3).
    #[test]
    fn cluster_key_folds_paths_by_directory_and_dev_loop_nodes_by_kind() {
        // A code entity `<file>::<name>` folds to its file's DIRECTORY (its module) - the `::name`
        // suffix is stripped, then the file clusters by its parent directory.
        assert_eq!(
            cluster_key("src/conductor.rs::gate_verdict_key", KIND_CODE_ENTITY),
            "src"
        );
        // A nested module keeps its FULL directory path (not just the leaf directory).
        assert_eq!(
            cluster_key("src/contextgraph/sqlite.rs::project", KIND_CODE_ENTITY),
            "src/contextgraph"
        );
        // A rationale anchor `<file>#L<n>` folds to the SAME file directory as its code entity.
        assert_eq!(
            cluster_key("src/conductor.rs#L20616", KIND_RATIONALE),
            "src"
        );
        // A plain path id (a file's path, or a design doc's whose last segment carries an
        // extension) folds to its directory.
        assert_eq!(
            cluster_key("shim/mock-rigger-server.mjs", KIND_FILE),
            "shim"
        );
        assert_eq!(cluster_key("docs/architecture.md", KIND_DESIGN_DOC), "docs");
        // A design-doc SECTION id `<doc>#<slug>` folds to the doc's directory too (the `#slug` is
        // stripped exactly like a rationale's `#L<n>`).
        assert_eq!(
            cluster_key("docs/architecture.md#grounding", KIND_DESIGN_DOC),
            "docs"
        );
        // A directory-less (repo-root) path id falls back to the `(root)` bucket - a bare file, a
        // root-file code entity, and a root-doc section all land there.
        assert_eq!(cluster_key("Cargo.toml", KIND_FILE), CLUSTER_ROOT);
        assert_eq!(
            cluster_key("build.rs::args", KIND_CODE_ENTITY),
            CLUSTER_ROOT
        );
        assert_eq!(
            cluster_key("README.md#usage", KIND_DESIGN_DOC),
            CLUSTER_ROOT
        );
        // A decision / finding / agent id names no file under its kind's arm, so it folds to its
        // KIND.
        assert_eq!(
            cluster_key("adj-u41c1-approve", KIND_DECISION),
            KIND_DECISION
        );
        assert_eq!(
            cluster_key("adv-pc-project-scoping-untested", KIND_FINDING),
            KIND_FINDING
        );
        assert_eq!(
            cluster_key("adjudicator/plan-critique", KIND_AGENT),
            KIND_AGENT
        );
        // A dev-loop id carrying slashes AND a `#` (e.g. a spawn-style agent id) is still NOT a
        // path: an agent id names no file under its kind's arm, so it folds by kind, never mistaken
        // for a file.
        assert_eq!(cluster_key("u42-c1/implementer#0", KIND_AGENT), KIND_AGENT);
        // Determinism: two entities in the SAME file fold to one identical module bucket.
        assert_eq!(
            cluster_key("src/dash.rs::cluster_key", KIND_CODE_ENTITY),
            cluster_key("src/dash.rs::neighborhood", KIND_CODE_ENTITY),
            "two entities in the same file fold to the same module bucket"
        );
    }

    /// Spec 42 c2 (purified for [`Lens::Files`] by spec 63 c3): [`clustered_overview`] folds the
    /// WHOLE graph into cluster super-nodes. Under [`Lens::Files`], ONLY [`KIND_CODE_ENTITY`] nodes
    /// fold, each by its OWN FILE ([`whole_graph_lens_key`]'s purity gate) - so a cluster IS a file,
    /// sized by its CONTAINED-ENTITY count, and the file's OWN [`KIND_FILE`] node, a design-doc, and
    /// a dev-loop node all carry NO cluster at all. Every currently-valid edge whose endpoints fall
    /// in two DIFFERENT file clusters adds weight to a symmetric [`ClusterEdge`] (an edge touching a
    /// purity-excluded endpoint adds nothing); `total` carries the full node count regardless of what
    /// folds. This test OWNS the overview aggregation; it does NOT own the fold key (c1/c3's own
    /// purity proof lives on the fold key's own tests) or the drill projection (c3's own criterion).
    #[test]
    fn clustered_overview_under_files_lens_admits_only_code_entities_keyed_by_their_own_file() {
        // A code entity carries a `name` attr - the extraction fold's real-definition marker (spec
        // 63 c3's honesty gate resolves a NO-name bare placeholder differently); every
        // other kind carries none.
        let node = |id: &str, kind: &str| match kind {
            KIND_CODE_ENTITY => crate::test_support::leaf_named_node(id),
            _ => crate::test_support::plain(id, kind),
        };
        let edge = |from: &str, to: &str, valid_to: Option<i64>| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: REL_REFERENCES.into(),
            valid_from: 0,
            valid_to,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        };
        let graph = Graph {
            nodes: vec![
                // Cluster "src/a.rs": two code entities in the SAME file -> count 2. The file's OWN
                // KIND_FILE node sits right beside them but is purity-excluded: it contributes
                // NOTHING to its own file's count and never renders as a second peer node.
                node("src/a.rs::foo", KIND_CODE_ENTITY),
                node("src/a.rs::bar", KIND_CODE_ENTITY),
                node("src/a.rs", KIND_FILE),
                // Cluster "docs/x.rs": one code entity -> count 1 (a code entity's FILE is what
                // matters, not whether its directory name reads like a doc path).
                node("docs/x.rs::baz", KIND_CODE_ENTITY),
                // Purity-excluded entirely: no cluster, no kind bucket, no directory fallback.
                node("docs/y.md", KIND_DESIGN_DOC),
                node("d1", KIND_DECISION),
                node("d2", KIND_DECISION),
            ],
            edges: vec![
                // Cross-file src/a.rs <-> docs/x.rs, twice -> one symmetric edge of weight 2.
                edge("src/a.rs::foo", "docs/x.rs::baz", None),
                edge("src/a.rs::bar", "docs/x.rs::baz", None),
                // An edge touching the purity-excluded file node itself -> adds nothing, even though
                // it names the SAME file as its entity siblings.
                edge("src/a.rs::foo", "src/a.rs", None),
                // An edge touching the purity-excluded design-doc -> adds nothing.
                edge("src/a.rs::foo", "docs/y.md", None),
            ],
        };

        let overview = clustered_overview(&graph, &Lens::Files);

        // `total` is the FULL node count, independent of what folds.
        assert_eq!(
            overview.total, 7,
            "total carries every node in the graph, folded or not"
        );

        // Clusters come out deterministically ordered by key; each code entity folds to its OWN
        // FILE, and the file node / design-doc / decisions carry no cluster at all.
        assert_eq!(
            overview.clusters,
            vec![
                Cluster {
                    key: "docs/x.rs".to_string(),
                    count: 1,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: None,
                    tests: 0,
                },
                Cluster {
                    key: "src/a.rs".to_string(),
                    count: 2,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: None,
                    tests: 0,
                },
            ],
            "each code entity folds by its OWN FILE; the file's own node, the design-doc, and the \
             two decisions carry no cluster at all (spec 63 c3 purity): {overview:?}"
        );

        // Only cross-FILE, currently-valid edges carry weight; the two src/a.rs -> docs/x.rs edges
        // merge to weight 2, and the edges touching the purity-excluded file node / design-doc add
        // nothing.
        assert_eq!(
            overview.edges,
            vec![ClusterEdge {
                from: "docs/x.rs".to_string(),
                to: "src/a.rs".to_string(),
                weight: 2,
            }],
            "the two src/a.rs -> docs/x.rs entity edges fold into ONE weighted cluster edge; edges \
             touching the file node and the design-doc add nothing"
        );
    }

    /// Spec 42 c3: [`cluster_detail`] drills a cluster to its members, reusing spec 30's
    /// [`Neighborhood`] shape so the SAME renderer draws it. A cluster at/under
    /// [`CLUSTER_RENDER_BUDGET`] renders WHOLE (`truncated` omitted); a bigger one keeps exactly
    /// `CLUSTER_RENDER_BUDGET` members - the highest INTRA-CLUSTER degree, ties broken by id - sets
    /// `truncated = Some(total)`, and every returned edge has BOTH endpoints in the returned set. The
    /// DISPLAYED per-node degree is the in-view (returned-edge) degree, honoring
    /// [`NeighborhoodNode`]'s documented `degree` contract while the SELECTION ranks by the full
    /// intra-cluster degree. This test OWNS the drill projection + the budget cap; it does NOT
    /// exercise the overview aggregation (c2) or the route dispatch (c4).
    ///
    /// Driven over [`Lens::Code`]: the MANY-MEMBER budget-cap / degree / no-dangle mechanics are one
    /// drill under every lens (a file drills through the same code, spec 63 c3), so they are proven
    /// here over two coupling COMMUNITIES under spec 63 c1 (CODE-LENS PURITY).
    #[test]
    fn cluster_detail_drills_a_cluster_to_its_members_and_caps_a_big_one_by_degree() {
        let ce = |id: &str| Node {
            id: id.to_string(),
            kind: KIND_CODE_ENTITY.to_string(),
            attrs: BTreeMap::new(),
        };
        let dec = |id: &str| Node {
            id: id.to_string(),
            kind: KIND_DECISION.to_string(),
            attrs: BTreeMap::new(),
        };
        let community = |id: &str| Node {
            id: id.to_string(),
            kind: KIND_COMMUNITY.to_string(),
            attrs: BTreeMap::new(),
        };
        let refs = |from: &str, to: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: REL_REFERENCES.into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        };
        let member_of = |from: &str, community_id: &str| Edge {
            from: from.to_string(),
            to: community_id.to_string(),
            rel: REL_IN_COMMUNITY.into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_INFERRED.into(),
        };

        let lens = Lens::Code {
            resolution: "1".to_string(),
        };
        const BIG: &str = "community/1/0";
        const SMALL: &str = "community/1/1";
        const EDGE: &str = "community/1/2";

        let b = CLUSTER_RENDER_BUDGET;
        // The hub's id sorts AFTER every spoke, so it survives the cap ONLY because its degree ranks
        // it first - proving degree beats the id tie-break (not that the smallest id is kept).
        let big_hub = "src/big/mod.rs::zzz_hub";
        let spoke = |i: usize| format!("src/big/mod.rs::s{i:05}");

        let mut nodes: Vec<Node> = vec![community(BIG), community(SMALL), community(EDGE)];
        let mut edges: Vec<Edge> = Vec::new();

        // OVER-BUDGET community BIG: a hub wired to b+1 spokes => b+2 members (over the b cap). The
        // spokes all tie at intra-cluster degree 1, so the id tie-break keeps the b-1 SMALLEST ids
        // and drops the two largest.
        nodes.push(ce(big_hub));
        edges.push(member_of(big_hub, BIG));
        for i in 0..=b {
            nodes.push(ce(&spoke(i)));
            edges.push(member_of(&spoke(i), BIG));
            edges.push(refs(big_hub, &spoke(i)));
        }

        // UNDER-BUDGET community SMALL: a hub + 6 leaves (7 members, well under b). The hub's 6
        // intra-community edges make it a god-node (degree 6 > threshold 5). A SUPERSEDED intra edge
        // and a CROSS-community edge are both excluded from the drill.
        let sm_hub = "src/small/lib.rs::hub";
        for l in ["a", "b", "c", "d", "e", "f"] {
            let leaf = format!("src/small/lib.rs::{l}");
            nodes.push(ce(&leaf));
            edges.push(member_of(&leaf, SMALL));
            edges.push(refs(sm_hub, &leaf));
        }
        nodes.push(ce(sm_hub));
        edges.push(member_of(sm_hub, SMALL));
        // A SUPERSEDED intra-community edge (a -> b): currently-invalid, so NOT a returned edge and
        // it adds no degree.
        edges.push(Edge {
            from: "src/small/lib.rs::a".to_string(),
            to: "src/small/lib.rs::b".to_string(),
            rel: REL_REFERENCES.into(),
            valid_from: 0,
            valid_to: Some(9),
            source: 0,
            tier: TIER_EXTRACTED.into(),
        });

        // AT-THRESHOLD community EDGE: a hub + EXACTLY GOD_NODE_DEGREE_THRESHOLD leaves (degree 5,
        // AT the threshold, never above it) - the boundary the SMALL fixture above (degree 6) skips.
        // Pins `> GOD_NODE_DEGREE_THRESHOLD`, not `>=`: a hub at exactly the threshold must NOT be
        // flagged god.
        let edge_hub = "src/edge/lib.rs::hub";
        for l in 0..GOD_NODE_DEGREE_THRESHOLD {
            let leaf = format!("src/edge/lib.rs::l{l}");
            nodes.push(ce(&leaf));
            edges.push(member_of(&leaf, EDGE));
            edges.push(refs(edge_hub, &leaf));
        }
        nodes.push(ce(edge_hub));
        edges.push(member_of(edge_hub, EDGE));

        // Two dev-loop decision nodes, carrying NO community membership: under spec 63 c1's already-
        // merged CODE-LENS PURITY they fold to no cluster at all (not even their own kind bucket), so
        // they exist here only to prove a CROSS-community edge into a purity-excluded node is dropped
        // from the small drill.
        nodes.push(dec("d-xyz"));
        nodes.push(dec("d-abc"));
        edges.push(refs(sm_hub, "d-xyz"));

        let g = Graph { nodes, edges };

        // --- OVER-BUDGET DRILL: BIG (b+2 members, capped to b) ---
        let big = cluster_detail(&g, BIG, &lens);
        assert_eq!(
            big.seed, BIG,
            "the drill echoes the drilled cluster key as its seed"
        );
        assert_eq!(big.depth, 0, "a cluster drill is not a hop-bounded walk");
        assert!(big.path.is_empty() && big.explain.is_none());
        assert_eq!(
            big.truncated,
            Some(b + 2),
            "an over-budget cluster reports its FULL member count as truncated"
        );
        assert_eq!(
            big.nodes.len(),
            b,
            "exactly CLUSTER_RENDER_BUDGET members render"
        );

        let kept: std::collections::BTreeSet<&str> =
            big.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(
            kept.contains(big_hub),
            "the highest-degree hub is kept even with the largest id (degree beats the id tie-break)"
        );
        for i in 0..=(b - 2) {
            assert!(
                kept.contains(spoke(i).as_str()),
                "the b-1 smallest-id spokes are kept"
            );
        }
        assert!(
            !kept.contains(spoke(b - 1).as_str()),
            "a largest-id spoke is dropped by the id tie-break"
        );
        assert!(
            !kept.contains(spoke(b).as_str()),
            "the largest-id spoke is dropped by the id tie-break"
        );

        for e in &big.edges {
            assert!(
                kept.contains(e.from.as_str()) && kept.contains(e.to.as_str()),
                "a returned edge {} -> {} references a budget-dropped member",
                e.from,
                e.to
            );
        }
        assert_eq!(
            big.edges.len(),
            b - 1,
            "one edge to each of the b-1 kept spokes; edges to dropped spokes are excluded"
        );
        // The DISPLAYED degree is the in-view (returned-edge) degree, NOT the b+1 intra-cluster degree.
        let hub_view = big.nodes.iter().find(|n| n.id == big_hub).unwrap();
        assert_eq!(
            hub_view.degree,
            b - 1,
            "the hub's DISPLAYED degree is its returned-edge (in-view) degree, not b+1"
        );
        assert!(hub_view.god, "a degree-{} hub is a god-node", b - 1);
        let spoke_view = big.nodes.iter().find(|n| n.id == spoke(0)).unwrap();
        assert_eq!(
            spoke_view.degree, 1,
            "a kept spoke has one returned edge (to the hub)"
        );
        assert!(!spoke_view.god);

        // --- UNDER-BUDGET DRILL: SMALL (7 members, whole) ---
        let small = cluster_detail(&g, SMALL, &lens);
        assert_eq!(
            small.truncated, None,
            "an at/under-budget cluster renders WHOLE - truncated omitted"
        );
        assert_eq!(small.nodes.len(), 7, "all 7 members render");
        let small_ids: std::collections::BTreeSet<&str> =
            small.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(
            !small_ids.contains("d-xyz"),
            "a purity-excluded node is not a drill member, even with a cross edge into this community"
        );
        for e in &small.edges {
            assert!(
                small_ids.contains(e.from.as_str()) && small_ids.contains(e.to.as_str()),
                "a SMALL drill edge crosses out of the community: {} -> {}",
                e.from,
                e.to
            );
        }
        assert!(
            !small
                .edges
                .iter()
                .any(|e| e.from == "src/small/lib.rs::a" && e.to == "src/small/lib.rs::b"),
            "a superseded (currently-invalid) intra-community edge is excluded"
        );
        let sm_hub_view = small.nodes.iter().find(|n| n.id == sm_hub).unwrap();
        assert_eq!(
            sm_hub_view.degree, 6,
            "the small hub's in-view degree counts only its intra-community edges (not the cross edge)"
        );
        assert!(
            sm_hub_view.god,
            "a degree-6 hub is a god-node (above the threshold of 5)"
        );

        // --- AT-THRESHOLD DRILL: EDGE (hub degree EXACTLY GOD_NODE_DEGREE_THRESHOLD) ---
        let edge = cluster_detail(&g, EDGE, &lens);
        let edge_hub_view = edge.nodes.iter().find(|n| n.id == edge_hub).unwrap();
        assert_eq!(
            edge_hub_view.degree, GOD_NODE_DEGREE_THRESHOLD,
            "the edge hub's in-view degree is exactly the god threshold"
        );
        assert!(
            !edge_hub_view.god,
            "a hub AT the threshold ({}) is NOT a god-node - the flag is strictly above",
            GOD_NODE_DEGREE_THRESHOLD
        );

        // --- PURITY: a dev-loop kind never becomes a bucket under Lens::Code (spec 63 c1, already
        // merged) - drilling its kind key yields nothing at all, not the two decision nodes. ---
        let decisions = cluster_detail(&g, KIND_DECISION, &lens);
        assert!(
            decisions.nodes.is_empty()
                && decisions.edges.is_empty()
                && decisions.truncated.is_none(),
            "a dev-loop kind carries no cluster under code-lens purity, so drilling its kind key \
             yields an empty drill: {decisions:?}"
        );

        // --- GRACEFUL: an unknown cluster key drills to an empty result, never a panic ---
        let empty = cluster_detail(&g, "no/such/community", &lens);
        assert!(empty.nodes.is_empty() && empty.edges.is_empty() && empty.truncated.is_none());
    }

    /// Spec 63 c3: under [`Lens::Files`] a drill shows the file's entities - its MEMBERS by spec
    /// 119's member rule ([`member_file`]) - exactly as a community or a concept drills to its
    /// members, with the same render budget, truncation and ordering: a bare placeholder whose leaf
    /// resolves to one of the file's definitions folds under the file for its coupling edges but is
    /// no member, so it never renders; a file over the budget keeps its highest intra-file degree
    /// members; an unknown key and an empty graph still drill to nothing.
    #[test]
    fn cluster_detail_under_files_lens_drills_a_file_to_its_member_entities() {
        use crate::test_support::{leaf_named_node, plain};
        let refs = |from: &str, to: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: REL_REFERENCES.into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        };
        let populated = Graph {
            nodes: vec![
                leaf_named_node("src/a.rs::foo"),
                leaf_named_node("src/a.rs::bar"),
                // A placeholder in b.rs's namespace whose leaf resolves to a.rs's `bar`.
                plain("src/b.rs::%bar", KIND_CODE_ENTITY),
                leaf_named_node("src/b.rs::baz"),
            ],
            edges: vec![
                refs("src/a.rs::foo", "src/a.rs::bar"),
                refs("src/b.rs::baz", "src/b.rs::%bar"),
            ],
        };

        let real = cluster_detail(&populated, "src/a.rs", &Lens::Files);
        assert_eq!(
            real.seed, "src/a.rs",
            "the drill echoes the drilled key as its seed"
        );
        assert_eq!(real.depth, 0);
        let ids: Vec<&str> = real.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            ["src/a.rs::bar", "src/a.rs::foo"],
            "a file drills to its named entities in id order, never the placeholder its leaf \
             resolves: {real:?}"
        );
        let edges: Vec<(&str, &str)> = (real.edges.iter())
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(edges, [("src/a.rs::foo", "src/a.rs::bar")], "{real:?}");
        assert_eq!(
            real.truncated, None,
            "a file under the budget renders whole"
        );

        // A file over the budget: a hub referencing every other member keeps itself and the
        // lowest-id members, and the drill states the file's full member count.
        let leaves: Vec<String> = (1..=CLUSTER_RENDER_BUDGET)
            .map(|i| format!("src/big.rs::m{i:03}"))
            .collect();
        let big = Graph {
            nodes: std::iter::once("src/big.rs::hub".to_string())
                .chain(leaves.iter().cloned())
                .map(|id| leaf_named_node(&id))
                .collect(),
            edges: leaves.iter().map(|l| refs("src/big.rs::hub", l)).collect(),
        };
        let capped = cluster_detail(&big, "src/big.rs", &Lens::Files);
        let kept: BTreeSet<&str> = capped.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(capped.truncated, Some(CLUSTER_RENDER_BUDGET + 1));
        assert_eq!(kept.len(), CLUSTER_RENDER_BUDGET);
        assert!(
            kept.contains("src/big.rs::hub"),
            "the hub ranks first: {kept:?}"
        );
        assert!(
            !kept.contains(leaves[CLUSTER_RENDER_BUDGET - 1].as_str()),
            "the highest-id leaf is the one the cap drops: {kept:?}"
        );
        assert_eq!(
            capped.edges.len(),
            CLUSTER_RENDER_BUDGET - 1,
            "no edge dangles"
        );

        // An unknown key over the same populated graph.
        let unknown = cluster_detail(&populated, "no/such/file.rs", &Lens::Files);
        assert!(
            unknown.nodes.is_empty() && unknown.edges.is_empty() && unknown.truncated.is_none()
        );

        // An empty graph.
        let empty_graph = Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
        };
        let none = cluster_detail(&empty_graph, "src/a.rs", &Lens::Files);
        assert!(none.nodes.is_empty() && none.edges.is_empty() && none.truncated.is_none());
    }

    /// The lenses report the tests the filter hides: a community or concept cluster carries its
    /// attached test count (`tests`), and the overview says how many attached tests it hides
    /// (`tests_hidden`): all of them under `exclude`, none once `include` or `only` draws them.
    /// Each row: the lens, whether the tests are drawn, the overview's hidden count and its
    /// clusters' test counts.
    #[test]
    fn lenses_report_the_hidden_test_count() {
        use rigger_domain::contextgraph::REL_TESTS;

        let node = |id: &str, kind: &str, tests: Option<&str>| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: tests
                .map(|n| ("tests".to_string(), n.to_string()))
                .into_iter()
                .chain([("name".to_string(), id.to_string())])
                .collect(),
        };
        let edge = |from: &str, to: &str, rel: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: rel.to_string().into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_INFERRED.into(),
        };
        let product = |drawn: bool| {
            let mut graph = Graph {
                nodes: vec![
                    node("src/a.rs::foo", KIND_CODE_ENTITY, None),
                    node("src/b.rs::bar", KIND_CODE_ENTITY, None),
                    node("community/1/0", KIND_COMMUNITY, Some("2")),
                    node("community/1/1", KIND_COMMUNITY, None),
                ],
                edges: vec![
                    edge("src/a.rs::foo", "community/1/0", REL_IN_COMMUNITY),
                    edge("src/b.rs::bar", "community/1/1", REL_IN_COMMUNITY),
                ],
            };
            if drawn {
                for t in ["tests/t.rs::t1", "tests/t.rs::t2"] {
                    graph.nodes.push(node(t, KIND_CODE_ENTITY, None));
                    graph.edges.push(edge(t, "community/1/0", REL_TESTS));
                }
            }
            graph
        };
        let code = Lens::Code {
            resolution: grain(DEFAULT_RESOLUTION),
        };
        // Three tests are hidden when none is drawn: the two attached to community 0 and one that
        // proves nothing grouped. The opened graph counts them; the drawn graph holds none.
        let cases = [
            ("exclude", false, "code", 3, vec![("community/1/0", 2)]),
            ("include", true, "code", 0, vec![("community/1/0", 2)]),
            ("exclude, files lens", false, "files", 3, vec![]),
            ("include, files lens", true, "files", 0, vec![]),
        ];
        for (name, drawn, lens_name, hidden, counted) in cases {
            let lens = match lens_name {
                "code" => &code,
                _ => &Lens::Files,
            };
            let graph = product(drawn);
            let response = route_hiding(
                "GET",
                &format!("/api/graph?lens={lens_name}"),
                &[],
                &graph,
                &Graph::default(),
                hidden,
                None,
                &[],
                &HashMap::new(),
                3,
                Release::unasked("run", "base"),
                &[],
                "",
            );
            let json: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
            let mut overview = clustered_overview(&graph, lens);
            overview.tests_hidden = hidden;
            let counts: Vec<(&str, usize)> = overview
                .clusters
                .iter()
                .filter(|c| c.tests > 0)
                .map(|c| (c.key.as_str(), c.tests))
                .collect();
            assert_eq!(overview.tests_hidden, hidden, "{name}: hidden count");
            assert_eq!(counts, counted, "{name}: cluster test counts");
            assert_eq!(
                json.get("tests_hidden").and_then(|v| v.as_u64()),
                (hidden > 0).then_some(hidden as u64),
                "{name}: the hidden count rides the body only when something is hidden"
            );
        }
    }

    /// Spec 53 c4 - the CODE LENS VIEW: with `lens=code` the SAME overview/drill folds bucket every
    /// CODE-ENTITY node carrying a live `IN_COMMUNITY` membership by its coupling COMMUNITY (a
    /// subsystem grouped ACROSS directory lines), sizing the community super-node by member count,
    /// colouring it by its dominant member kind, and labelling it with the community node's
    /// deterministic `label`; currently-valid coupling edges that cross two communities weight a
    /// symmetric cross-edge (an intra-community edge and the membership spokes to the excluded
    /// super-node add none); a community drills to exactly its member code entities; a resolution
    /// grain with NO derived assignments returns the documented empty state (never an error); and
    /// `Lens::Files` is byte-identical to the spec-42 directory/kind fold (no `label`, no
    /// `empty_state`). Spec 63 c1 (CODE-LENS PURITY, the subjects-only rule): a membership-less node,
    /// and any non-code-entity node, carries NO cluster here at all - not even its own kind bucket -
    /// so no storage-schema name is ever a cluster key or label under this lens. This test OWNS the
    /// lens plumbing; it does not own detection (c1 of spec 53), the grain/supersession (c2), or the
    /// fold recording (c3).
    #[test]
    fn code_lens_buckets_code_entities_by_community_excludes_other_kinds_and_reports_underived_grain(
    ) {
        // A real definition carries a `name` attr (the extraction fold's marker; spec 63 c3's files-
        // lens honesty gate below reads it to tell a real definition from a bare cross-file
        // placeholder).
        let ce = crate::test_support::leaf_named_node;
        let community = |id: &str, label: &str| Node {
            id: id.to_string(),
            kind: KIND_COMMUNITY.to_string(),
            attrs: BTreeMap::from([("label".to_string(), label.to_string())]),
        };
        let plain = |id: &str, kind: &str| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: BTreeMap::new(),
        };
        let edge = |from: &str, to: &str, rel: &str, tier: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: rel.to_string().into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: tier.to_string().into(),
        };

        // Two coupling communities, each a pair of code entities in DIFFERENT directories that call
        // each other (proving the grouping crosses directory lines - the whole point of the code
        // lens): community/1/0 = {foo, bar}, community/1/1 = {baz, qux}. Plus the two derived
        // KIND_COMMUNITY super-nodes (each with a deterministic label attr) and two membership-LESS
        // non-code-entity nodes (a decision and a design-doc) - spec 63 c1 excludes both from the
        // code lens entirely (no per-kind bucket); they still exercise the files lens below.
        let foo = "src/one/a.rs::foo";
        let bar = "src/two/b.rs::bar";
        let baz = "src/three/c.rs::baz";
        let qux = "src/four/d.rs::qux";
        let graph = Graph {
            nodes: vec![
                ce(foo),
                ce(bar),
                ce(baz),
                ce(qux),
                community("community/1/0", "foo"),
                community("community/1/1", "baz"),
                plain("d1", KIND_DECISION),
                plain("docs/x.md", KIND_DESIGN_DOC),
            ],
            edges: vec![
                // Live memberships at grain 1 (the fold's IN_COMMUNITY spokes).
                edge(foo, "community/1/0", REL_IN_COMMUNITY, TIER_INFERRED),
                edge(bar, "community/1/0", REL_IN_COMMUNITY, TIER_INFERRED),
                edge(baz, "community/1/1", REL_IN_COMMUNITY, TIER_INFERRED),
                edge(qux, "community/1/1", REL_IN_COMMUNITY, TIER_INFERRED),
                // Intra-community coupling (adds NO cross-community weight).
                edge(foo, bar, REL_CALLS, TIER_EXTRACTED),
                edge(baz, qux, REL_CALLS, TIER_EXTRACTED),
                // Cross-community coupling, twice -> one symmetric weight-2 cross edge.
                edge(foo, baz, REL_CALLS, TIER_EXTRACTED),
                edge(bar, qux, REL_CALLS, TIER_EXTRACTED),
            ],
        };

        // --- CODE LENS OVERVIEW at the default grain (resolution "1") ---
        let code = Lens::Code {
            resolution: grain(DEFAULT_RESOLUTION),
        };
        let overview = clustered_overview(&graph, &code);
        assert_eq!(
            overview.total, 8,
            "total carries every graph node, community super-nodes included"
        );
        assert_eq!(
            overview.empty_state, None,
            "a derived grain is not the empty state"
        );
        assert_eq!(
            overview.clusters,
            vec![
                // Each community super-node: sized by MEMBER count (2), coloured by dominant member
                // kind, labelled by its community node's deterministic `label`. The excluded
                // KIND_COMMUNITY node never inflates the count or the dominant kind.
                Cluster {
                    key: "community/1/0".to_string(),
                    count: 2,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: Some("foo".to_string()),
                    tests: 0,
                },
                Cluster {
                    key: "community/1/1".to_string(),
                    count: 2,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: Some("baz".to_string()),
                    tests: 0,
                },
                // NO cluster for the membership-less decision / design-doc nodes (spec 63 c1): the
                // code lens admits ONLY code-entity subjects, so they carry no bucket of any kind.
            ],
            "code lens buckets code entities by community (sized, dominant-kind, labelled) and excludes every non-code-entity / membership-less node entirely: {overview:?}"
        );
        assert_eq!(
            overview.edges,
            vec![ClusterEdge {
                from: "community/1/0".to_string(),
                to: "community/1/1".to_string(),
                weight: 2,
            }],
            "only cross-community coupling edges weight the super-edge; intra-community edges and the membership spokes to the excluded super-node add none"
        );

        // --- CODE LENS DRILL: a community drills to exactly its members (the excluded super-node is
        // not a member; the membership spokes are not intra-community edges) ---
        let drill = cluster_detail(&graph, "community/1/0", &code);
        assert_eq!(
            drill.seed, "community/1/0",
            "the drill echoes the community key"
        );
        assert_eq!(drill.truncated, None);
        let members: std::collections::BTreeSet<&str> =
            drill.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            members,
            [foo, bar].into_iter().collect(),
            "the community drills to exactly its member code entities: {drill:?}"
        );
        assert_eq!(
            drill.edges.len(),
            1,
            "only the intra-community coupling edge (foo->bar) renders; the membership spoke and the cross-community edge do not"
        );
        assert!(
            drill.edges.iter().all(|e| e.rel == REL_CALLS
                && members.contains(e.from.as_str())
                && members.contains(e.to.as_str())),
            "every drill edge is intra-community coupling: {drill:?}"
        );

        // --- UNDERIVED GRAIN: resolution "2" has no assignments -> the documented empty state ---
        let underived = clustered_overview(
            &graph,
            &Lens::Code {
                resolution: "2".to_string(),
            },
        );
        assert!(
            underived.clusters.is_empty() && underived.edges.is_empty(),
            "an underived grain folds no communities: {underived:?}"
        );
        assert_eq!(
            underived.empty_state.as_deref(),
            Some(CODE_LENS_UNDERIVED),
            "an underived grain carries the documented empty-state message, never an error"
        );

        // --- LENS=FILES is a DIFFERENT, purity-gated fold (spec 63 c3, not this criterion's own):
        // only code entities fold, each by its OWN FILE; the community super-nodes, the decision, and
        // the design-doc carry no cluster at all here ---
        let files = clustered_overview(&graph, &Lens::Files);
        assert_eq!(files.total, 8);
        assert_eq!(files.empty_state, None, "files lens carries no empty state");
        assert!(
            files.clusters.iter().all(|c| c.label.is_none()),
            "the files fold attaches no community label"
        );
        let file_keys: Vec<&str> = files.clusters.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(
            file_keys,
            vec![
                "src/four/d.rs",
                "src/one/a.rs",
                "src/three/c.rs",
                "src/two/b.rs",
            ],
            "the files lens folds each code entity by its own file; the community super-nodes, the \
             decision, and the design-doc carry no cluster at all (spec 63 c3 purity, not this \
             criterion's own): {files:?}"
        );

        // The lens-selector parser: `lens=code` (default grain when resolution absent), an explicit
        // grain, and any other/absent lens value -> the byte-identical Files default.
        assert_eq!(
            Lens::from_query(Some("code"), None),
            Lens::Code {
                resolution: grain(DEFAULT_RESOLUTION)
            }
        );
        assert_eq!(
            Lens::from_query(Some("code"), Some("1.5")),
            Lens::Code {
                resolution: "1.5".to_string()
            }
        );
        assert_eq!(Lens::from_query(None, None), Lens::Files);
        assert_eq!(Lens::from_query(Some("files"), None), Lens::Files);
        assert_eq!(Lens::from_query(Some("bogus"), Some("9")), Lens::Files);
    }

    /// The CONCEPTS LENS VIEW (spec 54 c3, amended by spec 63 c4): `lens=concepts` buckets every
    /// `REALIZES`-carrying node by its intent CONCEPT through the SAME overview/drill folds - the idea
    /// the docs and code realize, grouped across directory lines. A node realizing MORE THAN ONE
    /// concept folds under its PRIMARY (the largest concept by member count, ties by
    /// lexicographically-smallest id) and is flagged `shared` - counted once, never silently
    /// duplicated; the `KIND_CONCEPT` super-node is a bucket, not a member, so it is excluded; an
    /// underived grain carries the documented empty state; and the files lens stays byte-identical.
    /// Spec 63 CRITERION 4 (CONCEPTS-LENS PURITY): a membership-less node carries NO bucket at all
    /// here, regardless of its own kind - the concepts lens admits exactly one subject taxonomy, never
    /// a per-kind bucket, at any zoom (mirroring criterion 1's identical fix for the code lens). This is
    /// the criterion-4 fold behaviour driven inside-out.
    #[test]
    fn concepts_lens_buckets_members_by_concept_excludes_membershipless_nodes_and_reports_underived_grain(
    ) {
        // A real definition carries a `name` attr (the extraction fold's marker; spec 63 c3's files-
        // lens honesty gate reads it to tell a real definition from a bare placeholder).
        let ce = crate::test_support::leaf_named_node;
        let doc = |id: &str| Node {
            id: id.to_string(),
            kind: KIND_DESIGN_DOC.to_string(),
            attrs: BTreeMap::new(),
        };
        let concept = |id: &str, label: &str| Node {
            id: id.to_string(),
            kind: KIND_CONCEPT.to_string(),
            attrs: BTreeMap::from([("label".to_string(), label.to_string())]),
        };
        let plain = |id: &str, kind: &str| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: BTreeMap::new(),
        };
        let edge = |from: &str, to: &str, rel: &str, tier: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: rel.to_string().into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: tier.to_string().into(),
        };

        // Two derived concepts, each grouping a DOC with the CODE it governs across directory lines
        // (the whole point of the lens): concept/1/0 "the graph" = {docs/kg.md, graph::build,
        // store::append} (size 3, the LARGER); concept/1/1 "the review" = {docs/review.md, graph::build}
        // (size 2, the SMALLER). `graph::build` REALIZES BOTH - a SHARED member whose PRIMARY is the
        // larger concept/1/0 (by size, not the tie-break). Plus the two KIND_CONCEPT super-nodes (each
        // labelled) and TWO membership-less nodes (an unattached code entity + a decision) that spec 63
        // c4 EXCLUDES entirely - no per-type bucket, so neither ever renders as a node. One cross-concept
        // doc reference weights the super-edge; one intra-concept GOVERNS edge adds none.
        let kg = "docs/kg.md";
        let review = "docs/review.md";
        let build = "src/graph/index.rs::build";
        let append = "src/store/log.rs::append";
        let helper = "src/util/misc.rs::helper";
        let graph = Graph {
            nodes: vec![
                doc(kg),
                doc(review),
                ce(build),
                ce(append),
                ce(helper),
                concept("concept/1/0", "the graph"),
                concept("concept/1/1", "the review"),
                plain("d1", KIND_DECISION),
            ],
            edges: vec![
                // Live REALIZES memberships at grain 1 (member --REALIZES--> concept).
                edge(kg, "concept/1/0", REL_REALIZES, TIER_INFERRED),
                edge(build, "concept/1/0", REL_REALIZES, TIER_INFERRED),
                edge(append, "concept/1/0", REL_REALIZES, TIER_INFERRED),
                edge(review, "concept/1/1", REL_REALIZES, TIER_INFERRED),
                // The SHARED member: build also realizes the smaller concept/1/1.
                edge(build, "concept/1/1", REL_REALIZES, TIER_INFERRED),
                // One CROSS-concept doc reference (kg in c0, review in c1) -> one weight-1 super-edge.
                edge(kg, review, REL_REFERENCES, TIER_INFERRED),
                // One INTRA-concept edge (kg and append both in c0) -> adds NO cross weight.
                edge(kg, append, REL_GOVERNS, TIER_INFERRED),
            ],
        };

        let concepts = Lens::Concepts {
            resolution: grain(DEFAULT_RESOLUTION),
        };

        // --- OVERVIEW: buckets by concept, shared member counted ONCE under its primary ---
        let overview = clustered_overview(&graph, &concepts);
        assert_eq!(
            overview.total, 8,
            "total carries every graph node, the excluded concept super-nodes included"
        );
        assert_eq!(
            overview.empty_state, None,
            "a derived grain is not the empty state"
        );
        assert_eq!(
            overview.clusters,
            vec![
                // concept/1/0 (the larger): {kg.md, build, append} = 3 members, dominant kind
                // code-entity (build + append), labelled by the concept node's label.
                Cluster {
                    key: "concept/1/0".to_string(),
                    count: 3,
                    kind: KIND_CODE_ENTITY.to_string(),
                    label: Some("the graph".to_string()),
                    tests: 0,
                },
                // concept/1/1 (the smaller): the SHARED build folds under its primary c0, so c1 counts
                // ONLY its sole non-shared member docs/review.md.
                Cluster {
                    key: "concept/1/1".to_string(),
                    count: 1,
                    kind: KIND_DESIGN_DOC.to_string(),
                    label: Some("the review".to_string()),
                    tests: 0,
                },
                // NO cluster for the membership-less code entity / decision (spec 63 c4): the concepts
                // lens admits ONLY concept members, so they carry no bucket of any kind.
            ],
            "concepts lens folds members by concept (primary bucket, shared counted once) and excludes every membership-less node entirely, at any kind: {overview:?}"
        );
        assert!(
            overview
                .clusters
                .iter()
                .all(|c| c.key != KIND_CODE_ENTITY && c.key != KIND_DECISION),
            "no storage-schema-name (code-entity / decision) ever appears as a cluster key: {overview:?}"
        );
        assert!(
            cluster_detail(&graph, KIND_CODE_ENTITY, &concepts).nodes.is_empty(),
            "the code-entity kind key no longer drills to the unattached helper - no per-type bucket \
             exists under the concepts lens"
        );
        assert!(
            cluster_detail(&graph, KIND_DECISION, &concepts).nodes.is_empty(),
            "the decision kind key no longer drills to the membership-less d1 - no per-type bucket \
             exists under the concepts lens"
        );
        assert_eq!(
            overview.edges,
            vec![ClusterEdge {
                from: "concept/1/0".to_string(),
                to: "concept/1/1".to_string(),
                weight: 1,
            }],
            "only the cross-concept doc reference weights the super-edge; the intra-concept edge and the REALIZES spokes to the excluded super-node add none: {overview:?}"
        );

        // --- DRILL c0: exactly its primary members, the SHARED member flagged ---
        let drill0 = cluster_detail(&graph, "concept/1/0", &concepts);
        assert_eq!(
            drill0.seed, "concept/1/0",
            "the drill echoes the concept key"
        );
        let members0: BTreeMap<&str, bool> = drill0
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.shared))
            .collect();
        assert_eq!(
            members0,
            BTreeMap::from([(kg, false), (build, true), (append, false)]),
            "concept/1/0 drills to exactly {{kg, build, append}}; the multi-concept build carries shared=true, the single-concept members shared=false: {drill0:?}"
        );
        assert_eq!(
            drill0.edges.len(),
            1,
            "only the intra-concept kg->append edge renders; the REALIZES spokes and the cross-concept reference do not: {drill0:?}"
        );

        // --- DRILL c1: the shared build appears ONCE (under its primary c0), never here ---
        let drill1 = cluster_detail(&graph, "concept/1/1", &concepts);
        let members1: BTreeSet<&str> = drill1.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            members1,
            [review].into_iter().collect::<BTreeSet<&str>>(),
            "concept/1/1 drills to ONLY its non-shared member docs/review.md; the shared build appears once, under its primary c0: {drill1:?}"
        );
        assert!(
            drill1.nodes.iter().all(|n| !n.shared),
            "review realizes only one concept, so it is not shared: {drill1:?}"
        );

        // --- UNDERIVED grain: resolution 2 has no assignments -> the documented empty state ---
        let underived = clustered_overview(
            &graph,
            &Lens::Concepts {
                resolution: "2".to_string(),
            },
        );
        assert!(
            underived.clusters.is_empty() && underived.edges.is_empty(),
            "an underived concepts grain folds no concepts: {underived:?}"
        );
        assert_eq!(
            underived.total, 8,
            "the empty state still reports the whole graph size"
        );
        assert_eq!(
            underived.empty_state.as_deref(),
            Some(CONCEPTS_LENS_UNDERIVED),
            "an underived concepts grain carries the documented empty-state message, never an error"
        );

        // --- FILES lens is a DIFFERENT, purity-gated fold (spec 63 c3, not this criterion's own):
        // only code entities fold, each by its OWN FILE; the concept super-nodes, the decision, and
        // the design-docs carry no cluster at all here ---
        let files = clustered_overview(&graph, &Lens::Files);
        assert_eq!(files.total, 8);
        assert_eq!(files.empty_state, None, "files lens carries no empty state");
        assert!(
            files.clusters.iter().all(|c| c.label.is_none()),
            "the files fold attaches no concept label: {files:?}"
        );
        assert!(
            files.clusters.iter().any(|c| c.key == "src/graph/index.rs"),
            "under the files lens graph::build folds by its own FILE src/graph/index.rs, never its \
             directory and never a concept bucket: {files:?}"
        );
        assert!(
            !files.clusters.iter().any(|c| c.key.starts_with("concept/")
                || c.key == KIND_DECISION
                || c.key == "docs"),
            "the concept super-nodes, the decision, and the design-docs carry no cluster at all \
             under files-lens purity: {files:?}"
        );

        // --- THE PUBLIC SELECTOR: lens=concepts is a total, infallible parse ---
        assert_eq!(
            Lens::from_query(Some("concepts"), None),
            Lens::Concepts {
                resolution: grain(DEFAULT_RESOLUTION)
            },
            "lens=concepts with no resolution selects the default concept grain"
        );
        assert_eq!(
            Lens::from_query(Some("concepts"), Some("")),
            Lens::Concepts {
                resolution: grain(DEFAULT_RESOLUTION)
            },
            "an empty resolution still defaults to the default concept grain"
        );
        assert_eq!(
            Lens::from_query(Some("concepts"), Some("1.5")),
            Lens::Concepts {
                resolution: "1.5".to_string()
            },
            "an explicit resolution grain is honoured verbatim"
        );
    }

    /// A small tier-tagged fixture graph: a chain seed `a` -[extracted]- `b` -[inferred]- `c`
    /// -[ambiguous]- `d`, so a depth-2 walk from `a` reaches {a,b,c} (never the depth-3 `d`) and the
    /// reachable edges carry two distinct tiers. `a` is a unit node; `b` a decision (its label is its
    /// summary); the rest are bare. Used by the `/api/graph` route + `neighborhood` tests.
    fn tiered_chain_graph() -> Graph {
        use crate::test_support::{edge, summarized_node as node};
        Graph {
            nodes: vec![
                node("a", KIND_UNIT, ""),
                node("b", KIND_DECISION, "the b decision"),
                node("c", "code-entity", ""),
                node("d", "file", ""),
            ],
            edges: vec![
                // `b -> a` deliberately points AT the seed, so reaching `b` from `a` proves the walk
                // follows edges in EITHER direction (not just outgoing).
                edge("b", "a", REL_DECIDED, TIER_EXTRACTED),
                edge("b", "c", REL_REFERENCES, TIER_INFERRED),
                edge("c", "d", REL_REFERENCES, TIER_AMBIGUOUS),
            ],
        }
    }

    #[test]
    fn the_graph_route_returns_a_tier_tagged_seeded_neighborhood_as_json() {
        let graph = tiered_chain_graph();
        let r = route(
            "GET",
            "/api/graph?seed=a&depth=2",
            &[],
            &graph,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200, "the KG route answers 200");
        assert_eq!(r.content_type, "application/json", "self-contained JSON");
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();

        // The seeded neighborhood reaches {a,b,c} at depth 2 - never the depth-3 `d`.
        let ids: std::collections::BTreeSet<&str> = body["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["a", "b", "c"].into_iter().collect(),
            "depth-2 neighborhood of `a` is {{a,b,c}}, bounded before the depth-3 `d`: {body}"
        );

        // Every node carries its own label (a decision node's label is its summary; a bare node's is
        // its id) and kind, so the panel renders it without re-deriving.
        let b = body["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "b")
            .unwrap();
        assert_eq!(
            b["label"], "the b decision",
            "a node's label is its summary"
        );
        assert_eq!(b["kind"], KIND_DECISION);

        // Edges are TIER-TAGGED and only the ones with BOTH endpoints in the neighborhood are
        // returned (b-a extracted, b-c inferred; the c-d ambiguous edge to the out-of-range `d` is
        // excluded).
        let edges = body["edges"].as_array().unwrap();
        assert_eq!(edges.len(), 2, "only in-neighborhood edges: {body}");
        let tiers: std::collections::BTreeSet<&str> =
            edges.iter().map(|e| e["tier"].as_str().unwrap()).collect();
        assert_eq!(
            tiers,
            [TIER_EXTRACTED, TIER_INFERRED].into_iter().collect(),
            "each returned edge is tagged with its confidence tier: {body}"
        );
        assert!(
            edges
                .iter()
                .all(|e| e["from"].is_string() && e["to"].is_string() && e["rel"].is_string()),
            "each edge carries from/to/rel: {body}"
        );
        assert_eq!(body["seed"], "a", "the neighborhood echoes its seed");
    }

    /// Each view that draws nodes - the seeded neighborhood, the cluster drill, the call walk with
    /// its referenced-not-called sidecar, a re-projection's unresolved and shared members, and a
    /// card's subject, file and member chips - names the drawn nodes that are test code in its
    /// `test_nodes`, from the `test` attribute of the graph nodes its answer read, and omits it
    /// when none is: a test node the answer read and does not draw is never named. Each row: the
    /// view, its body, and the ids it names.
    #[test]
    fn each_drawn_view_names_its_test_nodes() {
        use crate::contextgraph::{CallGraph, CallNode};
        use crate::test_support::{calls_edge, edge, node_with_attrs};
        let product = node_with_attrs("src/a.rs::f", KIND_CODE_ENTITY, &[("name", "f")]);
        let test = node_with_attrs(
            "src/a.rs::tests::checks",
            KIND_CODE_ENTITY,
            &[("name", "checks"), ("test", "true")],
        );
        let test_file = node_with_attrs("tests/it.rs", KIND_FILE, &[("test", "true")]);
        let graph = Graph {
            nodes: vec![product.clone(), test.clone()],
            edges: vec![edge(&test.id, &product.id, REL_CALLS, TIER_EXTRACTED)],
        };
        let routed = |graph: &Graph, target: &str| {
            let r = route(
                "GET",
                target,
                &[],
                graph,
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            String::from_utf8(r.body).unwrap()
        };
        let walk = CallGraph {
            nodes: [(&product, 0), (&test, 1)]
                .map(|(n, layer)| CallNode {
                    node: n.clone(),
                    layer,
                    frontier: None,
                })
                .to_vec(),
            edges: vec![calls_edge(&test.id, &product.id, false)],
            referenced_not_called: vec![test_file.clone()],
        };
        let walked = |target: &str| {
            let provider =
                |_: Option<&str>, _: &[String], _: Direction, _: i64, _: &str, _: Tests| {
                    walk.clone()
                };
            let r = calls_route(None, target, &provider).expect("a call view");
            String::from_utf8(r.body).unwrap()
        };
        let named = |ids: &[&str]| Some(ids.iter().map(|id| id.to_string()).collect::<Vec<_>>());
        // The member views' graph: src/a.rs holds the product f and the test checks, both realizing
        // concept/1/0 and the test also concept/1/1 (a shared member); a bare test placeholder no
        // definition resolves; and a test entity in a test file.
        let probe = node_with_attrs("src/b.rs::probe", KIND_CODE_ENTITY, &[("test", "true")]);
        let case = node_with_attrs(
            "tests/it.rs::case",
            KIND_CODE_ENTITY,
            &[("name", "case"), ("test", "true")],
        );
        let concept = |id: &str| node_with_attrs(id, KIND_CONCEPT, &[("label", id)]);
        let members = Graph {
            nodes: vec![
                product.clone(),
                test.clone(),
                node_with_attrs("src/a.rs", KIND_FILE, &[]),
                probe.clone(),
                test_file.clone(),
                case.clone(),
                concept("concept/1/0"),
                concept("concept/1/1"),
            ],
            edges: vec![
                edge(&product.id, "concept/1/0", REL_REALIZES, TIER_INFERRED),
                edge(&test.id, "concept/1/0", REL_REALIZES, TIER_INFERRED),
                edge(&test.id, "concept/1/1", REL_REALIZES, TIER_INFERRED),
            ],
        };
        let rows = [
            (
                "the seeded neighborhood",
                routed(&graph, "/api/graph?seed=src%2Fa.rs%3A%3Af&depth=1"),
                named(&[&test.id]),
            ),
            (
                "the cluster drill",
                routed(&graph, "/api/graph?cluster=src%2Fa.rs"),
                named(&[&test.id]),
            ),
            (
                "the call walk and its sidecar",
                walked("/api/graph?view=calls&dir=up&seed=src%2Fa.rs%3A%3Af"),
                named(&[&test.id, &test_file.id]),
            ),
            (
                "a neighborhood with no test",
                routed(&tiered_chain_graph(), "/api/graph?seed=a&depth=2"),
                None,
            ),
            (
                "a neighborhood whose answer read test nodes it does not draw",
                routed(&members, "/api/graph?seed=src%2Fa.rs%3A%3Af&depth=1"),
                None,
            ),
            (
                "a files re-projection's unresolved member",
                routed(&members, "/api/graph?seed=src%2Fb.rs%3A%3Aprobe&lens=files"),
                named(&[&probe.id]),
            ),
            (
                "a concepts re-projection's shared member",
                routed(&members, "/api/graph?seed=concept%2F1%2F0&lens=concepts"),
                named(&[&test.id]),
            ),
            (
                "a file card's top entities",
                routed(&members, "/api/graph?card=src%2Fa.rs"),
                named(&[&test.id]),
            ),
            (
                "a concept card's top evidence",
                routed(&members, "/api/graph?card=concept%2F1%2F0"),
                named(&[&test.id]),
            ),
            (
                "a test entity's card and its test file",
                routed(&members, "/api/graph?card=tests%2Fit.rs%3A%3Acase"),
                named(&[&test_file.id, &case.id]),
            ),
            (
                "a product entity's card",
                routed(&members, "/api/graph?card=src%2Fa.rs%3A%3Af"),
                None,
            ),
        ];
        for (view, body, names) in rows {
            let v: serde_json::Value = serde_json::from_str(&body).unwrap();
            let got = v.get("test_nodes").map(|ids| {
                (ids.as_array().unwrap().iter())
                    .map(|id| id.as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            });
            assert_eq!(got, names, "{view}: {body}");
        }
    }

    #[test]
    fn the_graph_route_percent_decodes_the_seed_so_select_to_seed_reaches_ids_with_special_chars() {
        // A rationale / code-entity id carries `#` and `::` and `/`, which the client
        // `encodeURIComponent`s before putting on `?seed=`. The route must decode it back to the
        // EXACT node id, or select-to-seed on such a node would seed nothing.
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
        let r = route(
            "GET",
            "/api/graph?seed=src%2Fconductor.rs%23L19930&depth=1",
            &[],
            &graph,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            body["seed"], raw_id,
            "the route percent-decodes the seed back to the exact node id: {body}"
        );
        let ids: std::collections::BTreeSet<&str> = body["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert!(
            ids.contains(raw_id) && ids.contains("src/conductor.rs"),
            "the decoded seed reaches its own node and neighbor: {body}"
        );
    }

    #[test]
    fn the_graph_route_degrades_gracefully_for_an_unknown_seed_and_an_empty_graph() {
        // Spec 30 global constraint: with the KG feature off / an empty graph (or a seed that is not
        // a node), the panel degrades to an empty neighborhood - never an error.
        for (label, graph) in [
            ("empty graph", Graph::default()),
            ("populated graph, unknown seed", tiered_chain_graph()),
        ] {
            let r = route(
                "GET",
                "/api/graph?seed=does-not-exist",
                &[],
                &graph,
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            assert_eq!(r.status, 200, "{label}: never a 500/404");
            assert_eq!(r.content_type, "application/json", "{label}");
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            assert!(
                body["nodes"].as_array().unwrap().is_empty(),
                "{label}: an unknown seed yields no nodes: {body}"
            );
            assert!(
                body["edges"].as_array().unwrap().is_empty(),
                "{label}: an unknown seed yields no edges: {body}"
            );
        }
    }

    #[test]
    fn the_graph_route_is_read_only_a_non_get_is_405() {
        // The KG route inherits the dash's structural read-only guarantee: only GET is answered.
        for method in ["POST", "PUT", "DELETE", "PATCH"] {
            let r = route(
                method,
                "/api/graph?seed=a",
                &[],
                &tiered_chain_graph(),
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            assert_eq!(
                r.status, 405,
                "{method} /api/graph must be rejected read-only"
            );
        }
    }

    /// The `/api/graph` route is ONE endpoint with THREE views selected by parameter (spec 42 c4):
    /// `cluster=<key>` returns the cluster DRILL, an empty `seed` with no `cluster` returns the
    /// clustered OVERVIEW (the new default KG view), and a non-empty `seed` returns the spec-30 SEEDED
    /// neighborhood unchanged. This test OWNS the route dispatch; it does NOT re-prove the projections
    /// (c1-c3 own the fold / overview / drill) - it proves each parameter combination reaches the
    /// RIGHT projection and serves its shape as JSON.
    #[test]
    fn the_graph_route_dispatches_cluster_overview_and_seed_by_parameter() {
        // Two distinct file directories (`src/a`, `src/b`) fold to two file clusters and a bare
        // `decision` node folds by KIND, so the three views are visibly different: the overview
        // reports all three clusters, the drill returns one cluster's members, and the seed walks
        // one node's neighborhood.
        let graph = crate::test_support::two_module_graph();
        let call = |target: &str| {
            let r = route(
                "GET",
                target,
                &[],
                &graph,
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            assert_eq!(r.status, 200, "{target} answers 200");
            assert_eq!(r.content_type, "application/json", "{target} is JSON");
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            body
        };

        // VIEW 1 - DRILL: `cluster=<key>` returns `cluster_detail(key)` (a Neighborhood echoing the
        // drilled cluster key as its seed). The key `src/a/mod.rs` carries `/`, so the client
        // `encodeURIComponent`s it and the route percent-decodes it back, exactly like a seed id.
        // Under the default `Lens::Files` (no `lens=` param) a file drills to its entities (spec 63
        // c3): `foo` and `bar`, with the reference between them.
        let drill = call("/api/graph?cluster=src%2Fa%2Fmod.rs");
        assert_eq!(
            drill["seed"], "src/a/mod.rs",
            "a cluster drill echoes the decoded cluster key as its seed: {drill}"
        );
        assert!(
            drill["clusters"].is_null(),
            "a drill is a neighborhood, not an overview (no clusters key): {drill}"
        );
        let ids: Vec<&str> = (drill["nodes"].as_array().unwrap().iter())
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["src/a/mod.rs::bar", "src/a/mod.rs::foo"],
            "under the default files lens a file drills to its entities (spec 63 c3): {drill}"
        );
        assert_eq!(
            drill["edges"].as_array().unwrap().len(),
            1,
            "the drill carries the one reference between the file's entities: {drill}"
        );

        // VIEW 2 - OVERVIEW: an empty `seed` with no `cluster` returns `clustered_overview` (the
        // default KG view) - the whole-graph fold, NOT a neighborhood. Both the no-argument request
        // and an explicit empty `seed=` select it. Under the default `Lens::Files`, only code entities
        // fold, each by its OWN FILE: `foo`/`bar` share the file `src/a/mod.rs` and merge into one
        // cluster; the decision carries no cluster at all (spec 63 c3 purity).
        for target in ["/api/graph", "/api/graph?seed="] {
            let overview = call(target);
            assert_eq!(
                overview["total"], 4,
                "{target}: the overview reports the full node total: {overview}"
            );
            assert!(
                overview["nodes"].is_null(),
                "{target}: the overview is not a neighborhood (no nodes key): {overview}"
            );
            let keys: std::collections::BTreeSet<&str> = overview["clusters"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["key"].as_str().unwrap())
                .collect();
            assert_eq!(
                keys,
                ["src/a/mod.rs", "src/b/mod.rs"].into_iter().collect(),
                "{target}: the overview folds each code entity by its own file; the decision carries \
                 no cluster: {overview}"
            );
        }

        // VIEW 3 - SEED: a non-empty `seed` returns the spec-30 seeded neighborhood UNCHANGED - the
        // depth-1 walk from `d1` reaches `d1` and its only neighbor `foo`, the seed is echoed, and no
        // `clusters`/`truncated` key rides along (the spec-30 shape is untouched).
        let seeded = call("/api/graph?seed=d1&depth=1");
        assert_eq!(
            seeded["seed"], "d1",
            "a non-empty seed echoes that seed: {seeded}"
        );
        assert_eq!(
            seeded["depth"], 1,
            "the seeded walk echoes its depth: {seeded}"
        );
        assert!(
            seeded["clusters"].is_null() && seeded["truncated"].is_null(),
            "the seeded neighborhood carries no overview/drill keys: {seeded}"
        );
        let seeded_ids: std::collections::BTreeSet<&str> = seeded["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            seeded_ids,
            ["d1", "src/a/mod.rs::foo"].into_iter().collect(),
            "the depth-1 neighborhood of d1 is {{d1, foo}}: {seeded}"
        );
    }

    /// GRACEFUL DEGRADATION (spec 42 c6): the overview route over an EMPTY graph returns a
    /// well-formed empty overview - zero clusters, zero cross-cluster edges, zero total - as a
    /// `200` JSON response, NOT an error, so the KG panel renders its "empty graph" message
    /// instead of throwing. This is the KG-feature-off / absent-graph.db case AT THE ROUTE
    /// boundary: the serving command builds the context graph best-effort, so an absent or
    /// unreadable graph arrives here as [`Graph::default`] (an empty graph). Both entry points
    /// to the overview - the no-argument default view and an explicit empty `seed=` - must
    /// degrade to the same well-formed empty overview, and (being un-feature-gated) this test
    /// runs and passes in BOTH feature lanes. This test OWNS the empty / degraded path; it does
    /// NOT re-prove the populated overview aggregation (c2 owns that) or the route's populated
    /// dispatch (c4 owns that).
    #[test]
    fn the_overview_route_degrades_gracefully_on_an_empty_graph() {
        let empty = Graph::default();
        // The two entry points to the DEFAULT overview view - a bare request and an explicit
        // empty `seed=` - are what the panel loads on open; each must degrade, never error.
        for target in ["/api/graph", "/api/graph?seed="] {
            let r = route(
                "GET",
                target,
                &[],
                &empty,
                &[],
                &HashMap::new(),
                3,
                "rigger-run",
                "origin/main",
                &[],
            );
            // A well-formed response, never the 500 projection-error path: the panel gets JSON.
            assert_eq!(
                r.status, 200,
                "{target}: an empty graph answers 200, not an error status"
            );
            assert_eq!(
                r.content_type, "application/json",
                "{target}: the empty overview is served as JSON"
            );
            let body: serde_json::Value = serde_json::from_slice(&r.body)
                .expect("the empty overview body is well-formed JSON");
            // A well-formed empty OVERVIEW (not a neighborhood): the overview carries no `nodes`
            // key, reports zero `total`, and folds into zero clusters and zero edges - exactly the
            // shape the panel keys its empty-graph message off.
            assert!(
                body["nodes"].is_null(),
                "{target}: the empty view is an overview, not a neighborhood (no `nodes`): {body}"
            );
            assert_eq!(
                body["total"], 0,
                "{target}: an empty graph reports zero total nodes: {body}"
            );
            let clusters = body["clusters"]
                .as_array()
                .expect("the overview carries a `clusters` array");
            assert!(
                clusters.is_empty(),
                "{target}: an empty graph folds into ZERO clusters: {body}"
            );
            let edges = body["edges"]
                .as_array()
                .expect("the overview carries an `edges` array");
            assert!(
                edges.is_empty(),
                "{target}: an empty graph has ZERO cross-cluster edges: {body}"
            );
        }
    }

    #[test]
    fn neighborhood_bounds_by_depth_follows_both_directions_and_skips_invalidated_edges() {
        let graph = tiered_chain_graph();

        // Depth 1 from `a` reaches only its immediate neighbor `b` (via the `b -> a` edge - proving
        // the walk follows an edge that points AT the seed, not just outgoing ones).
        let n1 = neighborhood(&graph, "a", 1);
        let ids1: std::collections::BTreeSet<&str> =
            n1.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids1,
            ["a", "b"].into_iter().collect(),
            "depth 1 from `a` is {{a,b}} (both-direction: reached `b` across `b -> a`)"
        );

        // Depth 3 reaches the whole chain {a,b,c,d}; depth 2 stops at {a,b,c}. The depth argument
        // bounds the hop count exactly.
        let ids3: std::collections::BTreeSet<String> = neighborhood(&graph, "a", 3)
            .nodes
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert_eq!(
            ids3,
            ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect(),
            "depth 3 reaches the full chain"
        );

        // An INVALIDATED (superseded) edge is not currently valid, so it does not carry the walk and
        // is never returned. Invalidate `b -> c`: now `c` (and `d`) are unreachable from `a`.
        let mut g2 = tiered_chain_graph();
        for e in &mut g2.edges {
            if e.from == "b" && e.to == "c" {
                e.valid_to = Some(42);
            }
        }
        let n2 = neighborhood(&g2, "a", 3);
        let ids2: std::collections::BTreeSet<&str> =
            n2.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids2,
            ["a", "b"].into_iter().collect(),
            "an invalidated edge does not carry the walk"
        );
        // The only surviving edge is `b -> a`; the invalidated `b -> c` (and the now-unreachable
        // `c -> d`) are never returned.
        assert_eq!(
            n2.edges.len(),
            1,
            "only the currently-valid in-set edge remains"
        );
        assert!(
            n2.edges.iter().all(|e| e.to != "c" && e.from != "c"),
            "no invalidated / out-of-neighborhood edge is returned"
        );
    }

    #[test]
    fn neighborhood_flags_god_nodes_by_degree_within_the_returned_neighborhood() {
        // A hub wired to one MORE than the threshold's worth of spokes: its in-neighborhood degree
        // is `threshold + 1`, strictly ABOVE the threshold, so it is a god-node (a high-degree hub).
        let hub_spokes = GOD_NODE_DEGREE_THRESHOLD + 1;
        let g = star_graph("hub", hub_spokes);
        let n = neighborhood(&g, "hub", 1);

        let hub = n.nodes.iter().find(|n| n.id == "hub").unwrap();
        assert_eq!(
            hub.degree, hub_spokes,
            "the hub's degree is its edge count WITHIN the returned neighborhood"
        );
        assert!(
            hub.god,
            "a node whose in-neighborhood degree ({}) is ABOVE the threshold ({}) is a god-node",
            hub.degree, GOD_NODE_DEGREE_THRESHOLD
        );

        // A spoke has a single incident edge (to the hub): degree 1, never a god-node.
        let spoke = n.nodes.iter().find(|n| n.id == "hub-s0").unwrap();
        assert_eq!(spoke.degree, 1, "a leaf spoke has degree 1");
        assert!(!spoke.god, "a degree-1 leaf is not a god-node");

        // The boundary is STRICT ("degree above a threshold"): a hub wired to EXACTLY the threshold
        // is NOT flagged. This pins `> threshold`, not `>= threshold`.
        let edge_g = star_graph("edge", GOD_NODE_DEGREE_THRESHOLD);
        let edge_n = neighborhood(&edge_g, "edge", 1);
        let edge_hub = edge_n.nodes.iter().find(|n| n.id == "edge").unwrap();
        assert_eq!(edge_hub.degree, GOD_NODE_DEGREE_THRESHOLD);
        assert!(
            !edge_hub.god,
            "a node AT the threshold is not a god-node - the flag is strictly above"
        );
    }

    #[test]
    fn path_is_the_shortest_route_between_two_selected_nodes_over_currently_valid_edges() {
        // Two routes from `a` to `d`: the long chain a -> b -> c -> d (3 hops) and the short detour
        // a -> e ... d -> e (2 hops, the `d -> e` edge traversed BACKWARD). BFS returns the SHORTER
        // route, proving it is a shortest-path search that follows edges in EITHER direction.
        let edge = |from: &str, to: &str| Edge {
            from: from.to_string(),
            to: to.to_string(),
            rel: REL_REFERENCES.into(),
            valid_from: 0,
            valid_to: None,
            source: 0,
            tier: TIER_EXTRACTED.into(),
        };
        let node = |id: &str| Node {
            id: id.to_string(),
            kind: KIND_UNIT.to_string(),
            attrs: BTreeMap::new(),
        };
        let mut g = Graph {
            nodes: vec![
                node("a"),
                node("b"),
                node("c"),
                node("d"),
                node("e"),
                node("z"),
            ],
            edges: vec![
                edge("a", "b"),
                edge("b", "c"),
                edge("c", "d"),
                edge("a", "e"),
                edge("d", "e"), // points d -> e, reached backward from e
            ],
        };
        assert_eq!(
            path(&g, "a", "d"),
            vec!["a".to_string(), "e".to_string(), "d".to_string()],
            "the shortest a -> d route is a -> e -> d (2 hops), not the 3-hop chain"
        );

        // A selected node's path to ITSELF is the single node; the path is symmetric endpoints.
        assert_eq!(path(&g, "a", "a"), vec!["a".to_string()]);

        // An unreachable target (`z` is isolated) and a missing endpoint both yield an EMPTY path -
        // the panel highlights nothing, never an error.
        assert!(
            path(&g, "a", "z").is_empty(),
            "no route to an isolated node"
        );
        assert!(
            path(&g, "a", "does-not-exist").is_empty(),
            "a missing endpoint has no path"
        );

        // An INVALIDATED (superseded) edge does not carry the path: cutting the short detour's
        // `a -> e` edge forces the path onto the surviving 3-hop chain.
        for e in &mut g.edges {
            if e.from == "a" && e.to == "e" {
                e.valid_to = Some(7);
            }
        }
        assert_eq!(
            path(&g, "a", "d"),
            vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string()
            ],
            "with the detour invalidated the only route is the currently-valid chain"
        );
    }

    #[test]
    fn the_graph_route_flags_god_nodes_and_returns_the_query_path_between_two_selected_nodes() {
        // Seeding the hub returns the star; the hub is flagged as a god-node on the wire and every
        // node carries its in-neighborhood degree, so the panel renders the hub without re-deriving.
        let g = star_graph("hub", GOD_NODE_DEGREE_THRESHOLD + 1);
        let r = route(
            "GET",
            "/api/graph?seed=hub&depth=1",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        let hub = body["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == "hub")
            .unwrap();
        assert_eq!(
            hub["god"], true,
            "the hub crosses the wire flagged god: {body}"
        );
        assert_eq!(
            hub["degree"].as_u64().unwrap(),
            (GOD_NODE_DEGREE_THRESHOLD + 1) as u64,
            "the hub's degree crosses the wire: {body}"
        );
        // A plain seed request (no from/to) carries NO `path` key - the panel highlights a path only
        // when two nodes are selected.
        assert!(
            body.get("path").is_none(),
            "a seed-only neighborhood omits the query path: {body}"
        );

        // Selecting a second node (`from`/`to`) returns the query path between the two on the wire.
        let chain = chain_graph(5); // n0 -> n1 -> n2 -> n3 -> n4
        let r2 = route(
            "GET",
            "/api/graph?seed=n0&depth=4&from=n0&to=n3",
            &[],
            &chain,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r2.status, 200);
        let body2: serde_json::Value = serde_json::from_slice(&r2.body).unwrap();
        let got: Vec<&str> = body2["path"]
            .as_array()
            .expect("a from+to request carries the query path")
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            got,
            vec!["n0", "n1", "n2", "n3"],
            "the route returns the shortest path between the two selected nodes: {body2}"
        );
    }

    /// A provenance fixture (spec 30 c7): a decision `d1` that DECIDED a unit `u1` and GOVERNS a
    /// file `foo` (both folded by ONE event, position 42) and SUPERSEDES a prior decision `d0`
    /// (now invalidated, `valid_to` set); a SEPARATE code event (position 99) folds a REFERENCES
    /// edge from `bar` into `foo`. Exercises `explain`'s provenance: both edge directions, multiple
    /// distinct source events, and the currently-valid filter (the superseded edge is excluded).
    fn provenance_graph() -> Graph {
        let node = |id: &str, kind: &str| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: BTreeMap::new(),
        };
        let edge = |from: &str,
                    to: &str,
                    rel: &str,
                    tier: &str,
                    source: Position,
                    valid_to: Option<i64>| {
            Edge {
                from: from.to_string(),
                to: to.to_string(),
                rel: rel.to_string().into(),
                valid_from: 0,
                valid_to,
                source,
                tier: tier.to_string().into(),
            }
        };
        Graph {
            nodes: vec![
                node("d1", KIND_DECISION),
                node("u1", KIND_UNIT),
                node("foo", "file"),
                node("bar", "file"),
                node("d0", KIND_DECISION),
            ],
            edges: vec![
                edge("d1", "u1", REL_DECIDED, TIER_EXTRACTED, 42, None),
                edge("d1", "foo", REL_GOVERNS, TIER_EXTRACTED, 42, None),
                edge("d1", "d0", REL_SUPERSEDES, TIER_EXTRACTED, 42, Some(50)),
                edge("bar", "foo", REL_REFERENCES, TIER_INFERRED, 99, None),
            ],
        }
    }

    #[test]
    fn explain_returns_a_nodes_incident_edges_as_source_and_tier_tagged_provenance() {
        let g = provenance_graph();

        // explain(d1): the currently-valid edges INCIDENT to d1 (it is their `from`), each carrying
        // the relation, tier, and the SOURCE EVENT POSITION that folded it - the "events/decisions
        // that produced it". The SUPERSEDES edge is invalidated, so it is NOT live provenance.
        let ex = explain(&g, "d1").expect("a real node has an explanation");
        assert_eq!(ex.node, "d1");
        let facts: BTreeSet<(&str, &str, Position)> = ex
            .sources
            .iter()
            .map(|p| (p.rel.as_str(), p.tier.as_str(), p.source))
            .collect();
        assert_eq!(
            facts,
            [
                (REL_DECIDED, TIER_EXTRACTED, 42),
                (REL_GOVERNS, TIER_EXTRACTED, 42),
            ]
            .into_iter()
            .collect(),
            "explain(d1) is its two currently-valid incident edges, source-stamped; the superseded \
             SUPERSEDES edge is excluded"
        );

        // explain(foo): BOTH directions (the GOVERNS edge into it from d1, event 42; the REFERENCES
        // edge into it from bar, event 99) and DISTINCT source events - provenance gathers every
        // event that wove the node in, not just its outgoing edges.
        let exf = explain(&g, "foo").expect("foo is a node");
        let sources: BTreeSet<Position> = exf.sources.iter().map(|p| p.source).collect();
        assert_eq!(
            sources,
            [42, 99].into_iter().collect(),
            "explain(foo) carries the distinct source events that produced it (in both directions)"
        );
        assert!(
            exf.sources
                .iter()
                .any(|p| p.rel == REL_REFERENCES && p.from == "bar" && p.to == "foo"),
            "explain gathers the edge where the node is the `to` endpoint too"
        );

        // An unknown / absent id explains nothing (None), the graceful empty the panel degrades to.
        assert!(
            explain(&g, "does-not-exist").is_none(),
            "explaining a non-node yields no explanation"
        );
    }

    #[test]
    fn the_graph_route_carries_the_seed_nodes_explain_provenance() {
        let g = provenance_graph();
        let r = route(
            "GET",
            "/api/graph?seed=d1&depth=2",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200);
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();

        // The response carries the SEED's explain provenance (spec 30 c7): the node it explains and
        // the source-stamped edges that produced it, so the panel answers explain(seed) with no
        // extra query and NO new route param (it rides the existing /api/graph response).
        assert_eq!(
            body["explain"]["node"], "d1",
            "the response explains the seed node: {body}"
        );
        let rels: BTreeSet<&str> = body["explain"]["sources"]
            .as_array()
            .expect("the explain provenance carries its sources")
            .iter()
            .map(|s| s["rel"].as_str().unwrap())
            .collect();
        assert_eq!(
            rels,
            [REL_DECIDED, REL_GOVERNS].into_iter().collect(),
            "the seed's provenance edges cross the wire (the superseded edge excluded): {body}"
        );
        let sources: BTreeSet<u64> = body["explain"]["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["source"].as_u64().unwrap())
            .collect();
        assert_eq!(
            sources,
            [42].into_iter().collect(),
            "each provenance edge carries its source event position: {body}"
        );

        // An unknown seed has no node to explain -> the explain key is OMITTED (graceful, no error).
        let r2 = route(
            "GET",
            "/api/graph?seed=ghost",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        let body2: serde_json::Value = serde_json::from_slice(&r2.body).unwrap();
        assert!(
            body2.get("explain").is_none(),
            "an unknown seed omits the explain provenance: {body2}"
        );
    }

    #[test]
    fn graph_seeds_enumerate_decisions_findings_and_their_files_never_units() {
        // De-noise (spec 43): a unit is not a graph node, so its id is NEVER seeded - a unit seed
        // would land nowhere. The seed set is the decisions and findings the run produced plus the
        // files they GOVERN / are ABOUT: the content and code that remain in the graph.
        let events = vec![
            ev("UnitStarted", r#"{"unit":"u1"}"#),
            ev(
                "DecisionMade",
                r#"{"id":"d1","summary":"x","governs":["a.rs"]}"#,
            ),
            ev(
                "ReviewFinding",
                r#"{"id":"f1","by":"sdet","about":["b.rs"]}"#,
            ),
            ev("GateVerdict", r#"{"gate":"g","pass":true}"#),
        ];
        let seeds = graph_seeds(&events);
        assert_eq!(
            seeds,
            vec![
                "a.rs".to_string(),
                "b.rs".to_string(),
                "d1".to_string(),
                "f1".to_string(),
            ],
            "seeds are decisions + findings + the files they concern, never the unit id"
        );
        assert!(
            !seeds.contains(&"u1".to_string()),
            "a unit id is never a graph seed (it is not a node)"
        );
    }

    /// A record citing lines of a file (`path:line`, `path:from-to`) seeds that file, the node
    /// the graph holds, never the citation, which names no node.
    #[test]
    fn graph_seeds_seed_the_file_a_record_citing_its_lines_names() {
        let events = vec![
            ev(
                "DecisionMade",
                r#"{"id":"d1","summary":"x","governs":["a.rs:3-9"]}"#,
            ),
            ev(
                "ReviewFinding",
                r#"{"id":"f1","by":"sdet","about":["b.rs:12"]}"#,
            ),
        ];
        assert_eq!(
            graph_seeds(&events),
            ["a.rs", "b.rs", "d1", "f1"],
            "the cited files are seeded, never the citations"
        );
    }

    #[test]
    fn a_units_seed_lands_on_the_neighborhood_of_its_decisions_and_files() {
        // Spec 43 criterion 5 (the click-to-seed re-point): with the KIND_UNIT node gone, seeding
        // the graph from a unit's run - through the re-pointed graph_seeds - must STILL return a
        // NON-EMPTY, real neighborhood (the unit's decisions and the files they produced), not an
        // empty result. Fold a small run (a unit, and a decision it made governing a file) into a
        // real projection, then seed it with graph_seeds output and confirm a live neighborhood.
        use crate::contextgraph::sqlite::Projector;
        use crate::test_support::RecordsRead;
        let run = positioned(vec![
            ev(
                "UnitStarted",
                r#"{"unit":"u1","criterion":"c","agent":"impl","needs":[]}"#,
            ),
            ev(
                "DecisionMade",
                r#"{"id":"d1","summary":"use the shared authority","governs":["combat.rs"],"supersedes":""}"#,
            ),
        ]);
        let p = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds_each(&p, &run);
        let seeds = graph_seeds(&run);
        assert!(
            !seeds.contains(&"u1".to_string()),
            "the unit id is not a seed - it was re-pointed to the decisions/files"
        );
        let g = p.subgraph(&seeds, 2).unwrap();
        assert!(
            !g.nodes.is_empty(),
            "the re-pointed unit seed lands on a real, non-empty neighborhood, not an empty result"
        );
        assert!(
            g.nodes.iter().any(|n| n.id == "d1"),
            "the unit's decision is in the seeded neighborhood"
        );
        assert!(
            g.nodes.iter().any(|n| n.id == "combat.rs"),
            "the file the unit's decision produced is in the seeded neighborhood"
        );
        assert!(
            !g.nodes.iter().any(|n| n.id == "u1"),
            "no KIND_UNIT node exists (the machinery is gone); the seed landed via the decision/file"
        );
    }

    #[test]
    fn the_run_tree_click_to_seed_route_lands_a_unit_on_a_real_neighborhood() {
        // Spec 43 criterion 5, the INTERACTIVE half (adj-u43c1-click-to-seed): the run-tree renders
        // a unit node whose data-seed IS the unit id, and clicking it drives
        // `GET /api/graph?seed=<unit>`. With the KIND_UNIT node de-noised away a raw unit-id seed
        // resolves to no node, so the ROUTE must re-point it onto that unit's decisions/findings
        // (its content nodes, which remain in the graph) and return a NON-EMPTY neighborhood - never
        // the empty panel the raw unit seed would otherwise yield. This drives the ACTUAL route the
        // click crosses, which the graph_seeds-only tests never touch (adj-u43c1-click-to-seed).
        use crate::contextgraph::sqlite::Projector;
        use crate::test_support::RecordsRead;

        // A run's events in production shape: the unit, a decision its implementer emitted and a
        // finding a reviewer drew ABOUT the unit - BOTH stamped with their emitting spawn (`u1`'s
        // implementer / `u1`'s sdet lens), exactly as `rigger emit --spawn` records them. The finding
        // carries no `$.unit` field; its unit is the `meta.spawn` stamp, as in production.
        let run = positioned(vec![
            ev(
                "UnitStarted",
                r#"{"unit":"u1","criterion":"c","agent":"impl","needs":[]}"#,
            ),
            ev(
                "DecisionMade",
                r#"{"id":"d1","summary":"use the shared authority","governs":["combat.rs"],"supersedes":""}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "u1/implementer#0"),
            ev(
                "ReviewFinding",
                r#"{"id":"f1","by":"sdet","summary":"y","about":["render.rs"]}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "u1/lens:sdet#0"),
        ]);

        // Fold the run and hand the route the graph two hops around its seeds, which holds every
        // node the click re-points to.
        let p = Projector::open(":memory:", "test").unwrap();
        crate::test_support::folds_each(&p, &run);
        let graph = p.subgraph(&graph_seeds(&run), 2).unwrap();
        assert!(
            !graph.nodes.iter().any(|n| n.id == "u1"),
            "no KIND_UNIT node exists - the click-to-seed must re-point off the (gone) unit node"
        );

        let r = route(
            "GET",
            "/api/graph?seed=u1",
            &run,
            &graph,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(r.status, 200, "the KG route answers 200 for a unit click");
        let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
        let ids: std::collections::BTreeSet<&str> = body["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert!(
            !ids.is_empty(),
            "the re-pointed unit click lands on a real, non-empty neighborhood, not an empty panel: {body}"
        );
        assert!(
            ids.contains("d1"),
            "the unit's decision is in the clicked neighborhood: {body}"
        );
        assert!(
            ids.contains("combat.rs"),
            "the file the unit's decision governs is reached canonically via its GOVERNS edge: {body}"
        );
        assert!(
            ids.contains("f1"),
            "the unit's finding is in the clicked neighborhood: {body}"
        );
        assert!(
            !ids.contains("u1"),
            "the unit id itself is never a node; the click landed via the unit's decisions/findings"
        );
        // spec 63 c5 (the repoint_seed / non-node-seed gap, adv-u63c5-rail-lies-empty-for-a-repointed-unit-seed):
        // the docked memory rail must NOT silently come back all-empty just because the raw
        // `requested_seed` (the unit id) is not itself a graph node - it folds over the SAME
        // `effective_seeds` the neighborhood above already walked, so the unit's own governing
        // decision/finding still surface beside the canvas that plainly shows those nodes.
        let mem = &body["memory"];
        let mem_ids = |key: &str| -> std::collections::BTreeSet<String> {
            mem[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["id"].as_str().unwrap().to_string())
                .collect()
        };
        assert!(
            mem_ids("decisions").contains("d1"),
            "the unit's own governing decision is listed on the rail, not silently dropped: {body}"
        );
        assert!(
            mem_ids("findings").contains("f1"),
            "the unit's own finding is listed on the rail, not silently dropped: {body}"
        );
    }

    #[test]
    fn unit_seeds_scope_content_to_the_owning_unit() {
        // A decision AND a finding are both attributed to their unit by the emitting spawn
        // (meta.spawn) - the production shape a reviewer's `rigger emit --spawn` records, which
        // carries no `$.unit` event field. unit_seeds returns ONLY the named unit's content ids +
        // files (sorted), never another unit's - so a run-tree click on `uA` never drags in `uB`'s
        // neighborhood.
        let events = positioned(vec![
            ev(
                "DecisionMade",
                r#"{"id":"dA","summary":"x","governs":["a.rs"]}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "uA/implementer#0"),
            ev(
                "DecisionMade",
                r#"{"id":"dB","summary":"y","governs":["b.rs"]}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "uB/implementer#0"),
            ev(
                "ReviewFinding",
                r#"{"id":"fA","by":"sdet","summary":"z","about":["c.rs"]}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "uA/lens:sdet#0"),
            ev(
                "ReviewFinding",
                r#"{"id":"fB","by":"sdet","summary":"z","about":["d.rs"]}"#,
            )
            .with_meta(crate::conductor::META_SPAWN, "uB/lens:sdet#0"),
        ]);
        assert_eq!(
            unit_seeds(&events, "uA"),
            vec![
                "a.rs".to_string(),
                "c.rs".to_string(),
                "dA".to_string(),
                "fA".to_string(),
            ],
            "uA's seeds are its decision + governed file and its finding + about file, sorted"
        );
        let s_b = unit_seeds(&events, "uB");
        assert!(
            s_b.contains(&"dB".to_string()) && s_b.contains(&"fB".to_string()),
            "uB's seeds carry uB's own content"
        );
        assert!(
            !s_b.contains(&"dA".to_string()) && !s_b.contains(&"fA".to_string()),
            "uB's seeds never include uA's content"
        );
        // A decision with no emitting-spawn stamp is attributed to no unit.
        let unstamped = vec![ev("DecisionMade", r#"{"id":"d0","governs":["x.rs"]}"#)];
        assert!(
            unit_seeds(&unstamped, "uA").is_empty(),
            "a decision with no meta.spawn stamp is attributed to no unit"
        );
    }

    #[test]
    fn repoint_seed_passes_a_known_node_and_re_points_a_unit_id() {
        // repoint_seed decides ONLY on node membership (it never walks edges), so an edgeless graph
        // holding just the content nodes is enough to pin its three arms.
        let mk = |id: &str, kind: &str| Node {
            id: id.to_string(),
            kind: kind.to_string(),
            attrs: BTreeMap::new(),
        };
        let graph = Graph {
            nodes: vec![mk("dA", KIND_DECISION), mk("a.rs", "file")],
            edges: Vec::new(),
        };
        let events = vec![ev(
            "DecisionMade",
            r#"{"id":"dA","summary":"x","governs":["a.rs"]}"#,
        )
        .with_meta(crate::conductor::META_SPAWN, "uA/implementer#0")];

        // A seed that IS a node is returned unchanged - the spec 30 seeded panel, no regression.
        assert_eq!(
            repoint_seed(&events, &graph, "dA"),
            vec!["dA".to_string()],
            "a known node seed is passed through untouched"
        );
        // A unit id (not a node) re-points onto the unit's content nodes present in the graph.
        assert_eq!(
            repoint_seed(&events, &graph, "uA"),
            vec!["a.rs".to_string(), "dA".to_string()],
            "a unit-id seed re-points onto the unit's decision and its governed file node"
        );
        // A genuinely unknown seed with no unit content falls back to itself (graceful empty).
        assert_eq!(
            repoint_seed(&events, &graph, "nope"),
            vec!["nope".to_string()],
            "an unknown seed with no unit content degrades to itself, not a re-point"
        );
    }

    /// Spec 112, criterion 5: the dash's unit view carries the spec-defect reason of a gate
    /// stopped on one - the reason its escalation recorded, while it stays escalated - and an
    /// empty one for every other unit, an escalated one included.
    #[test]
    fn a_unit_view_carries_the_spec_defect_reason_of_a_gate_stopped_on_one() {
        let reason = "amend the spec and relaunch: plan-critique found a spec defect in x";
        let escalated = serde_json::json!({"id": "plan-critique", "reason": reason}).to_string();
        let events = positioned(vec![
            ev("UnitStarted", r#"{"id":"plan-critique"}"#),
            ev("UnitStarted", r#"{"id":"u-esc"}"#),
            ev("UnitEscalated", &escalated),
            ev("UnitEscalated", r#"{"id":"u-esc"}"#),
        ]);
        let state = build_state(
            &events,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert_eq!(
            state
                .run
                .units
                .iter()
                .map(|u| (u.id.as_str(), u.spec_defect_reason.as_str()))
                .collect::<Vec<_>>(),
            vec![("plan-critique", reason), ("u-esc", "")]
        );
    }

    /// Spec 112, criterion 5: the legacy page's spec-defect block prints the reason each unit
    /// view carries in place of its uncovered-criterion text, and keeps that text for a coverage
    /// gap no unit carries a reason for.
    #[test]
    fn the_spec_defect_block_prints_a_stopped_gate_s_reason_before_the_uncovered_text() {
        let page = live_page();
        let reasons = "const stops = units.map(u => u.spec_defect_reason).filter(Boolean);";
        let block = &page[page
            .find(reasons)
            .expect("the block collects the units' reasons")..];
        let block = &block[..block.find("\n\n").unwrap()];
        let order = [
            "el(\"uncovered\").innerHTML = stops.length",
            "stops.map(r => '<div class=\"pill st-bad\">' + esc(r) + '</div>').join(\"\")",
            "run.spec_defect",
            "a criterion is uncovered (spec defect flagged)",
            "no uncovered criteria flagged",
        ];
        let at: Vec<Option<usize>> = order.iter().map(|text| block.find(text)).collect();
        assert!(
            at.iter().all(Option::is_some) && at.windows(2).all(|w| w[0] < w[1]),
            "the block prints the reasons first, else today's coverage text: {block}"
        );
    }

    /// Spec 202: a piece waiting for a question reads as waiting on it wherever the dash shows
    /// it, the questions it waits on and those left beside it: its unit view, its blocker line, its
    /// run-tree node and its spec's root, and the page's inbox prints that line in place of the
    /// escalation, whatever status it was left in; a piece handed back with no question holding it
    /// reads as escalated, and one that went on with the answer as answered and by whom.
    #[test]
    fn a_piece_handed_back_for_a_question_reads_as_waiting_on_it_with_the_questions_left() {
        let handed_back = || ev("UnitEscalated", r#"{"id":"u9-a"}"#);
        let answered = r#"{"id":"u9-a","status":"answered","attempt":1}"#;
        let waits = questions::Waiting {
            questions: vec!["q-1".to_string()],
            left: vec!["q-1".to_string()],
            answered: vec![],
            going: false,
        };
        let went_on = questions::Waiting {
            left: vec![],
            answered: vec![("q-1".to_string(), "sam".to_string())],
            going: true,
            ..waits.clone()
        };
        let line = &*waits.line();
        // (the unit's latest record, what the log of questions says of it, then the unit view's
        // waiting line, its blocker's kind and line, its tree node's status and line, and its spec
        // root's status)
        type Row<'a> = (
            Event,
            BTreeMap<String, questions::Waiting>,
            &'a str,
            (&'static str, String),
            (&'static str, Option<String>),
            &'static str,
        );
        let rows: [Row; 4] = [
            (
                ev("UnitStatus", r#"{"id":"u9-a","status":"reviewed"}"#),
                BTreeMap::from([("u9-a".to_string(), waits.clone())]),
                line,
                ("waiting", format!("u9-a: {line}")),
                ("waiting", Some(line.to_string())),
                "waiting",
            ),
            (
                handed_back(),
                BTreeMap::new(),
                "",
                (
                    "escalated",
                    "u9-a: escalated (awaiting a human)".to_string(),
                ),
                ("escalated", None),
                "escalated",
            ),
            (
                handed_back(),
                BTreeMap::from([("u9-a".to_string(), waits.clone())]),
                line,
                ("waiting", format!("u9-a: {line}")),
                ("waiting", Some(line.to_string())),
                "waiting",
            ),
            (
                ev("UnitStatus", answered),
                BTreeMap::from([("u9-a".to_string(), went_on)]),
                "answered by sam (q-1)",
                ("answered", "u9-a: answered by sam (q-1)".to_string()),
                ("answered", Some("answered by sam (q-1)".to_string())),
                "building",
            ),
        ];
        for (latest, waiting, unit, blocker, node, root) in rows {
            let events = positioned(vec![ev("UnitStarted", r#"{"id":"u9-a"}"#), latest]);
            let release = Release {
                questions: Questions {
                    waiting,
                    ..Questions::none()
                },
                ..Release::unasked("rigger-run", "origin/main")
            };
            let state = build_state(
                &events,
                &Graph::default(),
                None,
                &[],
                &HashMap::new(),
                3,
                release,
            )
            .unwrap();
            let units: Vec<&str> = state.run.units.iter().map(|u| u.waiting.as_str()).collect();
            assert_eq!(units, [unit], "{unit}");
            let blockers: Vec<(&str, &str)> = (state.blockers.iter())
                .map(|b| (b.kind.as_str(), b.line.as_str()))
                .collect();
            assert_eq!(blockers, [(blocker.0, blocker.1.as_str())], "{unit}");
            let spec = &state.tree[0];
            let tree_unit = &spec.children[0];
            assert_eq!(
                (tree_unit.status.as_str(), tree_unit.doing.clone()),
                node,
                "{unit}"
            );
            assert_eq!(spec.status, root, "{unit}");
        }
        for inbox in [
            "u.waiting ? u.id + \": \" + u.waiting\n      : \"ESCALATED: \"",
            "units.filter(u => u.status === \"escalated\" || waits.has(u.id))",
            "units.filter(u => u.status === \"failed\" && !waits.has(u.id))",
        ] {
            assert!(
                live_page().contains(inbox),
                "the inbox prints a waiting piece's line in place of its escalation: {inbox}"
            );
        }
    }

    #[test]
    fn build_state_on_an_empty_run_is_empty_not_a_panic() {
        let state = build_state(
            &[],
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(state.run.units.is_empty());
        assert!(state.blockers.is_empty());
        assert_eq!(state.metrics.units_started, 0);
        assert_eq!(state.position, 0);
        assert!(state.step.wave.is_empty());
        // An empty run is not done, so no release-ready handoff is surfaced on the dash.
        assert!(state.release_ready.is_none());
    }

    /// Spec 38, criterion 3: the dash surfaces the SAME ready-to-release handoff as `rigger
    /// status`, from the SAME authority ([`ledger::RunState::release_ready`]) - present in the
    /// `/api/state` snapshot ONLY on a done run, naming the run branch, the release-target
    /// base, the integrated-unit count, and the two-command unique-head PR handoff (spec 82,
    /// criterion 1); absent for a run that is not done. `build_state` passes NO new parameter
    /// for the unique-head derivation - it is folded internally by the shared authority from
    /// the seeded `RunStarted` in `events`, exactly as `current_run_base` already is one line
    /// above this call, so this test proves that wiring needs no dash.rs production change.
    #[test]
    fn release_ready_is_surfaced_on_the_dash_only_for_a_done_run() {
        // A done run: one integrated unit, no failed deferred gate.
        let done = positioned(vec![
            ev(
                "RunStarted",
                r#"{"run":"7ad52031-01f1-4d37-aa19-ad48090f84a5","spec":"specs/82-unique-pr-heads.md"}"#,
            ),
            ev("UnitStarted", r#"{"id":"u1"}"#),
            ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ]);
        let state = build_state(
            &done,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        let rr = state
            .release_ready
            .as_ref()
            .expect("a done run surfaces the release-ready handoff on the dash");
        assert_eq!(rr.run_branch, "rigger-run");
        assert_eq!(rr.base, "main");
        assert_eq!(rr.integrated_units, 1);
        let head = "pr/82-unique-pr-heads-7ad52031-01f";
        assert_eq!(
            rr.pr_command,
            format!("git push origin rigger-run:{head}\ngh pr create --base main --head {head}")
        );
        assert!(
            !rr.pr_command.contains("--head rigger-run"),
            "{}",
            rr.pr_command
        );
        // It serializes into the /api/state body the page reads.
        let body = state_json(
            &done,
            LabelledGraph::from(&Graph::default()),
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(
            body.contains(&format!("git push origin rigger-run:{head}"))
                && body.contains(&format!("gh pr create --base main --head {head}")),
            "the handoff appears in the emitted state: {body}"
        );
        assert!(
            !body.contains("--head rigger-run"),
            "the wire never carries the literal run-branch-as-head form: {body}"
        );

        // A run with a still-un-integrated unit surfaces no release-ready signal.
        let running = positioned(vec![
            ev("UnitStarted", r#"{"id":"u1"}"#),
            ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
            ev("UnitStarted", r#"{"id":"u2"}"#),
        ]);
        let state = build_state(
            &running,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(state.release_ready.is_none());
        // ... and the absent field is omitted from the serialized snapshot entirely.
        let body = state_json(
            &running,
            LabelledGraph::from(&Graph::default()),
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        assert!(!body.contains("release_ready"), "{body}");
    }

    /// Spec 206: the dash offers a done run for a pull request only while its work is not merged,
    /// and asks whether it is of a done run alone, over that run's events and the base it recorded,
    /// or the serving command's where it recorded none.
    #[test]
    fn a_merged_run_is_not_offered_and_only_a_done_run_is_asked_about() {
        let run = |base: Option<&str>, done: bool| {
            let mut start = ev("RunStarted", r#"{"run":"r1"}"#);
            if let Some(base) = base {
                start = start.with_meta(crate::run::META_BASE, base);
            }
            let mut events = vec![start, ev("UnitStarted", r#"{"id":"u1"}"#)];
            events.extend(done.then(|| ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#)));
            positioned(events)
        };
        // (the run's recorded base, whether it is done, whether it is merged, the base asked about,
        // the base it is offered to)
        type Case<'a> = (
            Option<&'a str>,
            bool,
            bool,
            Option<&'a str>,
            Option<&'a str>,
        );
        let cases: [Case; 4] = [
            (
                Some("origin/v2"),
                true,
                false,
                Some("origin/v2"),
                Some("v2"),
            ),
            (Some("origin/v2"), true, true, Some("origin/v2"), None),
            (None, true, false, Some("origin/main"), Some("main")),
            (Some("origin/v2"), false, true, None, None),
        ];
        for (recorded, done, merged, asked_of, offered_to) in cases {
            let events = run(recorded, done);
            let asked = std::cell::RefCell::new(Vec::new());
            let judge = |of: &[Event], base: &str| {
                asked.borrow_mut().push((of.len(), base.to_string()));
                merged
            };
            let state = build_state(
                &events,
                &Graph::default(),
                None,
                &[],
                &HashMap::new(),
                3,
                Release {
                    merged: &judge,
                    ..Release::unasked("rigger-run", "origin/main")
                },
            )
            .unwrap();
            let case = format!("{recorded:?}, done {done}, merged {merged}");
            assert_eq!(
                state.release_ready.map(|ready| ready.base).as_deref(),
                offered_to,
                "{case}"
            );
            let expected: Vec<(usize, String)> = (asked_of.iter())
                .map(|base| (events.len(), base.to_string()))
                .collect();
            assert_eq!(asked.into_inner(), expected, "{case}");
        }
    }

    /// Spec 82, criterion 2 (DASH HANDOFF MATCHES): the two-command PR handoff renders as a
    /// REAL line break on the dash, not a run-on single line. `ledger::RunState::pr_command`
    /// joins the two commands with an actual `\n` byte (proven below via the SAME authority
    /// `release_ready_is_surfaced_on_the_dash_only_for_a_done_run` drives, not a hand-typed
    /// stand-in string); the page's `render()` splices that string into `<code class="pr">`
    /// verbatim via `esc()` - which escapes only `& < > " '`, never whitespace - confirmed
    /// below by binding the exact JS line, not merely asserting `esc` exists somewhere. Under
    /// the DEFAULT `white-space: normal` inherited everywhere else on this page, a browser
    /// collapses that surviving `\n` to a single space, defeating the handoff. This codebase
    /// has no headless-JS runner to execute `render()` and observe the live DOM directly, so
    /// this test instead binds the three facts that TOGETHER guarantee a real rendered line
    /// break: (a) a genuine newline reaches the node, (b) unmangled, and (c) the CSS rule
    /// governing exactly that node preserves it. A regression in any one of the three fails
    /// this test, where the prior (rejected) closure's substring match against the raw
    /// un-rendered JSON payload caught none of them.
    #[test]
    fn release_ready_pr_command_newline_renders_as_a_real_line_break_not_a_collapsed_run_on() {
        // (a) the real authority embeds a genuine `\n` between the two commands.
        let done = positioned(vec![
            ev(
                "RunStarted",
                r#"{"run":"7ad52031-01f1-4d37-aa19-ad48090f84a5","spec":"specs/82-unique-pr-heads.md"}"#,
            ),
            ev("UnitStarted", r#"{"id":"u1"}"#),
            ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ]);
        let state = build_state(
            &done,
            &Graph::default(),
            None,
            &[],
            &HashMap::new(),
            3,
            Release::unasked("rigger-run", "origin/main"),
        )
        .unwrap();
        let rr = state
            .release_ready
            .as_ref()
            .expect("a done run surfaces the release-ready handoff on the dash");
        assert!(
            rr.pr_command.contains('\n'),
            "the two-command handoff must be joined by a real newline byte, not a space or a \
             literal backslash-n escape: {:?}",
            rr.pr_command
        );

        // (b) the page splices that string into the release banner's `<code class="pr">` node
        // via `esc()` alone - never through `preview()` (which collapses `\s+` to one space and
        // would re-introduce exactly this defect) or any other whitespace-mangling helper.
        let page = live_page();
        assert!(
            page.contains("'<code class=\"pr\">' + esc(rr.pr_command) + '</code>'"),
            "the release banner must splice rr.pr_command through esc() alone, unmangled by \
             preview() or any newline-stripping helper, or the embedded newline never reaches \
             the DOM node at all"
        );

        // (c) the CSS rule governing exactly that node preserves embedded newlines as real
        // line breaks - the default `white-space: normal` inherited everywhere else on this
        // page collapses them to a single space, which is the defect this test guards against.
        let pr_rule = css_rule(&page, ".release code.pr {");
        assert!(
            pr_rule.contains("white-space: pre-wrap")
                || pr_rule.contains("white-space: pre-line")
                || pr_rule.contains("white-space: pre;"),
            "the .release code.pr rule must preserve embedded newlines as real line breaks \
             (white-space: pre-wrap, matching this file's own `.reasoning` idiom), or the \
             two-command handoff renders as one run-on invalid shell line: {pr_rule}"
        );
    }

    #[test]
    fn request_line_parsing_extracts_method_and_target() {
        assert_eq!(
            parse_request_line("GET /api/state?since=3 HTTP/1.1"),
            Some(("GET".to_string(), "/api/state?since=3".to_string()))
        );
        assert_eq!(parse_request_line(""), None);
        assert_eq!(parse_request_line("GET"), None);
    }

    #[test]
    fn query_param_reads_since() {
        assert_eq!(query_param("/api/events?since=42", "since"), Some("42"));
        assert_eq!(
            query_param("/api/events?a=1&since=7&b=2", "since"),
            Some("7")
        );
        assert_eq!(query_param("/api/events", "since"), None);
    }

    /// The whole HTTP stack, end to end, against a REAL seeded sqlite store: seed a run,
    /// bind the hand-rolled server on an ephemeral loopback port, drive a real GET over a
    /// TCP socket, and assert the projected JSON comes back. Exercises [`handle_conn`], the
    /// store-reading provider, [`route`], and the response writer together - the literal
    /// "a test drives the JSON endpoints against a seeded store" the done-when calls for.
    #[test]
    fn endpoints_serve_over_a_real_socket_against_a_seeded_store() {
        use crate::conductor;
        use crate::eventstore::namespace::Namespaced;
        use crate::eventstore::sqlite::Store;
        use crate::eventstore::{Direction, EventStore, ExpectedRevision};
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let db_str = db.to_str().unwrap().to_string();
        {
            let backend = Store::open(&db_str).unwrap();
            let store = Namespaced::new(&backend, "proj-dash");
            // Append unpositioned events; the store stamps the real 1-based positions.
            let seed = vec![
                ev("UnitStarted", r#"{"id":"u1","unit":"u1","agent":"impl"}"#),
                ev("UnitStatus", r#"{"id":"u1","status":"reviewed"}"#),
                ev("UnitIntegrated", r#"{"id":"u1","commit":"deadbee"}"#),
            ];
            store
                .append(conductor::STREAM, ExpectedRevision::Any, &seed)
                .unwrap();
        }

        // The same shape of read cmd_dash's provider performs (store -> run events).
        let db_for_provider = db_str.clone();
        let provider = move |_instance: Option<&str>| -> Result<DashInputs, String> {
            let backend = Store::open(&db_for_provider).map_err(|e| e.to_string())?;
            let store = Namespaced::new(&backend, "proj-dash");
            let events = store
                .read_stream(conductor::STREAM, 0, Direction::Forward)
                .map_err(|e| e.to_string())?;
            Ok((events, Vec::new(), HashMap::new(), Questions::none(), None))
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let graph_provider = |_instance: Option<&str>, _tests: Tests, _: f64| Graph::default();
        let calls_provider =
            |_: Option<&str>,
             _: &[String],
             _: crate::contextgraph::Direction,
             _: i64,
             _: &str,
             _: Tests| { crate::contextgraph::CallGraph::default() };
        let instances_provider = Vec::new;
        let provider = Arc::new(provider);
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            handle_conn(
                read_request(conn).unwrap().unwrap(),
                &provider,
                &no_state_graph,
                &unmerged,
                &Arc::new(graph_provider),
                &calls_provider,
                &instances_provider,
                &Arc::new(runs_unread),
                &Arc::new(owed_unread),
                &Arc::new(run_unread),
                &workflow_unread,
                &words_unread,
                &part_unread,
                &Arc::new(memory_unread),
                &Arc::new(places_unread),
                3,
                |_, _| "rigger-run".to_string(),
                "origin/main",
                "a project",
            )
            .unwrap();
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        server.join().unwrap();

        assert!(
            resp.starts_with("HTTP/1.1 200 OK"),
            "state endpoint returns 200:\n{resp}"
        );
        assert!(resp.contains("application/json"), "content type is JSON");
        let body = resp.split("\r\n\r\n").nth(1).expect("a response body");
        let v: serde_json::Value = serde_json::from_str(body).expect("body is JSON");
        assert_eq!(v["run"]["units"][0]["id"], "u1");
        assert_eq!(v["run"]["units"][0]["status"], "integrated");
        assert_eq!(v["metrics"]["review_approve"], 1);
    }

    /// A state graph provider that draws no graph.
    fn no_state_graph(_: Option<&str>, _: &[Event]) -> GraphRead {
        GraphRead::default()
    }

    /// A merged provider for which no run is merged into its base.
    fn unmerged(_: Option<&str>, _: &[Event], _: &str) -> bool {
        false
    }

    /// A runs provider no request but the runs list's may consult.
    fn runs_unread() -> Result<RunsView, String> {
        panic!("only the runs list reads the runs")
    }

    /// An owed provider no request but the owed list's may consult.
    fn owed_unread() -> Result<OwedView, String> {
        panic!("only the owed list reads what is owed")
    }

    /// A provider of one run that no request but one about a run may consult.
    fn run_unread(_: &str) -> Result<Option<OpenedRun>, String> {
        panic!("only a request about one run reads that run")
    }

    /// A workflow provider no request but the workflow's may consult.
    fn workflow_unread() -> Result<WorkflowView, String> {
        panic!("only the workflow's request reads the workflow")
    }

    /// A provider of the parts words name that no request but the palette's may consult.
    fn words_unread(_: &[String]) -> Result<Parts, String> {
        panic!("only the palette's request reads the parts words name")
    }

    /// A part provider no test of this module's routes may consult.
    fn part_unread(_: &str) -> Result<Found, String> {
        panic!("only a part's request reads a part")
    }

    /// A provider of the project's memory that no test of this module's routes may consult.
    fn memory_unread() -> Result<Sidecar, String> {
        panic!("only the memory's requests read the memory")
    }

    /// A provider of where places stand in the code that no test of this module's routes may consult.
    fn places_unread(_: &[String]) -> Result<Vec<Standing>, String> {
        panic!("only a record's request reads where its places stand")
    }

    /// A provider of whether the record can be read that no request but the liveness's may consult.
    fn record_unread() -> Result<(), String> {
        panic!("only the liveness reads whether the record can be read")
    }

    /// A READ THAT PANICS says so, and the next request reads again: it is not taken for a read still
    /// under way, which no later request would ever see the end of.
    #[test]
    fn a_read_of_the_record_that_panics_is_said_and_read_again() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let panics = Arc::new(AtomicBool::new(true));
        let of_the_read = Arc::clone(&panics);
        let record = RecordRead::new(move || {
            assert!(!of_the_read.load(Ordering::SeqCst), "this read panics");
            Ok(())
        });
        // Asked again where a loaded machine made the read late.
        let answers =
            |wanted: Result<(), String>| (0..10).any(|_| Arc::clone(&record).answer() == wanted);
        let said = "the record cannot be read: the read of it panicked";
        assert!(answers(Err(said.to_string())), "the panic is said");
        panics.store(false, Ordering::SeqCst);
        assert!(answers(Ok(())), "a later read is made");
    }

    /// WHAT IS WRONG IS ONE LINE, whatever its reason spans, so a terminal prints it as one.
    #[test]
    fn what_is_wrong_with_the_record_is_told_on_one_line() {
        let answer = Response::liveness(Err("cannot be read:\n  line 1\r\n  line 2".to_string()));
        assert_eq!(answer, Response::text(503, "cannot be read: line 1 line 2"));
    }

    /// Each row says whether its obligation is past the bound, on both sides of it, at the age the
    /// row carries in whole seconds; with no bound none is.
    #[test]
    fn an_owed_row_is_overdue_past_the_bound_alone() {
        use crate::test_support::{at, open_obligation};
        let hour = Duration::from_secs(3600);
        // (the bound, each age and whether it is overdue under it)
        let cases = [
            (Some(hour), [(3599, false), (3600, false), (3601, true)]),
            (None, [(3599, false), (3600, false), (3601, false)]),
        ];
        for (bound, ages) in cases {
            let open = ages.map(|(age, _)| open_obligation("o-1", "s", "lead", age));
            let view = OwedView::of(open.to_vec(), 2, at(1000), bound, "the line".to_string());
            let rows = ages.map(|(age, overdue)| {
                serde_json::json!({"id": "o-1", "summary": "s", "owner": "lead", "reason": "r",
                                   "closes": "c", "age": age, "overdue": overdue})
            });
            assert_eq!(
                serde_json::to_value(view).unwrap(),
                serde_json::json!({"as_of": 1000, "bound": "the line", "questions": 2,
                                   "obligations": rows}),
                "{bound:?}"
            );
        }
    }

    /// The project's memory of `records`, the oldest first.
    fn memory_of(records: &[Event]) -> Sidecar {
        use crate::eventstore::{EventStore, ExpectedRevision};
        let store = crate::eventstore::sqlite::Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, records).unwrap();
        Sidecar::read(&store, "run").unwrap()
    }

    /// THE MEMORY'S VIEW (spec 304), asked for nothing in particular: the records in force alone, newest
    /// first, each with its kind, its id, its whole summary, when it was recorded, which is never when it
    /// is said to be true from, and the run it says it is of, in the three readings of that; beside how
    /// many fit, of how many, how many are in force, how many historical, and the runs the records name.
    /// A row of a historical record says why, and names the decision that replaced it where one did.
    #[test]
    fn the_memorys_view_lists_what_is_in_force_and_counts_the_rest() {
        use crate::contextgraph::TYPE_LESSON_LEARNED;
        use crate::test_support::{at, decision, ev_value, lens_finding, run_started};
        use serde_json::json;
        let (run, clone) = (crate::run::META_RUN_ID, crate::run::stamp::META_CLONE);
        let whole = "w".repeat(2000);
        let events = [
            lens_finding("f-1"),
            decision(json!({"id": "d-1", "summary": "one"})),
            run_started("r-1", &[]),
            ev_value(TYPE_LESSON_LEARNED, json!({"id": "l-1", "summary": whole}))
                .with_meta(run, "r-1")
                .with_meta(clone, "/work/a"),
            decision(json!({"id": "d-2", "summary": "two", "supersedes": "d-1"}))
                .with_meta(clone, "/work/a"),
            decision(json!({"id": "d-3", "summary": "three"})),
        ]
        .map(|event| event.with_valid_from(at(5)));
        let sidecar = memory_of(&events);
        let recorded: Vec<u64> = (sidecar.memory().iter())
            .map(|record| unix_seconds(record.event.recorded_at))
            .collect();
        assert!(recorded.iter().all(|at| *at > 5), "{recorded:?}");
        let row = |nth: usize, kind: &str, id: &str, summary: &str, run: serde_json::Value| {
            json!({"kind": kind, "id": id, "summary": summary, "at": recorded[nth], "run": run,
                   "mark": null})
        };
        let (none, outside) = (json!({"kind": "not-recorded"}), json!({"kind": "outside"}));
        let all = MemoryAsked::default();
        assert_eq!(
            serde_json::to_value(MemoryView::of(&sidecar, &all)).unwrap(),
            json!({"fit": 3, "of": 3, "in_force": 3, "historical": 2, "runs": ["r-1"], "records": [
                row(0, "decision", "d-3", "three", none.clone()),
                row(1, "decision", "d-2", "two", outside),
                row(2, "lesson", "l-1", &whole, json!({"kind": "run", "id": "r-1"})),
            ]})
        );

        let marks: Vec<serde_json::Value> = (sidecar.memory().into_iter())
            .map(|record| serde_json::to_value(MemoryRowView::of(record)).unwrap()["mark"].clone())
            .collect();
        let replaced = json!({"id": "d-2", "listed": true});
        assert_eq!(
            marks,
            [
                json!(null),
                json!(null),
                json!(null),
                json!({"reason": "superseded by d-2", "by": replaced}),
                json!({"reason": "recorded before this run", "by": null}),
            ]
        );
        assert_eq!(
            serde_json::to_value(MemoryView::of(&Sidecar::default(), &all)).unwrap(),
            json!({"fit": 0, "of": 0, "in_force": 0, "historical": 0, "runs": [], "records": []}),
            "an empty memory"
        );
    }

    /// THE SERVER NARROWS AND COUNTS (spec 304): a request keeps the records of a kind, of a run, whose id
    /// may be any text, or of none in either reading, and those that name a path or a place inside it, or
    /// name no place, each alone and together, among the records in force, or among all with the
    /// historical ones. It says how many fit of how many the same list holds unnarrowed; how many are in
    /// force and historical, and the runs the records name, the one with the newest record first, never
    /// change with it.
    #[test]
    fn the_memory_is_narrowed_as_its_request_asks() {
        use crate::contextgraph::{TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
        use crate::test_support::{decision, ev_value, run_started};
        use serde_json::json;
        let of = |run: &str, event: Event| event.with_meta(crate::run::META_RUN_ID, run);
        let outside = |event: Event| event.with_meta(crate::run::stamp::META_CLONE, "/work/a");
        let finding = |body: serde_json::Value| ev_value(TYPE_REVIEW_FINDING, body);
        let sidecar = memory_of(&[
            finding(json!({"id": "f-old", "about": ["u-1"], "file": "src/a.rs"})),
            run_started("r/1", &[]),
            of(
                "r/1",
                decision(json!({"id": "d-old", "governs": ["src/a.rs:12"]})),
            ),
            of(
                "r/1",
                decision(json!({"id": "d-line", "governs": ["src/a.rs:12"]})),
            ),
            of(
                "100% <r>",
                finding(json!({"id": "f-in", "about": ["src/a.rs::T"]})),
            ),
            ev_value(
                TYPE_LESSON_LEARNED,
                json!({"id": "l-dir", "about": [], "file": "src/cli/"}),
            ),
            outside(decision(json!({"id": "d-none", "supersedes": "d-old"}))),
            decision(json!({"id": "d-blank", "governs": [""]})),
            outside(decision(
                json!({"id": "d-longer", "governs": ["src/a.rst", "docs"]}),
            )),
            of(
                "r/1",
                decision(json!({"id": "d-last", "governs": ["src/b.rs", "src/a.rs::T.x"]})),
            ),
        ]);
        let in_force = [
            "d-last", "d-longer", "d-blank", "d-none", "l-dir", "f-in", "d-line",
        ];
        // (what the request asks, the ids it lists, of how many)
        let cases: &[(&str, &[&str], usize)] = &[
            ("", &in_force, 7),
            ("instance=x&other=y", &in_force, 7),
            (
                "historical=yes",
                &[&in_force[..], &["d-old", "f-old"]].concat(),
                9,
            ),
            (
                "kind=decision",
                &["d-last", "d-longer", "d-blank", "d-none", "d-line"],
                7,
            ),
            ("kind=lesson", &["l-dir"], 7),
            ("kind=finding", &["f-in"], 7),
            ("kind=finding&historical=yes", &["f-in", "f-old"], 9),
            ("kind=other", &[], 7),
            ("run=r%2F1", &["d-last", "d-line"], 7),
            (
                "run=r%2F1&historical=yes",
                &["d-last", "d-line", "d-old"],
                9,
            ),
            ("run=100%25%20%3Cr%3E", &["f-in"], 7),
            ("run=r", &[], 7),
            ("outside=yes", &["d-longer", "d-none"], 7),
            ("unrecorded=yes", &["d-blank", "l-dir"], 7),
            ("part=src%2Fa.rs", &["d-last", "f-in", "d-line"], 7),
            (
                "part=src%2Fa.rs&historical=yes",
                &["d-last", "f-in", "d-line", "d-old", "f-old"],
                9,
            ),
            ("part=src%2Fa.rs%3A%3AT", &["d-last", "f-in"], 7),
            (
                "part=src",
                &["d-last", "d-longer", "l-dir", "f-in", "d-line"],
                7,
            ),
            ("part=src%2Fcli", &["l-dir"], 7),
            ("part=.%2Fsrc%2Fcli", &["l-dir"], 7),
            (
                "part=src%2F",
                &["d-last", "d-longer", "l-dir", "f-in", "d-line"],
                7,
            ),
            ("part=lib", &[], 7),
            ("no_part=yes", &["d-blank", "d-none"], 7),
            ("part=src&kind=decision&run=r%2F1", &["d-last", "d-line"], 7),
            (
                "no_part=yes&outside=yes&kind=decision&historical=yes",
                &["d-none"],
                9,
            ),
            ("no_part=yes&run=r%2F1", &[], 7),
        ];
        for (query, ids, of) in cases {
            let asked = MemoryAsked::of(&format!("/api/console/memory?{query}"));
            let view = MemoryView::of(&sidecar, &asked);
            let listed: Vec<&str> = view.records.iter().map(|row| row.id.as_str()).collect();
            assert_eq!(listed, *ids, "{query}");
            assert_eq!((view.fit, view.of), (ids.len(), *of), "{query}");
            assert_eq!((view.in_force, view.historical), (7, 2), "{query}");
            assert_eq!(view.runs, ["r/1", "100% <r>"], "{query}");
        }
    }

    /// THE MEMORY'S LIST IS BOUNDED (spec 304): it holds a hundred records beside as many as the request
    /// says are shown already, the newest, and counts every one that fits. What says no number shows none.
    #[test]
    fn the_memorys_list_holds_a_hundred_more_than_are_shown() {
        use crate::test_support::decision;
        let log = |records: usize| {
            let of = |n| decision(serde_json::json!({"id": format!("d-{n}")}));
            memory_of(&(1..=records).map(of).collect::<Vec<_>>())
        };
        // (how many records there are, what the request says is shown, how many are listed)
        let cases = [
            (99, "", 99),
            (100, "", 100),
            (101, "", 100),
            (101, "shown=0", 100),
            (101, "shown=1", 101),
            (202, "shown=100", 200),
            (202, "shown=x", 100),
            (202, "shown=18446744073709551615", 202),
        ];
        for (records, query, listed) in cases {
            let asked = MemoryAsked::of(&format!("/api/console/memory?{query}"));
            let view = MemoryView::of(&log(records), &asked);
            let ids: Vec<String> = view.records.into_iter().map(|row| row.id).collect();
            let newest: Vec<String> = (0..listed).map(|n| format!("d-{}", records - n)).collect();
            assert_eq!(ids, newest, "{records} {query}");
            assert_eq!((view.fit, view.of), (records, records), "{records} {query}");
        }
    }

    /// THE RECORDS OF A PART (spec 304) are those naming the part, whatever line of it they cite, a
    /// place inside it, or the file it is defined in, by its path or by a section or rationale line of it,
    /// and no folder above that and no other definition of it. Those naming the part itself come first and
    /// say so, one that names its file as well among them and once; each group is newest first, a
    /// historical record in its place. The file is told by the id.
    #[test]
    fn a_parts_records_are_those_naming_it_then_what_is_in_it_and_its_file() {
        use crate::contextgraph::TYPE_LESSON_LEARNED;
        use crate::test_support::{decision, ev_value};
        use serde_json::json;
        let rules = |id: &str, places: &[&str]| decision(json!({"id": id, "governs": places}));
        let memory = memory_of(&[
            rules("file", &["src/a.rs:4"]),
            rules("old", &["src/a.rs::T"]),
            rules("method", &["src/a.rs::T::draw"]),
            ev_value(
                TYPE_LESSON_LEARNED,
                json!({"id": "both", "about": ["src/a.rs::T"], "file": "src/a.rs"}),
            ),
            rules("other", &["src/a.rs::Tab", "src"]),
            decision(json!({"id": "new", "governs": ["src/a.rs::T"], "supersedes": "old"})),
            rules("field", &["src/a.rs::T.name"]),
            rules("placeless", &[]),
            rules("doc", &["docs/d.md"]),
            rules("rule", &["Makefile"]),
            rules("idea", &["concept/1/0"]),
        ]);
        type Ids<'a> = &'a [&'a str];
        // (the part, the records naming it, the rest)
        let cases: [(&str, Ids, Ids); 8] = [
            (
                "src/a.rs::T",
                &["new", "both", "old"],
                &["field", "method", "file"],
            ),
            (
                "src/a.rs",
                &["both", "file"],
                &["field", "new", "other", "method", "old"],
            ),
            (
                "src",
                &["other"],
                &["field", "new", "both", "method", "old", "file"],
            ),
            ("src/a.rs::T::draw", &["method"], &["both", "file"]),
            ("src/b.rs", &[], &[]),
            ("docs/d.md#why", &[], &["doc"]),
            ("Makefile::all", &[], &["rule"]),
            ("concept/1/0", &["idea"], &[]),
        ];
        for (id, naming, rest) in cases {
            let view = PartRecordView::listed(&memory, id, 0);
            let listed: Vec<(&str, bool)> = (view.shown.iter())
                .map(|row| (row.record.id.as_str(), row.names_part))
                .collect();
            let want: Vec<(&str, bool)> = (naming.iter().map(|id| (*id, true)))
                .chain(rest.iter().map(|id| (*id, false)))
                .collect();
            assert_eq!(listed, want, "{id}");
            assert_eq!(view.total, want.len(), "{id}");
        }
    }

    /// A PART'S RECORDS ARE LISTED A BOUND AT A TIME: as many as the page already shows and
    /// [`part::LISTED`] more, the newest of them, with how many there are in all.
    #[test]
    fn a_parts_records_are_listed_a_bound_past_what_is_shown() {
        use crate::test_support::decision;
        // (how many records name the part, how many the page shows, how many are listed)
        for (total, shown, listed) in [
            (49, 0, 49),
            (50, 0, 50),
            (51, 0, 50),
            (51, 50, 51),
            (101, 50, 100),
            (101, 100, 101),
            (51, usize::MAX, 51),
        ] {
            let ruling = |nth: usize| {
                decision(serde_json::json!({"id": format!("d-{nth}"), "governs": ["src/a.rs"]}))
            };
            let memory = memory_of(&(0..total).map(ruling).collect::<Vec<_>>());
            let view = PartRecordView::listed(&memory, "src/a.rs", shown);
            let ids: Vec<String> = (view.shown.into_iter()).map(|row| row.record.id).collect();
            let newest: Vec<String> = ((total - listed)..total)
                .rev()
                .map(|nth| format!("d-{nth}"))
                .collect();
            assert_eq!((view.total, ids), (total, newest), "{shown} shown");
        }
    }

    /// The status a dash whose run read fails answers to the request head `head`, sent whole.
    fn status_answering(head: &[u8]) -> Option<u16> {
        use std::io::{Read, Write};
        let provider = Arc::new(|_: Option<&str>| -> Result<DashInputs, String> {
            Err("the run read failed".into())
        });
        let graph_provider = |_: Option<&str>, _: Tests, _: f64| Graph::default();
        let calls_provider =
            |_: Option<&str>,
             _: &[String],
             _: crate::contextgraph::Direction,
             _: i64,
             _: &str,
             _: Tests| { crate::contextgraph::CallGraph::default() };
        let instances_provider = Vec::new;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            let Some(request) = read_request(conn).unwrap() else {
                return; // refused
            };
            handle_conn(
                request,
                &provider,
                &no_state_graph,
                &unmerged,
                &Arc::new(graph_provider),
                &calls_provider,
                &instances_provider,
                &Arc::new(runs_unread),
                &Arc::new(owed_unread),
                &Arc::new(run_unread),
                &workflow_unread,
                &words_unread,
                &part_unread,
                &Arc::new(memory_unread),
                &Arc::new(places_unread),
                3,
                |_, _| "rigger-run".to_string(),
                "origin/main",
                "a project",
            )
            .unwrap();
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(head).unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        server.join().unwrap();
        resp.strip_prefix("HTTP/1.1 ")
            .and_then(|r| r.get(..3))
            .and_then(|code| code.parse().ok())
    }

    /// A request head that fills [`MAX_REQUEST_HEAD`] exactly and never ends.
    fn unending_head() -> Vec<u8> {
        let mut head = b"GET / HTTP/1.1\r\nX-Pad: ".to_vec();
        head.resize(MAX_REQUEST_HEAD as usize, b'a');
        head
    }

    /// GIVEN the dash on loopback, WHEN a request names a `Host` that is not this machine's
    /// loopback, THEN it answers 403 before any route or provider, the stream included; a loopback
    /// name with any port, in any case, or no `Host` at all, is served; and a head that fills its
    /// bound without ending answers 431.
    #[test]
    fn only_a_loopback_host_and_a_bounded_head_are_served() {
        let rows: [(&str, Option<&str>, u16); 9] = [
            ("/api/state", Some("evil.example"), 403),
            ("/api/console/stream", Some("evil.example:7420"), 403),
            ("/", Some("localhost.evil.example"), 403),
            ("/", Some("127.0.0.1.evil.example:7420"), 403),
            ("/", Some("localhost"), 200),
            ("/", Some("127.0.0.1:7420"), 200),
            ("/", Some("[::1]:7420"), 200),
            ("/", Some("LocalHost:7420"), 200),
            ("/", None, 200),
        ];
        for (target, host, status) in rows {
            let host = host.map_or(String::new(), |h| format!("Host: {h}\r\n"));
            let head = format!("GET {target} HTTP/1.1\r\n{host}\r\n");
            assert_eq!(status_answering(head.as_bytes()), Some(status), "{head:?}");
        }
        assert_eq!(status_answering(&unending_head()), Some(431));
    }

    /// GIVEN a dash whose read of the run fails, WHEN `/api/graph` is asked for the overview, a
    /// seed that is a graph node, and a seed that is a unit, THEN the overview and the node answer
    /// 200 from the graph alone, and only the unit, which reads the run to be re-pointed onto its
    /// content, answers the store failure's 500.
    #[test]
    fn a_failed_run_read_fails_only_the_graph_views_that_read_the_run() {
        use std::io::{Read, Write};
        // (request target, status, what the body holds)
        let rows = [
            ("/api/graph", 200, "\"clusters\""),
            ("/api/graph?seed=a&depth=1", 200, "\"id\":\"a\""),
            (
                "/api/graph?seed=u1",
                500,
                "dash: reading the store failed: the run read failed",
            ),
        ];
        for (target, status, holds) in rows {
            let provider = Arc::new(|_: Option<&str>| -> Result<DashInputs, String> {
                Err("the run read failed".into())
            });
            let graph_provider =
                |_: Option<&str>, _: Tests, _: f64| -> Graph { tiered_chain_graph() };
            let calls_provider =
                |_: Option<&str>,
                 _: &[String],
                 _: crate::contextgraph::Direction,
                 _: i64,
                 _: &str,
                 _: Tests| { crate::contextgraph::CallGraph::default() };
            let instances_provider = Vec::new;
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (conn, _) = listener.accept().unwrap();
                handle_conn(
                    read_request(conn).unwrap().unwrap(),
                    &provider,
                    &no_state_graph,
                    &unmerged,
                    &Arc::new(graph_provider),
                    &calls_provider,
                    &instances_provider,
                    &Arc::new(runs_unread),
                    &Arc::new(owed_unread),
                    &Arc::new(run_unread),
                    &workflow_unread,
                    &words_unread,
                    &part_unread,
                    &Arc::new(memory_unread),
                    &Arc::new(places_unread),
                    3,
                    |_, _| "rigger-run".to_string(),
                    "origin/main",
                    "a project",
                )
                .unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            (client
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes()))
            .unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            server.join().unwrap();
            let answered = resp
                .strip_prefix("HTTP/1.1 ")
                .and_then(|r| r.get(..3))
                .and_then(|code| code.parse::<u16>().ok());
            let body = resp.split("\r\n\r\n").nth(1).unwrap_or_default();
            assert_eq!(
                (answered, body.contains(holds)),
                (Some(status), true),
                "{target}: {resp}"
            );
        }
    }

    /// The explorer offers a "Show tests" toggle in its static header, cycling the filter
    /// exclude -> include -> only, and every `/api/graph` fetch carries the choice through the one
    /// graph fetch, `graphFetch`, which builds its URL with `apiUrl`, so no view reads past it.
    #[test]
    fn explorer_offers_a_show_tests_toggle() {
        let page = live_page();
        for needle in [
            r#"id="kgteststoggle""#,
            "Show tests",
            r#"return kept === "include" || kept === "only" ? kept : "exclude";"#,
            r#""tests=" + encodeURIComponent(kgTests)"#,
            "function setTests(",
            "tests_hidden",
        ] {
            assert!(page.contains(needle), "the page lacks {needle}");
        }
        for bypass in [r#"fetch("/api/graph"#, r#"fetch(apiUrl("/api/graph"#] {
            assert!(
                !page.contains(bypass),
                "every graph fetch goes through graphFetch, not {bypass}"
            );
        }
        assert!(
            page.contains(r#"const resp = await fetch(apiUrl(path), { cache: "no-store" });"#),
            "graphFetch builds its URL with apiUrl"
        );
        let fetches = page.matches(r#"graphFetch("/api/graph"#).count();
        assert!(fetches >= 8, "{fetches} graph fetches ride graphFetch");
    }

    /// The explorer's static header states what the graph on show describes: the one graph fetch
    /// reads the label and the error header off every graph reply into it, an error marked so.
    #[test]
    fn the_graph_header_states_what_its_reads_describe() {
        let page = live_page();
        for needle in [
            r#"id="kglabel""#,
            &format!(r#"resp.headers.get("{GRAPH_LABEL_HEADER}")"#),
            &format!(r#"resp.headers.get("{GRAPH_ERROR_HEADER}")"#),
            "decodeURIComponent(error !== null ? error : label)",
            r#"box.classList.toggle("kglabel-error", error !== null)"#,
        ] {
            assert!(page.contains(needle), "the page lacks {needle}");
        }
    }

    /// The run snapshot's decision history states what its graph read describes: the label the
    /// state's graph carries, or the reason it could not be read, marked so.
    #[test]
    fn the_decision_history_states_what_its_graph_read_describes() {
        let page = live_page();
        for needle in [
            r#"id="decisionslabel""#,
            "const read = graph.label || {};",
            r#"readBox.textContent = read.unread !== undefined ? read.unread : (read.read || "");"#,
            r#"readBox.className = read.unread !== undefined ? "kglabel kglabel-error" : "kglabel";"#,
            "readBox.hidden = read.unread === undefined && read.read === undefined;",
        ] {
            assert!(page.contains(needle), "the page lacks {needle}");
        }
    }

    /// `/api/graph` takes `tests=exclude|include|only` (`exclude` when absent) and hands it to the
    /// graph provider, to the directed-call provider too; a value that is none of the three is
    /// refused 400 before either provider is consulted. Each row: the request's target, the status
    /// it answers, and the filters the whole-graph and directed-call providers were opened under.
    #[test]
    fn api_graph_takes_the_tests_parameter() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::Mutex;

        let ask = |target: &str| -> (String, String, Vec<Tests>, Vec<Tests>) {
            let graph_seen = Arc::new(Mutex::new(Vec::new()));
            let calls_seen = Arc::new(Mutex::new(Vec::new()));
            let (g, c) = (Arc::clone(&graph_seen), Arc::clone(&calls_seen));
            let provider = |_: Option<&str>| -> Result<DashInputs, String> {
                Ok((
                    Vec::new(),
                    Vec::new(),
                    HashMap::new(),
                    Questions::none(),
                    None,
                ))
            };
            let graph_provider = move |_: Option<&str>, tests: Tests, _: f64| {
                g.lock().unwrap().push(tests);
                GraphRead {
                    tests_hidden: 4,
                    ..GraphRead::default()
                }
            };
            let calls_provider = move |_: Option<&str>,
                                       _: &[String],
                                       _: crate::contextgraph::Direction,
                                       _: i64,
                                       _: &str,
                                       tests: Tests| {
                c.lock().unwrap().push(tests);
                crate::contextgraph::CallGraph::default()
            };
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let provider = Arc::new(provider);
            let server = std::thread::spawn(move || {
                let (conn, _) = listener.accept().unwrap();
                handle_conn(
                    read_request(conn).unwrap().unwrap(),
                    &provider,
                    &no_state_graph,
                    &unmerged,
                    &Arc::new(graph_provider),
                    &calls_provider,
                    &Vec::new,
                    &Arc::new(runs_unread),
                    &Arc::new(owed_unread),
                    &Arc::new(run_unread),
                    &workflow_unread,
                    &words_unread,
                    &part_unread,
                    &Arc::new(memory_unread),
                    &Arc::new(places_unread),
                    3,
                    |_, _| "rigger-run".to_string(),
                    "origin/main",
                    "a project",
                )
                .unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            client
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
                .unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            server.join().unwrap();
            let status = resp.lines().next().unwrap().to_string();
            let body = resp
                .split("\r\n\r\n")
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let graph_seen = graph_seen.lock().unwrap().clone();
            let calls_seen = calls_seen.lock().unwrap().clone();
            (status, body, graph_seen, calls_seen)
        };
        let ok = "HTTP/1.1 200 OK";
        let refused = "HTTP/1.1 400 Bad Request";
        let cases = [
            ("/api/graph", ok, vec![Tests::Exclude], vec![]),
            ("/api/graph?tests=exclude", ok, vec![Tests::Exclude], vec![]),
            ("/api/graph?tests=include", ok, vec![Tests::Include], vec![]),
            ("/api/graph?tests=only", ok, vec![Tests::Only], vec![]),
            (
                "/api/graph?lens=code&tests=include",
                ok,
                vec![Tests::Include],
                vec![],
            ),
            (
                "/api/graph?view=calls&seed=x&dir=down&tests=only",
                ok,
                vec![],
                vec![Tests::Only],
            ),
            ("/api/graph?tests=some", refused, vec![], vec![]),
            (
                "/api/graph?view=calls&seed=x&tests=",
                refused,
                vec![],
                vec![],
            ),
        ];
        for (target, status, graph, calls) in cases {
            let (got, _, seen_graph, seen_calls) = ask(target);
            assert_eq!(
                (got, seen_graph, seen_calls),
                (status.to_string(), graph, calls),
                "{target}"
            );
        }
        // The count the provider read rides the overview body, from the same read as the graph.
        let (_, body, _, _) = ask("/api/graph?tests=exclude");
        assert!(body.contains(r#""tests_hidden":4"#), "{body}");
    }

    /// A spec named by its whole path is told by its place in the project's folder, matched by whole
    /// names, or by its file's name; one named by its place in the project stands as it is.
    #[test]
    fn a_spec_is_told_with_no_path_on_this_machine() {
        // (the spec as recorded, the path of the project's folder, what is told)
        let cases = [
            ("specs/1-a.md", "/w/p", "specs/1-a.md"),
            ("/w/p/specs/1-a.md", "/w/p", "it/specs/1-a.md"),
            ("/w/p-2/specs/1-a.md", "/w/p", "1-a.md"),
            ("/w/1-a.md", "/w/p", "1-a.md"),
            ("/w/p/../p/specs/1-a.md", "/w/p", "it/specs/1-a.md"),
            ("/w/p/../q/1-a.md", "/w/p", "1-a.md"),
            ("/w/p/specs/1-a.md", "", "1-a.md"),
            ("specs/1-a.md", "", "specs/1-a.md"),
        ];
        for (spec, path, told) in cases {
            assert_eq!(spec_by_name(spec, path, "it"), told, "{spec} in {path:?}");
        }
    }

    /// The polled run snapshot states what the read its decisions and findings were drawn from
    /// describes (spec 6.1), in its body beside them: the label of that open, or why no graph could be
    /// read, and nothing when no store was opened. Each row: what the polled read describes and the
    /// snapshot's `graph.label`.
    #[test]
    fn the_run_snapshot_states_what_its_graph_read_describes() {
        use rigger_domain::code_view::Compared;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        let ask = |read: Option<GraphLabel>| -> (String, serde_json::Value) {
            let provider = Arc::new(|_: Option<&str>| -> Result<DashInputs, String> {
                Ok((
                    Vec::new(),
                    Vec::new(),
                    HashMap::new(),
                    Questions::none(),
                    None,
                ))
            });
            let state_graph = move |_: Option<&str>, _: &[Event]| GraphRead {
                label: read.clone(),
                ..GraphRead::default()
            };
            let graph_provider = |_: Option<&str>, _: Tests, _: f64| GraphRead::default();
            let calls_provider = |_: Option<&str>,
                                  _: &[String],
                                  _: crate::contextgraph::Direction,
                                  _: i64,
                                  _: &str,
                                  _: Tests| CallsRead::default();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (conn, _) = listener.accept().unwrap();
                handle_conn(
                    read_request(conn).unwrap().unwrap(),
                    &provider,
                    &state_graph,
                    &unmerged,
                    &Arc::new(graph_provider),
                    &calls_provider,
                    &Vec::new,
                    &Arc::new(runs_unread),
                    &Arc::new(owed_unread),
                    &Arc::new(run_unread),
                    &workflow_unread,
                    &words_unread,
                    &part_unread,
                    &Arc::new(memory_unread),
                    &Arc::new(places_unread),
                    3,
                    |_, _| "rigger-run".to_string(),
                    "origin/main",
                    "a project",
                )
                .unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            client
                .write_all(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            server.join().unwrap();
            let (head, body) = resp.split_once("\r\n\r\n").expect("a head");
            (head.to_string(), serde_json::from_str(body).unwrap())
        };
        let described = GraphLabel::Read(Label {
            describes: "c1".to_string(),
            worktree: "/w".to_string(),
            compared: Compared::Overlaid(1),
            behind: None,
            withheld: 0,
        });
        let unread = GraphLabel::Unread("no graph has been built at g.db".to_string());
        let cases = [
            (
                Some(described),
                serde_json::json!({"read": "describes /w (c1 + 1 file); groupings describe c1"}),
            ),
            (
                Some(unread),
                serde_json::json!({"unread": "no graph has been built at g.db"}),
            ),
            (None, serde_json::Value::Null),
        ];
        for (read, expected) in cases {
            let (head, state) = ask(read);
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{head}");
            assert_eq!(state["graph"]["label"], expected);
        }
    }

    /// Every graph view states what the reads behind it describe: the label of each open (spec
    /// 6.1) in one header, the reason a store could not be read in another, so a graph that could
    /// not be read is never an empty graph alone. Each row: the request, what the whole-graph and
    /// directed-call providers read, and the label and error header lines the response carries.
    #[test]
    fn a_graph_view_states_what_its_reads_describe() {
        use rigger_domain::code_view::Compared;
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        let ask = |target: &str, read: Option<GraphLabel>| -> String {
            let provider = Arc::new(|_: Option<&str>| -> Result<DashInputs, String> {
                Ok((
                    Vec::new(),
                    Vec::new(),
                    HashMap::new(),
                    Questions::none(),
                    None,
                ))
            });
            let whole = read.clone();
            // The read withheld `x` alone: a view counts the withheld hits of its own answer.
            let graph_provider = move |_: Option<&str>, _: Tests, _: f64| GraphRead {
                withheld: Graph {
                    nodes: vec![Node {
                        id: "x".to_string(),
                        kind: KIND_CODE_ENTITY.to_string(),
                        attrs: BTreeMap::new(),
                    }],
                    ..Graph::default()
                },
                label: whole.clone(),
                ..GraphRead::default()
            };
            let calls_provider = move |_: Option<&str>,
                                       _: &[String],
                                       _: crate::contextgraph::Direction,
                                       _: i64,
                                       _: &str,
                                       _: Tests| CallsRead {
                label: read.clone(),
                ..CallsRead::default()
            };
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (conn, _) = listener.accept().unwrap();
                handle_conn(
                    read_request(conn).unwrap().unwrap(),
                    &provider,
                    &no_state_graph,
                    &unmerged,
                    &Arc::new(graph_provider),
                    &calls_provider,
                    &Vec::new,
                    &Arc::new(runs_unread),
                    &Arc::new(owed_unread),
                    &Arc::new(run_unread),
                    &workflow_unread,
                    &words_unread,
                    &part_unread,
                    &Arc::new(memory_unread),
                    &Arc::new(places_unread),
                    3,
                    |_, _| "rigger-run".to_string(),
                    "origin/main",
                    "a project",
                )
                .unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            client
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
                .unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            server.join().unwrap();
            resp
        };
        let described = GraphLabel::Read(Label {
            describes: "c1".to_string(),
            worktree: "/w/\u{fc}".to_string(),
            compared: Compared::Uncomparable,
            behind: None,
            withheld: 3,
        });
        let label = "X-Rigger-Graph-Label: describes c1; /w/%C3%BC cannot be compared; 3 withheld";
        // The seed view reaches the one withheld node, `x`, so it states 1 where the overview
        // states the whole read's 3.
        let seeded = "X-Rigger-Graph-Label: describes c1; /w/%C3%BC cannot be compared; 1 withheld";
        let unread = GraphLabel::Unread("the code store cannot be opened: 100%".to_string());
        let error = "X-Rigger-Graph-Error: the code store cannot be opened: 100%25";
        let cases: [(&str, Option<GraphLabel>, Vec<&str>); 6] = [
            ("/api/graph", Some(described.clone()), vec![label]),
            ("/api/graph?seed=x", Some(described.clone()), vec![seeded]),
            ("/api/graph", Some(unread.clone()), vec![error]),
            (
                "/api/graph?view=calls&seed=x&dir=both",
                Some(described),
                vec![label],
            ),
            ("/api/graph?view=calls&seed=x", Some(unread), vec![error]),
            ("/api/graph", None, vec![]),
        ];
        for (target, read, lines) in cases {
            let resp = ask(target, read);
            let (head, _) = resp.split_once("\r\n\r\n").expect("a head");
            assert!(head.starts_with("HTTP/1.1 200 OK"), "{target}: {head}");
            let stated: Vec<&str> = head
                .lines()
                .filter(|l| l.starts_with("X-Rigger-Graph-"))
                .collect();
            assert_eq!(stated, lines, "{target}");
        }
    }

    /// The read-only guard also holds over a real socket: a POST is refused 405 and the
    /// provider is never even consulted (it would panic if called), proving no request can
    /// reach a mutation path.
    #[test]
    fn a_post_over_a_real_socket_is_refused_without_touching_the_store() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};

        let provider = |_instance: Option<&str>| -> Result<DashInputs, String> {
            panic!("a non-GET request must never read the store");
        };
        let graph_provider = |_instance: Option<&str>, _tests: Tests, _: f64| -> Graph {
            panic!("a non-GET request must never open the graph projection");
        };
        let calls_provider = |_: Option<&str>,
                              _: &[String],
                              _: crate::contextgraph::Direction,
                              _: i64,
                              _: &str,
                              _: Tests|
         -> crate::contextgraph::CallGraph {
            panic!("a non-GET request must never open the calls projection");
        };
        let instances_provider = || -> Vec<InstanceView> {
            panic!("a non-GET request must never read the instance registry");
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let provider = Arc::new(provider);
        let server = std::thread::spawn(move || {
            let (conn, _) = listener.accept().unwrap();
            handle_conn(
                read_request(conn).unwrap().unwrap(),
                &provider,
                &no_state_graph,
                &unmerged,
                &Arc::new(graph_provider),
                &calls_provider,
                &instances_provider,
                &Arc::new(runs_unread),
                &Arc::new(owed_unread),
                &Arc::new(run_unread),
                &workflow_unread,
                &words_unread,
                &part_unread,
                &Arc::new(memory_unread),
                &Arc::new(places_unread),
                3,
                |_, _| "rigger-run".to_string(),
                "origin/main",
                "a project",
            )
            .unwrap();
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"POST /api/state HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        server.join().unwrap();

        assert!(
            resp.starts_with("HTTP/1.1 405"),
            "a write method is refused read-only:\n{resp}"
        );
    }

    /// Spec 45, criterion 1 (the PROVIDER SPLIT): `/api/graph` reads through a SEPARATE,
    /// lazy graph provider that is opened ONLY when a graph request arrives - a `/api/state`
    /// (or `/api/events`) request must NEVER consult it, so the 1.5s state poll no longer
    /// rides a whole-graph read. A spy graph provider counts each time it is consulted:
    /// after `/api/state` and `/api/events` the count stays 0; a `/api/graph` request opens it
    /// exactly once and the served body is derived from the graph the provider yields (not the
    /// polled tuple's run-seeded graph). This drives the real `serve` -> `handle_conn` -> `route`
    /// socket path, so it proves the split at the served boundary the pure `route` test is blind to.
    #[test]
    fn the_graph_provider_is_consulted_only_on_graph_requests_not_the_state_poll() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // The polled provider: the cheap run-scoped inputs `/api/state` and `/api/events` ride.
        let provider = |_instance: Option<&str>| -> Result<DashInputs, String> {
            Ok((
                Vec::new(),
                Vec::new(),
                HashMap::new(),
                Questions::none(),
                None,
            ))
        };

        // The SEPARATE whole-graph provider: it counts every consultation and yields a fixture
        // graph carrying one node, so a graph request produces a graph-derived body while the
        // count proves it was opened ONLY on that request.
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_for_provider = Arc::clone(&hits);
        let graph_provider = move |_instance: Option<&str>, _tests: Tests, _: f64| -> Graph {
            hits_for_provider.fetch_add(1, Ordering::SeqCst);
            Graph {
                nodes: vec![Node {
                    id: "seed-node".to_string(),
                    kind: KIND_UNIT.to_string(),
                    attrs: BTreeMap::new(),
                }],
                edges: Vec::new(),
            }
        };
        let graph_provider = Arc::new(graph_provider);

        // A call view is not exercised here (no request carries `view=calls`), so the calls
        // provider must never be consulted; a plain empty walk keeps the wiring complete.
        let calls_provider =
            |_: Option<&str>,
             _: &[String],
             _: crate::contextgraph::Direction,
             _: i64,
             _: &str,
             _: Tests| { crate::contextgraph::CallGraph::default() };
        let instances_provider = Vec::new;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let provider = Arc::new(provider);
        // A bounded accept loop (three requests) so the server thread joins deterministically.
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (conn, _) = listener.accept().unwrap();
                handle_conn(
                    read_request(conn).unwrap().unwrap(),
                    &provider,
                    &no_state_graph,
                    &unmerged,
                    &graph_provider,
                    &calls_provider,
                    &instances_provider,
                    &Arc::new(runs_unread),
                    &Arc::new(owed_unread),
                    &Arc::new(run_unread),
                    &workflow_unread,
                    &words_unread,
                    &part_unread,
                    &Arc::new(memory_unread),
                    &Arc::new(places_unread),
                    3,
                    |_, _| "rigger-run".to_string(),
                    "origin/main",
                    "a project",
                )
                .unwrap();
            }
        });

        let get = |path: &str| -> String {
            let mut client = TcpStream::connect(addr).unwrap();
            client
                .write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
                .unwrap();
            let mut resp = String::new();
            client.read_to_string(&mut resp).unwrap();
            resp
        };

        // The state poll must NOT open the whole-graph projection.
        let state = get("/api/state");
        assert!(
            state.starts_with("HTTP/1.1 200 OK"),
            "the state poll is served: {state}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "a /api/state request must NOT consult the whole-graph provider"
        );

        // Nor must the events feed.
        let events = get("/api/events");
        assert!(
            events.starts_with("HTTP/1.1 200 OK"),
            "the events feed is served: {events}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            0,
            "a /api/events request must NOT consult the whole-graph provider"
        );

        // A graph request DOES consult it - exactly once - and the body is graph-derived.
        let graph = get("/api/graph?seed=seed-node&depth=1");
        server.join().unwrap();
        assert!(
            graph.starts_with("HTTP/1.1 200 OK"),
            "the graph route is served: {graph}"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "a /api/graph request opens the whole-graph projection exactly once"
        );
        let body = graph
            .split("\r\n\r\n")
            .nth(1)
            .expect("a graph response body");
        assert!(
            body.contains("seed-node"),
            "the graph body is derived from the graph provider's projection, not the polled \
             run-seeded graph: {body}"
        );
    }

    /// A graph request reads the polled run inputs (the run's events, progress and liveness) only
    /// when its answer needs the run's events: a seed that is no node of the graph, re-pointed
    /// onto a unit's content. Every other graph view answers from the graph provider alone, while
    /// the state poll still reads the polled inputs once. Of the paths that read them, only the
    /// state poll draws the run-seeded graph.
    #[test]
    fn a_graph_request_reads_the_polled_run_inputs_only_to_re_point_a_unit_seed() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::{AtomicUsize, Ordering};

        // (target, polled run reads, run-seeded graph draws)
        let cases: [(&str, usize, usize); 10] = [
            ("/api/graph", 0, 0),
            ("/api/graph?tests=include", 0, 0),
            ("/api/graph?tests=only", 0, 0),
            ("/api/graph?seed=seed-node&depth=1", 0, 0),
            ("/api/graph?seed=u-unit&depth=1", 1, 0),
            ("/api/state", 1, 1),
            ("/api/state?instance=x", 1, 1),
            ("/api/events", 1, 0),
            ("/api/console/snapshot", 1, 0),
            ("/api/console/agents", 1, 0),
        ];
        for (target, expected, expected_drawn) in cases {
            let polled = Arc::new(AtomicUsize::new(0));
            let polled_by_provider = Arc::clone(&polled);
            let provider = Arc::new(move |_: Option<&str>| -> Result<DashInputs, String> {
                polled_by_provider.fetch_add(1, Ordering::SeqCst);
                Ok((
                    Vec::new(),
                    Vec::new(),
                    HashMap::new(),
                    Questions::none(),
                    None,
                ))
            });
            let drawn = AtomicUsize::new(0);
            let state_graph = |_: Option<&str>, _: &[Event]| {
                drawn.fetch_add(1, Ordering::SeqCst);
                GraphRead::default()
            };
            let graph_provider = |_: Option<&str>, _: Tests, _: f64| -> Graph {
                Graph {
                    nodes: vec![Node {
                        id: "seed-node".to_string(),
                        kind: KIND_UNIT.to_string(),
                        attrs: BTreeMap::new(),
                    }],
                    edges: Vec::new(),
                }
            };
            let calls_provider =
                |_: Option<&str>,
                 _: &[String],
                 _: crate::contextgraph::Direction,
                 _: i64,
                 _: &str,
                 _: Tests| { crate::contextgraph::CallGraph::default() };
            let instances_provider = Vec::new;
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = listener.local_addr().unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let (conn, _) = listener.accept().unwrap();
                    handle_conn(
                        read_request(conn).unwrap().unwrap(),
                        &provider,
                        &state_graph,
                        &unmerged,
                        &Arc::new(graph_provider),
                        &calls_provider,
                        &instances_provider,
                        &Arc::new(runs_unread),
                        &Arc::new(owed_unread),
                        &Arc::new(run_unread),
                        &workflow_unread,
                        &words_unread,
                        &part_unread,
                        &Arc::new(memory_unread),
                        &Arc::new(places_unread),
                        3,
                        |_, _| "rigger-run".to_string(),
                        "origin/main",
                        "a project",
                    )
                    .unwrap();
                });
                let mut client = TcpStream::connect(addr).unwrap();
                client
                    .write_all(
                        format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes(),
                    )
                    .unwrap();
                let mut resp = String::new();
                client.read_to_string(&mut resp).unwrap();
                assert!(
                    resp.starts_with("HTTP/1.1 200 OK"),
                    "{target} is served: {resp}"
                );
            });
            assert_eq!(
                (polled.load(Ordering::SeqCst), drawn.load(Ordering::SeqCst)),
                (expected, expected_drawn),
                "{target}: polled run reads, run-seeded graph draws"
            );
        }
    }

    /// GIVEN an open console stream, WHEN it has polled the run inputs several times, THEN it
    /// has drawn the run-seeded graph none of them: only the state poll draws one.
    #[test]
    fn a_console_stream_poll_draws_no_run_graph() {
        use std::io::{BufRead, BufReader, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let polled = Arc::new(AtomicUsize::new(0));
        let polled_by_provider = Arc::clone(&polled);
        let provider = Arc::new(move |_: Option<&str>| -> Result<DashInputs, String> {
            polled_by_provider.fetch_add(1, Ordering::SeqCst);
            Ok((
                Vec::new(),
                Vec::new(),
                HashMap::new(),
                Questions::none(),
                None,
            ))
        });
        let drawn = AtomicUsize::new(0);
        let state_graph = |_: Option<&str>, _: &[Event]| {
            drawn.fetch_add(1, Ordering::SeqCst);
            GraphRead::default()
        };
        let graph_provider = |_: Option<&str>, _: Tests, _: f64| Graph::default();
        let calls_provider =
            |_: Option<&str>,
             _: &[String],
             _: crate::contextgraph::Direction,
             _: i64,
             _: &str,
             _: Tests| { crate::contextgraph::CallGraph::default() };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .write_all(b"GET /api/console/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let (conn, _) = listener.accept().unwrap();
        handle_conn(
            read_request(conn).unwrap().unwrap(),
            &provider,
            &state_graph,
            &unmerged,
            &Arc::new(graph_provider),
            &calls_provider,
            &Vec::new,
            &Arc::new(runs_unread),
            &Arc::new(owed_unread),
            &Arc::new(run_unread),
            &workflow_unread,
            &words_unread,
            &part_unread,
            &Arc::new(memory_unread),
            &Arc::new(places_unread),
            3,
            |_, _| "rigger-run".to_string(),
            "origin/main",
            "a project",
        )
        .unwrap();
        let mut status = String::new();
        BufReader::new(&client).read_line(&mut status).unwrap();
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        let deadline = Instant::now() + Duration::from_secs(30);
        while polled.load(Ordering::SeqCst) < 3 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            (
                polled.load(Ordering::SeqCst) >= 3,
                drawn.load(Ordering::SeqCst)
            ),
            (true, 0),
            "the stream polled the run inputs, and drew no run-seeded graph"
        );
    }

    // --- Spec 39, criterion 1: the per-project dash marker + idempotency decision ---

    #[test]
    fn dash_marker_round_trips_through_its_on_disk_record() {
        let m = DashMarker {
            port: 7431,
            pid: 12345,
        };
        assert_eq!(
            DashMarker::parse(&m.serialize()),
            Some(m),
            "a marker must survive serialize -> parse unchanged"
        );
    }

    #[test]
    fn dash_marker_parse_rejects_a_malformed_record() {
        // A corrupt/truncated marker reads as "no dash recorded" (None) rather than trusting
        // garbage.
        assert_eq!(DashMarker::parse(""), None, "empty is not a marker");
        assert_eq!(
            DashMarker::parse("7431"),
            None,
            "a port alone is not a marker"
        );
        assert_eq!(
            DashMarker::parse("not-a-port\n123"),
            None,
            "a non-numeric port is not a marker"
        );
        assert_eq!(
            DashMarker::parse("7431\nnot-a-pid"),
            None,
            "a non-numeric pid is not a marker"
        );
    }

    #[test]
    fn dash_marker_reads_none_for_an_absent_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dash.marker");
        assert_eq!(
            DashMarker::read(&path),
            None,
            "an absent marker file reads as no dash recorded"
        );
        let m = DashMarker {
            port: 7440,
            pid: 99,
        };
        m.write(&path).unwrap();
        assert_eq!(
            DashMarker::read(&path),
            Some(m),
            "a written marker reads back verbatim"
        );
    }

    // --- Spec 62, criterion 3: HELD-PORT DIAGNOSIS ---

    #[test]
    fn format_held_port_always_names_the_address_even_with_no_holder() {
        let addr: SocketAddr = "127.0.0.1:7450".parse().unwrap();
        let msg = format_held_port(addr, None);
        assert!(
            msg.contains("127.0.0.1:7450"),
            "the held address must always appear, even when the holder is undiscoverable; \
             got: {msg}"
        );
        assert!(
            !msg.to_lowercase().contains("resume"),
            "an undiscoverable holder must never invent a stopped-listener diagnosis; got: {msg}"
        );
    }

    #[test]
    fn format_held_port_names_the_pid_and_state_for_a_running_holder() {
        let addr: SocketAddr = "127.0.0.1:7451".parse().unwrap();
        let msg = format_held_port(addr, Some((4242, Some('R'))));
        assert!(msg.contains("127.0.0.1:7451"), "got: {msg}");
        assert!(
            msg.contains("4242"),
            "must name the holder's pid; got: {msg}"
        );
        assert!(
            msg.contains('R'),
            "must name the discoverable state; got: {msg}"
        );
        assert!(
            !msg.to_lowercase().contains("resume"),
            "a running (non-stopped) holder must not get the stopped-listener diagnosis; \
             got: {msg}"
        );
    }

    #[test]
    fn format_held_port_names_the_pid_alone_when_its_state_is_not_discoverable() {
        let addr: SocketAddr = "127.0.0.1:7452".parse().unwrap();
        let msg = format_held_port(addr, Some((4343, None)));
        assert!(msg.contains("127.0.0.1:7452"), "got: {msg}");
        assert!(
            msg.contains("4343"),
            "must still name the holder's pid; got: {msg}"
        );
    }

    #[test]
    fn format_held_port_gives_the_stopped_listener_diagnosis_naming_resume_or_kill() {
        for state in ['T', 't'] {
            let addr: SocketAddr = "127.0.0.1:7453".parse().unwrap();
            let msg = format_held_port(addr, Some((5454, Some(state))));
            assert!(msg.contains("127.0.0.1:7453"), "got: {msg}");
            assert!(
                msg.contains("5454"),
                "must name the stopped holder's pid; got: {msg}"
            );
            let lower = msg.to_lowercase();
            assert!(
                lower.contains("resume") && lower.contains("kill"),
                "a stopped ({state:?}) holder must name resume-or-kill explicitly; got: {msg}"
            );
        }
    }

    #[test]
    fn pid_holding_port_finds_the_pid_of_a_listener_bound_in_this_process() {
        if !Path::new("/proc").is_dir() {
            return;
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(
            pid_holding_port(port),
            Some(std::process::id()),
            "the process interface must find THIS process as the holder of its own listener"
        );
        drop(listener);
    }

    #[test]
    fn pid_holding_port_is_none_for_a_port_nothing_is_listening_on() {
        if !Path::new("/proc").is_dir() {
            return;
        }
        // Learn a free port and release it - nothing rebinds it, so no /proc/net/tcp row
        // should name it.
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(
            pid_holding_port(port),
            None,
            "an unheld port must have no holder"
        );
    }

    /// With a real listener bound in this process, `describe(addr)` names this test process's
    /// own pid as the holder of `addr`. Checked as the exact `by pid {N}` attribution phrase,
    /// not a raw pid-string substring test: this project's mandatory pid-namespace test sandbox
    /// (.cargo/pidns-runner.sh, every test binary here runs AS PID 1 of its own fresh namespace)
    /// makes a raw substring check vacuous, since "1" trivially matches inside the loopback
    /// address "127.0.0.1" regardless of what the message actually reports.
    fn assert_names_this_process_as_holder(describe: impl Fn(SocketAddr) -> String) {
        if !Path::new("/proc").is_dir() {
            return;
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let msg = describe(addr);
        assert!(
            msg.contains(&format!("by pid {}", std::process::id())),
            "must name this test process's own pid as the holder; got: {msg}"
        );
        assert!(msg.contains(&addr.to_string()), "got: {msg}");
        drop(listener);
    }

    crate::test_cases! {
        describe_held_port_names_this_process_when_it_holds_the_port_itself:
            assert_names_this_process_as_holder(describe_held_port);
        /// Spec 62 round 3 fix (adj-u62c3r2-verdict-reject-non-addrinuse-mislabel): unlike
        /// [`describe_held_port`] (whose one production caller, `cmd_dash`, only ever reaches it
        /// AFTER the OS has already confirmed `AddrInUse`, so a `None` holder there still means a
        /// genuine-but-unattributed conflict), [`describe_held_port_if_confirmed`] is defined in
        /// terms of [`held_port_holder`] (round 4), which independently confirms occupancy through
        /// the process interface before naming a holder rather than trusting any caller's
        /// precondition - it must never promote an unconfirmed holder to a claim regardless of who
        /// calls it, so a caller whose bind attempt runs in a detached child with no observable
        /// `io::Error` at all (no
        /// upstream confirmation of its own to lean on) can use [`held_port_holder`] directly
        /// without weakening this gate. A port a real listener holds must still resolve `Some`, naming
        /// this test process's own pid.
        describe_held_port_if_confirmed_names_the_holder_when_independently_confirmed:
            assert_names_this_process_as_holder(|addr| {
                describe_held_port_if_confirmed(addr)
                    .expect("a port a real listener holds must resolve Some, not None")
            });
    }

    /// Spec 62 round 3 fix (adj-u62c3r2-verdict-reject-non-addrinuse-mislabel): the defect the
    /// adjudicator reproduced - a bind failure unrelated to any real conflict (permission error,
    /// slow machine, config problem) getting the false "already in use" framing anyway. A port
    /// NOTHING holds must resolve `None`, giving the caller nothing to falsely claim.
    #[test]
    fn describe_held_port_if_confirmed_is_none_when_nothing_holds_the_port() {
        if !Path::new("/proc").is_dir() {
            return;
        }
        let addr: SocketAddr = {
            let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap()
        };
        // The listener above is already dropped by the time this line runs - nothing rebinds
        // its port, so no /proc/net/tcp row should name a holder.
        assert_eq!(
            describe_held_port_if_confirmed(addr),
            None,
            "a port nothing holds must never be described as held - the exact false-positive \
             this round's fix exists to close"
        );
    }

    /// A holder that accepts the probe's connection but never answers reads as unresponsive;
    /// a port nothing listens on reads as not serving - the two are never conflated.
    #[test]
    fn dash_answer_on_tells_a_silent_holder_from_an_empty_port() {
        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let held_port = held.local_addr().unwrap().port();
        assert_eq!(dash_answer_on(held_port), DashAnswer::Unresponsive);
        drop(held);
        assert_eq!(dash_answer_on(held_port), DashAnswer::NotServing);
    }

    /// A signal delivered to the probing thread mid-read ends a read that has a receive timeout
    /// early with `Interrupted`, whatever the signal - such a read is never restarted - and a
    /// process that spawns children gets one whenever a child's exit notice is queued while its
    /// spawning thread blocks signals. The read is taken again inside the same window, so the
    /// answer that then arrives decides, never the interruption.
    #[test]
    fn an_interrupted_probe_read_is_read_again_inside_the_window() {
        let answer = format!("HTTP/1.1 200 OK\r\n{DASH_HEADER}: 1\r\n\r\n").into_bytes();
        let mut reads = std::collections::VecDeque::from([
            Err(io::Error::from(io::ErrorKind::Interrupted)),
            Ok(answer.clone()),
        ]);
        let head = read_probe_head(
            |buf: &mut [u8], _remaining| match reads.pop_front() {
                Some(Ok(bytes)) => {
                    buf[..bytes.len()].copy_from_slice(&bytes);
                    Ok(bytes.len())
                }
                Some(Err(e)) => Err(e),
                None => Ok(0),
            },
            |_| false,
        );
        assert_eq!(
            head.ok(),
            Some(answer),
            "an interrupted read is read again, and the dash's answer is what the probe returns"
        );
    }

    /// The probe's one error classification, which every step of the probe reads its error
    /// through: an error the peer caused proves nothing serves the port, a timeout is a holder
    /// that is alive but silent, and any other error is the probe itself failing - a local
    /// failure of the probing process (no descriptor, file slot or source port left, no buffer
    /// space or memory, a denied or interrupted call) that proves nothing about the dash, so it
    /// carries its error text instead of reading as a gone dash.
    #[test]
    fn a_probe_error_reads_as_the_peer_a_silent_holder_or_the_probe_failing() {
        use std::io::ErrorKind as Kind;
        for kind in [
            Kind::ConnectionRefused,
            Kind::ConnectionReset,
            Kind::ConnectionAborted,
            Kind::BrokenPipe,
        ] {
            assert_eq!(
                classify_probe_error(io::Error::from(kind)),
                ProbeMiss::Refused,
                "{kind:?} comes from the peer"
            );
        }
        for kind in [Kind::TimedOut, Kind::WouldBlock] {
            assert_eq!(
                classify_probe_error(io::Error::from(kind)),
                ProbeMiss::Silent,
                "{kind:?} is a holder that did not answer in time"
            );
        }
        // EMFILE, ENFILE, EADDRNOTAVAIL and ENOBUFS, numbered as on Linux.
        let local = [24, 23, 99, 105].map(io::Error::from_raw_os_error);
        let kinds = [Kind::OutOfMemory, Kind::PermissionDenied, Kind::Interrupted];
        for error in local.into_iter().chain(kinds.map(io::Error::from)) {
            let text = error.to_string();
            assert_eq!(
                classify_probe_error(error),
                ProbeMiss::Failed(text.clone()),
                "{text} is the probe failing, never proof the dash is gone"
            );
        }
    }

    /// A probe that failed proved nothing about the port, so its answer is neither serving nor
    /// gone and carries the failure's text; a refusal and a silent holder keep their answers.
    #[test]
    fn a_failed_probe_answers_neither_serving_nor_gone() {
        let error = "Too many open files (os error 24)".to_string();
        assert_eq!(
            ProbeMiss::Failed(error.clone()).answer(),
            DashAnswer::ProbeFailed(error)
        );
        assert_eq!(ProbeMiss::Refused.answer(), DashAnswer::NotServing);
        assert_eq!(ProbeMiss::Silent.answer(), DashAnswer::Unresponsive);
    }

    #[test]
    fn dash_status_probes_a_url_with_no_marker_and_catches_a_marker_that_lies() {
        let m = DashMarker {
            port: 7442,
            pid: 4242,
        };
        let url = "http://127.0.0.1:7442/".to_string();

        // No URL ever recorded -> Absent, and the probe is never even consulted (nothing to
        // verify).
        assert_eq!(
            dash_status(None, Some(m), |_| panic!(
                "must not probe when there is no recorded URL"
            )),
            DashStatus::Absent,
            "no recorded dash -> Absent"
        );

        // A recorded URL with NO marker beside it (what a run leaves once it reaps its dash) is
        // judged by its own port's answer, with no pid to name.
        let error = "Too many open files (os error 24)".to_string();
        for (answer, expected) in [
            (DashAnswer::Serving, DashStatus::Serving(url.clone())),
            (DashAnswer::NotServing, DashStatus::NotServing { pid: None }),
            (
                DashAnswer::Unresponsive,
                DashStatus::Unresponsive {
                    url: url.clone(),
                    pid: None,
                },
            ),
            (
                DashAnswer::ProbeFailed(error.clone()),
                DashStatus::ProbeFailed {
                    url: url.clone(),
                    pid: None,
                    error,
                },
            ),
        ] {
            assert_eq!(
                dash_status(Some(url.clone()), None, |p| {
                    assert_eq!(p, 7442, "must probe the recorded url's own port");
                    answer.clone()
                }),
                expected,
                "with no marker, {answer:?} on the url's port"
            );
        }

        // A URL with no port to probe (never one rigger writes) is shown as recorded, marker
        // or not.
        for marker in [None, Some(m)] {
            assert_eq!(
                dash_status(Some("not-a-url".to_string()), marker, |_| panic!(
                    "there is no port to probe"
                )),
                DashStatus::Serving("not-a-url".to_string()),
                "an unparseable URL with marker {marker:?}"
            );
        }

        // A MATCHING marker whose port the probe PROVES is serving -> the URL is trusted.
        assert_eq!(
            dash_status(Some(url.clone()), Some(m), |p| {
                assert_eq!(p, 7442, "must probe the matching marker's own port");
                DashAnswer::Serving
            }),
            DashStatus::Serving(url.clone()),
            "a marker proven serving -> the recorded URL is trusted"
        );

        // A MATCHING marker whose port the probe PROVES is NOT serving -> the lie this
        // criterion closes: no URL, just the pid the matching marker names.
        assert_eq!(
            dash_status(Some(url.clone()), Some(m), |p| {
                assert_eq!(p, 7442, "must probe the matching marker's own port");
                DashAnswer::NotServing
            }),
            DashStatus::NotServing { pid: Some(4242) },
            "a marker proven dead -> not serving, naming its pid"
        );

        // A MATCHING marker whose port is held but does not answer within the probe window ->
        // unresponsive (busy), never dead: the URL and the pid are both named.
        assert_eq!(
            dash_status(Some(url.clone()), Some(m), |_| DashAnswer::Unresponsive),
            DashStatus::Unresponsive {
                url: url.clone(),
                pid: Some(4242),
            },
            "a held port that does not answer in the window -> unresponsive, not dead"
        );

        // A MATCHING marker whose port the probe could not reach because the probe itself
        // failed -> that failure, with its error text: nothing proved the dash busy or gone.
        let error = "Too many open files (os error 24)".to_string();
        assert_eq!(
            dash_status(Some(url.clone()), Some(m), |_| DashAnswer::ProbeFailed(
                error.clone()
            )),
            DashStatus::ProbeFailed {
                url: url.clone(),
                pid: Some(4242),
                error,
            },
            "a probe that failed locally -> its failure is reported, never busy and never dead"
        );
    }

    /// Round 5 (adj-u62c1r4-verdict-reject-sentinel-pid-leaks-to-status,
    /// sdet-u62c1r4-unattributed-pid-sentinel-renders-as-a-fabricated-dead-pid): a marker
    /// carrying [`UNATTRIBUTED_PID`] (spec 62 round 4's documented sentinel, recorded when a
    /// port was confirmed serving but the real serving process could not be identified) names no
    /// real process. Before this fix, `dash_status` handed that raw `0` straight through into
    /// `NotServing { pid: Some(0) }`, which every display site then printed as "marker names dead
    /// pid 0" - a literal lie, since `0` was never assigned to, or the pid of, any real process.
    /// This proves `dash_status` itself filters it to `None` at the point it constructs
    /// `NotServing`, so it renders identically to the already-correct no-matching-marker case.
    #[test]
    fn dash_status_never_names_the_unattributed_pid_sentinel_as_a_dead_process() {
        let sentinel = DashMarker {
            port: 7442,
            pid: UNATTRIBUTED_PID,
        };
        let url = "http://127.0.0.1:7442/".to_string();

        assert_eq!(
            dash_status(Some(url), Some(sentinel), |p| {
                assert_eq!(p, 7442, "must probe the matching marker's own port");
                DashAnswer::NotServing
            }),
            DashStatus::NotServing { pid: None },
            "a sentinel-pid marker proven dead must name NO pid, not the sentinel value \
             itself - the sentinel was never a real, assigned pid"
        );
    }

    #[test]
    fn url_port_parses_the_recorded_shape_and_rejects_anything_else() {
        assert_eq!(url_port("http://127.0.0.1:7420/"), Some(7420));
        assert_eq!(url_port("http://127.0.0.1:7420"), Some(7420));
        assert_eq!(url_port("http://127.0.0.1:7420/api/state"), Some(7420));
        assert_eq!(url_port(""), None, "empty is not a URL");
        assert_eq!(url_port("not-a-url"), None, "no scheme -> unparseable");
        assert_eq!(
            url_port("http://127.0.0.1/"),
            None,
            "no port at all -> unparseable"
        );
        assert_eq!(
            url_port("http://127.0.0.1:not-a-port/"),
            None,
            "a non-numeric port -> unparseable"
        );
        assert_eq!(
            url_port("http://127.0.0.1:99999/"),
            None,
            "a port past u16::MAX -> unparseable"
        );
    }

    /// Round 2 (adv-u69c4-dash-status-verifies-wrong-port): a marker naming a DIFFERENT port
    /// than the recorded url describes some OTHER dash, not this one - its OWN liveness must
    /// never stand in as proof about the url either direction (that would wrongly vouch for a
    /// dead url, or wrongly hide a genuinely live one).
    ///
    /// Round 3 (adv-u69c4r2-mismatched-marker-still-trusts-a-dead-url): the round-2 fix filtered
    /// a mismatched marker to `None` and fell into the SAME unconditional-trust branch a
    /// genuinely absent marker then used - "nothing to check" - which let a genuinely DEAD url sail
    /// through as trusted whenever a mismatched marker happened to be recorded (empirically
    /// reproduced against the built binary; see the finding). A mismatched marker is a positive
    /// "something is tracked" signal, not "nothing to check": it must trigger a REAL probe of
    /// the url's own port, and never let the marker's own (unrelated) port or pid substitute for
    /// one.
    #[test]
    fn dash_status_probes_the_urls_own_port_when_the_marker_names_a_different_dash() {
        let url = "http://127.0.0.1:7442/".to_string();
        // Names a completely different port (9999) than the url (7442) - and a pid that
        // belongs to that OTHER, unrelated dash, not this url's.
        let mismatched = DashMarker {
            port: 9999,
            pid: 5555,
        };

        // The url's OWN port genuinely answers -> trusted. The probe must be asked about the
        // url's port (7442), never the mismatched marker's unrelated port (9999) - proving the
        // marker's own liveness plays no part in the decision either direction.
        assert_eq!(
            dash_status(Some(url.clone()), Some(mismatched), |p| {
                assert_eq!(
                    p, 7442,
                    "must probe the url's own port, never the mismatched marker's"
                );
                DashAnswer::Serving
            }),
            DashStatus::Serving(url.clone()),
            "a mismatched marker must never suppress a genuinely-alive url"
        );

        // The url's OWN port genuinely does NOT answer -> not serving, with NO pid: the
        // mismatched marker's pid names an unrelated (possibly still-alive) dash and must
        // never be printed as though it belonged to this dead url - the exact lie round 3
        // closes (round 2 left this direction open: a genuinely dead url paired with a
        // mismatched marker sailed through as trusted).
        assert_eq!(
            dash_status(Some(url.clone()), Some(mismatched), |p| {
                assert_eq!(
                    p, 7442,
                    "must probe the url's own port, never the mismatched marker's"
                );
                DashAnswer::NotServing
            }),
            DashStatus::NotServing { pid: None },
            "a mismatched marker must not let a genuinely dead url sail through as trusted"
        );
    }

    #[test]
    fn should_reap_singleton_reaps_only_when_no_registered_instance_is_live() {
        // Spec 50, criterion 5: the machine-level singleton reaps itself ONLY when nothing is
        // registered-and-alive - and never before it has seen its first live instance (the
        // startup-race guard, the direct analogue of spec 39's `run_started`).

        // Startup: the ensuring run has not yet written its registry entry, so the watcher reads
        // ZERO live instances on its first polls. It must NOT reap before that entry lands.
        assert!(
            !should_reap_singleton(0, false, false),
            "a just-ensured singleton that has not yet seen any live instance must not reap"
        );

        // A live instance is registered (this project's run, or any other's): keep serving.
        assert!(
            !should_reap_singleton(1, true, false),
            "one live registered instance keeps the singleton serving"
        );
        // The multi-instance headline: one project's run ending while ANOTHER's is still live
        // leaves the count > 0, so the singleton survives.
        assert!(
            !should_reap_singleton(2, true, false),
            "several live instances keep the singleton serving"
        );

        // Every registered instance's heartbeat has aged past the idle window (so `read_live`
        // pruned them all), the watcher HAS seen a live instance before, and there is no agent
        // liveness signal either: a quiet machine -> reap.
        assert!(
            should_reap_singleton(0, true, false),
            "no live instance, after at least one was seen, reaps the singleton"
        );

        // A count > 0 that was never marked seen cannot occur in the watcher (a non-empty read
        // flips the flag first), but the decision stays safe: a positive count never reaps.
        assert!(
            !should_reap_singleton(1, false, false),
            "a positive live count never reaps regardless of the seen flag"
        );
    }

    #[test]
    fn should_reap_singleton_never_reaps_while_a_fresh_agent_liveness_signal_is_present() {
        // Spec 62, criterion 5 (SINGLETON SURVIVES LIVE WORK, OWNS the idle judgment): the
        // reap decision now requires BOTH the registry AND the agent liveness signal to be
        // quiet - a registry that has aged out (empty, but was once seen live) must NOT reap
        // while a fresh in-flight agent liveness marker is present.
        assert!(
            !should_reap_singleton(0, true, true),
            "an aged-out registry with a fresh agent liveness signal must not reap"
        );
        // With BOTH quiet, it reaps exactly as today.
        assert!(
            should_reap_singleton(0, true, false),
            "an aged-out registry with no agent liveness signal reaps exactly as before"
        );
        // A live registered instance keeps serving regardless of the agent signal either way.
        assert!(
            !should_reap_singleton(1, true, false),
            "a live registered instance keeps serving even with no agent liveness signal"
        );
        assert!(
            !should_reap_singleton(1, true, true),
            "a live registered instance plus a live agent signal still keeps serving"
        );
        // The startup-race guard is unchanged: never reaps before any instance has been seen,
        // agent signal or not.
        assert!(
            !should_reap_singleton(0, false, false),
            "the startup guard still holds with no agent signal"
        );
        assert!(
            !should_reap_singleton(0, false, true),
            "the startup guard still holds even with a live agent signal"
        );
    }

    /// Spec 52 c5 (the RENDERING): the served page carries the DIRECTED-CALL layered layout - the
    /// left-to-right DAG behind the SHARED SVG emitter (a barycenter within-layer sweep), the SVG
    /// ARROWHEAD marker definition (which the page did not have before), the DISTINCT back-edge
    /// rendering (a curved return arc), and the FRONTIER expand-and-reseed wiring - plus the entry
    /// affordance that offers the two directed queries from a code-entity node. Visual layout is
    /// outside the gate set (rule 4), so this is a STRUCTURAL guard on the JS that delivers the
    /// rendering, mirroring the sibling exploration-viz page tests: it pins the mechanisms so a later
    /// edit cannot drop the arrowheads, the back-edge distinction, the layered layout, or the
    /// frontier re-seed.
    #[test]
    fn the_page_carries_the_directed_call_layered_render() {
        let page = live_page();

        // The LAYERED layout behind the shared emitter: x by server layer, a within-layer barycenter
        // sweep (average of neighbour positions) - not a second force-layout copy.
        assert!(
            page.contains("function layeredLayout"),
            "the page must carry the layered left-to-right call layout",
        );
        assert!(
            page.contains("barycenter") || page.contains("bary"),
            "the layered layout must order within-layer nodes by a barycenter sweep",
        );
        // The layered layout is drawn through the SAME kgSvg emitter (an injected layout callback),
        // never a second SVG emitter reimplementing circles/lines.
        assert!(
            page.contains("layout: layeredLayout"),
            "the calls view must reuse the shared kgSvg emitter with an injected layered layout",
        );

        // Direction is DRAWN: an SVG arrowhead marker definition (new to the page) and a marker-end
        // on the forward edges.
        assert!(
            page.contains("<marker") && page.contains("marker-end"),
            "the page must define an SVG arrowhead marker and apply it to directed edges",
        );

        // BACK edges (recursion) render DISTINCTLY: a curved return arc (a path with a quadratic
        // segment) carrying a distinguishing class, not just another straight line.
        assert!(
            page.contains("kgline back"),
            "a back edge must carry a distinguishing class so recursion reads distinctly",
        );
        assert!(
            page.contains("edgeBack"),
            "the emitter must render a back edge as a distinct curved arc via edgeBack",
        );

        // FRONTIERS are ACTIONABLE: a frontier node carries its candidates and expands on click, and
        // choosing a candidate RE-SEEDS the call view on it.
        assert!(
            page.contains("data-frontier") && page.contains("data-candidates"),
            "a multi-candidate frontier node must carry its candidate ids for the expand",
        );
        assert!(
            page.contains("data-candidate") && page.contains("function seedCalls"),
            "choosing a frontier candidate must re-seed the directed-call view on it",
        );

        // The call views are REACHABLE from a code-entity node: the neighborhood offers the two
        // directed queries (execution path / call sites) beside it, wired through the delegated
        // listener the exploration views already share.
        assert!(
            page.contains("data-calls-down") && page.contains("data-calls-up"),
            "a code-entity node must offer the two directed queries (execution path / call sites)",
        );
        assert!(
            page.contains("view=calls"),
            "the page must fetch the directed-call views from the c4 route",
        );
        assert!(
            page.contains("function renderKgCalls"),
            "the page must carry the directed-call renderer",
        );

        // HIGH FAN-OUT within a layer caps at the render budget with a "+K more" note, so a
        // widely-called function does not overplot its layer into an unreadable smear.
        assert!(
            page.contains("LAYER_FANOUT_BUDGET") && page.contains("held back"),
            "a layer over the render budget must cap with a '+K more' held-back note",
        );
    }

    /// Spec 52 c4 (the ROUTE): the `/api/graph?view=calls&dir=down|up|both` dispatch. These are the
    /// implementer's inside-out unit tests over the pure builder [`calls_view`] and the dispatch
    /// [`calls_route`] - the CallGraph -> Neighborhood-shaped mapping (signed layers, frontier, back,
    /// the UP sidecar, the `dir=both` merge) and the param parse / provider dispatch / byte-identical
    /// fall-through. The traversal itself is spec 52 c1/c3, proven at the store; here we own only the
    /// route's presentation of it.
    mod calls_route_c4 {
        use super::*;
        use crate::contextgraph::sqlite::Projector;
        use crate::contextgraph::{CallGraph, CallNode, ContextGraph, Direction};
        use crate::test_support::calls_edge;
        use crate::test_support::plain;
        use crate::test_support::{facts_view, planted_file, view_graph};

        /// One reached call node with a store-side (non-negative) hop `layer` and an optional
        /// multi-candidate `frontier`, as the traversal returns it.
        fn cnode(id: &str, layer: i64, frontier: Option<Vec<String>>) -> CallNode {
            CallNode {
                node: Node {
                    id: id.to_string(),
                    kind: KIND_CODE_ENTITY.to_string(),
                    attrs: BTreeMap::new(),
                },
                layer,
                frontier,
            }
        }

        fn layer_of(v: &Neighborhood, id: &str) -> Option<i64> {
            v.nodes.iter().find(|n| n.id == id).and_then(|n| n.layer)
        }
        fn ids(v: &Neighborhood) -> Vec<String> {
            v.nodes.iter().map(|n| n.id.clone()).collect()
        }

        /// DOWN: the callee layers stay POSITIVE (seed at the left), the frontier candidate ids ride
        /// through verbatim, a recursion edge keeps its back marker, and the nodes emit in (layer, id)
        /// order. The DOWN execution path carries NO referenced-but-not-called sidecar.
        #[test]
        fn calls_view_down_signs_callees_positive_and_carries_frontier_and_back() {
            let down = CallGraph {
                nodes: vec![
                    cnode("f.rs::s", 0, None),
                    cnode("f.rs::a", 1, None),
                    cnode(
                        "f.rs::fr",
                        1,
                        Some(vec!["a.rs::t".to_string(), "b.rs::t".to_string()]),
                    ),
                ],
                edges: vec![
                    calls_edge("f.rs::s", "f.rs::a", false),
                    calls_edge("f.rs::s", "f.rs::fr", false),
                    calls_edge("f.rs::a", "f.rs::s", true), // recursion: a back edge
                ],
                referenced_not_called: Vec::new(),
            };
            let v = calls_view(Some(&down), None, "f.rs::s", 5);

            assert_eq!(
                v.dir.as_deref(),
                Some("down"),
                "the body echoes the direction"
            );
            assert!(
                v.referenced_not_called.is_empty(),
                "a DOWN walk carries no referenced-but-not-called sidecar",
            );
            // Callees are POSITIVE, seed 0 - so the renderer draws the seed at the LEFT.
            assert_eq!(layer_of(&v, "f.rs::s"), Some(0));
            assert_eq!(layer_of(&v, "f.rs::a"), Some(1));
            assert_eq!(layer_of(&v, "f.rs::fr"), Some(1));
            // The frontier candidate ids ride through verbatim on the frontier node.
            let fr = v.nodes.iter().find(|n| n.id == "f.rs::fr").unwrap();
            assert_eq!(
                fr.frontier,
                Some(vec!["a.rs::t".to_string(), "b.rs::t".to_string()]),
            );
            assert_eq!(
                v.nodes.iter().filter(|n| n.frontier.is_some()).count(),
                1,
                "exactly the one multi-candidate node is a frontier",
            );
            // The recursion edge is marked back; the forward edges are not.
            let back = |from: &str, to: &str| {
                v.edges
                    .iter()
                    .find(|e| e.from == from && e.to == to)
                    .map(|e| e.back)
            };
            assert_eq!(back("f.rs::a", "f.rs::s"), Some(true));
            assert_eq!(back("f.rs::s", "f.rs::a"), Some(false));
            // Nodes emit in (layer, id) order: layer 0 (s), then layer 1 id-sorted (a, fr).
            assert_eq!(ids(&v), vec!["f.rs::s", "f.rs::a", "f.rs::fr"]);
        }

        /// UP: the caller layers are NEGATED (so the renderer draws the seed at the RIGHT), and the
        /// referenced-but-not-called sidecar rides through as flat FILE nodes.
        #[test]
        fn calls_view_up_negates_callers_and_carries_the_referenced_sidecar() {
            let up = CallGraph {
                nodes: vec![cnode("a.rs::t", 0, None), cnode("b.rs::c", 1, None)],
                edges: vec![calls_edge("b.rs::c", "a.rs::t", false)],
                referenced_not_called: vec![plain("d.rs", KIND_FILE)],
            };
            let v = calls_view(None, Some(&up), "a.rs::t", 5);

            assert_eq!(v.dir.as_deref(), Some("up"));
            assert_eq!(layer_of(&v, "a.rs::t"), Some(0), "the seed stays at 0");
            assert_eq!(
                layer_of(&v, "b.rs::c"),
                Some(-1),
                "a caller is NEGATED so the seed draws at the right",
            );
            let refd: Vec<&str> = v
                .referenced_not_called
                .iter()
                .map(|n| n.id.as_str())
                .collect();
            assert_eq!(
                refd,
                vec!["d.rs"],
                "the UP sidecar carries the import-only file"
            );
            assert!(
                v.referenced_not_called.iter().all(|n| n.kind == KIND_FILE),
                "every sidecar entry is a FILE node",
            );
            // (layer, id) order: the caller (-1) sorts before the seed (0).
            assert_eq!(ids(&v), vec!["b.rs::c", "a.rs::t"]);
            // The caller edge keeps the real CALLS direction onto the seed.
            assert_eq!(
                v.edges
                    .iter()
                    .map(|e| (e.from.as_str(), e.to.as_str()))
                    .collect::<Vec<_>>(),
                vec![("b.rs::c", "a.rs::t")],
            );
        }

        /// BOTH: the seed is centered at 0, callees to the RIGHT (positive), callers to the LEFT
        /// (negative), the shared seed deduped to ONE node, edges deduped by (from, to, rel), and the
        /// UP sidecar carried - one "flow through this function" body from the two walks.
        #[test]
        fn calls_view_both_centers_the_seed_with_callees_right_and_callers_left() {
            let down = CallGraph {
                nodes: vec![cnode("m.rs::s", 0, None), cnode("m.rs::callee", 1, None)],
                edges: vec![calls_edge("m.rs::s", "m.rs::callee", false)],
                referenced_not_called: Vec::new(),
            };
            let up = CallGraph {
                nodes: vec![cnode("m.rs::s", 0, None), cnode("m.rs::caller", 1, None)],
                edges: vec![calls_edge("m.rs::caller", "m.rs::s", false)],
                referenced_not_called: vec![plain("z.rs", KIND_FILE)],
            };
            let v = calls_view(Some(&down), Some(&up), "m.rs::s", 5);

            assert_eq!(v.dir.as_deref(), Some("both"));
            assert_eq!(layer_of(&v, "m.rs::s"), Some(0), "the seed is centered");
            assert_eq!(
                layer_of(&v, "m.rs::callee"),
                Some(1),
                "a callee sits to the RIGHT (positive)",
            );
            assert_eq!(
                layer_of(&v, "m.rs::caller"),
                Some(-1),
                "a caller sits to the LEFT (negative)",
            );
            assert_eq!(
                v.nodes.iter().filter(|n| n.id == "m.rs::s").count(),
                1,
                "the shared seed is deduped to a single node across the two walks",
            );
            // Both edges are present, deduped by (from, to, rel), in (from, to, rel) order.
            assert_eq!(
                v.edges
                    .iter()
                    .map(|e| (e.from.as_str(), e.to.as_str()))
                    .collect::<Vec<_>>(),
                vec![("m.rs::caller", "m.rs::s"), ("m.rs::s", "m.rs::callee")],
            );
            assert_eq!(
                v.referenced_not_called
                    .iter()
                    .map(|n| n.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["z.rs"],
                "the UP sidecar rides through on a both walk",
            );
            // (layer, id) order: caller(-1), seed(0), callee(1).
            assert_eq!(ids(&v), vec!["m.rs::caller", "m.rs::s", "m.rs::callee"]);
        }

        /// A plain neighborhood is BYTE-IDENTICAL after the additive fields (spec 52 c4 constraint):
        /// none of `layer` / `frontier` / `back` / `dir` / `referenced_not_called` serialize when a
        /// view is not a call view, so the serialized neighborhood carries exactly its original keys.
        #[test]
        fn a_plain_neighborhood_omits_every_additive_call_field() {
            let graph = Graph {
                nodes: vec![
                    Node {
                        id: "a".to_string(),
                        kind: KIND_UNIT.to_string(),
                        attrs: BTreeMap::new(),
                    },
                    Node {
                        id: "b".to_string(),
                        kind: KIND_UNIT.to_string(),
                        attrs: BTreeMap::new(),
                    },
                ],
                edges: vec![Edge {
                    from: "a".to_string(),
                    to: "b".to_string(),
                    rel: REL_REFERENCES.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: 0,
                    tier: TIER_EXTRACTED.into(),
                }],
            };
            let body = graph_json(&graph, "a", &["a".to_string()], 1, None, None).unwrap();
            for absent in [
                "\"layer\"",
                "\"frontier\"",
                "\"back\"",
                "\"dir\"",
                "referenced_not_called",
            ] {
                assert!(
                    !body.contains(absent),
                    "a plain neighborhood must not serialize the additive call field {absent}: {body}",
                );
            }
        }

        /// The dispatch: `view=calls` runs the store-side traversal through the provider and returns
        /// its layered body; an absent `view` DECLINES (so `handle_conn` falls through to the
        /// byte-identical neighborhood). Drives the REAL `ContextGraph::calls` through a store-backed
        /// provider closure, so it proves the route wired the direction/seed onto the traversal.
        #[test]
        fn calls_route_runs_the_traversal_for_view_calls_and_declines_otherwise() {
            let p = Projector::open(":memory:", "test").unwrap();
            let view = facts_view(vec![
                planted_file("src/a.rs", &[("callee", "function")], &[], &[]),
                planted_file(
                    "src/c.rs",
                    &[("caller", "function")],
                    &[("caller", "callee")],
                    &[],
                ),
            ]);
            let cp = |_inst: Option<&str>,
                      seed: &[String],
                      dir: Direction,
                      depth: i64,
                      floor: &str,
                      _tests: Tests|
             -> CallGraph {
                ContextGraph::calls(&view_graph(&p, &view), seed, dir, depth, floor)
                    .unwrap_or_default()
            };

            // No view=calls: the dispatch declines so the neighborhood path runs unchanged.
            assert!(
                calls_route(None, "/api/graph?seed=src/c.rs::caller&depth=2", &cp).is_none(),
                "a request with no view=calls is not a call view",
            );

            // view=calls&dir=down: the DOWN walk resolves the cross-file callee onto its definition.
            let resp = calls_route(
                None,
                "/api/graph?view=calls&dir=down&seed=src%2Fc.rs%3A%3Acaller&depth=5",
                &cp,
            )
            .expect("view=calls dispatches to the traversal");
            assert_eq!(resp.status, 200);
            let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
            assert_eq!(v["dir"], "down");
            assert_eq!(
                v["seed"], "src/c.rs::caller",
                "the body echoes the decoded seed"
            );
            let node_ids: Vec<&str> = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["id"].as_str().unwrap())
                .collect();
            assert!(
                node_ids.contains(&"src/c.rs::caller") && node_ids.contains(&"src/a.rs::callee"),
                "the DOWN walk resolved the cross-file callee onto its definition: {node_ids:?}",
            );
            let callee = v["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == "src/a.rs::callee")
                .unwrap();
            assert_eq!(
                callee["layer"], 1,
                "the callee sits at layer 1 (seed at the left)"
            );
        }

        /// `depth=` is clamped and `tier=` is the floor (defaulting to `inferred`): a spy provider
        /// records the (depth, floor) the route passed it, so the clamp / default is pinned without a
        /// store. `dir` defaults to `down`, so a bare `view=calls` calls the provider once.
        #[test]
        fn calls_route_clamps_depth_and_defaults_the_tier_floor() {
            use std::cell::RefCell;
            let seen: RefCell<Vec<(i64, String)>> = RefCell::new(Vec::new());
            let cp = |_inst: Option<&str>,
                      _seed: &[String],
                      _dir: Direction,
                      depth: i64,
                      floor: &str,
                      _tests: Tests|
             -> CallGraph {
                seen.borrow_mut().push((depth, floor.to_string()));
                CallGraph::default()
            };

            // Absent depth -> the neighborhood default; absent tier -> the resolvable inferred floor.
            let _ = calls_route(None, "/api/graph?view=calls&seed=x", &cp);
            assert_eq!(
                seen.borrow()[0],
                (DEFAULT_GRAPH_DEPTH, TIER_INFERRED.to_string()),
            );

            // An over-large depth is clamped to the ceiling; an explicit tier is the floor verbatim.
            seen.borrow_mut().clear();
            let _ = calls_route(
                None,
                "/api/graph?view=calls&seed=x&depth=9999&tier=ambiguous",
                &cp,
            );
            assert_eq!(seen.borrow()[0], (MAX_GRAPH_DEPTH, "ambiguous".to_string()));
        }

        /// `dir=both` calls the provider TWICE (once per direction) and merges; `dir=down` / `dir=up`
        /// call it once each - so the route asks the traversal for exactly the sides it draws.
        #[test]
        fn calls_route_walks_both_directions_for_dir_both() {
            use std::cell::RefCell;
            let dirs: RefCell<Vec<Direction>> = RefCell::new(Vec::new());
            let cp = |_inst: Option<&str>,
                      _seed: &[String],
                      dir: Direction,
                      _depth: i64,
                      _floor: &str,
                      _tests: Tests|
             -> CallGraph {
                dirs.borrow_mut().push(dir);
                CallGraph::default()
            };
            let _ = calls_route(None, "/api/graph?view=calls&dir=both&seed=x", &cp);
            assert_eq!(
                *dirs.borrow(),
                vec![Direction::Down, Direction::Up],
                "dir=both walks BOTH the callees and the callers",
            );
        }
    }
}

/// Spec 55, criterion 3 - the RATIONALE OVERLAY DATA PATH. Inside-out unit tests over the pure
/// [`node_rationale`] / [`rationale_batch`] surface and the `/api/graph?explain=` route branch: the
/// per-node query returns the decisions/findings/lessons attached to a node (CONTENT only,
/// deterministically ordered), a node with no rationale returns none, and the batch endpoint covers a
/// set of visible nodes in one request. This criterion OWNS the overlay data. The served-boundary
/// proof (one real HTTP GET over `dash::serve_on`) lives in `tests/rationale_overlay_data.rs`.
#[cfg(test)]
mod rationale_overlay_c3 {
    use super::*;
    use crate::contextgraph::{
        KIND_CODE_ENTITY, KIND_FILE, KIND_HANDBOOK_RULE, KIND_LESSON, REL_ABOUT, REL_GOVERNS,
    };
    use crate::test_support::edge_valid_to;
    use crate::test_support::summarized_node as node;

    /// A finding content node carrying the run-machinery attribution (`by` reviewer + `unit`)
    /// ALONGSIDE its `summary`, so a test can prove the leaf drops the machinery and keeps only the
    /// content.
    fn finding_node(id: &str, summary: &str, by: &str, unit: &str) -> Node {
        Node {
            id: id.to_string(),
            kind: KIND_FINDING.to_string(),
            attrs: BTreeMap::from([
                ("summary".to_string(), summary.to_string()),
                ("by".to_string(), by.to_string()),
                ("unit".to_string(), unit.to_string()),
            ]),
        }
    }

    /// The fixture. A target file `shared.rs` carries four live rationale leaves through
    /// `GOVERNS` (decisions) / `ABOUT` (finding, lesson) edges, laid out so the deterministic
    /// `(kind, id)` order is DISCRIMINATING:
    ///
    /// - two decisions `dz` and `da` (added `dz` first) prove the id-secondary sort within a kind;
    /// - a finding `a-find` whose id is lexicographically SMALLER than either decision id proves the
    ///   kind-primary sort (id-only ordering would float `a-find` to the front);
    /// - a lesson `l1`.
    ///
    /// Three NON-leaves also point at `shared.rs`, one per exclusion rule: a `handbook-rule` `hb`
    /// (GOVERNS, wrong kind), an INVALIDATED decision `dgone` (a superseded governing edge), and -
    /// separately - a superseding decision `dnew --SUPERSEDES--> dz` (so `node_rationale(dz)` proves
    /// SUPERSEDES is not rationale). The code entity `shared.rs::foo` carries ONE leaf (`da` governs
    /// it), and `other.rs` carries NONE.
    fn rationale_graph() -> Graph {
        Graph {
            nodes: vec![
                node("shared.rs", KIND_FILE, ""),
                node("shared.rs::foo", KIND_CODE_ENTITY, ""),
                node("other.rs", KIND_FILE, ""),
                node("dz", KIND_DECISION, "decision zed"),
                node("da", KIND_DECISION, "decision ay"),
                node("dnew", KIND_DECISION, "the superseding decision"),
                node("dgone", KIND_DECISION, "the superseded governing decision"),
                finding_node(
                    "a-find",
                    "the finding content",
                    "lens:architecture-reviewer",
                    "u7",
                ),
                node("l1", KIND_LESSON, "the lesson content"),
                node("hb", KIND_HANDBOOK_RULE, "the handbook rule"),
            ],
            edges: vec![
                edge_valid_to("dz", "shared.rs", REL_GOVERNS, TIER_INFERRED, None),
                edge_valid_to("da", "shared.rs", REL_GOVERNS, TIER_INFERRED, None),
                edge_valid_to("a-find", "shared.rs", REL_ABOUT, TIER_INFERRED, None),
                edge_valid_to("l1", "shared.rs", REL_ABOUT, TIER_INFERRED, None),
                // Non-leaves incident to shared.rs, one per exclusion rule.
                edge_valid_to("hb", "shared.rs", REL_GOVERNS, TIER_INFERRED, None), // handbook rule: wrong kind
                edge_valid_to("dgone", "shared.rs", REL_GOVERNS, TIER_INFERRED, Some(5)), // invalidated governing edge
                // A superseding decision points AT dz (so dz's own rationale query sees only this).
                edge_valid_to("dnew", "dz", REL_SUPERSEDES, TIER_INFERRED, None),
                // shared.rs::foo carries exactly one leaf.
                edge_valid_to("da", "shared.rs::foo", REL_GOVERNS, TIER_INFERRED, None),
            ],
        }
    }

    /// One `field` of every leaf, in order.
    fn leaf_fields(leaves: &[RationaleLeaf], field: fn(&RationaleLeaf) -> &String) -> Vec<String> {
        leaves.iter().map(|l| field(l).clone()).collect()
    }

    /// The per-node query returns the decisions/findings/lessons attached to a node, deterministically
    /// ordered by `(kind, id)` - kind first (decisions, then findings, then lessons), id within a
    /// kind. The fixture is laid out so this ONE assertion is load-bearing for BOTH sort keys.
    #[test]
    fn node_rationale_returns_attached_leaves_ordered_by_kind_then_id() {
        let g = rationale_graph();
        let leaves = node_rationale(&g, "shared.rs");
        assert_eq!(
            leaf_fields(&leaves, |l| &l.id),
            vec!["da", "dz", "a-find", "l1"],
            "leaves sort by (kind, id): decisions (da<dz) before findings before lessons - NOT by \
             id alone (which would float a-find first)"
        );
        assert_eq!(
            leaf_fields(&leaves, |l| &l.kind),
            vec!["decision", "decision", "finding", "lesson"],
            "each leaf carries its node kind"
        );
    }

    /// A leaf carries the CONTENT only - id, kind, summary - and NEVER the finding's run-machinery
    /// attribution (`by` reviewer / `unit`). Pinned as the exact serialized shape so a regression that
    /// leaked `by`/`unit` onto the wire reddens.
    #[test]
    fn a_finding_leaf_carries_content_only_never_the_by_or_unit_machinery() {
        let g = rationale_graph();
        let leaves = node_rationale(&g, "shared.rs");
        let find = leaves
            .iter()
            .find(|l| l.id == "a-find")
            .expect("the finding is a leaf of shared.rs");
        assert_eq!(
            find.summary, "the finding content",
            "the leaf keeps the content summary"
        );
        let json = serde_json::to_string(find).expect("a leaf serializes");
        assert_eq!(
            json, r#"{"id":"a-find","kind":"finding","summary":"the finding content"}"#,
            "the leaf is content-only on the wire: id/kind/summary, no by/unit machinery"
        );
        assert!(
            !json.contains("architecture-reviewer")
                && !json.contains("\"by\"")
                && !json.contains("\"unit\"")
                && !json.contains("u7"),
            "no builder-agent attribution surfaces: {json}"
        );
    }

    /// The kind filter excludes a `handbook-rule` even though it reuses `GOVERNS`, and the relation
    /// filter excludes a `SUPERSEDES` edge, so a superseding decision is not reported as its target's
    /// rationale.
    #[test]
    fn a_handbook_rule_and_a_supersedes_edge_are_not_rationale() {
        let g = rationale_graph();
        let shared = node_rationale(&g, "shared.rs");
        assert!(
            !shared.iter().any(|l| l.id == "hb"),
            "a handbook-rule that GOVERNS the node is NOT a decision/finding/lesson leaf: {shared:?}"
        );
        // dz is superseded by dnew (dnew --SUPERSEDES--> dz); the only edge INTO dz is that
        // SUPERSEDES edge, so dz's rationale is empty - a superseding decision is not rationale.
        assert!(
            node_rationale(&g, "dz").is_empty(),
            "a SUPERSEDES edge is not a rationale attachment"
        );
    }

    /// An INVALIDATED (superseded) governing edge is not live rationale: `dgone` GOVERNS `shared.rs`
    /// on an edge whose `valid_to` is set, so it never appears.
    #[test]
    fn an_invalidated_edge_is_not_live_rationale() {
        let g = rationale_graph();
        let leaves = node_rationale(&g, "shared.rs");
        assert!(
            !leaves.iter().any(|l| l.id == "dgone"),
            "a decision reaching the node only through an invalidated edge is not live rationale: \
             {leaves:?}"
        );
    }

    /// A node with no attached decision/finding/lesson returns NONE (empty) - "nodes without
    /// rationale return none".
    #[test]
    fn a_node_without_rationale_returns_none() {
        let g = rationale_graph();
        assert!(
            node_rationale(&g, "other.rs").is_empty(),
            "a node with no attached decision/finding/lesson has no rationale"
        );
        assert!(
            node_rationale(&g, "not-a-node").is_empty(),
            "an unknown id has no rationale (graceful, never an error)"
        );
    }

    /// The batch covers a SET of visible nodes in one call and keeps ONLY the nodes that carry any
    /// rationale, ordered by node id. `other.rs` (no rationale) is absent; `shared.rs` and
    /// `shared.rs::foo` are present with their leaves.
    #[test]
    fn the_batch_covers_the_visible_set_and_keeps_only_nodes_with_rationale() {
        let g = rationale_graph();
        let batch = rationale_batch(
            &g,
            &[
                "other.rs".to_string(),
                "shared.rs".to_string(),
                "shared.rs::foo".to_string(),
            ],
        );
        assert_eq!(
            batch.iter().map(|n| n.node.clone()).collect::<Vec<_>>(),
            vec!["shared.rs", "shared.rs::foo"],
            "only nodes with rationale appear, ordered by node id (other.rs is dropped)"
        );
        assert_eq!(
            leaf_fields(&batch[0].leaves, |l| &l.id),
            vec!["da", "dz", "a-find", "l1"],
            "shared.rs carries its four ordered leaves"
        );
        assert_eq!(
            leaf_fields(&batch[1].leaves, |l| &l.id),
            vec!["da"],
            "shared.rs::foo carries its one leaf"
        );
    }

    /// The batch is DETERMINISTIC regardless of the request's id order and repeats: a shuffled,
    /// duplicated request yields a byte-identical response.
    #[test]
    fn the_batch_is_deterministic_across_request_order_and_dedups() {
        let g = rationale_graph();
        let ordered = rationale_batch(&g, &["shared.rs".to_string(), "shared.rs::foo".to_string()]);
        let shuffled = rationale_batch(
            &g,
            &[
                "shared.rs::foo".to_string(),
                "shared.rs".to_string(),
                "shared.rs".to_string(), // a repeat must not double the node
                "other.rs".to_string(),
            ],
        );
        assert_eq!(
            serde_json::to_string(&RationaleBatch { nodes: ordered }).unwrap(),
            serde_json::to_string(&RationaleBatch { nodes: shuffled }).unwrap(),
            "the batch dedups and sorts, so id order/repeats do not change the bytes"
        );
    }

    /// Drive the `route` in-process: `GET /api/graph?explain=<ids>` returns the rationale batch as a
    /// 200 JSON body in ONE request, covering the visible set. A percent-encoded id (`::` -> `%3A%3A`)
    /// proves the split-then-decode of the comma-separated list.
    #[test]
    fn the_explain_route_returns_the_batch_in_one_request() {
        let g = rationale_graph();
        let resp = route(
            "GET",
            "/api/graph?explain=shared.rs,shared.rs%3A%3Afoo,other.rs",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200, "the explain route answers 200");
        assert!(
            resp.content_type.contains("application/json"),
            "the batch is JSON: {}",
            resp.content_type
        );
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        let json: serde_json::Value =
            serde_json::from_str(&body).expect("the explain body is valid JSON");
        let nodes = json["nodes"].as_array().expect("a nodes array");
        let got: Vec<&str> = nodes.iter().map(|n| n["node"].as_str().unwrap()).collect();
        assert_eq!(
            got,
            vec!["shared.rs", "shared.rs::foo"],
            "the encoded id decodes to shared.rs::foo and other.rs (no rationale) is dropped: {json}"
        );
        // The content crosses the wire and the machinery does not.
        assert!(
            body.contains("the finding content") && body.contains("the lesson content"),
            "leaf content is served: {body}"
        );
        assert!(
            !body.contains("architecture-reviewer") && !body.contains("\"by\""),
            "no builder-agent attribution is served: {body}"
        );
    }

    /// Additive guarantee: with `explain=` ABSENT, `/api/graph` is the existing view - the seeded
    /// neighborhood carries a `seed` and NO rationale `leaves`, and the branch fires ONLY on
    /// `explain=`.
    #[test]
    fn an_absent_explain_leaves_the_graph_route_unchanged() {
        let g = rationale_graph();
        let resp = route(
            "GET",
            "/api/graph?seed=shared.rs&depth=1",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        assert!(
            body.contains("\"seed\""),
            "an explain-less request is the seeded neighborhood: {body}"
        );
        assert!(
            !body.contains("\"leaves\""),
            "the neighborhood carries no rationale batch: {body}"
        );
    }
}

/// Spec 63, criterion 5 - the SUBJECT VIEW's docked MEMORY RAIL. Inside-out unit tests over the
/// pure [`memory_rail`] surface and its wiring into the `/api/graph?seed=` route branch: a
/// subject's governing decisions/findings/concepts, grouped for the panel's rail, computed as a
/// SEPARATE read from the walked neighborhood so listing them never adds a node to the layout.
/// This criterion rides the EXISTING seedGraph/neighborhood click mechanism (spec 30/55)
/// unchanged - it owns only the rail's own content and its non-interference with the neighborhood.
#[cfg(test)]
mod subject_view_c5 {
    use super::*;
    use crate::contextgraph::{KIND_CONCEPT, KIND_FILE, REL_REALIZES, TIER_INFERRED};
    use crate::test_support::edge;
    use crate::test_support::node_with_attrs as node;
    use crate::test_support::subject_graph;

    /// The rail lists the subject's governing decision, its ABOUT finding, and the concept it
    /// REALIZES - and EXCLUDES the lesson: a lesson is build-process memory, not the target
    /// project's design memory the rail exists to surface.
    #[test]
    fn memory_rail_lists_decisions_findings_and_concepts_excluding_lessons() {
        let g = subject_graph();
        let rail = memory_rail(&g, "combat.rs::fire");
        assert_eq!(
            rail.decisions
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>(),
            vec!["d1"],
            "the governing decision is listed: {rail:?}"
        );
        assert_eq!(
            rail.decisions[0].summary, "use the shared authority",
            "the decision leaf carries its content"
        );
        assert_eq!(
            rail.findings
                .iter()
                .map(|f| f.id.as_str())
                .collect::<Vec<_>>(),
            vec!["f1"],
            "the ABOUT finding is listed: {rail:?}"
        );
        assert_eq!(
            rail.concepts
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["concept/combat"],
            "the subject's own REALIZES target is listed as a concept: {rail:?}"
        );
        assert_eq!(
            rail.concepts[0].label, "combat resolution",
            "the concept carries its derived display label"
        );
        assert!(
            !rail
                .decisions
                .iter()
                .chain(rail.findings.iter())
                .any(|leaf| leaf.id == "l1"),
            "the lesson l1 is excluded from BOTH rail buckets: {rail:?}"
        );
    }

    /// A node with no governing memory at all returns an entirely empty rail (every list empty),
    /// never an error - the answer on which the explorer shows no rail.
    #[test]
    fn memory_rail_is_empty_for_a_node_with_no_governing_memory() {
        let g = subject_graph();
        let rail = memory_rail(&g, "other.rs");
        assert!(rail.decisions.is_empty() && rail.findings.is_empty() && rail.concepts.is_empty());
        // An unknown id is just as graceful - never an error.
        let rail = memory_rail(&g, "not-a-node");
        assert!(rail.decisions.is_empty() && rail.findings.is_empty() && rail.concepts.is_empty());
    }

    /// The concept lookup is a LIVE, FROM-`node`, REALIZES-only, concept-target read - each guard
    /// pinned by a fixture edge that would leak through if that ONE guard were dropped:
    /// - `combat.rs::fire` REALIZES `concept/gone` only on an INVALIDATED edge (`valid_to` set) -
    ///   excluded (not live), with NO other edge to `concept/gone` to mask a dropped live-only check;
    /// - `combat.rs::fire` also GOVERNS `d2` (reusing a non-REALIZES relation FROM the queried node)
    ///   - excluded (wrong relation), so `d2` never reads as a concept;
    /// - `combat.rs::fire` REALIZES `not-a-concept` (a plain file) on a live edge - excluded (the
    ///   target is not a `KIND_CONCEPT` node);
    /// - `other.rs` REALIZES `concept/combat` on a live edge - excluded (not FROM the queried node),
    ///   proven here by its ABSENCE rather than by an empty rail (the from-node filter under real
    ///   cross-traffic, not merely an otherwise-empty graph).
    ///
    /// TWO live REALIZES edges from `combat.rs::fire` to the SAME concept `concept/combat` (a
    /// double-fold, a real event-sourced possibility) collapse to ONE `ConceptRef` - the dedup a
    /// `BTreeMap` keyed by id gives, pinned by asserting the result has exactly two entries despite
    /// three live from-node REALIZES edges landing on only two distinct concepts. A concept with an
    /// EMPTY `label` attr falls back to its id, matching [`bucket_label_index`]'s own
    /// `filter(|l| !l.is_empty())` discipline.
    #[test]
    fn memory_rail_concepts_are_live_from_node_realizes_edges_to_a_concept_target_deduped_by_id() {
        let mut g = subject_graph();
        g.nodes.push(node(
            "d2",
            KIND_DECISION,
            &[("summary", "a second decision")],
        ));
        g.nodes.push(node("not-a-concept", KIND_FILE, &[]));
        g.nodes.push(node("concept/unlabeled", KIND_CONCEPT, &[]));
        g.nodes.push(node(
            "concept/gone",
            KIND_CONCEPT,
            &[("label", "a retired concept")],
        ));
        g.edges.push(edge(
            "combat.rs::fire",
            "d2",
            "SOME_OTHER_REL",
            TIER_INFERRED,
        ));
        g.edges.push(edge(
            "combat.rs::fire",
            "not-a-concept",
            REL_REALIZES,
            TIER_INFERRED,
        ));
        g.edges.push(edge(
            "other.rs",
            "concept/combat",
            REL_REALIZES,
            TIER_INFERRED,
        ));
        // A SECOND, genuinely LIVE edge to the SAME concept `subject_graph` already realizes - the
        // dedup fixture (three from-node live REALIZES edges land on only two distinct concepts).
        g.edges.push(edge(
            "combat.rs::fire",
            "concept/combat",
            REL_REALIZES,
            TIER_INFERRED,
        ));
        g.edges.push(edge(
            "combat.rs::fire",
            "concept/unlabeled",
            REL_REALIZES,
            TIER_INFERRED,
        ));
        // `concept/gone`'s ONLY edge from combat.rs::fire is invalidated - no live edge masks it.
        g.edges.push({
            let mut e = edge(
                "combat.rs::fire",
                "concept/gone",
                REL_REALIZES,
                TIER_INFERRED,
            );
            e.valid_to = Some(9);
            e
        });

        let rail = memory_rail(&g, "combat.rs::fire");
        let mut ids: Vec<&str> = rail.concepts.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec!["concept/combat", "concept/unlabeled"],
            "exactly the two LIVE concepts combat.rs::fire REALIZES, each listed ONCE despite three \
             from-node REALIZES edges (deduped) - never d2 (wrong relation), not-a-concept (wrong \
             target kind), or concept/gone (edge invalidated, no live edge to it): {rail:?}"
        );
        let unlabeled = rail
            .concepts
            .iter()
            .find(|c| c.id == "concept/unlabeled")
            .expect("concept/unlabeled is listed");
        assert_eq!(
            unlabeled.label, "concept/unlabeled",
            "an empty/absent label falls back to the concept's own id"
        );
    }

    /// The served `/api/graph?seed=` route carries the seed's memory rail - and listing it adds NO
    /// node to the returned neighborhood: at `depth=0` the walk reaches only the seed itself, yet
    /// the rail still lists the decision/finding/concept reached ONLY through `memory_rail`'s own
    /// separate read, never through the walked `nodes`/`edges`. This is the criterion's own
    /// "without adding nodes to the layout" claim, proven at the wire.
    #[test]
    fn the_seeded_route_carries_memory_without_adding_a_single_node_to_the_neighborhood() {
        let g = subject_graph();
        let resp = route(
            "GET",
            "/api/graph?seed=combat.rs%3A%3Afire&depth=0",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
        let node_ids: Vec<&str> = json["nodes"]
            .as_array()
            .expect("a nodes array")
            .iter()
            .map(|n| n["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            node_ids,
            vec!["combat.rs::fire"],
            "at depth 0 the walked neighborhood is ONLY the seed itself: {body}"
        );
        let mem = &json["memory"];
        assert_eq!(
            mem["decisions"][0]["id"].as_str(),
            Some("d1"),
            "the rail's decision surfaces even though d1 is NOT a walked node: {body}"
        );
        assert_eq!(
            mem["findings"][0]["id"].as_str(),
            Some("f1"),
            "the rail's finding surfaces even though f1 is NOT a walked node: {body}"
        );
        assert_eq!(
            mem["concepts"][0]["id"].as_str(),
            Some("concept/combat"),
            "the rail's concept surfaces even though concept/combat is NOT a walked node: {body}"
        );
        for absent in ["d1", "f1", "concept/combat", "l1"] {
            assert!(
                !node_ids.contains(&absent),
                "the rail never adds a node to the layout: {absent} must not be in nodes: {body}"
            );
        }
    }

    /// Additive guarantee: a cluster DRILL (a different `Neighborhood` producer, spec 42) carries
    /// no `memory` field at all - the rail is wired ONLY into the plain seeded-neighborhood path,
    /// never the drill, so a drill response stays byte-identical to before this criterion.
    #[test]
    fn a_cluster_drill_carries_no_memory_field() {
        let g = subject_graph();
        let resp = route(
            "GET",
            "/api/graph?cluster=other.rs",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        assert!(
            !body.contains("\"memory\""),
            "a drill response carries no memory rail field: {body}"
        );
    }
}

/// Spec 63, criterion 2 - the METADATA CARD. Inside-out unit tests over the pure [`card`] surface
/// and the `/api/graph?card=` route branch: a code-entity subject's card carries its definition
/// file:line, its coupling community, the concepts it REALIZES, and decision/finding COUNTS
/// (spec 63 c5's rail carries the full leaves; the card carries only the chip's count); a file
/// subject's card lists its members (by `query::member_file`) as `top_entities`; a concept subject's card lists
/// its REALIZING members as `top_evidence`. Every field the subject's own taxonomy does not name
/// stays empty/absent - ONE struct serves every lens, never a per-taxonomy card type. The served-
/// boundary + chip-handoff proof lives in `tests/metadata_card_handoff_viz.rs`.
#[cfg(test)]
mod metadata_card_c2 {
    use super::*;
    use crate::contextgraph::{
        KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_CONCEPT, KIND_FILE, REL_ABOUT, REL_CONTAINS,
        REL_GOVERNS, REL_IN_COMMUNITY, REL_REALIZES, TIER_INFERRED,
    };
    use crate::test_support::edge;
    use crate::test_support::node_with_attrs as node;

    /// A code entity `combat.rs::fire` (line 42) carries: a live `IN_COMMUNITY` membership at the
    /// DEFAULT grain (a labelled community), a `REALIZES` edge to a concept, a governing decision,
    /// and an ABOUT finding - one of every taxonomy the card's METADATA rows carry. A single
    /// `calls` edge to a peer entity gives it a non-zero whole-graph degree distinct from any
    /// in-neighborhood count. `other.rs` carries none of it, for the empty case.
    fn card_graph() -> Graph {
        Graph {
            nodes: vec![
                node(
                    "combat.rs::fire",
                    KIND_CODE_ENTITY,
                    &[("name", "fire"), ("kind", "function"), ("line", "42")],
                ),
                node("combat.rs::reload", KIND_CODE_ENTITY, &[("name", "reload")]),
                node("other.rs", KIND_FILE, &[]),
                node(
                    "community/1/3",
                    KIND_COMMUNITY,
                    &[("label", "combat lifecycle")],
                ),
                node(
                    "concept/combat",
                    KIND_CONCEPT,
                    &[("label", "combat resolution")],
                ),
                node(
                    "d1",
                    KIND_DECISION,
                    &[("summary", "use the shared authority")],
                ),
                node("f1", KIND_FINDING, &[("summary", "the finding content")]),
            ],
            edges: vec![
                edge(
                    "combat.rs::fire",
                    "combat.rs::reload",
                    "CALLS",
                    TIER_INFERRED,
                ),
                edge(
                    "combat.rs::fire",
                    "community/1/3",
                    REL_IN_COMMUNITY,
                    TIER_INFERRED,
                ),
                edge(
                    "combat.rs::fire",
                    "concept/combat",
                    REL_REALIZES,
                    TIER_INFERRED,
                ),
                edge("d1", "combat.rs::fire", REL_GOVERNS, TIER_INFERRED),
                edge("f1", "combat.rs::fire", REL_ABOUT, TIER_INFERRED),
            ],
        }
    }

    #[test]
    fn card_of_a_code_entity_carries_file_line_degree_community_concepts_and_memory_counts() {
        let g = card_graph();
        let card = card(&g, "combat.rs::fire").expect("combat.rs::fire is a graph node");
        assert_eq!(card.kind, KIND_CODE_ENTITY);
        assert_eq!(
            card.label, "fire",
            "the label authority reads the name attr"
        );
        assert_eq!(
            card.file.as_deref(),
            Some("combat.rs"),
            "a code entity's file is its id's part before `::`: {card:?}"
        );
        assert_eq!(
            card.line.as_deref(),
            Some("42"),
            "the definition's line attr: {card:?}"
        );
        assert_eq!(
            card.degree, 5,
            "every live edge incident to it counts (CALLS, IN_COMMUNITY, REALIZES, the \
             governing decision's GOVERNS, and the ABOUT finding) - a whole-graph fact, not \
             bounded to any drawn neighborhood: {card:?}"
        );
        assert_eq!(
            card.community.as_deref(),
            Some("combat lifecycle"),
            "the default-grain IN_COMMUNITY target's display label: {card:?}"
        );
        assert_eq!(
            card.concepts
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["concept/combat"],
            "the concepts it REALIZES, reusing memory_rail: {card:?}"
        );
        assert_eq!(card.decisions, 1, "the governing decision COUNT: {card:?}");
        assert_eq!(card.findings, 1, "the ABOUT finding COUNT: {card:?}");
        assert!(
            card.top_entities.is_empty() && card.top_evidence.is_empty(),
            "a code-entity subject names neither files nor concepts as ITS OWN members: {card:?}"
        );
    }

    /// A code entity with no community membership and no `line` attr (a bare cross-file
    /// placeholder) degrades gracefully: `community` and `line` are both `None`, never a panic or
    /// a made-up value.
    #[test]
    fn card_of_a_membership_less_entity_has_no_community_and_no_line() {
        let mut g = card_graph();
        g.nodes.push(node("other.rs::bare", KIND_CODE_ENTITY, &[]));
        let card = card(&g, "other.rs::bare").expect("a graph node, even a bare placeholder");
        assert_eq!(card.community, None);
        assert_eq!(card.line, None);
        assert_eq!(card.file.as_deref(), Some("other.rs"));
        assert_eq!(card.degree, 0);
    }

    /// Spec 86 criterion 2 (PROOF LANDS ON THE CARD): a code entity the fold recorded evidence for
    /// carries `proven_by`/`proof_evidence` straight off its `proven_by`/`proof_evidence` attrs
    /// (decimal-string and JSON-array-shaped-string respectively - see
    /// `contextgraph::sqlite::record_proof`'s own doc for why those are strings, never a bare
    /// number/array).
    #[test]
    fn card_of_a_proven_code_entity_carries_proven_by_and_proof_evidence() {
        let mut g = card_graph();
        g.nodes.push(node(
            "combat.rs::proven",
            KIND_CODE_ENTITY,
            &[
                ("name", "proven"),
                ("proven_by", "2"),
                (
                    "proof_evidence",
                    r#"["tests/combat_test.rs:9","combat.rs:41"]"#,
                ),
            ],
        ));
        let card = card(&g, "combat.rs::proven").expect("combat.rs::proven is a graph node");
        assert_eq!(
            card.proven_by, 2,
            "proven_by parses off the decimal-string attr"
        );
        assert_eq!(
            card.proof_evidence,
            vec![
                "tests/combat_test.rs:9".to_string(),
                "combat.rs:41".to_string()
            ],
            "proof_evidence parses off the JSON-array-shaped-string attr, in fold order"
        );
    }

    /// The explicit "no test reaches this entity" state (spec 86, WHERE PROOF RENDERS): a code
    /// entity carrying no `proven_by`/`proof_evidence` attrs at all (the fixture's own `fire`,
    /// untouched by this criterion) reports `proven_by: 0` and empty evidence, never a panic or a
    /// made-up value - the SAME graceful-absence discipline `card_of_a_membership_less_entity...`
    /// already proves for `community`/`line`.
    #[test]
    fn card_of_an_unproven_code_entity_has_proven_by_zero_and_no_evidence() {
        let g = card_graph();
        let card = card(&g, "combat.rs::fire").expect("combat.rs::fire is a graph node");
        assert_eq!(card.proven_by, 0);
        assert!(card.proof_evidence.is_empty());
    }

    /// A subject pushed onto the card fixture as `(id, kind, attrs)` reports `proven_by: 0`
    /// and no proof evidence.
    fn assert_card_reports_no_proof(id: &str, kind: &str, attrs: &[(&str, &str)]) {
        let mut g = card_graph();
        g.nodes.push(node(id, kind, attrs));
        let card = card(&g, id).expect("the pushed subject is a graph node");
        assert_eq!(
            card.proven_by, 0,
            "{id} must report no proof - proof is a well-formed code-entity-only fact"
        );
        assert!(card.proof_evidence.is_empty());
    }

    crate::test_cases! {
        /// A non-code-entity subject (a file, here) carries no proof of its own - `proven_by`/
        /// `proof_evidence` never read a same-named attr off a differently-kinded node, mirroring the
        /// `file`/`line` gating just above `card`'s own proof-reading branch.
        card_of_a_file_reports_no_proof_of_its_own: assert_card_reports_no_proof(
            "combat.rs",
            KIND_FILE,
            &[("proven_by", "9"), ("proof_evidence", r#"["x.rs:1"]"#)],
        );
        /// A malformed `proof_evidence` attr (never produced by the real fold, but a defensive
        /// contract every attr-reading surface in this codebase honors) degrades to an empty list
        /// rather than panicking - matching `unwrap_or_default()`'s own graceful-degradation idiom
        /// used throughout `card`.
        card_tolerates_a_malformed_proof_evidence_attr: assert_card_reports_no_proof(
            "combat.rs::odd",
            KIND_CODE_ENTITY,
            &[("name", "odd"), ("proof_evidence", "not json")],
        );
    }

    /// A file subject's card lists its members as `top_entities` (reusing
    /// [`member_set`]'s own file dispatch, never a second parallel read) and carries no
    /// `file`/`line`/`community` of its own (those name a CODE-ENTITY's definition site, not a
    /// file's).
    #[test]
    fn card_of_a_file_lists_its_contained_entities_as_top_entities() {
        let mut g = card_graph();
        g.nodes.push(node("combat.rs", KIND_FILE, &[]));
        g.edges.push(edge(
            "combat.rs",
            "combat.rs::fire",
            REL_CONTAINS,
            TIER_INFERRED,
        ));
        g.edges.push(edge(
            "combat.rs",
            "combat.rs::reload",
            REL_CONTAINS,
            TIER_INFERRED,
        ));
        let card = card(&g, "combat.rs").expect("combat.rs is a graph node");
        assert_eq!(card.kind, KIND_FILE);
        let mut ids: Vec<&str> = card.top_entities.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec!["combat.rs::fire", "combat.rs::reload"],
            "top_entities is the file's member set: {card:?}"
        );
        assert!(
            card.top_evidence.is_empty(),
            "a file names no evidence: {card:?}"
        );
        assert_eq!(
            card.file, None,
            "a FILE subject carries no file-of-itself field: {card:?}"
        );
        assert_eq!(card.line, None);
        assert_eq!(
            card.community, None,
            "communities apply to code entities, not files"
        );
    }

    /// A concept subject's card lists the members that REALIZE it as `top_evidence` (again
    /// [`member_set`]'s own concept dispatch), never `top_entities`.
    #[test]
    fn card_of_a_concept_lists_its_realizing_members_as_top_evidence() {
        let g = card_graph();
        let card = card(&g, "concept/combat").expect("concept/combat is a graph node");
        assert_eq!(card.kind, KIND_CONCEPT);
        assert_eq!(
            card.top_evidence
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            vec!["combat.rs::fire"],
            "top_evidence is the concept's REALIZES member set: {card:?}"
        );
        assert!(
            card.top_entities.is_empty(),
            "a concept names no top_entities: {card:?}"
        );
        assert_eq!(
            card.top_evidence[0].kind, KIND_CODE_ENTITY,
            "each top_evidence member carries its OWN kind: {card:?}"
        );
    }

    /// A concept realized by members of DIFFERENT kinds (spec 63 c2's own fix, "Card handoff
    /// ownership is total"): the intent layer folds a file (or any other intent-layer kind)
    /// alongside a code entity into the SAME concept's `REALIZES` membership (concepts.rs's own
    /// primary derivation fixture makes exactly this shape - a `KIND_FILE` node realizing a
    /// concept via `SPECIFIES`), so `top_evidence` must carry EACH member's own kind, never assume
    /// every evidence member is a code entity - the defect a prior round shipped.
    #[test]
    fn card_of_a_concept_carries_each_top_evidence_members_own_kind() {
        let mut g = card_graph();
        g.nodes.push(node("combat.rs", KIND_FILE, &[]));
        g.edges.push(edge(
            "combat.rs",
            "concept/combat",
            REL_REALIZES,
            TIER_INFERRED,
        ));
        let card = card(&g, "concept/combat").expect("concept/combat is a graph node");
        let mut evidence: Vec<(&str, &str)> = card
            .top_evidence
            .iter()
            .map(|e| (e.id.as_str(), e.kind.as_str()))
            .collect();
        evidence.sort_unstable();
        assert_eq!(
            evidence,
            vec![
                ("combat.rs", KIND_FILE),
                ("combat.rs::fire", KIND_CODE_ENTITY),
            ],
            "each top_evidence member carries its OWN kind, not just a code entity's - the field \
             a client needs to route a chip to the referenced node's OWN taxonomy's lens: {card:?}"
        );
    }

    /// A file's `top_entities` also carries each member's own kind (always `code-entity`, since
    /// `query::member_file` names a file for a named code entity alone, spec 119) - the
    /// SAME `CardRef` shape `top_evidence` uses, proven here so the field is not accidentally
    /// scoped to concepts alone.
    #[test]
    fn card_of_a_file_carries_each_top_entity_members_own_kind() {
        let mut g = card_graph();
        g.nodes.push(node("combat.rs", KIND_FILE, &[]));
        g.edges.push(edge(
            "combat.rs",
            "combat.rs::fire",
            REL_CONTAINS,
            TIER_INFERRED,
        ));
        let card = card(&g, "combat.rs").expect("combat.rs is a graph node");
        assert_eq!(
            card.top_entities[0].kind, KIND_CODE_ENTITY,
            "a file's top_entities member carries its own kind too: {card:?}"
        );
    }

    /// An id absent from the graph carries no card - the graceful empty every KG detail read
    /// degrades to, never an error.
    #[test]
    fn card_of_an_unknown_id_is_none() {
        let g = card_graph();
        assert_eq!(card(&g, "not-a-node"), None);
    }

    /// The served `/api/graph?card=<id>` route: a known id's card rides the wire, percent-decoded
    /// like every other `/api/graph` id param; an unknown id serves `{"card":null}` at 200, never
    /// a 404 or 500 - the same graceful-empty contract `explain=` and `seed=` already keep.
    #[test]
    fn the_card_route_serves_a_known_subjects_card_and_null_for_an_unknown_one() {
        let g = card_graph();
        let resp = route(
            "GET",
            "/api/graph?card=combat.rs%3A%3Afire",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
        assert_eq!(
            json["card"]["id"].as_str(),
            Some("combat.rs::fire"),
            "{body}"
        );
        assert_eq!(json["card"]["line"].as_str(), Some("42"), "{body}");

        let resp = route(
            "GET",
            "/api/graph?card=not-a-node",
            &[],
            &g,
            &[],
            &HashMap::new(),
            3,
            "rigger-run",
            "origin/main",
            &[],
        );
        assert_eq!(resp.status, 200);
        let body = String::from_utf8(resp.body).expect("a utf8 body");
        assert_eq!(
            body, "{\"card\":null}",
            "an unknown card subject is a graceful null: {body}"
        );
    }
}

/// The views of a [`Reprojection`] the files re-projection tests compare.
#[cfg(test)]
mod reprojection_views {
    use super::Reprojection;

    /// Each cluster's `(key, count)`, in the re-projection's order.
    pub(super) fn cluster_counts(re: &Reprojection) -> Vec<(&str, usize)> {
        re.clusters
            .iter()
            .map(|c| (c.key.as_str(), c.count))
            .collect()
    }

    /// Each marked-unresolved member's `(id, candidates)`, in the re-projection's order.
    pub(super) fn unresolved_frontiers(re: &Reprojection) -> Vec<(&str, Vec<String>)> {
        re.unresolved
            .iter()
            .map(|u| (u.id.as_str(), u.candidates.clone()))
            .collect()
    }
}

/// Spec 116 criterion 4, A DATA MEMBER IS NO CALL TARGET, at the files re-projection.
#[cfg(test)]
mod call_target_c4 {
    use super::reprojection_views::{cluster_counts, unresolved_frontiers};
    use super::*;
    use crate::test_support::{kinded_def_node, one_community_graph, plain, ONE_COMMUNITY};

    /// A community holds the data member `src/a.rs::x` of kind `member`
    /// and the bare placeholder `src/b.rs::%x`, `src/c.rs` defining the fn `x` when `with_fn`.
    /// `reproject_files` folds the member under its own file and never resolves the
    /// placeholder onto it.
    fn reproject_files_beside_a_member(
        member: &str,
        with_fn: bool,
        files: &[&str],
        unresolved: &[(&str, &[&str])],
    ) {
        let mut g = one_community_graph(
            ONE_COMMUNITY,
            vec![
                kinded_def_node("src/a.rs::x", member),
                plain("src/b.rs::%x", KIND_CODE_ENTITY),
            ],
        );
        if with_fn {
            g.nodes.push(kinded_def_node("src/c.rs::x", "function"));
        }
        let re = reproject(&g, ONE_COMMUNITY, &Lens::Files);
        assert_eq!(
            cluster_counts(&re),
            files.iter().map(|f| (*f, 1)).collect::<Vec<_>>()
        );
        assert_eq!(
            unresolved_frontiers(&re),
            unresolved
                .iter()
                .map(|(id, cands)| (*id, cands.iter().map(|c| c.to_string()).collect()))
                .collect::<Vec<(&str, Vec<String>)>>()
        );
        assert_eq!(re.total, 2);
    }

    crate::test_cases! {
        reproject_files_resolves_no_placeholder_onto_a_field:
            reproject_files_beside_a_member("field", false, &["src/a.rs"], &[("src/b.rs::%x", &[])]);
        reproject_files_resolves_no_placeholder_onto_a_property:
            reproject_files_beside_a_member("property", false, &["src/a.rs"], &[("src/b.rs::%x", &[])]);
        reproject_files_resolves_no_placeholder_onto_a_declaration:
            reproject_files_beside_a_member("declaration", false, &["src/a.rs"], &[("src/b.rs::%x", &[])]);
        reproject_files_resolves_a_placeholder_past_a_field_onto_the_one_fn:
            reproject_files_beside_a_member("field", true, &["src/a.rs", "src/c.rs"], &[]);
        reproject_files_lists_a_constant_beside_a_fn_as_candidates:
            reproject_files_beside_a_member(
                "constant",
                true,
                &["src/a.rs"],
                &[("src/b.rs::%x", &["src/a.rs::x", "src/c.rs::x"])],
            );
    }
}

/// Spec 119 criterion 1, THE LEAF KEYS RESOLUTION, at the files re-projection.
#[cfg(test)]
mod leaf_keys_c1 {
    use super::reprojection_views::cluster_counts;
    use super::*;
    use crate::contextgraph::KIND_FILE;
    use crate::test_support::{
        def_node, empty_named_node, one_community_graph, plain, ONE_COMMUNITY,
    };

    #[test]
    fn reproject_files_resolves_a_placeholder_onto_the_nested_definition_of_its_leaf() {
        // The file member `d.rs` is no placeholder: it folds under itself.
        let g = one_community_graph(
            ONE_COMMUNITY,
            vec![
                def_node("a.rs::T::new", "new"),
                plain("b.rs::%new", KIND_CODE_ENTITY),
                empty_named_node("c.rs::%new"),
                plain("d.rs", KIND_FILE),
            ],
        );
        let re = reproject(&g, ONE_COMMUNITY, &Lens::Files);
        assert_eq!(cluster_counts(&re), vec![("a.rs", 1), ("d.rs", 1)]);
        assert_eq!(re.unresolved, Vec::new());
    }
}

/// Spec 119's member rule at the files re-projection: a placeholder standing in for a member.
#[cfg(test)]
mod stand_in_c1 {
    use super::reprojection_views::{cluster_counts, unresolved_frontiers};
    use super::*;
    use crate::test_support::{def_node, one_community_graph, plain, ONE_COMMUNITY};

    /// One row: the case, the community's members, the definitions outside it, and the counts.
    type StandInCase<'a> = (&'a str, Vec<Node>, Vec<Node>, Vec<(&'a str, usize)>);

    /// Each row: the community's members, the definitions outside it, and the file buckets the
    /// files re-projection counts. A placeholder whose one candidate definition is a member
    /// stands in for it and is not counted again; any other placeholder counts in the bucket it
    /// resolves to, and `total` stays the member set's size.
    #[test]
    fn reproject_files_counts_a_placeholder_standing_in_for_a_member_once() {
        let placeholder = |id: &str| plain(id, KIND_CODE_ENTITY);
        let cases: [StandInCase<'_>; 4] = [
            (
                "a definition and the placeholder resolving to it",
                vec![
                    def_node("src/a.rs::run", "run"),
                    placeholder("src/b.rs::%run"),
                ],
                vec![],
                vec![("src/a.rs", 1)],
            ),
            (
                "two placeholders standing in for one member",
                vec![
                    def_node("src/a.rs::run", "run"),
                    placeholder("src/b.rs::%run"),
                    placeholder("src/c.rs::%run"),
                ],
                vec![],
                vec![("src/a.rs", 1)],
            ),
            (
                "a placeholder whose one candidate is outside the subject",
                vec![
                    def_node("src/a.rs::run", "run"),
                    placeholder("src/b.rs::%helper"),
                ],
                vec![def_node("src/c.rs::helper", "helper")],
                vec![("src/a.rs", 1), ("src/c.rs", 1)],
            ),
            (
                "a placeholder whose one candidate is outside, beside one standing in",
                vec![
                    def_node("src/a.rs::run", "run"),
                    placeholder("src/b.rs::%run"),
                    placeholder("src/b.rs::%helper"),
                ],
                vec![def_node("src/c.rs::helper", "helper")],
                vec![("src/a.rs", 1), ("src/c.rs", 1)],
            ),
        ];
        for (case, members, outside, want) in cases {
            let size = members.len();
            let mut g = one_community_graph(ONE_COMMUNITY, members);
            g.nodes.extend(outside);
            let re = reproject(&g, ONE_COMMUNITY, &Lens::Files);
            assert_eq!(cluster_counts(&re), want, "{case}");
            assert_eq!(unresolved_frontiers(&re), Vec::new(), "{case}");
            assert_eq!(re.total, size, "{case}");
        }
    }
}

/// Spec 119 criterion 13, THE FILE HALF IS ONE READ, at the files re-projection.
#[cfg(test)]
mod file_half_c13 {
    use super::reprojection_views::{cluster_counts, unresolved_frontiers};
    use super::*;
    use crate::contextgraph::{KIND_DECISION, KIND_FILE};
    use crate::test_support::{def_node, one_community_graph, plain, ONE_COMMUNITY};

    /// An extensionless file's definition `Makefile::all` and the placeholder another file
    /// folds for its leaf fold under `Makefile`, counted once since the placeholder stands in for
    /// the definition, a `file` node under its own path whatever its last segment, and a dotted
    /// decision `v1.2-choice` under no file.
    #[test]
    fn reproject_files_folds_an_extensionless_files_entity_under_its_file() {
        let g = one_community_graph(
            ONE_COMMUNITY,
            vec![
                def_node("Makefile::all", "all"),
                plain("src/b.rs::%all", KIND_CODE_ENTITY),
                plain("src/utils/Makefile", KIND_FILE),
                plain("v1.2-choice", KIND_DECISION),
            ],
        );
        let re = reproject(&g, ONE_COMMUNITY, &Lens::Files);
        assert_eq!(
            cluster_counts(&re),
            vec![("Makefile", 1), ("src/utils/Makefile", 1)]
        );
        assert_eq!(unresolved_frontiers(&re), vec![("v1.2-choice", Vec::new())]);
    }
}

/// Spec 117, SEVERAL NARROWED CANDIDATES NEVER PREFER THEIR FILE, at the files re-projection: a
/// placeholder keyed by a qualified name binds by its leaf.
#[cfg(test)]
mod qualified_placeholder_c2 {
    use super::reprojection_views::{cluster_counts, unresolved_frontiers};
    use super::*;
    use crate::test_support::ONE_COMMUNITY;
    use crate::test_support::{def_node, node_with_optional_attrs, one_community_graph};

    /// One row: the case, the `candidates` attribute the placeholder carries, and the file
    /// buckets and marked-unresolved frontiers the files re-projection gives.
    type QualifiedCase<'a> = (
        &'a str,
        Option<&'a str>,
        Vec<(&'a str, usize)>,
        Vec<(&'a str, Vec<String>)>,
    );

    /// Each row: a community holding the placeholder `src/report.rs::%Cube.size` alone, with the
    /// definitions of its leaf `size` outside it. The placeholder keeps those of its leaf its
    /// `candidates` attribute carries, the resolver's down-hop, and every one when it carries
    /// none or one that does not parse: exactly one folds under that definition's file, more are
    /// marked unresolved with those candidates.
    #[test]
    fn reproject_files_binds_a_qualified_placeholder_by_its_leaf_over_its_down_hop() {
        let (area, other, volume) = (
            "src/area.rs::Area::size",
            "src/other.rs::size",
            "src/volume.rs::Volume::size",
        );
        let placeholder = "src/report.rs::%Cube.size";
        let frontier =
            |cands: &[&str]| vec![(placeholder, cands.iter().map(|c| c.to_string()).collect())];
        let cases: [QualifiedCase<'_>; 4] = [
            (
                "a down-hop of two shown definitions: a frontier of those two",
                Some(r#"["src/area.rs::Area::size","src/volume.rs::Volume::size"]"#),
                vec![],
                frontier(&[area, volume]),
            ),
            (
                "a down-hop of one shown definition and one the graph does not hold",
                Some(r#"["src/volume.rs::Volume::size","tests/cube.rs::Cube::size"]"#),
                vec![("src/volume.rs", 1)],
                vec![],
            ),
            (
                "no down-hop carried: every definition of the leaf",
                None,
                vec![],
                frontier(&[area, other, volume]),
            ),
            (
                "a down-hop that does not parse reads as none carried",
                Some("src/area.rs::Area::size"),
                vec![],
                frontier(&[area, other, volume]),
            ),
        ];
        for (case, carried, clusters, unresolved) in cases {
            let ph =
                node_with_optional_attrs(placeholder, KIND_CODE_ENTITY, &[("candidates", carried)]);
            let mut g = one_community_graph(ONE_COMMUNITY, vec![ph]);
            g.nodes
                .extend([area, other, volume].map(|d| def_node(d, "size")));
            let re = reproject(&g, ONE_COMMUNITY, &Lens::Files);
            assert_eq!(cluster_counts(&re), clusters, "{case}");
            assert_eq!(unresolved_frontiers(&re), unresolved, "{case}");
            assert_eq!(re.total, 1, "{case}");
        }
    }
}
