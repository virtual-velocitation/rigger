//! Fixtures for suites that exercise the served dash: in-process routes, a real loopback
//! socket, raw HTTP responses, and the served page's script run under node.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::ops::ControlFlow;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rigger::contextgraph::part::{Found, Standing};
use rigger::contextgraph::{CallGraph, Direction, Graph};
use rigger::dash::{
    self, route, DashInputs, GraphRead, InstanceView, MessagesView, OwedView, Response, RoomView,
    RunsView, WorkflowView,
};
use rigger::eventstore::{sqlite::Store, Event, EventStore, ExpectedRevision, Position};
use rigger::ledger::HandOver;
use rigger::lookup::Parts;
use rigger::matters::Matter;
use rigger::messages::Sought;
use rigger::questions::Waiting;
use rigger::review::MetOn;
use rigger::run::opened::OpenedRun;
use rigger::sidecar::Sidecar;

/// The name of the project of a dash served here.
pub const PROJECT: &str = "a project";

/// The project's memory of `records`, the oldest first.
pub fn memory_of(records: &[Event]) -> Sidecar {
    memory_in(&log_of(records))
}

/// A log of `records`, the oldest first, each recorded now.
fn log_of(records: &[Event]) -> Store {
    let store = Store::open(":memory:").unwrap();
    store.append("run", ExpectedRevision::Any, records).unwrap();
    store
}

/// The project's memory as the stream `run` of `log` holds it.
pub fn memory_in(log: &dyn EventStore) -> Sidecar {
    Sidecar::read(log, "run").unwrap()
}

/// A state graph provider that draws no run-seeded graph.
pub fn no_state_graph(_: Option<&str>, _: &[Event]) -> GraphRead {
    GraphRead::default()
}

/// A landing provider for which no run has landed and a pull request lands each.
pub fn unmerged(_: Option<&str>, _: &[Event], _: &str) -> Option<HandOver> {
    Some(HandOver::PullRequest)
}

/// A provider of the run-scoped inputs for a route that reads none of them.
pub fn inputs_unread(_: Option<&str>) -> Result<DashInputs, String> {
    panic!("the served route reads no run-scoped store input")
}

/// A whole-graph provider no request but one for a view of the graph may consult.
pub fn graph_unread(_: Option<&str>, _: rigger::code_view::Tests, _: f64) -> GraphRead {
    panic!("the served route opens no whole-graph projection")
}

/// A runs provider no request but the runs list's may consult.
pub fn runs_unread() -> Result<RunsView, String> {
    panic!("only the runs list reads the runs")
}

/// An owed provider no request but the owed list's may consult.
pub fn owed_unread() -> Result<OwedView, String> {
    panic!("only the owed list reads what is owed")
}

/// A provider of one run that no request but one about a run may consult.
pub fn run_unread(_: &str) -> Result<Option<OpenedRun>, String> {
    panic!("only a request about one run reads that run")
}

/// A workflow provider no request but the workflow's may consult.
pub fn workflow_unread() -> Result<WorkflowView, String> {
    panic!("only the workflow's request reads the workflow")
}

/// A provider of the parts words name that no request but the palette's may consult.
pub fn words_unread(_: &[String]) -> Result<Parts, String> {
    panic!("only the palette's request reads the parts words name")
}

/// A part provider no request but one about a part may consult.
pub fn part_unread(_: &str) -> Result<Found, String> {
    panic!("only a request about a part reads a part")
}

/// A provider of the project's memory that no request but the memory's and a part's records' may
/// consult.
pub fn memory_unread() -> Result<Sidecar, String> {
    panic!("only a request for its records reads the memory")
}

/// A provider of the meetings that no request but the room's may consult.
pub fn room_unread(_: Option<&MetOn>, _: Option<Position>) -> Result<RoomView, String> {
    panic!("only the room's request reads the meetings")
}

/// A provider of the project's messages that no request but the messages' may consult.
pub fn messages_unread(_: &Sought, _: Option<Position>) -> Result<MessagesView, String> {
    panic!("only the messages' request reads the messages")
}

