//! Periphery (contract / API / integration) test for spec 94, criterion 2: THE SNAPSHOT AND
//! THE STREAM's stream half, `GET /api/console/stream?since=N`, driven over a REAL socket.
//!
//! `crates/rigger-servers/src/dash.rs`'s own inside-out unit tests prove `is_console_event`/`console_event_wire`
//! and the `/api/console/snapshot` body against the pure `route` function - they never open a
//! socket, so they cannot prove the actual `text/event-stream` wire framing, the `since=`
//! resume, the append-to-delivery latency, or that two connections can be open AT ONCE. This
//! file closes exactly that gap, the same way every other real-socket dash periphery test in
//! this tree does (e.g. `tests/dash_console_wasm_route_periphery.rs`).
//!
//! The stream never subscribes to a live `EventStore`: it re-consults the SAME per-request
//! `provider` closure every other route already reads, on a short poll (`d-u94c2-stream-
//! threading`). These tests exercise that exact contract with a `Mutex`-backed fake store the
//! test itself appends to between reads - proving the SERVED behavior, not a particular
//! backend.
//!
//! `dash` compiles on both the default and `--no-default-features` lanes (nothing here is
//! feature-gated). No reference to any external tool or project; hyphens, never em dashes.
//!
//! THE SNAPSHOT half (the `/api/console/snapshot` bootstrap read) and the STREAM's
//! `liveness`/`heartbeat` frames get the SAME real-socket treatment below: `crates/rigger-servers/src/dash.rs`'s
//! own inside-out unit tests prove the snapshot body and the `is_console_event` filter
//! against the pure `route` function / private helpers, in-process, but never open a socket
//! and never observe the `liveness`/`heartbeat` frames at all (no test anywhere did, before
//! this file). Every test in this file runs `#[serial]` under one shared key: the
//! heartbeat/liveness-cadence tests override the stream's env-tunable poll cadence
//! (`RIGGER_DASH_STREAM_POLL_MS`/`_LIVENESS_MS`/`_HEARTBEAT_MS`), which are process-global -
//! two tests racing with different overrides in the SAME test binary would corrupt each
//! other's timing assumptions, so this file trades a little wall-clock time for that
//! guarantee rather than risk a flaky cross-test interaction.
//!
//! WHAT THE STREAM TELLS OF ITSELF (spec 325), how often it says that it is open and how its read of the
//! run went, is held here too; every other test reads past it, by `read_frame`.
//!
//! THE RUN'S MATTERS (spec 322) are driven over a provider of their own, which answers what a test
//! hands it: what the stream sends of them and how often it asks.
//!
//! THE RUN THE DASH HOLDS from one request to the next (spec 242) is proven by the last tests here,
//! over the built binary's own dash and a real log, a local one and one on a server: a page's
//! snapshot, its stream and its list of agents are those a dash started then gives, and are answered
//! from what was recorded since the last one.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serial_test::serial;

use common::cli::{
    a_silent_agent, clone_at, corrupt_the_store, dash_with, json_at, poison, rewrite_run_stream,
    rigger_db, rigger_file, run_stream_identity, seed_on_the_run, seed_pre_ledger_events,
    temp_rigger_project, this_host, write_store_conn,
};
use common::fixtures::{
    a_shared_log, dated, ev, put_on_a_server, records_the_server_read, run_started, stamped,
    wait_until, with_kurrentdb,
};
use common::served::{
    body_of, http_answer, next_frame, open_stream, open_stream_with_progress_since,
    open_stream_with_query, open_stream_with_query_and_headers, read_any_frame, read_frame,
    send_stream_request, Frame,
};
use rigger::conductor::STREAM;
use rigger::contextgraph::{CallGraph, Direction, Graph};
use rigger::dash::{self, DashInputs, InstanceView, ReapedChild};
use rigger::eventstore::kurrentdb::Store as Server;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::{Event, EventStore, ExpectedRevision};
use rigger::matters::Matter;
use rigger::questions::Waiting;
use rigger::retention::TYPE_GENERATION_INGESTED;
use rigger::run::{META_BASE, META_RUN_ID};
use serde_json::{json, Value};
use std::path::Path;

/// A fake store the test can append to between reads: `events`/`progress`/`liveness` are
/// shared with the `provider` closure `serve_test_dash` builds, so pushing onto them is
/// exactly like a real conductor appending to the real store between two of the stream's
/// own polls.
#[derive(Clone, Default)]
struct FakeStore {
    events: Arc<Mutex<Vec<Event>>>,
    progress: Arc<Mutex<Vec<Event>>>,
    liveness: Arc<Mutex<HashMap<String, u64>>>,
}

/// Append `e` to one of a [`FakeStore`]'s logs at the next position (1-based, like a real
/// store's).
fn append_at_next_position(log: &Mutex<Vec<Event>>, mut e: Event) {
    let mut log = log.lock().unwrap();
    e.position = log.len() as u64 + 1;
    log.push(e);
}

/// Bind an ephemeral loopback listener and serve `dash::serve_on` over it with the given
/// events `provider`, wired to the SAME fixed graph/calls/instances providers and server
/// config every stream test in this file needs (none of them exercise the whole-graph,
/// directed-call, or instance-registry routes). The one place this file spells `serve_on`'s
/// other five arguments, so [`serve_test_dash`], [`serve_multi_instance_dash`] and
/// [`serve_test_dash_over_fixed_events`] share this exact boilerplate rather than each
/// re-implementing it - flagged as near-duplicate by this project's own duplication audit
/// before this fix consolidated them. Never joined: `serve_on` loops for the life of the
/// process, like every other real-socket dash test in this tree.
///
/// Nothing can be told of its run's matters, so no stream of it carries any.
fn serve_dash_with_provider<F>(provider: F) -> std::net::SocketAddr
where
    F: Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
{
    serve_dash_with_matters(provider, |_, _, _| Err("not told here".to_string()))
}

/// [`serve_dash_with_provider`] whose run has the matters `matters` answers.
fn serve_dash_with_matters<F, U>(provider: F, matters: U) -> std::net::SocketAddr
where
    F: Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
    U: Fn(&[Event], &[Event], &BTreeMap<String, Waiting>) -> Result<Vec<Matter>, String>
        + Send
        + Sync
        + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind an ephemeral loopback port");
    let addr = listener.local_addr().expect("learn the bound port");
    let graph_provider =
        |_instance: Option<&str>, _tests: rigger::code_view::Tests, _: f64| Graph::default();
    let calls_provider =
        |_: Option<&str>,
         _: &[String],
         _: Direction,
         _: i64,
         _: &str,
         _tests: rigger::code_view::Tests| CallGraph::default();
    let instances_provider = Vec::<InstanceView>::new;
    std::thread::spawn(move || {
        let _ = dash::serve_on(
            listener,
            provider,
            common::served::no_state_graph,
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
            matters,
            common::served::record_unread,
            3,
            |_, _| "rigger-run".to_string(),
            "origin/main",
            common::served::PROJECT,
        );
    });
    addr
}

/// Bind and serve a fresh `dash::serve_on` backed by `store`, returning the bound address.
fn serve_test_dash(store: FakeStore) -> std::net::SocketAddr {
    serve_dash_with_provider(
        move |_instance: Option<&str>| -> Result<DashInputs, String> {
            Ok((
                store.events.lock().unwrap().clone(),
                store.progress.lock().unwrap().clone(),
                store.liveness.lock().unwrap().clone(),
                dash::Questions::none(),
                None,
            ))
        },
    )
}

/// Bind and serve `dash::serve_on` whose provider selects between DISTINCT named
/// [`FakeStore`]s by the request's `?instance=` selector (spec 50, criterion 3): an exact
/// name match in `named` wins, anything else (absent, empty, or unrecognized) falls back to
/// `default` - mirroring `handle_conn`'s own `instance.as_deref().filter(|s|
/// !s.is_empty())` fallback shape. Lets a test prove a NEW call site (the stream branch's
/// own `?instance=` extraction, threaded across its `std::thread` hand-off into
/// `serve_console_stream`) actually reaches the selected store, the same way
/// [`serve_test_dash`] proves the single-store case.
fn serve_multi_instance_dash(
    default: FakeStore,
    named: &[(&str, FakeStore)],
) -> std::net::SocketAddr {
    let named: Vec<(String, FakeStore)> = named
        .iter()
        .map(|(name, store)| (name.to_string(), store.clone()))
        .collect();
    serve_dash_with_provider(
        move |instance: Option<&str>| -> Result<DashInputs, String> {
            let store = instance
                .and_then(|want| named.iter().find(|(name, _)| name == want))
                .map(|(_, store)| store)
                .unwrap_or(&default);
            Ok((
                store.events.lock().unwrap().clone(),
                store.progress.lock().unwrap().clone(),
                store.liveness.lock().unwrap().clone(),
                dash::Questions::none(),
                None,
            ))
        },
    )
}

