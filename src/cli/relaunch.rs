//! A RUN SURVIVES ITS DRIVER: a live run's driver keeps a record of itself in the step lock it
//! holds (`.rigger/step.lock`), the binary it runs as among it, and four verbs invoked from the
//! project's main checkout check it: the session-start hook `rigger prime`, `rigger status` read by
//! a person (neither `--line` nor `--json`), `rigger release` and `rigger resume-unit`
//! ([`check_point`]). No other verb checks, so none pays for it, but three acts check it too: the
//! login entry a run opted into (below), an answer recorded by `rigger emit` that leaves a piece of
//! the run with no open question ([`bring_back`]), and a driver that ended under a hold released as
//! it ended ([`relaunch_if_released`]). A record whose lock no driver
//! holds is a driver that died, by a crash, a forced end, a hangup or a reboot, and the check
//! relaunches it by adoption, in the background, through the binary it recorded and with the
//! variables its roots and its tools' search path resolve from set as it had them
//! ([`ROOTS_ENV`]), as a hand `rigger run <spec> --base <ref>` would. A driver that ran on a credential ([`CREDENTIALS_ENV`])
//! is relaunched only by a check whose environment sets it too. The relaunched driver's stdout and stderr go to one
//! file under the store (`.rigger/driver.out`, [`DRIVER_OUTPUT_FILE`]), what it would have said on
//! the operator's terminal; each relaunch overwrites it and `rigger reset --runs` removes it once no driver holds the step
//! lock.
//!
//! STOPPED ON PURPOSE is every end the driver itself sees: any return of `rigger run` once it
//! keeps the step lock's record (done, escalated with nothing left, a halt, a refusal, an error), a
//! panic that unwinds it, and the operator's interactive interrupt (Ctrl-C), which the driver answers by
//! emptying its record ([`rigger::interrupt`]); a driver started ignoring interrupts is not ended
//! by one. Each empties the record, so nothing relaunches the run, save an end under a manual hold.
//!
//! A MANUAL HOLD IS THE STOP: no check relaunches a run that an operator hold (`rigger hold`), a
//! hold on a conductor fault or one the run took once nothing was left of it but waiting stands on.
//! A driver started to adopt one parks the run's next launch and ends, and one whose drive ended
//! with its fault or with nothing left but waiting ends, each leaving its record, so a held run
//! stops for good however its driver then ends, until `rigger release` relaunches it. A hold of any
//! other writer, an outage's, is waited out by the driver and released by itself. The hold a run took
//! for its questions is released by an answer too, which then relaunches the run as `rigger release`
//! would ([`bring_back`]).
//!
//! A RUN COMES BACK AT LOGIN WHERE ITS USER OPTED IN: a driver started with
//! `--relaunch-at-login` registers, once it holds the step lock, one entry under its project's key
//! with the OS's login-start facility ([`rigger::login_start`]), which runs its binary as
//! `rigger run --at-login <root>` at the user's next login ([`relaunch_at_login`]). A driver the
//! machine's end killed (a power loss, a reboot, a forced end) leaves its record and the entry,
//! and that login relaunches the run through the one relaunch entry; a driver that ends under a
//! manual hold leaves both for `rigger release`. Without the flag nothing is registered. The
//! entry's reapers are its driver as it ends, a login that finds no relaunch owed, and the sweep
//! of every entry whose program is gone ([`sweep`]) that each flagged launch and `rigger setup`
//! run.
//!
//! The record's one reaper is the driver that wrote it, once its run is over or as it ends; a
//! record whose driver ended without reaping it is reaped by the check that relaunches it, by the
//! driver that relaunch starts, or, when no relaunch is owed, by the check itself. The login
//! entry's reaper is the driver that registered it, as it empties its record; an entry it left is
//! reaped by the login that finds no relaunch owed: a run that ended, a run last started without
//! the flag, a record a relaunch cleared, and a project or store since removed.

use super::{
    append_line, conductor, handed_stamp, ledger, main_worktree_or_refuse, moved_from, on_the_run,
    over_the_run_store_at, require_store_dir_in, resolve_run_base, running_executable, runscope,
    runscope_store, stderr_line, step_lock, watch, EventStore, HeldLock, IfMoved, KeptStore, Path,
    PathBuf, Position, Res, RunArgs, Site, Stamp, StoreKind, StoreLocation, StoreSelection,
    AT_LOGIN_FLAG, CONN_ENV, RELAUNCH_AT_LOGIN_FLAG, RIGGER_DIR,
};
use rigger::interrupt::{empty_on_interrupt, InterruptTrigger};
use rigger::login_start::{run_key, sweep, LoginStart};
use rigger::operator_lines::{a_start_sets_it_going, start_by_hand, STATUS_SETS_IT_GOING};
use rigger::sleep_hold::Unavailable;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The file under [`RIGGER_DIR`] a relaunched driver's stdout and stderr go to.
pub(crate) const DRIVER_OUTPUT_FILE: &str = "driver.out";

/// The file under [`RIGGER_DIR`] a session's keeper appends what its end left running to, when it
/// could not tell its driver.
pub(crate) const KEEPER_OUTPUT_FILE: &str = "keeper.out";

/// How long a relaunch is given to take the step lock before a check reads it as never started.
const GRACE: Duration = Duration::from_secs(30);
/// How long a relaunched driver must live for its death to be relaunched again: a driver that
/// dies sooner is left stopped, so a run whose driver cannot live is never relaunched in a loop.
const BACKOFF: Duration = Duration::from_secs(600);

/// The variables the run's roots resolve from, each named where it is read: the scratch root
/// (`RIGGER_TMPDIR`, then the cache home's `XDG_CACHE_HOME` and the home directory), the state
/// home that roots the instance registry (`XDG_STATE_HOME`, then the home directory), and the walk
/// that finds the project's repository and store (`GIT_CEILING_DIRECTORIES`,
/// `GIT_DISCOVERY_ACROSS_FILESYSTEM`), and the home directory ([`rigger_os::home_dir`]) by
/// the variable it is read from on this OS ([`rigger_os::home::HOME_ENV`]), with the search
/// path the driver finds its tools on ([`rigger::subprocess::PATH_ENV`]): the agent host, git and
/// the project's gate tools, which the short search path a login manager starts a login entry on
/// does not reach. A driver records each, set or not, and its relaunch sets or removes each on the
/// child as the driver had it, so the relaunched driver resolves the roots and finds the tools the
/// one that died did.
const ROOTS_ENV: [&str; 7] = [
    rigger::subprocess::PATH_ENV,
    rigger::worktree::SCRATCH_ROOT_ENV,
    rigger::driver::replay::CACHE_HOME_ENV,
    rigger_os::home::HOME_ENV,
    rigger::registry::STATE_HOME_ENV,
    rigger_worktree::discover::CEILINGS,
    rigger_worktree::discover::ACROSS_DEVICES,
];

/// A credential a driver can run on, by the variable it is named by.
struct Credential {
    /// The variable it is read from.
    var: &'static str,
    /// Whether a driver's own arguments give it, beside its environment.
    given: fn(&RunArgs) -> bool,
    /// How else than by its variable an operator passes it to a relaunch by hand, said after it.
    or_else: &'static str,
}

/// The credentials a driver can run on: the login token its agents get, and the server event
/// store's connection string, which `--conn` gives too. A driver records which it had, never a
/// value, and only a check whose environment sets each of them relaunches it, handing each on to
/// the relaunch by name, since a relaunch without one runs its agents on another login or drives
/// another store.
const CREDENTIALS_ENV: [Credential; 2] = [
    Credential {
        var: rigger::claude_auth::RIGGER_AGENT_TOKEN_VAR,
        given: |_| false,
        or_else: "",
    },
    Credential {
        var: CONN_ENV,
        given: |parsed| parsed.conn.as_deref().is_some_and(|conn| !conn.is_empty()),
        or_else: ", or with `--conn` and the connection string added",
    },
];

/// The environment of a process, each variable read through it: its own, but in a test.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The variables of the [`CREDENTIALS_ENV`] a process with `env` has: those it sets, an empty one
/// read as unset, and, for a driver started with `parsed`, those its arguments give.
fn credentials_had(env: Env, parsed: Option<&RunArgs>) -> BTreeSet<String> {
    CREDENTIALS_ENV
        .iter()
        .filter(|credential| {
            env(credential.var).is_some_and(|value| !value.is_empty())
                || parsed.is_some_and(|parsed| (credential.given)(parsed))
        })
        .map(|credential| credential.var.to_string())
        .collect()
}

/// Each of `vars` with its value in `env`, `None` where it is unset.
fn env_of<'a>(
    env: Env,
    vars: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, Option<OsString>> {
    vars.into_iter()
        .map(|var| (var.to_string(), env(var)))
        .collect()
}

/// The record a live driver keeps of itself in its step lock: how to relaunch it, and the
/// relaunches it carries.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct DriverRecord {
    /// The physical `.rigger` directory the step lock lives in, so a record carried with a copy
    /// of the project to another place is never relaunched there.
    dir: PathBuf,
    /// The working directory the driver was started in.
    cwd: PathBuf,
    /// The arguments that relaunch the driver, `run` first, ending `--adopt <run>`.
    args: Vec<String>,
    /// The path of the binary the driver runs as, the one a relaunch starts. A record an older
    /// driver wrote names none, and is relaunched through the binary that checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bin: Option<PathBuf>,
    /// The run the driver drives.
    run: String,
    /// Each of [`ROOTS_ENV`] as the driver had it: its raw value, `None` where it was unset. A
    /// record an older driver wrote has none, and is relaunched with the checker's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, Option<OsString>>,
    /// Which of [`CREDENTIALS_ENV`] the driver had set: never a value.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    credentials: BTreeSet<String>,
    /// When a check started a relaunch of this record, in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relaunched_at: Option<u64>,
    /// When the relaunch that started this driver was made, in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revived_at: Option<u64>,
    /// The driver's control group as it read when the driver started
    /// ([`rigger_os::os_process::cgroup`]), so a later driver's cwd reaps end what this one
    /// left in its unit ([`rigger_os::reap::record_driver_units`]). `None` on an OS without
    /// control groups, where it could not be read, and in a record an older driver wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup: Option<String>,
    /// The units of the drivers that died before this one, those it took over as it started
    /// ([`units_to_take_over`]), so the driver after this one takes them over too. Empty where there
    /// were none and in a record an older driver wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_units: Vec<String>,
}

