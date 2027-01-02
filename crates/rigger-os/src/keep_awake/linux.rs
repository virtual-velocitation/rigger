//! The Linux keep-awake adapter (spec 105): a logind inhibitor lock, taken over the system bus,
//! and in a graphical session the desktop portal's inhibitor besides (spec 125), taken over the
//! session bus, so the desktop holds the session awake too.

use rigger_domain::sleep_hold::{SleepGuard, Unavailable};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::fd::OwnedFd;
use std::pin::Pin;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zbus::connection::Builder;
use zbus::export::futures_core::Stream;
use zbus::message::Type;
use zbus::{Connection, MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, Variant};

/// The bus name logind owns on the system bus.
const LOGIND: &str = "org.freedesktop.login1";

/// The object path of logind's manager.
const LOGIND_PATH: &str = "/org/freedesktop/login1";

/// The interface of logind's manager, which `Inhibit` belongs to.
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

/// The bus name the bus driver itself sends under: an error it sent for a call to logind means
/// logind never answered.
pub const BUS_DRIVER: &str = "org.freedesktop.DBus";

/// The bus name the desktop portal owns on the session bus.
const PORTAL: &str = "org.freedesktop.portal.Desktop";

/// The object path of the desktop portal.
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

/// The portal's interface that `Inhibit` belongs to.
const PORTAL_INHIBIT: &str = "org.freedesktop.portal.Inhibit";

/// The portal's `Inhibit` flag that inhibits suspending the session.
const SUSPEND: u32 = 4;

/// The portal's `Inhibit` flag that inhibits the session going idle.
const IDLE: u32 = 8;

/// The interface of the portal's request objects, whose `Response` signal says how the request a
/// call made ended.
const PORTAL_REQUEST: &str = "org.freedesktop.portal.Request";

/// The `Response` code of a request the portal carried out: for `Inhibit`, its inhibitor stands.
const RESPONSE_SUCCESS: u32 = 0;

/// The one bound on an acquire, over connecting to the system bus, its authentication handshake
/// and logind's answer to `Inhibit` together, and, in a graphical session, connecting to the
/// session bus, the portal's answer and its request's `Response` after them: the D-Bus default
/// method-call timeout.
const DEADLINE: Duration = Duration::from_secs(25);

/// Take a logind `block` inhibitor of sleep and idle by `rigger` for `reason`, over a system-bus
/// connection of its own, and in a graphical session the desktop portal's inhibitor besides, over
/// a session-bus connection of its own, within [`DEADLINE`]. The guard holds the descriptor
/// logind answers with, and logind ends the inhibitor when the guard drops it. The portal's
/// inhibitor is held only once the request its `Inhibit` makes responds that the inhibitor
/// stands, so the portal has it to end: the guard closes the portal's connection as it drops,
/// and the portal ends its inhibitor with that connection.
pub(super) fn acquire(reason: &str) -> Result<SleepGuard, Unavailable> {
    let graphical = graphical_session(
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        std::env::var_os("DISPLAY").as_deref(),
    );
    acquire_on(
        Builder::system(),
        graphical,
        Builder::session(),
        reason,
        DEADLINE,
    )
}

/// Whether the process runs in a graphical session: a Wayland or an X display named, by the
/// value `wayland_display` of `WAYLAND_DISPLAY` or `display` of `DISPLAY` being non-empty.
fn graphical_session(wayland_display: Option<&OsStr>, display: Option<&OsStr>) -> bool {
    [wayland_display, display]
        .into_iter()
        .flatten()
        .any(|value| !value.is_empty())
}

