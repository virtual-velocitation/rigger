//! Spec 47, criterion 3 - the KurrentDB contract test surface.
//!
//! Criterion 3 says: "the existing KurrentDB contract test compiles and runs (or
//! gracefully skips without a container runtime) in BOTH lanes." That test,
//! `passes_the_contract` in `crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs`, starts its
//! server through the shared fixture `with_kurrentdb` (tests/common/fixtures/kurrentdb.rs), and
//! this file pins three properties of that fixture:
//!
//!   1. SKIPS ONLY WITHOUT A CONTAINER RUNTIME. The contract test needs a container runtime;
//!      a CI box without one (the common case) must stay GREEN, and a box with one must never
//!      report green with the test unrun. The fixture hands a failed start to the one decision
//!      `start_failure`. That skips only when no runtime is reachable: DOCKER_HOST unset and no
//!      socket where the client looks for one, or a socket that refuses the connection. An image
//!      pull whose stream to the runtime broke is retried, up to `START_ATTEMPTS` starts in all.
//!      Every other failure (a startup timeout, a pull the runtime refused, a port binding, a
//!      daemon error, a broken pull on the last attempt) fails the test, and so does every
//!      failure once DOCKER_HOST names a runtime, since the test gate's container snippet
//!      exports it exactly when it found one. Both regressions of
//!      that decision are SILENT: a skip turned into a failure reds only on the boxes that lack a
//!      runtime, and a failure turned into a skip stays green everywhere with the suites unrun,
//!      because the test runner hides a passing test's stderr. The tests here drive
//!      `start_failure` itself, so either one fails at `cargo test` time instead. What the
//!      fixture then does with a skip is not driven here.
//!
//!   2. ONE START AT A TIME ON THE MACHINE. Each start of a container runs in the machine's one turn
//!      (`in_turn` on the lock file `START_TURN`), whichever clone, gate or test binary asks, and a
//!      test waits for its turn however long the starts before it take.
//!
//!   3. A PINNED SERVER IMAGE. The fixture's image (`KURRENTDB_IMAGE`) carries a release tag,
//!      never a floating one such as `latest`: a floating tag proves the contract against
//!      whatever the registry serves that day, and a failed pull of it turns the suite red with
//!      no change in the tree.
//!
//! Deliberately NOT feature-gated and it touches no backend symbol: it drives the fixture's turn
//! and its decision on the client errors a failed start returns, and reads the fixture's image
//! constant, identically in both feature lanes, a real member of each lane's `cargo test` battery.

use crate::common;

// Unix only: the runtime stand-ins below are unix sockets.
#[cfg(unix)]
use common::fixtures::container_runtime;
use common::fixtures::{
    in_turn, start_failure, StartFailure, KURRENTDB_IMAGE, START_ATTEMPTS, START_TURN,
};
#[cfg(unix)]
use common::fixtures::{lock_holder, OwnedChild};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;
use testcontainers::bollard::errors::Error as BollardError;
#[cfg(unix)]
use testcontainers::bollard::{Docker, API_DEFAULT_VERSION};
use testcontainers::core::error::ClientError;
#[cfg(unix)]
use testcontainers::core::error::WaitContainerError;
use testcontainers::TestcontainersError;

/// While `hold` keeps the turn on the file it is handed, a start asked for on another thread does
/// not run; once `hold`'s answer is dropped it runs, and hands back what the start returned.
fn a_start_waits_for<H>(hold: impl FnOnce(&std::path::Path) -> H) {
    let dir = tempfile::tempdir().unwrap();
    let turn = dir.path().join("start.lock");
    let held = hold(&turn);
    let (asking, asked) = channel();
    let (starting, started) = channel();
    std::thread::scope(|scope| {
        let waiter = scope.spawn(|| {
            asking.send(()).unwrap();
            in_turn(&turn, || {
                starting.send(()).unwrap();
                "started"
            })
        });
        asked.recv().unwrap();
        assert_eq!(
            started.recv_timeout(Duration::from_millis(200)),
            Err(RecvTimeoutError::Timeout),
            "a start must not run while another holds the turn"
        );
        drop(held);
        assert_eq!(waiter.join().unwrap(), "started");
        assert_eq!(started.try_recv(), Ok(()));
    });
}

