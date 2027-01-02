//! `rigger reset --onto <connection string>` (spec 217): this project's record moved from its local
//! file onto a server. Here is what a move needs and what refuses it; the walk that compares the two
//! records and copies what the server lacks is [`rigger::record_move`]'s.
//!
//! No record is lost between the two. The local file is held from before anything of it is read until
//! the whole of it is on the server, and marked as moved in the commit that lets go of it
//! ([`Store::moved_onto`]): it takes a record the server gets, or none. So a move that stops before the
//! mark leaves a file that still records, and one that stops after it leaves the whole record on the
//! server and a clone still to be set to it, by the move's last step, one rename. Running the move again
//! finishes either. Nothing here appends to the local record or its archive, or changes or removes an
//! event of either.
//!
//! What a command does that meets a file whose record moved is here too ([`IfMoved`]): one that would
//! record there is refused before it does anything, and one that reads it says so beside its answer.

use std::fmt::Display;

use super::{
    archive_not_this_logs, archive_of, clone_at, clone_stamp, config_rigger_dir, env_conn,
    git_repo_at, identity_base, is_the_logs_archive, known_host, legacy_identity_from,
    open_archive, open_progress_backend, open_server_store, open_sqlite_store, owned,
    read_project_id, refuse_if_live, require_store_dir, say, store_fence, DriversOf, Event,
    EventStore, HeldLock, Namespaced, Path, Res, ResetEnv, Site, Store, StoreLocation,
    StoreSelection, CONN_ENV, PROJECT_ID_FILE, RIGGER_DIR, STORE_CONN,
};
use rigger::eventstore::{endpoint_label, utc};
use rigger::message_store;
use rigger::operator_lines::{moved_away, ONTO_USAGE};
use rigger::record_move::{finish, record_of, Unmoved};
use rigger_code_store::format::{publish, Durability};

/// The flag that asks for the move.
pub(super) const ONTO: &str = "--onto";

/// What makes a project's record one a server can hold for every clone.
const SETUP_FIRST: &str =
    "Run `rigger setup` here first, commit .rigger/project.id, then run this again";

/// The local record a move copies, and the clone it is copied for.
struct LocalRecord {
    loc: StoreLocation,
    /// The id every clone of the project finds its record by.
    project: String,
    /// Its file held ([`Store::hold_for_a_move`]) until it is marked, or until this is dropped.
    log: Store,
    archive: Option<Box<dyn EventStore>>,
    /// Held until the move ends, so no driver of this clone starts on the record meanwhile.
    _step_lock: Option<HeldLock>,
}

/// `rigger reset --onto`, `args` being the whole of what `rigger reset` was given: what the server
/// lacks is copied, the local file is marked as moved, the clone's progress starts afresh, once where its
/// old marks say the clone stands among the messages is entered on the server, and the clone
/// is set to the server.
pub(super) fn reset_onto(args: &[String]) -> Res {
    let conn = named_server(args)?;
    let server = endpoint_label(conn);
    let Some(from) = local_record(conn).map_err(unchanged)? else {
        println!(
            "reset --onto: this clone already records on {server}, so nothing was copied. A local \
             record is moved from a clone that still records on it"
        );
        return Ok(());
    };
    let there = open_server_store(conn).map_err(unchanged)?;
    let moved = finish(
        record_of(&from.project, &from.log, from.archive.as_deref()),
        record_of(&from.project, &there, None),
        |stream, expected, events| there.append_as_recorded(stream, expected, events),
    )
    .map_err(|why| not_finished(why, &server))?;
    println!(
        "reset --onto: copied {} record(s) onto {server}, which held {} of them already",
        moved.copied, moved.there
    );
    (from.log.moved_onto(&server, &moved_away(&server)))
        .map_err(Into::into)
        .and_then(|()| start_progress_afresh(&from, &there))
        .and_then(|()| record_on(conn, &from.loc))
        .map_err(|why| {
            format!(
                "reset --onto: the whole record is on {server}, but setting this clone to record \
                 there failed: {why}. Run this again to finish the move"
            )
        })?;
    println!(
        "reset --onto: this clone now records on {server}, which {RIGGER_DIR}/{STORE_CONN} names; \
         its local file stands as it was and takes no more records. Run `rigger setup` to rebuild \
         graph.db from there"
    );
    Ok(())
}

