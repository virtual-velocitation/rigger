//! A throwaway KurrentDB server in a container, for every test that drives the KurrentDB
//! adapter against a real one: the adapter's own contract test and the root suites'
//! server-backed wiring tests.

use rigger::eventstore::kurrentdb::Store;
use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};
use testcontainers::bollard::errors::Error as BollardError;
use testcontainers::bollard::models::PortBinding;
use testcontainers::core::error::ClientError;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt, TestcontainersError};

/// The server's gRPC port inside its container.
const KURRENTDB_PORT: u16 = 2113;

/// The server's image, name then tag. The tag is a pinned release, so every run proves the
/// contract against the same server and a registry hiccup on a floating tag never fails a test.
pub const KURRENTDB_IMAGE: (&str, &str) = ("kurrentplatform/kurrentdb", "26.2.2");

/// The label, key then value, on every container a test fixture starts. The test gate's container
/// snippet (`.rigger/gates/container-env.sh`) removes each container carrying this key once it is
/// older than RIGGER_TEST_CONTAINER_MAX_AGE_S, so a server left running by a test a signal ended
/// is removed by the next gate run. The snippet spells the key in shell, and
/// `tests/principle_gates_wiring.rs` pins that spelling to this constant.
pub const TEST_CONTAINER_LABEL: (&str, &str) = ("rigger.test", "true");

/// How many times [`start_kurrentdb`] starts the server's container before a start whose image
/// pull broke in transit fails the test ([`start_failure`]).
pub const START_ATTEMPTS: u32 = 3;

/// How long [`start_kurrentdb`] waits after a start whose image pull broke in transit before it
/// starts again.
pub const START_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// The lock file whose holder is the one test on the machine that is starting a container
/// ([`in_turn`]). It is a constant, never a directory read from the environment: the test runner
/// gives a test binary its own temporary and cache directories, and every clone, gate and test
/// binary must wait on the same file.
pub const START_TURN: &str = if cfg!(windows) {
    r"C:\ProgramData\rigger-test-container-start.lock"
} else {
    "/tmp/rigger-test-container-start.lock"
};

/// What `start` returns, run while this call alone holds the lock on the file `turn`. It waits for
/// the starts before it however long they take, and the OS gives the turn up when `start` returns,
/// panics or its process ends. A child process forked meanwhile keeps the lock until it execs,
/// which only makes the next start wait that much longer.
pub fn in_turn<T>(turn: &Path, start: impl FnOnce() -> T) -> T {
    let _held = turn_file(turn)
        .and_then(|file| file.lock().map(|()| file))
        .unwrap_or_else(|e| panic!("no turn to start a container on {}: {e}", turn.display()));
    start()
}