/// Another test of the same process holds the turn: its start is running on another thread, and
/// ends when the sender handed back is dropped.
#[test]
fn a_start_waits_for_the_start_of_another_test_in_its_process() {
    a_start_waits_for(|turn| {
        let turn = turn.to_path_buf();
        let (running, runs) = channel();
        let (end, ends) = channel::<()>();
        std::thread::spawn(move || {
            in_turn(&turn, || {
                running.send(()).unwrap();
                let _ = ends.recv();
            });
        });
        runs.recv().unwrap();
        end
    });
}

/// Another process holds the turn, and gives it up by ending, however it ends.
// Unix only: the holder is a shell.
#[cfg(unix)]
#[test]
fn a_start_waits_for_the_start_of_another_process() {
    a_start_waits_for(|turn| OwnedChild::new(lock_holder(turn)));
}

/// What the stand-in runtime below answers a start with.
#[cfg(unix)]
const STAND_IN_ANSWER: &str = "the stand-in runtime starts nothing";

/// THE OTHER PROCESS: the shared fixture's own start, run by the test below against the runtime it
/// names in DOCKER_HOST. It is ignored because it asserts nothing by itself.
#[cfg(unix)]
#[test]
#[ignore = "driven as a subprocess by the_fixture_starts_no_container_while_another_start_holds_the_machines_turn"]
fn the_fixture_starts_a_container_in_a_process_of_its_own() {
    println!("asking");
    common::fixtures::with_kurrentdb(|_| ());
}