impl DriverRecord {
    /// The command line that relaunches this driver by hand.
    fn by_hand(&self) -> String {
        format!("rigger {}", self.args.join(" "))
    }

    /// Whether a relaunch of this record, made inside the [`GRACE`] it is given to take the step
    /// lock, is still starting at `now`: its driver is live, though it holds no lock yet.
    fn starting(&self, now: u64) -> bool {
        self.relaunched_at
            .is_some_and(|at| Duration::from_secs(now.saturating_sub(at)) < GRACE)
    }
}

/// Whether the step lock under `rigger_dir` holds a record whose relaunch is still starting
/// ([`DriverRecord::starting`]), read without the lock, which its caller holds or found free.
fn a_relaunch_is_starting(rigger_dir: &Path) -> bool {
    std::fs::read_to_string(step_lock(rigger_dir))
        .ok()
        .and_then(|text| serde_json::from_str::<DriverRecord>(&text).ok())
        .is_some_and(|record| record.starting(now_secs()))
}

/// The units of the dead drivers `prior` names, the record the driver before this one left: its own
/// first, then those it had taken over, each once, without one that `is_gone`; or why it names none.
fn units_to_take_over(
    prior: Option<&DriverRecord>,
    is_gone: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let prior = prior.ok_or("the step lock held no earlier driver's record")?;
    if prior.cgroup.is_none() && prior.earlier_units.is_empty() {
        return Err("the earlier driver's record names no cgroup".to_string());
    }
    let own = (prior.cgroup.as_deref()).and_then(rigger_os::reap::unit_in);
    let earlier = prior.earlier_units.iter().map(String::as_str);
    let mut units: Vec<String> = Vec::new();
    for unit in own.into_iter().chain(earlier) {
        if !units.iter().any(|taken| taken == unit) && !is_gone(unit) {
            units.push(unit.to_string());
        }
    }
    Ok(units)
}

/// Seconds since the Unix epoch, now.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The step lock a live driver holds, keeping its record: emptied once its run is over
/// ([`KeptRecord::run_over`]) or as the driver ends, by any return or panic (this guard's drop) or by
/// an interactive interrupt (its trigger), the login entry it registered removed with it.
pub(super) struct KeptRecord {
    /// Dropped before the lock, so the trigger never outlives the file it empties.
    _interrupt: InterruptTrigger,
    lock: HeldLock,
    /// The record a driver before this one left in the lock, when it parses.
    prior: Option<DriverRecord>,
    /// The units of the dead drivers that record names, or why it names none
    /// ([`units_to_take_over`]): what this driver's cwd reaps read and its own record carries on.
    dead_units: Result<Vec<String>, String>,
    /// Whether the record is as this driver leaves it: emptied ([`KeptRecord::run_over`]), or left
    /// for `rigger release` ([`KeptRecord::leave_for_release`]).
    settled: std::cell::Cell<bool>,
    /// The login entry this driver registered ([`KeptRecord::register_at_login`]).
    at_login: std::cell::OnceCell<AtLogin>,
}

/// A login entry a driver registered: the facility it is registered with, and its key.
struct AtLogin {
    start: Box<dyn LoginStart>,
    key: String,
}

impl KeptRecord {
    /// Hold `lock`, the step lock this driver took, as the keeper of its record, and take over the
    /// units of the dead drivers the record in it names.
    pub(super) fn hold(lock: HeldLock) -> KeptRecord {
        KeptRecord::holding(lock, rigger_os::os_process::cgroup_is_gone)
    }

    /// [`KeptRecord::hold`], `is_gone` telling whether a unit no longer exists.
    fn holding(lock: HeldLock, is_gone: impl Fn(&str) -> bool) -> KeptRecord {
        let prior = lock
            .contents()
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok());
        let dead_units = units_to_take_over(prior.as_ref(), is_gone);
        rigger_os::reap::record_driver_units(dead_units.clone());
        KeptRecord {
            _interrupt: empty_on_interrupt(lock.file()),
            lock,
            prior,
            dead_units,
            settled: std::cell::Cell::new(false),
            at_login: std::cell::OnceCell::new(),
        }
    }

    /// Leave this driver's record in the lock as it ends, for `rigger release` to relaunch: its run
    /// stands on a manual hold, a stop on purpose, so the record carries no relaunch it was started
    /// by.
    pub(super) fn leave_for_release(&self) {
        let parked = self
            .lock
            .contents()
            .ok()
            .and_then(|text| serde_json::from_str::<DriverRecord>(&text).ok());
        let Some(record) = parked else {
            return;
        };
        let record = DriverRecord {
            revived_at: None,
            ..record
        };
        let written = serde_json::to_string(&record)
            .map_err(std::io::Error::other)
            .and_then(|text| self.lock.replace(&text));
        if written.is_ok() {
            self.settled.set(true);
        }
    }

    /// Empty the record and remove the login entry this driver registered, once, unless the record is
    /// left for `rigger release`: the run is over, so an answer or a check from here on finds no driver
    /// at work on it ([`driver_at_work`]), though this one holds the lock until it has ended. An entry
    /// that cannot be removed is said on stderr; the next login finds no relaunch owed and removes it
    /// ([`relaunch_at_login`]).
    pub(super) fn run_over(&self) {
        if self.settled.replace(true) {
            return;
        }
        let _ = self.lock.replace("");
        if let Some(AtLogin { start, key }) = self.at_login.get() {
            if let Err(Unavailable(why)) = start.unregister(key) {
                stderr_line(&format!(
                    "rigger run: the login entry {key} was not removed ({why}); the next login \
                     removes it"
                ));
            }
        }
    }

    /// Register this driver's relaunch with the login-start facility `start`, the user's opt-in
    /// (`--relaunch-at-login`): one entry under the project's key ([`run_key`]) that runs this
    /// binary as `run --at-login <root>`, `<root>` the project whose store is at `dir`, so a login
    /// after the machine went down mid-run relaunches the run ([`relaunch_at_login`]). The entry
    /// is removed as the record is emptied, and left beside a record left for `rigger release`.
    /// A registration the facility refuses is the launch's refusal, naming why. Once the facility
    /// takes the entry, the entries it holds whose program is gone are swept ([`sweep`]), one line
    /// on stderr for each entry the sweep names.
    pub(super) fn register_at_login(
        &self,
        start: Box<dyn LoginStart>,
        dir: &Path,
    ) -> Result<(), String> {
        let refused = |why: String| {
            format!("rigger run: {RELAUNCH_AT_LOGIN_FLAG}: no login entry was made: {why}")
        };
        let dir = dir
            .canonicalize()
            .map_err(|e| refused(format!("{}: {e}", dir.display())))?;
        let program = standing_executable();
        let (Some(root), Some(bin)) = (dir.parent().and_then(Path::to_str), program.to_str())
        else {
            return Err(refused(format!(
                "the project {} or the binary {} is not a UTF-8 path",
                dir.display(),
                program.display()
            )));
        };
        let key = run_key(root);
        let args = ["run", AT_LOGIN_FLAG, root].map(str::to_string);
        start
            .register(&key, bin, &args)
            .map_err(|Unavailable(why)| refused(why))?;
        match sweep(&*start) {
            Ok(swept) => swept
                .iter()
                .for_each(|swept| stderr_line(&format!("rigger run: {}", swept.line()))),
            Err(unlisted) => stderr_line(&format!("rigger run: {}", unlisted.line())),
        }
        let _ = self.at_login.set(AtLogin { start, key });
        Ok(())
    }

    /// Record this driver: started in `cwd` against the store at `dir` with `parsed` and `env`, driving
    /// `run`. A driver a relaunch of the same run started carries when that relaunch was made; a
    /// driver started by hand removes what an earlier relaunched driver said, so `rigger status`
    /// and `rigger watch` stop saying a relaunched driver ended once that driver is gone. A
    /// record that cannot be written is said on stderr; the run drives on, unrelaunchable.
    pub(super) fn keep(&self, parsed: &RunArgs, cwd: &Path, dir: &Path, run: &str, env: Env) {
        let started_by_hand = self
            .prior
            .as_ref()
            .and_then(|prior| prior.relaunched_at)
            .is_none();
        let revived_at = self
            .prior
            .as_ref()
            .filter(|prior| parsed.adopt.is_some() && prior.run == run)
            .and_then(|prior| prior.relaunched_at);
        let record = DriverRecord {
            dir: dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
            cwd: cwd.to_path_buf(),
            args: relaunch_args(parsed, run, env),
            bin: Some(standing_executable()),
            run: run.to_string(),
            env: env_of(env, ROOTS_ENV),
            credentials: credentials_had(env, Some(parsed)),
            relaunched_at: None,
            revived_at,
            cgroup: rigger_os::os_process::cgroup(std::process::id()),
            earlier_units: self.dead_units.clone().unwrap_or_default(),
        };
        let written = serde_json::to_string(&record)
            .map_err(std::io::Error::other)
            .and_then(|text| self.lock.replace(&text));
        if let Err(e) = written {
            stderr_line(&format!(
                "rigger run: no record of this driver was kept ({e}), so a death of it is not \
                 relaunched"
            ));
        }
        if let Err(e) = started_by_hand
            .then(|| forget_driver_output(dir))
            .transpose()
        {
            stderr_line(&format!(
                "rigger run: an earlier relaunched driver's output was not removed ({e})"
            ));
        }
    }
}

impl Drop for KeptRecord {
    /// The run is over however its driver ends ([`KeptRecord::run_over`]).
    fn drop(&mut self) {
        self.run_over();
    }
}

