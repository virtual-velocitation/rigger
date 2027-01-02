//! The Linux keeper: this executable run again as `rigger-keeper`, a process that holds a tree as
//! its child subreaper, so every orphan of the tree is its child and every process the tree starts
//! stays its descendant while it runs. The keeper spawns the tree's main, reaps it and reports its
//! status the moment it exits, and ends the tree when its driver asks or is gone, walking its own
//! descendants until no child is left ([`crate::reap::end_own_descendants`]).
//!
//! The driver holds two pipes to the keeper, passed by descriptor number, and may hand it, ahead of
//! them, the file it appends what its end left running to where it cannot tell its driver
//! ([`LEFT_RUNNING`]). The keeper writes [`Record`]s on the status pipe, one a line, and reads the
//! control pipe, which is the driver's whole say over the tree: the pipe's end, a close by the
//! driver and the driver's death alike, asks the keeper to end the tree. A TERM to the keeper ends
//! the tree at once, asking no member to exit first, so a sweep that sends the keeper its TERM ends
//! the whole tree within the sweep's grace. INT, HUP and QUIT, which a terminal sends its whole
//! foreground group, leave the keeper running, so the driver's own handling of them decides. The
//! keeper puts `/dev/null` over its standard streams once the main holds them, so it keeps none of
//! the session's streams open.

use super::{line_channel, Contain, Containment, Hold, ReapedChild, Why};
use crate::reap::{self, EndReport, HeldApart, Identity, Leftover, END_BOUND};
use crate::{os_process, subprocess, whole_line};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// The keeper's name, its `argv[0]`: this executable started under it serves a keeper
/// ([`serve_if_asked`]).
const NAME: &str = "rigger-keeper";

/// The keeper's first argument when it is asked only whether it can hold a tree here.
const PROBE: &str = "--probe";

/// The keeper's first argument when it is handed, as its second, the file it appends what its end
/// left running to where it cannot tell its driver ([`tell_the_end`]).
const LEFT_RUNNING: &str = "--left-running";

/// How long, in milliseconds, the keeper waits on its control pipe before it reaps and reads its
/// signals again, when no signal and no byte wakes it first.
const TICK_MS: libc::c_int = 100;

/// How long the driver waits past a bound the keeper keeps, and for a keeper to exit once it has
/// written its last record.
const SLACK: Duration = Duration::from_secs(1);

/// Set by a TERM to the keeper.
static TERMED: AtomicBool = AtomicBool::new(false);

/// Serves a keeper and exits with its code when this process was started as one, its `argv[0]`
/// [`NAME`]; returns at once otherwise, having read nothing but its arguments.
pub(super) fn serve_if_asked() {
    let mut args = std::env::args_os();
    if args.next().as_deref() != Some(OsStr::new(NAME)) {
        return;
    }
    let rest: Vec<OsString> = args.collect();
    std::process::exit(serve(&rest));
}

/// The keeper's run over its arguments after `argv[0]`, answering its exit code: what they ask
/// ([`asked`]) is served when its descriptors are open, and refused with the usage otherwise.
fn serve(args: &[OsString]) -> i32 {
    match asked(args) {
        Asked::Probe(status) => match descriptors([status]) {
            Some([status]) => probe(status),
            None => usage(),
        },
        Asked::Keep {
            left,
            status,
            control,
            program,
            rest,
        } => match descriptors([status, control]) {
            Some([status, control]) => {
                keep(status, control, program, rest, left.map(Path::to_path_buf))
            }
            None => usage(),
        },
        Asked::Usage => usage(),
    }
}

/// What a keeper's arguments after `argv[0]` ask of it ([`asked`]).
#[derive(Debug, PartialEq, Eq)]
enum Asked<'a> {
    /// A probe whose status descriptor is this ([`probe`]).
    Probe(&'a OsStr),
    /// A keep of the tree whose main is `program` run with `rest` ([`keep`]), over the status and
    /// control descriptors `status` and `control`, handed the file `left` where one is given.
    Keep {
        left: Option<&'a Path>,
        status: &'a OsStr,
        control: &'a OsStr,
        program: &'a OsStr,
        rest: &'a [OsString],
    },
    /// Nothing the keeper serves ([`usage`]).
    Usage,
}

/// What `args`, a keeper's arguments after `argv[0]`, ask: [`PROBE`] and a status descriptor a
/// probe; a status descriptor, a control descriptor, a program and its arguments a keep, handed the
/// file that [`LEFT_RUNNING`] and the file lead them with; and anything else the usage, arguments
/// led by [`LEFT_RUNNING`] with too few after it included.
fn asked(args: &[OsString]) -> Asked<'_> {
    match args {
        [flag, status] if flag == PROBE => Asked::Probe(status),
        [flag, left, status, control, program, rest @ ..] if flag == LEFT_RUNNING => Asked::Keep {
            left: Some(Path::new(left)),
            status,
            control,
            program,
            rest,
        },
        [flag, ..] if flag == LEFT_RUNNING => Asked::Usage,
        [status, control, program, rest @ ..] => Asked::Keep {
            left: None,
            status,
            control,
            program,
            rest,
        },
        _ => Asked::Usage,
    }
}

/// Says how the keeper is run, and answers the exit code of a run it refuses.
fn usage() -> i32 {
    whole_line::say(format_args!(
        "rigger: {NAME} runs as `{NAME} [{LEFT_RUNNING} <file>] <status fd> <control fd> <program> \
         [<argument>...]` or `{NAME} {PROBE} <status fd>`, each fd an open descriptor above 2"
    ));
    2
}

/// The descriptors `fields` name, each taken as this process's own and closed on exec, so no
/// process the keeper spawns holds one; `None` unless each is a number above the standard streams,
/// each differs from the others, and each is open.
fn descriptors<const N: usize>(fields: [&OsStr; N]) -> Option<[File; N]> {
    let fds = fields
        .iter()
        .map(|field| {
            let fd = digits(field.to_str()?)?;
            RawFd::try_from(fd).ok().filter(|fd| *fd > 2)
        })
        .collect::<Option<Vec<RawFd>>>()?;
    let distinct = fds.iter().collect::<HashSet<_>>().len() == N;
    if !distinct || !fds.iter().all(|fd| close_on_exec(*fd)) {
        return None;
    }
    let files: Vec<File> = fds
        .into_iter()
        // SAFETY: each descriptor is open (`close_on_exec` read and set its flags), differs from
        // the others and lies above the standard streams, and nothing else in this process owns
        // it: the keeper is served before anything else in `main` runs, and the runtime opens no
        // descriptor above 2 before it.
        .map(|fd| unsafe { File::from_raw_fd(fd) })
        .collect();
    files.try_into().ok()
}

/// Sets close-on-exec on `fd`; whether `fd` is open and took it.
fn close_on_exec(fd: RawFd) -> bool {
    // SAFETY: two `fcntl` calls on a plain number, the first a query: a descriptor that is not
    // open answers an error and nothing changes.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        flags >= 0 && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) == 0
    }
}

/// Makes this process the child subreaper of its descendants; the OS error number when it cannot.
fn subreaper() -> Result<(), i32> {
    rustix::process::set_child_subreaper(Some(rustix::process::getpid()))
        .map_err(|errno| errno.raw_os_error())
}