/// A provider of the run's matters that no request but the console stream's may consult.
pub fn matters_unread(
    _: &[Event],
    _: &[Event],
    _: &BTreeMap<String, Waiting>,
) -> Result<Vec<Matter>, String> {
    panic!("only the console's stream reads the run's matters")
}

/// A provider of where places stand in the code that no request but a record's may consult.
pub fn places_unread(_: &[String]) -> Result<Vec<Standing>, String> {
    panic!("only a record's request reads where its places stand")
}

/// A provider of whether the record can be read that no request but the liveness's may consult.
pub fn record_unread() -> Result<(), String> {
    panic!("only the liveness reads whether the record can be read")
}

/// `GET target` through the in-process dash router over `graph` (no events, no liveness),
/// asserting it is served 200.
pub fn served(graph: &Graph, target: &str) -> Response {
    let liveness: HashMap<String, u64> = HashMap::new();
    let resp = route(
        "GET",
        target,
        &[],
        graph,
        &[],
        &liveness,
        0,
        "rigger-run",
        "origin/main",
        &[],
    );
    assert_eq!(resp.status, 200, "GET {target} must be served 200");
    resp
}

/// [`served`]'s body, parsed as JSON.
pub fn served_json(graph: &Graph, target: &str) -> serde_json::Value {
    let resp = served(graph, target);
    serde_json::from_slice(&resp.body)
        .unwrap_or_else(|e| panic!("the served {target} body must be valid JSON: {e}"))
}