/// The refusal of a move for `cause`, before a record was copied.
fn unchanged(cause: impl Display) -> String {
    let cause = cause.to_string();
    let cause = cause.trim_end_matches('.');
    format!("reset --onto: {cause}. Nothing was changed")
}

/// Why the move onto `server` was not finished.
fn not_finished(why: Unmoved, server: &str) -> String {
    let said = |e: &Event| format!("a {} recorded at {}", e.type_, utc(e.recorded_at));
    match why {
        Unmoved::Another { at, there, here } => unchanged(format_args!(
            "refusing to copy this clone's record onto {server}: the records of this project that \
             server holds are not the start of it. Record {at} there is {}, and here {}",
            said(&there),
            here.map_or("there is none".to_string(), |(here, differs)| {
                format!("{}: the two differ in their {differs}", said(&here))
            })
        )),
        Unmoved::Fault(why) => format!(
            "reset --onto: the move onto {server} stopped before its end: {why}. This clone still \
             records on its local file; run this again to copy what the server lacks"
        ),
    }
}

/// The connection string `args` name: `--onto` and it, and nothing beside them. No refusal says what
/// was given, which may hold a credential.
fn named_server(args: &[String]) -> Result<&str, String> {
    let named = |conn: &&str| !conn.is_empty() && !conn.starts_with("--");
    match args {
        [flag, conn] if flag == ONTO => Some(conn.trim()).filter(named),
        [flag] if flag.starts_with(ONTO) => None,
        _ => {
            return Err(format!(
                "reset --onto: a move is asked for by itself, with no other flag: {ONTO_USAGE}"
            ))
        }
    }
    .ok_or_else(|| {
        format!("reset --onto: name the server to move this clone's record onto: {ONTO_USAGE}")
    })
}

/// Where the local record at `loc` moved, in the words every command says it in ([`moved_away`]); `None`
/// for one that did not, a file that is not there and a server's record. A file that cannot be read says
/// nothing here: the command's own open of it says why.
pub(super) fn moved_from(loc: &StoreLocation, selection: &StoreSelection) -> Option<String> {
    let record = loc.record();
    if !selection.is_sqlite() || !Path::new(&record).is_file() {
        return None;
    }
    let server = open_sqlite_store(&record).ok()?.moved_to().ok()??;
    Some(moved_away(&server))
}

/// What a command does where the record it resolves moved ([`moved_from`]). Every resolver of a store is
/// told it, so no command meets such a file without having said which it does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum IfMoved {
    /// It would record there: it is refused before it does anything.
    Refuse,
    /// It reads the record: it says so on stderr, beside its answer.
    Say,
    /// It records nothing there and has nothing to say of it at this read: it words the move itself, or
    /// another read of the same command said it.
    Leave,
}

impl IfMoved {
    /// Do it for a command that resolved the record at `loc`.
    pub(super) fn meet(self, loc: &StoreLocation, selection: &StoreSelection) -> Res {
        if self == IfMoved::Leave {
            return Ok(());
        }
        match (moved_from(loc, selection), self) {
            (Some(moved), IfMoved::Refuse) => Err(moved.into()),
            (Some(moved), _) => {
                rigger::whole_line::say(format_args!("note: {moved}"));
                Ok(())
            }
            (None, _) => Ok(()),
        }
    }
}