/// The arguments that relaunch the run `parsed` started as `run`: `run`, the spec, an explicit
/// base (the flag's or `RIGGER_BASE`'s in `env`), the event store a flag chose, the opt-in to a login
/// entry, then `--adopt <run>`. `--fresh` and `--rebase-definition` are a start's own, and
/// `--conn` may carry a credential, so none is recorded.
fn relaunch_args(parsed: &RunArgs, run: &str, env: Env) -> Vec<String> {
    let mut args = vec!["run".to_string()];
    args.extend(parsed.spec.clone());
    let env_base = env("RIGGER_BASE").and_then(|base| base.into_string().ok());
    let (base, explicit) = resolve_run_base(parsed.base.as_deref(), env_base.as_deref());
    if explicit {
        args.extend(["--base".to_string(), base]);
    }
    if let Some(store) = parsed.store {
        let kind = match store {
            StoreKind::Sqlite => "sqlite",
            StoreKind::KurrentDb => "kurrentdb",
        };
        args.extend(["--eventstore".to_string(), kind.to_string()]);
    }
    if parsed.relaunch_at_login {
        args.push(RELAUNCH_AT_LOGIN_FLAG.to_string());
    }
    args.extend(["--adopt".to_string(), run.to_string()]);
    args
}

/// How a check starts a relaunched driver: an interface, so a test records the relaunch it
/// would start.
trait Launcher {
    /// Start the binary `bin` with `args` in `cwd`, in the background, with each of `env` set to
    /// its value or, given none, removed, its stdout and stderr in the file at `output`: the
    /// started driver's pid.
    fn launch(
        &self,
        bin: &Path,
        args: &[String],
        env: &BTreeMap<String, Option<OsString>>,
        cwd: &Path,
        output: &Path,
    ) -> std::io::Result<u32>;
}

/// The host's launcher: the binary, started detached ([`rigger::detached::start`]).
struct DetachedLauncher;

impl Launcher for DetachedLauncher {
    fn launch(
        &self,
        bin: &Path,
        args: &[String],
        env: &BTreeMap<String, Option<OsString>>,
        cwd: &Path,
        output: &Path,
    ) -> std::io::Result<u32> {
        rigger::detached::start(
            bin,
            args,
            env.iter().map(|(var, value)| (var, value.as_ref())),
            cwd,
            output,
        )
    }
}

/// The recording launcher [`rigger::detached::RELAUNCH_ENV`]'s `record:<path>` selects: a launch
/// appends `relaunch <bin> <args>` to `<path>` and starts nothing, its pid `0`.
struct RecordingLauncher(PathBuf);

impl Launcher for RecordingLauncher {
    fn launch(
        &self,
        bin: &Path,
        args: &[String],
        _env: &BTreeMap<String, Option<OsString>>,
        _cwd: &Path,
        _output: &Path,
    ) -> std::io::Result<u32> {
        append_line(
            &self.0,
            &format!("relaunch {} {}", bin.display(), args.join(" ")),
        )?;
        Ok(0)
    }
}

/// The launcher [`rigger::detached::RELAUNCH_ENV`] selects: unset or empty, the host's; a
/// `record:<path>`, the recording one; any other value, an error naming it, so a mistyped knob
/// never starts a driver unasked.
fn launcher() -> Result<Box<dyn Launcher>, String> {
    let env = rigger::detached::RELAUNCH_ENV;
    let knob = std::env::var_os(env).unwrap_or_default();
    let knob = knob.to_string_lossy();
    if knob.is_empty() {
        return Ok(Box::new(DetachedLauncher));
    }
    match knob.strip_prefix("record:") {
        Some(path) => Ok(Box::new(RecordingLauncher(PathBuf::from(path)))),
        None => Err(format!("{env}={knob} names no launcher")),
    }
}

/// When an invocation checks for a dead driver ([`check_point`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckPoint {
    /// Not at all.
    Never,
    /// Before its verb, since the verb may end the process itself.
    Before,
    /// After its verb, whose effect the relaunch must see.
    After,
}

/// When the invocation `args` (the verb first) checks for a dead driver: the session start
/// (`prime`) and `status` read by a person ([`status_read_by_a_person`]) before their verb;
/// `release` and `resume-unit`, which change what a relaunch does, after it; every other verb,
/// never, so it pays nothing for the check. An answer, whether `emit` or `say` records it, makes its own
/// ([`take_answer`]).
pub(crate) fn check_point(args: &[String]) -> CheckPoint {
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("prime") => CheckPoint::Before,
        Some("status") if status_read_by_a_person(rest) => CheckPoint::Before,
        Some("release" | "resume-unit") => CheckPoint::After,
        _ => CheckPoint::Never,
    }
}

/// Whether `rigger status` run with `args`, the arguments after its verb, is read by a person:
/// neither `--line` nor `--json`, which a machine reads. Such a status checks for a dead driver
/// ([`check_point`]) and takes what a session's keeper left running ([`left_running_lines`]).
pub(crate) fn status_read_by_a_person(args: &[String]) -> bool {
    !args.iter().any(|a| a == "--line" || a == "--json")
}

/// Whether this invocation runs inside a run: any of a run's spawn (`SPAWN_ENV`), a gate's store
/// fence (`STORE_FENCE_ENV`), a gate's channel (`GATE_SOCKET_ENV`) or the clone a session was handed
/// (`CLONE_ENV`) is set. A relaunch checks nothing there, `rigger say` sends an agent's message alone and
/// gives an agent alone what it is to be told,
/// `rigger listen` neither chooses nor prints anything, `rigger correct` corrects nothing, `rigger prime` prints no count of what is owed
/// and neither reads nor prints the seat, and what a session's keeper left running is neither printed nor removed
/// ([`left_running_lines`]).
pub(crate) fn inside_a_run() -> bool {
    [
        rigger::driver::SPAWN_ENV,
        rigger::gate::STORE_FENCE_ENV,
        rigger::gate_channel::GATE_SOCKET_ENV,
        runscope::stamp::CLONE_ENV,
    ]
    .iter()
    .any(|var| std::env::var_os(var).is_some())
}

/// The lines session keepers that could not tell their driver left in `rigger_dir`'s
/// [`KEEPER_OUTPUT_FILE`] naming what their end left running, the file removed as they are read
/// ([`rigger::child_tree::take_left_running`]), and none where there is no file; where the take
/// fails, THE UNREAD LINE alone, naming the file and why. Inside a run ([`inside_a_run`]) it takes
/// nothing and answers none, so the lines wait for the operator.
pub(crate) fn left_running_lines(rigger_dir: &Path) -> Vec<String> {
    if inside_a_run() {
        return Vec::new();
    }
    let file = rigger_dir.join(KEEPER_OUTPUT_FILE);
    rigger::child_tree::take_left_running(&file).unwrap_or_else(|error| {
        vec![format!(
            "rigger: what a session's keeper left running stays in {}, which could not be read \
             and removed ({error})",
            file.display()
        )]
    })
}

/// Prints each of `left_running`, lines a taker got from [`left_running_lines`], on stdout and
/// empties it, so a taker that reaches this from more than one place prints each line once.
pub(crate) fn print_left_running(left_running: &mut Vec<String>) {
    for left in left_running.drain(..) {
        println!("{left}");
    }
}

/// THE RELAUNCH ENTRY: relaunch the run whose driver died in the project at `site`
/// ([`check_for_a_dead_driver`]), the one call the checking verbs make ([`check_point`]); `released`
/// is whether it follows the operator's `rigger release`. Silent unless it relaunched a driver or left
/// a run stopped, which it says on stderr in one line.
pub(crate) fn relaunch_a_dead_driver(site: &Site, released: bool) {
    say(check_for_a_dead_driver(site, released));
}

/// Say on stderr what a check for a dead driver came to, where there is something to say.
fn say(checked: Checked) {
    if let Some(line) = checked.line() {
        stderr_line(&line);
    }
}

/// Relaunch the run a driver left stopped under a manual hold as it ended just now, its record in the
/// step lock and its hold on the lock gone, where that hold has been released since that driver read
/// it: whoever released it found the driver still there and started nothing. The hold is read in the
/// store that driver drove, at `loc` under `selection`, never in one the environment or the
/// configuration names, and the relaunch reads it there again and drives that store. Silent where the hold may stand
/// ([`a_hold_may_stand`]).
pub(super) fn relaunch_if_released(site: &Site, loc: &StoreLocation, selection: &StoreSelection) {
    // Read before the relaunch takes the lock: a release that landed while it held the lock would
    // start nothing either, and nothing would bring the run back.
    if !a_hold_may_stand(loc, selection, handed_stamp()) {
        let drove = match selection {
            StoreSelection::Server(conn) => Some(conn.as_str()),
            StoreSelection::Sqlite => None,
        };
        let held = |_: &str| a_hold_may_stand(loc, selection, handed_stamp());
        say(check_with(site, true, &held, drove));
    }
}

/// Whether a manual hold stands on the current run in the store at `loc` under `selection`, or may: a
/// store that cannot be read does not prove the run free of one, so nothing starts it. The run is the one
/// of the clone `handed` names, or, with none, of the clone at `loc`.
fn a_hold_may_stand(
    loc: &StoreLocation,
    selection: &StoreSelection,
    handed: Option<Stamp>,
) -> bool {
    KeptStore::default()
        .over(loc, selection, handed, |store| {
            Ok(runscope::read::read_manual_hold(store, conductor::STREAM)?.is_some())
        })
        .unwrap_or(true)
}

/// AN ANSWER IS TAKEN, however it was given (spec 241): what whoever gave the answer the `DecisionMade` payload
/// `record` carries, recorded at the position `at` of `store`, is told of each piece that waited for it
/// ([`rigger::questions::told_of_answer`]), the run it frees, of the project whose store is at `dir`, brought
/// back first ([`bring_back`]). `None` for a record that answers nothing or that no piece waited for. It prints
/// nothing on stdout, which a server of `rigger mcp` answers on.
pub(crate) fn take_answer(
    store: &dyn EventStore,
    dir: &Path,
    record: &serde_json::Value,
    at: Position,
) -> Option<String> {
    let read = || rigger::questions::read_log(store, conductor::STREAM).map_err(|e| e.to_string());
    let met = rigger::questions::met_by_answer(record, at, read, || driver_at_work(dir))?;
    let back = (met.frees.as_ref())
        .map(|freed| bring_back(&Site::here(), dir, &freed.run, freed.claimed_at));
    Some(rigger::questions::told_of_answer(&met, back))
}