/// Answers on `status` whether this process can hold a tree here: [`Record::Probed`] once it is a
/// child subreaper, [`Record::Unavailable`] otherwise.
fn probe(mut status: File) -> i32 {
    match subreaper() {
        Ok(()) => {
            tell(&mut status, &Record::Probed);
            0
        }
        Err(errno) => {
            tell(&mut status, &Record::Unavailable(errno));
            1
        }
    }
}

/// Keeps the tree whose main is `program` run with `args`: becomes its child subreaper, catches
/// its signals ([`catch_signals`]), spawns the main into this process's environment, directory
/// and streams, writes its pid, lets go of the streams ([`let_go_of_the_streams`]) and runs
/// ([`Keeper::run`]), appending what its end left running to `left` where it cannot tell its driver
/// ([`tell_the_end`]). A keeper that cannot be a subreaper, or cannot spawn the main, writes why
/// and exits, having started nothing.
fn keep(
    mut status: File,
    control: File,
    program: &OsStr,
    args: &[OsString],
    left: Option<PathBuf>,
) -> i32 {
    if let Err(errno) = subreaper() {
        tell(&mut status, &Record::Unavailable(errno));
        return 1;
    }
    catch_signals();
    let main = match subprocess::command(program).args(args).spawn() {
        Ok(main) => main.id(),
        Err(error) => {
            let errno = error.raw_os_error().unwrap_or(libc::EINVAL);
            tell(&mut status, &Record::Failed(errno));
            return 1;
        }
    };
    tell(&mut status, &Record::Spawned(main));
    let_go_of_the_streams();
    Keeper {
        status,
        control: Some(control),
        main,
        left,
    }
    .run()
}

/// Catches the keeper's signals: TERM sets [`TERMED`]; INT, HUP and QUIT, unless ignored on entry,
/// and CHLD always, are caught by a handler that does nothing, so each only wakes the keeper's
/// wait. A caught signal reverts to its default in the main at its exec, and an ignored one stays
/// ignored in it, as each would have under the driver.
fn catch_signals() {
    let handlers: [(libc::c_int, extern "C" fn(libc::c_int)); 4] = [
        (libc::SIGTERM, on_term),
        (libc::SIGINT, on_wake),
        (libc::SIGHUP, on_wake),
        (libc::SIGQUIT, on_wake),
    ];
    for (signal, handler) in handlers {
        if crate::interrupt::native::disposition(signal) != libc::SIG_IGN {
            catch(signal, handler);
        }
    }
    catch(libc::SIGCHLD, on_wake);
}

/// Catches `signal` with `handler`.
fn catch(signal: libc::c_int, handler: extern "C" fn(libc::c_int)) {
    // SAFETY: each handler only stores to an atomic or does nothing, both async-signal-safe.
    unsafe {
        libc::signal(signal, handler as libc::sighandler_t);
    }
}

/// The keeper's TERM handler.
extern "C" fn on_term(_signal: libc::c_int) {
    TERMED.store(true, Ordering::SeqCst);
}

/// The handler of a signal that only wakes the keeper.
extern "C" fn on_wake(_signal: libc::c_int) {}

/// Puts `/dev/null` over the keeper's standard streams, which the main holds as its own, so the
/// keeper keeps none of the session's streams open; closes them where `/dev/null` cannot be
/// opened.
fn let_go_of_the_streams() {
    // SAFETY: `open`, `dup2` and `close` on plain numbers. The keeper holds no handle to a
    // standard stream, and what it writes to one after this goes nowhere.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        for stream in 0..=2 {
            if null < 0 {
                libc::close(stream);
            } else if null != stream {
                libc::dup2(null, stream);
            }
        }
        if null > 2 {
            libc::close(null);
        }
    }
}

/// Writes `record` on `status` as one line in one write ([`crate::whole_line::write_line`]), and
/// answers whether it was written. A failed write is not retried: a driver that is gone reads
/// nothing, and the keeper goes on without it.
fn tell(status: &mut File, record: &Record) -> bool {
    whole_line::write_line(status, format_args!("{}", record.encode())).is_ok()
}

/// Tells on `status` what `report`, the end of the tree whose main is `main`, did: why it
/// signalled by pid if it did, what it was sent to, what it left running, what it never signalled
/// and what it left to the unit a service manager holds it in, then that it ended. Where any of
/// those could not be told and `left` names a file, appends there the lines naming what the end
/// left running ([`append_left_running`]), each led by the keeper that could not tell its driver;
/// what it was sent to and what was refused it are not appended, and lines that would be empty
/// make no file. A failed append is dropped: no process is left to say it.
fn tell_the_end(status: &mut File, report: EndReport, left: Option<&Path>, main: u32) {
    let left_running = EndReport {
        residue: report.residue.clone(),
        skipped: report.skipped.clone(),
        held_apart: report.held_apart.clone(),
        ..EndReport::default()
    };
    let records = report
        .by_pid_because
        .map(Record::ByPid)
        .into_iter()
        .chain(report.sent.into_iter().map(Record::Sent))
        .chain(report.residue.into_iter().map(Record::Residue))
        .chain(report.skipped.into_iter().map(Record::Skipped))
        .chain(report.held_apart.into_iter().map(Record::Left))
        .chain([Record::Ended]);
    let mut heard = true;
    for record in records {
        heard &= tell(status, &record);
    }
    let (false, Some(file)) = (heard, left) else {
        return;
    };
    let lines = left_running.lines(&format!(
        "rigger: a keeper that could not tell its driver (main pid {main})"
    ));
    if !lines.is_empty() {
        let _ = append_left_running(file, &lines);
    }
}

/// Appends `lines` to `file`, creating it ([`append_through`]).
fn append_left_running(file: &Path, lines: &[String]) -> io::Result<()> {
    append_through(open_to_append(file)?, file, lines)
}

/// `file` opened to append, created where it is not there.
fn open_to_append(file: &Path) -> io::Result<File> {
    OpenOptions::new().append(true).create(true).open(file)
}

/// Appends `lines`, each ending in a newline, in one write to `opened`, the file at `file`, once
/// it holds the file's lock ([`locked_and_linked`]); where a take removed the file while this
/// waited, opens `file` again and starts over, so the lines land in the file at the path. The lock
/// goes with the handle.
fn append_through(mut opened: File, file: &Path, lines: &[String]) -> io::Result<()> {
    while !locked_and_linked(&opened)? {
        opened = open_to_append(file)?;
    }
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    opened.write_all(text.as_bytes())
}

