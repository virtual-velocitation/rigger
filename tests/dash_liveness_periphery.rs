//! What the built binary's dash answers `GET /liveness` with (spec 307): whether it can read its
//! project's record, inside the time its askers wait.

use crate::common;
use crate::console_page::dash_over;

use common::cli::{
    append_run_events, corrupt_the_store, rigger_file, run_stream_identity, start_run,
    temp_rigger_project, write_store_conn,
};
use common::fixtures::NOT_A_DATABASE;
use common::served::{body_of, header_value, http_attempt, http_probe, split_response};
use rigger::dash::{DASH_HEADER, DASH_PROBE_WINDOW_MS};
use rigger::eventstore::namespace::Namespaced;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

const HEALTHY: &str = "HTTP/1.1 200 OK";
const WRONG: &str = "HTTP/1.1 503 Service Unavailable";
const DID_NOT_ANSWER: &str = "the record did not answer within 500 ms";

/// How often a claim about time is tried before it is taken as broken: a loaded machine may be late
/// once, a dash that is late by its own doing is late each time.
const TRIES: usize = 10;

/// The status line and the words of the whole answer `answer`, which says it is text and carries the
/// dash's own header.
fn said(answer: &str) -> (&str, &str) {
    let (headers, _) = split_response(answer.as_bytes());
    assert_eq!(
        (
            header_value(headers, "Content-Type"),
            header_value(headers, DASH_HEADER)
        ),
        (
            Some("text/plain; charset=utf-8"),
            Some(env!("CARGO_PKG_VERSION"))
        ),
        "{answer}"
    );
    (headers.lines().next().unwrap(), body_of(answer))
}

/// The whole answer the dash at `served` gives `target`, asked again while it says that the record did
/// not answer, which a loaded machine makes true of a record that can be read.
fn answer_in_time(served: &str, target: &str) -> String {
    let ask = || http_probe(served, target).expect("the dash answers");
    let mut asked = std::iter::repeat_with(ask).take(TRIES);
    let in_time = asked.find(|answer| body_of(answer) != DID_NOT_ANSWER);
    in_time.unwrap_or_else(|| panic!("{target}: {DID_NOT_ANSWER}"))
}

/// GIVEN a dash and a record that comes, breaks and is put right under it, WHEN its liveness is asked,
/// THEN it is healthy where the record is there or is not made yet, which the asking does not make, and
/// otherwise 503 with the reason; and an address naming another project is answered for the dash's own.
#[test]
fn liveness_says_whether_the_dash_can_read_its_own_record() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let log = rigger_file(root, "events.db");
    let workflow = rigger_file(root, "workflow.yml");
    let unread = |why: &str| (WRONG, format!("the record cannot be read: {why}"));
    let healthy = || (HEALTHY, "healthy".to_string());
    // (the case, what is done to the record, the status line and the words)
    type Step<'a> = (&'a str, Box<dyn Fn() + 'a>, (&'a str, String));
    let steps: [Step; 6] = [
        ("no record yet", Box::new(|| {}), healthy()),
        (
            "a run recorded",
            Box::new(|| start_run(root, "r1", "specs/a.md")),
            healthy(),
        ),
        (
            "no database",
            Box::new(|| corrupt_the_store(root)),
            unread(&format!("event store: {NOT_A_DATABASE}")),
        ),
        (
            "taken away",
            Box::new(|| std::fs::remove_file(&log).unwrap()),
            healthy(),
        ),
        (
            "a workflow that does not say which store",
            Box::new(|| std::fs::write(&workflow, "store:\n  backend: [").unwrap()),
            unread(
                "config: parse store config: store.backend: invalid type: sequence, expected a \
                 string at line 2 column 12",
            ),
        ),
        (
            "that workflow taken away",
            Box::new(|| std::fs::remove_file(&workflow).unwrap()),
            healthy(),
        ),
    ];
    for (case, step, (status, words)) in steps {
        step();
        let stands = log.exists();
        for target in ["/liveness", "/liveness?instance=another"] {
            let answer = answer_in_time(&served, target);
            assert_eq!(said(&answer), (status, &words[..]), "{case}, {target}");
        }
        assert_eq!(log.exists(), stands, "{case}: asking makes no record");
    }
}