/// The local record this clone is on, its file held and ready to be copied onto the server at `conn`;
/// `None` where the clone records there already, and an error naming the cause where it cannot be moved.
/// The identity migration a reset otherwise begins with is not run: it rewrites the local log.
fn local_record(conn: &str) -> Result<Option<LocalRecord>, Box<dyn std::error::Error>> {
    if store_fence().is_some() {
        return Err(
            "a gate's process has a store of its own in place of this clone's record".into(),
        );
    }
    if let Some(set) = env_conn() {
        return Err(format!(
            "this clone does not record on its local file while {CONN_ENV} is set, which names {}: \
             unset it, then run this again",
            endpoint_label(&set)
        )
        .into());
    }
    let (loc, selection) = require_store_dir(IfMoved::Leave)?;
    if let StoreSelection::Server(on) = &selection {
        let on = endpoint_label(on);
        if on == endpoint_label(conn) {
            return Ok(None);
        }
        return Err(format!(
            "this clone records on {on}, not on a local file, and only a local record is moved"
        )
        .into());
    }

    let root = loc.owner();
    let toplevel = git_repo_at(&root)?;
    let Some(project) = read_project_id(identity_base(&toplevel, &root)) else {
        return Err(format!(
            "this project has no {RIGGER_DIR}/{PROJECT_ID_FILE}, the name every clone finds its \
             record by on a server. {SETUP_FIRST}"
        )
        .into());
    };
    let env = ResetEnv::resolve(&loc)?;
    let log = open_sqlite_store(&loc.record())?;
    // Held before a driver is looked for and a record is read: none lands behind either.
    log.hold_for_a_move()?;
    if let Some(on) = log.moved_to()?.filter(|on| *on != endpoint_label(conn)) {
        return Err(moved_away(&on).into());
    }
    let step_lock = refuse_if_live(
        &loc,
        &selection,
        &env,
        &Namespaced::new(&log, &project),
        DriversOf::EveryClone,
        |reasons| {
            format!(
                "refusing to move the record while a driver is alive on it - {reasons}. Stop it, \
                 then run this again"
            )
        },
    )?;
    let legacy = legacy_identity_from(&toplevel, &root);
    if legacy != project && record_of(&legacy, &log, None).next().is_some() {
        return Err(format!(
            "this project's record is still filed under its directory's name, from before it had a \
             {RIGGER_DIR}/{PROJECT_ID_FILE}. {SETUP_FIRST}"
        )
        .into());
    }
    let archive = match archive_of(&loc.record()) {
        Some(beside) => {
            let path = beside.to_string_lossy();
            let judged = is_the_logs_archive(&loc.record(), &path);
            if let Ok(false) = judged {
                return Err(archive_not_this_logs(&beside).into());
            }
            // One that cannot be opened says why here; one that opens and was not judged is not copied.
            let store = open_archive(&path, None)?;
            judged.map_err(|(_, e)| e)?;
            Some(store)
        }
        None => None,
    };
    Ok(Some(LocalRecord {
        loc,
        project,
        log,
        archive,
        _step_lock: step_lock,
    }))
}

/// Start the clone's progress store afresh: what it holds is of work on the local record. A clone on a
/// machine renamed since is known by the host its newest record names ([`known_host`]), so one record,
/// of no run, keeps that. Which messages the clone was given is on its record (spec 245); where a rigger
/// from before that marked them in the file instead ([`say::marked_here`]), where they say the clone stands
/// is first entered, as the clone's own, on `there`, the record it moved to
/// ([`message_store::start_behind_marks`]).
fn start_progress_afresh(from: &LocalRecord, there: &dyn EventStore) -> Res {
    let loc = &from.loc;
    let (path, host) = clone_at(&loc.owner());
    let renamed = known_host(loc, &path).is_some_and(|known| known != host);
    let clone = clone_stamp(loc);
    let file = loc.file("progress.db");
    let there = Namespaced::new(there, &from.project).stamped(Some(clone.clone()));
    let marked = say::marked_here(loc)?;
    message_store::start_behind_marks(&there, &owned(clone.clone_id()), marked)?;
    // The log of writes goes before the file it is of, which would else be read with a new one's.
    for part in ["-wal", "-shm", ""].map(|side| format!("{file}{side}")) {
        match std::fs::remove_file(&part) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("remove {part}: {e}").into())
            }
            _ => {}
        }
    }
    if renamed {
        let progress = open_progress_backend(loc)?;
        let progress = Namespaced::new(&progress, &from.project).stamped(Some(clone));
        let command = "rigger reset --onto";
        rigger::progress_store::record(&progress, "", command, "moved this project's record")?;
    }
    Ok(())
}

/// Set the clone at `loc` to the server at `conn`: its `store.conn`, whole or not at all and readable
/// by its owner alone, since a connection string holds a credential. It is published ([`publish`])
/// through a file of the scratch directory, which git ignores.
fn record_on(conn: &str, loc: &StoreLocation) -> Res {
    let dir = config_rigger_dir(&Site::of(&loc.owner()))?;
    let beside = dir.join(rigger::worktree::REPOSITORY_SCRATCH_SUBDIR);
    std::fs::create_dir_all(&beside)?;
    let beside = beside.join(STORE_CONN);
    let line = format!("{conn}\n");
    let make = rigger::detached::owner_only_file;
    let named = dir.join(STORE_CONN);
    Ok(publish(
        &beside,
        make,
        &named,
        line.as_bytes(),
        Durability::Synced,
    )?)
}