/// The fixture itself, in another test process with another clone's working directory, home,
/// temporary and cache directories, asks its runtime for nothing while a start here holds the
/// machine's turn, and makes its start once the turn is given up: what it then reports is that
/// runtime's answer, never the wait.
// Unix only: the stand-in runtime is a unix socket.
#[cfg(unix)]
#[test]
fn the_fixture_starts_no_container_while_another_start_holds_the_machines_turn() {
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
    use std::process::{Command, Stdio};

    let clone = tempfile::tempdir().unwrap();
    let socket = clone.path().join("runtime.sock");
    let runtime = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    runtime.set_nonblocking(true).unwrap();

    // Its stdout stays read-open until it ends: after a long wait for the turn the test harness
    // there writes a warning to it, and a closed pipe would end the process.
    let (mut other, _said) = in_turn(std::path::Path::new(START_TURN), || {
        let mut other = OwnedChild::new(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "--nocapture"])
                .arg("kurrentdb_contract_test_surface::the_fixture_starts_a_container_in_a_process_of_its_own")
                .current_dir(clone.path())
                .env("DOCKER_HOST", format!("unix://{}", socket.display()))
                .env("HOME", clone.path())
                .env("TMPDIR", clone.path())
                .env("XDG_CACHE_HOME", clone.path())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut said = BufReader::new(other.child().stdout.take().unwrap()).lines();
        assert!(
            said.any(|line| line.unwrap().ends_with("asking")),
            "the other process must reach the fixture"
        );
        // A connection waits in the socket's queue until it is taken, so one made at any moment of
        // the pause is seen here.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            runtime.accept().map(|_| ()).map_err(|e| e.kind()),
            Err(ErrorKind::WouldBlock),
            "the fixture must not reach the runtime while another start holds the turn"
        );
        (other, said)
    });

    // The turn is given up: the start waits only for those queued before it.
    let mut start = loop {
        match runtime.accept() {
            Ok((start, _)) => break start,
            Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
        }
        assert_eq!(
            other.child().try_wait().unwrap(),
            None,
            "the other process ended without making its start"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    start.set_nonblocking(false).unwrap();
    assert_ne!(start.read(&mut [0; 4096]).unwrap(), 0);
    let body = format!("{{\"message\":\"{STAND_IN_ANSWER}\"}}");
    write!(
        start,
        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let ended = other.into_child().wait_with_output().unwrap();
    let reported = String::from_utf8_lossy(&ended.stderr);
    assert!(
        reported.lines().any(|line| {
            line.starts_with("the KurrentDB container did not start: ")
                && line.ends_with(STAND_IN_ANSWER)
        }),
        "the other process must report the runtime's answer to its start:\n{reported}"
    );
}

/// The first start makes the turn's file for every user of the machine to lock, and leaves it for
/// the next, whose turn needs no right to write it: one another user made is taken the same way.
// Unix only: the file's mode is what opens it to another user.
#[cfg(unix)]
#[test]
fn the_turns_file_is_made_once_for_every_user_and_never_removed() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let turn = dir.path().join("start.lock");
    let after_a_start = || {
        in_turn(&turn, || ());
        let file = std::fs::metadata(&turn).unwrap();
        (file.ino(), file.permissions().mode() & 0o777)
    };
    let made = after_a_start();
    assert_eq!(made.1, 0o444);
    assert_eq!(after_a_start(), made);
}

/// The fixture's server image is a pinned release, a dotted numeric version tag: a floating tag
/// such as `latest` proves the contract against whatever the registry serves that day, and a
/// failed pull of it turns the suite red with no change in the tree.
#[test]
fn the_fixture_image_is_pinned_to_a_release_tag() {
    let (name, tag) = KURRENTDB_IMAGE;
    assert!(
        !tag.is_empty()
            && tag
                .split('.')
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
        "the KurrentDB image `{name}:{tag}` must be pinned to a release tag (digits and dots, \
         e.g. `26.2.2`), never a floating tag"
    );
}

/// The DOCKER_HOST the test gate's container snippet exports when it finds the podman socket.
const GATE_DOCKER_HOST: &str = "unix:///run/user/1000/podman/podman.sock";

/// The two failed starts that mean no container runtime is reachable, each the error the client
/// really returns: no socket where it looks for one (docker's default path, when DOCKER_HOST is
/// unset), and a socket that exists but refuses the connection, which arrives as the failure of
/// a start's first call to the runtime, the container's creation.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
fn no_runtime_failures() -> [TestcontainersError; 2] {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
    let no_socket = Docker::connect_with_unix(&path("absent.sock"), 120, API_DEFAULT_VERSION)
        .expect_err("no socket where nothing created one");
    // A stream socket bound to the path and never listening, so the path exists and refuses every
    // connection. A socket that once listened can still accept one while a process another test
    // spawns holds a copy of its descriptor between fork and exec, and the start then reaches it.
    tokio::net::UnixSocket::new_stream()
        .unwrap()
        .bind(path("refusing.sock"))
        .unwrap();
    let docker = Docker::connect_with_unix(&path("refusing.sock"), 120, API_DEFAULT_VERSION)
        .expect("a client for a socket that exists");
    let refused = container_runtime()
        .block_on(docker.create_container(None, Default::default()))
        .expect_err("a socket nothing listens on refuses the connection");
    [
        TestcontainersError::Client(ClientError::Init(no_socket)),
        TestcontainersError::Client(ClientError::CreateContainer(refused)),
    ]
}

/// Failed starts on a runtime the client reached, one per way a start fails there: the server
/// never reports ready in time, the runtime refuses the image's pull, the port does not bind, the
/// daemon refuses to create the container, the runtime accepts the connection and closes it before
/// answering.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
fn reachable_runtime_failures() -> [TestcontainersError; 5] {
    let daemon = |message: &str| BollardError::DockerResponseServerError {
        status_code: 500,
        message: message.to_string(),
    };
    [
        TestcontainersError::Client(ClientError::CreateContainer(closed_before_answering())),
        TestcontainersError::WaitContainer(WaitContainerError::StartupTimeout),
        TestcontainersError::Client(ClientError::PullImage {
            descriptor: format!("{}:{}", KURRENTDB_IMAGE.0, KURRENTDB_IMAGE.1),
            err: daemon("pull access denied"),
        }),
        TestcontainersError::Client(ClientError::StartContainer(daemon(
            "port is already allocated",
        ))),
        TestcontainersError::Client(ClientError::CreateContainer(daemon(
            "no space left on device",
        ))),
    ]
}

/// The error the client returns when the runtime accepts its connection and closes it before the
/// request is sent: the client hands the unsent request back as `Canceled`. On the one-thread
/// runtime the accepting task closes the connection before the client's connection task first runs.
/// It shuts the connection down rather than dropping it, since a process another test spawns can
/// hold a copy of the descriptor between fork and exec and keep a dropped one open.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
fn closed_before_answering() -> BollardError {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("closing.sock");
    let error = container_runtime().block_on(async {
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (connection, _) = listener.accept().await.unwrap();
            connection
                .into_std()
                .unwrap()
                .shutdown(std::net::Shutdown::Both)
                .unwrap();
        });
        Docker::connect_with_unix(path.to_str().unwrap(), 120, API_DEFAULT_VERSION)
            .expect("a client for a socket that exists")
            .create_container(None, Default::default())
            .await
            .expect_err("a connection closed before the answer fails the creation")
    });
    assert!(
        error.to_string().ends_with("client error (Canceled)"),
        "a connection the runtime closed before answering fails as `Canceled`: {error}"
    );
    error
}

