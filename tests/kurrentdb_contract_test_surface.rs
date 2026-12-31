//! Spec 47, criterion 3 - the KurrentDB contract test surface.
//!
//! Criterion 3 says: "the existing KurrentDB contract test compiles and runs (or
//! gracefully skips without a container runtime) in BOTH lanes." Retiring the
//! build-time `kurrentdb` cargo feature un-gated the adapter module - and with it the
//! backend-agnostic contract test `passes_the_contract` in
//! `crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs`, which drives `eventstore::contract::assert_contract`
//! against a real KurrentDB container. That test now compiles into EVERY lane's
//! `cargo test`, and it must keep four properties, none of which any other test pins:
//!
//!   1. UN-GATED IN EVERY LANE. The adapter file carries no `#[cfg(feature = ...)]`
//!      gate, so both the adapter AND its contract test compile and run in the default
//!      lane and the `--no-default-features` lane alike. The sibling
//!      `kurrentdb_always_available.rs` scan only catches the ONE retired feature name
//!      (`kurrentdb`); a regression that re-gated the contract test behind ANY other
//!      cargo feature (`#[cfg(feature = "integration")]`, say) would silently compile it
//!      out of a lane and slip past that scan. This guard forbids ANY cargo-feature gate
//!      in the adapter file, so the contract test cannot be conditionally compiled out of
//!      either lane again.
//!
//!   2. SKIPS ONLY WITHOUT A CONTAINER RUNTIME. The contract test needs a container runtime;
//!      a CI box without one (the common case) must stay GREEN, and a box with one must never
//!      report green with the test unrun. The test runs through the shared fixture
//!      `with_kurrentdb` (tests/common/fixtures/kurrentdb.rs), which starts its container
//!      through `start_kurrentdb` and hands a failed start to the one decision `start_failure`.
//!      It skips - a stderr notice, `None`, and `with_kurrentdb_container` RETURNS without running the
//!      test's body - only when no runtime is reachable: DOCKER_HOST unset and no socket where
//!      the client looks for one, or a socket that refuses the connection. An image pull whose
//!      stream to the runtime broke is retried, up to `START_ATTEMPTS` starts in all. Every other
//!      failure (a startup timeout, a pull the runtime refused, a port binding, a daemon error,
//!      a broken pull on the last attempt) fails the test with its error, and so does every
//!      failure once DOCKER_HOST names a runtime, since the test gate's container snippet
//!      exports it exactly when it found one. Both regressions are
//!      SILENT: a skip turned into a panic reds only on the boxes that lack a runtime, and a
//!      failure turned into a skip stays green everywhere with the suites unrun, because the
//!      test runner hides a passing test's stderr. These guards fail at `cargo test` time
//!      instead.
//!
//!   3. ONE START AT A TIME ON THE MACHINE. Each start of a container runs in the machine's one turn
//!      (`in_turn` on the lock file `START_TURN`), whichever clone, gate or test binary asks, and a
//!      test waits for its turn however long the starts before it take. The turn covers the start
//!      alone, never a backoff or a test's body, so the tests themselves still run side by side.
//!
//!   4. A PINNED SERVER IMAGE. The fixture's image (`KURRENTDB_IMAGE`) carries a release tag,
//!      never a floating one such as `latest`: a floating tag proves the contract against
//!      whatever the registry serves that day, and a failed pull of it turns the suite red with
//!      no change in the tree.
//!
//! Deliberately NOT feature-gated and it touches no backend symbol: it reads the adapter
//! source as text (resolved from `CARGO_MANIFEST_DIR`, so it is CWD-independent), drives
//! the fixture's decision on the client errors a failed start returns and reads the fixture's
//! image constant, identically in both
//! feature lanes, a real member of each lane's `cargo test` battery.

use crate::common;