/// AN ANSWER BRINGS ITS RUN BACK (spec 202): bring back `run`, the current run of the project at
/// `site`, whose store is at `dir` and which is not going, as `rigger release` would, since an answer
/// left a piece of it, claimed at `claimed_at`, with no open question
/// ([`rigger::questions::met_by_answer`]). The hold the run took for its questions is released by the
/// operator, who answered, and no other hold is; then a dead driver is relaunched
/// ([`check_for_a_dead_driver`]), or a driver still at work drives on ([`relaunch_if_released`] where
/// it is ending). Its error is why nothing is started and what sets the piece going
/// ([`what_sets_going`]): the run is held for another reason, its start is refused, in the words a
/// release by hand would give, or it was stopped or had ended ([`why_it_stays`]).
fn bring_back(
    site: &Site,
    dir: &Path,
    run: &ledger::RunState,
    claimed_at: SystemTime,
) -> Result<(), String> {
    let stays = |why: String| Err(format!("{why}; {}", what_sets_going(dir, run)));
    if let Some(hold) = &run.hold {
        if !rigger::hold_probe::is_for_answers(hold) {
            let held = format!("{} ({})", hold.held_for(), hold.told());
            return stays(format!("the run is also held for {held}"));
        }
        let now = SystemTime::now();
        let by = runscope::HOLD_BY_OPERATOR;
        if let Err(e) =
            on_the_run(|_, store| Ok(runscope_store::release_answers_hold(store, by, now)?))
        {
            return stays(format!("the run's hold was not released ({e})"));
        }
    }
    match check_for_a_dead_driver(site, true) {
        started @ Checked::Started(_) => {
            say(started);
            Ok(())
        }
        Checked::Left(why) => Err(format!("its start is refused: {why}")),
        Checked::Nothing if driver_at_work(dir) => Ok(()),
        Checked::Nothing => stays(why_it_stays(dir, run, claimed_at)),
    }
}

/// Why `run`, whose store is at `dir`, stays stopped where a check found nothing to relaunch, a piece
/// of it claimed at `claimed_at`: it stopped on a defect in its spec; or its driver emptied the step lock as the run ended or a person
/// interrupted it, the last write to that file, so a claim made since was made on a run that was over.
/// One made before was cut off by that end, since a run that ends by itself with a claim open holds
/// itself and leaves its record: a person interrupted it, a start of it by hand failed, or the driver a
/// check relaunched for it did.
fn why_it_stays(dir: &Path, run: &ledger::RunState, claimed_at: SystemTime) -> String {
    if run.spec_defect_reason().is_some() {
        return "the run stopped on a defect in its spec".to_string();
    }
    if holds_a_record(dir) {
        return "no driver was started for it from here".to_string();
    }
    let emptied_at = std::fs::metadata(step_lock(dir)).and_then(|lock| lock.modified());
    if emptied_at.map_or(true, |at| claimed_at >= at) {
        return "the run had ended, or was stopped, before the claim was made".to_string();
    }
    relaunched_driver_output(dir).map_or_else(
        || "a person stopped the run, or a start of it by hand failed".to_string(),
        |output| {
            format!(
                "the driver rigger last started for it has ended, its output in {}",
                output.display()
            )
        },
    )
}

/// What sets going a piece whose answers have come (spec 202), in `run`, the current run of the project
/// whose store is at `dir`: the run itself while a driver is at work on it and no hold but its
/// questions' own stands, which that driver ends; else `rigger release` where the step lock holds a
/// record to relaunch; else a start by hand, once a hold of another cause is released. Nothing does in
/// a run that stopped on a defect in its spec: a start naming that spec begins a new run
/// ([`runscope::adopted_run`]), once the run's branch and the main checkout hold the amended text
/// alike ([`spec_difference`](super::spec_difference)).
pub(crate) fn what_sets_going(dir: &Path, run: &ledger::RunState) -> String {
    if !holds_a_record(dir) || stopped_on_a_defect(run) {
        return what_sets_going_by_hand(run);
    }
    if !held_for_more_than_answers(run) && driver_at_work(dir) {
        return "the run sets it going by itself".to_string();
    }
    "`rigger release` sets it going".to_string()
}

/// [`what_sets_going`] of `run` where the step lock holds no record of a driver, or of a run that stopped
/// on a defect in its spec whatever it holds.
fn what_sets_going_by_hand(run: &ledger::RunState) -> String {
    let start = start_by_hand(&run.spec_path);
    if stopped_on_a_defect(run) {
        return format!(
            "nothing sets this run's pieces going, and `{start}`, once the spec is amended on the \
             run's branch and in the main checkout alike, starts a new run"
        );
    }
    if held_for_more_than_answers(run) {
        return format!("`rigger release` and then `{start}` set it going");
    }
    a_start_sets_it_going(&run.spec_path)
}

/// Whether `run` stopped on a defect in the spec it names.
fn stopped_on_a_defect(run: &ledger::RunState) -> bool {
    run.spec_defect_reason().is_some() && !run.spec_path.is_empty()
}

/// Whether a hold of another cause than the run's own questions stands on `run`.
fn held_for_more_than_answers(run: &ledger::RunState) -> bool {
    (run.hold.as_ref()).is_some_and(|hold| !rigger::hold_probe::is_for_answers(hold))
}

/// The way on of `run`, the current run of the project whose store is at `dir`, where no driver is at work
/// on it (spec 322): `rigger status`, which relaunches the driver the step lock's file holds a record of,
/// else what [`what_sets_going`] says where it holds none. It reads that file and never takes the lock,
/// since a start that met it taken would be refused.
pub(crate) fn way_on(dir: &Path, run: &ledger::RunState) -> String {
    if holds_a_record(dir) {
        return STATUS_SETS_IT_GOING.to_string();
    }
    what_sets_going_by_hand(run)
}

/// What a check for a dead driver came to ([`revive`]).
enum Checked {
    /// Nothing to relaunch: no record, a driver at work, a relaunch still starting, or an invocation
    /// inside a run.
    Nothing,
    /// The dead driver was relaunched, as this says.
    Started(String),
    /// The run was left stopped, for this reason.
    Left(String),
}

impl Checked {
    /// The line to say of it, `None` when there is nothing to say.
    fn line(self) -> Option<String> {
        match self {
            Checked::Nothing => None,
            Checked::Started(what) | Checked::Left(what) => Some(format!("rigger: {what}")),
        }
    }
}

/// [`check_with`], a manual hold read in the store `site` resolves ([`manually_held`]).
fn check_for_a_dead_driver(site: &Site, released: bool) -> Checked {
    check_with(site, released, &|run| manually_held(site, run), None)
}

/// Check the project at `site` for a run whose driver died and relaunch it ([`revive`]), `released` as
/// [`relaunch_a_dead_driver`] says, `manually_held` whether a manual hold stands on a run and `drove`
/// as [`Check::drove`] says. An invocation inside a run (a spawn, a gate) or from a linked worktree checks nothing.
fn check_with(
    site: &Site,
    released: bool,
    manually_held: &dyn Fn(&str) -> bool,
    drove: Option<&str>,
) -> Checked {
    if inside_a_run() {
        return Checked::Nothing;
    }
    let Ok(root) = site.project_root() else {
        return Checked::Nothing;
    };
    let dir = root.join(RIGGER_DIR);
    let check = Check {
        now: now_secs(),
        released,
        in_main_checkout: &|| main_worktree_or_refuse(site, "").is_ok(),
        manually_held,
        moved: &|| {
            let (loc, selection) = require_store_dir_in(site, IfMoved::Leave).ok()?;
            moved_from(&loc, &selection)
        },
        env: &|var| std::env::var_os(var),
        drove,
    };
    launcher().map_or_else(Checked::Left, |launcher| {
        revive(&dir, &check, launcher.as_ref())
    })
}

/// Whether a manual hold, the operator's or the conductor's, stands on `run`, the current run of the
/// project at `site`. A store that cannot be read answers no hold: the relaunched driver reads the
/// hold again as it adopts the run and parks on such a hold it finds.
fn manually_held(site: &Site, run: &str) -> bool {
    require_store_dir_in(site, IfMoved::Leave)
        .and_then(|(loc, selection)| {
            over_the_run_store_at(&loc, &selection, |store| {
                let current = runscope::read::read_current_run_id(store, conductor::STREAM)?;
                let hold = runscope::read::read_manual_hold(store, conductor::STREAM)?;
                Ok(current.as_deref() == Some(run) && hold.is_some())
            })
        })
        .unwrap_or(false)
}

/// What one check reads beside the step lock: the time it runs at, whether it follows the
/// operator's `rigger release` or an answer that brings the run back as one would, whether it was
/// invoked from the project's main checkout, whether a manual hold stands on a run, whether the
/// project's local record moved, and its own environment.
struct Check<'a> {
    now: u64,
    released: bool,
    in_main_checkout: &'a dyn Fn() -> bool,
    manually_held: &'a dyn Fn(&str) -> bool,
    /// Where the local record of the project moved, in the words every command says it in
    /// ([`moved_from`]); `None` for one that did not.
    moved: &'a dyn Fn() -> Option<String>,
    env: Env<'a>,
    /// The connection string of the server the driver to relaunch drove, given by that driver itself
    /// as it ends: its environment may lack or contradict what its flag gave.
    drove: Option<&'a str>,
}

