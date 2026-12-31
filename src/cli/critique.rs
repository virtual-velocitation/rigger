//! `rigger critique <spec>`: the meeting in which the agents who will build, test and review a spec's
//! work talk its text through before any run (specs 229 and 232), held whole in one call. Each seat the
//! workflow names ([`rigger::wave::meeting_seats`]) that is asked for a turn on the text is started, the
//! seats asked together started together, each as a headless agent-host session that stays open until the
//! meeting ends. A seat's words are recorded as its turn - on the critique's own stream, never the run
//! stream `rigger run`'s conductor folds - printed, and given to the others in their open sessions once
//! their own turn under way has ended. Who is asked next, and whether the text is settled or closed by
//! its author, is read from the record alone ([`MeetingRecord::asks`], [`review::meeting`]), as a new
//! run's refusal reads it, so a call that died holds nobody and the next goes on from the record. While
//! a call lives, no other in its clone holds the same spec's meeting ([`hold_meeting`]), and nothing
//! reaps what its sessions use ([`LiveCritiques`]); a seat whose session is lost in mid turn is started
//! again ([`SeatHost::hear`]). The author is in the room too: what waits for them is printed, their
//! decisions are given to the seats, and a text they change is taken with the next of those ([`OnTable`]) and settled in the same call.

use super::*;

use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rigger::conductor::{AgentDriver, SpawnHost, SpawnOpts};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::driver::{claude_code, replay};
use rigger::eventstore::{from_nanos, Event, Position, Watch};
use rigger::liveness;
use rigger::review::{self, Meeting, MeetingRecord};
use rigger::spawn::{unit_of, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger_domain::agent::{Next, Room};
use rigger_domain::quoting::single_quoted;

/// The command, as its refusals and notices name it.
const COMMAND: &str = "rigger critique";

/// The stage a critique spawn is recorded under.
const CRITIQUE_STAGE: &str = "critique";

/// How long the call waits for a turn to end before it looks whether the record has grown
/// ([`SeatHost::has_moved`]), so the author's words, a close among them, reach a room in which every seat
/// is at work or none is.
const RECORD_POLL: Duration = Duration::from_secs(1);

/// The critique's own store: the namespace of the project's critiques
/// ([`Namespaced::critiques_of`]), so a critique's spawn request and result land on a stream of their
/// own and never on the run stream `rigger run`'s conductor folds. Every critique read and write goes
/// through it.
pub(crate) fn critique_store<'a>(backend: &'a dyn EventStore, identity: &str) -> Namespaced<'a> {
    Namespaced::new(backend, &Namespaced::critiques_of(identity))
}

/// Which critique runs (`critique-<hash>`, [`review::is_critique_run`]) hold live scratch: the
/// one rule every reaper of the agent areas spares a critique's entries by. While a call of this
/// clone holds a spec's meeting open ([`meeting_is_open`]), every critique run is live: a session of
/// that call may be idle between two turns, and is filed under the text it was started on, whichever text
/// the meeting is on now. Else a critique run is live
/// while [`liveness::live_spawns`] names one of its seats' spawns on the critique's own stream
/// ([`critique_store`]): a spawn with no result whose marker is inside its own bound. A call reaps
/// its sessions' entries itself when its meeting ends ([`reap_spawn`]), so any other entry is an
/// ended or crashed critique's, which nothing else reaps. A stream that
/// could not be read names no critique dead, so every critique entry is spared.
pub(super) enum LiveCritiques {
    /// A meeting is open, or the critique stream was not read: every critique run counts live.
    Every,
    /// The critique runs with a live spawn, by run id.
    Named(HashSet<String>),
}

impl LiveCritiques {
    /// The critique runs [`live_spawns`](liveness::live_spawns) names live at `now` in the
    /// critique stream's `events`, each spawn's marker read under the root its request recorded,
    /// else under `scratch_root`. A stream it cannot fold is [`Self::Every`].
    pub(super) fn of(events: &[Event], scratch_root: &str, now: std::time::SystemTime) -> Self {
        let Ok(requested) = rigger::spawn::recorded(events) else {
            return Self::Every;
        };
        let runs: std::collections::BTreeSet<&str> = requested
            .values()
            .map(|req| req.unit.as_str())
            .filter(|unit| review::is_critique_run(unit))
            .collect();
        let mut live = HashSet::new();
        for run in runs {
            match liveness::live_spawns(events, scratch_root, run, now) {
                Ok(spawns) if spawns.is_empty() => {}
                Ok(_) => {
                    live.insert(run.to_string());
                }
                Err(_) => return Self::Every,
            }
        }
        Self::Named(live)
    }

    /// The critique runs live in the project store `loc` at `now`, its critique stream read
    /// through `selection` and its markers under `scratch_root`. An open meeting is asked after
    /// first, since its call may record elsewhere than `selection`. A store with no log yet holds
    /// no critique; one that cannot be opened or read is [`Self::Every`].
    pub(super) fn in_store(
        loc: &StoreLocation,
        selection: &StoreSelection,
        scratch_root: &str,
        now: std::time::SystemTime,
    ) -> Self {
        if meeting_is_open(&loc.dir, None) {
            return Self::Every;
        }
        if selection.log_absent(&loc.record()) {
            return Self::Named(HashSet::new());
        }
        let (Ok(backend), Ok(identity)) = (resolve_store(selection, &loc.record()), loc.identity())
        else {
            return Self::Every;
        };
        Self::on(
            &critique_store(backend.as_ref(), &identity),
            scratch_root,
            now,
        )
    }

    /// The critique runs live at `now` on the critique stream `critiques` ([`critique_store`]),
    /// their markers under `scratch_root`. A stream that cannot be read is [`Self::Every`].
    fn on(critiques: &dyn EventStore, scratch_root: &str, now: std::time::SystemTime) -> Self {
        match critiques.read_stream(conductor::STREAM, 0, Direction::Forward) {
            Ok(events) => Self::of(&events, scratch_root, now),
            Err(_) => Self::Every,
        }
    }

    /// Whether the agent-area entry `name` is a live critique run's, so a reaper leaves it.
    pub(super) fn spares(&self, name: &str) -> bool {
        review::is_critique_run(name)
            && match self {
                Self::Every => true,
                Self::Named(live) => live.contains(name),
            }
    }
}

/// What the name of each lock file of [`meeting_lock`] opens and ends with.
const MEETING_LOCK: (&str, &str) = ("critique-", ".lock");