/// Take the inhibitor over the connection `bus` builds, answering unavailable, timed out, once
/// `deadline` passes wherever the acquire then stands: connecting, authenticating or awaiting
/// logind's answer. The connection runs on a [`bus_runtime`] of this acquire's own, which the
/// calling thread drives; the connection and the reply drop inside it, and the runtime is
/// shut down before this returns, so the descriptor the guard holds is the one copy the process
/// keeps. The shutdown joins every thread the runtime started, waiting no longer than what
/// remains of `deadline`: past it, a thread still running, one blocked in the lookup of a bus's TCP
/// address among them, is left to end on its own rather than hold the acquire past its bound.
///
/// Once logind grants, and only when `graphical`, the acquire also asks the desktop portal for its
/// inhibitor over the session-bus connection `session` builds, within what remains of `deadline`
/// (see [`PortalInhibitor::take`]). The portal thread is the one thread a granted acquire leaves
/// standing while its guard lives: dropping the guard closes the session-bus connection and joins
/// that thread before logind's descriptor drops. A portal that is absent, refuses (an error
/// reply, or a request that responds other than [`RESPONSE_SUCCESS`]) or does not answer in time
/// leaves logind's inhibitor alone in force, and nothing is printed.
fn acquire_on(
    bus: Builder<'_>,
    graphical: bool,
    session: Builder<'static>,
    reason: &str,
    deadline: Duration,
) -> Result<SleepGuard, Unavailable> {
    let started = Instant::now();
    let runtime = bus_runtime().map_err(|e| unavailable(e.into()))?;
    let taken = runtime.block_on(async {
        let inhibitor = async {
            let bus = bus.build().await.map_err(no_system_bus)?;
            inhibit(&bus, reason).await
        };
        tokio::time::timeout(deadline, inhibitor)
            .await
            .unwrap_or_else(|_| {
                Err(unavailable(
                    std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
                ))
            })
    });
    runtime.shutdown_timeout(deadline.saturating_sub(started.elapsed()));
    let descriptor = taken?;
    let portal = graphical
        .then(|| PortalInhibitor::take(session, reason, deadline.saturating_sub(started.elapsed())))
        .flatten();
    Ok(SleepGuard::new(move || {
        if let Some(portal) = portal {
            portal.release();
        }
        drop(descriptor);
    }))
}

/// The runtime each bus connection of this adapter runs on: a current-thread one, with its I/O and
/// time drivers, that keeps no idle thread, so the blocking thread zbus looks a bus's TCP address up
/// on ends with its lookup instead of idling beside the thread that drives the runtime.
fn bus_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .thread_keep_alive(Duration::ZERO)
        .build()
}

/// The desktop portal's inhibitor: the thread holding the session-bus connection it lives on, and
/// the sender whose drop tells that thread to close the connection.
struct PortalInhibitor {
    release: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

impl PortalInhibitor {
    /// Ask the portal for its inhibitor over the connection `session` builds, on a thread of its
    /// own, answering within `within`: the inhibitor when the portal grants it (see
    /// [`portal_inhibit`]), none when no thread starts, no connection opens, or the portal refuses
    /// or does not answer in time. The thread drives that connection on a [`bus_runtime`] of its
    /// own. When the portal grants, the thread keeps the connection, and the runtime with
    /// it, until [`PortalInhibitor::release`]; otherwise it drops both before this returns, so a
    /// refusal, a request that responds no grant or none in time leaves no connection standing.
    fn take(session: Builder<'static>, reason: &str, within: Duration) -> Option<Self> {
        let (granted, answer) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let reason = reason.to_string();
        let thread = std::thread::Builder::new()
            .name("rigger-keep-awake-portal".to_string())
            .spawn(move || hold_portal_inhibitor(session, &reason, within, &granted, &released))
            .ok()?;
        if answer.recv() == Ok(true) {
            Some(Self { release, thread })
        } else {
            let _ = thread.join();
            None
        }
    }

