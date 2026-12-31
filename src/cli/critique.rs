//! `rigger critique <spec>`: one round of the meeting in which the agents who will build, test and
//! review a spec's work talk its text through before any run (spec 229). Each seat the workflow names
//! ([`rigger::wave::meeting_seats`]) that owes a turn on the text is started once, in order, as a
//! headless agent-host session, handed what is on the meeting's record, and its words are recorded as
//! its turn before the next seat is asked - on the critique's own stream, never the run stream `rigger
//! run`'s conductor folds. Whether a seat owes a turn, and whether the text is settled or closed by its
//! author, is read from the record alone ([`review::meeting`]), as a new run's refusal reads it.

use super::*;

use std::collections::HashSet;

use rigger::conductor::{AgentDriver, SpawnHost, SpawnOpts};
use rigger::driver::{claude_code, replay};
use rigger::liveness;
use rigger::review::{self, Meeting, MeetingRecord};
use rigger_domain::quoting::single_quoted;

/// The command, as its refusals and notices name it.
const COMMAND: &str = "rigger critique";

/// The stage a critique spawn is recorded under.
const CRITIQUE_STAGE: &str = "critique";

/// The critique's own store: the namespace of the project's critiques
/// ([`Namespaced::critiques_of`]), so a critique's spawn request and result land on a stream of their
/// own and never on the run stream `rigger run`'s conductor folds. Every critique read and write goes
/// through it.
pub(crate) fn critique_store<'a>(backend: &'a dyn EventStore, identity: &str) -> Namespaced<'a> {
    Namespaced::new(backend, &Namespaced::critiques_of(identity))
}

/// Which critique runs (`critique-<hash>`, [`review::is_critique_run`]) hold live scratch: the
/// one rule every reaper of the agent areas spares a critique's entries by. A critique run is live
/// while [`liveness::live_spawns`] names one of its seats' spawns on the critique's own stream
/// ([`critique_store`]): a spawn with no result whose marker is inside its own bound. Between two
/// turns the critique has reaped its spawn's entries itself ([`reap_spawn`]), so an entry with no
/// live spawn is an ended or crashed critique's, which nothing else reaps. A stream that could not
/// be read ([`Self::Unread`]) names no critique dead, so every critique entry is spared.
pub(super) enum LiveCritiques {
    /// The critique stream was not read: every critique run counts live.
    Unread,
    /// The critique runs with a live spawn, by run id.
    Named(HashSet<String>),
}