/// The lock file under `rigger_dir`, a clone's `.rigger` directory, that the call holding the meeting
/// of `spec`, a path in the project, holds for its whole life: one a spec, so two specs are met at once.
fn meeting_lock(rigger_dir: &Path, spec: &str) -> PathBuf {
    let (opens, ends) = MEETING_LOCK;
    rigger_dir.join(format!("{opens}{}{ends}", review::critique_hash(spec)))
}

/// Hold the meeting of `spec` for this call (spec 232), refusing where another call of the clone whose
/// `.rigger` directory is `rigger_dir` holds it. The OS frees the lock when its holder's process ends,
/// however it ends, so a call that died holds nobody. The file stays: removing it would let two calls
/// lock two files of the one name.
fn hold_meeting(rigger_dir: &Path, spec: &str) -> Result<HeldLock, Box<dyn std::error::Error>> {
    let path = meeting_lock(rigger_dir, spec);
    HeldLock::try_take(&path)?.ok_or_else(|| {
        format!(
            "{COMMAND}: refusing to critique {spec}: another call holds its meeting open in this \
             clone (lock {}), so this one started nothing. Answer the seats there, by a decision \
             that governs the spec, or run this again once that call has ended: it goes on from the \
             record",
            path.display()
        )
        .into()
    })
}

/// Whether a call of the clone whose `.rigger` directory is `rigger_dir` holds a spec's meeting open,
/// the meeting whose lock is `but` aside: the asker's own. A lock that cannot be read counts as held.
///
/// shortcut: asking takes each free lock for a moment, so a call that starts in it is refused and has to
/// be run again; ask the OS who holds a lock if that is ever met.
fn meeting_is_open(rigger_dir: &Path, but: Option<&Path>) -> bool {
    let entries = std::fs::read_dir(rigger_dir)
        .into_iter()
        .flatten()
        .flatten();
    let (opens, ends) = MEETING_LOCK;
    let locks = entries.filter(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.starts_with(opens) && name.ends_with(ends)
    });
    let mut others = locks
        .map(|entry| entry.path())
        .filter(|path| Some(&**path) != but);
    others.any(|path| !matches!(HeldLock::try_take(&path), Ok(Some(_))))
}

/// `rigger critique`'s arguments: the spec path, and the `--eventstore` / `--conn` flags `rigger
/// run` takes.
struct CritiqueArgs {
    spec: String,
    store: Option<StoreKind>,
    conn: Option<String>,
}

fn parse_critique_args(args: &[String]) -> Result<CritiqueArgs, Box<dyn std::error::Error>> {
    let mut spec = None;
    let mut store = None;
    let mut conn = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--eventstore" => store = Some(eventstore_flag(it.next(), "critique")?),
            "--conn" => conn = Some(conn_flag(it.next(), "critique")?),
            other => spec_positional(other, &mut spec, "critique")?,
        }
    }
    let spec = spec.ok_or(
        "critique: expected a spec path: rigger critique <spec> [--eventstore \
         sqlite|kurrentdb] [--conn <url>]",
    )?;
    Ok(CritiqueArgs { spec, store, conn })
}

/// `rigger critique <spec> [--eventstore sqlite|kurrentdb] [--conn <url>]`.
///
/// Its refusals run in one order and only the first one reached is printed: a linked worktree,
/// a workflow with no critic (whatever was said on the text before), a root mismatch,
/// a spec outside the repository, a spec with no Done-when criteria, a scratch root another clone
/// works under ([`claim_scratch_root`]), and, once the store is selected, a meeting of the spec another
/// call of the clone holds open ([`hold_meeting`]), which this call then holds until it ends; then it
/// migrates and opens the store and opens the graph (a graph that owes its rebuild refuses here, naming
/// `rigger setup`). It says in one line on stderr where no request is on record
/// ([`MeetingRecord::standing_requests`]), which stops nothing. Then it holds the meeting
/// ([`SeatHost::meet`]) until the text is settled or closed, or the wait for its author ends. A call
/// on a text already settled or closed starts no seat, and clears what ended critiques left under the
/// scratch root ([`remove_critique_scratch`]). It ends by saying where the meeting stands
/// ([`standing`]) on the text it was last held on, and what else the spec's file holds by then
/// ([`SeatHost::file_holds_another`]), and exits 0 whichever that is; a seat whose session is lost in
/// mid turn twice running ends it there with an error.
pub(crate) fn cmd_critique(args: &[String]) -> Res {
    let parsed = parse_critique_args(args)?;
    let site = Site::here();
    let cwd = site.located()?.to_path_buf();
    let repo = resolve_main_worktree_or_refuse(&site, COMMAND)?;
    // The definition of the project governing the site ([`instruction_layer_root`]), so from below
    // the root the critique reads the root's and refuses on the root check below.
    let cfg = config_store::load(&instruction_layer_root(&site)?.to_string_lossy())?;
    let seats = rigger::wave::meeting_seats(&cfg.workflow);
    if seats.is_empty() {
        return Err(format!(
            "{COMMAND}: refusing to critique {}: {}",
            parsed.spec,
            rigger::wave::NO_CRITIC_CLAUSE
        )
        .into());
    }
    let scratch = project_scratch_root(&repo, &cfg);
    refuse_unless_one_root(&cwd, &repo, scratch.as_deref(), COMMAND)?;
    let scratch_root = scratch.unwrap_or_default();
    let root = review::spec_root(&cwd, &repo);
    let spec = rigger::spec_path::normalize_spec_path(&root, &parsed.spec).ok_or_else(|| {
        format!(
            "{COMMAND}: refusing to critique {}: {}",
            parsed.spec,
            outside_the_repository(&root)
        )
    })?;
    let (_, text) = load_criteria(Some(&spec))?;
    let hash = review::critique_hash(&text);
    claim_scratch_root(
        &cwd,
        Some(scratch_root.as_str()).filter(|root| !root.is_empty()),
        COMMAND,
    )?;

    // The critique's store is the root's, made where absent, through the one writer resolver
    // ([`store_to_write_with`]): the root check above keeps the critique at the root.
    let (loc, selection) =
        store_to_write_with(&site, parsed.store, parsed.conn.as_deref(), IfMoved::Refuse)?;
    let _meeting = hold_meeting(&loc.dir, &spec)?;
    if selection.is_sqlite() {
        migrate_identity_at(&loc, None)?;
    }
    let backend = resolve_store(&selection, &loc.record())?;
    let identity = loc.identity_in(&site)?;
    // A critique is no run: what it leaves on the project's record names its clone and its
    // orchestrator alone (spec 215), and each record on its own stream the critique beside them, as
    // each session's progress does, whose writer names it.
    let stamp = clone_stamp(&loc);
    let store = Namespaced::new(backend.as_ref(), &identity).stamped(Some(stamp.clone()));
    open_graph(&loc, &identity, &selection, "critique")?;
    let critiques = critique_store(backend.as_ref(), &identity).of_critiques(stamp.clone());

    let host = SeatHost {
        cfg: &cfg,
        seats: &seats,
        spec: &spec,
        critiques: &critiques,
        project: &store,
        handed_env: [selection.handed_env(), stamp.handed_env()].concat(),
        scratch_root: &scratch_root,
        root: &root,
        spawn_host: super::spawn_host(&cfg.workflow.defaults, &root, &root)?,
    };
    let record = host.record(&mut RecordWatch::default())?;
    if record.standing_requests().is_empty() {
        eprintln!(
            "{}no request is on record, so its Goal is untested; one is a decision that governs the \
             spec and holds the words of who asked in `request`",
            head(&spec, &hash)
        );
    }
    let by_option = parsed.store.is_some() || parsed.conn.is_some();
    if !record.stands(&seats, &hash).is_owing() {
        let own = meeting_lock(&loc.dir, &spec);
        if !meeting_is_open(&loc.dir, Some(&own)) {
            remove_critique_scratch(&critiques, &scratch_root);
        }
    }
    let progress_backend = open_progress_backend(&loc)?;
    let progress = Namespaced::new(&progress_backend, &identity).stamped(Some(stamp));
    let sessions = claude_code::Driver {
        host: rigger::claude_auth::SessionHost::default(),
        rigger_bin: running_executable(),
        progress_store: &progress,
        run_store: &critiques,
        scratch_root: scratch_root.clone(),
        stop_grace: claude_code::STOP_GRACE,
        handed_env: host.handed_env.clone(),
        beat_source: None,
        hold_sink: None,
        containment: session_containment(),
    };
    let table = OnTable {
        text,
        hash,
        looked: None,
    };
    let met = host.meet(&sessions, record, table, by_option)?;
    let hash = &met.table.hash;
    let stands = met.record.stands(&seats, hash);
    if met.waited_out {
        println!(
            "{}the wait for its author ended with no word of the author's",
            head(&spec, hash)
        );
    }
    println!("{}", standing(&spec, hash, &stands, by_option));
    if let Some(said) = host.file_holds_another(&met) {
        println!("{said}");
    }
    Ok(())
}