/// The raw bytes of `GET target` against a real dash served on an ephemeral loopback port
/// whose providers all panic - the routes under test read no store, graph or registry.
pub fn get_raw(target: &str) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose runs provider alone answers, with `runs`.
pub fn get_raw_reading_runs(
    target: &str,
    runs: impl Fn() -> Result<RunsView, String> + Send + Sync + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs,
        owed_unread,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose owed provider alone answers, with `owed`.
pub fn get_raw_reading_owed(
    target: &str,
    owed: impl Fn() -> Result<OwedView, String> + Send + Sync + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose provider of an opened run alone answers, with `run`.
pub fn get_raw_reading_run(
    target: &str,
    run: impl Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw_reading_run`] against a dash whose provider of the run-scoped inputs answers too, with
/// `inputs`.
pub fn get_raw_reading_run_beside(
    target: &str,
    run: impl Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
    inputs: impl Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
) -> Vec<u8> {
    let addr = serving(
        inputs,
        graph_unread,
        runs_unread,
        owed_unread,
        run,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    );
    raw_answer(addr, target)
}

/// [`get_raw`] against a dash whose workflow provider alone answers, with `workflow`.
pub fn get_raw_reading_workflow(
    target: &str,
    workflow: impl Fn() -> Result<WorkflowView, String> + Send + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose provider of the parts words name alone answers, with `words`.
pub fn get_raw_reading_words(
    target: &str,
    words: impl Fn(&[String]) -> Result<Parts, String> + Send + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow_unread,
        words,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose part provider alone answers, with `part`.
pub fn get_raw_reading_part(
    target: &str,
    part: impl Fn(&str) -> Result<Found, String> + Send + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow_unread,
        words_unread,
        part,
        memory_unread,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose provider of the project's memory alone answers, with `memory`.
pub fn get_raw_reading_memory(
    target: &str,
    memory: impl Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory,
        places_unread,
    )
}

/// [`get_raw`] against a dash whose providers of the project's memory and of where places stand in
/// the code alone answer, with `memory` and `places`.
pub fn get_raw_reading_record(
    target: &str,
    memory: impl Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    places: impl Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
) -> Vec<u8> {
    get_raw_reading(
        target,
        runs_unread,
        owed_unread,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory,
        places,
    )
}

/// [`get_raw`] against a dash whose runs provider is `runs`, whose owed provider is `owed`, whose
/// provider of an opened run is `run`, whose workflow provider is `workflow`, whose provider of the
/// parts words name is `words`, whose part provider is `part`, whose provider of the project's memory
/// is `memory` and whose provider of where places stand in the code is `places`.
fn get_raw_reading(
    target: &str,
    runs: impl Fn() -> Result<RunsView, String> + Send + Sync + 'static,
    owed: impl Fn() -> Result<OwedView, String> + Send + Sync + 'static,
    run: impl Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
    workflow: impl Fn() -> Result<WorkflowView, String> + Send + 'static,
    words: impl Fn(&[String]) -> Result<Parts, String> + Send + 'static,
    part: impl Fn(&str) -> Result<Found, String> + Send + 'static,
    memory: impl Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    places: impl Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
) -> Vec<u8> {
    let addr = serving(
        inputs_unread,
        graph_unread,
        runs,
        owed,
        run,
        workflow,
        words,
        part,
        memory,
        places,
    );
    raw_answer(addr, target)
}

/// The address of a dash whose provider of an opened run alone answers, with `run`.
pub fn serving_run(
    run: impl Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
) -> SocketAddr {
    serving(
        inputs_unread,
        graph_unread,
        runs_unread,
        owed_unread,
        run,
        workflow_unread,
        words_unread,
        part_unread,
        memory_unread,
        places_unread,
    )
}

/// The address of a dash whose providers of the whole graph, the runs, what is owed, the project's
/// memory and where places stand in the code alone answer, with `graph`, `runs`, `owed`, `memory` and
/// `places`: all that the project's understanding is made of.
pub fn serving_understanding(
    graph: impl Fn(Option<&str>, rigger::code_view::Tests, f64) -> GraphRead + Send + Sync + 'static,
    runs: impl Fn() -> Result<RunsView, String> + Send + Sync + 'static,
    owed: impl Fn() -> Result<OwedView, String> + Send + Sync + 'static,
    memory: impl Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    places: impl Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
) -> SocketAddr {
    serving(
        inputs_unread,
        graph,
        runs,
        owed,
        run_unread,
        workflow_unread,
        words_unread,
        part_unread,
        memory,
        places,
    )
}

/// The address of a dash served on an ephemeral loopback port over the provider of the run-scoped inputs
/// `provider`, the whole-graph provider `graph` and the providers [`get_raw_reading`] names, every other one panicking.
fn serving(
    provider: impl Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
    graph: impl Fn(Option<&str>, rigger::code_view::Tests, f64) -> GraphRead + Send + Sync + 'static,
    runs: impl Fn() -> Result<RunsView, String> + Send + Sync + 'static,
    owed: impl Fn() -> Result<OwedView, String> + Send + Sync + 'static,
    run: impl Fn(&str) -> Result<Option<OpenedRun>, String> + Send + Sync + 'static,
    workflow: impl Fn() -> Result<WorkflowView, String> + Send + 'static,
    words: impl Fn(&[String]) -> Result<Parts, String> + Send + 'static,
    part: impl Fn(&str) -> Result<Found, String> + Send + 'static,
    memory: impl Fn() -> Result<Sidecar, String> + Send + Sync + 'static,
    places: impl Fn(&[String]) -> Result<Vec<Standing>, String> + Send + Sync + 'static,
) -> SocketAddr {
    let state_graph_provider = |_instance: Option<&str>, _events: &[Event]| -> GraphRead {
        panic!("the served route draws no run-seeded graph")
    };
    let to_land_provider =
        |_instance: Option<&str>, _events: &[Event], _base: &str| -> Option<HandOver> {
            panic!("the served route asks of no run how it is landed")
        };
    let calls_provider = |_instance: Option<&str>,
                          _seeds: &[String],
                          _dir: Direction,
                          _depth: i64,
                          _floor: &str,
                          _tests: rigger::code_view::Tests|
     -> CallGraph { panic!("the served route opens no calls projection") };
    let instances_provider =
        || -> Vec<InstanceView> { panic!("the served route reads no instance registry") };

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind an ephemeral loopback port");
    let addr = listener.local_addr().expect("learn the bound port");
    // Never joined: `serve_on` loops over `listener.incoming()` for the life of the
    // process, exactly like every other real-socket dash test in this tree drives it.
    std::thread::spawn(move || {
        let _ = dash::serve_on(
            listener,
            provider,
            state_graph_provider,
            to_land_provider,
            graph,
            calls_provider,
            instances_provider,
            runs,
            owed,
            run,
            workflow,
            words,
            part,
            memory,
            places,
            room_unread,
            messages_unread,
            matters_unread,
            record_unread,
            3,
            |_, _| "rigger-run".to_string(),
            "origin/main",
            PROJECT,
        );
    });
    addr
}

/// The raw bytes the dash at `addr` answers `GET target` with.
pub fn raw_answer(addr: SocketAddr, target: &str) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut client = loop {
        match TcpStream::connect(addr) {
            Ok(s) => break s,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("never connected to the served dash on {addr}: {e}"),
        }
    };
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set a read timeout on the client");
    let req = format!("GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    client.write_all(req.as_bytes()).expect("write the request");
    let mut raw = Vec::new();
    client
        .read_to_end(&mut raw)
        .expect("read the served response to EOF (Connection: close)");
    raw
}

/// Start the dash on a FRESH ephemeral loopback port - `graph_provider` behind its lazy
/// whole-graph provider (`/api/graph` reads it), `poll_graph` behind its state graph provider -
/// and fetch `GET path` once, returning the raw HTTP response, or `None` on a genuine
/// socket-level failure.
///
/// The listener this attempt binds is HANDED to `serve_on`, never dropped and re-bound. That is
/// load-bearing: releasing it first would leave the port free for the whole handoff window, so a
/// sibling test's `bind(0)` in the same binary could be handed it; one `serve` then wins the
/// re-bind and the loser's client CONNECTS SUCCESSFULLY to it and reads the OTHER test's fixture -
/// a content failure no connect-error retry can see, reddening only on a loaded machine. Owning
/// the port from `bind` through `serve_on` closes that window by construction: a response returned
/// here is always this attempt's own server's.
pub fn try_fetch_over<G, R>(path: &str, graph_provider: G, poll_graph: Graph) -> Option<String>
where
    G: Fn(Option<&str>, rigger::code_view::Tests, f64) -> R + Send + Sync + 'static,
    R: Into<GraphRead>,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let addr = listener.local_addr().ok()?;

    let provider = |_instance: Option<&str>| -> Result<DashInputs, String> {
        Ok((
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            dash::Questions::none(),
            None,
        ))
    };
    let state_graph_provider =
        move |_instance: Option<&str>, _events: &[Event]| GraphRead::from(poll_graph.clone());
    let calls_provider =
        |_: Option<&str>,
         _: &[String],
         _: Direction,
         _: i64,
         _: &str,
         _tests: rigger::code_view::Tests| CallGraph::default();
    let instances_provider = Vec::new;
    // A detached server thread: `serve_on` loops until the process ends; we drive one request.
    std::thread::spawn(move || {
        let _ = dash::serve_on(
            listener,
            provider,
            state_graph_provider,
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
            room_unread,
            messages_unread,
            matters_unread,
            record_unread,
            3,
            |_, _| "rigger-run".to_string(),
            "origin/main",
            PROJECT,
        );
    });

    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut client = loop {
        match TcpStream::connect(addr) {
            Ok(s) => break s,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    };
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
    if client.write_all(req.as_bytes()).is_err() {
        return None;
    }
    let mut resp = String::new();
    match client.read_to_string(&mut resp) {
        Ok(_) => Some(resp),
        Err(_) => None,
    }
}

/// Fetch through `attempt` over a real loopback socket, RETRYING the whole port handoff on a
/// socket-level transient. Each attempt owns its own port (see [`try_fetch_over`]), so a retry
/// never returns another server's response; `what` names the request in the failure.
pub fn fetch_with_retry(what: &str, attempt: impl Fn() -> Option<String>) -> String {
    for _ in 0..200 {
        if let Some(resp) = attempt() {
            return resp;
        }
    }
    panic!(
        "the dash server never served {what} over the real socket after many fresh-port attempts"
    );
}

/// A whole-graph provider serving `graph` for every instance.
pub fn graph_provider_of(
    graph: Graph,
) -> impl Fn(Option<&str>, rigger::code_view::Tests, f64) -> Graph + Send + Sync + 'static {
    move |_instance: Option<&str>, _tests: rigger::code_view::Tests, _: f64| graph.clone()
}

/// `GET path` over a real loopback socket against a dash whose whole-graph and state-poll
/// providers both serve `graph`.
pub fn fetch_served(path: &str, graph: &Graph) -> String {
    fetch_served_split(path, graph, graph)
}

/// `GET path` over a real loopback socket against a dash serving two DISTINCT graphs -
/// `whole_graph` behind the lazy whole-graph provider and `poll_graph` behind the state-poll
/// provider - so whatever crosses the wire proves which provider it read.
pub fn fetch_served_split(path: &str, whole_graph: &Graph, poll_graph: &Graph) -> String {
    fetch_with_retry(path, || {
        try_fetch_over(
            path,
            graph_provider_of(whole_graph.clone()),
            poll_graph.clone(),
        )
    })
}

/// A raw HTTP response split into its header block and its body bytes.
pub fn split_response(raw: &[u8]) -> (&str, &[u8]) {
    let sep = b"\r\n\r\n";
    let idx = raw
        .windows(sep.len())
        .position(|w| w == sep)
        .expect("a served HTTP response has a header/body terminator");
    let header = std::str::from_utf8(&raw[..idx]).expect("HTTP headers are ASCII/UTF-8");
    let body = &raw[idx + sep.len()..];
    (header, body)
}

/// The value of header `name` (case-insensitive) in a raw header block.
pub fn header_value<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    headers.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The served console shell's HTML.
pub fn served_console_body() -> String {
    let raw = get_raw("/console");
    let (_, body) = split_response(&raw);
    std::str::from_utf8(body)
        .expect("the console shell is UTF-8 HTML")
        .to_string()
}

/// The served console page carries every one of `needles`.
pub fn assert_served_console_page_carries(needles: &[&str]) {
    assert_console_body_carries(&served_console_body(), needles);
}

/// The served console page `body` carries every one of `needles`.
pub fn assert_console_body_carries(body: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            body.contains(needle),
            "missing {needle:?} in the served console page: {body}"
        );
    }
}

/// The body of a raw HTTP response read as text.
pub fn body_of(resp: &str) -> &str {
    resp.split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .expect("a served response body")
}

/// The JSON body of a whole HTTP `response`, asserted served `200` for `view`.
pub fn served_ok_json(view: &str, response: Option<String>) -> serde_json::Value {
    let response = response.unwrap_or_else(|| panic!("the dash never served {view}"));
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "{view} is served 200: {response}"
    );
    let body = body_of(&response);
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{view} answers JSON ({e}): {body}"))
}

/// How long a probe keeps trying to get a complete response out of a just-spawned server
/// before it gives up and reports that the server never came up. A real dash answers in well
/// under a second, so 5s keeps ample margin while bounding how long each of the many tests that
/// poll through [`http_probe`] waits on a dash that never starts.
const SERVER_READY_SECS: u64 = 5;

/// How long ONE attempt waits for the server to answer. Shorter than
/// [`SERVER_READY_SECS`] on purpose: an attempt that stalls must leave the deadline room
/// for further attempts, because "answered nothing yet" is what a server still coming up
/// looks like.
const ATTEMPT_READ_SECS: u64 = 3;

/// ONE complete HTTP GET attempt of `path` at `hostport` over a raw TCP socket (the test
/// crate has no HTTP client): connect, send, read to EOF, and answer with the WHOLE response
/// (status line + headers + body). `None` means this ATTEMPT produced no complete response.
///
/// Every way an attempt can come up short is the same one answer - a refused connect, a
/// failed write, a read that timed out, a peer that closed with nothing, or a reply with no
/// header terminator - because to a caller probing a server that is still coming up they are
/// all the same fact, and only [`http_probe`] decides when that stops being acceptable.
pub fn http_attempt(hostport: &str, path: &str) -> Option<String> {
    http_send(hostport, "GET", path)
}

/// [`http_attempt`] with the request's `method` given.
pub fn http_send(hostport: &str, method: &str, path: &str) -> Option<String> {
    http_send_within(
        hostport,
        method,
        path,
        Duration::from_secs(ATTEMPT_READ_SECS),
    )
}

/// One GET of `path` from a dash that has said where it serves ([`started_dash`]), so nothing but
/// its read is waited for: as long as its start is, since a loaded machine slows both.
pub fn http_answer(hostport: &str, path: &str) -> Option<String> {
    http_send_within(hostport, "GET", path, DASH_READY)
}

/// [`http_send`], each read of the answer waiting at most `wait`.
fn http_send_within(hostport: &str, method: &str, path: &str, wait: Duration) -> Option<String> {
    let mut stream = TcpStream::connect(hostport).ok()?;
    stream.set_read_timeout(Some(wait)).ok()?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp).ok()?;
    // A response without a header terminator is not a response: the peer accepted the
    // connection and closed (or dribbled) without answering, which is a server that has not
    // finished coming up, NOT a server that answered something unexpected.
    resp.contains("\r\n\r\n").then_some(resp)
}

/// Poll `hostport` for `path` until a WHOLE response arrives, on a bounded deadline.
///
/// Bringing a server up is not one instant but a sequence - the child is spawned, then binds,
/// then accepts, then answers - and a probe fired anywhere before the end of it comes back
/// empty-handed for a reason that says nothing about whether the server works. Retrying only
/// the CONNECT covers just the first of those steps: the kernel completes a handshake into the
/// backlog the moment the port is bound, so a connect starts succeeding while the server is
/// still too busy to answer, and a probe that gave up there reported a healthy server as dead
/// on a loaded machine. So the whole exchange is what gets retried. A server that never
/// answers within the deadline still fails LOUD (the safe direction), never a false green.
pub fn http_probe(hostport: &str, path: &str) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(SERVER_READY_SECS);
    loop {
        if let Some(resp) = http_attempt(hostport, path) {
            return Some(resp);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The arguments of a `rigger dash` on an ephemeral loopback port, which prints the address it
/// bound and ends once its stdin closes.
pub const EPHEMERAL_DASH: [&str; 4] = ["dash", "--port-from", "0", "--exit-on-stdin-close"];

/// How long a started dash has to report the address it serves at, and then to answer one request of
/// [`http_answer`].
const DASH_READY: Duration = Duration::from_secs(30);

/// Start `dash`, a `rigger dash` with [`EPHEMERAL_DASH`]'s arguments, and answer the guard that
/// owns it from its spawn, ending it when dropped, with the `host:port` it reports serving at.
pub fn started_dash(dash: Command) -> (dash::ReapedChild, String) {
    started_dash_saying(dash, Stdio::null())
}

/// [`started_dash`], its error output going to `said`.
pub fn started_dash_saying(mut dash: Command, said: Stdio) -> (dash::ReapedChild, String) {
    let child = dash
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(said)
        .spawn()
        .expect("spawn rigger dash");
    let mut dash = dash::ReapedChild::new(child);
    let mut served = None;
    dash.read_lines_until(Instant::now() + DASH_READY, |line| {
        match line.strip_prefix("http://") {
            Some(at) => {
                served = Some(at.trim_end_matches('/').to_string());
                ControlFlow::Break(())
            }
            None => ControlFlow::Continue(()),
        }
    });
    (
        dash,
        served.expect("the dash never reported the address it serves at"),
    )
}

/// Connect to a dash server that is still starting, retrying for up to four seconds.
pub fn connect_with_retry(addr: SocketAddr) -> TcpStream {
    for _ in 0..200 {
        if let Ok(s) = TcpStream::connect(addr) {
            return s;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the dash server never became reachable on {addr}");
}

/// One SSE frame as a test reads it off the wire: the `event:` name, the optional `id:`
/// line (only the server's `event` frames carry one - `adj-u94c3-verdict-reject-stream-
/// reconnect-duplicate-events`'s fix, the one signal a real `EventSource` needs to send a
/// meaningful `Last-Event-ID` on its own native reconnect) and the `data:` line's raw text
/// (never re-parsed here beyond what a real `EventSource` client itself would see).
#[derive(Debug)]
pub struct Frame {
    pub event: String,
    pub id: Option<String>,
    pub data: String,
}

/// The names of the frames in which a stream tells of itself: how often it says that it is open, and
/// how its read of the run went.
const OF_THE_STREAM: [&str; 2] = ["period", "read"];

/// The next SSE frame off `r` that tells of the run or says that the stream is open, whatever the
/// stream tells of itself before it ([`OF_THE_STREAM`]), or `None` on EOF.
pub fn read_frame(r: &mut impl BufRead) -> Option<Frame> {
    std::iter::from_fn(|| read_any_frame(r)).find(|f| !OF_THE_STREAM.contains(&&f.event[..]))
}

/// Read exactly one SSE frame (`event: <name>\nid: <id>\ndata: <json>\n\n`, the `id:` line
/// optional) off `r`, or `None` on EOF.
pub fn read_any_frame(r: &mut impl BufRead) -> Option<Frame> {
    let mut event = None;
    let mut id = None;
    let mut data = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None; // EOF mid-frame: the connection closed.
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("event: ") {
            event = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("id: ") {
            id = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("data: ") {
            data = Some(v.to_string());
        }
    }
    Some(Frame {
        event: event.unwrap_or_default(),
        id,
        data: data.unwrap_or_default(),
    })
}

/// The next record the dash sends on `stream`, as its frame carries it, whatever it says between.
pub fn next_record(stream: &mut impl BufRead) -> Frame {
    next_frame(stream, "event")
}

/// The next frame named `event` the dash sends on `stream`, whatever it says between, waited for no longer
/// than half a minute.
pub fn next_frame(stream: &mut impl BufRead, event: &str) -> Frame {
    let waited = Instant::now() + Duration::from_secs(30);
    let frames = std::iter::from_fn(|| read_any_frame(stream));
    let mut frames = frames.take_while(|_| Instant::now() < waited);
    let found = frames.find(|frame| frame.event == event);
    found.unwrap_or_else(|| panic!("the dash streams a frame named {event}"))
}

/// Open a `GET /api/console/stream?since=<since>` connection and hand back a buffered reader
/// positioned right after the response headers, having asserted the framing headers a real
/// `EventSource` cares about.
pub fn open_stream(addr: SocketAddr, since: u64) -> BufReader<TcpStream> {
    open_stream_with_progress_since(addr, since, 0)
}

/// Like [`open_stream`], but also names `progress_since` - the snapshot's own
/// `progress_head` cursor a real client threads through so the stream's progress floor is
/// fixed at connect time from it, never from whatever the stream's own first live poll
/// happens to observe (`adj-u94c2-verdict-reject-progress-floor-race`).
pub fn open_stream_with_progress_since(
    addr: SocketAddr,
    since: u64,
    progress_since: u64,
) -> BufReader<TcpStream> {
    open_stream_with_query(
        addr,
        &format!("since={since}&progress_since={progress_since}"),
    )
}

/// Open a `GET /api/console/stream?<query>` connection with an arbitrary raw query string
/// (e.g. to name `instance=` alongside `since=`/`progress_since=`), asserting the same
/// framing headers [`open_stream`] does. The one place that builds the stream request,
/// so `open_stream`/`open_stream_with_progress_since` and any test naming its own extra
/// param share this exact header handling rather than each re-implementing it.
pub fn open_stream_with_query(addr: SocketAddr, query: &str) -> BufReader<TcpStream> {
    open_stream_with_query_and_headers(addr, query, &[])
}

/// Connect to `GET /api/console/stream?<query>` and read back the raw status line and a
/// `BufReader` positioned right after the response headers - the one place that
/// builds the stream request, so every opener below (200-asserting or not) shares this
/// exact connect/write/status-line handling rather than re-implementing it.
pub fn send_stream_request(
    addr: SocketAddr,
    query: &str,
    extra_headers: &[(&str, &str)],
) -> (String, BufReader<TcpStream>) {
    let mut client = TcpStream::connect(addr).expect("connect to the served dash");
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set a read timeout on the client");
    let mut req = format!("GET /api/console/stream?{query} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in extra_headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    req.push_str("\r\n");
    client.write_all(req.as_bytes()).expect("write the request");
    let mut reader = BufReader::new(client);

    let mut status = String::new();
    reader.read_line(&mut status).expect("read the status line");
    (status.trim_end_matches(['\r', '\n']).to_string(), reader)
}

/// Like [`open_stream_with_query`], but also names extra request headers (e.g. a real
/// `EventSource`'s own native `Last-Event-ID` on its automatic reconnect - never a value a
/// test picks in place of the server's own `id:` line). Asserts the framing headers a real
/// `EventSource` cares about: every stream opened through here is expected to
/// answer 200; a case that is not (the retained-window guard's `410`) reads the status
/// line directly through [`send_stream_request`] instead.
pub fn open_stream_with_query_and_headers(
    addr: SocketAddr,
    query: &str,
    extra_headers: &[(&str, &str)],
) -> BufReader<TcpStream> {
    let (status, mut reader) = send_stream_request(addr, query, extra_headers);
    assert!(
        status.starts_with("HTTP/1.1 200"),
        "the stream must answer 200: {status}"
    );
    let mut content_type = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read a header line");
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-type") {
                content_type = Some(v.trim().to_string());
            }
        }
    }
    assert_eq!(
        content_type.as_deref(),
        Some("text/event-stream"),
        "the stream's Content-Type must be text/event-stream"
    );
    reader
}

/// What each `<tag>` block of a served page holds, in the page's order.
pub fn page_blocks<'a>(page: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
    let closed = |rest: &'a str| rest.split_once(&close).map(|(block, _)| block);
    let blocks: Option<Vec<_>> = page.split(&open).skip(1).map(closed).collect();
    blocks.unwrap_or_else(|| panic!("the served page closes each {open}"))
}

/// The inline scripts of a served page, one after another as a browser runs them.
pub fn page_script(page: &str) -> String {
    let scripts = page_blocks(page, "script");
    assert!(!scripts.is_empty(), "the served page carries a <script>");
    scripts.join("\n")
}

/// Run `harness_src` under node against `page`'s script and return (success, stdout, stderr).
pub fn run_page_harness(page: &str, harness_src: &str) -> (bool, String, String) {
    let script = page_script(page);

    let dir = tempfile::tempdir().expect("a scratch dir for the runtime harness");
    let harness_path = dir.path().join("harness.js");
    let script_path = dir.path().join("page-script.js");
    std::fs::write(&harness_path, harness_src).expect("write the runtime harness");
    std::fs::write(&script_path, script).expect("write the served page script");

    let out = Command::new("node")
        // Without it a wasm memory reserves more address space than the test runner's cap allows.
        .arg("--disable-wasm-trap-handler")
        .arg(&harness_path)
        .arg(&script_path)
        .output()
        .expect("spawn node to drive the served page");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Run `harness_src` under node against `page`'s script, asserting node succeeds and prints
/// `ok_token` - the sentinel that proves the driver ran to its end; a failure reports `claim`,
/// what the harness proves. Skipped (loudly) when there is no `node` runtime on PATH - node is
/// present on dev machines and ubuntu-latest CI, so only a machine without it skips.
pub fn node_harness_claims_on(page: &str, harness_src: &str, ok_token: &str, claim: &str) {
    if !super::fixtures::tool_available("node", "--version") {
        eprintln!(
            "SKIP: no `node` runtime on PATH. This runtime guard needs node (present on dev \
             machines and on ubuntu-latest CI); install node to run it."
        );
        return;
    }
    let (ok, stdout, stderr) = run_page_harness(page, harness_src);
    assert!(
        ok,
        "{claim}, but node failed:\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
    assert!(
        stdout.contains(ok_token),
        "the runtime harness must confirm '{ok_token}':\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
}
