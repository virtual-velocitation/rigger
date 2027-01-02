//! The gate channel's unix adapter: a Unix domain socket readable and writable by its owner only,
//! in a private per-user directory under the runtime directory, named by the repo root's digest.

use std::io;
use std::path::{Path, PathBuf};

use rigger_domain::gate_channel::{GateChannel, GateReply, GateRequest};

use super::serving::{answer_one, exchange, served_already, ACCEPT_POLL, REQUEST_READ_TIMEOUT};
use super::{canonical_root_bytes, root_digest};

/// The gate socket path for the project rooted at `repo_root`, the one rule the driver binds by
/// and `rigger gate` asks by when no driver addressed it
/// ([`socket_to_ask`](super::socket_to_ask)): [`socket_path_under`] the runtime directory,
/// `$XDG_RUNTIME_DIR` when [`crate::home::xdg_dir`] takes it (an absolute path) and the OS temp
/// directory otherwise.
pub fn socket_path(repo_root: &Path) -> io::Result<PathBuf> {
    let runtime = crate::home::xdg_dir(std::env::var_os("XDG_RUNTIME_DIR"))
        .unwrap_or_else(std::env::temp_dir);
    socket_path_under(&runtime, repo_root)
}

/// The gate socket path for the project rooted at `repo_root` under the runtime directory
/// `runtime_dir`: `<runtime_dir>/rigger-<uid>/<first 16 hex of SHA-256 of the canonical repo
/// root>.sock`, the per-host control-path convention. Every path to one repo names one socket,
/// and the path is as long as the runtime directory plus a fixed tail. Errors when the repo root
/// does not resolve.
pub fn socket_path_under(runtime_dir: &Path, repo_root: &Path) -> io::Result<PathBuf> {
    let name = root_digest(&canonical_root_bytes(repo_root)?);
    Ok(owner_dir(runtime_dir).join(format!("{name}.sock")))
}

/// The calling user's own directory under `runtime_dir`, `rigger-<uid>`.
fn owner_dir(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(format!("rigger-{}", rustix::process::getuid().as_raw()))
}

/// Refuse a socket whose directory is not this user's alone: one another user owns, or can
/// enter, could hold a socket that user placed. A directory not there yet is no refusal.
fn check_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = match dir.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let ours = meta.is_dir() && meta.uid() == rustix::process::getuid().as_raw();
    if ours && meta.mode() & 0o077 == 0 {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "the gate socket directory {} is not this user's alone (a directory owned by this \
             user with mode 0700 is)",
            dir.display()
        ),
    ))
}

/// `e`, naming the cause when it is the OS refusing `path` as longer than a socket path may be:
/// the runtime directory it sits under is too long.
fn naming_overflow(path: &Path, e: io::Error) -> io::Error {
    if e.kind() != io::ErrorKind::InvalidInput {
        return e;
    }
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "the gate socket path {} is longer than this OS allows a socket, because the runtime \
             directory ($XDG_RUNTIME_DIR, or the temp directory when it is unset) is too long ({e})",
            path.display()
        ),
    )
}

/// Make `dir` this user's private directory: created with mode 0700 when absent, refused by
/// [`check_private`] when it is there but not private.
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => check_private(dir),
        Err(e) => Err(e),
    }
}

/// A bound gate request socket, its file removed when it drops.
pub struct GateSocket {
    path: PathBuf,
    listener: std::os::unix::net::UnixListener,
    closed: std::sync::atomic::AtomicBool,
}