/// Relaunch the driver whose record the step lock under `dir` holds when no driver holds that
/// lock, as `check` reads it, through `launcher`: what it came to, with the line to say. Every
/// failure to read the lock is read as nothing to do. A check invoked from a linked worktree, and
/// a run a manual hold stands on, leave the record as it is: the hold is the run's stop. So does one
/// of a driver on a local record that moved, which would be refused as it started. A check that follows the operator's release relaunches a driver that died soon
/// after its own relaunch too, since the operator asked for it. A driver that ran on a
/// credential is relaunched only from an environment that sets it too, and is otherwise left as
/// it is, naming the command that relaunches it by hand. A record whose binary is gone is
/// cleared, naming that command.
fn revive(dir: &Path, check: &Check, launcher: &dyn Launcher) -> Checked {
    let now = check.now;
    let path = step_lock(dir);
    // An absent or empty record is the common case, answered with no lock taken and no file made.
    if !holds_a_record(dir) {
        return Checked::Nothing;
    }
    if !(check.in_main_checkout)() {
        let said = check.released.then(|| unrelaunched_release(&path));
        return said.flatten().map_or(Checked::Nothing, Checked::Left);
    }
    let Ok(Some(lock)) = HeldLock::try_take(&path) else {
        return Checked::Nothing;
    };
    let text = lock.contents().unwrap_or_default();
    if text.is_empty() {
        return Checked::Nothing;
    }
    let here = dir.canonicalize().ok();
    let record = match serde_json::from_str::<DriverRecord>(&text) {
        Ok(record) if here.as_deref() == Some(record.dir.as_path()) => record,
        _ => {
            let _ = lock.replace("");
            return Checked::Nothing;
        }
    };
    // A driver that ran on a connection it was given was on that server, whatever became of the file.
    let on_the_file = !record.credentials.contains(CONN_ENV);
    if let Some(moved) = on_the_file.then(check.moved).flatten() {
        return Checked::Left(format!(
            "no driver is alive for run {}, and rigger relaunched nothing: {moved}",
            record.run
        ));
    }
    if (check.manually_held)(&record.run) {
        return Checked::Left(format!(
            "run {} is held and no driver is alive for it; `rigger release` relaunches it",
            record.run
        ));
    }
    let since = |at: u64| Duration::from_secs(now.saturating_sub(at));
    let output = dir.join(DRIVER_OUTPUT_FILE);
    if let Some(at) = record.relaunched_at {
        if record.starting(now) {
            return Checked::Nothing;
        }
        let _ = lock.replace("");
        return Checked::Left(format!(
            "the relaunch of run {} stamped in the step lock {}s ago (rigger sends a \
             relaunch's output to {}) is past the {} s grace (GRACE) a relaunch is given to take \
             that lock, and no driver has recorded itself in it since or holds it now, so rigger \
             relaunched nothing; relaunch it by hand: {}",
            record.run,
            since(at).as_secs(),
            output.display(),
            GRACE.as_secs(),
            record.by_hand()
        ));
    }
    let backoff = record
        .revived_at
        .filter(|at| !check.released && since(*at) < BACKOFF);
    if let Some(at) = backoff {
        let _ = lock.replace("");
        return Checked::Left(format!(
            "run {} lost its driver again {}s after rigger relaunched it, within the {} s \
             bound (BACKOFF) a relaunched driver must outlive, so rigger left it stopped; find why \
             with `rigger status`, then relaunch it by hand: {}",
            record.run,
            since(at).as_secs(),
            BACKOFF.as_secs(),
            record.by_hand()
        ));
    }
    let drove = (check.drove).filter(|_| record.credentials.contains(CONN_ENV));
    let lacks = |var: &&String| !(drove.is_some() && *var == CONN_ENV);
    let had = credentials_had(check.env, None);
    if let Some(var) = record.credentials.difference(&had).find(lacks) {
        let or_else = CREDENTIALS_ENV
            .iter()
            .find(|credential| credential.var == var)
            .map_or("", |credential| credential.or_else);
        return Checked::Left(format!(
            "the driver of run {} ran on a credential this invocation's environment does \
             not have ({var} unset), so rigger relaunched nothing; relaunch it by hand from an \
             environment that sets {var}{or_else}: {}",
            record.run,
            record.by_hand()
        ));
    }
    let bin = record.bin.clone().unwrap_or_else(standing_executable);
    if !bin.is_file() {
        let _ = lock.replace("");
        return Checked::Left(format!(
            "the binary {} that drove run {} no longer exists, so rigger left the run \
             stopped; relaunch it by hand: {}",
            bin.display(),
            record.run,
            record.by_hand()
        ));
    }
    let stamped = DriverRecord {
        relaunched_at: Some(now),
        ..record.clone()
    };
    let written = serde_json::to_string(&stamped)
        .map_err(std::io::Error::other)
        .and_then(|stamp| lock.replace(&stamp));
    if written.is_err() {
        return Checked::Nothing;
    }
    // The lock is released before the launch, so the relaunched driver can take it.
    drop(lock);
    // No child inherits the agents' login token (`subprocess::command`), so the driver is handed
    // by name each credential this invocation was just checked for; no record holds a value.
    let mut env = record.env.clone();
    env.extend(env_of(
        check.env,
        CREDENTIALS_ENV.iter().map(|credential| credential.var),
    ));
    if let Some(conn) = drove {
        env.insert(CONN_ENV.to_string(), Some(conn.into()));
    }
    match launcher.launch(&bin, &record.args, &env, &record.cwd, &output) {
        Ok(pid) => Checked::Started(format!(
            "no driver was alive for this project's run {}, so rigger relaunched it in \
             the background (pid {pid}), its output in {}: {}. Follow it with `rigger status`.",
            record.run,
            output.display(),
            record.by_hand()
        )),
        Err(e) => {
            if let Ok(Some(lock)) = HeldLock::try_take(&path) {
                let _ = lock.replace("");
            }
            Checked::Left(format!(
                "no driver was alive for this project's run {}, and its relaunch failed \
                 ({e}); relaunch it by hand: {}",
                record.run,
                record.by_hand()
            ))
        }
    }
}

/// What a `rigger release` invoked from a linked worktree says of the dead driver whose record
/// the step lock at `path` holds, read without the lock since nothing here changes it: that its
/// run is released and what relaunches it, since no check from a linked worktree relaunches.
fn unrelaunched_release(path: &Path) -> Option<String> {
    let record = serde_json::from_str::<DriverRecord>(&std::fs::read_to_string(path).ok()?).ok()?;
    Some(format!(
        "run {} is released, and no driver is alive for it; this is a linked worktree, \
         so rigger relaunched nothing: `rigger status` or `rigger release` from the main \
         checkout relaunches it",
        record.run
    ))
}

/// Whether a driver is at work on the run whose store is at `rigger_dir`: the step lock holds a
/// record and cannot be taken, or its relaunch is still starting ([`a_relaunch_is_starting`]). A lock
/// with no record, or none, is of no driver at work and is not touched, so asking makes no lock file,
/// and one that cannot be read is told as none.
pub(crate) fn driver_at_work(rigger_dir: &Path) -> bool {
    holds_a_record(rigger_dir)
        && (matches!(HeldLock::try_take(&step_lock(rigger_dir)), Ok(None))
            || a_relaunch_is_starting(rigger_dir))
}

/// Whether the step lock under `rigger_dir` holds a driver's record, read without the lock: false for
/// an emptied lock and for none.
fn holds_a_record(rigger_dir: &Path) -> bool {
    std::fs::metadata(step_lock(rigger_dir)).is_ok_and(|lock| lock.len() > 0)
}

/// The file under `rigger_dir` a relaunched driver's output went to, while it holds something;
/// `None` while it is missing, empty, or its metadata cannot be read. `rigger status`
/// ([`stopped_relaunch_line`]) and `rigger watch` read a driver as ended from it only once their
/// take of the step lock has succeeded, so a driver that holds the lock is never read as ended.
pub(crate) fn relaunched_driver_output(rigger_dir: &Path) -> Option<PathBuf> {
    let output = rigger_dir.join(DRIVER_OUTPUT_FILE);
    std::fs::metadata(&output)
        .is_ok_and(|m| m.len() > 0)
        .then_some(output)
}

/// What `rigger status` says of a relaunched driver that ended before its run did
/// ([`watch::stopped_relaunch`], the line `rigger watch` raises too): the file its output went
/// to, while `run` is neither done nor under a hold no probe ends, whose own line says why its
/// driver ended, that file holds something ([`relaunched_driver_output`]), no driver holds the step
/// lock under `rigger_dir` and no relaunch is still starting ([`a_relaunch_is_starting`]); `None`
/// otherwise.
pub(crate) fn stopped_relaunch_line(rigger_dir: &Path, run: &ledger::RunState) -> Option<String> {
    let held = (run.hold.as_ref()).is_some_and(|hold| !rigger::hold_probe::is_probed(hold));
    if run.done() || held {
        return None;
    }
    let output = relaunched_driver_output(rigger_dir)?;
    let lock = HeldLock::try_take(&step_lock(rigger_dir)).ok()??;
    if a_relaunch_is_starting(rigger_dir) {
        return None;
    }
    drop(lock);
    Some(watch::stopped_relaunch(&output))
}