    /// Close the portal's connection, ending its inhibitor, and join the thread that held it.
    fn release(self) {
        drop(self.release);
        let _ = self.thread.join();
    }
}

/// The portal thread: connect through `session` and ask the portal for its inhibitor, within
/// `within`, telling `granted` whether it granted it; once it did, hold the connection until
/// `released` reports its sender dropped. The connection drops inside the runtime, and the runtime
/// shuts down, waiting for the threads it started no longer than `within`, before the thread ends.
fn hold_portal_inhibitor(
    session: Builder<'static>,
    reason: &str,
    within: Duration,
    granted: &mpsc::Sender<bool>,
    released: &mpsc::Receiver<()>,
) {
    let started = Instant::now();
    let Ok(runtime) = bus_runtime() else {
        return;
    };
    let held = runtime.block_on(async {
        let inhibitor = async {
            let bus = session.build().await?;
            let granted = portal_inhibit(&bus, reason).await?;
            Ok::<_, zbus::Error>(granted.then_some(bus))
        };
        tokio::time::timeout(within, inhibitor)
            .await
            .ok()?
            .ok()
            .flatten()
    });
    let _ = granted.send(held.is_some());
    let bound = match held {
        Some(bus) => {
            let _ = released.recv();
            runtime.block_on(async move { drop(bus) });
            within
        }
        None => within.saturating_sub(started.elapsed()),
    };
    runtime.shutdown_timeout(bound);
}

/// Ask the desktop portal to inhibit suspending the session and its going idle, for `reason`,
/// with no parent window, answering whether it granted the inhibitor. The portal's method return
/// carries only the handle of the request it makes of the call: its backend takes the inhibitor
/// after that, and the request's `Response` signal says how the request ended, the inhibitor
/// standing, until this connection closes, only when it responds [`RESPONSE_SUCCESS`]. The
/// subscription to the portal's responses is made before the call, so a response sent before
/// the handle is read is not missed. An error reply refuses the inhibitor, as does any other
/// response; a connection that closes before the response is no grant either, as zbus ends the
/// stream of responses with the error that closed it, and the responses end at that error.
async fn portal_inhibit(bus: &Connection, reason: &str) -> zbus::Result<bool> {
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(PORTAL)
        .interface(PORTAL_REQUEST)
        .member("Response")
        .build()?;
    let mut responses = MessageStream::for_match_rule(rule, bus, None).await?;
    let options = HashMap::from([("reason", Variant::from(reason))]);
    let handle: OwnedObjectPath = bus
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some(PORTAL_INHIBIT),
            "Inhibit",
            &("", SUSPEND | IDLE, options),
        )
        .await?
        .body()
        .deserialize()?;
    while let Some(Ok(response)) =
        std::future::poll_fn(|cx| Pin::new(&mut responses).poll_next(cx)).await
    {
        if response
            .header()
            .path()
            .is_some_and(|path| *path == *handle)
        {
            let (code, _results): (u32, HashMap<String, OwnedVariant>) =
                response.body().deserialize()?;
            return Ok(code == RESPONSE_SUCCESS);
        }
    }
    Ok(false)
}

/// Ask logind for the inhibitor, without the interactive-authorization flag, so no
/// authorization prompt opens mid-run. The descriptor is zbus's close-on-exec duplicate of the one
/// the reply carries, which zbus receives close-on-exec too, so no child ever inherits it; the
/// reply, and the original with it, drops on return.
///
/// The reply is read off the connection's own messages: `Connection::call_method` keeps no more of
/// an error reply of a standard name than that name and its detail, and [`refused`] classifies an
/// error by who sent it.
async fn inhibit(bus: &Connection, reason: &str) -> Result<OwnedFd, Unavailable> {
    let reply = logind_reply(bus, reason).await.map_err(unavailable)?;
    if reply.message_type() == Type::Error {
        return Err(refused(&reply));
    }
    let descriptor: zbus::OwnedFd = reply.body().deserialize().map_err(unavailable)?;
    Ok(descriptor.into())
}

/// Logind's reply to `Inhibit` for `reason`, an error reply as much as a return; an error when the
/// connection ends before one comes.
async fn logind_reply(bus: &Connection, reason: &str) -> zbus::Result<Message> {
    let call = Message::method_call(LOGIND_PATH, "Inhibit")
        .destination(LOGIND)
        .interface(LOGIND_MANAGER)
        .build(&("sleep:idle", "rigger", reason, "block"))?;
    let mut messages = MessageStream::from(bus);
    bus.send(&call).await?;
    while let Some(message) = std::future::poll_fn(|cx| Pin::new(&mut messages).poll_next(cx)).await
    {
        let message = message?;
        if message.header().reply_serial() == Some(call.primary_header().serial_num()) {
            return Ok(message);
        }
    }
    Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into())
}

/// Unavailable because no connection to the system bus opens: none is reachable, or the bus
/// refused the connection.
fn no_system_bus(error: zbus::Error) -> Unavailable {
    Unavailable(format!("cannot connect to the system bus: {error}"))
}

/// Unavailable because `Inhibit` was answered with the error `reply`, classified by its sender, never
/// its name: an error the bus driver sent means logind never answered (no process owns or provides
/// its name, its activation failed, or the bus's policy refused the call); an error any other
/// sender sent is logind's refusal.
fn refused(reply: &Message) -> Unavailable {
    let header = reply.header();
    let name = header.error_name().map_or("", |name| name.as_str());
    let body = reply.body();
    let detail = body.deserialize().unwrap_or("no details");
    let by = match header.sender() {
        Some(sender) if sender.as_str() == BUS_DRIVER => "logind was not reached on the system bus",
        _ => "logind refused the inhibitor",
    };
    Unavailable(format!("{by}: {name}: {detail}"))
}