// Unix only: the runtime stand-ins below are unix sockets.
#[cfg(unix)]
use common::fixtures::container_runtime;
use common::fixtures::{
    in_turn, start_failure, StartFailure, KURRENTDB_IMAGE, START_ATTEMPTS, START_TURN,
};
#[cfg(unix)]
use common::fixtures::{lock_holder, OwnedChild};
use common::repo::repo_text;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;
use testcontainers::bollard::errors::Error as BollardError;
#[cfg(unix)]
use testcontainers::bollard::{Docker, API_DEFAULT_VERSION};
use testcontainers::core::error::ClientError;
#[cfg(unix)]
use testcontainers::core::error::WaitContainerError;
use testcontainers::TestcontainersError;

/// The body of the first `fn <name>(` in `src`, from its opening `{` to the matching `}`
/// (brace-balanced, so nested blocks are included). Panics if the function or a balanced
/// body is absent - the guard is worthless if it silently matches nothing.
fn fn_body(src: &str, name: &str) -> String {
    // Through the `(`, so `with_kurrentdb` never matches its prefix-sharing `with_kurrentdb_container`.
    let sig = format!("fn {name}(");
    let at = src
        .find(&sig)
        .unwrap_or_else(|| panic!("`{sig}` not found in the adapter source"));
    let open = src[at..]
        .find('{')
        .map(|i| at + i)
        .unwrap_or_else(|| panic!("`{sig}` has no opening brace"));
    let mut depth = 0usize;
    for (idx, ch) in src[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return src[open..=open + idx].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{sig}` body has unbalanced braces");
}

/// CRITERION 3, part one - the backend-agnostic contract test is PRESENT and un-gated,
/// so it compiles and runs in BOTH lanes. `passes_the_contract` is the test that runs
/// `eventstore::contract::assert_contract` against a real KurrentDB; deleting it would
/// silently drop the store's only real-backend contract coverage. And the adapter file
/// must carry NO `#[cfg(feature = ...)]` gate: a cargo-feature predicate would compile
/// the adapter (and the contract test with it) OUT of whichever lane lacks that feature,
/// breaking "runs in BOTH lanes". Space-insensitive so `feature="x"` is caught too.
#[test]
fn the_contract_test_is_present_and_never_gated_on_a_cargo_feature() {
    let src = repo_text("crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs");

    assert!(
        src.contains("fn passes_the_contract"),
        "crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs must still define the backend-agnostic contract test \
         `passes_the_contract` (spec 47 criterion 3: the existing contract test compiles and runs \
         in both lanes) - it is gone"
    );

    let squeezed: String = src.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !squeezed.contains("cfg(feature="),
        "the KurrentDB adapter (crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs) must carry NO `#[cfg(feature = ...)]` \
         gate: the build-time feature is retired (spec 47), so a cargo-feature predicate here would \
         compile the adapter and its `passes_the_contract` contract test OUT of the lane that lacks \
         the feature, breaking 'compiles and runs in BOTH lanes'"
    );
}

/// CRITERION 3, part two - the contract test SKIPS ONLY WITHOUT A CONTAINER RUNTIME. Every
/// KurrentDB-backed test runs through the one shared fixture `with_kurrentdb`, which boots its
/// server through `start_kurrentdb` (tests/common/fixtures/kurrentdb.rs): the start is the
/// fixture's only one, runs alone in the machine's one turn (`in_turn`) and is never
/// force-unwrapped, a failed one goes to `start_failure` with the DOCKER_HOST the process sees and
/// the attempt it was, that decision's `Retry` arm starts again, its `Skip` arm is the fixture's
/// ONLY skip - the one no-runtime notice and the one `None` - and its `Fail` arm panics with the
/// start's error. `with_kurrentdb_container` (which `with_kurrentdb` delegates to) returns on that `None`, and `passes_the_contract` runs through
/// `with_kurrentdb`. A regression in any of them is SILENT (see the module header), so it is
/// pinned here at `cargo test` time.
#[test]
fn the_contract_test_skips_only_without_a_container_runtime() {
    let squeeze = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    let source = squeeze(&repo_text("tests/common/fixtures/kurrentdb.rs"));
    let fixture = squeeze(&fn_body(
        &repo_text("tests/common/fixtures/kurrentdb.rs"),
        "start_kurrentdb",
    ));
    let start_at = fixture.find("image.start()").unwrap_or_else(|| {
        panic!(
            "`start_kurrentdb` must attempt to start a container (`image.start()`) - it is the \
             step that can be absent, and the skip is its failure path; found neither"
        )
    });

    // The start result must be handled, never force-unwrapped: `.expect(` / `.unwrap(`
    // applied to the start would PANIC a runtime-less box instead of skipping it.
    for forced in ["image.start())).unwrap", "image.start())).expect"] {
        assert!(
            !fixture.contains(forced),
            "`start_kurrentdb` must not force-unwrap the container start ({forced}...): a box \
             with no container runtime must SKIP (spec 47 criterion 3), not panic"
        );
    }

    // The start is the fixture's only one, and it runs in the machine's one turn, which covers
    // nothing else: the closure handed to `in_turn` is the start alone.
    assert_eq!(
        source.matches(".start()").count(),
        1,
        "the fixture must start a container in one place, the one that takes the turn"
    );
    assert!(
        fixture[..start_at].ends_with("matchin_turn(Path::new(START_TURN),||rt.block_on("),
        "the container start must run in the machine's one turn; what precedes it is:\n{}",
        &fixture[..start_at]
    );

    // Within the loop around the start, the start's error - from every failed start, none
    // dropped - goes straight to the one decision with the DOCKER_HOST the process sees and the
    // attempt it was; from there to the `};` that closes the loop, its `Retry` arm waits and
    // starts again, its `Skip` arm prints the no-runtime notice and returns `None`, and its
    // `Fail` arm panics with the error.
    let handled = "image.start())){Ok(c)=>breakc,Err(e)=>e,};";
    let decision = "matchstart_failure(std::env::var(\"DOCKER_HOST\").ok().as_deref(),&e,attempt){";
    let rest = &fixture[start_at..];
    assert!(
        rest.starts_with(handled) && rest[handled.len()..].starts_with(decision),
        "a failed container start must go to the one decision `start_failure`, handed the \
         DOCKER_HOST this process sees, the start's error and the attempt it was; the start \
         handling is:\n{rest}"
    );
    let rest = &rest[handled.len()..];
    let window = &rest[..rest.find("};").unwrap_or(rest.len())];
    let retry = window
        .split_once("StartFailure::Retry=>")
        .and_then(|(_, arms)| arms.split_once("StartFailure::Skip=>"))
        .map(|(retry, _)| retry)
        .unwrap_or_else(|| {
            panic!(
                "the decision's `Retry` arm must come before its `Skip` arm; the start handling \
                 is:\n{window}"
            )
        });
    assert!(
        fixture[..start_at].contains("loop{")
            && retry.contains("std::thread::sleep(START_RETRY_BACKOFF);")
            && retry.contains("attempt+=1;"),
        "the `Retry` arm must wait the backoff and start again, inside the loop around the \
         start; it is:\n{retry}"
    );
    let (skip, fail) = window
        .split_once("StartFailure::Skip=>")
        .and_then(|(_, arms)| arms.split_once("StartFailure::Fail=>"))
        .unwrap_or_else(|| {
            panic!(
                "the decision's `Skip` arm must come before its `Fail` arm; the start handling \
                 is:\n{window}"
            )
        });
    assert!(
        skip.contains("eprintln!(\"skipping:noKurrentDBcontainer(nocontainerruntimeisreachable)")
            && skip.contains("returnNone;"),
        "the `Skip` arm must print the no-runtime notice and return `None`; it is:\n{skip}"
    );
    assert!(
        fail.contains("panic!(") && fail.contains("{e}"),
        "the `Fail` arm must fail the test with the start's error; it is:\n{fail}"
    );
    for (skip_mark, what) in [("returnNone", "`None`"), ("skipping:", "skip notice")] {
        assert_eq!(
            source.matches(skip_mark).count(),
            1,
            "the decision's `Skip` arm must be the fixture's only {what}: any other is a skip \
             path that does not ask whether a runtime is reachable"
        );
    }

    // The one lifecycle lives in `with_kurrentdb_container`: it boots through that start, returns
    // on its `None`, removes the container and re-raises the body's panic. `with_kurrentdb` only
    // delegates to it, so no second lifecycle exists; the contract test runs through it.
    let fixture_source = repo_text("tests/common/fixtures/kurrentdb.rs");
    let lifecycle = squeeze(&fn_body(&fixture_source, "with_kurrentdb_container"));
    for (needle, what) in [
        (
            "start_kurrentdb(&rt)else{return;",
            "boot through `start_kurrentdb` and return when it yields no container",
        ),
        ("container.rm()", "remove the container"),
        ("resume_unwind(", "re-raise a panic from the body"),
    ] {
        assert!(
            lifecycle.contains(needle),
            "`with_kurrentdb_container` is the one lifecycle and must {what} (spec 47 criterion 3); \
             its body is:\n{lifecycle}"
        );
    }
    let delegate = squeeze(&fn_body(&fixture_source, "with_kurrentdb"));
    assert!(
        delegate.contains("with_kurrentdb_container(")
            && !delegate.contains("start_kurrentdb(")
            && !delegate.contains("catch_unwind"),
        "`with_kurrentdb` must only delegate to `with_kurrentdb_container`, never run a second \
         lifecycle; its body is:\n{delegate}"
    );
    let contract = squeeze(&fn_body(
        &repo_text("crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs"),
        "passes_the_contract",
    ));
    assert!(
        contract.contains("with_kurrentdb(|"),
        "`passes_the_contract` must run through the shared `with_kurrentdb` fixture, which skips \
         when no container runtime is reachable (spec 47 criterion 3); its body is:\n{contract}"
    );
}

/// The turn's lock file is one path for every clone, gate and test binary on the machine: spelled
/// whole here, since a tree that names another path no longer waits for the others' starts, and a
/// constant, since the test runner gives a test binary its own temporary and cache directories.
#[test]
fn the_turn_to_start_a_container_is_one_file_for_the_whole_machine() {
    let file = if cfg!(windows) {
        r"C:\ProgramData\rigger-test-container-start.lock"
    } else {
        "/tmp/rigger-test-container-start.lock"
    };
    assert_eq!(START_TURN, file);
}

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

    // The other process's output is held open until it ends: its test runner writes there again once
    // the wait for the turn passes a minute, and would end on a closed pipe.
    let (mut other, said) = in_turn(std::path::Path::new(START_TURN), || {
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
        let mut said = BufReader::new(other.child().stdout.take().unwrap());
        assert!(
            said.by_ref()
                .lines()
                .any(|line| line.unwrap().ends_with("asking")),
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
    drop(said);
    let reported = String::from_utf8_lossy(&ended.stderr);
    assert!(
        reported.lines().any(|line| {
            line.starts_with("the KurrentDB container did not start: ")
                && line.ends_with(STAND_IN_ANSWER)
        }),
        "the other process must report the runtime's answer to its start:\n{reported}"
    );
}

/// Nextest, which the mutation gate runs the suite under, ends no single test: a limit on one test
/// would count its wait for the turn, which grows with every start queued on the machine.
#[test]
fn nextest_ends_no_test_that_waits_for_its_turn() {
    let config = repo_text(".config/nextest.toml");
    let settings: Vec<&str> = config
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(
        settings,
        ["[profile.default]", "slow-timeout = { period = \"60s\" }"]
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