/// THE STREAM's type filter + delivery latency: a console event appended AFTER the
/// connection opens reaches the client as an `event` frame carrying rigger-console-wasm's own wire
/// shape, well within the spec's one-second bound; a graph type, a ledger entry of perception
/// appended right alongside it, never does.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_newly_appended_console_event_arrives_as_an_event_frame_and_a_graph_type_never_does() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    let appended_at = Instant::now();
    append_at_next_position(
        &store.events,
        ev("UnitIntegrated", r#"{"id":"u1","commit":"abc123"}"#),
    );
    // A ledger entry of perception sharing the same stream: must NEVER surface as an `event`
    // frame (it would otherwise arrive as frame #2, right behind the console event above).
    append_at_next_position(
        &store.events,
        ev(
            "GenerationIngested",
            r#"{"prefix":"gc","file":"src/dash.rs","generation":"h1","blob":"","excluded":false}"#,
        ),
    );
    // A THIRD console event, so if the ledger entry were (wrongly) emitted, this
    // frame would be #3, not #2 - proving the filter rather than merely proving SOMETHING
    // arrived.
    append_at_next_position(&store.events, ev("UnitEscalated", r#"{"id":"u1"}"#));

    let frame = read_frame(&mut stream).expect("a frame must arrive");
    let elapsed = appended_at.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "an appended console event must reach a connected client within one second \
         (spec 94 c2); took {elapsed:?}"
    );
    assert_eq!(frame.event, "event");
    let data: serde_json::Value = serde_json::from_str(&frame.data).expect("frame data is JSON");
    assert_eq!(data["type"], "UnitIntegrated");
    assert_eq!(data["data"]["commit"], "abc123");
    assert_eq!(data["position"], 1);

    let frame2 = read_frame(&mut stream).expect("a second frame must arrive");
    assert_eq!(frame2.event, "event");
    let data2: serde_json::Value = serde_json::from_str(&frame2.data).expect("frame data is JSON");
    assert_eq!(
        data2["type"], "UnitEscalated",
        "the ledger entry (position 2) must be skipped entirely, not just reordered: \
         {data2:?}"
    );
    assert_eq!(data2["position"], 3);
}

/// A STREAM WITH NOTHING TO SEND IS OPEN AT ONCE (spec 302): a browser tells the page that the
/// stream opened at the first byte of its body, so one comes with the headers - a comment line, which
/// is no frame - and not with the first heartbeat, 15 seconds on. The first record after it is the first
/// frame but those in which the stream tells of itself.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_stream_with_nothing_to_send_opens_with_a_comment_that_is_no_frame() {
    let store = FakeStore::default();
    let mut stream = open_stream(serve_test_dash(store.clone()), 0);
    let mut first = String::new();
    (stream.read_line(&mut first)).expect("a line comes before there is anything to send");
    assert_eq!(first, ":\n");
    append_at_next_position(&store.events, ev("UnitStarted", r#"{"id":"u1"}"#));
    let frame = read_frame(&mut stream).expect("a frame must arrive");
    assert_eq!(
        (frame.event.as_str(), frame.id.as_deref()),
        ("event", Some("1"))
    );
}

/// `console_event_wire`'s additive `recorded_at` field (spec 94 criterion 3,
/// `d-u94c3-wire-event-recorded-at`) reaches a REAL client over the stream's `event` frame -
/// not just `crates/rigger-servers/src/dash.rs`'s own inside-out unit test
/// (`console_event_wire_carries_recorded_at`), which proves the JSON shape against the pure
/// function in isolation and never crosses a socket. `console_event_wire` is the SAME
/// function the snapshot's `events` array serializes with (`crates/rigger-servers/src/dash.rs:2845`), so this one
/// real-socket proof for the stream's `event` frame covers both call sites of the one
/// wire-shaping authority. Proves the wall-clock second `console::scrub_track`'s hour ticks
/// need actually survives real HTTP/SSE framing - the one hop the in-process tests cannot see.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_console_event_frame_carries_recorded_at_as_unix_seconds_over_the_real_stream() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    let mut e = ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#);
    e.recorded_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    append_at_next_position(&store.events, e);

    let frame = read_frame(&mut stream).expect("a frame must arrive");
    assert_eq!(frame.event, "event");
    let data: serde_json::Value = serde_json::from_str(&frame.data).expect("frame data is JSON");
    assert_eq!(
        data["recorded_at"], 1_700_000_000,
        "the stream's event frame must carry the event's real recorded_at as unix seconds, \
         the wall-clock second console::scrub_track's hour ticks need: {data:?}"
    );
}

/// `since=N` resumes with no gap: a client that connects naming a position already past
/// some events receives only what comes strictly after it, in order - never a replay of
/// what it already has, and never a skip.
#[test]
#[serial(dash_console_stream_periphery)]
fn since_resumes_with_no_gap_and_no_replay() {
    let store = FakeStore::default();
    // Two events already on the store BEFORE any client connects.
    append_at_next_position(&store.events, ev("UnitStarted", r#"{"id":"u1"}"#));
    append_at_next_position(
        &store.events,
        ev("UnitStatus", r#"{"id":"u1","status":"green"}"#),
    );
    let addr = serve_test_dash(store.clone());

    // Connects naming the second event's own position: only what comes strictly after it.
    let mut stream = open_stream(addr, 2);
    append_at_next_position(
        &store.events,
        ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    );

    let frame = read_frame(&mut stream).expect("a frame must arrive");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(
        data["type"], "UnitIntegrated",
        "since=2 must skip the two pre-existing events, not replay them: {data:?}"
    );
    assert_eq!(data["position"], 3);
}

/// `write_sse` carries an `id:` line matching the event's own position for every `event`
/// frame (`adj-u94c3-verdict-reject-stream-reconnect-duplicate-events`'s fix) - the one
/// signal a real `EventSource` needs to keep `lastEventId` current, so its own native
/// reconnect can send a meaningful `Last-Event-ID` instead of replaying from whatever
/// `since=` the URL was constructed with at page-load.
#[test]
#[serial(dash_console_stream_periphery)]
fn an_event_frame_carries_an_id_line_matching_its_position() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    append_at_next_position(&store.events, ev("UnitStarted", r#"{"id":"u1"}"#));

    let frame = read_frame(&mut stream).expect("a frame must arrive");
    assert_eq!(frame.event, "event");
    assert_eq!(
        frame.id.as_deref(),
        Some("1"),
        "the event frame's id: line must match its own position: {frame:?}"
    );
}

/// Regression for `adv-u94c3-stream-reconnect-duplicates-events` /
/// `adj-u94c3-verdict-reject-stream-reconnect-duplicate-events`: an actual DROPPED and
/// RECONNECTED stream, not just a fresh socket given a manually-supplied `since=`. The
/// first connection sees one event and the `id:` line the test above proves; that
/// connection is then dropped with no clean close - exactly what a laptop sleeping, a wifi
/// blip or a backgrounded tab looks like from the server's side - while the URL's own
/// `since=0` stays whatever it was at page-load (a real `EventSource`'s native retry
/// reissues that SAME URL verbatim; `connectStream` never re-evaluates it). The reconnect
/// carries `Last-Event-ID: 1`, exactly what the browser's own reconnect sends automatically
/// using the `id:` line it kept from the first connection - never a value this test invents
/// in `since=`'s place - and the server must resume PAST it, proving the header wins over
/// the stale query value rather than replaying the already-delivered event a second time.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_reconnect_with_last_event_id_resumes_past_it_even_though_since_in_the_url_is_stale() {
    let store = FakeStore::default();
    append_at_next_position(&store.events, ev("UnitStarted", r#"{"id":"u1"}"#));
    let addr = serve_test_dash(store.clone());

    // First connection: `since=0`, this tab's first ever connect.
    let mut first = open_stream(addr, 0);
    let frame = read_frame(&mut first).expect("the pre-existing event must arrive");
    assert_eq!(frame.id.as_deref(), Some("1"), "{frame:?}");
    drop(first); // the dropped connection: gone with no clean close.

    append_at_next_position(
        &store.events,
        ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    );

    // The reconnect: the SAME stale `since=0` the URL still carries, but with
    // `Last-Event-ID: 1` - what a real browser's own native retry sends.
    let mut second = open_stream_with_query_and_headers(
        addr,
        "since=0&progress_since=0",
        &[("Last-Event-ID", "1")],
    );
    let frame2 = read_frame(&mut second).expect("a frame must arrive after reconnect");
    let data2: serde_json::Value = serde_json::from_str(&frame2.data).unwrap();
    assert_eq!(
        data2["type"], "UnitIntegrated",
        "Last-Event-ID must win over the stale since=0 in the URL - the pre-existing \
         event must never be replayed: {data2:?}"
    );
    assert_eq!(data2["position"], 2);
}

/// A new progress line appended after connect arrives as its own `progress` frame, carrying
/// the reporting spawn's id and activity - never folded into an `event` frame.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_new_progress_line_arrives_as_a_progress_frame() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    append_at_next_position(
        &store.progress,
        ev(
            "AgentProgress",
            r#"{"id":"u1/implementer#0","activity":"reading spec"}"#,
        ),
    );

    let frame = read_frame(&mut stream).expect("a progress frame must arrive");
    assert_eq!(frame.event, "progress");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(data["id"], "u1/implementer#0");
    assert_eq!(data["activity"], "reading spec");
    // `write_sse`'s own doc (`adj-u94c3-verdict-reject-stream-reconnect-duplicate-events`'s
    // fix): a `progress` frame carries NO `id:` line - it lives in a SEPARATE position
    // space from the event feed's `since=`/`Last-Event-ID` (its own `progress_since`
    // cursor already resumes it), so stamping one here would corrupt `Last-Event-ID`'s
    // meaning for a reconnecting `EventSource`. Mutation-discriminating against an `id:
    // Some(e.position)` accidentally added to this call site.
    assert_eq!(
        frame.id, None,
        "a progress frame must carry no id: line: {frame:?}"
    );
}

/// WHAT THE PAGE IS SENT OF A LAUNCH RECORD (spec 324): given the records a host writes of an agent's
/// launches, among the lines that agent reported, when a page reads the snapshot and when one follows the
/// stream, then each is sent in its place its spawn, its number, whether it closes that launch, where it
/// stands and when it was made, and nothing else of it: no folder, no session, no model and no reason it
/// ended. One that cannot be read is not sent, and a stream that names a cursor sends those past it.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_launch_record_reaches_the_page_as_what_says_whether_it_is_open() {
    use rigger::progress::{RunStamped, SpawnLaunched, ENDED_STOPPED, TYPE_SPAWN_LAUNCHED};
    const AGENT: &str = "u1/implementer#0";
    let opened = SpawnLaunched {
        spawn: AGENT.to_string(),
        launch: 1,
        session_id: "s-secret".to_string(),
        resumed_from: Some("s-earlier".to_string()),
        started: 1,
        dir: "/home/mia/work/tree".to_string(),
        model: "opus".to_string(),
        ..SpawnLaunched::default()
    };
    let closed = SpawnLaunched::closed(AGENT, 1, "s-secret", ENDED_STOPPED, "api");
    let line = r#"{"id":"u1/implementer#0","activity":"reading spec"}"#;
    let store = FakeStore::default();
    for (at, event) in [
        (70, opened.to_stamped_event("r1").unwrap()),
        (71, ev("AgentProgress", line)),
        (72, ev(TYPE_SPAWN_LAUNCHED, "{")),
        (73, closed.to_stamped_event("r1").unwrap()),
    ] {
        append_at_next_position(&store.progress, dated(event, at));
    }
    let wire = |position: u64, closes: bool, at: u64| {
        json!({"spawn": AGENT, "launch": 1, "closes": closes, "position": position,
            "recorded_at": at})
    };
    let (opening, closing) = (wire(1, false, 70), wire(4, true, 73));

    let addr = serve_test_dash(store);
    let (_, _, snapshot) = get_json(addr, "/api/console/snapshot");
    assert_eq!(snapshot["launches"], json!([opening, closing]));
    let reported = &snapshot["progress"][0];
    // (the cursor the stream is opened with, the frames it sends)
    let rows = [
        (
            0,
            vec![
                ("launch", &opening),
                ("progress", reported),
                ("launch", &closing),
            ],
        ),
        (1, vec![("progress", reported), ("launch", &closing)]),
    ];
    for (since, want) in rows {
        let mut stream = open_stream_with_progress_since(addr, 0, since);
        for (kind, said) in want {
            let Frame { event, id, data } = read_frame(&mut stream).expect("a frame must arrive");
            let data: Value = serde_json::from_str(&data).unwrap();
            assert_eq!((&*event, id, &data), (kind, None, said), "since {since}");
        }
    }
}

/// The progress stream's other records - a retry, a stop failure, a supervisor beat - send no frame:
/// the first frame past them is the one progress line behind them, never a blank row per record.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_record_of_another_type_on_the_progress_stream_sends_no_frame() {
    use rigger::progress::{
        TYPE_AGENT_PROGRESS, TYPE_API_RETRY, TYPE_STOP_FAILURE, TYPE_SUPERVISOR_BEAT,
    };
    let store = FakeStore::default();
    for (type_, body) in [
        (
            TYPE_API_RETRY,
            r#"{"spawn":"u1/implementer#0","delay_ms":618,"category":"rate_limit"}"#,
        ),
        (
            TYPE_STOP_FAILURE,
            r#"{"spawn":"u1/implementer#0","class":"rate_limit"}"#,
        ),
        (TYPE_SUPERVISOR_BEAT, "{}"),
        (
            TYPE_AGENT_PROGRESS,
            r#"{"id":"u1/implementer#0","activity":"reading spec"}"#,
        ),
    ] {
        append_at_next_position(&store.progress, ev(type_, body));
    }
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    let frame = read_frame(&mut stream).expect("a progress frame must arrive");
    assert_eq!(frame.event, "progress");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(
        (&data["id"], &data["activity"], &data["position"]),
        (
            &serde_json::json!("u1/implementer#0"),
            &serde_json::json!("reading spec"),
            &serde_json::json!(4)
        ),
        "the first progress frame is the progress line: {data:?}"
    );
}

/// Regression for the progress-floor race (`adj-u94c2-verdict-reject-progress-floor-race`):
/// a progress line recorded in the gap between a client's snapshot fetch and that same
/// client's subsequent stream connect must still be delivered, not silently dropped. The
/// client threads `progress_since` from the snapshot's own `progress_head` (its last-seen
/// progress position) into the stream, exactly like `since=` already resumes the event feed
/// with no gap - so the stream's floor is fixed at connect time from that cursor, never
/// derived from whatever its own first live poll happens to observe.
///
/// Both lines are already on the store BEFORE the stream ever opens, so a floor derived from
/// the first poll's own MAX (the old, buggy behavior) would swallow line B too, exactly as
/// it did in production - this reproduces the race deterministically, with no timing
/// dependence, rather than racing a sleep against the poll thread.
#[test]
#[serial(dash_console_stream_periphery)]
fn progress_since_resumes_a_line_recorded_before_the_stream_ever_polled() {
    let store = FakeStore::default();
    // Line A (position 1): what the client's OWN snapshot fetch already returned as
    // `progress_head`.
    append_at_next_position(
        &store.progress,
        ev(
            "AgentProgress",
            r#"{"id":"u1/implementer#0","activity":"reading spec"}"#,
        ),
    );
    // Line B (position 2): recorded in the gap between that snapshot fetch and the stream
    // connecting - already on the store by the time the stream's first poll runs, exactly
    // the window that swallowed a line under the old first-poll-max floor.
    append_at_next_position(
        &store.progress,
        ev(
            "AgentProgress",
            r#"{"id":"u1/implementer#0","activity":"writing code"}"#,
        ),
    );
    let addr = serve_test_dash(store.clone());

    // Connects naming line A's own position as `progress_since`, exactly what the
    // snapshot's `progress_head` would have told it - so only line B is a delta.
    let mut stream = open_stream_with_progress_since(addr, 0, 1);

    let frame = read_frame(&mut stream).expect("a progress frame must arrive");
    assert_eq!(frame.event, "progress");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(
        data["activity"], "writing code",
        "progress_since=1 must still deliver line B even though it was already on the \
         store before the stream's first poll ran: {data:?}"
    );
}

/// TWO console tabs (Constraints Walk: "independent cursors, no per-viewer server state")
/// each hold their own live stream open AT THE SAME TIME: opening the second must never wait
/// for the first to close, and both must independently observe a later append - proving the
/// stream runs off the serving thread (`d-u94c2-stream-threading`), not serially.
#[test]
#[serial(dash_console_stream_periphery)]
fn two_concurrent_streams_both_observe_the_same_append_without_blocking_each_other() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());

    let open_deadline = Instant::now() + Duration::from_secs(2);
    let mut first = open_stream(addr, 0);
    // Opening the SECOND stream must not hang behind the first (a regression to one-
    // connection-at-a-time would block this `connect` until the first stream's thread,
    // which never exits on its own, finally returns control to the serving thread).
    let mut second = open_stream(addr, 0);
    assert!(
        Instant::now() < open_deadline,
        "opening a second console stream must not wait on the first"
    );

    append_at_next_position(
        &store.events,
        ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    );

    for (name, stream) in [("first", &mut first), ("second", &mut second)] {
        let frame = read_frame(stream)
            .unwrap_or_else(|| panic!("the {name} stream must independently observe the append"));
        assert_eq!(frame.event, "event", "{name} stream");
        let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
        assert_eq!(data["type"], "UnitIntegrated", "{name} stream: {data:?}");
    }
}