/// Remove the relaunched driver's output under `rigger_dir`, `rigger reset --runs`'s reap of
/// it once no driver holds the step lock and no relaunch is still starting
/// ([`a_relaunch_is_starting`]), whose driver is about to write it: whether one was removed.
pub(crate) fn forget_driver_output(rigger_dir: &Path) -> std::io::Result<bool> {
    if a_relaunch_is_starting(rigger_dir) {
        return Ok(false);
    }
    match std::fs::remove_file(rigger_dir.join(DRIVER_OUTPUT_FILE)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// THE LOGIN ENTRY'S RUN, `rigger run --at-login <root>`: relaunch the run of the project at
/// `root` whose driver died through the one relaunch entry ([`relaunch_a_dead_driver`]) while a
/// login owes it one ([`owed_at_login`]); once none is owed, before that relaunch or after it,
/// remove the project's entry from `start`. So the entry outlives only a driver the machine's end
/// killed, and every other end is reaped at the next login.
pub(super) fn relaunch_at_login(root: &str, start: &dyn LoginStart) -> Res {
    let dir = Path::new(root).join(RIGGER_DIR);
    if owed_at_login(&dir) {
        relaunch_a_dead_driver(&Site::of(Path::new(root)), false);
        if owed_at_login(&dir) {
            return Ok(());
        }
    }
    start
        .unregister(&run_key(root))
        .map_err(|Unavailable(why)| {
            format!("rigger run {AT_LOGIN_FLAG}: the login entry of {root} was not removed: {why}")
        })?;
    Ok(())
}

/// Whether a login owes the project whose store is at `dir` its relaunch: a driver holds the step
/// lock there, or none does and the lock holds the record of a driver started with
/// `--relaunch-at-login`. A store or lock that is gone, and a free lock over an emptied,
/// unreadable or unflagged record, owe nothing. A lock that cannot be taken is read as held, so a
/// failure to read it never removes the entry of a run still owed.
fn owed_at_login(dir: &Path) -> bool {
    let path = step_lock(dir);
    if !path.is_file() {
        return false;
    }
    match HeldLock::try_take(&path) {
        Ok(Some(lock)) => lock
            .contents()
            .ok()
            .and_then(|text| serde_json::from_str::<DriverRecord>(&text).ok())
            .is_some_and(|record| record.args.iter().any(|arg| arg == RELAUNCH_AT_LOGIN_FLAG)),
        Ok(None) | Err(_) => true,
    }
}

/// This binary's path as it stands, the path a relaunch of it runs: an upgrade that replaced it
/// while it runs leaves the new build there ([`rigger::detached::standing_path`]).
fn standing_executable() -> PathBuf {
    rigger::detached::standing_path(Path::new(&running_executable()))
}

#[cfg(test)]
mod tests {
    use super::super::{acquire_step_lock, Event, ExpectedRevision, Namespaced, Store};
    use super::*;

    /// A driver is at work only while the step lock holds a record and is held, or while the relaunch
    /// its record says was made is inside the grace it is given to take the lock: a lock another probe
    /// holds with no record, a dead driver's record in a free lock, a relaunch past that grace and a
    /// missing lock are of none, and asking makes no lock file.
    #[test]
    fn a_driver_is_at_work_only_while_the_lock_that_holds_its_record_is_held() {
        let relaunched = |ago: Duration| {
            let at = now_secs() - ago.as_secs();
            format!(r#"{{"dir":"/","cwd":"/","args":[],"run":"a-run","relaunched_at":{at}}}"#)
        };
        let (starting, never_started) = (relaunched(Duration::ZERO), relaunched(GRACE));
        // (what the lock file holds, `None` for no file, whether it is held, the answer)
        let rows = [
            (None, false, false),
            (Some(""), true, false),
            (Some("{}"), false, false),
            (Some("{}"), true, true),
            (Some(&*starting), false, true),
            (Some(&*never_started), false, false),
        ];
        for (record, held, at_work) in rows {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("step.lock");
            if let Some(record) = record {
                std::fs::write(&path, record).unwrap();
            }
            let lock = held.then(|| HeldLock::try_take(&path).unwrap().unwrap());
            assert_eq!(driver_at_work(dir.path()), at_work, "{record:?}, {held}");
            assert_eq!(path.exists(), record.is_some(), "{record:?}, {held}");
            drop(lock);
        }
    }

    /// The way on is `rigger status` while the step lock's file holds a driver's record, whoever holds the
    /// lock, and else what sets the run going by hand, in the same words; asking makes no lock file.
    #[test]
    fn the_way_on_is_status_where_a_record_is_left_and_a_start_by_hand_where_none_is() {
        let event = |type_: &str, body: &str| Event::new(type_, body.as_bytes().to_vec());
        let started = r#"{"run":"r","spec":"specs/x.md"}"#;
        let start = || event(runscope::TYPE_RUN_STARTED, started);
        let held = event(
            runscope::TYPE_RUN_HELD,
            r#"{"cause":"operator","by":"operator"}"#,
        );
        let defect = event(ledger::TYPE_SPEC_DEFECT, r#"{"reason":"amend it"}"#);
        let runs = [
            ("stopped", vec![start()]),
            ("held", vec![start(), held]),
            ("stopped on a spec defect", vec![start(), defect]),
        ];
        for (case, run) in runs {
            let run = ledger::project(&run).unwrap();
            // (what the lock file holds, `None` for no file, whether it is held)
            for (record, held) in [
                (None, false),
                (Some(""), false),
                (Some(""), true),
                (Some("{}"), false),
                (Some("{}"), true),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("step.lock");
                if let Some(record) = record {
                    std::fs::write(&path, record).unwrap();
                }
                let lock = held.then(|| HeldLock::try_take(&path).unwrap().unwrap());
                let expected = match record {
                    Some("{}") => STATUS_SETS_IT_GOING.to_string(),
                    _ => what_sets_going(dir.path(), &run),
                };
                let case = format!("{case}, {record:?}, {held}");
                assert_eq!(way_on(dir.path(), &run), expected, "{case}");
                assert_eq!(path.exists(), record.is_some(), "{case}");
                drop(lock);
            }
        }
    }

    /// The environment that sets `vars` and nothing else.
    fn setting<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        |var| {
            let set = vars.iter().find(|(name, _)| *name == var);
            set.map(|(_, value)| value.into())
        }
    }

    /// A launcher that keeps the environment each launch is handed and starts nothing.
    #[derive(Default)]
    struct EnvKeeper(std::cell::RefCell<Vec<BTreeMap<String, Option<OsString>>>>);

    impl Launcher for EnvKeeper {
        fn launch(
            &self,
            _bin: &Path,
            _args: &[String],
            env: &BTreeMap<String, Option<OsString>>,
            _cwd: &Path,
            _output: &Path,
        ) -> std::io::Result<u32> {
            self.0.borrow_mut().push(env.clone());
            Ok(0)
        }
    }

    /// A relaunch hands its launcher the roots variables the dead driver recorded, each set or
    /// removed as the driver had it, and a record an older driver wrote, which recorded none,
    /// hands it none, so the relaunch keeps the checker's; beside them it hands each credential
    /// as the checker has it, which no record holds and no child inherits.
    #[test]
    fn a_relaunch_hands_the_launcher_the_roots_variables_the_driver_recorded() {
        let recorded: BTreeMap<String, Option<OsString>> = [
            (
                rigger::worktree::SCRATCH_ROOT_ENV,
                Some("/the/driver's/scratch"),
            ),
            (rigger::registry::STATE_HOME_ENV, None),
        ]
        .into_iter()
        .map(|(var, value)| (var.to_string(), value.map(OsString::from)))
        .collect();
        let rows: [(&str, BTreeMap<String, Option<OsString>>); 2] = [
            ("a driver that recorded its roots variables", recorded),
            ("a driver that recorded none", BTreeMap::new()),
        ];
        for (name, env) in rows {
            let dir = tempfile::tempdir().unwrap();
            let record = DriverRecord {
                dir: dir.path().canonicalize().unwrap(),
                cwd: dir.path().to_path_buf(),
                args: vec!["run".into(), "--adopt".into(), "a-run".into()],
                bin: Some(standing_executable()),
                run: "a-run".into(),
                env: env.clone(),
                credentials: BTreeSet::new(),
                relaunched_at: None,
                revived_at: None,
                cgroup: None,
                earlier_units: Vec::new(),
            };
            std::fs::write(
                dir.path().join("step.lock"),
                serde_json::to_string(&record).unwrap(),
            )
            .unwrap();
            let check = Check {
                now: now_secs(),
                released: false,
                in_main_checkout: &|| true,
                manually_held: &|_| false,
                moved: &|| None,
                env: &setting(&[(CONN_ENV, "a connection")]),
                drove: None,
            };
            let keeper = EnvKeeper::default();
            revive(dir.path(), &check, &keeper);
            let mut handed = env;
            handed.extend([
                (CONN_ENV.to_string(), Some("a connection".into())),
                (
                    rigger::claude_auth::RIGGER_AGENT_TOKEN_VAR.to_string(),
                    None,
                ),
            ]);
            assert_eq!(keeper.0.into_inner(), vec![handed], "{name}");
        }
    }

    /// A kept record holds each of the roots variables as the driver has it, set or not.
    #[test]
    fn a_kept_record_holds_each_roots_variable_as_the_driver_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = RunArgs {
            spec: Some("specs/a.md".into()),
            base: Some("main".into()),
            ..RunArgs::default()
        };
        let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
        let set = [
            (rigger::worktree::SCRATCH_ROOT_ENV, "/a/scratch"),
            (rigger::subprocess::PATH_ENV, "/a/bin"),
        ];
        kept.keep(&parsed, dir.path(), dir.path(), "a-run", &setting(&set));
        let record: DriverRecord = serde_json::from_str(&kept.lock.contents().unwrap()).unwrap();
        let expected: BTreeMap<String, Option<OsString>> = ROOTS_ENV
            .iter()
            .map(|var| (var.to_string(), None))
            .chain(set.map(|(var, value)| (var.to_string(), Some(value.into()))))
            .collect();
        assert_eq!(record.env, expected);
    }

    /// A kept record holds the control group the driver runs in, as this process reads its own.
    #[test]
    fn a_kept_record_holds_the_cgroup_the_driver_runs_in() {
        let dir = tempfile::tempdir().unwrap();
        let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
        kept.keep(
            &RunArgs::default(),
            dir.path(),
            dir.path(),
            "a-run",
            &|_| None,
        );
        let record: DriverRecord = serde_json::from_str(&kept.lock.contents().unwrap()).unwrap();
        assert_eq!(
            record.cgroup,
            rigger_os::os_process::cgroup(std::process::id())
        );
    }

    /// The record a driver of `a-run` left in the project at `/home/dev/project`, naming `cgroup`
    /// as its own and `earlier` as the units of the drivers that died before it.
    fn left(cgroup: Option<&str>, earlier: &[&str]) -> DriverRecord {
        DriverRecord {
            dir: PathBuf::from("/home/dev/project/.rigger"),
            cwd: PathBuf::from("/home/dev/project"),
            args: vec!["run".into(), "--adopt".into(), "a-run".into()],
            bin: None,
            run: "a-run".into(),
            env: BTreeMap::new(),
            credentials: BTreeSet::new(),
            relaunched_at: None,
            revived_at: None,
            cgroup: cgroup.map(str::to_string),
            earlier_units: earlier.iter().map(|unit| unit.to_string()).collect(),
        }
    }

    /// The cgroup file of a driver in the unit [`LAST`] names.
    const LAST_FILE: &str = "0::/user@1000.service/app.slice/app-term-3.scope\n";
    /// The unit the driver that died last ran in.
    const LAST: &str = "/user@1000.service/app.slice/app-term-3.scope";
    /// The unit the driver that died before it ran in.
    const FIRST: &str = "/user@1000.service/app.slice/app-term-1.scope";

    /// A driver takes over the unit of each dead driver the record it finds names, the last one's
    /// first, each once, and none that is gone, and writes the same units in its own record; or it
    /// says why there is none: an emptied lock, a record that does not parse, or one that names no
    /// control group.
    #[test]
    fn a_driver_takes_over_the_units_the_drivers_before_it_recorded() {
        let none = || Err("the step lock held no earlier driver's record".to_string());
        let units = |units: &[&str]| Ok(units.iter().map(|unit| unit.to_string()).collect());
        let text = |record: DriverRecord| serde_json::to_string(&record).unwrap();
        let under_last = LAST_FILE.replace(".scope", ".scope/sub");
        type Row<'a> = (&'a str, String, &'a [&'a str], Result<Vec<String>, String>);
        let rows: [Row; 12] = [
            ("an emptied lock", String::new(), &[], none()),
            (
                "a record that does not parse",
                "not a record".into(),
                &[],
                none(),
            ),
            (
                "a record that names no cgroup",
                text(left(None, &[])),
                &[],
                Err("the earlier driver's record names no cgroup".to_string()),
            ),
            (
                "a record that names one",
                text(left(Some(LAST_FILE), &[])),
                &[],
                units(&[LAST]),
            ),
            (
                "a record that names its own and an earlier one",
                text(left(Some(LAST_FILE), &[FIRST])),
                &[],
                units(&[LAST, FIRST]),
            ),
            (
                "a record that names an earlier one alone",
                text(left(None, &[FIRST])),
                &[],
                units(&[FIRST]),
            ),
            (
                "a record whose own is in no unit",
                text(left(Some("0::/\n"), &[FIRST])),
                &[],
                units(&[FIRST]),
            ),
            (
                "a record that names one unit twice",
                text(left(Some(&under_last), &[FIRST, LAST, FIRST])),
                &[],
                units(&[LAST, FIRST]),
            ),
            (
                "a record whose own unit is gone",
                text(left(Some(LAST_FILE), &[FIRST])),
                &[LAST],
                units(&[FIRST]),
            ),
            (
                "a record whose earlier unit is gone",
                text(left(Some(LAST_FILE), &[FIRST])),
                &[FIRST],
                units(&[LAST]),
            ),
            (
                "a record whose unit is gone and was read in a group under it",
                text(left(Some(&under_last), &[FIRST])),
                &[LAST],
                units(&[FIRST]),
            ),
            (
                "a record whose units are all gone",
                text(left(Some(LAST_FILE), &[FIRST])),
                &[LAST, FIRST],
                units(&[]),
            ),
        ];
        for (name, text, gone, expected) in rows {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("step.lock"), text).unwrap();
            let lock = acquire_step_lock(dir.path()).unwrap();
            let kept = KeptRecord::holding(lock, |unit| gone.contains(&unit));
            kept.keep(
                &RunArgs::default(),
                dir.path(),
                dir.path(),
                "a-run",
                &|_| None,
            );
            let record: DriverRecord =
                serde_json::from_str(&kept.lock.contents().unwrap()).unwrap();
            assert_eq!(
                (&kept.dead_units, record.earlier_units),
                (&expected, expected.clone().unwrap_or_default()),
                "{name}"
            );
        }
    }

    /// The units a record names stay in it when a check stamps it to relaunch its driver, and when
    /// its driver leaves it for `rigger release`, so the driver after either takes them all over.
    #[test]
    fn a_record_stamped_or_left_for_release_keeps_the_units_it_names() {
        let named = |dir: &Path| {
            let text = std::fs::read_to_string(dir.join("step.lock")).unwrap();
            let record: DriverRecord = serde_json::from_str(&text).unwrap();
            (record.relaunched_at, record.earlier_units)
        };
        let dir = tempfile::tempdir().unwrap();
        let record = DriverRecord {
            dir: dir.path().canonicalize().unwrap(),
            bin: Some(standing_executable()),
            ..left(Some(LAST_FILE), &[FIRST])
        };
        std::fs::write(
            dir.path().join("step.lock"),
            serde_json::to_string(&record).unwrap(),
        )
        .unwrap();
        let check = Check {
            now: 1_000,
            released: false,
            in_main_checkout: &|| true,
            manually_held: &|_| false,
            moved: &|| None,
            env: &|_| None,
            drove: None,
        };
        revive(dir.path(), &check, &EnvKeeper::default());
        let stamped = named(dir.path());

        let kept = KeptRecord::holding(acquire_step_lock(dir.path()).unwrap(), |_| false);
        kept.keep(
            &RunArgs::default(),
            dir.path(),
            dir.path(),
            "a-run",
            &|_| None,
        );
        kept.leave_for_release();
        drop(kept);

        assert_eq!(
            (stamped, named(dir.path())),
            (
                (Some(1_000), vec![FIRST.to_string()]),
                (None, vec![LAST.to_string(), FIRST.to_string()])
            )
        );
    }

    /// A relaunch starts the driver on the PATH the driver that died found its tools on, not the
    /// checker's: a login manager starts what a login entry runs on its own short PATH, which
    /// finds none of the agent host, git or the project's gate tools the run was started with.
    #[test]
    fn a_relaunch_starts_the_driver_on_the_path_it_found_its_tools_on() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = RunArgs {
            adopt: Some("a-run".into()),
            ..RunArgs::default()
        };
        let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
        kept.keep(
            &parsed,
            dir.path(),
            dir.path(),
            "a-run",
            &setting(&[("PATH", "/the/tools")]),
        );
        let text = kept.lock.contents().unwrap();
        drop(kept);
        std::fs::write(dir.path().join("step.lock"), &text).unwrap();
        let check = Check {
            now: now_secs(),
            released: false,
            in_main_checkout: &|| true,
            manually_held: &|_| false,
            moved: &|| None,
            env: &setting(&[("PATH", "/the/checkers")]),
            drove: None,
        };
        let keeper = EnvKeeper::default();
        revive(dir.path(), &check, &keeper);
        let handed: Vec<Option<OsString>> = keeper
            .0
            .into_inner()
            .into_iter()
            .map(|env| env.get("PATH").cloned().flatten())
            .collect();
        assert_eq!(handed, vec![Some("/the/tools".into())], "record: {text}");
    }

    /// A driver given the store connection by `--conn` has had the store connection as surely as
    /// one given it by its variable: its record names the variable, never the value, and a check
    /// whose environment does not set the variable relaunches nothing, saying how the operator
    /// passes the connection to a relaunch by hand. A flag left empty gives no connection.
    #[test]
    fn a_driver_given_the_connection_by_its_flag_is_relaunched_only_where_the_connection_is_set() {
        let url = "kurrentdb://127.0.0.1:2113?tls=false";
        let rows = [
            ("a driver given no connection flag", None, false),
            ("a driver given the connection by its flag", Some(url), true),
            ("a driver given an empty connection flag", Some(""), false),
        ];
        for (name, conn, flagged) in rows {
            let dir = tempfile::tempdir().unwrap();
            let parsed = RunArgs {
                conn: conn.map(str::to_string),
                adopt: Some("a-run".into()),
                ..RunArgs::default()
            };
            let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
            kept.keep(&parsed, dir.path(), dir.path(), "a-run", &|_| None);
            let text = kept.lock.contents().unwrap();
            drop(kept);
            std::fs::write(dir.path().join("step.lock"), &text).unwrap();
            let record: DriverRecord = serde_json::from_str(&text).unwrap();
            let expected = BTreeSet::from_iter(flagged.then(|| CONN_ENV.to_string()));
            let check = Check {
                now: now_secs(),
                released: false,
                in_main_checkout: &|| true,
                manually_held: &|_| false,
                moved: &|| None,
                env: &|_| None,
                drove: None,
            };
            let checked = revive(dir.path(), &check, &EnvKeeper::default());
            let said = checked.line().unwrap_or_default();
            assert_eq!(
                (
                    record.credentials,
                    said.contains(&format!("({CONN_ENV} unset)")) && said.contains("`--conn`"),
                    text.contains(url) || said.contains(url),
                ),
                (expected, flagged, false),
                "{name}; record: {text}; said: {said}"
            );
        }
    }

    /// A driver that ends as its hold is released relaunches itself on the connection it drove, which
    /// its flag gave and its environment lacks or contradicts; one that recorded no connection hands
    /// on none it was not given, so its relaunch needs none either.
    #[test]
    fn an_ending_driver_relaunches_itself_on_the_connection_it_drove() {
        let url = "kurrentdb://127.0.0.1:2113?tls=false";
        let other = "kurrentdb://another";
        // (the case, the connection its environment sets, the one its flag gave, the one it drove, the one
        // its relaunch is handed)
        let rows = [
            ("given by its flag", None, Some(url), Some(url), Some(url)),
            (
                "given by its flag against its environment",
                Some(other),
                Some(url),
                Some(url),
                Some(url),
            ),
            ("read from the project's file", None, None, Some(url), None),
            (
                "given by its environment",
                Some(url),
                None,
                Some(url),
                Some(url),
            ),
            ("the embedded store", None, None, None, None),
        ];
        for (case, set, flag, drove, handed) in rows {
            let set: Vec<_> = set.into_iter().map(|conn| (CONN_ENV, conn)).collect();
            let env = setting(&set);
            let dir = tempfile::tempdir().unwrap();
            let parsed = RunArgs {
                conn: flag.map(str::to_string),
                ..RunArgs::default()
            };
            let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
            kept.keep(&parsed, dir.path(), dir.path(), "a-run", &env);
            kept.leave_for_release();
            drop(kept);
            let check = Check {
                now: now_secs(),
                released: true,
                in_main_checkout: &|| true,
                manually_held: &|_| false,
                moved: &|| None,
                env: &env,
                drove,
            };
            let keeper = EnvKeeper::default();
            revive(dir.path(), &check, &keeper);
            let conns: Vec<Option<OsString>> = (keeper.0.into_inner().into_iter())
                .map(|env| env.get(CONN_ENV).cloned().flatten())
                .collect();
            assert_eq!(conns, [handed.map(OsString::from)], "{case}");
        }
    }

    /// A driver whose local record moved (spec 217) is not relaunched, even by the operator's release,
    /// and its record is left as it is; one that ran on a connection it was given is, since that was a
    /// server's.
    #[test]
    fn a_driver_whose_local_record_moved_is_left_and_one_given_a_connection_is_relaunched() {
        let url = "kurrentdb://127.0.0.1:2113?tls=false";
        for (conn, launches) in [(None, 0), (Some(url), 1)] {
            let dir = tempfile::tempdir().unwrap();
            let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
            kept.keep(
                &RunArgs::default(),
                dir.path(),
                dir.path(),
                "a-run",
                &|_| None,
            );
            let text = kept.lock.contents().unwrap();
            drop(kept);
            let mut record: DriverRecord = serde_json::from_str(&text).unwrap();
            record.credentials = conn.map(|_| CONN_ENV.to_string()).into_iter().collect();
            let text = serde_json::to_string(&record).unwrap();
            let path = dir.path().join("step.lock");
            std::fs::write(&path, &text).unwrap();
            let check = Check {
                now: now_secs(),
                released: true,
                in_main_checkout: &|| true,
                manually_held: &|_| false,
                moved: &|| Some("it moved".into()),
                env: &|_| None,
                drove: conn,
            };
            let keeper = EnvKeeper::default();
            let said = revive(dir.path(), &check, &keeper).line();
            assert_eq!(keeper.0.borrow().len(), launches, "{conn:?}: {said:?}");
            if launches == 0 {
                let left = "rigger: no driver is alive for run a-run, and rigger relaunched \
                            nothing: it moved";
                assert_eq!(said.as_deref(), Some(left));
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            }
        }
    }

    /// A panic that unwinds the driver is a stop on purpose: the keeper's drop empties the record
    /// as the unwind passes it, so no check relaunches the run.
    #[test]
    fn a_panic_that_unwinds_the_driver_empties_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let parsed = RunArgs {
            spec: Some("specs/a.md".into()),
            base: Some("main".into()),
            ..RunArgs::default()
        };
        let unwound = std::panic::catch_unwind(|| {
            let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
            kept.keep(&parsed, dir.path(), dir.path(), "a-run", &|_| None);
            let kept_record = kept.lock.contents().unwrap();
            assert!(
                kept_record.contains("a-run"),
                "a live driver keeps its record: {kept_record:?}"
            );
            panic!("the driver panicked mid-run");
        });
        assert!(unwound.is_err(), "the driver's panic unwound it");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("step.lock")).unwrap(),
            "",
            "a panic that unwinds the driver leaves no record to relaunch"
        );
    }

    /// A driver whose run is over is at work on it no longer, though it holds the step lock until it
    /// has ended, and its end leaves the emptied lock as the run's end wrote it: the time it was
    /// emptied at is when the run ended.
    #[test]
    fn a_driver_whose_run_is_over_is_at_work_no_longer_and_its_end_writes_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("step.lock");
        let kept = KeptRecord::hold(acquire_step_lock(dir.path()).unwrap());
        kept.keep(
            &RunArgs::default(),
            dir.path(),
            dir.path(),
            "a-run",
            &|_| None,
        );
        assert!(driver_at_work(dir.path()), "premise: it drives its run");
        kept.run_over();
        assert!(!driver_at_work(dir.path()));
        assert!(
            HeldLock::try_take(&path).unwrap().is_none(),
            "the lock is held until the driver has ended"
        );
        let emptied_at = UNIX_EPOCH + Duration::from_secs(1_000_000);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(emptied_at)
            .unwrap();
        drop(kept);
        let lock = std::fs::metadata(&path).unwrap();
        assert_eq!((lock.len(), lock.modified().unwrap()), (0, emptied_at));
    }

    /// The hold a driver ended under may stand until the store that driver drove proves it gone: while it
    /// is open there, and where a hold in that log does not read or the log does not open.
    #[test]
    fn a_hold_may_stand_until_the_store_its_driver_drove_proves_it_gone() {
        use crate::test_support::{held_event, released_event, run_started};
        let held = || held_event("operator", runscope::HOLD_BY_OPERATOR);
        let released = || released_event(runscope::HOLD_BY_OPERATOR, 0);
        let unreadable = Event::new(runscope::TYPE_RUN_HELD, b"not a hold".to_vec());
        // (case, what the log holds past its run's start, `None` for no log to open, the answer)
        let rows = [
            ("held", Some(vec![held()]), true),
            ("released", Some(vec![held(), released()]), false),
            (
                "held in a record that does not read",
                Some(vec![held(), released(), unreadable]),
                true,
            ),
            ("its log does not open", None, true),
        ];
        for (case, events, stands) in rows {
            let project = tempfile::tempdir().unwrap();
            let loc = StoreLocation::at(project.path().join(RIGGER_DIR));
            if let Some(events) = events {
                std::fs::create_dir(&loc.dir).unwrap();
                let log = Store::open(&loc.file("events.db")).unwrap();
                let events = [vec![run_started("a-run", &[])], events].concat();
                Namespaced::new(&log, &loc.identity().unwrap())
                    .append(conductor::STREAM, ExpectedRevision::Any, &events)
                    .unwrap();
            }
            let answer = a_hold_may_stand(&loc, &StoreSelection::Sqlite, None);
            assert_eq!(answer, stands, "{case}");
        }
    }

    /// What a login-start facility was asked, in order, kept in memory; given a reason, it refuses
    /// every registration with it, recording nothing for it.
    #[derive(Clone, Default)]
    struct Asked {
        calls: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
        refuses: Option<&'static str>,
    }

    impl LoginStart for Asked {
        fn register(&self, key: &str, program: &str, args: &[String]) -> Result<(), Unavailable> {
            if let Some(why) = self.refuses {
                return Err(Unavailable(why.to_string()));
            }
            self.calls
                .borrow_mut()
                .push(format!("register {key} {program} {}", args.join(" ")));
            Ok(())
        }

        fn unregister(&self, key: &str) -> Result<(), Unavailable> {
            self.calls.borrow_mut().push(format!("unregister {key}"));
            Ok(())
        }

        fn entries(
            &self,
        ) -> Result<Vec<rigger::login_start::Entry>, rigger::login_start::Unlisted> {
            Ok(Vec::new())
        }
    }

    /// How a driver that took the step lock ends, for
    /// [`a_driver_removes_its_login_entry_as_its_record_is_emptied`].
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Ends {
        Returns,
        ReturnsPastItsRun,
        Panics,
        ParksForRelease,
    }

    /// A driver started with `--relaunch-at-login` registers, once it holds the step lock, one
    /// entry under its project's key ([`run_key`]) that runs this binary as `run --at-login
    /// <root>`, and removes it as its record is emptied, by a return or a panic that unwinds it; a
    /// driver parked for `rigger release` leaves the entry beside the record it leaves. A
    /// registration the facility refuses refuses the launch, naming why, and leaves nothing for
    /// the driver's end to remove.
    #[test]
    fn a_driver_removes_its_login_entry_as_its_record_is_emptied() {
        let rows = [
            ("a driver that returns", None, Ends::Returns, true),
            (
                "a driver that returns once its run was over",
                None,
                Ends::ReturnsPastItsRun,
                true,
            ),
            ("a driver a panic unwinds", None, Ends::Panics, true),
            (
                "a driver parked for release",
                None,
                Ends::ParksForRelease,
                false,
            ),
            (
                "a driver whose facility refuses",
                Some("no login session here"),
                Ends::Returns,
                false,
            ),
        ];
        for (case, refuses, ends, removed) in rows {
            let project = tempfile::tempdir().unwrap();
            let dir = project.path().join(RIGGER_DIR);
            std::fs::create_dir_all(&dir).unwrap();
            let root = project.path().canonicalize().unwrap();
            let root = root.to_str().unwrap();
            let key = run_key(root);
            let asked = Asked {
                refuses,
                ..Asked::default()
            };
            let parsed = RunArgs {
                adopt: Some("a-run".into()),
                relaunch_at_login: true,
                ..RunArgs::default()
            };
            let refused = std::cell::RefCell::new(None);
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let kept = KeptRecord::hold(acquire_step_lock(&dir).unwrap());
                if let Err(why) = kept.register_at_login(Box::new(asked.clone()), &dir) {
                    *refused.borrow_mut() = Some(why);
                    return;
                }
                kept.keep(&parsed, &dir, &dir, "a-run", &|_| None);
                match ends {
                    Ends::Returns => {}
                    Ends::ReturnsPastItsRun => kept.run_over(),
                    Ends::Panics => panic!("the driver panicked mid-run"),
                    Ends::ParksForRelease => kept.leave_for_release(),
                }
            }));
            let mut expected = Vec::new();
            if refuses.is_none() {
                expected.push(format!(
                    "register {key} {} run --at-login {root}",
                    standing_executable().display()
                ));
            }
            if removed {
                expected.push(format!("unregister {key}"));
            }
            let refused = refused.into_inner();
            assert_eq!(
                (
                    unwound.is_err(),
                    asked.calls.borrow().clone(),
                    refused
                        .as_deref()
                        .map(|why| refuses.is_some_and(|reason| why.contains(reason))),
                ),
                (ends == Ends::Panics, expected, refuses.map(|_| true)),
                "{case}; refused: {refused:?}"
            );
        }
    }

    /// A login owes a project its relaunch while the step lock holds the record of a driver
    /// started with `--relaunch-at-login`, and while a driver holds the lock at all; a store or lock
    /// that is gone, and a free lock over an emptied, unreadable or unflagged record, owe nothing.
    #[test]
    fn a_login_owes_a_relaunch_only_over_a_flagged_record_or_a_held_lock() {
        let record = |args: &[&str]| {
            serde_json::to_string(&DriverRecord {
                dir: PathBuf::from("/home/dev/project/.rigger"),
                cwd: PathBuf::from("/home/dev/project"),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                bin: None,
                run: "a-run".into(),
                env: BTreeMap::new(),
                credentials: BTreeSet::new(),
                relaunched_at: None,
                revived_at: None,
                cgroup: None,
                earlier_units: Vec::new(),
            })
            .unwrap()
        };
        let flagged = record(&["run", "--relaunch-at-login", "--adopt", "a-run"]);
        let unflagged = record(&["run", "--adopt", "a-run"]);
        let rows: [(&str, Option<&str>, bool, bool); 7] = [
            ("no store", None, false, false),
            ("an emptied record", Some(""), false, false),
            (
                "a record that does not parse",
                Some("not a record"),
                false,
                false,
            ),
            ("an unflagged record", Some(&unflagged), false, false),
            ("a flagged record", Some(&flagged), false, true),
            ("a held lock over an emptied record", Some(""), true, true),
            (
                "a held lock over an unflagged record",
                Some(&unflagged),
                true,
                true,
            ),
        ];
        for (case, text, held, owed) in rows {
            let project = tempfile::tempdir().unwrap();
            let dir = project.path().join(RIGGER_DIR);
            if let Some(text) = text {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("step.lock"), text).unwrap();
            }
            let _holder =
                held.then(|| HeldLock::try_take(&dir.join("step.lock")).unwrap().unwrap());
            assert_eq!(owed_at_login(&dir), owed, "{case}");
        }
    }
}