/// The lines keepers that could not tell their driver appended to `file` naming what their end left
/// running, `file` removed as they are read ([`take_through`]): no line, and nothing made, where
/// there is no file.
pub fn take_left_running(file: &Path) -> io::Result<Vec<String>> {
    match open_to_take(file) {
        Ok(opened) => take_through(opened, file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// `file` opened to read, and to write though a take writes nothing to it: a network filesystem
/// emulates [`File::lock`] with a POSIX lock, which is exclusive only on a handle open to write.
fn open_to_take(file: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).open(file)
}

/// The lines of `opened`, the file at `file`, once it holds the file's lock
/// ([`locked_and_linked`]), decoded lossily, `file` removed before the lock goes with the handle,
/// so each line appended is read by exactly one take: no line where another take removed the file
/// while this waited.
fn take_through(mut opened: File, file: &Path) -> io::Result<Vec<String>> {
    if !locked_and_linked(&opened)? {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    opened.read_to_end(&mut bytes)?;
    std::fs::remove_file(file)?;
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_string)
        .collect())
}

/// Takes `opened`'s lock, waiting for it ([`File::lock`]), and answers whether the file it holds is
/// still linked: a file no longer linked was removed by a take while this waited.
fn locked_and_linked(opened: &File) -> io::Result<bool> {
    opened.lock()?;
    Ok(opened.metadata()?.nlink() != 0)
}

/// A keeper at work: its status pipe, its control pipe while it is open, its main, and the file
/// it appends what its end left running to where it cannot tell its driver ([`tell_the_end`]).
struct Keeper {
    status: File,
    control: Option<File>,
    main: u32,
    left: Option<PathBuf>,
}

impl Keeper {
    /// Reaps, reads its signals and reads its control pipe until the tree is ended: a TERM ends
    /// the tree at once, and the control pipe's end ends it, asking each member to exit first. The
    /// keeper outlives the main's exit, holding what the main left until the driver ends the tree.
    fn run(mut self) -> i32 {
        loop {
            self.reap_ready();
            if TERMED.load(Ordering::SeqCst) {
                return self.end(false);
            }
            if self.control.is_none() {
                return self.end(true);
            }
            self.wait_for_control();
        }
    }

    /// Reaps every child that has exited, writing the main's status the moment the main is
    /// reaped; whether a child is left.
    fn reap_ready(&mut self) -> bool {
        loop {
            match rustix::process::wait(rustix::process::WaitOptions::NOHANG) {
                Ok(Some((pid, status))) => {
                    if u32::try_from(pid.as_raw_nonzero().get()) == Ok(self.main) {
                        tell(&mut self.status, &Record::Exited(status.as_raw()));
                    }
                }
                Ok(None) => return true,
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => return false,
            }
        }
    }

    /// Waits up to [`TICK_MS`] for a byte or the end on the control pipe, or for a signal, then
    /// reads one byte if one is ready: the pipe's end or a failed read closes the pipe, and a byte
    /// read means nothing. A closed pipe is the descriptor -1, which the wait ignores, so the wait
    /// is then the tick alone.
    fn wait_for_control(&mut self) {
        let mut fds = [libc::pollfd {
            fd: self.control.as_ref().map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLIN,
            revents: 0,
        }];
        // SAFETY: `fds` is a live array of one entry, its length passed with it.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), 1, TICK_MS) };
        let Some(control) = self.control.as_mut() else {
            return;
        };
        if ready <= 0 || fds[0].revents == 0 {
            return;
        }
        let mut byte = [0];
        match control.read(&mut byte) {
            Ok(0) => self.control = None,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => self.control = None,
        }
    }

    /// Ends the tree ([`crate::reap::end_own_descendants`]), asking each member to exit first when
    /// `graceful` and reaping as it walks, then tells what the end did ([`tell_the_end`]).
    fn end(mut self, graceful: bool) -> i32 {
        let report = reap::end_own_descendants(graceful, || self.reap_ready());
        tell_the_end(&mut self.status, report, self.left.as_deref(), self.main);
        0
    }
}

/// The command a tree held as `how` starts through, and its start: on Linux a tree is held by a
/// keeper ([`kept`]), handed the file this process reports what a keeper left running to
/// ([`super::report_left_running_to`]) where it keeps one, and any other containment is
/// unavailable here.
pub(super) fn held(how: &Containment, program: &OsStr) -> io::Result<(Command, Box<dyn Contain>)> {
    match how {
        Containment::Keeper(keeper) => kept(
            keeper,
            program,
            super::LEFT_RUNNING_FILE.get().map(PathBuf::as_path),
        ),
        _ => Err(super::unavailable(how)),
    }
}

/// The keeper `keeper` over the main `program`, handed `left` after [`LEFT_RUNNING`] where it is
/// given, then its ends of a new status pipe and a new control pipe: every argument added to the
/// command after this is the main's, and the command's environment, directory and streams are the
/// keeper's, which the main inherits.
fn kept(
    keeper: &Path,
    program: &OsStr,
    left: Option<&Path>,
) -> io::Result<(Command, Box<dyn Contain>)> {
    let (status, status_end) = io::pipe()?;
    let (control_end, control) = io::pipe()?;
    let keeper_ends = vec![
        File::from(OwnedFd::from(status_end)),
        File::from(OwnedFd::from(control_end)),
    ];
    let flags = match left {
        Some(file) => vec![OsStr::new(LEFT_RUNNING), file.as_os_str()],
        None => Vec::new(),
    };
    let mut command = as_keeper(keeper, &flags, &keeper_ends);
    command.arg(program);
    let pipes = Pipes {
        status,
        control,
        keeper_ends,
    };
    Ok((command, Box::new(pipes)))
}

/// `keeper` run as [`NAME`] with the arguments `flags`, then the number of each of `ends`, each
/// held open across the keeper's exec.
fn as_keeper(keeper: &Path, flags: &[&OsStr], ends: &[File]) -> Command {
    let mut command = subprocess::command(keeper);
    command.arg0(NAME).args(flags);
    for end in ends {
        command.arg(end.as_raw_fd().to_string());
        subprocess::inherit_on_exec(&mut command, end);
    }
    command
}

/// The keeper's records, as [`line_channel`] forwards them.
type Records = Receiver<io::Result<String>>;

/// Spawns `command`, a keeper given `ends`, closes `ends` here, so the keeper's are the only ones
/// left open, and reads the keeper's first record on `status` within [`END_BOUND`]: answers the
/// keeper, its records after the first, and the first.
fn start(
    mut command: Command,
    ends: Vec<File>,
    status: PipeReader,
) -> io::Result<(Child, Records, Option<Record>)> {
    let spawned = command.spawn();
    drop(ends);
    let keeper = spawned?;
    let (records, _reader) = line_channel(status);
    let first = records
        .recv_timeout(END_BOUND)
        .ok()
        .and_then(Result::ok)
        .as_deref()
        .and_then(Record::decode);
    Ok((keeper, records, first))
}

/// Whether `keeper` exits within `bound`, reaping it then.
fn exits_within(keeper: &mut Child, bound: Duration) -> bool {
    reap::poll_until(Instant::now() + bound, || {
        !matches!(keeper.try_wait(), Ok(None))
    })
}

/// Waits up to [`SLACK`] for `keeper` to exit, reaping it; one still running then is ended with
/// whatever it started ([`crate::reap::end_watched`]), and that end's report answered.
fn settle(keeper: &mut Child) -> Option<EndReport> {
    (!exits_within(keeper, SLACK)).then(|| reap::end_watched(keeper, &[]))
}

/// Why a keeper whose first record was `first` holds no tree.
fn why_unheld(first: &Option<Record>) -> String {
    match first {
        Some(Record::Unavailable(errno)) => format!(
            "it cannot hold a tree here: {}",
            io::Error::from_raw_os_error(*errno)
        ),
        Some(record) => format!("its first record was `{}`", record.encode()),
        None => "it wrote no record".to_string(),
    }
}

/// A kept tree's start: the driver's ends of the keeper's pipes, and the keeper's ends, held open
/// until the keeper is spawned.
struct Pipes {
    status: PipeReader,
    control: PipeWriter,
    keeper_ends: Vec<File>,
}

impl Contain for Pipes {
    /// Spawns the keeper and reads its first record ([`start`]): the main's pid answers the handle
    /// the tree is held through, and the main's spawn error answers that error, the keeper reaped.
    fn spawn(self: Box<Self>, command: Command) -> io::Result<ReapedChild> {
        let Pipes {
            status,
            control,
            keeper_ends,
        } = *self;
        let (mut keeper, records, first) = start(command, keeper_ends, status)?;
        if let Some(Record::Spawned(main)) = first {
            let kept = Kept::new(main, records, control);
            return Ok(ReapedChild::holding(keeper, Box::new(kept)));
        }
        settle(&mut keeper);
        Err(match first {
            Some(Record::Failed(errno)) => io::Error::from_raw_os_error(errno),
            first => io::Error::other(format!(
                "the session keeper did not start the session: {}",
                why_unheld(&first)
            )),
        })
    }
}

/// A kept tree, held through its keeper: the main's pid and start, the keeper's records and its
/// control pipe, and what the records have said.
struct Kept {
    main: u32,
    identity: Option<Identity>,
    records: Records,
    control: Option<PipeWriter>,
    status: Option<ExitStatus>,
    report: EndReport,
    ended: bool,
    finished: bool,
}

impl Kept {
    /// The tree whose keeper spawned `main`, its later records on `records`, its control pipe
    /// `control`.
    fn new(main: u32, records: Records, control: PipeWriter) -> Kept {
        Kept {
            main,
            identity: os_process::start_time(main).map(|start| Identity { pid: main, start }),
            records,
            control: Some(control),
            status: None,
            report: EndReport::default(),
            ended: false,
            finished: false,
        }
    }

    /// Takes in one line the keeper wrote after its spawn record: the main's status, why its end
    /// signalled by pid, a process its end was sent to or left, or its end. Any other line is said
    /// and ignored.
    fn take(&mut self, line: io::Result<String>) {
        match line.as_deref().ok().and_then(Record::decode) {
            Some(Record::Exited(raw)) => self.status = Some(ExitStatus::from_raw(raw)),
            Some(Record::Sent(left)) => self.report.add_sent(left),
            Some(Record::Residue(left)) => self.report.residue.push(left),
            Some(Record::Skipped(left)) => self.report.skipped.push(left),
            Some(Record::Left(held)) => self.hold_apart(held),
            Some(Record::ByPid(reason)) => self.report.by_pid_because = Some(reason),
            Some(Record::Ended) => self.ended = true,
            _ => whole_line::say(format_args!(
                "rigger: the keeper of session {} wrote {line:?}, which is no record it writes \
                 after its spawn; it is ignored",
                self.main
            )),
        }
    }

    /// Reports `held` as left to the unit that holds it, unless it is already.
    fn hold_apart(&mut self, held: HeldApart) {
        let pid = held.process.pid;
        if !self
            .report
            .held_apart
            .iter()
            .any(|known| known.process.pid == pid)
        {
            self.report.held_apart.push(held);
        }
    }

    /// Adds `other` to what the end reports.
    fn merge(&mut self, other: EndReport) {
        for left in other.sent {
            self.report.add_sent(left);
        }
        self.report.residue.extend(other.residue);
        self.report.skipped.extend(other.skipped);
        for held in other.held_apart {
            self.hold_apart(held);
        }
        self.report.faults.extend(other.faults);
        self.report.by_pid_because = self.report.by_pid_because.take().or(other.by_pid_because);
    }

    /// What the end reports, taken: every process besides the main it was sent to, as no end names
    /// its main, though the keeper's end, and an end of the keeper, signal it among the tree.
    fn taken_report(&mut self) -> EndReport {
        let mut report = std::mem::take(&mut self.report);
        report.sent.retain(|left| left.pid != self.main);
        report
    }

    /// The end of a tree whose keeper closed its records before it wrote that it ended the tree.
    /// A keeper that has exited leaves the main, and what runs under it, reported skipped and
    /// never signalled: what the keeper held is no longer this process's to signal, and the main
    /// is not its child. A keeper still running is ended with what it holds.
    fn lost(&mut self, keeper: &mut Child) {
        match settle(keeper) {
            None => {
                whole_line::say(format_args!(
                    "rigger: the keeper of session {} exited before it ended its tree; what still \
                     runs under the session's main is reported, never signalled",
                    self.main
                ));
                let left = self.identity.as_ref().map(reap::left_running);
                self.report.skipped.extend(left.unwrap_or_default());
            }
            Some(report) => {
                whole_line::say(format_args!(
                    "rigger: the keeper of session {} closed its records and did not exit; it is \
                     ended with what it holds",
                    self.main
                ));
                self.merge(report);
            }
        }
    }
}

/// The error a read of the main's status answers once its keeper is gone without writing it.
fn lost_status() -> io::Error {
    io::Error::other("the session keeper exited without the session's status")
}

impl Hold for Kept {
    fn id(&self, _keeper: &Child) -> u32 {
        self.main
    }

    /// The keeper's running descendants but the main: every process the keeper's end reaches.
    fn members(&mut self, keeper: &mut Child) -> Vec<Identity> {
        reap::descendants_of(keeper.id())
            .into_iter()
            .filter(|member| member.pid != self.main && reap::running(member))
            .collect()
    }

    fn try_wait(&mut self, _keeper: &mut Child) -> io::Result<Option<ExitStatus>> {
        while self.status.is_none() {
            match self.records.try_recv() {
                Ok(line) => self.take(line),
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => return Err(lost_status()),
            }
        }
        Ok(self.status)
    }

    fn wait(&mut self, _keeper: &mut Child) -> io::Result<ExitStatus> {
        loop {
            if let Some(status) = self.status {
                return Ok(status);
            }
            let line = self.records.recv().map_err(|_closed| lost_status())?;
            self.take(line);
        }
    }

    /// Closes the control pipe, asking the keeper to end the tree, and reads its records until it
    /// has ended it, within the keeper's bound and [`SLACK`] past it, then reaps the keeper. A
    /// keeper that does not end the tree within that is ended with what it holds
    /// ([`crate::reap::end_watched`]), and one gone without ending it is reported
    /// ([`Kept::lost`]). An end after the first ends nothing more.
    fn end(&mut self, keeper: &mut Child) -> EndReport {
        if std::mem::replace(&mut self.finished, true) {
            return EndReport::default();
        }
        self.control = None;
        let deadline = Instant::now() + END_BOUND + SLACK;
        while !self.ended {
            match self
                .records
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(line) => self.take(line),
                Err(RecvTimeoutError::Disconnected) => {
                    self.lost(keeper);
                    return self.taken_report();
                }
                Err(RecvTimeoutError::Timeout) => {
                    whole_line::say(format_args!(
                        "rigger: the keeper of session {} did not end its tree within {:?}; it is \
                         ended with what it holds",
                        self.main,
                        END_BOUND + SLACK
                    ));
                    let report = reap::end_watched(keeper, &[]);
                    self.merge(report);
                    return self.taken_report();
                }
            }
        }
        if let Some(report) = settle(keeper) {
            whole_line::say(format_args!(
                "rigger: the keeper of session {} ended its tree and did not exit; it is ended",
                self.main
            ));
            self.merge(report);
        }
        self.taken_report()
    }
}