impl GateSocket {
    /// Bind the socket at `path`, readable and writable by its owner only, in a directory that is
    /// the owner's alone ([`private_dir`]). A file there that no process answers (a socket a dead
    /// driver left) is reclaimed; one a live driver answers is refused with `AddrInUse`. The
    /// socket is bound under a temporary name no longer than its own, restricted, then moved into
    /// place, so no other user can connect while it is still open to them. A path longer than
    /// the OS allows a socket is `InvalidInput`.
    pub fn bind(path: &Path) -> io::Result<GateSocket> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
        // The staging name is shorter than the final one, so the OS accepting it says nothing
        // about whether a client can connect to `path`: ask for the final address first, with
        // this OS's own limit, before creating anything.
        SocketAddr::from_pathname(path).map_err(|e| naming_overflow(path, e))?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            private_dir(dir)?;
        }
        if path.symlink_metadata().is_ok() {
            if UnixStream::connect(path).is_ok() {
                return Err(served_already(path));
            }
            std::fs::remove_file(path)?;
        }
        let staging = staging_path(path)?;
        let listener = UnixListener::bind(&staging).map_err(|e| naming_overflow(path, e))?;
        let placed = std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600))
            .and_then(|()| std::fs::rename(&staging, path));
        if let Err(e) = placed {
            let _ = std::fs::remove_file(&staging);
            return Err(e);
        }
        listener.set_nonblocking(true)?;
        Ok(GateSocket {
            path: path.to_path_buf(),
            listener,
            closed: std::sync::atomic::AtomicBool::new(false),
        })
    }
}

/// The temporary name a socket is bound under before it is moved to `path`: 16 random hex digits,
/// never this process's id, since two processes in pid namespaces of their own can have one id and
/// share the runtime directory. It is shorter than any socket name [`socket_path_under`] gives, so
/// a path that fits the OS limit never fails at its staging name.
fn staging_path(path: &Path) -> io::Result<PathBuf> {
    use ring::rand::SecureRandom;
    let mut random = [0; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut random)
        .map_err(|_unspecified| {
            io::Error::other("the OS gave no random bytes to name the gate socket by")
        })?;
    Ok(path.with_file_name(format!(".{}", root_digest(&random))))
}