/// The head of every line `rigger critique` writes about `spec`'s text of hash `hash`.
fn head(spec: &str, hash: &str) -> String {
    format!("{COMMAND}: {spec} (hash {hash}): ")
}

/// When the file at `path` came to hold what it holds now, by this machine's clock, `None` where it
/// cannot be read. Unix keeps that apart from the modification time, which a file written earlier and
/// moved there brings along; elsewhere that is the time there is.
///
/// shortcut: a decision carries the clock of the machine it was made on, so one made on another whose
/// clock is off is compared wrongly; have the decision carry the text's hash if authors work that way.
fn changed_at(path: &str) -> Option<SystemTime> {
    let file = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(from_nanos(file.ctime() * 1_000_000_000 + file.ctime_nsec()))
    }
    #[cfg(not(unix))]
    file.modified().ok()
}

/// Where the meeting on `spec`'s text of `hash` stands, as a call ends by saying it: what its author is
/// told while the text is neither settled nor closed ([`turns_owed`]), else that the text is settled, or
/// closed by its author over the seats that still owed a turn.
fn standing(spec: &str, hash: &str, stands: &Meeting, by_option: bool) -> String {
    let said = turns_owed(spec, hash, stands, by_option).unwrap_or_else(|| match stands {
        Meeting::Closed { owed } => format!(
            "closed by its author, while these seats still owed a turn: {}",
            owed.join(", ")
        ),
        Meeting::Settled | Meeting::Owing { .. } => {
            "settled, no seat has anything to add".to_string()
        }
    });
    head(spec, hash) + &said
}

/// What the author of `spec` is told while its text of `hash` is neither settled nor closed, by a call of
/// `rigger critique` that ends there and by the refusal of a new run alike; `None` once the text is
/// settled or closed. It names the seats the text waits on ([`Meeting::Owing`]), then those that had
/// not spoken when a close was recorded too early to count, then how the author answers and the command
/// that holds the meeting, which goes on from its record, and, once every seat has spoken, the command
/// that closes the text. Before that no close counts: a seat the workflow no longer names is waited for
/// too, until a turn is started without it. Where the calling command's options chose the record,
/// `by_option`, it ends by saying that the commands it gives need that record too: `rigger emit` takes no
/// such option.
pub(crate) fn turns_owed(
    spec: &str,
    hash: &str,
    stands: &Meeting,
    by_option: bool,
) -> Option<String> {
    let answered = format!(
        "answer them by a decision that governs the spec, recorded once its text is changed where \
         the answer changes it; its meeting is held, and goes on from what is recorded, by: \
         {COMMAND} {spec}"
    );
    waited_on(spec, hash, stands, by_option, answered)
}

/// The lines of [`turns_owed`], `answered` the one that says how the author answers: what a call that
/// waits for its author says too ([`SeatHost::say_what_waits`]), with its own.
fn waited_on(
    spec: &str,
    hash: &str,
    stands: &Meeting,
    by_option: bool,
    answered: String,
) -> Option<String> {
    let Meeting::Owing {
        seats,
        all_spoke,
        unheard_at_close,
    } = stands
    else {
        return None;
    };
    let mut lines = vec![format!(
        "these seats owe a turn on its text: {}",
        seats.join(", ")
    )];
    if !unheard_at_close.is_empty() {
        lines.push(format!(
            "its text was closed before these seats had spoken on it, so that close does not count: {}",
            unheard_at_close.join(", ")
        ));
    }
    lines.push(answered);
    lines.push(if *all_spoke {
        let close = review::close_decision(spec, hash).to_string();
        let close = single_quoted(&close, r"'\''");
        format!("or close the meeting on this text: rigger emit DecisionMade {close}")
    } else {
        "a close counts only once every seat has had a turn on this text".to_string()
    });
    if by_option {
        lines.push(format!(
            "--eventstore or --conn chose the record read here: give {COMMAND} the same, and record \
             a decision, since rigger emit takes neither, where {CONN_ENV} or the project's \
             configuration selects that record"
        ));
    }
    Some(lines.join("\n  "))
}

/// Why no meeting is held on a spec that is not under `root`.
pub(crate) fn outside_the_repository(root: &Path) -> String {
    format!(
        "it is outside the repository {} - move the spec into it",
        root.display()
    )
}