impl LiveCritiques {
    /// The critique runs [`live_spawns`](liveness::live_spawns) names live at `now` in the
    /// critique stream's `events`, each spawn's marker read under the root its request recorded,
    /// else under `scratch_root`. A stream it cannot fold is [`Self::Unread`].
    pub(super) fn of(events: &[Event], scratch_root: &str, now: std::time::SystemTime) -> Self {
        let Ok(requested) = rigger::spawn::recorded(events) else {
            return Self::Unread;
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
                Err(_) => return Self::Unread,
            }
        }
        Self::Named(live)
    }

    /// The critique runs live in the project store `loc` at `now`, its critique stream read
    /// through `selection` and its markers under `scratch_root`. A store with no log yet holds
    /// no critique; one that cannot be opened or read is [`Self::Unread`].
    pub(super) fn in_store(
        loc: &StoreLocation,
        selection: &StoreSelection,
        scratch_root: &str,
        now: std::time::SystemTime,
    ) -> Self {
        if selection.log_absent(&loc.record()) {
            return Self::Named(HashSet::new());
        }
        let (Ok(backend), Ok(identity)) = (resolve_store(selection, &loc.record()), loc.identity())
        else {
            return Self::Unread;
        };
        Self::on(
            &critique_store(backend.as_ref(), &identity),
            scratch_root,
            now,
        )
    }

    /// The critique runs live at `now` on the critique stream `critiques` ([`critique_store`]),
    /// their markers under `scratch_root`. A stream that cannot be read is [`Self::Unread`].
    fn on(critiques: &dyn EventStore, scratch_root: &str, now: std::time::SystemTime) -> Self {
        match critiques.read_stream(conductor::STREAM, 0, Direction::Forward) {
            Ok(events) => Self::of(&events, scratch_root, now),
            Err(_) => Self::Unread,
        }
    }

    /// Whether the agent-area entry `name` is a live critique run's, so a reaper leaves it.
    pub(super) fn spares(&self, name: &str) -> bool {
        review::is_critique_run(name)
            && match self {
                Self::Unread => true,
                Self::Named(live) => live.contains(name),
            }
    }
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
/// works under ([`claim_scratch_root`]); then it selects, migrates
/// and opens the store and opens the graph (a graph that owes its rebuild refuses here, naming
/// `rigger setup`). It says in one line on stderr where no request is on record
/// ([`MeetingRecord::standing_requests`]), which stops nothing. Then it holds one round: it asks each
/// seat in order whether it owes a turn on the text as the record then stands
/// ([`MeetingRecord::owes`]), and starts one that does
/// ([`SeatHost::turn`]). Once the text is settled or closed, before the first seat or while one
/// speaks, no seat owes one, so no further seat is started; a call that finds none owing clears what
/// ended critiques left under the scratch root ([`remove_critique_scratch`]). It ends by saying where
/// the meeting stands ([`standing`]) and exits 0 whichever that is; a seat that took no turn ends it there with an error.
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
    let spec = review::normalize_spec_path(&root, &parsed.spec).ok_or_else(|| {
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
    if selection.is_sqlite() {
        migrate_identity_at(&loc, None)?;
    }
    let backend = resolve_store(&selection, &loc.record())?;
    let identity = loc.identity_in(&site)?;
    // A critique is no run: what it leaves on the project's record names its clone and its
    // orchestrator alone (spec 215), and its own stream names the critique beside them.
    let stamp = clone_stamp(&loc);
    let of_the_critique = stamp.of_run(&review::critique_unit(&hash), &[]);
    let store = Namespaced::new(backend.as_ref(), &identity).stamped(Some(stamp.clone()));
    open_graph(&loc, &identity, &selection, "critique")?;
    let critiques =
        critique_store(backend.as_ref(), &identity).stamped(Some(of_the_critique.clone()));

    let host = SeatHost {
        cfg: &cfg,
        seats: &seats,
        spec: &spec,
        text: &text,
        hash: &hash,
        critiques: &critiques,
        project: &store,
        store: &loc,
        handed_env: [selection.handed_env(), stamp.handed_env()].concat(),
        stamp: of_the_critique,
        identity: &identity,
        scratch_root: &scratch_root,
        root: &root,
        spawn_host: super::spawn_host(&cfg.workflow.defaults, &root, &root)?,
    };
    let mut record = host.record()?;
    if record.standing_requests().is_empty() {
        eprintln!(
            "{}no request is on record, so its Goal is untested; one is a decision that governs the \
             spec and holds the words of who asked in `request`",
            head(&spec, &hash)
        );
    }
    let mut none_owed = true;
    for seat in &seats {
        if record.owes(seat, &seats, &hash) {
            none_owed = false;
            record = host.turn(seat, record)?;
        }
    }
    if none_owed {
        remove_critique_scratch(&critiques, &scratch_root);
    }
    let by_option = parsed.store.is_some() || parsed.conn.is_some();
    let stands = record.stands(&seats, &hash);
    println!("{}", standing(&spec, &hash, &stands, by_option));
    Ok(())
}

/// The head of every line `rigger critique` writes about `spec`'s text of hash `hash`.
fn head(spec: &str, hash: &str) -> String {
    format!("{COMMAND}: {spec} (hash {hash}): ")
}

/// Where the meeting on `spec`'s text of `hash` stands, as a call ends by saying it: the turns owed
/// ([`turns_owed`]), else that the text is settled, or closed by its author over the seats that still
/// owed a turn.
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

/// What the author of `spec` is told while seats owe a turn on its text of `hash`, by `rigger critique`
/// and by the refusal of a new run alike; `None` once the text is settled or closed. It names the seats
/// that owe one, then those that had not spoken when a close was recorded too early to count, then how
/// the author answers and holds the next round, and, once every seat has spoken, the command that closes
/// the text. Before that no close counts: a seat the workflow no longer names is waited for too, until
/// the next round starts a turn without it. Where the calling command's options chose the record,
/// `by_option`, it ends by saying that the commands it gives need that record too: `rigger emit` takes no
/// such option.
pub(crate) fn turns_owed(
    spec: &str,
    hash: &str,
    stands: &Meeting,
    by_option: bool,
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
    lines.push(format!(
        "answer them by a decision that governs the spec or by changing its text, then hold the next \
         round: {COMMAND} {spec}"
    ));
    lines.push(if *all_spoke {
        let close = review::close_decision(spec, hash).to_string();
        let close = single_quoted(&close, r"'\''");
        format!("or close the meeting on this text: rigger emit DecisionMade {close}")
    } else {
        "a close counts only once the next round has given every seat a turn on this text"
            .to_string()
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

/// What the turns of one call are started with.
struct SeatHost<'a> {
    cfg: &'a config::Config,
    /// The seats of the meeting, in order.
    seats: &'a [String],
    /// The spec's path relative to `root`, its text and the text's hash.
    spec: &'a str,
    text: &'a str,
    hash: &'a str,
    /// The critique's own store ([`critique_store`]).
    critiques: &'a dyn EventStore,
    /// The project store, whose run stream holds the author's decisions and the questions asked.
    project: &'a dyn EventStore,
    /// The store the critique is recorded in, whose progress store each session's host records its
    /// launch to ([`open_progress_backend`]).
    store: &'a StoreLocation,
    /// What each session is handed, so its bound `rigger mcp --spawn` server resolves the store the
    /// critique is recorded to ([`StoreSelection::handed_env`]) and stamps what it records there
    /// with this clone and its orchestrator, and no run ([`Stamp::handed_env`]).
    handed_env: Vec<(String, String)>,
    /// Whose the launches are: the critique's, of this clone and its orchestrator.
    stamp: Stamp,
    identity: &'a str,
    /// The project scratch root; empty in a project with no git repository.
    scratch_root: &'a str,
    /// The root the spec path is relative to: each session's working directory.
    root: &'a Path,
    /// The host values every turn's spawn carries, resolved once from the workflow's defaults,
    /// the helper copies and the declared specs location at `root` when the critique starts
    /// ([`super::spawn_host`]).
    spawn_host: SpawnHost,
}

impl SeatHost<'_> {
    /// The meeting's record as it stands now.
    fn record(&self) -> Result<MeetingRecord, Box<dyn std::error::Error>> {
        let (critiques, project) = (self.critiques, self.project);
        Ok(MeetingRecord::read(
            critiques, project, self.spec, self.root,
        )?)
    }

    /// Hold the turn `seat` owes on the text through the headless host: its own persona and model, in a
    /// session of its own that can neither build nor record, handed what is on the meeting's record,
    /// `record` as it was just read, when the turn is requested ([`MeetingRecord::start_turn`]). One that
    /// owes none by then is not started. Then print the words the record holds for
    /// that spawn, never the session's own output, and return the record read for them. A session that
    /// ended in an error or with no words is an error saying why. Either way what the spawn left under
    /// the scratch root is reaped ([`reap_spawn`]).
    fn turn(
        &self,
        seat: &str,
        record: MeetingRecord,
    ) -> Result<MeetingRecord, Box<dyn std::error::Error>> {
        let persona = self.cfg.agents.get(seat).ok_or_else(|| {
            format!(
                "{COMMAND}: {seat:?}, a seat the workflow names, has no definition under \
                 .rigger/agents"
            )
        })?;
        // A seat reads and looks things up; it can neither build nor record: its tools are
        // replaced, and every tool that builds, records or edits is denied whatever the
        // checkout's own settings allow.
        let agent = config::AgentDef {
            tools: review::CRITIC_TOOLS.map(String::from).to_vec(),
            ..persona.clone()
        };
        let unit = review::critique_unit(self.hash);
        let opts_at = |attempt| SpawnOpts {
            id: review::turn_spawn_id(self.hash, seat, attempt),
            unit: unit.clone(),
            stage: CRITIQUE_STAGE.to_string(),
            attempt,
            system_prompt: rigger::instructions::compose(&agent.prompt, &self.cfg.instructions),
            dir: self.root.to_string_lossy().into_owned(),
            run_id: unit.clone(),
            title: self.spec.to_string(),
            reviews: self.seats.to_vec(),
            settings_json: serde_json::json!({
                "permissions": { "deny": review::CRITIC_DENIED_TOOLS }
            })
            .to_string(),
            ..SpawnOpts::new(self.spawn_host.clone())
        };
        let request = |attempt, prompt: &str| {
            let request = conductor::spawn_request(&agent, prompt, &opts_at(attempt));
            spawn_store::park_in_run(self.critiques, &request, &unit, self.scratch_root)?;
            Ok(())
        };
        let read = || self.record();
        let (record, started) = record.start_turn(seat, self.seats, self.text, read, request)?;
        let Some((attempt, prompt)) = started else {
            return Ok(record);
        };
        let opts = opts_at(attempt);
        let progress_backend = open_progress_backend(self.store)?;
        let progress =
            Namespaced::new(&progress_backend, self.identity).stamped(Some(self.stamp.clone()));
        let host = claude_code::Driver {
            host: rigger::claude_auth::SessionHost::default(),
            rigger_bin: running_executable(),
            progress_store: &progress,
            run_store: self.critiques,
            scratch_root: self.scratch_root.to_string(),
            stop_grace: claude_code::STOP_GRACE,
            handed_env: self.handed_env.clone(),
            beat_source: None,
            hold_sink: None,
            containment: session_containment(),
        };
        let head = head(self.spec, self.hash);
        eprintln!("{head}asking {seat} at attempt {attempt}");
        let spawned = host.spawn(&agent, &prompt, &opts, &|_, _| Ok(()));
        let record = self.record();
        reap_spawn(self.scratch_root, &opts.run_id, &opts.id);
        let record = record?;
        let words = record.spoken(&opts.id).map_err(|why| {
            let why = why
                .or_else(|| spawned.err().map(|e| e.to_string()))
                .unwrap_or_else(|| "its session recorded no result".to_string());
            format!("{head}no turn of {seat} was recorded - {why}")
        })?;
        println!("{seat}: {}", words.trim());
        Ok(record)
    }
}

/// Remove what the critique spawn `spawn_id` of run `run_id` left under `scratch_root`: its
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
/// ([`LiveCritiques`], read on the critique stream `critiques`), on a call that finds no
/// seat owing a turn, so whatever an ended or crashed critique left goes with it; the log holds the words. A call that
/// finds one never runs it: it reaps only the spawns it started ([`reap_spawn`]). A loop run's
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