/// Every non-stream route keeps serving normally while a console stream is held open on
/// another connection - the special-cased thread hand-off must not disturb the ordinary
/// one-request dispatch path.
#[test]
#[serial(dash_console_stream_periphery)]
fn an_open_stream_never_blocks_an_ordinary_request_on_another_connection() {
    let store = FakeStore::default();
    let addr = serve_test_dash(store);
    let _held_open = open_stream(addr, 0);

    let mut client = TcpStream::connect(addr).expect("connect for the ordinary request");
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client
        .write_all(b"GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(
        resp.starts_with("HTTP/1.1 200"),
        "/api/state must still be served while a console stream is open: {resp}"
    );
}

/// THE STREAM's own `?instance=` extraction (`handle_conn`'s pre-route branch,
/// `d-u94c2-stream-threading`) is a NEW call site for the spec-50 multi-instance attach
/// selector: it is threaded across a `std::thread` hand-off into `serve_console_stream`'s
/// own poll loop, never through the generic `provider(instance)` call every other route
/// already shares. Proving the SAME extraction mechanism (`query_param` + `percent_decode`)
/// elsewhere (as `tests/cli.rs` already does for `/api/state`/`/api/graph`) does not prove
/// THIS call site's own wiring - a connection naming one instance must observe only that
/// instance's store, never the default project's.
#[test]
#[serial(dash_console_stream_periphery)]
fn the_stream_threads_its_instance_selector_to_the_matching_stores_events() {
    let default_store = FakeStore::default();
    let inst_a_store = FakeStore::default();
    append_at_next_position(
        &inst_a_store.events,
        ev("UnitIntegrated", r#"{"id":"only-in-inst-a"}"#),
    );
    let addr = serve_multi_instance_dash(default_store.clone(), &[("inst-a", inst_a_store)]);

    let mut stream = open_stream_with_query(addr, "since=0&progress_since=0&instance=inst-a");
    let frame =
        read_frame(&mut stream).expect("a frame must arrive from the selected instance's store");
    assert_eq!(frame.event, "event");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(
        data["data"]["id"], "only-in-inst-a",
        "the stream must scope to the ?instance= selector's own store: {data:?}"
    );
    assert!(
        default_store.events.lock().unwrap().is_empty(),
        "the default (un-instanced) store must never observe an event pushed to inst-a's own store"
    );
}

/// A plain `GET <path>` over a real socket, decoded as (status code, `Content-Type`, JSON
/// body) - the generic escape hatch this file uses for a route that answers once and closes
/// (`Connection: close`), unlike the SSE routes `open_stream` drives.
fn get_json(addr: std::net::SocketAddr, path: &str) -> (u16, Option<String>, serde_json::Value) {
    let mut client = TcpStream::connect(addr).expect("connect to the served dash");
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set a read timeout on the client");
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    client.write_all(req.as_bytes()).expect("write the request");
    let mut raw = String::new();
    client
        .read_to_string(&mut raw)
        .expect("read the served response to EOF (Connection: close)");
    let mut parts = raw.splitn(2, "\r\n\r\n");
    let headers = parts.next().unwrap_or_default();
    let body = parts.next().unwrap_or_default();
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let content_type = headers.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case("content-type")
            .then(|| v.trim().to_string())
    });
    let json = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    (status, content_type, json)
}