/// What the sessions of one call are started with.
struct SeatHost<'a> {
    cfg: &'a config::Config,
    /// The seats of the meeting, the critic first.
    seats: &'a [String],
    /// The spec's path relative to `root`.
    spec: &'a str,
    /// The critique's own store ([`critique_store`]).
    critiques: &'a dyn EventStore,
    /// The project store, whose run stream holds the author's decisions and the questions asked.
    project: &'a dyn EventStore,
    /// What each session is handed, so its bound `rigger mcp --spawn` server resolves the store the
    /// critique is recorded to ([`StoreSelection::handed_env`]) and stamps what it records there
    /// with this clone and its orchestrator, and no run ([`Stamp::handed_env`]).
    handed_env: Vec<(String, String)>,
    /// The project scratch root; empty in a project with no git repository.
    scratch_root: &'a str,
    /// The root the spec path is relative to: each session's working directory.
    root: &'a Path,
    /// The host values every session's spawn carries, resolved once from the workflow's defaults,
    /// the helper copies and the declared specs location at `root` when the critique starts
    /// ([`super::spawn_host`]).
    spawn_host: SpawnHost,
}

/// The text a meeting is held on now.
struct OnTable {
    text: String,
    /// The text's hash ([`review::critique_hash`]).
    hash: String,
    /// The author's last decision ([`MeetingRecord::last_ruling`]) as the spec's file was last read for
    /// one: a later one may come with another text. `None` before the first.
    looked: Option<Position>,
}

impl OnTable {
    /// The author's last decision on `record`, where the spec's file was not read for it yet.
    fn unlooked<'r>(&self, record: &'r MeetingRecord) -> Option<&'r Event> {
        let ruling = record.last_ruling();
        ruling.filter(|ruling| self.looked != Some(ruling.position))
    }
}

/// How a meeting ended in the call that held it ([`SeatHost::meet`]).
struct Met {
    /// The meeting's record as the call last read it.
    record: MeetingRecord,
    /// The text it was last held on.
    table: OnTable,
    /// Whether the call ended because the wait for the author did, the text neither settled nor closed.
    waited_out: bool,
}

/// What the meeting's record held of each kind of record it is read from when the call last looked
/// ([`SeatHost::has_moved`]).
#[derive(Default)]
struct RecordWatch {
    requests: Watch,
    results: Watch,
    decisions: Watch,
}

/// A turn whose request is recorded and which its seat is to be given ([`SeatHost::give`]).
struct Asked {
    seat: String,
    attempt: u32,
    message: String,
    /// Which of the meeting's sessions answers it, `None` for a new one.
    session: Option<usize>,
}

/// What the meeting hears from a session, which its [`Session::spawn`] names.
enum Heard {
    /// The turn under way in this session has ended, its result recorded.
    Turn(String),
    /// This session is over, with the error it ended in when it ended in one, or the panic its host
    /// did.
    Over(String, std::thread::Result<Result<(), String>>),
}

/// One seat's session as the meeting holds it.
struct Session {
    seat: String,
    /// What its host asks ([`Room`]).
    desk: Arc<Desk>,
    /// The spawn the session runs as, its first turn's: what its scratch is filed under, whichever
    /// texts it answers for after.
    spawn: String,
    /// The attempt of that first turn, which chose the model the session runs on.
    attempt: u32,
    /// The spawn of the turn under way in it, none while it is idle or over.
    turn: Option<String>,
    /// The hash of the text its last turn was asked on.
    on: String,
    /// Whether the session is still open.
    open: bool,
}

/// The sessions of a meeting under way: however its conversation ends, a panic too, each is ended with
/// it, so no session's thread waits on a meeting that is over.
struct Seated<'a>(&'a mut Vec<Session>);

impl Drop for Seated<'_> {
    fn drop(&mut self) {
        for session in self.0.iter() {
            session.desk.with(|state| state.over = true);
        }
    }
}

/// What a seat's session is given, as its host asks ([`Room`]): the meeting's side of one open session.
struct Desk {
    /// The session's spawn ([`Session::spawn`]).
    spawn: String,
    state: Mutex<DeskState>,
    /// Where the meeting hears that a turn has ended.
    heard: Mutex<Sender<Heard>>,
}

struct DeskState {
    /// Whether a turn is under way: from the session's start, and from each message given.
    speaking: bool,
    /// The next turn's spawn and message, until the host takes them.
    given: Option<(String, String)>,
    /// Whether the meeting has ended the session.
    over: bool,
}

impl Desk {
    /// The desk of the session `spawn`, its first turn under way.
    fn new(spawn: &str, heard: &Sender<Heard>) -> Self {
        Desk {
            spawn: spawn.to_string(),
            state: Mutex::new(DeskState {
                speaking: true,
                given: None,
                over: false,
            }),
            heard: Mutex::new(heard.clone()),
        }
    }

    /// Change the desk's state. A lock another thread panicked under still holds that state.
    fn with<T>(&self, change: impl FnOnce(&mut DeskState) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(|held| held.into_inner());
        change(&mut state)
    }

    /// Tell the meeting.
    fn tell(&self, heard: Heard) {
        let heard_at = self.heard.lock().unwrap_or_else(|held| held.into_inner());
        let _ = heard_at.send(heard);
    }
}

impl Room for Desk {
    /// The first asking of an idle session after a turn says that turn has ended, which the meeting
    /// hears; then the message the meeting gave, if it gave one. A session at work is given nothing.
    /// Either is ended once the meeting is over.
    fn next(&self, working: bool) -> Next {
        let (ended, next) = self.with(|state| {
            if state.over {
                return (false, Next::End);
            }
            if working {
                return (false, Next::Wait);
            }
            let ended = std::mem::take(&mut state.speaking);
            let next = match state.given.take() {
                Some((id, message)) => {
                    state.speaking = true;
                    Next::Turn { id, message }
                }
                None => Next::Wait,
            };
            (ended, next)
        });
        if ended {
            self.tell(Heard::Turn(self.spawn.clone()));
        }
        next
    }
}