/// The containment a tree is held in here, given the keeper `keeper`: the keeper once it answers
/// its probe that it can hold a tree, and a watch naming the failed probe otherwise.
pub(super) fn detect(keeper: &Path) -> Containment {
    say_once_if_units_untold();
    match probe_keeper(keeper) {
        Ok(Some(Record::Probed)) => Containment::Keeper(keeper.to_path_buf()),
        Ok(first) => Containment::Watch(Why::ProbeFailed(why_unheld(&first))),
        Err(error) => Containment::Watch(Why::ProbeFailed(format!("it did not start: {error}"))),
    }
}

/// Says once on this process's error output, beside the probe, that it cannot tell a unit a
/// service manager holds a process in from its own, where its cgroup file says so
/// ([`crate::reap::units_untold`]).
fn say_once_if_units_untold() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        if let Some(line) = reap::units_untold(os_process::cgroup(std::process::id()).as_deref()) {
            whole_line::say(format_args!("{line}"));
        }
    });
}

/// Runs `keeper` as [`NAME`] with [`PROBE`] and a status pipe, its standard streams null, and
/// answers its first record once it has exited.
fn probe_keeper(keeper: &Path) -> io::Result<Option<Record>> {
    let (status, status_end) = io::pipe()?;
    let ends = vec![File::from(OwnedFd::from(status_end))];
    let mut command = as_keeper(keeper, &[OsStr::new(PROBE)], &ends);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (mut prober, _records, first) = start(command, ends, status)?;
    settle(&mut prober);
    Ok(first)
}