/// THE SNAPSHOT (spec 94, criterion 2): `GET /api/console/snapshot` bootstraps a console tab
/// over a REAL socket - run identity, the type-filtered console-event feed, progress lines,
/// liveness ages, and the definition's stage/gate names. `crates/rigger-servers/src/dash.rs`'s own inside-out unit
/// test (`console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions`)
/// proves this exact body against the pure `route` function, in-process - it never crosses
/// `handle_conn`, real HTTP response framing, or an actual bound socket a browser tab hits.
/// This test closes that gap for THE SNAPSHOT the same way the tests above close it for THE
/// STREAM, and the same way every other new JSON route in this crate gets its own real-socket
/// periphery test (e.g. `tests/dash_run_tree_spine.rs`'s `/api/state` coverage).
#[test]
#[serial(dash_console_stream_periphery)]
fn console_snapshot_is_served_over_a_real_socket_with_the_filtered_feed_and_definition() {
    let store = FakeStore::default();
    append_at_next_position(
        &store.events,
        ev(
            "RunStarted",
            r#"{"run":"r1","spec":"specs/94-the-console-shell-and-the-live-data-plane.md"}"#,
        )
        // `current_run_id`/`current_run_base` scope by this meta key, exactly like a real
        // RunStarted and like `crates/rigger-servers/src/dash.rs`'s own pure-function unit test for this same body.
        .with_meta(META_RUN_ID, "r1"),
    );
    append_at_next_position(
        &store.events,
        ev(
            "SpawnRequested",
            r#"{"id":"u1/implementer#0","unit":"u1","stage":"implement","prompt":"do it"}"#,
        ),
    );
    append_at_next_position(
        &store.events,
        ev("GateVerdict", r#"{"gate":"cargo test","pass":true}"#),
    );
    // A ledger entry of perception sharing the same stream: must be excluded from `events`.
    append_at_next_position(
        &store.events,
        ev(
            "GenerationIngested",
            r#"{"prefix":"gc","file":"src/dash.rs","generation":"h1","blob":"","excluded":false}"#,
        ),
    );
    append_at_next_position(
        &store.progress,
        ev(
            "AgentProgress",
            r#"{"id":"u1/implementer#0","activity":"reading spec"}"#,
        ),
    );
    store
        .liveness
        .lock()
        .unwrap()
        .insert("u1/implementer#0".to_string(), 12);

    let addr = serve_test_dash(store);
    let (status, content_type, v) = get_json(addr, "/api/console/snapshot");

    assert_eq!(
        status, 200,
        "the snapshot must be served over the real socket"
    );
    assert_eq!(
        content_type.as_deref(),
        Some("application/json"),
        "the snapshot's Content-Type must be application/json over the wire"
    );
    assert_eq!(v["run_id"], "r1");
    assert_eq!(
        v["spec"],
        "specs/94-the-console-shell-and-the-live-data-plane.md"
    );
    let feed = v["events"].as_array().expect("events is an array");
    assert_eq!(
        feed.len(),
        3,
        "the ledger entry must be excluded over the real socket: {feed:?}"
    );
    assert!(
        feed.iter().all(|e| e["type"] != "GenerationIngested"),
        "{feed:?}"
    );
    assert_eq!(v["progress"][0]["id"], "u1/implementer#0");
    assert_eq!(v["progress"][0]["activity"], "reading spec");
    assert_eq!(
        v["progress_head"], 1,
        "the cursor a client threads into ?progress_since= to resume with no gap"
    );
    assert_eq!(v["liveness"]["u1/implementer#0"], 12);
    assert_eq!(v["definition"]["stages"], serde_json::json!(["implement"]));
    assert_eq!(v["definition"]["gates"], serde_json::json!(["cargo test"]));
}

/// The page's console stream carries the hold (spec 105): a `RunHeld` and the `RunReleased` that
/// ends it, appended once a console tab is connected, reach it over the real socket as `event`
/// frames in the console wire shape, each body whole and at its own position, with the graph type
/// appended between them skipped; and a tab that bootstraps after both reads exactly the two in
/// the snapshot's feed.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_hold_and_its_release_reach_the_console_as_event_frames_and_in_the_snapshot_feed() {
    let held = rigger::run::RunHeld {
        detail: "401 from the host".to_string(),
        needs_person: true,
        model: "a-model".to_string(),
        ..common::fixtures::hold_naming("auth", "log in again", rigger::run::HOLD_BY_HOST)
    };
    let released = rigger::run::RunReleased {
        by: rigger::run::HOLD_BY_PROBE.to_string(),
        held_for_s: 42,
    };
    let store = FakeStore::default();
    let addr = serve_test_dash(store.clone());
    let mut stream = open_stream(addr, 0);

    append_at_next_position(&store.events, common::fixtures::run_held_event(&held));
    append_at_next_position(
        &store.events,
        ev(
            "GenerationIngested",
            r#"{"prefix":"gc","file":"src/dash.rs","generation":"h1","blob":"","excluded":false}"#,
        ),
    );
    append_at_next_position(&store.events, released.to_event().unwrap());

    let wire =
        |type_: &str, body: serde_json::Value, position: u64| (type_.to_string(), body, position);
    let of = |data: &serde_json::Value| {
        (
            data["type"].as_str().unwrap_or_default().to_string(),
            data["data"].clone(),
            data["position"].as_u64().unwrap_or_default(),
        )
    };
    let want = vec![
        wire(
            rigger::run::TYPE_RUN_HELD,
            serde_json::to_value(&held).unwrap(),
            1,
        ),
        wire(
            rigger::run::TYPE_RUN_RELEASED,
            serde_json::to_value(&released).unwrap(),
            3,
        ),
    ];
    let mut streamed = Vec::new();
    for _ in 0..2 {
        let frame = read_frame(&mut stream).expect("a frame must arrive");
        let data: serde_json::Value =
            serde_json::from_str(&frame.data).expect("frame data is JSON");
        streamed.push((frame.event, of(&data)));
    }
    assert_eq!(
        streamed,
        want.iter()
            .map(|event| ("event".to_string(), event.clone()))
            .collect::<Vec<_>>(),
        "the stream's two frames are the hold and its release"
    );

    let (status, _, v) = get_json(addr, "/api/console/snapshot");
    assert_eq!(status, 200);
    let feed: Vec<_> = v["events"]
        .as_array()
        .expect("events is an array")
        .iter()
        .map(of)
        .collect();
    assert_eq!(
        feed, want,
        "the snapshot's feed is the hold and its release"
    );
}