/// The lock file `turn`, made when absent and then readable by every user. It is opened only to
/// read, and asked to be created only when absent, since in a shared temporary directory Linux
/// refuses both a write to and a creating open of a file another user made.
fn turn_file(turn: &Path) -> std::io::Result<File> {
    match File::open(turn) {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        opened => return opened,
    }
    match File::create_new(turn) {
        #[cfg(unix)]
        Ok(made) => {
            use std::os::unix::fs::PermissionsExt;
            made.set_permissions(std::fs::Permissions::from_mode(0o444))?;
        }
        #[cfg(not(unix))]
        Ok(_) => {}
        // Another start made it first.
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    File::open(turn)
}

/// What a failed container start means for the test that asked for the server.
#[derive(Debug, PartialEq, Eq)]
pub enum StartFailure {
    /// The container is started again, after [`START_RETRY_BACKOFF`].
    Retry,
    /// The test passes as skipped, its body never run.
    Skip,
    /// The test fails with the start's error.
    Fail,
}

/// What [`start_kurrentdb`] does with a container start that failed on its `attempt`-th try
/// (counted from 1), given the DOCKER_HOST the test process sees.
///
/// It retries, on every attempt before [`START_ATTEMPTS`], an image pull whose stream to a
/// reachable runtime broke before the image arrived: the pull's bollard error is a transport
/// one - `IOError` (the response body ending inside a JSON line, tokio-util's "bytes remaining
/// on stream", or any other read failure on the connection), `HyperResponseError` or
/// `HyperLegacyError` (the HTTP exchange failing mid-response) or `RequestTimeoutError`. A pull
/// the runtime answered with an error - `DockerResponseServerError` or `DockerStreamError`,
/// such as "pull access denied" or a missing tag - stands, since a second pull gets the same
/// answer.
///
/// It skips only when no container runtime is reachable: DOCKER_HOST unset (or empty, which
/// the test gate's container snippet reads as unset too) and either no socket where the client
/// looks for one, or a socket that refuses the connection - which arrives as the failure of the
/// start's first call to the runtime, the container's creation. Every other failure - a
/// startup timeout, a pull the runtime refused, a broken pull on the last attempt, a port
/// binding, any daemon error - fails the test, and so does every failure once DOCKER_HOST
/// names a runtime. The snippet exports it when it found podman's socket, and ends the gate when an
/// installed runtime does not answer, so a test the gate runs skips only on a machine with no
/// container runtime installed.
pub fn start_failure(
    docker_host: Option<&str>,
    error: &TestcontainersError,
    attempt: u32,
) -> StartFailure {
    if attempt < START_ATTEMPTS
        && matches!(
            error,
            TestcontainersError::Client(ClientError::PullImage {
                err: BollardError::IOError { .. }
                    | BollardError::HyperResponseError { .. }
                    | BollardError::HyperLegacyError { .. }
                    | BollardError::RequestTimeoutError,
                ..
            })
        )
    {
        return StartFailure::Retry;
    }
    let no_runtime = match error {
        TestcontainersError::Client(ClientError::Init(BollardError::SocketNotFoundError(_))) => {
            true
        }
        TestcontainersError::Client(ClientError::CreateContainer(e)) => {
            std::iter::successors(Some(e as &(dyn std::error::Error + 'static)), |e| {
                e.source()
            })
            .filter_map(|e| e.downcast_ref::<std::io::Error>())
            .any(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
        }
        _ => false,
    };
    if no_runtime && docker_host.is_none_or(str::is_empty) {
        StartFailure::Skip
    } else {
        StartFailure::Fail
    }
}

/// Run `body` against a throwaway KurrentDB server ([`start_kurrentdb`]), handed its connection
/// string, then remove the server's container whatever `body` did - on the runtime that started
/// it, since a container handle dropped outside its runtime aborts the test binary and leaves the
/// container running - and re-raise a panic `body` raised, so a failed assertion still fails the
/// test. When no container runtime is reachable `body` never runs and the test passes as skipped.
pub fn with_kurrentdb(body: impl FnOnce(&str)) {
    with_kurrentdb_container(|conn, _| body(conn));
}

/// [`with_kurrentdb`] with `body` also handed the id of the server's container.
pub fn with_kurrentdb_container(body: impl FnOnce(&str, &str)) {
    let rt = container_runtime();
    let Some((container, conn)) = start_kurrentdb(&rt) else {
        return; // no container runtime: gracefully skipped
    };
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| body(&conn, container.id())));
    let _ = rt.block_on(container.rm());
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// How many records the server at `conn` has read from its log since it started, those a filtered read
/// passes over included: its own count, `kurrentdb_io_events_total`. The server answers a request
/// that follows another at once with the sample it took for that one, so it is asked until it has taken
/// a new one, which counts every read made before this call.
pub fn records_the_server_read(conn: &str) -> u64 {
    let at = conn.trim_start_matches("kurrentdb://");
    let at = at.split('?').next().unwrap();
    // The count, and the time of the sample it is of. HTTP/1.0 is answered in one piece.
    let sample = || {
        let mut server = TcpStream::connect(at).expect("the server answers");
        write!(server, "GET /metrics HTTP/1.0\r\nHost: {at}\r\n\r\n").unwrap();
        let mut metrics = String::new();
        server.read_to_string(&mut metrics).unwrap();
        let counts = |line: &&str| {
            line.starts_with("kurrentdb_io_events_total{") && line.contains(r#"activity="read""#)
        };
        let line = metrics.lines().find(counts);
        let line = line.unwrap_or_else(|| panic!("the server counts no reads: {metrics}"));
        let mut fields = line.rsplit(' ').map(|field| field.parse::<u64>().unwrap());
        let taken = fields.next().unwrap();
        (taken, fields.next().unwrap())
    };
    let (standing, _) = sample();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (taken, count) = sample();
        if taken != standing {
            return count;
        }
        assert!(Instant::now() < deadline, "the server takes no new sample");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A start as a server holds it, its data and its envelope as given: for [`put_on_a_server`].
pub fn a_stored_start(id: uuid::Uuid, data: Vec<u8>, envelope: Vec<u8>) -> kurrentdb::EventData {
    kurrentdb::EventData::binary(rigger::spawn::TYPE_SPAWN_REQUESTED, data.into())
        .id(id)
        .metadata(envelope.into())
}

/// Put `records` on the end of `stream` on the server at `conn` as they are, past the adapter: what
/// a rigger of another age wrote there, or a record no append of this one would write.
pub fn put_on_a_server(conn: &str, stream: String, records: Vec<kurrentdb::EventData>) {
    container_runtime().block_on(async {
        let server = kurrentdb::Client::new(conn.parse().unwrap()).unwrap();
        let options = Default::default();
        let landed = server.append_to_stream(stream, &options, records);
        landed.await.unwrap();
    });
}

/// The runtime [`with_kurrentdb`] starts and removes its server's container on. It runs on the
/// thread that blocks on it and spawns no worker of its own, whatever the core count: it has
/// nothing to do between the start and the removal, and every thread a test process holds
/// costs a stack and an allocator arena of address space under the runner's cap.
pub fn container_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime to drive the container")
}

/// The labels on container `id` and the host ports it publishes, read through the runtime the
/// environment names. It inspects that one container, so another container's state - rootless
/// podman reports one mid-stop as `stopping`, a state bollard cannot deserialize - never reaches
/// the read, which a listing of every container on the host would.
pub fn container_labels_and_host_ports(
    id: &str,
) -> Result<(HashMap<String, String>, Vec<u16>), BollardError> {
    use testcontainers::bollard::Docker;
    let inspected = container_runtime().block_on(async {
        Docker::connect_with_defaults()?
            .inspect_container(id, None)
            .await
    })?;
    let labels = inspected.config.and_then(|c| c.labels).unwrap_or_default();
    let ports = inspected
        .network_settings
        .and_then(|n| n.ports)
        .into_iter()
        .flatten()
        .flat_map(|(_, bindings)| bindings.into_iter().flatten())
        .filter_map(|b| b.host_port?.parse().ok())
        .collect();
    Ok((labels, ports))
}

/// Boot a single-node, insecure, in-memory KurrentDB and return it with a connection string
/// the adapter already accepts. The host side of the port is whichever one the container
/// runtime picks, read back from the container, so runs that overlap (a mutation sweep's
/// parallel copies, two units testing at once, two tests of one binary) never compete for
/// one. Each start waits for the machine's one turn ([`in_turn`]) and gives it up as the start
/// returns, so the servers start one at a time and then run side by side. Starts the container
/// again, up to [`START_ATTEMPTS`] times, while its image pull breaks
/// in transit. Returns `None` - after saying why on stderr, so the caller skips cleanly - when no
/// container runtime is reachable, and panics with the error on any other failed start
/// ([`start_failure`]).
fn start_kurrentdb(rt: &tokio::runtime::Runtime) -> Option<(ContainerAsync<GenericImage>, String)> {
    let (name, tag) = KURRENTDB_IMAGE;
    let request = || {
        GenericImage::new(name, tag)
            .with_exposed_port(KURRENTDB_PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout("IS LEADER"))
            .with_env_var("KURRENTDB_INSECURE", "true")
            .with_env_var("KURRENTDB_MEM_DB", "true")
            .with_env_var("KURRENTDB_RUN_PROJECTIONS", "None")
            .with_env_var("KURRENTDB_NODE_PORT", KURRENTDB_PORT.to_string())
            // An empty host port lets the runtime pick one. The address is explicit because podman
            // reports a picked port's address as empty unless one was asked for, and testcontainers
            // reads back only a binding whose address parses.
            .with_host_config_modifier(|host| {
                host.publish_all_ports = Some(false);
                host.port_bindings = Some(HashMap::from([(
                    KURRENTDB_PORT.tcp().to_string(),
                    Some(vec![PortBinding {
                        host_ip: Some("0.0.0.0".to_string()),
                        host_port: Some(String::new()),
                    }]),
                )]));
            })
            // The test gate's container snippet removes a labelled container a signal left behind.
            .with_labels([TEST_CONTAINER_LABEL])
    };
    let mut attempt = 1;
    let container = loop {
        let image = request();
        let e = match in_turn(Path::new(START_TURN), || rt.block_on(image.start())) {
            Ok(c) => break c,
            Err(e) => e,
        };
        match start_failure(std::env::var("DOCKER_HOST").ok().as_deref(), &e, attempt) {
            StartFailure::Retry => {
                eprintln!(
                    "the KurrentDB container did not start (attempt {attempt} of \
                     {START_ATTEMPTS}), starting again: {e}"
                );
                std::thread::sleep(START_RETRY_BACKOFF);
                attempt += 1;
            }
            StartFailure::Skip => {
                eprintln!(
                    "skipping: no KurrentDB container (no container runtime is reachable): {e}"
                );
                return None;
            }
            StartFailure::Fail => panic!("the KurrentDB container did not start: {e}"),
        }
    };
    match rt
        .block_on(container.get_host_port_ipv4(KURRENTDB_PORT))
        .map_err(|e| format!("the server's port was not published: {e}"))
        .and_then(|port| ready(format!("kurrentdb://localhost:{port}?tls=false")))
    {
        Ok(conn) => Some((container, conn)),
        Err(why) => {
            let _ = rt.block_on(container.rm());
            panic!("{why}");
        }
    }
}

/// `conn` once the adapter can connect to it. The readiness log line precedes gRPC accept and
/// the adapter connects eagerly with no retry, so its own connect is polled rather than a fixed
/// grace trusted.
fn ready(conn: String) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Store::open(&conn).is_err() {
        if Instant::now() >= deadline {
            return Err("KurrentDB never became ready".to_string());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(conn)
}