/// One line the keeper writes on its status pipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Record {
    /// The keeper spawned the tree's main, whose pid this is.
    Spawned(u32),
    /// The keeper could not spawn the main, for this OS error number.
    Failed(i32),
    /// The keeper cannot hold a tree on this system, for this OS error number.
    Unavailable(i32),
    /// The keeper's probe holds a tree on this system.
    Probed,
    /// The main exited, with this raw wait status.
    Exited(i32),
    /// A process the keeper's end was sent to, running just before its signal.
    Sent(Leftover),
    /// A process the keeper's end signalled is still running past its bound.
    Residue(Leftover),
    /// A process the keeper's end found and never signalled.
    Skipped(Leftover),
    /// A process the keeper's end left running to the unit a service manager holds it in.
    Left(HeldApart),
    /// The keeper's end addressed each process by its pid, for this reason
    /// ([`crate::reap::EndReport::by_pid_because`]).
    ByPid(String),
    /// The keeper's end left no process of the tree running but those its residue, skipped and left
    /// records named.
    Ended,
}

impl Record {
    /// The record as one line, without its line end: its tag, then its fields, each after one
    /// space. A leftover's program is its last field, everything after its pid's space, and a
    /// reason is all after its tag's space, each line end in either written as a space. A left
    /// record's unit follows its program as one last field, escaped as a service manager escapes a
    /// unit name ([`Record::escaped`]), so a space in the program never moves it.
    pub(super) fn encode(&self) -> String {
        match self {
            Record::Spawned(pid) => format!("spawned {pid}"),
            Record::Failed(errno) => format!("failed {errno}"),
            Record::Unavailable(errno) => format!("unavailable {errno}"),
            Record::Probed => "ok".to_string(),
            Record::Exited(raw) => format!("exited {raw}"),
            Record::Sent(left) => format!("sent {}", Record::fields(left)),
            Record::Residue(left) => format!("residue {}", Record::fields(left)),
            Record::Skipped(left) => format!("skipped {}", Record::fields(left)),
            Record::Left(held) => format!(
                "left {} {}",
                Record::fields(&held.process),
                Record::escaped(&held.unit)
            ),
            Record::ByPid(reason) => format!("bypid {}", reason.replace(['\n', '\r'], " ")),
            Record::Ended => "ended".to_string(),
        }
    }

    /// The record `line` encodes, without its line end; `None` for a line that is no record.
    pub(super) fn decode(line: &str) -> Option<Record> {
        let (tag, rest) = match line.split_once(' ') {
            Some((tag, rest)) => (tag, Some(rest)),
            None => (line, None),
        };
        match (tag, rest) {
            ("ok", None) => Some(Record::Probed),
            ("ended", None) => Some(Record::Ended),
            ("spawned", Some(pid)) => digits(pid).map(Record::Spawned),
            ("failed", Some(errno)) => errno.parse().ok().map(Record::Failed),
            ("unavailable", Some(errno)) => errno.parse().ok().map(Record::Unavailable),
            ("exited", Some(raw)) => raw.parse().ok().map(Record::Exited),
            ("sent", Some(rest)) => Record::leftover(rest).map(Record::Sent),
            ("residue", Some(rest)) => Record::leftover(rest).map(Record::Residue),
            ("skipped", Some(rest)) => Record::leftover(rest).map(Record::Skipped),
            ("left", Some(rest)) => Record::held(rest).map(Record::Left),
            ("bypid", Some(reason)) => Some(Record::ByPid(reason.to_string())),
            _ => None,
        }
    }

    /// A leftover's fields: its pid, a space, and its program on one line.
    fn fields(left: &Leftover) -> String {
        format!("{} {}", left.pid, left.program.replace(['\n', '\r'], " "))
    }

    /// The leftover `fields` names ([`Record::fields`]); `None` unless they are a pid, a space
    /// and a program.
    fn leftover(fields: &str) -> Option<Leftover> {
        let (pid, program) = fields.split_once(' ')?;
        Some(Leftover {
            pid: digits(pid)?,
            program: program.to_string(),
            stopped: false,
        })
    }

    /// The held-apart process `fields` names: a leftover's fields ([`Record::leftover`]), then a
    /// space and its escaped unit ([`Record::escaped`]); `None` unless they are all there.
    fn held(fields: &str) -> Option<HeldApart> {
        let (pid, rest) = fields.split_once(' ')?;
        let (program, unit) = rest.rsplit_once(' ')?;
        Some(HeldApart {
            process: Record::leftover(&format!("{pid} {program}"))?,
            unit: Record::unescaped(unit),
        })
    }

    /// `unit` as one field: each backslash, space and line end written as `\x` and its two hex
    /// digits, as systemd escapes a unit name (`systemd-escape(1)`).
    fn escaped(unit: &str) -> String {
        unit.replace('\\', "\\x5c")
            .replace(' ', "\\x20")
            .replace('\n', "\\x0a")
            .replace('\r', "\\x0d")
    }

    /// The unit [`Record::escaped`] wrote as `field`.
    fn unescaped(field: &str) -> String {
        field
            .replace("\\x20", " ")
            .replace("\\x0a", "\n")
            .replace("\\x0d", "\r")
            .replace("\\x5c", "\\")
    }
}