/// The liveness is refused to a request whose `Host` is not this machine's loopback, as every address is.
#[test]
fn liveness_is_refused_to_another_host() {
    let project = temp_rigger_project();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(project.path(), state.path());
    let mut asking = TcpStream::connect(&served).unwrap();
    write!(
        asking,
        "GET /liveness HTTP/1.1\r\nHost: elsewhere.test\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    asking.read_to_string(&mut answer).unwrap();
    assert_eq!(
        said(&answer),
        (
            "HTTP/1.1 403 Forbidden",
            "the dash answers only a loopback Host"
        )
    );
}

/// GIVEN a record on a server that answers, WHEN the dash's liveness is asked twice running, THEN it is
/// healthy both times: what the client of a server does before it first connects is not taken for a
/// record that did not answer. It needs a container runtime, and is skipped with a notice where there
/// is none.
#[test]
fn a_record_on_a_server_that_answers_is_healthy() {
    common::fixtures::with_kurrentdb(|conn| {
        let project = temp_rigger_project();
        let root = project.path();
        let backend = rigger::eventstore::kurrentdb::Store::open(conn).unwrap();
        let store = Namespaced::new(&backend, &run_stream_identity(root));
        append_run_events(&store, &[("RunStarted", r#"{"run":"r1"}"#)]);
        // (the case, the connection string)
        let strings = [
            ("as it stands", conn.to_string()),
            (
                "naming an interval of its own",
                format!("{conn}&discoveryInterval=5000"),
            ),
        ];
        for (case, conn) in strings {
            write_store_conn(root, &conn);
            let state = tempfile::tempdir().unwrap();
            let (_dash, served) = dash_over(root, state.path());
            let ask = || {
                let answer = http_attempt(&served, "/liveness").expect("the dash answers");
                let (status, words) = said(&answer);
                (status.to_string(), words.to_string())
            };
            let healthy = (HEALTHY.to_string(), "healthy".to_string());
            let twice = (0..TRIES).any(|_| [ask(), ask()] == [healthy.clone(), healthy.clone()]);
            assert!(twice, "{case}: {:?}", ask());
        }
    });
}

/// GIVEN a record on a server that is down, whose connection string holds a credential, WHEN the dash's
/// liveness is asked, THEN it says which server could not be reached and why, inside its wait, and
/// tells no one the credential.
#[test]
fn a_record_on_a_server_that_is_down_is_told_without_its_credential() {
    let project = temp_rigger_project();
    let root = project.path();
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .unwrap()
        .port();
    let conn = format!("kurrentdb://admin:hunter2@127.0.0.1:{port}/?tls=false");
    write_store_conn(root, &conn);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answer = answer_in_time(&served, "/liveness");
    let (status, words) = said(&answer);
    // What follows is the server's client's own words for a connection refused.
    let why = format!(
        "the record cannot be read: event store: kurrentdb: connect to \
         kurrentdb://<redacted>@127.0.0.1:{port}/?tls=false&discoveryInterval=0: event store: \
         kurrentdb: log head: gRPC connection error: "
    );
    assert_eq!((status, words.get(..why.len())), (WRONG, Some(&why[..])));
    assert!(!answer.contains("hunter2"), "{answer}");
}

/// Every connection made to `silent` so far, which does not wait for one.
fn connections_to(silent: &TcpListener) -> Vec<TcpStream> {
    std::iter::from_fn(|| match silent.accept() {
        Ok((connection, _)) => Some(connection),
        Err(e) if e.kind() == ErrorKind::WouldBlock => None,
        Err(e) => panic!("{e}"),
    })
    .collect()
}

/// A server's address that takes connections and never answers, and the connection string of a record
/// there: the client waits for the answer longer than a test runs, on one connection.
fn silent_server() -> (TcpListener, String) {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    silent.set_nonblocking(true).unwrap();
    let port = silent.local_addr().unwrap().port();
    let conn = format!("kurrentdb://127.0.0.1:{port}/?tls=false&gossipTimeout=600000");
    (silent, conn)
}

/// Whether the dash has neither answered on `asking` nor closed it.
fn still_waits(asking: &TcpStream) -> bool {
    asking.set_nonblocking(true).unwrap();
    let waits = matches!(asking.peek(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock);
    asking.set_nonblocking(false).unwrap();
    waits
}

/// GIVEN a dash another connection keeps waiting, one whose request reads a record that never answers or
/// one that has sent nothing, WHEN the liveness is asked, THEN it answers what stands of the record,
/// inside the time the probe waits, while that connection still waits.
#[test]
fn liveness_answers_in_time_while_another_connection_waits() {
    // (what the other connection sends, whether the record answers, the status line and the words)
    let silent_record = (WRONG, DID_NOT_ANSWER);
    let cases = [
        ("GET /api/state HTTP/1.1\r\n\r\n", false, silent_record),
        (
            "GET /api/console/runs HTTP/1.1\r\n\r\n",
            false,
            silent_record,
        ),
        ("", true, (HEALTHY, "healthy")),
    ];
    for (sent, answers, wanted) in cases {
        let project = temp_rigger_project();
        let root = project.path();
        start_run(root, "r1", "specs/a.md");
        let (_silent, conn) = silent_server();
        if !answers {
            write_store_conn(root, &conn);
        }
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let window = Duration::from_millis(DASH_PROBE_WINDOW_MS);
        let in_time = (0..TRIES).any(|_| {
            let mut other = TcpStream::connect(&served).unwrap();
            other.write_all(sent.as_bytes()).unwrap();
            let asked = Instant::now();
            let answer = http_attempt(&served, "/liveness");
            let took = asked.elapsed();
            answer.is_some_and(|answer| said(&answer) == wanted)
                && took < window
                && still_waits(&other)
        });
        assert!(in_time, "{wanted:?} inside {window:?}, beside {sent:?}");
    }
}

/// GIVEN a record on a server that takes the dash's connection and never answers, WHEN its liveness is
/// asked, THEN it says so inside the time the probe waits, every other address answers meanwhile, and
/// however often it is asked one read is out; and once that read ends and the record can be read, it is
/// healthy again.
#[test]
fn a_record_that_never_answers_is_said_to_inside_the_probes_wait() {
    let project = temp_rigger_project();
    let root = project.path();
    start_run(root, "r1", "specs/a.md");
    let (silent, conn) = silent_server();
    write_store_conn(root, &conn);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let window = Duration::from_millis(DASH_PROBE_WINDOW_MS);
    let in_time = (0..TRIES).any(|_| {
        let asked = Instant::now();
        let answer = http_attempt(&served, "/liveness").expect("the dash answers");
        assert_eq!(said(&answer), (WRONG, DID_NOT_ANSWER));
        asked.elapsed() < window
    });
    assert!(in_time, "it answers inside {window:?}");

    let meanwhile = (0..TRIES).any(|_| {
        let mut asking = TcpStream::connect(&served).unwrap();
        write!(asking, "GET /liveness HTTP/1.1\r\nHost: {served}\r\n\r\n").unwrap();
        let page = http_attempt(&served, "/console").expect("the page is answered");
        assert!(page.starts_with(HEALTHY), "{page}");
        let waits = still_waits(&asking);
        let mut answer = String::new();
        asking.read_to_string(&mut answer).unwrap();
        assert_eq!(said(&answer), (WRONG, DID_NOT_ANSWER));
        waits
    });
    assert!(meanwhile, "the page is answered while the liveness waits");
    let held = connections_to(&silent);
    assert_eq!(held.len(), 1, "one read is out, however often it was asked");

    std::fs::remove_file(rigger_file(root, "store.conn")).unwrap();
    drop((silent, held));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let answer = http_probe(&served, "/liveness").expect("the dash answers");
        if said(&answer) == (HEALTHY, "healthy") {
            break;
        }
        assert!(Instant::now() < deadline, "{answer}");
    }
}