/// Unavailable because `Inhibit` failed with no error reply: no answer came, or an answer with no
/// descriptor.
fn unavailable(error: zbus::Error) -> Unavailable {
    Unavailable(format!("cannot take a logind inhibitor: {error}"))
}

#[cfg(test)]
mod tests {
    use super::{acquire_on, graphical_session, no_system_bus, refused, unavailable};
    use crate::test_support::{
        client_end, connected_end, fake_bus, logind_inhibit, pending, portal_inhibit, private_bus,
        Answer, Call, FakeBus, LogindInhibit, PortalInhibit, Request,
    };
    use rigger_domain::sleep_hold::Unavailable;
    use std::ffi::OsStr;
    use std::io::ErrorKind;
    use std::time::{Duration, Instant};
    use zbus::connection::Builder;

    /// An error reply named `name` to an `Inhibit` call, sent by `sender` and carrying `detail`
    /// where each is given.
    fn error_reply(sender: Option<&str>, name: &str, detail: Option<&str>) -> zbus::Message {
        let call = zbus::Message::method_call("/org/freedesktop/login1", "Inhibit")
            .build(&())
            .unwrap();
        let mut reply = zbus::Message::error(&call.header(), name);
        if let Some(sender) = sender {
            reply = reply.sender(sender);
        }
        let reply = match detail {
            Some(detail) => reply.build(&detail),
            None => reply.build(&()),
        };
        reply.unwrap()
    }

    /// Where logind takes the adapter's `Inhibit` and never answers it, the acquire answers
    /// unavailable, timed out, once its deadline passes: over a private bus whose fake logind
    /// answers the bus `Hello` and nothing more, `Inhibit` reaches the fake with the adapter's
    /// arguments and the answer is the timed-out failure. The portal is asked only once logind
    /// grants, so the acquire makes no connection to it, a graphical session's though it is.
    #[test]
    fn an_inhibit_logind_never_answers_is_answered_unavailable_at_the_deadline() {
        let (listener, address) = private_bus("silent-logind");
        let logind = fake_bus::<LogindInhibit>(listener, Answer::Nothing);
        let bus = Builder::address(address.as_str());
        let (portal, portal_address) = private_bus("unasked-portal");
        assert_eq!(
            acquire_on(
                bus,
                true,
                Builder::address(portal_address.as_str()),
                "a reason",
                Duration::from_secs(5)
            )
            .err(),
            Some(Unavailable(
                "cannot take a logind inhibitor: I/O error: timed out".to_string()
            )),
            "logind never answers Inhibit: the adapter's answer at its deadline"
        );
        assert_eq!(
            logind.calls.join().expect("the fake logind ends"),
            vec![logind_inhibit("a reason")],
            "the calls the fake logind received, none of them answered"
        );
        assert_eq!(
            pending(&portal),
            Err(ErrorKind::WouldBlock),
            "the connections to the portal of an acquire logind never granted"
        );
    }