impl SeatHost<'_> {
    /// Whether anything a meeting is read from was recorded since `watch` last looked: a turn's request
    /// or result, or a decision, which a question and its answer each are.
    fn has_moved(&self, watch: &mut RecordWatch) -> Result<bool, Box<dyn std::error::Error>> {
        let (critiques, project) = (self.critiques, self.project);
        let looks = [
            (&mut watch.requests, critiques, TYPE_SPAWN_REQUESTED),
            (&mut watch.results, critiques, TYPE_SPAWN_RESULT),
            (&mut watch.decisions, project, TYPE_DECISION_MADE),
        ];
        let mut has_moved = false;
        for (watch, store, of) in looks {
            has_moved |= watch.moved(store, conductor::STREAM, of)?;
        }
        Ok(has_moved)
    }

    /// The meeting's record as it stands now. `watch` looks before it is read, so what lands meanwhile
    /// is seen at the next look.
    fn record(&self, watch: &mut RecordWatch) -> Result<MeetingRecord, Box<dyn std::error::Error>> {
        self.has_moved(watch)?;
        let (critiques, project) = (self.critiques, self.project);
        Ok(MeetingRecord::read(
            critiques, project, self.spec, self.root,
        )?)
    }

    /// The agent `seat` sits as: its own persona and model, its tools replaced. A seat reads and looks
    /// things up; it can neither build nor record.
    fn seated(&self, seat: &str) -> Result<config::AgentDef, Box<dyn std::error::Error>> {
        let persona = self.cfg.agents.get(seat).ok_or_else(|| {
            format!(
                "{COMMAND}: {seat:?}, a seat the workflow names, has no definition under \
                 .rigger/agents"
            )
        })?;
        Ok(config::AgentDef {
            tools: review::CRITIC_TOOLS.map(String::from).to_vec(),
            ..persona.clone()
        })
    }

    /// The options of the turn of `agent`, sitting as `seat`, on the text of `hash` at `attempt`: what
    /// its request records, and what a session started on that turn runs with, every tool that builds,
    /// records or edits denied whatever the checkout's own settings allow.
    fn opts(&self, agent: &config::AgentDef, hash: &str, seat: &str, attempt: u32) -> SpawnOpts {
        let unit = review::critique_unit(hash);
        SpawnOpts {
            id: review::turn_spawn_id(hash, seat, attempt),
            unit: unit.clone(),
            stage: CRITIQUE_STAGE.to_string(),
            attempt,
            system_prompt: rigger::instructions::compose(&agent.prompt, &self.cfg.instructions),
            dir: self.root.to_string_lossy().into_owned(),
            run_id: unit,
            title: self.spec.to_string(),
            reviews: self.seats.to_vec(),
            settings_json: serde_json::json!({
                "permissions": { "deny": review::CRITIC_DENIED_TOOLS }
            })
            .to_string(),
            ..SpawnOpts::new(self.spawn_host.clone())
        }
    }

    /// HOLD THE MEETING (spec 232) from `record` on, on the text of `table` and then on each the author
    /// changes it to, through `sessions`, the host: every seat asked for a turn has a session, which
    /// stays open until the meeting ends, where the host can keep one open ([`AgentDriver::converse`]),
    /// but for the critic's, which ends where it reads a changed text cold in a new one. The meeting
    /// ends when the text is settled or closed, or when the wait for its author ends
    /// ([`Self::converse`]). Every session is then ended ([`Seated`]), one still at
    /// work with no turn recorded, and what each left under the scratch root is reaped
    /// ([`reap_spawn`]); none is reaped sooner, since an open session uses its scratch between its
    /// turns.
    fn meet(
        &self,
        sessions: &dyn AgentDriver,
        record: MeetingRecord,
        table: OnTable,
        by_option: bool,
    ) -> Result<Met, Box<dyn std::error::Error>> {
        let (heard, hearing) = channel();
        let mut seated: Vec<Session> = Vec::new();
        let met = std::thread::scope(|scope| {
            let room = Meet {
                scope,
                sessions,
                heard: &heard,
                hearing: &hearing,
                by_option,
            };
            let seated = Seated(&mut seated);
            self.converse(&room, record, table, seated.0)
        });
        for session in &seated {
            let run = unit_of(&session.spawn).unwrap_or_default();
            reap_spawn(self.scratch_root, run, &session.spawn);
        }
        met
    }

    /// TAKE THE AUTHOR'S TEXT (spec 232): where the author has decided something that governs the spec
    /// since its file was last read for that, read the file, and put a text that is not the one on
    /// `table` there, answering whether it did. Only the author knows when an edit is done, so nothing
    /// but such a decision has the file read, and a text the file came to hold after that decision was
    /// made ([`changed_at`]) is not taken: it waits for the next one. Nor is a text no meeting can be
    /// held on ([`load_criteria`]). The call says why, and the meeting goes on on the text it has.
    fn take_the_authors_text(&self, record: &MeetingRecord, table: &mut OnTable) -> bool {
        let Some(ruling) = table.unlooked(record) else {
            return false;
        };
        table.looked = Some(ruling.position);
        if self.hash_in_file().as_ref() == Some(&table.hash) {
            return false;
        }
        // Looked at on both sides of the read, so a save as the file is read is seen too.
        let came_with_it =
            || changed_at(self.spec).is_none_or(|changed| changed <= ruling.valid_from);
        let loaded = came_with_it().then(|| load_criteria(Some(self.spec)));
        match loaded.filter(|_| came_with_it()) {
            None => {
                eprintln!(
                    "{}the spec's file was saved after the author's decision, so the text it holds now \
                     is not taken, and the meeting goes on on this one; once that text is done, record \
                     another decision that governs the spec, and every seat is given it",
                    head(self.spec, &table.hash)
                );
                false
            }
            Some(Ok((_, text))) => {
                table.hash = review::critique_hash(&text);
                table.text = text;
                eprintln!(
                    "{}the author's decision comes with this text, which every seat is given now, and \
                     which the critic reads cold in a new session",
                    head(self.spec, &table.hash)
                );
                true
            }
            Some(Err(why)) => {
                eprintln!(
                    "{}the text the file holds now is not taken, and the meeting goes on on this one: \
                     {why}; once it is mended, record a decision that governs the spec again",
                    head(self.spec, &table.hash)
                );
                false
            }
        }
    }

    /// The hash of the text the spec's file holds now, `None` where it cannot be read.
    fn hash_in_file(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.spec).ok()?;
        Some(review::critique_hash(&text))
    }

    /// What a call that ended in `met` says of the spec's file where it holds another text than the one
    /// the meeting was last held on: an edit no decision followed, or one the author then closed the
    /// earlier text over. `None` where it holds that one, or cannot be read.
    fn file_holds_another(&self, met: &Met) -> Option<String> {
        let hash = self.hash_in_file().filter(|hash| *hash != met.table.hash)?;
        let spoke = |seat: &String| met.record.last_word(seat, self.seats, &hash).is_some();
        let head = head(self.spec, &hash);
        Some(if self.seats.iter().any(spoke) {
            format!("{head}the file holds this text now")
        } else {
            format!("{head}the file holds this text now, and no seat has spoken on it")
        })
    }

    /// The conversation of one call. Each pass takes the text the author's last decision came with
    /// ([`Self::take_the_authors_text`]), unless that decision closed the one on the table; reads where
    /// the meeting stands and who is asked next ([`MeetingRecord::asks`]); records the request of every
    /// seat asked before any of them is given its message ([`Self::request`]), so seats asked together are
    /// handed the same record; and then hears: a turn that ended, a session that is over, or,
    /// [`RECORD_POLL`] on, nothing. The record is read again where something was heard or has been recorded
    /// since ([`Self::has_moved`]). When no seat is at work and none is left to ask, the room is the
    /// author's: the call says once what waits for the author ([`Self::say_what_waits`]) and waits, for a
    /// decision that has a seat asked again, for the close, or for the critic's `max_wall_clock` where it
    /// has one.
    fn converse<'scope>(
        &'scope self,
        room: &Meet<'scope, '_>,
        mut record: MeetingRecord,
        mut table: OnTable,
        seated: &mut Vec<Session>,
    ) -> Result<Met, Box<dyn std::error::Error>> {
        let critic = self.cfg.agents.get(&self.seats[0]);
        let wait = critic.and_then(|critic| critic.max_wall_clock);
        let wait = Duration::from_secs(wait.unwrap_or_default());
        let mut watch = RecordWatch::default();
        let mut waiting: Option<Instant> = None;
        // The seats whose last turn under way was lost, with none recorded since.
        let mut lost = HashSet::new();
        loop {
            // A close names the text it closes, so one made after an edit ends the call on this one.
            let mut stands = record.stands(self.seats, &table.hash);
            if !matches!(stands, Meeting::Closed { .. })
                && self.take_the_authors_text(&record, &mut table)
            {
                stands = record.stands(self.seats, &table.hash);
            }
            if !stands.is_owing() {
                // A turn the record holds, whose session has not yet said it ended, is a turn taken.
                let turns = seated.iter().filter_map(|s| Some((s, s.turn.as_ref()?)));
                for (session, turn) in turns {
                    if let Ok(words) = record.spoken(turn) {
                        println!("{}: {}", session.seat, words.trim());
                    }
                }
                return Ok(Met {
                    record,
                    table,
                    waited_out: false,
                });
            }
            let speaking: Vec<String> = seated
                .iter()
                .filter(|session| session.turn.is_some())
                .map(|session| session.seat.clone())
                .collect();
            let (read, asked) = self.request(&table, record, &speaking, seated, &mut watch)?;
            record = read;
            for turn in asked {
                self.give(room, seated, &table.hash, turn)?;
            }
            // The author decided as the requests were recorded: the file is read before more are asked.
            if table.unlooked(&record).is_some() {
                continue;
            }
            if seated.iter().any(|session| session.turn.is_some()) {
                waiting = None;
            } else if let Some(since) = waiting {
                if liveness::past_bound(since.elapsed(), wait) {
                    return Ok(Met {
                        record,
                        table,
                        waited_out: true,
                    });
                }
            } else {
                // The record was read again if a request was recorded.
                let stands = record.stands(self.seats, &table.hash);
                if !stands.is_owing() {
                    continue;
                }
                self.say_what_waits(&record, &table.hash, &stands, room.by_option);
                waiting = Some(Instant::now());
            }
            let mut heard: Vec<Heard> =
                room.hearing.recv_timeout(RECORD_POLL).into_iter().collect();
            heard.extend(room.hearing.try_iter());
            if !heard.is_empty() || self.has_moved(&mut watch)? {
                record = self.record(&mut watch)?;
            }
            for heard in heard {
                self.hear(heard, &record, seated, &mut lost)?;
            }
        }
    }

    /// Record the request of the turn of every seat asked for one on the text of `table`, `record` as it
    /// was just read and `speaking` the seats at work then ([`MeetingRecord::start_turns`]). A seat whose
    /// session among `seated` is open answers there, unless it reads the text cold: it is asked with what
    /// it was not given, and the request names the model that session runs on; any other is handed the
    /// record whole ([`MeetingRecord::asking`]), in a session started on the model of the turn's own
    /// attempt. Returns the record as last read, and the turns to give; none is asked for on that text
    /// once the author has decided something that may come with another ([`OnTable::looked`]).
    fn request(
        &self,
        table: &OnTable,
        record: MeetingRecord,
        speaking: &[String],
        seated: &[Session],
        watch: &mut RecordWatch,
    ) -> Result<(MeetingRecord, Vec<Asked>), Box<dyn std::error::Error>> {
        let OnTable { text, hash, .. } = table;
        let unit = review::critique_unit(hash);
        let answers =
            |session: &Session| session.open && !record.reads_cold(&session.seat, self.seats, hash);
        let places = seated.iter().enumerate();
        let open: HashMap<&str, usize> = places
            .filter(|(_, session)| answers(session))
            .map(|(at, session)| (&*session.seat, at))
            .collect();
        let messages = |record: &MeetingRecord| {
            if table.unlooked(record).is_some() {
                return Vec::new();
            }
            let asks = record.asks(self.seats, hash, speaking).into_iter();
            let asked = asks.map(|(seat, ask)| {
                let is_open = open.contains_key(&*seat);
                let message = record.asking(&seat, self.seats, text, ask, is_open);
                (seat, message)
            });
            asked.collect()
        };
        let park = |seat: &str, attempt, message: &str| {
            let agent = self.seated(seat)?;
            let opts = self.opts(&agent, hash, seat, attempt);
            let mut request = conductor::spawn_request(&agent, message, &opts);
            if let Some(at) = open.get(seat) {
                request.model = agent.model_for_attempt(seated[*at].attempt);
            }
            spawn_store::park_in_run(self.critiques, &request, &unit, self.scratch_root)?;
            Ok(())
        };
        let (record, turns) = record.start_turns(hash, messages, || self.record(watch), park)?;
        let asked = turns.into_iter().map(|(seat, attempt, message)| Asked {
            session: open.get(&*seat).copied(),
            seat,
            attempt,
            message,
        });
        Ok((record, asked.collect()))
    }

    /// Give a seat the message of the turn it was `asked` for on the text of `hash`: to its open session,
    /// which answers there, or to a new session started on it, a thread of its own holding the
    /// conversation with the host ([`AgentDriver::converse`]). A session of the seat's that is still open
    /// then is the critic's on an earlier text, and is ended: a cold read takes one that was given
    /// nothing. A seat whose earlier session of this call has ended or was lost is started again so,
    /// handed the record, and the call says so.
    fn give<'scope>(
        &'scope self,
        room: &Meet<'scope, '_>,
        seated: &mut Vec<Session>,
        hash: &str,
        asked: Asked,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let Asked {
            seat,
            attempt,
            message,
            session,
        } = asked;
        let head = head(self.spec, hash);
        let turn = review::turn_spawn_id(hash, &seat, attempt);
        eprintln!("{head}asking {seat} at attempt {attempt}");
        if let Some(at) = session {
            let session = &mut seated[at];
            session.turn = Some(turn.clone());
            session.on = hash.to_string();
            session
                .desk
                .with(|state| state.given = Some((turn, message)));
            return Ok(());
        }
        let of_the_seat = |session: &Session| session.seat == seat;
        if let Some(open) = seated.iter_mut().find(|s| s.open && of_the_seat(s)) {
            open.open = false;
            open.desk.with(|state| state.over = true);
        } else if seated.iter().any(of_the_seat) {
            eprintln!("{head}{seat}'s session has ended, so a new one is handed the record");
        }
        let agent = self.seated(&seat)?;
        let opts = self.opts(&agent, hash, &seat, attempt);
        let desk = Arc::new(Desk::new(&turn, room.heard));
        let (sessions, at_desk) = (room.sessions, Arc::clone(&desk));
        room.scope.spawn(move || {
            // A panic is raised again on the call's own thread ([`Self::hear`]), which would else wait
            // on a turn nothing will report.
            let ended = catch_unwind(AssertUnwindSafe(|| {
                let ended = sessions.converse(&agent, &message, &opts, &*at_desk);
                ended.map(drop).map_err(|e| e.to_string())
            }));
            at_desk.tell(Heard::Over(at_desk.spawn.clone(), ended));
        });
        seated.push(Session {
            seat,
            desk,
            spawn: turn.clone(),
            attempt,
            turn: Some(turn),
            on: hash.to_string(),
            open: true,
        });
        Ok(())
    }

    /// Take what the meeting `heard` from a session, `record` read since. A turn that ended is
    /// printed: the words the record holds for it, never the session's own output. A session that is
    /// over with a turn under way took that turn if the record holds its words; it had ended before it
    /// was asked if it ended in no error on a later turn of its own, whose request is then left as an
    /// ended call leaves one and whose seat is asked anew; and otherwise the turn is lost, and the call
    /// says why. A session that lost its turn is over, one that ended it wordless too, so its seat, asked
    /// anew while it owes a turn, is started again. `lost` holds the seats whose last turn was lost: a
    /// second loss of a seat's with no turn between is the call's error. A panic a session ended in is
    /// raised again here.
    fn hear(
        &self,
        heard: Heard,
        record: &MeetingRecord,
        seated: &mut [Session],
        lost: &mut HashSet<String>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (spawn, over) = match heard {
            Heard::Turn(spawn) => (spawn, None),
            Heard::Over(spawn, ended) => (
                spawn,
                Some(ended.unwrap_or_else(|panic| resume_unwind(panic))),
            ),
        };
        let open = seated.iter_mut().find(|s| s.spawn == spawn && s.open);
        let Some(session) = open else {
            return Ok(());
        };
        session.open = over.is_none();
        let Some(turn) = session.turn.take() else {
            return Ok(());
        };
        let head = head(self.spec, &session.on);
        let seat = &session.seat;
        let why = match (record.spoken(&turn), over) {
            (Ok(words), _) => {
                println!("{seat}: {}", words.trim());
                lost.remove(seat);
                return Ok(());
            }
            (Err(None), Some(Ok(()))) if turn != session.spawn => {
                eprintln!("{head}{seat}'s session had ended before it was asked");
                return Ok(());
            }
            (Err(Some(why)), _) => why,
            (Err(None), Some(Err(why))) => why,
            (Err(None), _) => "its session recorded no result".to_string(),
        };
        let said = format!("{head}no turn of {seat} was recorded - {why}");
        if !lost.insert(seat.clone()) {
            return Err(said.into());
        }
        eprintln!("{said}");
        session.open = false;
        session.desk.with(|state| state.over = true);
        Ok(())
    }

    /// Say what waits for the author on the text of `hash` (spec 232), as the call begins to wait: the
    /// last word of each seat the text waits on, in the seat's own words, then how the author answers in
    /// this call and, once every seat has spoken, the command that closes the text ([`waited_on`]).
    fn say_what_waits(
        &self,
        record: &MeetingRecord,
        hash: &str,
        stands: &Meeting,
        by_option: bool,
    ) {
        let Meeting::Owing { seats, .. } = stands else {
            return;
        };
        let head = head(self.spec, hash);
        println!("{head}the room is quiet, and these last words wait for the author:");
        for seat in seats {
            if let Some(words) = record.last_word(seat, self.seats, hash) {
                println!("  {seat}: {}", words.trim().replace('\n', "\n    "));
            }
        }
        let answered = "answer by a decision that governs the spec, recorded at a terminal once the \
                        spec's text is changed where the answer changes it: every seat is given both \
                        in this call, which waits for that decision"
            .to_string();
        if let Some(said) = waited_on(self.spec, hash, stands, by_option, answered) {
            println!("{head}{said}");
        }
    }
}