/// A start that reached no container runtime skips the test while DOCKER_HOST is unset, or
/// empty, which the test gate's container snippet reads as unset too.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
#[test]
fn the_fixture_skips_a_start_that_reaches_no_container_runtime() {
    for error in no_runtime_failures() {
        for unset in [None, Some("")] {
            assert_eq!(
                start_failure(unset, &error, 1),
                StartFailure::Skip,
                "DOCKER_HOST {unset:?}: {error}"
            );
        }
    }
}

/// A start that fails on a runtime the client reached fails the test, never a skip.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
#[test]
fn the_fixture_fails_a_start_that_fails_on_a_reachable_runtime() {
    for error in reachable_runtime_failures() {
        assert_eq!(
            start_failure(None, &error, 1),
            StartFailure::Fail,
            "{error}"
        );
    }
}

/// Once DOCKER_HOST names a runtime - the test gate's container snippet exports it exactly when
/// it found one - no failed start skips the test, not even one that reached nothing there.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
#[test]
fn the_fixture_never_skips_once_docker_host_names_a_runtime() {
    for error in no_runtime_failures()
        .into_iter()
        .chain(reachable_runtime_failures())
    {
        assert_eq!(
            start_failure(Some(GATE_DOCKER_HOST), &error, 1),
            StartFailure::Fail,
            "{error}"
        );
    }
}

/// Failed pulls whose stream to a reachable runtime broke before the image arrived, each as the
/// client returns it: the response body ending inside a JSON line (tokio-util's "bytes remaining
/// on stream", the CI flake), and the request outliving the client's timeout.
fn transient_pull_failures() -> [TestcontainersError; 2] {
    let pull = |err: BollardError| {
        TestcontainersError::Client(ClientError::PullImage {
            descriptor: format!("{}:{}", KURRENTDB_IMAGE.0, KURRENTDB_IMAGE.1),
            err,
        })
    };
    [
        pull(BollardError::IOError {
            err: std::io::Error::other("bytes remaining on stream"),
        }),
        pull(BollardError::RequestTimeoutError),
    ]
}

/// A pull whose stream broke is retried on every attempt before the last, whatever DOCKER_HOST
/// says: the runtime answered the start, so the next pull can complete.
#[test]
fn the_fixture_retries_a_pull_whose_stream_broke() {
    for error in transient_pull_failures() {
        for docker_host in [None, Some(""), Some(GATE_DOCKER_HOST)] {
            for attempt in 1..START_ATTEMPTS {
                assert_eq!(
                    start_failure(docker_host, &error, attempt),
                    StartFailure::Retry,
                    "DOCKER_HOST {docker_host:?}, attempt {attempt}: {error}"
                );
            }
        }
    }
}

/// The retry is bounded: a pull whose stream broke on the last of `START_ATTEMPTS` starts fails
/// the test with that error.
#[test]
fn the_fixture_fails_a_broken_pull_on_its_last_attempt() {
    assert_eq!(
        START_ATTEMPTS, 3,
        "the fixture starts its server at most three times"
    );
    for error in transient_pull_failures() {
        for docker_host in [None, Some(GATE_DOCKER_HOST)] {
            assert_eq!(
                start_failure(docker_host, &error, START_ATTEMPTS),
                StartFailure::Fail,
                "DOCKER_HOST {docker_host:?}: {error}"
            );
        }
    }
}

/// A start the runtime refused or never reached is not retried on any attempt: a denied pull, a
/// startup timeout or a daemon error fails at once, and no runtime skips at once.
// Unix only: the runtime is reached over a unix socket.
#[cfg(unix)]
#[test]
fn the_fixture_never_retries_a_start_the_runtime_refused_or_never_reached() {
    for attempt in 1..=START_ATTEMPTS {
        for error in reachable_runtime_failures() {
            assert_eq!(
                start_failure(None, &error, attempt),
                StartFailure::Fail,
                "attempt {attempt}: {error}"
            );
        }
        for error in no_runtime_failures() {
            assert_eq!(
                start_failure(None, &error, attempt),
                StartFailure::Skip,
                "attempt {attempt}: {error}"
            );
        }
    }
}