    /// In a graphical session, once logind grants, the acquire asks the desktop portal for its
    /// inhibitor over a session-bus connection of its own, with one `Inhibit` of suspend and idle
    /// (flags 12) giving the reason, and whatever the portal does the acquire stands granted. The
    /// portal grants only when the request its `Inhibit` returns responds 0: that connection is
    /// open while the guard stands and closed once it drops. One whose request responds anything
    /// else, a response of another request before it included, or does not respond by the
    /// deadline, or whose portal closes the connection before it responds, one the portal refuses,
    /// and one it never answers by the deadline, is closed before the acquire returns; and with no
    /// portal listening there is no connection to make. Logind is asked once in every row, and
    /// the acquire answers within its one deadline, a logind that grants late leaving the portal
    /// what remains of it.
    #[test]
    fn a_graphical_session_asks_the_portal_and_any_answer_leaves_the_acquire_granted() {
        // What, how long logind takes to grant, how the portal answers (none: no portal listens),
        // its connection while the guard stands and once it dropped, and the calls the portal
        // received.
        type Row<'a> = (
            &'a str,
            Duration,
            Option<Answer>,
            Option<(&'a str, &'a str)>,
            Option<Vec<Call<PortalInhibit>>>,
        );
        let deadline = Duration::from_secs(5);
        // What the acquire may take past its deadline: the joins of a portal thread and a
        // runtime the deadline already ended, well under the 3 s a portal given the whole
        // deadline after a late logind would add.
        let slack = Duration::from_secs(1);
        let rows: Vec<Row> = vec![
            (
                "the portal grants: its request responds 0",
                Duration::ZERO,
                Some(Answer::Handle(Request::Responds(0))),
                Some(("open", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "the portal's request responds 1",
                Duration::ZERO,
                Some(Answer::Handle(Request::Responds(1))),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "another request responds 0, then the portal's request responds 1",
                Duration::ZERO,
                Some(Answer::Handle(Request::RespondsAfterAnother(1))),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "the portal's request does not respond by the deadline",
                Duration::ZERO,
                Some(Answer::Handle(Request::Never)),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "the portal closes the connection before its request responds",
                Duration::ZERO,
                Some(Answer::Handle(Request::Closes)),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "the portal refuses",
                Duration::ZERO,
                Some(Answer::Refusal),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "the portal never answers by the deadline",
                Duration::ZERO,
                Some(Answer::Nothing),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            (
                "logind grants 3 s in and the portal never answers: the portal has what remains",
                Duration::from_secs(3),
                Some(Answer::Nothing),
                Some(("closed", "closed")),
                Some(vec![portal_inhibit("a reason")]),
            ),
            ("no portal listens", Duration::ZERO, None, None, None),
        ];
        for (what, logind_grants_in, answer, connection, portal_calls) in rows {
            let (listener, address) = private_bus("granting-logind");
            let logind = fake_bus::<LogindInhibit>(listener, Answer::Descriptor(logind_grants_in));
            let (listener, portal_address) = private_bus("portal");
            let portal = answer.map(|answer| fake_bus::<PortalInhibit>(listener, answer));
            let started = Instant::now();
            let held = acquire_on(
                Builder::address(address.as_str()),
                true,
                Builder::address(portal_address.as_str()),
                "a reason",
                deadline,
            );
            let answered = (
                held.as_ref().err().cloned(),
                started.elapsed() < deadline + slack,
            );
            let (end, calls) = match portal {
                Some(FakeBus { end, calls }) => (
                    Some(connected_end(
                        &end,
                        &format!("{what}: the adapter connects to the portal"),
                    )),
                    Some(calls),
                ),
                None => (None, None),
            };
            let while_held = end.as_ref().map(client_end);
            drop(held);
            let dropped = end.as_ref().map(client_end);
            assert_eq!(
                (answered, while_held.zip(dropped)),
                (
                    (None, true),
                    connection.map(|(held, dropped)| (held.to_string(), dropped.to_string()))
                ),
                "{what}: the acquire's answer and whether it came within its deadline, and the \
                 portal's connection while its guard stood and once it dropped"
            );
            assert_eq!(
                calls.map(|calls| calls.join().expect("the fake portal ends")),
                portal_calls,
                "{what}: the calls the fake portal received"
            );
            assert_eq!(
                logind.calls.join().expect("the fake logind ends"),
                vec![logind_inhibit("a reason")],
                "{what}: the calls the fake logind received"
            );
        }
    }

    /// With no graphical session, the acquire takes logind's inhibitor alone and makes no
    /// connection to the session bus: the portal's private bus has no connection waiting, while
    /// the guard stands or once it dropped.
    #[test]
    fn with_no_graphical_session_the_acquire_makes_no_portal_connection() {
        let (listener, address) = private_bus("granting-logind");
        let logind = fake_bus::<LogindInhibit>(listener, Answer::Descriptor(Duration::ZERO));
        let (portal, portal_address) = private_bus("unasked-portal");
        let held = acquire_on(
            Builder::address(address.as_str()),
            false,
            Builder::address(portal_address.as_str()),
            "a reason",
            Duration::from_secs(5),
        );
        let while_held = (held.as_ref().err().cloned(), pending(&portal));
        drop(held);
        assert_eq!(
            (while_held, pending(&portal)),
            ((None, Err(ErrorKind::WouldBlock)), Err(ErrorKind::WouldBlock)),
            "the acquire's answer and the connections waiting on the portal while its guard stood, \
             and those waiting once it dropped"
        );
        assert_eq!(
            logind.calls.join().expect("the fake logind ends"),
            vec![logind_inhibit("a reason")],
            "the calls the fake logind received"
        );
    }

    /// A graphical session is one with a Wayland or an X display named: `WAYLAND_DISPLAY` or
    /// `DISPLAY` non-empty, each of them alone or both; neither set, or each set empty, is none.
    #[test]
    fn a_graphical_session_is_a_display_named_non_empty() {
        let rows: [(Option<&str>, Option<&str>, bool); 9] = [
            (None, None, false),
            (Some(""), None, false),
            (None, Some(""), false),
            (Some(""), Some(""), false),
            (Some("wayland-0"), None, true),
            (None, Some(":1"), true),
            (Some("wayland-0"), Some(""), true),
            (Some(""), Some(":1"), true),
            (Some("wayland-0"), Some(":1"), true),
        ];
        for (wayland_display, display, expected) in rows {
            assert_eq!(
                graphical_session(wayland_display.map(OsStr::new), display.map(OsStr::new)),
                expected,
                "WAYLAND_DISPLAY {wayland_display:?}, DISPLAY {display:?}"
            );
        }
    }

    /// Each way taking the inhibitor fails is answered unavailable with the spelling that names
    /// it, on every host: a bus the adapter cannot connect to; an error the bus driver sends,
    /// since logind was never reached, whatever its name, the bus's policy refusing the call
    /// included; an error any other sender sends, logind's refusal, whatever its name and with or
    /// without a detail; and a failure that is no error reply at all.
    #[test]
    fn each_failure_is_answered_unavailable_naming_it() {
        let driver = Some("org.freedesktop.DBus");
        let logind = Some(":1.14");
        let rows: Vec<(&str, Unavailable, &str)> = vec![
            (
                "the system bus cannot be reached",
                no_system_bus(zbus::Error::Address("no such socket".to_string())),
                "cannot connect to the system bus: address error: no such socket",
            ),
            (
                "the bus driver: no process owns or provides logind's name",
                refused(&error_reply(
                    driver,
                    "org.freedesktop.DBus.Error.ServiceUnknown",
                    Some("The name org.freedesktop.login1 was not provided by any .service files"),
                )),
                "logind was not reached on the system bus: \
                 org.freedesktop.DBus.Error.ServiceUnknown: The name org.freedesktop.login1 was \
                 not provided by any .service files",
            ),
            (
                "the bus driver: logind's activation failed",
                refused(&error_reply(
                    driver,
                    "org.freedesktop.DBus.Error.Spawn.ChildExited",
                    Some("Process org.freedesktop.login1 exited with status 1"),
                )),
                "logind was not reached on the system bus: \
                 org.freedesktop.DBus.Error.Spawn.ChildExited: Process org.freedesktop.login1 \
                 exited with status 1",
            ),
            (
                "the bus driver: its policy refuses the call to logind",
                refused(&error_reply(
                    driver,
                    "org.freedesktop.DBus.Error.AccessDenied",
                    Some("Rejected send message"),
                )),
                "logind was not reached on the system bus: org.freedesktop.DBus.Error.AccessDenied: \
                 Rejected send message",
            ),
            (
                "logind denies the lock",
                refused(&error_reply(
                    logind,
                    "org.freedesktop.DBus.Error.AccessDenied",
                    Some("Permission denied"),
                )),
                "logind refused the inhibitor: org.freedesktop.DBus.Error.AccessDenied: \
                 Permission denied",
            ),
            (
                "logind refuses with no detail",
                refused(&error_reply(
                    logind,
                    "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
                    None,
                )),
                "logind refused the inhibitor: \
                 org.freedesktop.DBus.Error.InteractiveAuthorizationRequired: no details",
            ),
            (
                "a sender other than the bus driver, under a name the driver also sends",
                refused(&error_reply(
                    logind,
                    "org.freedesktop.DBus.Error.ServiceUnknown",
                    Some("unknown"),
                )),
                "logind refused the inhibitor: org.freedesktop.DBus.Error.ServiceUnknown: unknown",
            ),
            (
                "an error reply naming no sender",
                refused(&error_reply(
                    None,
                    "org.freedesktop.DBus.Error.AccessDenied",
                    Some("Permission denied"),
                )),
                "logind refused the inhibitor: org.freedesktop.DBus.Error.AccessDenied: \
                 Permission denied",
            ),
            (
                "no error reply: the reply carries no descriptor",
                unavailable(zbus::Error::InvalidReply),
                "cannot take a logind inhibitor: Invalid D-Bus method reply",
            ),
        ];
        for (what, answered, expected) in rows {
            assert_eq!(answered, Unavailable(expected.to_string()), "{what}");
        }
    }
}