/// What one call's conversation runs on ([`SeatHost::converse`]): the scope its sessions' threads live
/// in, the host that holds them, where the meeting hears from them, and whether the call's options
/// chose the record.
struct Meet<'scope, 'env> {
    scope: &'scope std::thread::Scope<'scope, 'env>,
    sessions: &'scope dyn AgentDriver,
    heard: &'scope Sender<Heard>,
    hearing: &'scope Receiver<Heard>,
    by_option: bool,
}

/// Remove what the session started as the critique spawn `spawn_id` of run `run_id` left under
/// `scratch_root`, once it has ended: its
/// liveness marker ([`rigger::liveness::marker_path`]), each of its transcripts
/// ([`claude_code::remove_transcripts`], the host naming its own files) and its spawn scratch
/// ([`replay::reclaim_spawn_registered_scratch`]), then each of those directories' run directory
/// when it is left empty. Nothing else is touched: another spawn's entries, and a run
/// directory that still holds them, stay. An empty scratch root reaps nothing. Best-effort: an
/// entry that cannot be removed stays.
fn reap_spawn(scratch_root: &str, run_id: &str, spawn_id: &str) {
    let marker = liveness::marker_path(scratch_root, run_id, spawn_id);
    if let Some(marker) = &marker {
        let _ = std::fs::remove_file(marker);
    }
    claude_code::remove_transcripts(scratch_root, run_id, spawn_id);
    let leaf = liveness::scratch_subpath(
        scratch_root,
        claude_code::AGENT_STREAM_SUBDIR,
        run_id,
        spawn_id,
    );
    replay::reclaim_spawn_registered_scratch(scratch_root, run_id, spawn_id);
    let scratch = replay::spawn_scratch_path(scratch_root, run_id, spawn_id);
    for path in [marker, leaf, scratch].iter().flatten() {
        if let Some(run_dir) = path.parent() {
            let _ = std::fs::remove_dir(run_dir);
        }
    }
}