/// THE SNAPSHOT's `base` field (`console_snapshot_json`'s own doc comment: "the run's
/// PERSISTED base (`run::current_run_base`) wins" - the exact same `effective_base` pattern
/// `build_state` already uses for `/api/state`, line-for-line): a run's own persisted base,
/// stamped in `RunStarted`'s `META_BASE` metadata, wins over whatever default `rigger dash`
/// was started with; an unstamped run falls back to that served default. No test anywhere -
/// not the in-process unit test, not any periphery test above - asserted on `base` before
/// this one.
#[test]
#[serial(dash_console_stream_periphery)]
fn console_snapshot_base_prefers_the_runs_persisted_base_over_the_served_default() {
    // No META_BASE recorded: falls back to the default `serve_test_dash` starts with
    // ("origin/main").
    let unstamped = FakeStore::default();
    append_at_next_position(
        &unstamped.events,
        ev("RunStarted", r#"{"run":"r1","spec":"s"}"#),
    );
    let addr = serve_test_dash(unstamped);
    let (_, _, v) = get_json(addr, "/api/console/snapshot");
    assert_eq!(
        v["base"], "origin/main",
        "an unstamped run must fall back to the served default base: {v:?}"
    );

    // A persisted base wins over that same served default.
    let stamped = FakeStore::default();
    append_at_next_position(
        &stamped.events,
        ev("RunStarted", r#"{"run":"r1","spec":"s"}"#).with_meta(META_BASE, "origin/release-9.9"),
    );
    let addr2 = serve_test_dash(stamped);
    let (_, _, v2) = get_json(addr2, "/api/console/snapshot");
    assert_eq!(
        v2["base"], "origin/release-9.9",
        "a run's own persisted base must win over the served default: {v2:?}"
    );
}

/// THE SNAPSHOT's `asked_before` (spec 202): the records of questions from before the run the
/// provider's [`dash::Questions`] holds reach a console tab over the real socket in the feed's own
/// wire shape, a claim's spawn stamp, each decision's nanoseconds and the mark of a decision of its run
/// (spec 325) included, so the page's fold reads them before the run's; a run with none serves an empty
/// list.
#[test]
#[serial(dash_console_stream_periphery)]
fn the_snapshot_carries_the_records_of_questions_from_before_the_run_in_the_feeds_wire_shape() {
    let at = |mut event: Event, position: u64| {
        event.position = position;
        event.recorded_at = SystemTime::UNIX_EPOCH + Duration::new(position * 100, position as u32);
        event
    };
    let question = at(ev("DecisionMade", r#"{"id":"q-1"}"#), 1);
    let claim = at(ev("DecisionMade", r#"{"id":"c-1"}"#), 3)
        .with_meta(rigger::spawn::META_SPAWN, "u/implementer#0");
    for (case, asked_before, want) in [
        ("none", vec![], serde_json::json!([])),
        (
            "a question and a builder's claim on it",
            vec![question, claim],
            serde_json::json!([
                {"type": "DecisionMade", "data": {"id": "q-1"}, "position": 1, "recorded_at": 100,
                 "nanos": 1, "decision": "q-1"},
                {"type": "DecisionMade", "data": {"id": "c-1"}, "position": 3, "recorded_at": 300,
                 "nanos": 3, "spawn": "u/implementer#0", "decision": "c-1"},
            ]),
        ),
    ] {
        let addr = serve_dash_with_provider(move |_: Option<&str>| {
            let questions = dash::Questions {
                asked_before: asked_before.clone(),
                ..dash::Questions::none()
            };
            Ok((Vec::new(), Vec::new(), HashMap::new(), questions, None))
        });
        let (status, _, v) = get_json(addr, "/api/console/snapshot");
        assert_eq!((status, &v["asked_before"]), (200, &want), "{case}: {v}");
    }
}

/// THE STREAM CARRIES WHAT OTHER RUNS RECORD OF QUESTIONS (spec 215): given a run whose log holds,
/// beside its own events, another clone's answer recorded since the page's cursor and one from before
/// it, when a tab reads the stream, then the answer since reaches it in its place among the run's own
/// frames, saying whose it is and resumable by its position as each of them is, once, and the one
/// before the cursor never does.
#[test]
#[serial(dash_console_stream_periphery)]
fn another_runs_answer_recorded_since_the_cursor_reaches_a_tab_among_the_runs_own_events() {
    let at = |event: Event, position: u64| Event { position, ..event };
    let theirs = move |id: &str, position: u64| {
        let answer = ev("DecisionMade", &format!(r#"{{"id":"{id}"}}"#));
        let whose = ["run-b", "/work/b", "host-b", "console"];
        at(common::fixtures::stamped(answer, whose), position)
    };
    let own = vec![
        at(ev("RunStarted", r#"{"run":"r1","spec":"s"}"#), 1),
        at(ev("UnitStarted", r#"{"id":"u1"}"#), 3),
        at(ev("UnitEscalated", r#"{"id":"u1"}"#), 5),
    ];
    let addr = serve_dash_with_provider(move |_: Option<&str>| {
        let questions = dash::Questions {
            asked_before: vec![theirs("a-before", 2), theirs("a-since", 4)],
            ..dash::Questions::none()
        };
        Ok((own.clone(), Vec::new(), HashMap::new(), questions, None))
    });
    let mut stream = open_stream(addr, 2);
    let frames = [(); 3].map(|()| read_frame(&mut stream).expect("a frame must arrive"));
    let frames = frames.map(|frame| {
        let data: serde_json::Value = serde_json::from_str(&frame.data).expect("JSON");
        let said = ["type", "position", "run", "clone", "host"].map(|key| data[key].clone());
        (frame.event, frame.id, serde_json::json!(said))
    });
    let expected = [
        ("3", serde_json::json!(["UnitStarted", 3, null, null, null])),
        (
            "4",
            serde_json::json!(["DecisionMade", 4, "run-b", "/work/b", "host-b"]),
        ),
        (
            "5",
            serde_json::json!(["UnitEscalated", 5, null, null, null]),
        ),
    ];
    let expected = expected.map(|(id, said)| ("event".to_string(), Some(id.to_string()), said));
    assert_eq!(frames, expected);
}

/// A live spawn's liveness map arrives PROMPTLY as its own `liveness` frame naming its ages -
/// on the very first poll after connect (the stream backdates its own cadence clock so a
/// live agent's staleness is never held back behind a full interval), never folded into an
/// `event` or `progress` frame.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_live_liveness_map_arrives_promptly_as_a_liveness_frame_naming_its_ages() {
    let store = FakeStore::default();
    store
        .liveness
        .lock()
        .unwrap()
        .insert("u1/implementer#0".to_string(), 7);
    let addr = serve_test_dash(store);
    let mut stream = open_stream(addr, 0);

    let frame = read_frame(&mut stream).expect("a liveness frame must arrive");
    assert_eq!(frame.event, "liveness", "{frame:?}");
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(data["ages"]["u1/implementer#0"], 7);
    // Same contract as the progress frame's own id: assertion above - a liveness frame is
    // not resumable by position at all, so it must carry no id: line either.
    assert_eq!(
        frame.id, None,
        "a liveness frame must carry no id: line: {frame:?}"
    );
}

/// RAII guard: sets an env var for the life of the guard and restores whatever value (or
/// absence) it had before, even if the test panics. The heartbeat-cadence test below must
/// override the stream's env-tunable cadence to observe a 15-second-default frame inside a
/// test timeout; without this guard a panic mid-test would leak the override into whichever
/// test in this SAME process (env vars are process-global) runs next.
struct EnvGuard {
    key: &'static str,
    prev: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, value);
        EnvGuard { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

/// The `heartbeat` frame fires on its OWN cadence even with zero events, zero progress, and
/// an EMPTY liveness map - proving both that a heartbeat needs no activity to fire, and (by
/// the first frame being a heartbeat rather than a liveness frame) that an empty liveness map
/// never produces a `liveness` frame. Overrides the poll and heartbeat cadence env vars (see
/// this file's own top doc comment for why every test here runs `#[serial]`) so the
/// 15-second production default never has to elapse inside this test.
#[test]
#[serial(dash_console_stream_periphery)]
fn with_no_activity_the_stream_emits_only_prompt_heartbeats_never_a_liveness_frame() {
    let _poll = EnvGuard::set("RIGGER_DASH_STREAM_POLL_MS", "20");
    let _heartbeat = EnvGuard::set("RIGGER_DASH_STREAM_HEARTBEAT_MS", "30");

    let store = FakeStore::default();
    let addr = serve_test_dash(store);
    let mut stream = open_stream(addr, 0);

    let frame = read_frame(&mut stream).expect("a heartbeat frame must arrive");
    assert_eq!(
        frame.event, "heartbeat",
        "with no events, progress, or live spawns, the first frame must be a heartbeat, \
         never a liveness frame for an empty map: {frame:?}"
    );
    assert_eq!(
        frame.data, "{}",
        "a heartbeat frame carries an empty JSON object"
    );
    // Same contract as the progress/liveness frames' own id: assertions above - a
    // heartbeat carries no position at all, so it must carry no id: line either.
    assert_eq!(
        frame.id, None,
        "a heartbeat frame must carry no id: line: {frame:?}"
    );
}

/// THE PAGE IS TOLD THE PERIOD OF THE HEARTBEATS (spec 325) as its stream opens, the one in force: rigger's
/// own, or the one the environment sets, which is a millisecond at the least. It does not wait for the
/// first read of the run, which may never end.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_stream_opens_with_the_period_of_its_heartbeats_before_it_has_read_the_run() {
    for (set, told) in [(None, 15_000), (Some("40"), 40), (Some("0"), 1)] {
        let _heartbeat = set.map(|ms| EnvGuard::set("RIGGER_DASH_STREAM_HEARTBEAT_MS", ms));
        let addr = serve_dash_with_provider(|_: Option<&str>| loop {
            std::thread::park();
        });
        let frame = read_any_frame(&mut open_stream(addr, 0)).expect("a frame must arrive");
        let data: Value = serde_json::from_str(&frame.data).unwrap();
        assert_eq!(
            (&*frame.event, frame.id, data),
            ("period", None, json!({"heartbeat_ms": told})),
            "set to {set:?}"
        );
    }
}

/// EVERY STREAM TELLS HOW ITS READ OF THE RUN WENT (spec 325): the first read whichever way it went, and
/// each later one that went otherwise, with the reason of one that failed, ahead of the records it found.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_stream_tells_how_its_first_read_of_the_run_went_and_each_change_after() {
    let _poll = EnvGuard::set("RIGGER_DASH_STREAM_POLL_MS", "5");
    const GOOD: Option<&str> = None;
    const LOCKED: Option<&str> = Some("the store is locked");
    const GONE: Option<&str> = Some("the store\nis gone");
    // (how each read of the run goes, why one that fails does; what the stream tells by the time a last
    // one, which goes well, finds a record)
    let rows = [
        (vec![GOOD, GOOD], vec![GOOD]),
        (
            vec![GOOD, LOCKED, LOCKED, GONE, GOOD, GONE],
            vec![GOOD, LOCKED, GONE, GOOD, GONE, GOOD],
        ),
        (vec![LOCKED, LOCKED], vec![LOCKED, GOOD]),
    ];
    for (reads, told) in rows {
        let (case, next) = (format!("{reads:?}"), Mutex::new(reads.into_iter()));
        let addr = serve_dash_with_provider(move |_: Option<&str>| {
            let found = match next.lock().unwrap().next() {
                Some(Some(why)) => return Err(why.to_string()),
                Some(None) => vec![],
                None => vec![common::fixtures::ev_at(
                    1,
                    "UnitStarted",
                    json!({"id": "u1"}),
                )],
            };
            Ok((found, vec![], HashMap::new(), dash::Questions::none(), None))
        });
        let mut stream = open_stream(addr, 0);
        let frames = std::iter::from_fn(|| read_any_frame(&mut stream));
        let said: Vec<(String, Option<String>, Value)> = frames
            .take_while(|frame| frame.event != "event")
            .filter(|frame| frame.event != "period")
            .map(|Frame { event, id, data }| (event, id, serde_json::from_str(&data).unwrap()))
            .collect();
        let told = told
            .iter()
            .map(|why| ("read".to_string(), None, json!({"failed": why})));
        assert_eq!(said, told.collect::<Vec<_>>(), "{case}");
    }
}

/// A STREAM WHOSE RUN CANNOT BE READ IS STILL OPEN (spec 325), and says so at each heartbeat, by which the
/// page tells that it is being updated though the record is not read: the failure is told once, and the
/// heartbeats go on.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_stream_whose_reads_of_the_run_keep_failing_goes_on_sending_heartbeats() {
    let _poll = EnvGuard::set("RIGGER_DASH_STREAM_POLL_MS", "5");
    let _heartbeat = EnvGuard::set("RIGGER_DASH_STREAM_HEARTBEAT_MS", "30");
    let addr = serve_dash_with_provider(|_: Option<&str>| Err("the store is locked".to_string()));
    let mut stream = open_stream(addr, 0);
    let frames = std::iter::from_fn(|| read_any_frame(&mut stream)).take(4);
    let said: Vec<(String, String)> = frames.map(|f| (f.event, f.data)).collect();
    let told = [
        ("period", r#"{"heartbeat_ms":30}"#),
        ("read", r#"{"failed":"the store is locked"}"#),
        ("heartbeat", "{}"),
        ("heartbeat", "{}"),
    ];
    assert_eq!(said, told.map(|(of, data)| (of.into(), data.into())));
}

/// WHAT THE STREAM SAYS OF THE RUN'S MATTERS (spec 322), over a dash whose liveness period is 200 ms and
/// whose reads each answer the next of `answers` and then its last again: what a page that connects is
/// sent of them, `count` frames, and how long after it set out to connect each was read.
/// A read is handed what the stream's own read of the run answered.
fn matters_streamed(
    query: &str,
    answers: Vec<Result<Vec<Matter>, String>>,
    count: usize,
) -> (Vec<Frame>, Vec<Duration>) {
    let _poll = EnvGuard::set("RIGGER_DASH_STREAM_POLL_MS", "5");
    let _liveness = EnvGuard::set("RIGGER_DASH_STREAM_LIVENESS_MS", "200");
    let _heartbeat = EnvGuard::set("RIGGER_DASH_STREAM_HEARTBEAT_MS", "100");
    let read = Arc::new(Mutex::new(Vec::new()));
    let reads = Arc::clone(&read);
    let store = FakeStore::default();
    append_at_next_position(&store.events, ev("UnitStarted", r#"{"id":"u1"}"#));
    append_at_next_position(&store.progress, ev("SupervisorBeat", "{}"));
    let provider = move |_: Option<&str>| -> Result<DashInputs, String> {
        let (events, progress) = (store.events.lock().unwrap(), store.progress.lock().unwrap());
        let held = Waiting {
            questions: vec![],
            left: vec![],
            answered: vec![],
            going: false,
        };
        let waiting = BTreeMap::from([("u1".to_string(), held)]);
        let questions = dash::Questions {
            waiting,
            ..dash::Questions::none()
        };
        Ok((
            events.clone(),
            progress.clone(),
            HashMap::new(),
            questions,
            None,
        ))
    };
    let set_out = Instant::now();
    let matters = move |events: &[Event], beats: &[Event], waiting: &BTreeMap<String, Waiting>| {
        let handed = [
            &events[0].type_,
            &beats[0].type_,
            &waiting.keys().next().unwrap()[..],
        ];
        assert_eq!(handed, ["UnitStarted", "SupervisorBeat", "u1"]);
        let mut reads = reads.lock().unwrap();
        reads.push(set_out.elapsed());
        answers[(reads.len() - 1).min(answers.len() - 1)].clone()
    };
    let addr = serve_dash_with_matters(provider, matters);
    let mut stream = open_stream_with_query(addr, query);
    let mut sent = Vec::new();
    // Three periods more than the last of them takes, which one too many would come in.
    let mut until = Instant::now() + Duration::from_secs(if count == 0 { 1 } else { 30 });
    while Instant::now() < until {
        let frame = read_frame(&mut stream).expect("the stream goes on");
        if frame.event == "matters" {
            sent.push(frame);
            if sent.len() == count {
                until = Instant::now() + Duration::from_millis(600);
            }
        }
    }
    assert_eq!(sent.len(), count, "{sent:?}");
    let read = read.lock().unwrap().clone();
    (sent, read)
}

/// THE RUN'S MATTERS ARE SENT AS A PAGE CONNECTS AND WHEN THEY CHANGE (spec 322): given a run that has
/// none, then one, the same again, the same once it is the owner's, a time nothing can be told of them, and none
/// again, a page that connects is sent each answer that differs from the one before, the first though it
/// is empty, and nothing for the others; AND they are read no more often than once a liveness period.
#[test]
#[serial(dash_console_stream_periphery)]
fn the_runs_matters_are_sent_on_connect_and_again_only_when_they_differ() {
    let at = common::fixtures::at;
    let silent =
        |is_owners| a_silent_agent("u1/implementer#0", at(60), at(120), is_owners, "go".into());
    let untold = || Err("not told".to_string());
    let answers = vec![
        Ok(vec![]),
        Ok(vec![silent(false)]),
        Ok(vec![silent(false)]),
        Ok(vec![silent(true)]),
        untold(),
        Ok(vec![]),
    ];
    let (sent, read) = matters_streamed("since=0", answers, 4);
    let sent = sent.iter().map(|frame| {
        assert_eq!(frame.id, None, "it moves no cursor: {frame:?}");
        serde_json::from_str::<Value>(&frame.data).unwrap()
    });
    assert_eq!(
        sent.collect::<Vec<_>>(),
        [
            json!({"matters": []}),
            json!({"matters": [silent(false).json()]}),
            json!({"matters": [silent(true).json()]}),
            json!({"matters": []}),
        ]
    );
    // By the time since the page set out, since a read comes a little later than the stream asks for it.
    for (nth, &after) in (0..).zip(&read) {
        assert!(after >= Duration::from_millis(200) * nth, "{read:?}");
    }

    // The first answer that can be told is the one a page is sent, when none could be as it connected.
    let (sent, _) = matters_streamed("since=0", vec![untold(), Ok(vec![])], 1);
    assert_eq!(sent[0].data, r#"{"matters":[]}"#);
}

/// A STREAM OF ANOTHER PROJECT CARRIES NO MATTERS (spec 322): one asked with `?instance=` is sent none
/// and none is read, while one that names no project in it is the dash's own.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_stream_asked_for_another_project_carries_no_matters() {
    for (query, count) in [("since=0&instance=other", 0), ("since=0&instance=", 1)] {
        let (_, read) = matters_streamed(query, vec![Ok(vec![])], count);
        assert_eq!(read.is_empty(), count == 0, "{query}");
    }
}

// --- Spec 94, criterion 3's own round-2 fix: THE STREAM's retained-window guard
// (adj-u94c3-r2-verdict-reject-retained-window-gap-refetch) ---

/// Serve `dash::serve_on` whose provider reads back a FIXED `Vec<Event>` exactly as handed
/// in, positions and all - unlike [`FakeStore::push_event`], which renumbers every event to
/// a contiguous `len() + 1`, and would therefore erase the very GAP in positions these tests
/// are about.
fn serve_test_dash_over_fixed_events(events: Vec<Event>) -> std::net::SocketAddr {
    serve_dash_with_provider(
        move |_instance: Option<&str>| -> Result<DashInputs, String> {
            Ok((
                events.clone(),
                Vec::new(),
                HashMap::new(),
                dash::Questions::none(),
                None,
            ))
        },
    )
}

/// Open a `GET /api/console/stream?<query>` connection and hand back its raw status line,
/// via [`send_stream_request`], WITHOUT [`open_stream_with_query`]'s own "must answer 200"
/// assertion - the one place this file reads a stream response that is allowed to be
/// anything other than 200.
fn open_stream_status_line(addr: std::net::SocketAddr, query: &str) -> String {
    send_stream_request(addr, query, &[]).0
}

/// What a store whose two lowest positions were deleted still holds, built by hand: one
/// ledger entry of perception at position 3 and one console event at position 4. The floor - the
/// smallest position ANY row still occupies, of ANY type - is 3, so a `since=`/`Last-Event-ID`
/// naming 1 or 2 names a position the log no longer holds.
fn events_above_a_gap() -> Vec<Event> {
    vec![
        common::fixtures::ev_at(
            3,
            "GenerationIngested",
            serde_json::json!({
                "prefix": "gc", "file": "src/a.rs", "generation": "h1", "blob": "",
                "excluded": false,
            }),
        ),
        common::fixtures::ev_at(
            4,
            "DecisionMade",
            serde_json::json!({"id": "d1", "summary": "kept"}),
        ),
    ]
}

/// A reconnecting client naming a `since=`/`Last-Event-ID` below the lowest position the store holds
/// receives a REAL, distinct non-200 response (never a bare closed socket, which a real
/// `EventSource` would just retry forever at the same stale position) -
/// `adj-u94c3-r2-verdict-reject-retained-window-gap-refetch`'s own required fix. `since=`
/// naming the surviving floor (3) EXACTLY is a different story: not-less-than the floor is
/// not a gap, so that connects normally - proving the guard is a STRICT `since < floor`
/// comparison over the same gap, never an off-by-one that also refuses
/// the boundary.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_since_strictly_below_the_stores_floor_is_refused_but_the_floor_itself_streams() {
    let addr = serve_test_dash_over_fixed_events(events_above_a_gap());

    let refused = open_stream_status_line(addr, "since=2&progress_since=0");
    assert!(
        refused.starts_with("HTTP/1.1 410"),
        "a since= below the store's floor must be refused with a distinct non-200, \
         not served as an ordinary 200 stream: {refused}"
    );

    let at_floor = open_stream_status_line(addr, "since=3&progress_since=0");
    assert!(
        at_floor.starts_with("HTTP/1.1 200"),
        "since= exactly at the floor is not beyond it: {at_floor}"
    );
}

/// Recovery: reconnecting from `since=0` (the "no prior cursor" sentinel a page-side
/// snapshot re-fetch + `connectStream(0)`... in practice `connectStream(snapshot.head)`,
/// exercised here at its own `since=0` floor case) over the same gap delivers
/// exactly the current console event, never a deleted row and never a corrupted or
/// missing fold - proving the recovery a `410` is meant to trigger actually lands a client
/// on the CORRECT current state, not merely on SOME response.
#[test]
#[serial(dash_console_stream_periphery)]
fn reconnecting_from_scratch_above_a_gap_delivers_exactly_the_surviving_console_event() {
    let addr = serve_test_dash_over_fixed_events(events_above_a_gap());

    let mut stream = open_stream(addr, 0);
    let frame = read_frame(&mut stream).expect("a frame must arrive");
    assert_eq!(
        frame.event, "event",
        "the surviving GenerationIngested row is a ledger entry, never an event frame; the \
         first (and only) event frame must be the console event: {frame:?}"
    );
    let data: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(data["type"], "DecisionMade");
    assert_eq!(
        data["position"], 4,
        "the fold must land on the console event's real position, not a renumbered one"
    );
}

/// The built binary's dash over `root`, with the address it serves at: its streams look at the log every
/// 5 ms and say every 50 ms that they are open.
fn quick_dash(root: &Path, state: &Path) -> (ReapedChild, String) {
    let cadence = [
        ("RIGGER_DASH_STREAM_POLL_MS", "5"),
        ("RIGGER_DASH_STREAM_HEARTBEAT_MS", "50"),
    ];
    dash_with(root, state, &cadence)
}

/// The position, the type and the id each of `frames` says its record has, the record's own or its run's.
fn recorded_in(frames: &[Frame]) -> Vec<(u64, String, String)> {
    let of = |frame: &Frame| {
        let record: Value = serde_json::from_str(&frame.data).unwrap();
        let data = &record["data"];
        let id = data["id"].as_str().or(data["run"].as_str());
        let said = (record["position"].as_u64(), record["type"].as_str(), id);
        (
            said.0.unwrap(),
            said.1.unwrap().into(),
            said.2.unwrap().into(),
        )
    };
    frames.iter().map(of).collect()
}

/// The frames of records that come over `stream` before it next says that it is open.
fn until_a_heartbeat(stream: &mut impl BufRead) -> Vec<Frame> {
    let frames = std::iter::from_fn(|| read_frame(stream));
    let frames = frames.take_while(|f| f.event != "heartbeat");
    frames.filter(|f| f.event == "event").collect()
}

/// What the dash at `served` answers of the run's agents, without what the time of asking puts in it: the
/// moment it is of, and the ages of each agent at work.
fn agents_at(served: &str) -> Value {
    let mut answer = json_at(served, "/api/console/agents");
    assert!(answer["as_of"].take().is_u64());
    for piece in answer["pieces"].as_array_mut().unwrap() {
        for agent in piece["agents"].as_array_mut().unwrap() {
            if let Some(activity) = agent.get_mut("activity") {
                let activity = activity.as_object_mut().unwrap();
                activity.retain(|part, _| !part.ends_with("_age_s"));
            }
        }
    }
    answer
}

/// What a page that opens now is given by the dash at `served`: its snapshot, the records that come over
/// its stream from the log's start, and its list of agents.
fn page_at(served: &str) -> (Value, Vec<String>, Value) {
    let snapshot = json_at(served, "/api/console/snapshot");
    let mut stream = open_stream(served.parse().unwrap(), 0);
    let frames = until_a_heartbeat(&mut stream);
    let streamed = frames.into_iter().map(|frame| frame.data).collect();
    (snapshot, streamed, agents_at(served))
}

/// Put the log at `from` in the place of `root`'s, once no connection to that one is open.
fn put_back(root: &Path, from: &Path) {
    let [db, wal, next] = ["events.db", "events.db-wal", "next"].map(|f| rigger_file(root, f));
    assert!(wait_until(|| !wal.exists()), "the log is still read");
    std::fs::copy(from, &next).unwrap();
    std::fs::rename(&next, &db).unwrap();
}

/// What a dash over `root` started now gives a page, which each of `dashes` must give too.
fn given_as_by_a_dash_started_now(
    root: &Path,
    state: &Path,
    dashes: &[(ReapedChild, String)],
    case: &str,
) -> (Value, Vec<String>, Value) {
    let (_dash, now) = quick_dash(root, state);
    let now = page_at(&now);
    for (dash, (_, served)) in dashes.iter().enumerate() {
        assert_eq!(page_at(served), now, "dash {dash}, {case}");
    }
    now
}

/// A PAGE IS GIVEN WHAT A DASH STARTED THEN GIVES: given a log of two clones and an older rigger, a
/// question another clone asked before the run and its answer since among its records, that grows a
/// record at a time, when a dash of the clone that began the first run, asked from the beginning, and
/// one first asked while a start that names no clone is the newest, are asked at each step, then the
/// snapshot, the stream and the list of agents of each are those of a dash started then. So they are
/// after a request that failed, and after the log was put back to an earlier copy of itself.
#[test]
#[serial(dash_console_stream_periphery)]
fn at_each_step_of_a_growing_log_a_page_is_given_what_a_dash_started_then_gives() {
    for grouped in [true, false] {
        let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
        let root = project.path();
        let log = a_shared_log([&clone_at(root).0, "/work/b"], &this_host(), grouped);
        let unnamed = (log.iter()).position(|e| e.type_ == "RunStarted" && e.meta.is_empty());
        let unnamed = unnamed.unwrap() + 1;
        let copy = state.path().join("copy");
        let mut dashes = Vec::new();
        let given_as_now = |dashes: &[(ReapedChild, String)], case: &str| {
            let case = format!("{case}, grouped: {grouped}");
            given_as_by_a_dash_started_now(root, state.path(), dashes, &case)
        };
        for length in 0..=log.len() {
            if let Some(last) = length.checked_sub(1) {
                seed_pre_ledger_events(root, &log[last..length]);
            }
            if [0, unnamed].contains(&length) {
                dashes.push(quick_dash(root, state.path()));
            }
            let (_, streamed, _) = given_as_now(&dashes, &format!("{length} records"));
            assert_eq!(streamed.is_empty(), length == 0, "premise: {streamed:?}");
            if length == unnamed {
                let kept = copy.to_str().unwrap();
                (rigger_db(root, "events.db").execute("VACUUM INTO ?1", [kept])).unwrap();
            }
        }
        assert_eq!(dashes.len(), 2);

        let whole = state.path().join("whole");
        let kept = whole.to_str().unwrap();
        (rigger_db(root, "events.db").execute("VACUUM INTO ?1", [kept])).unwrap();
        corrupt_the_store(root);
        for (_, served) in &dashes {
            let answer = http_answer(served, "/api/console/snapshot").unwrap();
            assert!(answer.starts_with("HTTP/1.1 500 "), "{answer}");
        }
        put_back(root, &whole);
        seed_on_the_run(root, log[log.len() - 2].clone());
        given_as_now(&dashes, "after a request that failed");
        put_back(root, &copy);
        given_as_now(&dashes, "put back to an earlier copy");
        seed_on_the_run(root, log[log.len() - 2].clone());
        given_as_now(&dashes, "grown again from it");
    }
}

/// TWO PAGES ARE SERVED FROM ONE HELD READ: given a dash a page was answered by, when no record of the log
/// but the last can be read any more and a second page opens, then it is given the run whole, and each
/// record that lands from then on reaches both.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_second_page_is_served_from_what_the_first_ones_requests_read() {
    let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
    let root = project.path();
    let whose = ["r1", &clone_at(root).0, &this_host(), "engine"];
    let unit = |id: &str| stamped(ev("UnitStarted", &json!({"id": id}).to_string()), whose);
    seed_on_the_run(root, stamped(run_started("r1", &[]), whose));
    seed_on_the_run(root, unit("u1"));
    seed_on_the_run(root, unit("u2"));
    let (_dash, served) = quick_dash(root, state.path());
    let mut first = open_stream(served.parse().unwrap(), 0);
    let of = |position, type_: &str, id: &str| (position, type_.to_string(), id.to_string());
    let whole = [
        of(1, "RunStarted", "r1"),
        of(2, "UnitStarted", "u1"),
        of(3, "UnitStarted", "u2"),
    ];
    assert_eq!(recorded_in(&until_a_heartbeat(&mut first)), whole);

    let before = page_at(&served);
    assert_eq!(poison(root, "position < 3"), 2);
    let mut second = open_stream(served.parse().unwrap(), 0);
    assert_eq!(recorded_in(&until_a_heartbeat(&mut second)), whole);
    assert_eq!(page_at(&served), before);
    seed_on_the_run(root, unit("u3"));
    for page in [&mut first, &mut second] {
        let next = std::iter::from_fn(|| read_frame(page)).find(|f| f.event == "event");
        let next = recorded_in(&[next.expect("the record comes")]);
        assert_eq!(next, [of(4, "UnitStarted", "u3")]);
    }
}

/// A RUN THAT CANNOT BE READ IS TOLD THOUGH THE DASH'S OWN LIVENESS IS HEALTHY (spec 325): given a run
/// whose last record cannot be read while its first can, when a page's stream opens, then it is told that
/// the read failed, for the reason its snapshot is refused with; and once that record can be read, that
/// the run is read, ahead of its records.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_run_that_cannot_be_read_past_its_first_record_is_told_with_its_reason_until_it_can() {
    let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
    let root = project.path();
    let whose = ["r1", &clone_at(root).0, &this_host(), "engine"];
    let unit = |id: &str| stamped(ev("UnitStarted", &json!({"id": id}).to_string()), whose);
    seed_on_the_run(root, stamped(run_started("r1", &[]), whose));
    seed_on_the_run(root, unit("u1"));
    seed_on_the_run(root, unit("u2"));
    assert_eq!(poison(root, "position = 3"), 1);
    let (_dash, served) = quick_dash(root, state.path());

    let mut stream = open_stream(served.parse().unwrap(), 0);
    let told: Value = serde_json::from_str(&next_frame(&mut stream, "read").data).unwrap();
    let refused = http_answer(&served, "/api/console/snapshot").unwrap();
    let why = body_of(&refused).strip_prefix("dash: reading the store failed: ");
    assert_eq!(told, json!({"failed": why.expect(&refused)}));
    let liveness = http_answer(&served, "/liveness").unwrap();
    assert_eq!(body_of(&liveness), "healthy");

    let as_the_one_before = "meta = (SELECT meta FROM events WHERE position = 2)";
    assert_eq!(
        rewrite_run_stream(root, as_the_one_before, "position = 3"),
        1
    );
    assert_eq!(next_frame(&mut stream, "read").data, r#"{"failed":null}"#);
    let of = |position, type_: &str, id: &str| (position, type_.to_string(), id.to_string());
    let whole = [
        of(1, "RunStarted", "r1"),
        of(2, "UnitStarted", "u1"),
        of(3, "UnitStarted", "u2"),
    ];
    assert_eq!(recorded_in(&until_a_heartbeat(&mut stream)), whole);
}

/// A PAGE OPENED BEFORE ITS CLONE BEGAN A RUN SHOWS THE RUN AS IT STARTS, and goes over to the next as that
/// begins: given a page over no log, when a run starts, works and ends and another starts, then each
/// record reaches the page as it lands, and what it is given by then is of the run that started last.
#[test]
#[serial(dash_console_stream_periphery)]
fn a_page_opened_before_a_run_shows_it_as_it_starts_and_goes_over_to_the_next() {
    let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
    let root = project.path();
    let (_dash, served) = quick_dash(root, state.path());
    let mut page = open_stream(served.parse().unwrap(), 0);
    assert_eq!(recorded_in(&until_a_heartbeat(&mut page)), []);
    assert!(!rigger_file(root, "events.db").exists(), "no log is made");

    let (clone, host) = (clone_at(root).0, this_host());
    let steps = [
        ("r1", "RunStarted", "r1", 1),
        ("r1", "UnitStarted", "u1", 2),
        ("r1", "UnitIntegrated", "u1", 3),
        ("r2", "RunStarted", "r2", 1),
        ("r2", "UnitStarted", "u1", 2),
    ];
    for (position, (run, type_, id, of_it)) in (1..).zip(steps) {
        let event = match type_ {
            "RunStarted" => run_started(id, &[]),
            _ => ev(type_, &json!({"id": id, "commit": "c1"}).to_string()),
        };
        seed_on_the_run(root, stamped(event, [run, &clone, &host, "engine"]));
        let next = std::iter::from_fn(|| read_frame(&mut page)).find(|f| f.event == "event");
        let next = recorded_in(&[next.expect("the record comes")]);
        assert_eq!(next, [(position, type_.to_string(), id.to_string())]);
        let snapshot = json_at(&served, "/api/console/snapshot");
        let events = snapshot["events"].as_array().unwrap().len();
        assert_eq!((&snapshot["run_id"], events), (&json!(run), of_it));
    }
}

/// Put `count` records of perception on the run stream of the project `project` on the server at `conn`,
/// as a rigger before the store refused them did.
fn perceive_on_a_server(conn: &str, project: &str, count: usize) {
    let stream = Namespaced::scoped_name(project, STREAM);
    let record = || {
        kurrentdb::EventData::binary(TYPE_GENERATION_INGESTED, b"{}".to_vec().into())
            .metadata(br#"{"meta":{},"valid_from_nanos":1}"#.to_vec().into())
    };
    let records: Vec<_> = (0..count).map(|_| record()).collect();
    put_on_a_server(conn, stream, records);
}

/// A REQUEST THAT FINDS NOTHING NEW HAS A SERVER READ NEXT TO NOTHING: given a dash that holds a read of a
/// run on a server, when 5,000 records land, half on another project's stream and half of perception on
/// this one, and one request has read past them, then 50 more have the server read fewer records than
/// landed, and each is given the run as it was. It needs a container runtime, and is skipped with a
/// notice where there is none.
#[test]
#[serial(dash_console_stream_periphery)]
fn requests_that_find_nothing_new_have_a_server_read_fewer_records_than_landed_before() {
    const LANDED: usize = 5_000;
    with_kurrentdb(|conn| {
        let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
        let root = project.path();
        write_store_conn(root, conn);
        let identity = run_stream_identity(root);
        let server = Server::open(conn).unwrap();
        let record = |project: &str, events: &[Event]| {
            let log = Namespaced::new(&server, project);
            log.append(STREAM, ExpectedRevision::Any, events).unwrap();
        };
        let whose = ["r1", &clone_at(root).0, &this_host(), "engine"];
        let run = [run_started("r1", &[]), ev("UnitStarted", r#"{"id":"u1"}"#)];
        record(&identity, &run.map(|event| stamped(event, whose)));
        let (_dash, served) = quick_dash(root, state.path());
        let ask = || {
            (
                json_at(&served, "/api/console/snapshot"),
                agents_at(&served),
            )
        };
        let (held, at_work) = ask();
        let events = held["events"].as_array().unwrap().len();
        assert_eq!((&held["run_id"], events), (&json!("r1"), 2));

        let theirs: Vec<Event> = (0..LANDED / 2).map(|_| ev("RunNote", "{}")).collect();
        record("another", &theirs);
        perceive_on_a_server(conn, &identity, LANDED / 2);
        let head =
            Namespaced::new(&server, &identity).last_position(STREAM, TYPE_GENERATION_INGESTED);
        assert_eq!(head.unwrap(), Some(1 + LANDED as i64 / 2), "premise");
        json_at(&served, "/api/console/snapshot");

        let before = records_the_server_read(conn);
        for _ in 0..25 {
            assert_eq!(ask(), (held.clone(), at_work.clone()));
        }
        let read = records_the_server_read(conn) - before;
        assert!(
            read < LANDED as u64,
            "50 requests had the server read {read} records"
        );
    });
}

/// OVER A SERVER TOO A PAGE IS GIVEN WHAT A DASH STARTED THEN GIVES: given the log of two clones and an older
/// rigger on a server, where positions leave gaps and another project's records stand between, when a dash
/// asked from the beginning is asked at each step, then its snapshot, stream and list of agents are those
/// of a dash started then. So they are after requests that failed while the server was out of reach, with
/// what landed meanwhile. It needs a container runtime, and is skipped with a notice where there is none.
#[test]
#[serial(dash_console_stream_periphery)]
fn at_each_step_of_a_log_on_a_server_a_page_is_given_what_a_dash_started_then_gives() {
    with_kurrentdb(|conn| {
        let (project, state) = (temp_rigger_project(), tempfile::tempdir().unwrap());
        let root = project.path();
        write_store_conn(root, conn);
        let identity = run_stream_identity(root);
        let server = Server::open(conn).unwrap();
        let record = |project: &str, event: &Event| {
            let log = Namespaced::new(&server, project);
            log.append(STREAM, ExpectedRevision::Any, std::slice::from_ref(event))
                .unwrap();
        };
        let land = |event: &Event| {
            record("another", &ev("RunNote", "{}"));
            match event.type_ == TYPE_GENERATION_INGESTED {
                true => perceive_on_a_server(conn, &identity, 1),
                false => record(&identity, event),
            }
        };
        let log = a_shared_log([&clone_at(root).0, "/work/b"], &this_host(), true);
        let (grows, missed) = log.split_at(log.len() - 2);
        let dashes = [quick_dash(root, state.path())];
        let given_as_now =
            |case: &str| given_as_by_a_dash_started_now(root, state.path(), &dashes, case);
        let (_, streamed, _) = given_as_now("no record");
        assert_eq!(streamed, [""; 0], "premise");
        for (before, event) in grows.iter().enumerate() {
            land(event);
            let (_, streamed, _) = given_as_now(&format!("{} records", before + 1));
            assert!(!streamed.is_empty(), "premise: {before} records before");
        }

        write_store_conn(root, "kurrentdb://127.0.0.1:1?tls=false");
        let answer = http_answer(&dashes[0].1, "/api/console/snapshot").unwrap();
        assert!(answer.starts_with("HTTP/1.1 500 "), "{answer}");
        missed.iter().for_each(land);
        write_store_conn(root, conn);
        given_as_now("after a request that failed");
    });
}