impl GateChannel for GateSocket {
    fn serve(&self, answer: &(dyn Fn(GateRequest) -> GateReply + Sync)) -> io::Result<()> {
        use std::sync::atomic::Ordering;
        // The listener is non-blocking, so the loop sees the flag within one poll whether or
        // not any connection can reach the socket. Ending clears the flag, so a later drive on
        // this socket serves again.
        std::thread::scope(|s| {
            while !self.closed.swap(false, Ordering::SeqCst) {
                match self.listener.accept() {
                    Ok((stream, _)) => {
                        // A connection taken from a non-blocking listener may inherit that mode.
                        if stream.set_nonblocking(false).is_ok() {
                            let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
                            s.spawn(move || answer_one(stream, answer));
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(ACCEPT_POLL)
                    }
                    Err(_) => {}
                }
            }
        });
        Ok(())
    }

    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The bound path; `None` for a path that is not UTF-8, which no spawn env can carry, so a
    /// spawn's verb derives the same path itself.
    fn address(&self) -> Option<String> {
        self.path.to_str().map(str::to_owned)
    }
}

impl Drop for GateSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Ask the driver serving the socket at `path` to answer `request`: its reply, or `None` when no
/// driver serves there (no socket file, one nothing listens on, or a connection closed before any
/// driver read the request, [`exchange`]). Off Linux a connection closed once the request was
/// written but before any driver read it, taken by a driver or still queued, is the end-of-file
/// error, since the OS ends that reply as it ends one a driver read and left unanswered. A socket
/// in a directory that is not this user's alone is refused with `PermissionDenied`
/// ([`check_private`]), and a path longer than the OS allows a socket is `InvalidInput`.
pub fn ask(path: &Path, request: &GateRequest) -> io::Result<Option<GateReply>> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        check_private(dir)?;
    }
    let stream = match std::os::unix::net::UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None)
        }
        Err(e) => return Err(naming_overflow(path, e)),
    };
    exchange(stream, request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn request() -> GateRequest {
        GateRequest {
            dir: "/work/unit".into(),
            gate: "g".into(),
        }
    }

    /// Drop `listener` and wait until nothing listens at `path`: a child another test forks holds
    /// a copy of every descriptor until its exec, so the socket closes when that copy does.
    fn closed(listener: std::os::unix::net::UnixListener, path: &Path) {
        drop(listener);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::os::unix::net::UnixStream::connect(path).is_ok() {
            assert!(
                std::time::Instant::now() < deadline,
                "a copy of the listener at {} outlived its drop by 10 s",
                path.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// THE SOCKET IS THE RUN'S OWN, ANSWERED IN TURN: a bound socket is a file only its owner
    /// can open, a request sent over it reaches the answer and its reply comes back, closing ends
    /// the serving loop, and dropping the socket removes its file.
    #[test]
    fn a_bound_socket_is_owner_only_answers_a_request_and_closing_and_dropping_end_it() {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let socket = GateSocket::bind(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "only the owner may open the socket");
        let answer = |req: GateRequest| GateReply::Refused {
            reason: format!("asked {} in {}", req.gate, req.dir),
        };
        let reply = std::thread::scope(|s| {
            let serving = s.spawn(|| socket.serve(&answer));
            let reply = ask(&path, &request()).unwrap();
            socket.close();
            serving.join().unwrap().unwrap();
            reply
        });
        assert_eq!(
            reply,
            Some(GateReply::Refused {
                reason: "asked g in /work/unit".into()
            })
        );
        drop(socket);
        assert!(!path.exists(), "dropping the socket removes its file");
    }

    /// NO DRIVER, NO ANSWER: with no socket file, or a file no process listens on, asking
    /// answers `None`; binding over a stale file reclaims it, and binding over a live one is
    /// refused.
    #[test]
    fn asking_with_no_listener_answers_none_and_a_stale_socket_is_reclaimed_but_a_live_one_is_not()
    {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        assert_eq!(ask(&path, &request()).unwrap(), None, "no socket file");
        private_dir(path.parent().unwrap()).unwrap();
        closed(
            std::os::unix::net::UnixListener::bind(&path).unwrap(),
            &path,
        );
        assert!(
            path.exists(),
            "a listener dropped without unlinking leaves its file"
        );
        assert_eq!(ask(&path, &request()).unwrap(), None, "a stale socket file");
        let live = GateSocket::bind(&path).expect("a stale socket is reclaimed");
        let again = GateSocket::bind(&path)
            .err()
            .expect("a live socket is not taken");
        assert_eq!(again.kind(), std::io::ErrorKind::AddrInUse);
        drop(live);
    }

    /// A REQUEST NO DRIVER READ IS NO ANSWER: GIVEN a connection closed before any driver read the
    /// request on it - the listener closed with the connection still queued (a driver shutting
    /// down, or a listener a process forked at that moment held a little longer), so the request
    /// meets a broken pipe, or, on Linux, the listener closed with the connection queued once the
    /// request was written, or a driver that took the connection and closed it with the request
    /// unread, so the reply meets a reset - THEN asking answers `None`, as when nothing listens;
    /// GIVEN a driver that read the whole request and closed without replying, THEN asking is the
    /// end-of-file error, since a driver took that request. Off Linux the two closes after the
    /// request was written are that error too: macOS meets them with an end of file, not a reset,
    /// so they read the same there as a driver that read the request.
    #[test]
    fn a_request_no_driver_read_answers_none_and_one_read_but_unanswered_is_an_error() {
        use std::io::{BufRead, Read};
        use std::os::unix::net::{UnixListener, UnixStream};
        type Close = fn(&Path, UnixListener) -> io::Result<Option<GateReply>>;
        /// A connection that drops the listener copy it holds before its first read, so the
        /// listener closes between the request's write and the reply's read.
        struct CloseOnRead(UnixStream, Option<UnixListener>);
        impl Read for CloseOnRead {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.1.take();
                self.0.read(buf)
            }
        }
        impl io::Write for CloseOnRead {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        /// Ask over `listener` while `driver` handles the one connection it takes.
        fn asked_while(
            path: &Path,
            listener: UnixListener,
            driver: fn(UnixStream),
        ) -> io::Result<Option<GateReply>> {
            std::thread::scope(|s| {
                let asking = s.spawn(|| ask(path, &request()));
                driver(listener.accept().unwrap().0);
                asking.join().unwrap()
            })
        }
        let rows: [(&str, Close, Result<(), io::ErrorKind>); 4] = [
            (
                "closed with the connection queued",
                |path, listener| {
                    let queued = UnixStream::connect(path).unwrap();
                    closed(listener, path);
                    exchange(queued, &request())
                },
                Ok(()),
            ),
            (
                "closed with the connection queued once the request was written",
                |path, listener| {
                    // The copy stands for one a forked child holds past the listener's drop.
                    let copy = listener.try_clone().unwrap();
                    let queued = UnixStream::connect(path).unwrap();
                    drop(listener);
                    exchange(CloseOnRead(queued, Some(copy)), &request())
                },
                if cfg!(target_os = "linux") {
                    Ok(())
                } else {
                    Err(io::ErrorKind::UnexpectedEof)
                },
            ),
            (
                "taken and closed with the request unread",
                |path, listener| {
                    // One byte waits for the request to arrive and leaves the rest of it unread.
                    asked_while(path, listener, |mut taken| {
                        taken.read_exact(&mut [0]).unwrap();
                    })
                },
                if cfg!(target_os = "linux") {
                    Ok(())
                } else {
                    Err(io::ErrorKind::UnexpectedEof)
                },
            ),
            (
                "taken, read whole and closed unanswered",
                |path, listener| {
                    asked_while(path, listener, |taken| {
                        io::BufReader::new(taken)
                            .read_line(&mut String::new())
                            .unwrap();
                    })
                },
                Err(io::ErrorKind::UnexpectedEof),
            ),
        ];
        for (why, close, want) in rows {
            let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let path = socket_path_under(runtime.path(), repo.path()).unwrap();
            private_dir(path.parent().unwrap()).unwrap();
            let listener = UnixListener::bind(&path).unwrap();
            match (close(&path, listener), want) {
                (Ok(answer), Ok(())) => assert_eq!(answer, None, "{why}"),
                (Err(e), Err(kind)) => assert_eq!(e.kind(), kind, "{why}: {e}"),
                (got, want) => panic!("{why}: asking answered {got:?}, want {want:?}"),
            }
        }
    }

    /// ONE SOCKET PER REPO, NEVER OUT OF PATH: GIVEN two repo paths under one runtime directory,
    /// THEN they share a socket path exactly when they name the same repo (a path through `..`
    /// included), the socket sits in the owner's `rigger-<uid>` directory, and its length is the
    /// runtime directory's plus a fixed tail however long the repo path is.
    #[test]
    fn the_socket_path_is_one_per_repo_under_the_owners_directory_with_a_bounded_length() {
        let runtime = tempfile::tempdir().unwrap();
        let repos = tempfile::tempdir().unwrap();
        let deep = repos.path().join("d".repeat(200)).join("e".repeat(200));
        for dir in ["a", "b", "a/sub"] {
            std::fs::create_dir_all(repos.path().join(dir)).unwrap();
        }
        std::fs::create_dir_all(&deep).unwrap();
        let path = |p: &Path| socket_path_under(runtime.path(), p).unwrap();
        let (a, b, a_via_sub) = (
            repos.path().join("a"),
            repos.path().join("b"),
            repos.path().join("a/sub/.."),
        );
        let owner_dir = runtime
            .path()
            .join(format!("rigger-{}", rustix::process::getuid().as_raw()));
        let tail = "/".len() + 16 + ".sock".len();
        for (left, right, same) in [
            (&a, &a, true),
            (&a, &a_via_sub, true),
            (&a, &b, false),
            (&a, &deep, false),
        ] {
            let (l, r) = (path(left), path(right));
            assert_eq!(l == r, same, "{} vs {}", left.display(), right.display());
            for p in [&l, &r] {
                assert_eq!(p.parent(), Some(owner_dir.as_path()), "{}", p.display());
                assert_eq!(
                    p.as_os_str().len(),
                    owner_dir.as_os_str().len() + tail,
                    "{}",
                    p.display()
                );
                assert_eq!(p.extension().and_then(|e| e.to_str()), Some("sock"));
            }
        }
    }

    /// THE OWNER'S DIRECTORY IS PRIVATE: GIVEN no `rigger-<uid>` directory, WHEN the socket binds,
    /// THEN the directory is made readable by its owner only; GIVEN one others can enter, THEN
    /// binding and asking are refused rather than trusting a socket another user could place.
    #[test]
    fn binding_makes_the_owner_directory_private_and_a_shared_one_is_refused() {
        let runtime = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let owner_dir = path.parent().unwrap().to_path_buf();
        let socket = GateSocket::bind(&path).unwrap();
        let mode = std::fs::metadata(&owner_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "only the owner may enter its directory");
        drop(socket);
        std::fs::set_permissions(&owner_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (end, err) in [
            ("bind", GateSocket::bind(&path).err()),
            ("ask", ask(&path, &request()).err()),
        ] {
            let err = err.unwrap_or_else(|| panic!("{end}: a shared directory is refused"));
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{end}: {err}");
        }
    }

    /// A PATH TOO LONG FOR A SOCKET IS NAMED AS SUCH: GIVEN a runtime directory so long the
    /// socket path overflows the OS limit, THEN binding and asking both answer `InvalidInput`
    /// naming the path and the runtime directory as the cause, which the driver and the verb
    /// report as they are.
    #[test]
    fn a_socket_path_longer_than_the_os_allows_is_invalid_input_at_both_ends() {
        let runtime = tempfile::tempdir().unwrap();
        let long = runtime.path().join("r".repeat(120));
        std::fs::create_dir_all(&long).unwrap();
        let repo = tempfile::tempdir().unwrap();
        let path = socket_path_under(&long, repo.path()).unwrap();
        for (end, err) in [
            ("bind", GateSocket::bind(&path).err()),
            ("ask", ask(&path, &request()).err()),
        ] {
            let err = err.unwrap_or_else(|| panic!("{end}: an over-long path fails"));
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{end}: {err}");
            let said = err.to_string();
            assert!(
                said.contains(&path.display().to_string()) && said.contains("runtime directory"),
                "{end}: the error names the path and the cause: {said}"
            );
        }
    }

    /// THE STAGING NAME IS NO OTHER PROCESS'S: every bind of one socket path stages under a new
    /// name of 16 hex digits beside it, which is shorter than the socket's own name and holds
    /// nothing two processes can share.
    #[test]
    fn a_staging_name_is_new_at_every_bind_and_shorter_than_the_sockets() {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let staged: std::collections::BTreeSet<PathBuf> =
            (0..32).map(|_| staging_path(&path).unwrap()).collect();
        assert_eq!(staged.len(), 32, "{staged:?}");
        for staging in staged {
            let name = staging.file_name().unwrap().to_str().unwrap();
            assert_eq!(staging.parent(), path.parent());
            assert!(
                name.len() == 17 && name[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                "{name}"
            );
            assert!(name.len() < path.file_name().unwrap().len(), "{name}");
        }
    }

    /// A PATH ONLY THE STAGING NAME FITS IS REFUSED: GIVEN a final socket path longer than any OS
    /// allows a socket but whose shorter staging name would fit, THEN binding answers
    /// `InvalidInput` naming the path and creates nothing, rather than placing a socket no client
    /// can connect to.
    #[test]
    fn a_final_path_over_the_limit_that_its_staging_name_fits_is_refused_and_creates_nothing() {
        let runtime = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let measured = socket_path_under(&runtime.path().join("p"), repo.path()).unwrap();
        let pad = 109usize.saturating_sub(measured.as_os_str().len()) + 1;
        let long = runtime.path().join("p".repeat(pad));
        std::fs::create_dir_all(&long).unwrap();
        let path = socket_path_under(&long, repo.path()).unwrap();
        assert_eq!(
            path.as_os_str().len(),
            109,
            "the path is over every OS limit"
        );
        // A successful bind is dropped, never served, so a wrongly accepted path fails the
        // assertion rather than hanging a serving loop.
        let bound = GateSocket::bind(&path);
        let err = match bound {
            Ok(socket) => {
                drop(socket);
                panic!("a path no client can connect to was bound");
            }
            Err(e) => e,
        };
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{err}");
        assert!(
            err.to_string().contains(&path.display().to_string()),
            "{err}"
        );
        assert!(
            !path.parent().unwrap().exists(),
            "nothing is created for a path that cannot be bound"
        );
    }

    /// CLOSING ENDS THE SERVING LOOP WITHOUT A CONNECTION: GIVEN a socket whose file is gone (so
    /// no client, the closing wake-up included, can connect), WHEN it is closed, THEN the serving
    /// loop still ends.
    #[test]
    fn closing_ends_the_serving_loop_even_when_no_connection_can_reach_the_socket() {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let socket = std::sync::Arc::new(GateSocket::bind(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        let (ended, wait) = std::sync::mpsc::channel();
        let serving = std::sync::Arc::clone(&socket);
        std::thread::spawn(move || {
            let answer = |_: GateRequest| GateReply::Refused { reason: "x".into() };
            let _ = ended.send(serving.serve(&answer));
        });
        socket.close();
        // A loop that never ends is reported by the wait, not by hanging the test.
        let result = wait.recv_timeout(std::time::Duration::from_secs(5));
        assert!(result.is_ok(), "the serving loop did not end after close");
    }

    /// A CLOSED SOCKET SERVES AGAIN: GIVEN one bound socket served, closed and joined, as a
    /// drive ends, WHEN it is served again, as the next drive after a released hold does, THEN a
    /// request is answered both times. A request nothing answers waits on its reply forever, so
    /// each one is asked on a thread of its own and a missing reply fails the wait instead.
    #[test]
    fn a_socket_served_and_closed_serves_again_on_the_next_drive() {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let socket = std::sync::Arc::new(GateSocket::bind(&path).unwrap());
        for drive in 1..=2 {
            let serving = {
                let socket = std::sync::Arc::clone(&socket);
                std::thread::spawn(move || {
                    let answer = |_: GateRequest| GateReply::Refused { reason: "x".into() };
                    socket.serve(&answer)
                })
            };
            let (replied, reply) = std::sync::mpsc::channel();
            let asking = path.clone();
            std::thread::spawn(move || {
                let _ = replied.send(ask(&asking, &request()).ok().flatten());
            });
            let got = reply.recv_timeout(std::time::Duration::from_secs(5));
            assert_eq!(
                got,
                Ok(Some(GateReply::Refused { reason: "x".into() })),
                "drive {drive}: the request is answered"
            );
            socket.close();
            serving.join().unwrap().unwrap();
        }
    }

    /// A BOUND SOCKET NAMES ITSELF: the address a socket hands the run's spawns is the absolute
    /// path it is bound at.
    #[test]
    fn a_bound_socket_addresses_the_path_it_is_bound_at() {
        let (runtime, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let path = socket_path_under(runtime.path(), repo.path()).unwrap();
        let socket = GateSocket::bind(&path).unwrap();
        assert_eq!(socket.address(), path.to_str().map(str::to_owned));
    }
}