/// Remove the liveness, transcript and spawn-scratch directories of every critique run
/// (`critique-<hash>`, any hash) under the scratch root that no live seat holds
/// ([`LiveCritiques`], read on the critique stream `critiques`), on a call that finds its text
/// settled or closed and no other meeting open ([`meeting_is_open`]), so whatever an ended or crashed
/// critique left goes with it; the log holds the words. A call that holds a meeting never runs it: it reaps only the sessions it started
/// ([`reap_spawn`]). A loop run's
/// directories are never touched. Each goes through the same entry-by-entry removal as a done
/// run's teardown ([`remove_agent_area_entries`]). Best-effort: a directory that cannot be read or
/// removed stays for the next call.
fn remove_critique_scratch(critiques: &dyn EventStore, scratch_root: &str) {
    if scratch_root.is_empty() {
        return;
    }
    let live = LiveCritiques::on(critiques, scratch_root, std::time::SystemTime::now());
    remove_agent_area_entries(Path::new(scratch_root), |name| {
        review::is_critique_run(name) && !live.spares(name)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::{cfg_for, test_spawn_host, CountedRead, ReadCountingStore};
    use rigger::eventstore::sqlite::Store;
    use rigger::spawn::SpawnResult;
    use rigger_domain::agent::{AgentResult, Error as AgentError};

    /// How long the critic's bound lets the call wait for an author who says nothing, in seconds.
    const BOUND: u64 = 4;

    /// A host whose sessions stay open until their room ends them, the critic's first turn saying it has
    /// nothing to add and the builder's holding a question for the author, or, where `breaks`, panicking.
    struct Sessions<'a> {
        critiques: &'a dyn EventStore,
        breaks: bool,
    }

    impl AgentDriver for Sessions<'_> {
        fn spawn(
            &self,
            _: &config::AgentDef,
            _: &str,
            _: &SpawnOpts,
            _: &dyn Fn(&str, serde_json::Value) -> Result<(), AgentError>,
        ) -> Result<AgentResult, AgentError> {
            unreachable!("a meeting converses")
        }

        fn converse(
            &self,
            agent: &config::AgentDef,
            _: &str,
            opts: &SpawnOpts,
            room: &dyn Room,
        ) -> Result<AgentResult, AgentError> {
            let is_builder = agent.id == "builder";
            assert!(!(is_builder && self.breaks), "the host broke");
            let words = if is_builder {
                "For the author: which widget?"
            } else {
                "Nothing to add."
            };
            let said = SpawnResult {
                id: opts.id.clone(),
                output: words.to_string(),
                ..SpawnResult::default()
            };
            spawn_store::record_result(self.critiques, &said).unwrap();
            while room.next(false) != Next::End {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(AgentResult::default())
        }
    }

    /// What a call holding the meeting of a critic and a builder over [`Sessions`] came to: whether its
    /// wait for the author ran out, and how often it read the critique's stream. Its error is the panic
    /// it ended in; a call that has not ended in a minute fails the test.
    fn met(breaks: bool) -> std::thread::Result<(bool, usize)> {
        let (tell, told) = channel();
        let call = std::thread::spawn(move || {
            let met = std::panic::catch_unwind(|| {
                let dir = tempfile::tempdir().unwrap();
                let scratch = dir.path().to_string_lossy().into_owned();
                let mut cfg = cfg_for(&["critic", "builder"]);
                cfg.agents.get_mut("critic").unwrap().max_wall_clock = Some(BOUND);
                let project = Store::open(":memory:").unwrap();
                let critiques = ReadCountingStore::owning(Store::open(":memory:").unwrap());
                let host = SeatHost {
                    cfg: &cfg,
                    seats: &["critic".to_string(), "builder".to_string()],
                    spec: "specs/9-demo.md",
                    critiques: &critiques,
                    project: &project,
                    handed_env: Vec::new(),
                    scratch_root: &scratch,
                    root: dir.path(),
                    spawn_host: test_spawn_host(),
                };
                let sessions = Sessions {
                    critiques: &critiques,
                    breaks,
                };
                let text = "# 9 - A demo spec\n".to_string();
                let table = OnTable {
                    hash: review::critique_hash(&text),
                    text,
                    looked: None,
                };
                let record = MeetingRecord::read(&critiques, &project, host.spec, host.root);
                let met = host.meet(&sessions, record.unwrap(), table, false).unwrap();
                let reads = critiques.reads().into_iter();
                let reads = reads.filter(|read| matches!(read, CountedRead::Typed { .. }));
                (met.waited_out, reads.count())
            });
            let _ = tell.send(met);
        });
        let met = told.recv_timeout(Duration::from_secs(60));
        let met = met.expect("the call ends");
        call.join().expect("the call's own thread caught its panic");
        met
    }

    /// A WAITING CALL READS THE RECORD AGAIN ONLY ONCE IT HAS GROWN (spec 232): given two seats whose turns
    /// leave a question for the author, who says nothing for as long as the critic's bound, then the call
    /// reads the critique's stream once to start, once for the two seats it asks together, and at most
    /// twice for each turn it hears, and not once a second while it waits.
    #[test]
    fn a_call_that_waits_for_its_author_reads_no_record_that_has_not_grown() {
        let (waited_out, reads) = met(false).expect("the meeting is held");

        assert!(waited_out, "nobody answers, so the wait runs out");
        assert!((3..=6).contains(&reads), "{reads} readings");
    }

    /// A SESSION'S THREAD THAT PANICS ENDS THE CALL (spec 232): given a host that breaks as it holds one
    /// seat's session while another's is open, then the call panics with the same words, the open session
    /// ended, and never waits on a turn nothing will report.
    #[test]
    fn a_host_that_panics_on_one_session_ends_the_call_with_that_panic() {
        let panic = met(true).expect_err("the panic is the call's");

        assert_eq!(panic.downcast_ref::<&str>(), Some(&"the host broke"));
    }
}