/// The number `field` names in decimal digits alone, no sign.
fn digits(field: &str) -> Option<u32> {
    if field.is_empty() || !field.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    field.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `record` decodes from its own line.
    fn round_trips(record: Record) {
        assert_eq!(Record::decode(&record.encode()), Some(record));
    }

    /// A leftover named `program`, as the keeper reports one.
    fn leftover(pid: u32, program: &str) -> Leftover {
        Leftover {
            pid,
            program: program.to_string(),
            stopped: false,
        }
    }

    crate::test_cases! {
        a_spawn_record_round_trips: round_trips(Record::Spawned(4242));
        a_spawn_failure_round_trips: round_trips(Record::Failed(2));
        an_unavailable_record_round_trips: round_trips(Record::Unavailable(1));
        a_probe_answer_round_trips: round_trips(Record::Probed);
        an_exit_status_round_trips: round_trips(Record::Exited(15));
        a_sent_record_round_trips: round_trips(Record::Sent(leftover(5, "sh -c sleep 30")));
        a_residue_record_round_trips: round_trips(Record::Residue(leftover(7, "sh -c sleep 30")));
        a_skipped_record_round_trips: round_trips(Record::Skipped(leftover(9, " sh  -c x ")));
        a_leftover_with_no_program_round_trips: round_trips(Record::Residue(leftover(11, "")));
        a_left_record_round_trips: round_trips(Record::Left(held(13, "conmon", "run-r9.scope")));
        a_left_record_with_spaces_and_escapes_in_its_program_and_unit_round_trips: round_trips(
            Record::Left(held(13, " my  prog ", "a b\\x20\\x5c.scope"))
        );
        an_end_record_round_trips: round_trips(Record::Ended);
        a_signalled_by_pid_record_round_trips: round_trips(Record::ByPid(
            "opening one fails here: Too many open files (os error 24)".to_string()
        ));
    }

    #[test]
    fn a_reason_with_line_ends_is_written_on_one_line() {
        let line = Record::ByPid("fails\nhere\r".to_string()).encode();

        assert!(!line.contains(['\n', '\r']), "one line: {line:?}");
        assert_eq!(
            Record::decode(&line),
            Some(Record::ByPid("fails here ".to_string()))
        );
    }

    /// A process `program`, left to the unit named `unit`, as the keeper reports one.
    fn held(pid: u32, program: &str, unit: &str) -> HeldApart {
        HeldApart {
            process: leftover(pid, program),
            unit: unit.to_string(),
        }
    }

    /// A left record's unit is written as a service manager escapes a unit name, a space as `\x20`
    /// and a backslash as `\x5c`, so the record stays one line of fields its program cannot shift.
    #[test]
    fn a_left_record_writes_its_unit_as_one_escaped_field() {
        let line = Record::Left(held(13, "a b", "x y\\z\n.scope")).encode();

        assert_eq!(line, "left 13 a b x\\x20y\\x5cz\\x0a.scope");
    }

    /// The keeper's records and an end merged after them may each leave one process to its unit:
    /// the kept end names each such process once.
    #[test]
    fn a_kept_end_names_each_process_left_to_its_unit_once() {
        let lines = [
            Record::Left(held(7, "conmon", "run-r9.scope")),
            Record::Left(held(7, "conmon", "run-r9.scope")),
        ]
        .map(|record| record.encode());
        let merged = EndReport {
            held_apart: vec![
                held(7, "conmon", "run-r9.scope"),
                held(8, "dbus", "dbus.service"),
            ],
            ..EndReport::default()
        };

        let report = kept_report(&lines, merged);

        assert_eq!(
            report.held_apart,
            vec![
                held(7, "conmon", "run-r9.scope"),
                held(8, "dbus", "dbus.service")
            ]
        );
    }

    /// What the end of a kept tree whose main is this process answers, its keeper having
    /// written `lines` after its spawn record and `merged` added.
    fn kept_report(lines: &[String], merged: EndReport) -> EndReport {
        let (_keeper, records) = std::sync::mpsc::channel();
        let (_read, control) = std::io::pipe().expect("a control pipe");
        let mut kept = Kept::new(std::process::id(), records, control);
        for line in lines {
            kept.take(Ok(line.clone()));
        }
        kept.merge(merged);
        kept.taken_report()
    }

    /// The keeper's end and an end merged after it each signal the main among the tree, and may
    /// both signal one process: the kept end names each process besides the main it was sent to,
    /// once.
    #[test]
    fn a_kept_end_names_each_process_sent_its_end_once_and_never_the_main() {
        let lines = [
            Record::Sent(leftover(std::process::id(), "main")),
            Record::Sent(leftover(7, "sh")),
        ]
        .map(|record| record.encode());
        let merged = EndReport {
            sent: vec![leftover(7, "sh"), leftover(8, "cat")],
            ..EndReport::default()
        };

        let report = kept_report(&lines, merged);

        assert_eq!(report.sent, vec![leftover(7, "sh"), leftover(8, "cat")]);
    }

    /// Why the end that a kept tree's keeper relayed, or one merged into it, signalled by pid.
    fn by_pid_because(lines: &[String], merged: Option<&str>) -> Option<String> {
        let merged = EndReport {
            by_pid_because: merged.map(str::to_string),
            ..EndReport::default()
        };
        kept_report(lines, merged).by_pid_because
    }

    crate::test_cases! {
        a_keeper_that_signalled_by_pid_says_why_in_the_end_report: assert_eq!(
            by_pid_because(
                &[Record::ByPid("why".to_string()).encode(), Record::Ended.encode()],
                None
            )
            .as_deref(),
            Some("why")
        );
        an_end_merged_in_that_signalled_by_pid_says_why_in_the_end_report: assert_eq!(
            by_pid_because(&[Record::Ended.encode()], Some("why")).as_deref(),
            Some("why")
        );
        a_keeper_that_signalled_through_descriptors_says_nothing: assert_eq!(
            by_pid_because(&[Record::Ended.encode()], None),
            None
        );
    }

    #[test]
    fn a_program_with_line_ends_is_written_on_one_line() {
        let line = Record::Residue(leftover(7, "sh -c 'a\nb\rc'")).encode();

        assert!(!line.contains(['\n', '\r']), "one line: {line:?}");
        assert_eq!(
            Record::decode(&line),
            Some(Record::Residue(leftover(7, "sh -c 'a b c'")))
        );
    }

    /// `line` decodes to no record.
    fn refused(line: &str) {
        assert_eq!(Record::decode(line), None, "{line:?}");
    }

    crate::test_cases! {
        an_empty_line_is_no_record: refused("");
        a_left_record_with_no_unit_is_no_record: refused("left 7 conmon");
        a_left_record_with_no_program_or_unit_is_no_record: refused("left 7");
        an_unknown_tag_is_no_record: refused("launched 12");
        a_spawn_record_with_no_pid_is_no_record: refused("spawned");
        a_spawn_record_with_a_negative_pid_is_no_record: refused("spawned -1");
        a_spawn_record_with_a_word_for_its_pid_is_no_record: refused("spawned twelve");
        a_spawn_record_with_two_pids_is_no_record: refused("spawned 12 13");
        an_exit_record_with_no_status_is_no_record: refused("exited");
        a_probe_answer_with_more_is_no_record: refused("ok now");
        an_end_record_with_more_is_no_record: refused("ended 1");
        a_residue_record_with_no_pid_is_no_record: refused("residue");
        a_residue_record_with_a_word_for_its_pid_is_no_record: refused("residue sh -c x");
        a_tag_in_capitals_is_no_record: refused("SPAWNED 12");
    }

    /// An end that sent its end to one process, signalled one it could not end, never signalled
    /// another, left one to its unit, was refused once and signalled by pid.
    fn an_end_leaving_processes_running() -> EndReport {
        EndReport {
            sent: vec![leftover(5, "sh")],
            residue: vec![leftover(7, "sleep 30")],
            skipped: vec![leftover(9, "cat")],
            held_apart: vec![held(13, "conmon", "run-r9.scope")],
            faults: vec!["opening one fails here".to_string()],
            by_pid_because: Some("why".to_string()),
        }
    }

    /// An end that sent its end to one process and was refused once, and left nothing running.
    fn an_end_leaving_nothing_running() -> EndReport {
        EndReport {
            sent: vec![leftover(5, "sh")],
            faults: vec!["opening one fails here".to_string()],
            ..EndReport::default()
        }
    }

    /// How a keeper's driver stands to its status pipe as the keeper tells its end
    /// ([`the_end_told`]).
    #[derive(Clone, Copy)]
    enum Driver {
        /// It reads every record.
        Hearing,
        /// It is gone: its reading end is dropped once the pipe is full, so every tell fails, even
        /// where a process another test thread forks holds a copy of that end: the tell then waits
        /// for the copy to close.
        Gone,
        /// It has fallen behind: the pipe has room for this many bytes alone, and a write that
        /// does not fit fails rather than waits.
        Behind(usize),
    }

    /// What the keeper of main 42 tells of `report` ([`tell_the_end`]) to a driver standing as
    /// `driver` does, handed a file in a temporary directory where `handed`: the lines the driver
    /// reads past what filled its pipe, and what the file holds, `None` where there is no file.
    fn the_end_told(
        report: EndReport,
        driver: Driver,
        handed: bool,
    ) -> (Vec<String>, Option<String>) {
        over_a_file(|file| {
            let (reader, writer) = io::pipe()?;
            let mut status = File::from(OwnedFd::from(writer));
            let reading = match driver {
                Driver::Hearing => Some((reader, 0)),
                Driver::Gone => {
                    fill(&mut status, 0)?;
                    drop(reader);
                    None
                }
                Driver::Behind(room) => {
                    let filled = fill(&mut status, room)?;
                    rustix::io::ioctl_fionbio(&status, true)?;
                    Some((reader, filled))
                }
            };
            tell_the_end(&mut status, report, handed.then_some(file), 42);
            drop(status);
            let Some((mut reader, filled)) = reading else {
                return Ok(Vec::new());
            };
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes[filled..])
                .lines()
                .map(str::to_string)
                .collect())
        })
    }

    /// Fills the pipe `status` writes to until `room` bytes are left in it, and answers how many
    /// bytes that took.
    fn fill(status: &mut File, room: usize) -> io::Result<usize> {
        // SAFETY: one `fcntl` query on the descriptor `status` holds open, passing no memory.
        let capacity = unsafe { libc::fcntl(status.as_raw_fd(), libc::F_GETPIPE_SZ) };
        let filled =
            usize::try_from(capacity).map_err(|_negative| io::Error::last_os_error())? - room;
        status.write_all(&vec![0; filled])?;
        Ok(filled)
    }

    /// What the keeper of main 42 appends of [`an_end_leaving_processes_running`] where it could
    /// not tell its driver: the lines naming what the end left running.
    const LEFT_BY_THE_END: &str = "rigger: a keeper that could not tell its driver (main pid 42): \
        the end of the session left 1 process running that a service manager holds apart, each \
        in a unit of its own: 13 (conmon) in run-r9.scope\n\
        rigger: a keeper that could not tell its driver (main pid 42): the end of the session \
        left processes running; 1 it signalled and could not end: 7 (sleep 30); 1 left running, \
        never signalled: 9 (cat)\n";

    /// What `file` holds, `None` where there is no file.
    fn held_in(file: &Path) -> Option<String> {
        match std::fs::read_to_string(file) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => panic!("{} could not be read: {error}", file.display()),
        }
    }

    // GIVEN a keeper's end, WHEN it tells its driver what the end did, THEN a driver that hears it
    // reads every record in order and no file is made, and a keeper whose driver cannot hear any
    // one of its tells appends to the file it was handed only the lines naming what the end left
    // running.
    crate::test_cases! {
        a_keeper_its_driver_cannot_hear_appends_what_its_end_left_running: assert_eq!(
            the_end_told(an_end_leaving_processes_running(), Driver::Gone, true),
            (vec![], Some(LEFT_BY_THE_END.to_string()))
        );
        a_keeper_its_driver_stops_hearing_after_the_first_record_appends_what_its_end_left_running:
            assert_eq!(
                the_end_told(
                    an_end_leaving_processes_running(),
                    Driver::Behind("bypid why\n".len()),
                    true
                ),
                (owned(&["bypid why"]), Some(LEFT_BY_THE_END.to_string()))
            );
        a_keeper_whose_driver_hears_only_its_last_record_appends_what_its_end_left_running:
            assert_eq!(
                the_end_told(
                    an_end_leaving_processes_running(),
                    Driver::Behind("ended\n".len()),
                    true
                ),
                (owned(&["ended"]), Some(LEFT_BY_THE_END.to_string()))
            );
        a_keeper_its_driver_hears_tells_each_record_in_order_and_makes_no_file: assert_eq!(
            the_end_told(an_end_leaving_processes_running(), Driver::Hearing, true),
            (
                [
                    "bypid why",
                    "sent 5 sh",
                    "residue 7 sleep 30",
                    "skipped 9 cat",
                    "left 13 conmon run-r9.scope",
                    "ended",
                ]
                .map(str::to_string)
                .to_vec(),
                None
            )
        );
        a_keeper_whose_end_left_nothing_running_makes_no_file: assert_eq!(
            the_end_told(an_end_leaving_nothing_running(), Driver::Gone, true),
            (vec![], None)
        );
        a_keeper_handed_no_file_makes_none: assert_eq!(
            the_end_told(an_end_leaving_processes_running(), Driver::Gone, false),
            (vec![], None)
        );
    }

    /// `lines` as the owned lines an append takes.
    fn owned(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    /// What `run` answers over the path of a file in a temporary directory, and what the file
    /// holds once it has run, `None` where there is no file.
    fn over_a_file<T>(run: impl FnOnce(&Path) -> io::Result<T>) -> (T, Option<String>) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let file = dir.path().join("keeper.out");
        let answer = run(&file).expect("the run over the file");
        (answer, held_in(&file))
    }

    /// What the file at a path in a temporary directory holds once `append` has run over it,
    /// `None` where there is no file ([`over_a_file`]).
    fn appended(append: impl FnOnce(&Path) -> io::Result<()>) -> Option<String> {
        over_a_file(append).1
    }

    // GIVEN the file a keeper appends to, WHEN lines are appended, THEN each append's lines follow
    // the last, and an append through a handle to a file a take has since removed writes a new
    // file at the path.
    crate::test_cases! {
        two_appends_leave_the_lines_of_both_in_order: assert_eq!(
            appended(|file| {
                append_left_running(file, &owned(&["first a", "first b"]))?;
                append_left_running(file, &owned(&["second"]))
            }),
            Some("first a\nfirst b\nsecond\n".to_string())
        );
        an_append_through_a_handle_to_a_removed_file_writes_a_new_file_at_the_path: assert_eq!(
            appended(|file| {
                append_left_running(file, &owned(&["taken"]))?;
                let opened = open_to_append(file)?;
                std::fs::remove_file(file)?;
                append_through(opened, file, &owned(&["after the take"]))
            }),
            Some("after the take\n".to_string())
        );
    }

    // GIVEN the file a keeper appends to, WHEN it is taken, THEN the take answers every line
    // appended since the last take and removes the file, a take of a file that is not there, or
    // that another take removed, answers no line and makes nothing, a take that cannot open the
    // file answers why and leaves what is there, a handle that takes the file's lock holds it
    // against every other handle, even one that would share it, until it goes, and a take opens
    // the file to write as well as to read, as a network filesystem's exclusive lock needs.
    crate::test_cases! {
        a_take_of_a_missing_file_answers_no_line_and_makes_nothing: assert_eq!(
            over_a_file(take_left_running),
            (vec![], None)
        );
        a_take_answers_the_lines_of_two_appends_in_order_and_removes_the_file: assert_eq!(
            over_a_file(|file| {
                append_left_running(file, &owned(&["first a", "first b"]))?;
                append_left_running(file, &owned(&["second"]))?;
                take_left_running(file)
            }),
            (owned(&["first a", "first b", "second"]), None)
        );
        a_second_take_answers_no_line: assert_eq!(
            over_a_file(|file| {
                append_left_running(file, &owned(&["taken once"]))?;
                take_left_running(file)?;
                take_left_running(file)
            }),
            (vec![], None)
        );
        a_take_through_a_handle_to_a_file_another_take_removed_answers_no_line: assert_eq!(
            over_a_file(|file| {
                append_left_running(file, &owned(&["taken by the other"]))?;
                let opened = open_to_take(file)?;
                take_left_running(file)?;
                take_through(opened, file)
            }),
            (vec![], None)
        );
        a_last_line_cut_inside_a_multibyte_character_is_answered_lossily_and_removed: assert_eq!(
            over_a_file(|file| {
                std::fs::write(file, b"whole\ncut \xe2\x82")?;
                take_left_running(file)
            }),
            (owned(&["whole", "cut \u{FFFD}"]), None)
        );
        a_take_that_cannot_open_the_file_answers_why_and_leaves_what_is_there: assert_eq!(
            over_a_file(|file| {
                std::fs::write(file, "not a directory\n")?;
                Ok(take_left_running(&file.join("keeper.out")).map_err(|error| error.kind()))
            }),
            (
                Err(io::ErrorKind::NotADirectory),
                Some("not a directory\n".to_string())
            )
        );
        a_handle_that_takes_the_lock_holds_it_against_every_other_handle: assert_eq!(
            over_a_file(|file| {
                append_left_running(file, &owned(&["held"]))?;
                let opened = open_to_take(file)?;
                Ok((
                    locked_and_linked(&opened)?,
                    File::open(file)?
                        .try_lock_shared()
                        .map_err(|error| io::Error::from(error).kind()),
                ))
            }),
            ((true, Err(io::ErrorKind::WouldBlock)), Some("held\n".to_string()))
        );
        a_take_opens_the_file_to_read_and_to_write: assert_eq!(
            over_a_file(|file| {
                append_left_running(file, &owned(&["opened"]))?;
                let opened = open_to_take(file)?;
                // SAFETY: one `fcntl` query on the descriptor `opened` holds open, passing no
                // memory.
                let flags = unsafe { libc::fcntl(opened.as_raw_fd(), libc::F_GETFL) };
                Ok(flags & libc::O_ACCMODE)
            }),
            (libc::O_RDWR, Some("opened\n".to_string()))
        );
    }

    /// `args` as the arguments a keeper is run with after its argv[0].
    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    /// `args`, the arguments a keeper is run with after its argv[0], ask `expected` ([`asked`]).
    fn asks(args: &[&str], expected: Asked<'_>) {
        let args = os(args);
        assert_eq!(asked(&args), expected, "{args:?}");
    }

    /// A keep of `sh` run with `rest` over the status descriptor 3 and the control descriptor 4,
    /// handed `left`, as [`asked`] answers it.
    fn a_keep<'a>(left: Option<&'a Path>, rest: &'a [OsString]) -> Asked<'a> {
        Asked::Keep {
            left,
            status: OsStr::new("3"),
            control: OsStr::new("4"),
            program: OsStr::new("sh"),
            rest,
        }
    }

    // GIVEN a keeper's arguments, WHEN it reads what they ask, THEN the probe's two arguments ask
    // a probe, a status, a control, a program and its arguments ask a keep, led by the flag and
    // its file a keep handed that file, and anything else, the flag with too few after it
    // included, the usage.
    crate::test_cases! {
        the_probes_two_arguments_ask_a_probe:
            asks(&["--probe", "3"], Asked::Probe(OsStr::new("3")));
        a_status_a_control_a_program_and_its_arguments_ask_a_keep_handed_no_file: asks(
            &["3", "4", "sh", "-c", "x"],
            a_keep(None, &os(&["-c", "x"]))
        );
        the_same_led_by_the_flag_and_its_file_ask_a_keep_handed_that_file: asks(
            &["--left-running", "/p/keeper.out", "3", "4", "sh", "-c", "x"],
            a_keep(Some(Path::new("/p/keeper.out")), &os(&["-c", "x"]))
        );
        the_flag_and_its_file_before_a_program_with_no_argument_ask_a_keep: asks(
            &["--left-running", "/p/keeper.out", "3", "4", "sh"],
            a_keep(Some(Path::new("/p/keeper.out")), &[])
        );
        no_argument_asks_the_usage: asks(&[], Asked::Usage);
        a_lone_flag_asks_the_usage: asks(&["--left-running"], Asked::Usage);
        the_flag_and_its_file_alone_ask_the_usage:
            asks(&["--left-running", "/p/keeper.out"], Asked::Usage);
        the_flag_and_its_file_then_one_argument_ask_the_usage:
            asks(&["--left-running", "/p/keeper.out", "3"], Asked::Usage);
        the_flag_and_its_file_then_two_arguments_ask_the_usage:
            asks(&["--left-running", "/p/keeper.out", "3", "4"], Asked::Usage);
    }

    /// The arguments of the command [`kept`] answers for the keeper `/k` over the main `main`,
    /// handed `left`, each naming a descriptor open in this process written `<fd>`.
    fn kept_args(left: Option<&Path>) -> Vec<OsString> {
        let (command, _pipes) =
            kept(Path::new("/k"), OsStr::new("main"), left).expect("the keeper's command");
        command
            .get_args()
            .map(|arg| {
                let open = arg
                    .to_str()
                    .and_then(digits)
                    .is_some_and(|fd| Path::new(&format!("/proc/self/fd/{fd}")).exists());
                if open {
                    OsString::from("<fd>")
                } else {
                    arg.to_os_string()
                }
            })
            .collect()
    }

    // GIVEN a keeper's command, WHEN it is handed a file, THEN the flag and the file lead the two
    // descriptor numbers, a name that is not UTF-8 passed whole, and otherwise the numbers lead.
    crate::test_cases! {
        a_keeper_handed_a_file_is_run_with_the_flag_and_the_file_before_its_descriptors: {
            use std::os::unix::ffi::OsStrExt;
            let file = Path::new(OsStr::from_bytes(b"/p/keeper\xff.out"));
            assert_eq!(
                kept_args(Some(file)),
                [
                    OsStr::new("--left-running"),
                    file.as_os_str(),
                    OsStr::new("<fd>"),
                    OsStr::new("<fd>"),
                    OsStr::new("main"),
                ]
            );
        };
        a_keeper_handed_no_file_is_run_with_its_descriptors_first: assert_eq!(
            kept_args(None),
            ["<fd>", "<fd>", "main"]
        );
    }
}
