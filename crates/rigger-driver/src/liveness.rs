//! Agent liveness (spec 10, unit 3): a spawn carries a `max_wall_clock` bound and its
//! worker touches a per-spawn liveness MARKER file under the scratch root on a heartbeat
//! interval. A spawn silent past its bound is an infrastructure fault - a HUNG agent that
//! stopped making progress - so it can no longer stall a wave invisibly.
//!
//! This module is the framework-free domain of that mechanism: the single marker-path
//! authority, the pure staleness decisions ([`is_stale`], [`past_bound`], [`silent_time`]),
//! and the readers of the recorded outcome ([`hung_spawns`], [`unended_spawns`]).
//!
//! A hung spawn is recorded as a no-attempt-charged liveness fault
//! ([`SpawnResult::liveness_fault`], classified infra) and re-parked by the replay driver,
//! because a hung agent PROCESS is infrastructure: charging a unit's remediation counter for
//! its agent hanging would be exactly the misclassification the infra class exists to
//! prevent. Recovery is uniform: an operator records a real result (last-write-wins) and
//! re-drives.
//!
//! ## Silent time (spec 105 LIVENESS)
//!
//! A machine that sleeps, a run an operator holds and a provider's announced retry delay all
//! leave a spawn quiet with nothing wrong with it. [`silent_time`] is the one pure reading of
//! how long a spawn has really been silent: the wall time since its last sign of life outside
//! those spans, computed from records alone. [`hold_intervals`], [`retry_delays`] and
//! [`beat_times`] read those records. The host's stream-silence stop weighs all three;
//! `rigger status --json`'s `liveness_age_s`, and the console's Agents view, which shows what it
//! does, weigh the holds alone, as [`crate::matters`] does to leave the time a run was held out of an
//! allowed time. Every other marker-age reader stays on wall-clock age: an
//! age with an open hold subtracted never reaches the bound `rigger watch` needs to see a dead
//! supervisor.

use std::time::{Duration, SystemTime};

use crate::eventstore::{Error, Event};
use crate::ledger;
use crate::progress::{ApiRetry, TYPE_API_RETRY, TYPE_SUPERVISOR_BEAT};
use crate::spawn;

/// The scratch subdirectory the per-spawn liveness markers live under, a sibling of the
/// worktrees and `agent-scratch`. Kept in ONE place so every marker reader and the
/// driver that touches the marker derive the same path.
pub const MARKER_SUBDIR: &str = "agent-live";

/// The filesystem-safe marker filename for a spawn id: an INJECTIVE byte-for-byte
/// encoding (spec 77 Design, decision `d77-injective-scratch-naming`) - every BYTE that
/// is not ASCII alphanumeric or `-` becomes `_` followed by its two-lowercase-hex-digit
/// value, and `_` itself is escaped the same way (to `_5f`), so a literal `_` never
/// appears in the output except as the first byte of a 3-byte escape. A spawn id is
/// `{unit}/{role}#{n}`, so `/` becomes `_2f` and `#` becomes `_23`. Every writer and
/// reader resolves the path through THIS function (via [`marker_path`]), so the driver that
/// touches a marker and the readers that stat it can never compute two different filenames
/// for the same spawn.
///
/// INJECTIVE BY CONSTRUCTION, not by guard: every caller of this function derives a
/// filesystem path with `<registered_root>.join(marker_filename(id))` (this module's own
/// [`marker_path`], plus [`crate::driver::replay::spawn_scratch_path`]), and several of
/// those roots are later reaped with a bare `remove_dir_all` - so two DISTINCT ids must
/// never produce the SAME encoded name (a same-level collision misattributes a reap to the
/// wrong unit's live scratch), and no id may encode to `""`, `"."`, or `".."` (a `PathBuf::join`
/// no-op or an upward walk that lets a reaper delete a sibling or an ancestor). This
/// encoding is injective: since `_` is NEVER emitted as a bare passthrough byte (it is
/// always escaped to `_5f`), a decoder scanning left to right can unambiguously tell a
/// literal allowed byte from the start of a 3-byte escape - so distinct inputs can never
/// collapse onto the same output, and since only alphanumerics and `-` ever appear bare,
/// no encoded output can ever consist entirely of `.` characters either. Three earlier
/// rounds instead tried substituting a FIXED placeholder for each degenerate shape one
/// at a time (`"_empty_"` for an empty mapped result, mapping an all-dots result's own
/// dots to `_`) - both wrong the same way: a placeholder drawn from the map's own
/// non-injective output alphabet can never be proven disjoint from a real id's own
/// mapped output (a real unit literally named `"_empty_"`, or any underscore-run,
/// collided with one of them). This encoding has no such alphabet-reuse hazard because
/// the alphabet itself makes every output unique to its input.
///
/// The ONE remaining degenerate shape - the EMPTY input, which encodes to the EMPTY
/// string (there are no bytes to escape) - still returns `None` rather than `Some("")`:
/// an empty string still makes a caller's `.join` a no-op. Every caller skips a
/// `None`, mirroring this module's own idiom for uncertainty: a spawn with NO marker is
/// left alone.
pub fn marker_filename(spawn_id: &str) -> Option<String> {
    let mut encoded = String::with_capacity(spawn_id.len());
    for byte in spawn_id.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("_{byte:02x}"));
        }
    }
    if encoded.is_empty() {
        None
    } else {
        Some(encoded)
    }
}

/// The inverse of [`marker_filename`]: the id an encoded name was produced from, or None
/// when the name is not something [`marker_filename`] could have produced - a bare byte
/// outside `[A-Za-z0-9-]`, or an `_` not followed by exactly two hex digits. The encoding is
/// injective, so a well-formed name decodes to exactly one id. The cache-home scratch-root
/// sweep ([`crate::worktree::sweep_orphan_scratch_roots`]) uses this to recover the repo
/// path a root was keyed on and ask whether that repo still exists.
pub fn decode_marker_filename(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'_' => {
                let hex = bytes.get(i + 1..i + 3)?;
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                let text = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(text, 16).ok()?);
                i += 3;
            }
            b if b.is_ascii_alphanumeric() || b == b'-' => {
                out.push(b);
                i += 1;
            }
            _ => return None,
        }
    }
    if out.is_empty() {
        return None;
    }
    String::from_utf8(out).ok()
}

/// The shared layout behind every root-scoped, per-spawn scratch path this crate
/// computes: `<root>/<subdir>/[<sanitized run_id>/]<sanitized spawn_id>` (spec 104
/// round-4 REQUIRED FIX 3). Backs [`marker_path`] below,
/// [`crate::driver::replay::spawn_scratch_path`] and
/// [`crate::driver::claude_code::stream_path`] (which appends its own `.<launch>.jsonl`
/// suffix onto the leaf this returns) - the ONE place the empty-`root` guard and the
/// run/spawn nesting rule live, so they can never again drift the way they did: an
/// earlier round hand-added the identical empty-`scratch_root` guard to two of these
/// three call sites in the SAME commit (this function's own predecessor and
/// `stream_path`) while leaving the third (`spawn_scratch_path`) silently un-fixed and
/// still building a relative path on an empty root.
///
/// Returns `None` for an empty `root` (no scratch root configured - a caller that does
/// not care, mirroring [`any_marker_fresh`]'s own empty-root degrade; without this,
/// `Path::new("").join(subdir)` would yield a RELATIVE path, scattering the caller's
/// file into its own current directory instead of no-op-ing), or when `run_id` or
/// `spawn_id` maps to the ONE remaining degenerate [`marker_filename`] shape (an empty
/// INPUT - never a non-empty one, since the injective encoding gives every non-empty
/// input its own unique, never-empty output). An empty `run_id` simply omits the run
/// subdir (every caller's established no-run convention), keeping the path stable for a
/// caller outside any one run.
pub fn scratch_subpath(
    root: &str,
    subdir: &str,
    run_id: &str,
    spawn_id: &str,
) -> Option<std::path::PathBuf> {
    if root.is_empty() {
        return None;
    }
    let dir = std::path::Path::new(root).join(subdir);
    let dir = match marker_filename(run_id) {
        Some(safe) => dir.join(safe),
        None => dir,
    };
    marker_filename(spawn_id).map(|safe| dir.join(safe))
}

/// The absolute marker path for a spawn:
/// `<scratch_root>/agent-live/<run_id>/<sanitized id>`.
///
/// The SINGLE authority for where a spawn's liveness marker lives - the driver touches it
/// and every reader stats it, both through THIS function, so a re-hardcoded root can never
/// make the two diverge. The `run_id` component gives the marker RUN IDENTITY: a re-run that
/// reuses a unit-title slug computes the same spawn id, but a DIFFERENT run gets a
/// different subdir, so no reader ever reads a prior run's leftover mtime as a bogus
/// multi-hour silence. An empty `run_id` (a caller outside a run - the pure-fold
/// tests) omits the run subdir, keeping the path stable for the no-run case.
///
/// A thin [`scratch_subpath`] call under [`MARKER_SUBDIR`] - see that function's own doc
/// for the empty-`root`/degenerate-id degrade this inherits unchanged.
pub fn marker_path(scratch_root: &str, run_id: &str, spawn_id: &str) -> Option<std::path::PathBuf> {
    scratch_subpath(scratch_root, MARKER_SUBDIR, run_id, spawn_id)
}

/// Touch `marker` (create it, or bump its mtime if it already exists): the one writer of a
/// spawn's liveness marker, which its host calls at launch, before the spawn's scratch is
/// written, and again on every line the session prints, so every reader sees the spawn live from
/// its launch. `None` (no scratch root, or a degenerate id [`marker_path`] declines) is a silent
/// no-op. Best-effort: a failed touch is a staler marker, never a reason to abort the spawn whose
/// life it proves.
pub fn touch_marker(marker: Option<&std::path::Path>) {
    let Some(marker) = marker else { return };
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::File::create(marker);
}

/// Where one run's spawns keep their liveness markers (spec 101): under the scratch root each
/// spawn's request recorded ([`spawn::META_MARKER_ROOT`]), which the driver records beside the
/// run id when it parks the spawn, else under `fallback_root` - the reader's own resolution, for
/// a request recorded before the root was carried. The ONE marker-location rule: the
/// halted-spawn checkpoint, the reset guard and every marker-age surface resolve a spawn's marker through it, so none of them finds a live worker only when its own
/// environment (`RIGGER_TMPDIR`, `XDG_CACHE_HOME`, `HOME`) happens to match the driver's.
pub struct MarkerRoots<'a> {
    recorded: std::collections::BTreeMap<String, String>,
    fallback_root: &'a str,
}

impl<'a> MarkerRoots<'a> {
    /// The marker roots the requests in `events` (one run's slice) recorded, falling back to
    /// `fallback_root` for a request that recorded none. A request whose id cannot be read
    /// propagates as an error, never as "no recorded root".
    pub fn of(events: &[Event], fallback_root: &'a str) -> Result<Self, Error> {
        Ok(MarkerRoots {
            recorded: spawn::marker_roots(events).map_err(|e| Error::Backend(e.to_string()))?,
            fallback_root,
        })
    }

    /// The absolute marker path of `spawn_id`, filed under the run `run_id`: [`marker_path`]
    /// under the root its request recorded, else under the fallback root. `None` where
    /// [`marker_path`] refuses (an empty root, a degenerate id).
    pub fn marker_path(&self, run_id: &str, spawn_id: &str) -> Option<std::path::PathBuf> {
        let root = self
            .recorded
            .get(spawn_id)
            .map_or(self.fallback_root, String::as_str);
        marker_path(root, run_id, spawn_id)
    }

    /// When `spawn_id`'s liveness marker was last touched: its mtime, or `None` when the spawn
    /// has no marker - absent, unreadable, or a path [`Self::marker_path`] refuses. The one marker
    /// read every liveness reader in this module stats through.
    fn touched_at(&self, run_id: &str, spawn_id: &str) -> Option<SystemTime> {
        let path = self.marker_path(run_id, spawn_id)?;
        std::fs::metadata(path).and_then(|m| m.modified()).ok()
    }
}

/// When each `wave` spawn's liveness marker was last touched, keyed by spawn id. Each marker is read
/// where [`MarkerRoots`] says it lives: under the root its request in `events` (the run's slice)
/// recorded, else under `scratch_root`. A spawn with no marker (absent, or a degenerate id
/// [`marker_path`] refuses) is simply missing, and so is every spawn when `events` holds a request
/// whose id cannot be read - a display read degrades, it never fails.
pub fn marker_touches(
    events: &[Event],
    scratch_root: &str,
    run_id: &str,
    wave: &[spawn::WaveItem],
) -> std::collections::BTreeMap<String, SystemTime> {
    let Ok(roots) = MarkerRoots::of(events, scratch_root) else {
        return std::collections::BTreeMap::new();
    };
    wave.iter()
        .filter_map(|w| Some((w.id.clone(), roots.touched_at(run_id, &w.id)?)))
        .collect()
}

/// Each `wave` spawn's liveness-marker age in whole seconds at `now`, keyed by spawn id: its
/// [`silent_time`] since its last touch ([`marker_touches`]), outside `holds` - the ONE age read
/// behind every surface that presents agent liveness (`rigger status`, `rigger watch`, the dash, the
/// `rigger_activity` MCP tool). The surfaces do not share one reading: `rigger status` alone passes its run's
/// [`hold_intervals`], and every other surface passes an empty slice, which reads wall-clock age
/// (the console's Agents view then counts the holds out of the dash's).
pub fn marker_ages(
    events: &[Event],
    scratch_root: &str,
    run_id: &str,
    wave: &[spawn::WaveItem],
    now: SystemTime,
    holds: &[Span],
) -> std::collections::BTreeMap<String, u64> {
    marker_touches(events, scratch_root, run_id, wave)
        .into_iter()
        .map(|(id, touched)| {
            let age = silent_time(touched, now, holds, &[], None).as_secs();
            (id, age)
        })
        .collect()
}

/// A spawn [`live_spawn`] found live: its id, how long ago its marker was last touched, and the
/// wall-clock bound that age was judged against ([`Duration::ZERO`] for an unbounded spawn, which
/// [`is_stale`] never calls stale).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSpawn {
    pub id: String,
    pub silent_for: Duration,
    pub bound: Duration,
}

/// THE rule for whether a requested spawn is LIVE (spec 101, ruling adj-u101gl-live-spawn-rule),
/// spelled here once for every liveness reader ([`live_spawns`], [`spawn_is_halted`]): the spawn
/// has not ended ([`spawn::ended_by`]) - its latest result is absent or is a liveness
/// fault - and its
/// liveness marker is not stale at `now` against the spawn's OWN `max_wall_clock` ([`is_stale`]).
/// A spawn with no marker is not live: nothing proves a worker ever started it. An unbounded
/// spawn's marker never goes stale. A real result ends
/// the spawn whatever its marker says.
///
/// The marker is read first, so the results are scanned only for a spawn whose marker is inside
/// its bound - the one case they can change the verdict of.
fn live_spawn(
    events: &[Event],
    roots: &MarkerRoots,
    run_id: &str,
    req: &spawn::SpawnRequest,
    now: SystemTime,
) -> Result<Option<LiveSpawn>, Error> {
    let Some(touched) = roots.touched_at(run_id, &req.id) else {
        return Ok(None);
    };
    let bound = Duration::from_secs(req.max_wall_clock.unwrap_or(0));
    if is_stale(now, touched, bound) {
        return Ok(None);
    }
    let ended = spawn::ended_by(events, &req.id).map_err(|e| Error::Backend(e.to_string()))?;
    if ended.is_some() {
        return Ok(None);
    }
    Ok(Some(LiveSpawn {
        id: req.id.clone(),
        silent_for: now.duration_since(touched).unwrap_or(Duration::ZERO),
        bound,
    }))
}

/// Every spawn requested in `events` - the caller passes one run's slice, and `run_id` names the
/// run its markers are filed under - that is [`live_spawn`] at `now`, in id order, each marker
/// read where [`MarkerRoots`] says it lives (`scratch_root` only for a request that recorded no
/// root). A malformed request, or a malformed result wherever a marker inside its bound needs it
/// read, propagates as an error, never as "nothing is live".
pub fn live_spawns(
    events: &[Event],
    scratch_root: &str,
    run_id: &str,
    now: SystemTime,
) -> Result<Vec<LiveSpawn>, Error> {
    let requested = spawn::recorded(events).map_err(|e| Error::Backend(e.to_string()))?;
    let roots = MarkerRoots::of(events, scratch_root)?;
    let mut live = Vec::new();
    for req in requested.values() {
        live.extend(live_spawn(events, &roots, run_id, req, now)?);
    }
    Ok(live)
}

/// Whether ANY per-spawn liveness marker under `scratch_root` - any run, any spawn - has been
/// touched more recently than `max_age` ago (spec 62, criterion 5: the machine-level
/// singleton's self-reap watcher must see agent liveness, not just the instance registry).
///
/// The watcher has no run id or wave to check ONE spawn's marker against - the registry it
/// already polls deliberately captures no per-run inputs (spec 50 retargets the reap trigger
/// at the machine-global registry, not one project's run) - so this generalizes
/// [`marker_path`]'s exact per-spawn lookup into "is anything alive at all" over the SAME
/// [`MARKER_SUBDIR`] convention every other liveness reader walks (`rigger status`,
/// the dash's per-spawn ages): reusing the ONE marker mechanism rather than standing up a
/// second, divergent liveness check. An empty `scratch_root` (no repo, mirroring every other
/// caller's repo-less degrade), an absent marker directory (no agent has ever run here), or
/// any unreadable entry along the way all read as "no live agent" - never an error - the same
/// conservative default every reader applies to a spawn with no marker at all.
pub fn any_marker_fresh(scratch_root: &str, now: SystemTime, max_age: Duration) -> bool {
    if scratch_root.is_empty() {
        return false;
    }
    let root = std::path::Path::new(scratch_root).join(MARKER_SUBDIR);
    any_fresh_file_under(&root, now, max_age)
}

/// The recursive freshness walk behind [`any_marker_fresh`]: true iff any REGULAR file under
/// `dir` (searched depth-first, following one level of run-id subdirectory the way
/// [`marker_path`] nests a spawn's marker below `MARKER_SUBDIR`) has an mtime within
/// `max_age` of `now`. A directory that cannot be listed, or a file whose mtime cannot be
/// read, is skipped rather than failing the whole scan - matching this module's established
/// "absent/unreadable degrades to no signal" idiom.
fn any_fresh_file_under(dir: &std::path::Path, now: SystemTime, max_age: Duration) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if any_fresh_file_under(&entry.path(), now, max_age) {
                return true;
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Ok(mtime) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if !is_stale(now, mtime, max_age) {
            return true;
        }
    }
    false
}

/// Whether a spawn last seen alive at `last_seen` is STALE at `now` given its wall-clock
/// bound: `now - last_seen > max_wall_clock`, on wall clock with nothing subtracted. A
/// `last_seen` in the future (clock skew) is never stale. A zero `max_wall_clock` means "no
/// bound" and is never stale.
pub fn is_stale(now: SystemTime, last_seen: SystemTime, max_wall_clock: Duration) -> bool {
    past_bound(
        now.duration_since(last_seen).unwrap_or_default(),
        max_wall_clock,
    )
}

/// Whether a silence is past a spawn's `max_wall_clock`: strictly above it, and never above a
/// zero bound, which means "no bound". The driver's one spelling of that rule, for the wall-clock
/// [`is_stale`] and for every reading of [`silent_time`]; an obligation's age is judged by the
/// same rule through `obligations::overdue` over `obligations::bound`, and this module's test
/// table holds the two to one answer.
pub fn past_bound(silent: Duration, bound: Duration) -> bool {
    !bound.is_zero() && silent > bound
}

/// The longest gap between two consecutive `SupervisorBeat`s that still counts as supervised
/// (spec 105 LIVENESS), the one home of the 90 s: a beat lands every 30 s, so a longer gap, or a
/// longer open span since the latest beat, is a stretch no supervisor watched and [`silent_time`]
/// never counts it.
pub const SUPERVISED_BEAT_GAP: Duration = Duration::from_secs(90);

/// A span of wall time [`silent_time`] may leave out: a hold or an announced retry delay. A span
/// whose `end` is not after its `start`, as a clock set backwards can record, leaves out nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: SystemTime,
    pub end: SystemTime,
}

/// A run's holds as spans, in log order, from one run's slice of the run stream (THE EVENTS):
/// each hold [`ledger::holds`] walks, from the valid time of its first `RunHeld` to that of the
/// `RunReleased` that ended it, or to `now` while it is open. That walk is the one the probe's
/// delay and the hold attention read, so liveness spells no rule of its own for when a hold
/// starts or ends. No hold body is decoded here: a hold whose `RunHeld` does not decode still
/// spans its time.
pub fn hold_intervals(run_events: &[Event], now: SystemTime) -> Vec<Span> {
    ledger::holds(run_events)
        .into_iter()
        .map(|hold| Span {
            start: hold.since,
            end: hold.release.map_or(now, |release| release.at),
        })
        .collect()
}

/// The retry delays `spawn` announced, as spans from each `ApiRetry`'s record for the delay it
/// carried, in log order, from a run's progress stream. Another spawn's delay is none of them:
/// one session announcing a wait says nothing about this one. A record that cannot be read, or
/// whose delay runs past what a time can hold, announces nothing.
pub fn retry_delays(progress_events: &[Event], spawn: &str) -> Vec<Span> {
    records_of(progress_events, TYPE_API_RETRY)
        .filter_map(|event| {
            let retry: ApiRetry = serde_json::from_slice(&event.data).ok()?;
            let start = event.recorded_at;
            let end = start.checked_add(Duration::from_millis(retry.delay_ms))?;
            (retry.spawn == spawn).then_some(Span { start, end })
        })
        .collect()
}

/// When each `SupervisorBeat` of a run's progress stream landed, in log order: a beat carries
/// nothing but its record's stamp.
pub fn beat_times(progress_events: &[Event]) -> Vec<SystemTime> {
    records_of(progress_events, TYPE_SUPERVISOR_BEAT)
        .map(|event| event.recorded_at)
        .collect()
}

/// The records of `type_` in a stream's `events`, in log order.
fn records_of<'a>(events: &'a [Event], type_: &'a str) -> impl Iterator<Item = &'a Event> {
    events.iter().filter(move |event| event.type_ == type_)
}

/// A spawn's SILENT TIME (spec 105 LIVENESS), the one pure reading of it, from records alone: the
/// wall time from `last_line` to `now` outside the union of `holds`, `retries` and, when `beats`
/// is given, every span no supervisor watched ([`unsupervised`]). Overlapping spans come off once
/// and a negative span clamps to zero, so a clock set backwards can neither add silence nor
/// underflow, and a `now` before `last_line` reads zero.
///
/// `beats` of `None` is a reader with no beat source, which leaves the supervisor out of it:
/// nothing but `holds` and `retries` comes off, and with both empty this is the wall-clock age.
/// `beats` of `Some` with no beats in it is a run no supervisor has adopted yet, which is
/// unsupervised for the whole window and reads zero.
pub fn silent_time(
    last_line: SystemTime,
    now: SystemTime,
    holds: &[Span],
    retries: &[Span],
    beats: Option<&[SystemTime]>,
) -> Duration {
    let mut excused: Vec<Span> = holds.iter().chain(retries).copied().collect();
    excused.extend(beats.map_or_else(Vec::new, |beats| unsupervised(last_line, now, beats)));
    excused.retain(|span| span.start < span.end);
    excused.sort_by_key(|span| span.start);
    let mut silent = Duration::ZERO;
    let mut cursor = last_line;
    for span in excused {
        silent += span
            .start
            .min(now)
            .duration_since(cursor)
            .unwrap_or_default();
        cursor = cursor.max(span.end);
    }
    silent + now.duration_since(cursor).unwrap_or_default()
}

/// The stretches from `last_line` to `now` no supervisor watched: the span before the first beat
/// of `beats`, every gap between consecutive beats past [`SUPERVISED_BEAT_GAP`], and the open span
/// since the latest beat when it is past the same bound. With no beats that is the whole window,
/// so a run recorded before beats existed turns no old gap into a fault. A pair of beats a clock
/// set backwards reordered is no gap.
fn unsupervised(last_line: SystemTime, now: SystemTime, beats: &[SystemTime]) -> Vec<Span> {
    let marks: Vec<SystemTime> = beats.iter().copied().chain([now]).collect();
    let gaps = marks.windows(2).filter(|pair| unwatched(pair[0], pair[1]));
    std::iter::once(Span {
        start: last_line,
        end: marks[0],
    })
    .chain(gaps.map(|pair| Span {
        start: pair[0],
        end: pair[1],
    }))
    .collect()
}

/// Whether no supervisor watched the stretch from the beat at `from` to `to`: it runs past
/// [`SUPERVISED_BEAT_GAP`]. A `to` a clock set backwards dates before `from` is no such stretch.
/// [`unsupervised`] reads each gap by it, `rigger status` the stretch since a run's latest beat, and
/// [`crate::matters`] both, and the stretch since a run last moved.
pub fn unwatched(from: SystemTime, to: SystemTime) -> bool {
    to.duration_since(from)
        .is_ok_and(|gap| gap > SUPERVISED_BEAT_GAP)
}

/// A hung spawn whose LATEST recorded result is a liveness fault (spec 10, unit 3) - the
/// not-yet-recovered set, surfaced so a hung agent is visible, not a silent stall. A real result recorded later supersedes the fault (last-write-wins)
/// and the spawn drops out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HungSpawn {
    pub id: String,
    pub unit: String,
    pub class: String,
}

/// Whether the named spawn is genuinely HALTED (spec 103, THE HALTED-SPAWN CHECKPOINT
/// decision) - the sole guard `run_single_stage`'s own per-window recovery commit
/// (`wip(<unit>): tree of halted spawn <id>`) checks before it captures a dirty unit
/// worktree as that commit. ALL three hold, or the caller leaves the tree and the branch
/// alone:
///
/// 1. `named_spawn_id` itself carries a recorded [`crate::spawn::TYPE_SPAWN_REQUESTED`] -
///    a spawn that was never requested has nothing to have halted.
/// 2. it has not ended ([`spawn::ended_by`]) - a liveness fault does not count (a stop on a
///    silent stream is a diagnosis of the hang, not a genuine outcome, so the
///    SAME attempt is still presumed to resume against this tree).
/// 3. no spawn belonging to the SAME `unit` (any role, any attempt, the named one included)
///    is [`live_spawn`] - the one rule every liveness reader applies. A live spawn elsewhere
///    in the unit means the dirty tree is a sibling attempt's (or a later-stage spawn's)
///    ACTIVE work, never abandoned.
///
/// Reuses [`crate::spawn::recorded`] and [`live_spawn`] (the same request authority and
/// live-spawn rule the reset guard's [`live_spawns`] reads) rather than standing up a second,
/// divergent notion of "still working".
/// Distinct from [`crate::worktree::spawn_fence`] (spec 83): that fence answers a coarser
/// question (may a worktree be RECLAIMED - "no result yet" alone keeps it, missing and
/// fresh markers indistinguishable) for a destructive removal; capturing a checkpoint
/// commit is reversible, so this predicate affords the sharper, marker-based answer spec
/// 103 asks for instead.
pub fn spawn_is_halted(
    events: &[Event],
    scratch_root: &str,
    run_id: &str,
    unit: &str,
    named_spawn_id: &str,
    now: SystemTime,
) -> Result<bool, Error> {
    let requested = spawn::recorded(events).map_err(|e| Error::Backend(e.to_string()))?;
    if !requested.contains_key(named_spawn_id) {
        return Ok(false);
    }
    let ended =
        spawn::ended_by(events, named_spawn_id).map_err(|e| Error::Backend(e.to_string()))?;
    if ended.is_some() {
        return Ok(false);
    }
    let roots = MarkerRoots::of(events, scratch_root)?;
    for req in requested.values().filter(|req| req.unit == unit) {
        // A sibling with a real result has ended and is not live, whatever its marker's age
        // says: markers are never reclaimed, so marker freshness alone would let one finished
        // sibling mask the checkpoint for the rest of the unit's run (an unbounded sibling's
        // marker never goes stale) or until its own bound runs out.
        if live_spawn(events, &roots, run_id, req, now)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Every spawn whose LATEST recorded result is a liveness fault (spec 10, unit 3): the
/// hung, not-yet-recovered spawns, surfaced until they recover so a stall is never silent.
/// A real result recorded later has a
/// larger position and supersedes the fault, so a recovered spawn drops out. Ordered by id.
pub fn hung_spawns(events: &[Event]) -> Result<Vec<HungSpawn>, Error> {
    let requested = spawn::recorded(events).map_err(|e| Error::Backend(e.to_string()))?;
    let mut hung = Vec::new();
    for (id, req) in &requested {
        if let Some(res) =
            spawn::result_of(events, id).map_err(|e| Error::Backend(e.to_string()))?
        {
            if res.is_liveness_fault() {
                hung.push(HungSpawn {
                    id: id.clone(),
                    unit: req.unit.clone(),
                    class: res.meta_str(crate::spawn::META_LIVENESS_CLASS),
                });
            }
        }
    }
    Ok(hung)
}

/// The spawns of a run that have not ENDED ([`spawn::ended_by`]): the PENDING frontier - every
/// recorded request with no result yet, the wave a relaunched driver resumes - and the HUNG spawns
/// ([`hung_spawns`]), answered only by a liveness fault, which the replay driver re-parks. THE one authority for "a spawn of the run may still advance": the run
/// teardown reclaims nothing and `reset --runs` closes no landed unit while either set is
/// non-empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnendedSpawns {
    /// The ids of the spawns with no recorded result, ordered by id.
    pub pending: Vec<String>,
    /// The spawns whose latest result is a liveness fault, ordered by id.
    pub hung: Vec<HungSpawn>,
}

impl UnendedSpawns {
    /// True when every recorded spawn has ended on a real result.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty() && self.hung.is_empty()
    }
}

/// The [`UnendedSpawns`] of `events`. Every recorded result is decoded, so an undecodable one
/// fails rather than reading as "nothing awaits".
pub fn unended_spawns(events: &[Event]) -> Result<UnendedSpawns, Error> {
    let frontier = spawn::step_result(events).map_err(|e| Error::Backend(e.to_string()))?;
    Ok(UnendedSpawns {
        pending: frontier.wave.into_iter().map(|item| item.id).collect(),
        hung: hung_spawns(events)?,
    })
}

/// The reason a non-empty set of hung spawns keeps work open (spec 10, unit 3), naming each
/// hung spawn and the recovery, so a hung agent is reported VISIBLY rather than silently.
pub fn halt_reason(hung: &[HungSpawn]) -> String {
    let names = hung
        .iter()
        .map(|h| format!("{} (unit {}, classified {})", h.id, h.unit, h.class))
        .collect::<Vec<_>>()
        .join("; ");
    format!(
        "liveness: {} spawn(s) hung past their max_wall_clock and were classified as \
         infrastructure faults (no remediation attempt charged): {names}. Re-drive each once \
         its agent/driver is healthy by recording a real result (`rigger result <id> ...`, \
         last-write-wins supersedes the liveness fault).",
        hung.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::{SupervisorBeat, TYPE_SUPERVISOR_BEAT};
    use crate::run::{RunHeld, RunReleased, TYPE_RUN_HELD, TYPE_RUN_RELEASED};
    use crate::spawn::SpawnResult;
    use crate::spawn_store;
    use crate::test_support::at;
    use crate::test_support::run_log;

    #[test]
    fn decode_marker_filename_inverts_the_encoding_and_refuses_a_name_the_encoder_never_makes() {
        for id in [
            "a b:c/d#e.f-g_h",
            "/home/x/.cache/rigger/test-tmp/.tmpAb12/repo",
            "..",
            "unit-3/implementer#1",
            "\u{fc}n\u{ef}code/\u{3c0}",
        ] {
            let encoded = marker_filename(id).expect("non-empty ids always encode");
            assert_eq!(
                decode_marker_filename(&encoded).as_deref(),
                Some(id),
                "round trip through {encoded}"
            );
        }
        // A bare disallowed byte, a truncated or non-hex escape, a sign the integer parser
        // would otherwise accept, and the empty name are all refused rather than guessed at.
        for bad in ["", "_", "_2", "_zz", "a/b", "a.b", "_+2", "a_2fb_", "a_2Gb"] {
            assert_eq!(
                decode_marker_filename(bad),
                None,
                "{bad:?} is not an encoded id"
            );
        }
    }

    /// `marker_filename` encodes each `(spawn_id, filename)` of `cases` to exactly that name.
    fn assert_marker_filenames(cases: &[(&str, &str)]) {
        for (id, name) in cases {
            assert_eq!(marker_filename(id), Some(name.to_string()), "{id}");
        }
    }

    crate::test_cases! {
        /// Spec 77 Design, decision `d77-injective-scratch-naming`: `/` and `#` (the
        /// spawn-id-structure characters) each become a 3-byte `_XX` escape. Every byte outside
        /// [A-Za-z0-9-] escapes - space, colon, `/`, `#`, `.`, and `_` itself (`_` -> `_5f`,
        /// never left bare) - while `-` and alphanumerics survive.
        marker_filename_hex_escapes_every_byte_outside_alphanumeric_and_hyphen:
            assert_marker_filenames(&[
                (
                    "unit-3-spawns-a-wall-clock/implementer#1",
                    "unit-3-spawns-a-wall-clock_2fimplementer_231",
                ),
                ("a b:c/d#e.f-g_h", "a_20b_3ac_2fd_23e_2ef-g_5fh"),
            ]);
        /// `cmd_result`'s positional spawn id is otherwise unvalidated (only checked non-empty).
        /// Under the PRIOR char-by-char map (rounds 1-6), `.` passed through unescaped, so a
        /// spawn id of literally ".." resolved, unchanged, to a traversal component:
        /// `<registered_root>.join("..")` walked UP to the root's parent, and
        /// `reap_then_remove_dir`'s bare `remove_dir_all` deleted everything beside it. The
        /// injective encoding (`d77-injective-scratch-naming`) escapes `.` like any other
        /// disallowed byte (`_2e`), so no encoded output can ever contain a literal `.`
        /// character at all - a dotted input is just an ordinary, uniquely-encoded id now, never
        /// a traversal shape.
        marker_filename_hex_escapes_dots_so_no_encoded_result_can_ever_be_a_path_traversal_component:
            assert_marker_filenames(&[
                ("..", "_2e_2e"),
                (".", "_2e"),
                ("...", "_2e_2e_2e"),
                ("a.b", "a_2eb"),
                ("u/implementer#0.retry", "u_2fimplementer_230_2eretry"),
            ]);
    }

    #[test]
    fn marker_filename_is_none_only_for_a_truly_empty_input_so_a_join_can_never_be_a_no_op() {
        // The ONE degenerate shape the injective encoding does not close structurally: an
        // EMPTY input encodes to the EMPTY string (there are no bytes to escape), and
        // `<registered_root>.join("")` is a documented `PathBuf::join` no-op that collapses
        // the derived path to the registered root itself - letting a reaper delete every
        // sibling leaf alongside it. A spawn id of `""` cannot reach here through
        // `cmd_result` (it already requires non-empty), but an empty run id or unit id
        // derived from one can. `None` (skip entirely) is the
        // answer here - never a fixed placeholder (rounds 3 and 5 each tried exactly that
        // for this and the all-dots shape, and round 6 proved a placeholder drawn from the
        // map's own output alphabet can collide with a real id; see
        // `marker_filename_is_injective_so_two_ids_that_collided_under_a_prior_placeholder_scheme_no_longer_do`).
        assert_eq!(marker_filename(""), None);
    }

    #[test]
    fn marker_filename_hex_escapes_a_literal_underscore_so_a_real_underscore_run_unit_never_collides(
    ) {
        // Round-6 REQUIRED FIX regression: a real unit literally named an underscore-run of
        // ANY length collided with rounds 3 and 5's fixed placeholders under the OLD scheme,
        // which passed `_` through unescaped. The injective encoding escapes `_` itself too
        // (to `_5f`, always 3 bytes, never bare) - so a real underscore-run id now encodes
        // to its own unique filename, and an unrelated all-dots id of the IDENTICAL length
        // (the exact round-6 collision shape: `.` escapes to `_2e`, not `_5f`) can never
        // produce the same encoded output.
        assert_eq!(marker_filename("_"), Some("_5f".to_string()));
        assert_eq!(marker_filename("__"), Some("_5f_5f".to_string()));
        assert_eq!(marker_filename("___"), Some("_5f_5f_5f".to_string()));
        for len in [1usize, 3, 7, 12] {
            let underscores = "_".repeat(len);
            let dots = ".".repeat(len);
            assert_ne!(
                marker_filename(&underscores),
                marker_filename(&dots),
                "an underscore-run and an all-dots id of the same length ({len}) must never \
                 encode to the same filename"
            );
        }
    }

    #[test]
    fn marker_filename_is_injective_so_two_ids_that_collided_under_a_prior_placeholder_scheme_no_longer_do(
    ) {
        // Rounds 3 and 5 each substituted a FIXED placeholder for one degenerate shape
        // (`"_empty_"` for an empty mapped result; an all-dots result's own dots mapped to
        // `_` for the all-dots shape) - each collided with an unrelated, perfectly ordinary
        // id that happened to equal the placeholder textually (`adv-u77c2r5-empty-sentinel-
        // collides-with-a-literal-unit-id`, `adj-u77c2r6-alldots-vs-underscore-collision-
        // extends-empty-sentinel-gap`). The injective hex encoding (`d77-injective-scratch-
        // naming`) makes every one of these pairs distinguishable now, by construction: `_`
        // is never emitted bare, so distinct inputs can never collapse onto the same output.
        assert_ne!(marker_filename(""), marker_filename("_empty_"));
        assert_ne!(marker_filename("..."), marker_filename("___"));
        assert_ne!(marker_filename(".."), marker_filename("__"));
        assert_ne!(marker_filename("."), marker_filename("_"));
    }

    #[test]
    fn marker_path_is_scratch_root_joined_with_the_run_subdir_and_filename() {
        // With a run id: `<scratch>/agent-live/<run>/<sanitized id>` - the run subdir gives
        // the marker RUN IDENTITY, so a slug-colliding re-run never reads a prior mtime.
        let p = marker_path("/scratch", "run-7", "u/implementer#0");
        assert_eq!(
            p,
            Some(std::path::PathBuf::from(
                "/scratch/agent-live/run-7/u_2fimplementer_230"
            ))
        );
        // An empty run id (a caller outside a run) omits the run subdir - the no-run path.
        let p = marker_path("/scratch", "", "u/implementer#0");
        assert_eq!(
            p,
            Some(std::path::PathBuf::from(
                "/scratch/agent-live/u_2fimplementer_230"
            ))
        );
        // A run id carrying id-structure characters is encoded like a spawn id.
        let p = marker_path("/scratch", "run/7#a", "u/implementer#0");
        assert_eq!(
            p,
            Some(std::path::PathBuf::from(
                "/scratch/agent-live/run_2f7_23a/u_2fimplementer_230"
            ))
        );
    }

    #[test]
    fn marker_path_hex_escapes_a_dotdot_run_or_spawn_id_so_it_can_never_walk_upward() {
        // A `..` run id or spawn id (reachable via the otherwise-unvalidated `rigger
        // result`/courier CLI ids this function's callers key on) must never make
        // `<scratch>.join(marker_filename(id))` resolve to the PARENT of `<scratch>`. The
        // injective encoding closes this structurally rather than by falling back to a
        // no-subdir/no-path special case: `..` encodes to `_2e_2e` - a perfectly ordinary,
        // unique, non-traversal filename - for EITHER position.
        let p = marker_path("/scratch", "..", "u/implementer#0");
        assert_eq!(
            p,
            Some(std::path::PathBuf::from(
                "/scratch/agent-live/_2e_2e/u_2fimplementer_230"
            ))
        );
        assert!(p.unwrap().starts_with("/scratch/agent-live"));
        let p = marker_path("/scratch", "run-7", "..");
        assert_eq!(
            p,
            Some(std::path::PathBuf::from("/scratch/agent-live/run-7/_2e_2e"))
        );
        assert!(p.unwrap().starts_with("/scratch/agent-live/run-7"));
    }

    #[test]
    fn marker_path_is_none_rather_than_collapsing_to_its_registered_root_for_an_empty_spawn_id() {
        // Round-4 sibling of the dotdot regression above: an EMPTY spawn id (reachable via
        // `reclaim_spawn_scratch`'s own `unit = spawn_id.split('/').next()` extraction for a
        // leading-slash spawn id) must not make `<scratch>.join(marker_filename(id))` a no-op
        // that resolves to `<scratch>` itself - which would let a reaper delete every sibling
        // leaf under it, not just the reporting one's. `None` (skip entirely) is the ONE
        // degenerate shape the injective encoding does not close structurally (an empty
        // input encodes to the empty string), so it is still handled explicitly here.
        let p = marker_path("/scratch", "run-7", "");
        assert_eq!(p, None);
    }

    #[test]
    fn marker_path_is_none_rather_than_relative_for_an_empty_scratch_root() {
        // Spec 104 round-4 REQUIRED FIX 3 regression: an empty `scratch_root` must no-op
        // rather than let `Path::new("").join(MARKER_SUBDIR)` collapse to a RELATIVE
        // path (`"agent-live/..."`) that would scatter the marker into the caller's own
        // current directory. Pinned directly at this call site, not only through
        // `scratch_subpath`'s own test below, since this is the function every other
        // caller in the crate actually calls.
        assert_eq!(marker_path("", "run-7", "u/implementer#0"), None);
    }

    #[test]
    fn scratch_subpath_is_none_for_an_empty_root_regardless_of_subdir() {
        // The ONE empty-root guard backing marker_path, spawn_scratch_path and
        // stream_path alike (spec 104 round-4 REQUIRED FIX 3) - proven once here at the
        // shared layer, rather than trusting each caller's own delegation.
        assert_eq!(
            scratch_subpath("", "agent-live", "r1", "u/implementer#0"),
            None
        );
        assert_eq!(
            scratch_subpath("", "agent-scratch", "r1", "u/implementer#0"),
            None
        );
        assert_eq!(
            scratch_subpath("", "agent-stream", "r1", "u/implementer#0"),
            None
        );
    }

    #[test]
    fn scratch_subpath_nests_under_the_given_subdir_and_run_id() {
        assert_eq!(
            scratch_subpath("/scratch", "agent-scratch", "r1", "u/implementer#0"),
            Some(std::path::PathBuf::from(
                "/scratch/agent-scratch/r1/u_2fimplementer_230"
            ))
        );
    }

    #[test]
    fn is_stale_is_elapsed_past_the_bound() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let bound = Duration::from_secs(60);
        // Last seen 61s ago: past the 60s bound -> stale.
        assert!(is_stale(now, now - Duration::from_secs(61), bound));
        // Last seen 59s ago: within the bound -> alive.
        assert!(!is_stale(now, now - Duration::from_secs(59), bound));
        // Exactly at the bound is NOT past it (strict >).
        assert!(!is_stale(now, now - Duration::from_secs(60), bound));
    }

    #[test]
    fn is_stale_never_fires_on_a_future_last_seen_or_a_zero_bound() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        // Clock skew: marker touched "in the future" - never stale, never panics.
        assert!(!is_stale(
            now,
            now + Duration::from_secs(10),
            Duration::from_secs(1)
        ));
        // A zero bound means unbounded - a spawn is never stale, however old.
        assert!(!is_stale(
            now,
            now - Duration::from_secs(99999),
            Duration::ZERO
        ));
    }

    // --- Hung-spawns tests (a synthetic stale marker, the done-when pin) ---

    use crate::eventstore::sqlite::Store;

    use crate::spawn::{self, SpawnRequest, ROLE_IMPLEMENTER};
    use crate::spawn_store::park_in_run;

    /// Park a spawn carrying a wall-clock bound, so the host's liveness rule applies to it.
    fn park_bounded(store: &Store, unit: &str, secs: u64) -> SpawnRequest {
        park_bounded_attempt(store, unit, 0, secs)
    }

    /// Like [`park_bounded`], but at an explicit attempt so a test can park two DISTINCT
    /// spawns of the same unit (same `ROLE_IMPLEMENTER`, different attempts never collide
    /// on the deterministic id, unlike two calls at attempt 0).
    fn park_bounded_attempt(store: &Store, unit: &str, attempt: u32, secs: u64) -> SpawnRequest {
        let mut req = crate::spawn::test_request(unit, unit, ROLE_IMPLEMENTER, attempt, "task");
        req.max_wall_clock = Some(secs);
        park_in_run(store, &req, "", "").unwrap();
        req
    }

    /// The run id every hung-spawns test scopes its markers under (the run-identity subdir).
    const TEST_RUN: &str = "r1";

    /// Plant a synthetic liveness marker (under the test run's subdir) touched "now" - its
    /// mtime is the wall-clock at creation. A test's `now` argument is advanced past the
    /// bound to make it stale, so no mtime manipulation is needed.
    fn plant_marker(root: &str, id: &str) {
        let path = marker_path(root, TEST_RUN, id).expect("test ids are never degenerate");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"heartbeat").unwrap();
    }

    #[test]
    fn hung_spawns_surfaces_the_fault_until_a_real_result_supersedes_it() {
        let store = Store::open(":memory:").unwrap();
        let hung = park_bounded(&store, "u", 300);

        // Record a liveness fault directly (as the host does).
        let fault = SpawnResult::liveness_fault(&hung.id, "hung", "infra");
        spawn_store::record_result(&store, &fault).unwrap();
        let surfaced = hung_spawns(&run_log(&store)).unwrap();
        assert_eq!(surfaced.len(), 1);
        assert_eq!(surfaced[0].id, hung.id);
        assert_eq!(surfaced[0].unit, "u");
        assert_eq!(surfaced[0].class, "infra");

        // A real result recorded LATER (last-write-wins) supersedes the fault - recovered.
        spawn_store::record_result(&store, &SpawnResult::ok(&hung.id, "recovered output")).unwrap();
        assert!(
            hung_spawns(&run_log(&store)).unwrap().is_empty(),
            "a real result supersedes the liveness fault; the spawn is no longer hung"
        );
    }

    /// A spawn with no result is pending and one answered only by the liveness fault is hung:
    /// neither has ended, so the run still has unended spawns until each ends on a real result.
    #[test]
    fn unended_spawns_hold_the_pending_and_the_hung_until_each_ends_on_a_real_result() {
        let store = Store::open(":memory:").unwrap();
        let pending = park_bounded(&store, "p", 300);
        let hung = park_bounded(&store, "h", 300);
        spawn_store::record_result(
            &store,
            &SpawnResult::liveness_fault(&hung.id, "hung", "infra"),
        )
        .unwrap();
        let unended = unended_spawns(&run_log(&store)).unwrap();
        assert_eq!(unended.pending, vec![pending.id.clone()]);
        assert_eq!(
            unended
                .hung
                .iter()
                .map(|h| h.id.as_str())
                .collect::<Vec<_>>(),
            vec![hung.id.as_str()]
        );
        assert!(!unended.is_empty());

        for id in [&pending.id, &hung.id] {
            spawn_store::record_result(&store, &SpawnResult::ok(id, "done")).unwrap();
        }
        assert!(
            unended_spawns(&run_log(&store)).unwrap().is_empty(),
            "every spawn ended on a real result"
        );
    }

    #[test]
    fn any_marker_fresh_is_false_for_an_empty_or_absent_scratch_root() {
        let now = SystemTime::now();
        let bound = Duration::from_secs(900);

        // No scratch root at all (a repo-less caller) - the same degrade every other reader
        // in this module gives an empty scratch root.
        assert!(!any_marker_fresh("", now, bound));

        // A real, but never-populated, scratch root - no `agent-live/` dir has ever been
        // created, so there is nothing to find.
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        assert!(!any_marker_fresh(root, now, bound));
    }

    /// A marker written just now where `marker_path` puts it - `<root>/agent-live/<run>/<spawn>`,
    /// nested under a run-id directory - reads `fresh` to `any_marker_fresh` evaluated
    /// `later_secs` from now against a `max_age_secs` bound (`why`).
    fn assert_marker_fresh(later_secs: u64, max_age_secs: u64, fresh: bool, why: &str) {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let path = marker_path(root, "run-1", "u1c1/implementer#0").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();

        let now = SystemTime::now() + Duration::from_secs(later_secs);
        assert_eq!(
            any_marker_fresh(root, now, Duration::from_secs(max_age_secs)),
            fresh,
            "{why}"
        );
    }

    crate::test_cases! {
        any_marker_fresh_finds_a_fresh_marker_nested_under_a_run_id_directory: assert_marker_fresh(
            0,
            900,
            true,
            "a just-written marker nested under a run-id directory must be found fresh",
        );
        /// `now` far enough past the marker's real (just-now) mtime that it falls outside a tiny
        /// bound - the marker exists but is stale relative to `max_age`.
        any_marker_fresh_is_false_once_every_marker_is_older_than_max_age: assert_marker_fresh(
            3600,
            1,
            false,
            "a marker older than max_age must not read as a live agent signal",
        );
    }

    #[test]
    fn any_marker_fresh_skips_unreadable_entries_without_erroring() {
        // A degenerate marker directory (no run subdir, no spawn file) is simply empty -
        // `any_marker_fresh` must degrade to false, not panic.
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        std::fs::create_dir_all(std::path::Path::new(root).join(MARKER_SUBDIR)).unwrap();
        assert!(!any_marker_fresh(
            root,
            SystemTime::now(),
            Duration::from_secs(900)
        ));
    }

    // --- spawn_is_halted tests (spec 103, THE HALTED-SPAWN CHECKPOINT) ---

    #[test]
    fn spawn_is_halted_is_false_when_the_named_spawn_was_never_requested() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let events = run_log(&store);
        // The store is empty: the named spawn has no SpawnRequested at all - nothing has
        // halted, so the checkpoint must not fire.
        assert!(!spawn_is_halted(
            &events,
            root,
            TEST_RUN,
            "u",
            &spawn::spawn_id("u", ROLE_IMPLEMENTER, 0),
            SystemTime::now(),
        )
        .unwrap());
    }

    #[test]
    fn spawn_is_halted_is_true_for_a_requested_spawn_with_no_result_and_no_live_marker() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let req = park_bounded(&store, "u", 300);
        // No marker was ever planted for this spawn - genuinely silent, the classic halt.
        let events = run_log(&store);
        assert!(
            spawn_is_halted(&events, root, TEST_RUN, "u", &req.id, SystemTime::now(),).unwrap()
        );
    }

    /// `spawn_is_halted` for unit `u`'s spawn named by `setup` - which parks the run's spawns in
    /// a fresh store and plants their markers under a fresh scratch root - evaluated
    /// `later_secs` from now.
    fn halted(setup: impl FnOnce(&Store, &str) -> String, later_secs: u64) -> bool {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let named = setup(&store, root);
        let events = run_log(&store);
        let now = SystemTime::now() + Duration::from_secs(later_secs);
        spawn_is_halted(&events, root, TEST_RUN, "u", &named, now).unwrap()
    }

    /// Park unit `u`'s spawn bounded at 300 s and plant its own live marker.
    fn parked_with_marker(store: &Store, root: &str) -> String {
        let req = park_bounded(store, "u", 300);
        plant_marker(root, &req.id);
        req.id
    }

    crate::test_cases! {
        /// Evaluated 400s later, 100s past the 300s bound: the marker is stale, so the spawn is
        /// halted.
        spawn_is_halted_is_true_once_the_named_spawns_own_marker_has_gone_stale:
            assert!(halted(parked_with_marker, 400));
        /// Evaluated only 10s later, well inside the 300s bound: still actively working.
        spawn_is_halted_is_false_when_the_named_spawns_own_marker_is_still_fresh:
            assert!(!halted(parked_with_marker, 10));
        /// A real result means the spawn ended normally - the tree's dirt (if any) belongs to
        /// whatever runs next, never a halt this spawn left behind.
        spawn_is_halted_is_false_when_the_named_spawn_already_has_a_real_result: assert!(!halted(
            |store, _| {
                let req = park_bounded(store, "u", 300);
                spawn_store::record_result(store, &SpawnResult::ok(&req.id, "done")).unwrap();
                req.id
            },
            0,
        ));
        /// The host's liveness fault is a diagnosis of the hang, not a real
        /// outcome - the same attempt is still presumed to resume against this tree.
        spawn_is_halted_is_true_when_the_named_spawns_only_result_is_its_own_liveness_fault:
            assert!(halted(
                |store, _| {
                    let req = park_bounded(store, "u", 300);
                    spawn_store::record_result(
                        store,
                        &SpawnResult::liveness_fault(&req.id, "hung", "infra"),
                    )
                    .unwrap();
                    req.id
                },
                0,
            ));
        /// The named spawn (attempt 0) is silent - no marker at all - but a later attempt spawn
        /// of the SAME unit is actively touching its own marker right now.
        spawn_is_halted_is_false_when_a_sibling_spawn_of_the_same_unit_is_still_live: assert!(
            !halted(
                |store, root| {
                    let named = park_bounded_attempt(store, "u", 0, 300);
                    let live = park_bounded_attempt(store, "u", 1, 300);
                    assert_ne!(
                        named.id, live.id,
                        "two attempts of the same unit have distinct ids"
                    );
                    plant_marker(root, &live.id);
                    named.id
                },
                10,
            ),
            "a live sibling spawn of the same unit means the tree is active work, not a halt"
        );
        /// The other unit's spawn is live, but it is not THIS unit's - must not block.
        spawn_is_halted_ignores_a_live_spawn_belonging_to_a_different_unit: assert!(halted(
            |store, root| {
                let named = park_bounded(store, "u", 300);
                let other_unit = park_bounded(store, "v", 300);
                plant_marker(root, &other_unit.id);
                named.id
            },
            10,
        ));
    }

    #[test]
    fn spawn_is_halted_is_true_when_an_unbounded_sibling_already_has_a_real_result() {
        // adv-u103c5-uphold-unbounded-sibling-empirically-confirmed: an UNBOUNDED sibling
        // (`max_wall_clock: None`) maps to `Duration::ZERO`, and `is_stale` never calls a
        // zero bound stale - so a sibling's stale marker alone can NEVER unblock the
        // checkpoint. The sibling's own RESULT must be checked (mirroring the named-spawn
        // check), or a sibling that finished long ago permanently masks every future halt
        // of this unit.
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        // The named spawn (attempt 0) is genuinely silent - no marker, no result.
        let named = park_bounded_attempt(&store, "u", 0, 300);
        // A sibling (attempt 1) was UNBOUNDED and finished normally long ago; its marker
        // was never reclaimed (markers are never reclaimed - a standing finding), so it
        // still sits on disk.
        let mut unbounded = crate::spawn::test_request("u", "u", ROLE_IMPLEMENTER, 1, "task");
        unbounded.max_wall_clock = None;
        park_in_run(&store, &unbounded, "", "").unwrap();
        plant_marker(root, &unbounded.id);
        spawn_store::record_result(&store, &SpawnResult::ok(&unbounded.id, "done long ago"))
            .unwrap();
        let events = run_log(&store);
        // Evaluated a full day later - the finished sibling's stale marker must not matter;
        // only its REAL result does.
        let now = SystemTime::now() + Duration::from_secs(86_400);
        assert!(
            spawn_is_halted(&events, root, TEST_RUN, "u", &named.id, now).unwrap(),
            "a sibling that already finished with a real result must never block the \
             checkpoint, regardless of how old or fresh its own marker is"
        );
    }

    #[test]
    fn spawn_is_halted_is_true_when_a_bounded_sibling_completed_moments_ago() {
        // The temporary-mask shape: a BOUNDED sibling whose marker is still fresh (within
        // its own wall-clock window) but which has ALREADY recorded a real result. Marker
        // freshness alone must not mask the checkpoint once the sibling's own result says
        // it is done.
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let named = park_bounded_attempt(&store, "u", 0, 300);
        let finished = park_bounded_attempt(&store, "u", 1, 300);
        plant_marker(root, &finished.id);
        spawn_store::record_result(&store, &SpawnResult::ok(&finished.id, "done")).unwrap();
        let events = run_log(&store);
        // Only 10s later - well inside the 300s bound, so the marker alone reads "fresh".
        let now = SystemTime::now() + Duration::from_secs(10);
        assert!(
            spawn_is_halted(&events, root, TEST_RUN, "u", &named.id, now).unwrap(),
            "a sibling with a real result is not live even while its marker is still fresh"
        );
    }

    // --- live_spawns tests (spec 101, THE LIVE-WRITER GUARD READS LIVENESS) ---

    /// Parks unit `unit`'s implementer spawn at attempt 0 with the wall-clock bound `bound`
    /// (`None`: unbounded) and returns its id.
    fn park(store: &Store, unit: &str, bound: Option<u64>) -> String {
        let mut req = crate::spawn::test_request(unit, unit, ROLE_IMPLEMENTER, 0, "task");
        req.max_wall_clock = bound;
        park_in_run(store, &req, "", "").unwrap();
        req.id
    }

    /// Records each of `results` on `id`, in order.
    fn answer(store: &Store, results: &[SpawnResult]) {
        for res in results {
            spawn_store::record_result(store, res).unwrap();
        }
    }

    /// The liveness fault on `id`, as the host records it.
    fn fault(id: &str) -> SpawnResult {
        SpawnResult::liveness_fault(id, "hung", "infra")
    }

    /// Plants `id`'s marker under `root` for [`TEST_RUN`] and returns when it was touched.
    fn touched(root: &str, id: &str) -> SystemTime {
        plant_marker(root, id);
        MarkerRoots::of(&[], root)
            .unwrap()
            .touched_at(TEST_RUN, id)
            .expect("the planted marker has an mtime")
    }

    /// [`live_spawns`] over the run `setup` records in a fresh store - it parks and answers the
    /// spawns and returns the ids whose workers touched a marker under a fresh scratch root -
    /// judged `later` after the earliest of those markers was touched.
    fn live_after(setup: impl FnOnce(&Store) -> Vec<String>, later: Duration) -> Vec<LiveSpawn> {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let marked = setup(&store);
        let at = marked
            .iter()
            .map(|id| touched(root, id))
            .min()
            .expect("every case marks at least one spawn");
        live_spawns(&run_log(&store), root, TEST_RUN, at + later).unwrap()
    }

    /// The ids of [`live_after`]'s live spawns, for a case that marks more than one spawn (each
    /// marker's own age then differs by the moments between the plantings).
    fn live_ids_after(setup: impl FnOnce(&Store) -> Vec<String>, later: Duration) -> Vec<String> {
        live_after(setup, later).into_iter().map(|s| s.id).collect()
    }

    /// Unit `a`'s spawn bounded at 300 s with each of `results` recorded on it, its marker
    /// touched - the run every liveness-fault case below reads.
    fn a_answered_by(
        results: &[fn(&str) -> SpawnResult],
    ) -> impl FnOnce(&Store) -> Vec<String> + '_ {
        move |store| {
            let a = park(store, "a", Some(300));
            let recorded: Vec<SpawnResult> = results.iter().map(|r| r(&a)).collect();
            answer(store, &recorded);
            vec![a]
        }
    }

    /// Unit `a`'s spawn bounded at `secs`, its marker touched.
    fn a_bounded(secs: Option<u64>) -> impl FnOnce(&Store) -> Vec<String> {
        move |store| vec![park(store, "a", secs)]
    }

    fn live(id: &str, silent_secs: u64, bound_secs: u64) -> LiveSpawn {
        LiveSpawn {
            id: id.to_string(),
            silent_for: Duration::from_secs(silent_secs),
            bound: Duration::from_secs(bound_secs),
        }
    }

    const A: &str = "a/implementer#0";

    crate::test_cases! {
        /// A marker touched inside the spawn's own bound proves it alive, named with the age the
        /// marker has and the bound that age was judged against.
        live_spawns_names_a_spawn_whose_marker_is_inside_its_bound: assert_eq!(
            live_after(a_bounded(Some(300)), Duration::from_secs(10)),
            vec![live(A, 10, 300)]
        );
        /// At exactly the bound the marker is not yet stale (stale is strictly past the bound).
        live_spawns_keeps_a_marker_aged_exactly_its_bound: assert_eq!(
            live_after(a_bounded(Some(300)), Duration::from_secs(300)),
            vec![live(A, 300, 300)]
        );
        /// One second past the bound the marker is stale: the worker is gone.
        live_spawns_drops_a_marker_one_second_past_its_bound: assert_eq!(
            live_after(a_bounded(Some(300)), Duration::from_secs(301)),
            Vec::<LiveSpawn>::new()
        );
        /// An unbounded spawn's marker never goes stale (`is_stale`'s zero-bound convention):
        /// a day-old marker still reads live, with a zero bound.
        live_spawns_never_calls_an_unbounded_spawns_marker_stale: assert_eq!(
            live_after(a_bounded(None), Duration::from_secs(86_400)),
            vec![live(A, 86_400, 0)]
        );
        /// A bound recorded as zero is the same unbounded spawn.
        live_spawns_reads_a_zero_bound_as_unbounded: assert_eq!(
            live_after(a_bounded(Some(0)), Duration::from_secs(86_400)),
            vec![live(A, 86_400, 0)]
        );
        /// Each spawn is judged against its OWN bound: at 200 s the 300 s spawn is live and the
        /// 100 s one is not.
        live_spawns_judges_each_spawn_against_its_own_bound: assert_eq!(
            live_ids_after(
                |store| vec![park(store, "short", Some(100)), park(store, "long", Some(300))],
                Duration::from_secs(200),
            ),
            vec!["long/implementer#0".to_string()]
        );
        /// Live spawns come back in id order, whatever order they were requested in.
        live_spawns_come_back_in_id_order: assert_eq!(
            live_ids_after(
                |store| vec![park(store, "b", Some(300)), park(store, "a", Some(300))],
                Duration::ZERO,
            ),
            vec![A.to_string(), "b/implementer#0".to_string()]
        );
        /// A requested spawn no worker ever touched a marker for is not live.
        live_spawns_skips_a_spawn_with_no_marker: assert_eq!(
            live_after(
                |store| {
                    park(store, "unmarked", Some(300));
                    vec![park(store, "a", Some(300))]
                },
                Duration::from_secs(10),
            ),
            vec![live(A, 10, 300)]
        );
        /// A real result ends the spawn whatever its marker says: a marker touched moments ago
        /// does not keep a spawn whose worker already answered live.
        live_spawns_drops_a_spawn_with_a_real_result_however_fresh_its_marker: assert_eq!(
            live_after(a_answered_by(&[|id| SpawnResult::ok(id, "done")]), Duration::from_secs(10)),
            Vec::<LiveSpawn>::new()
        );
        /// An error a worker or operator recorded is a real result too, and ends the spawn.
        live_spawns_drops_a_spawn_with_a_recorded_error_however_fresh_its_marker: assert_eq!(
            live_after(
                a_answered_by(&[|id| SpawnResult::failed(id, "its worker is gone")]),
                Duration::from_secs(10),
            ),
            Vec::<LiveSpawn>::new()
        );
        /// A liveness fault is not the spawn's end: a worker that resumed and touched
        /// its marker inside the bound keeps the spawn live.
        live_spawns_keeps_a_liveness_faulted_spawn_whose_marker_is_inside_its_bound: assert_eq!(
            live_after(a_answered_by(&[fault]), Duration::from_secs(10)),
            vec![live(A, 10, 300)]
        );
        /// The same fault with the marker past its bound: the worker is gone.
        live_spawns_drops_a_liveness_faulted_spawn_whose_marker_outlived_its_bound: assert_eq!(
            live_after(a_answered_by(&[fault]), Duration::from_secs(301)),
            Vec::<LiveSpawn>::new()
        );
        /// The fault, then a real result: the real result ends the spawn, however fresh the
        /// marker.
        live_spawns_drops_a_spawn_whose_real_result_followed_its_liveness_fault: assert_eq!(
            live_after(
                a_answered_by(&[fault, |id| SpawnResult::ok(id, "done")]),
                Duration::from_secs(10),
            ),
            Vec::<LiveSpawn>::new()
        );
    }

    /// A marker is read under the run it belongs to: another run's marker for the same spawn id
    /// proves nothing about this run.
    #[test]
    fn live_spawns_reads_only_the_named_runs_marker() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let a = park(&store, "a", Some(300));
        let at = touched(root, &a);
        let events = run_log(&store);
        assert_eq!(
            live_spawns(&events, root, "another-run", at).unwrap(),
            Vec::new()
        );
        assert_eq!(
            live_spawns(&events, root, TEST_RUN, at).unwrap(),
            vec![live(A, 0, 300)]
        );
    }

    /// A marker touched after `now` (clock skew) is not stale and reads as silent for zero.
    #[test]
    fn live_spawns_reads_a_future_marker_as_just_touched() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let a = park(&store, "a", Some(300));
        let at = touched(root, &a);
        assert_eq!(
            live_spawns(
                &run_log(&store),
                root,
                TEST_RUN,
                at - Duration::from_secs(60)
            )
            .unwrap(),
            vec![live(A, 0, 300)]
        );
    }

    /// A malformed request fails the read rather than reading as "nothing is live".
    #[test]
    fn live_spawns_fails_on_a_malformed_request() {
        let events = [Event::new(spawn::TYPE_SPAWN_REQUESTED, b"{}".to_vec())];
        assert!(matches!(
            live_spawns(&events, "/nonexistent", TEST_RUN, SystemTime::now()),
            Err(Error::Backend(_))
        ));
    }

    /// [`live_spawns`] over unit `a`'s spawn bounded at 300 s followed by a result that cannot be
    /// decoded, its marker touched just before the read when `marked`.
    fn live_beside_a_malformed_result(marked: bool) -> Result<Vec<LiveSpawn>, Error> {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let a = park(&store, "a", Some(300));
        let mut events = run_log(&store);
        events.push(Event::new(spawn::TYPE_SPAWN_RESULT, b"{}".to_vec()));
        if marked {
            touched(root, &a);
        }
        live_spawns(&events, root, TEST_RUN, SystemTime::now())
    }

    /// A marker inside its bound needs the spawn's results read, so a malformed result fails the
    /// read rather than reading as "nothing is live".
    #[test]
    fn live_spawns_fails_on_a_malformed_result_a_fresh_marker_needs_read() {
        assert!(matches!(
            live_beside_a_malformed_result(true),
            Err(Error::Backend(_))
        ));
    }

    /// With no marker the spawn is not live before any result is read: the marker is read first,
    /// so the same malformed result is never reached.
    #[test]
    fn live_spawns_reads_no_result_for_a_spawn_with_no_marker() {
        assert_eq!(live_beside_a_malformed_result(false).unwrap(), Vec::new());
    }

    // --- MarkerRoots: where a spawn's marker lives is log-carried (spec 101) ---

    /// Parks unit `unit`'s implementer spawn bounded at 300 s, recording `marker_root` as the
    /// scratch root its step stamps the marker under (empty records none), and returns its id.
    fn park_recording(store: &Store, unit: &str, marker_root: &str) -> String {
        let mut req = crate::spawn::test_request(unit, unit, ROLE_IMPLEMENTER, 0, "task");
        req.max_wall_clock = Some(300);
        park_in_run(store, &req, "", marker_root).unwrap();
        req.id
    }

    /// Every marker reader finds a spawn's marker under the root its request recorded, whatever
    /// root the reader itself resolved: the guard's live set, the marker-age surfaces and the
    /// halted-spawn checkpoint.
    #[test]
    fn every_marker_reader_reads_under_the_root_the_request_recorded() {
        let recorded = tempfile::tempdir().unwrap();
        let recorded_root = recorded.path().to_str().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let readers_root = elsewhere.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let a = park_recording(&store, "a", recorded_root);
        let at = touched(recorded_root, &a);
        let events = run_log(&store);

        assert_eq!(
            live_spawns(&events, readers_root, TEST_RUN, at).unwrap(),
            vec![live(A, 0, 300)],
            "the reset guard"
        );
        let wave = spawn::step_result(&events).unwrap().wave;
        assert_eq!(
            marker_ages(&events, readers_root, TEST_RUN, &wave, at, &[]).get(&a),
            Some(&0),
            "the marker-age surfaces"
        );
        assert!(
            !spawn_is_halted(&events, readers_root, TEST_RUN, "a", &a, at).unwrap(),
            "the halted-spawn checkpoint"
        );
    }

    /// The reader's own root is only the fallback, for a request that recorded none (one parked
    /// before the root was carried); a recorded root wins over it.
    #[test]
    fn marker_roots_fall_back_to_the_readers_root_only_for_a_request_that_recorded_none() {
        let store = Store::open(":memory:").unwrap();
        let a = park_recording(&store, "a", "/recorded");
        let b = park_recording(&store, "b", "");
        let roots = MarkerRoots::of(&run_log(&store), "/readers").unwrap();
        assert_eq!(
            roots.marker_path(TEST_RUN, &a),
            marker_path("/recorded", TEST_RUN, &a)
        );
        assert_eq!(
            roots.marker_path(TEST_RUN, &b),
            marker_path("/readers", TEST_RUN, &b)
        );
    }

    /// A request whose id cannot be read fails the resolution rather than reading as "no root
    /// recorded".
    #[test]
    fn marker_roots_fail_on_a_request_with_no_readable_id() {
        let events = [Event::new(spawn::TYPE_SPAWN_REQUESTED, b"{}".to_vec())];
        assert!(matches!(
            MarkerRoots::of(&events, "/readers"),
            Err(Error::Backend(_))
        ));
    }

    // ---- spec 105 LIVENESS: a spawn's silent time, read from records alone ----

    /// The spawn the silent-time tables read.
    const THE_SPAWN: &str = "u/implementer#0";

    /// A record of type `type_` with body `body`, valid and recorded at `when`.
    fn record_at(type_: &str, body: impl serde::Serialize, when: SystemTime) -> Event {
        Event {
            valid_from: when,
            recorded_at: when,
            ..Event::new(type_, serde_json::to_vec(&body).unwrap())
        }
    }

    /// The run records of a hold sighted at `held` and released at `released`, if it was.
    fn hold_records(held: SystemTime, released: Option<SystemTime>) -> Vec<Event> {
        std::iter::once(record_at(TYPE_RUN_HELD, RunHeld::default(), held))
            .chain(released.map(|when| record_at(TYPE_RUN_RELEASED, RunReleased::default(), when)))
            .collect()
    }

    /// The `ApiRetry` of `spawn` announcing `delay_ms`.
    fn api_retry(spawn: &str, delay_ms: u64) -> ApiRetry {
        ApiRetry {
            spawn: spawn.to_string(),
            delay_ms,
            category: "overloaded".to_string(),
        }
    }

    /// The closed span from `start` to `end`, seconds into a table's window.
    fn span(start: u64, end: u64) -> Span {
        Span {
            start: at(start),
            end: at(end),
        }
    }

    /// Spec 105 LIVENESS: a spawn's silent time is the wall time since its last line outside the
    /// union of every hold, every announced retry delay, every beat gap over 90 s and the open
    /// span since the latest beat when that is over 90 s, read from the records alone. Each row
    /// goes through the real records and their readers. `beats` of `None` is a reader with no
    /// beat source, which sees the holds alone.
    #[test]
    fn a_spawns_silent_time_is_read_from_its_records_alone() {
        const HOUR: u64 = 3600;
        let every_30s = |from: u64, to: u64| Some((from..=to).step_by(30).collect::<Vec<u64>>());
        for (case, last_line, now, holds, retries, beats, silent) in [
            (
                "a spawn silent across a 17 h hold reads minutes",
                0,
                17 * HOUR + 600,
                vec![(300, Some(17 * HOUR + 300))],
                vec![],
                every_30s(0, 17 * HOUR + 600),
                600,
            ),
            (
                "an open hold stops the count where it started",
                0,
                3000,
                vec![(300, None)],
                vec![],
                every_30s(0, 3000),
                300,
            ),
            (
                "a hold that ended before the last line is no part of the silence",
                100,
                200,
                vec![(0, Some(50))],
                vec![],
                every_30s(0, 200),
                100,
            ),
            (
                "a hold straddling the last line counts from the line",
                100,
                200,
                vec![(50, Some(150))],
                vec![],
                every_30s(0, 200),
                50,
            ),
            (
                "a hold that starts after now is no part of the silence",
                0,
                200,
                vec![(300, Some(400))],
                vec![],
                every_30s(0, 200),
                200,
            ),
            (
                "two holds both come off",
                0,
                1000,
                vec![(100, Some(200)), (300, Some(500))],
                vec![],
                every_30s(0, 1000),
                700,
            ),
            (
                "a beat gap over 90 s comes off whole",
                0,
                1120,
                vec![],
                vec![],
                Some(vec![0, 30, 60, 1060, 1090, 1120]),
                120,
            ),
            (
                "a beat gap of 89 s stays on",
                0,
                120,
                vec![],
                vec![],
                Some(vec![0, 89, 120]),
                120,
            ),
            (
                "a beat gap of exactly 90 s stays on",
                0,
                120,
                vec![],
                vec![],
                Some(vec![0, 90, 120]),
                120,
            ),
            (
                "a beat gap of 91 s comes off",
                0,
                120,
                vec![],
                vec![],
                Some(vec![0, 91, 120]),
                29,
            ),
            (
                "an open span of 89 s stays on",
                0,
                119,
                vec![],
                vec![],
                Some(vec![0, 30]),
                119,
            ),
            (
                "an open span of exactly 90 s stays on",
                0,
                120,
                vec![],
                vec![],
                Some(vec![0, 30]),
                120,
            ),
            (
                "an open span of 91 s comes off whole",
                0,
                121,
                vec![],
                vec![],
                Some(vec![0, 30]),
                30,
            ),
            (
                "an announced retry delay comes off",
                0,
                400,
                vec![],
                vec![(THE_SPAWN, 10, 300)],
                every_30s(0, 400),
                100,
            ),
            (
                "a delay announced before a hold comes off with it",
                0,
                400,
                vec![(200, Some(300))],
                vec![(THE_SPAWN, 10, 90)],
                every_30s(0, 400),
                210,
            ),
            (
                "a beat gap before a hold comes off with it",
                0,
                1300,
                vec![(1100, Some(1200))],
                vec![],
                Some(vec![
                    0, 30, 1030, 1060, 1090, 1120, 1150, 1180, 1210, 1240, 1270, 1300,
                ]),
                200,
            ),
            (
                "a delay running past now comes off up to now",
                0,
                400,
                vec![],
                vec![(THE_SPAWN, 10, 1000)],
                every_30s(0, 400),
                10,
            ),
            (
                "a delay over before the last line is no part of the silence",
                100,
                200,
                vec![],
                vec![(THE_SPAWN, 0, 50)],
                every_30s(0, 200),
                100,
            ),
            (
                "a delay of zero takes nothing off",
                0,
                300,
                vec![],
                vec![(THE_SPAWN, 10, 0)],
                every_30s(0, 300),
                300,
            ),
            (
                "another spawn's delay takes nothing off",
                0,
                400,
                vec![],
                vec![("v/implementer#0", 10, 300)],
                every_30s(0, 400),
                400,
            ),
            (
                "a hold and a delay overlapping come off once",
                0,
                500,
                vec![(100, Some(300))],
                vec![(THE_SPAWN, 200, 200)],
                every_30s(0, 500),
                200,
            ),
            (
                "a delay inside a hold comes off once",
                0,
                500,
                vec![(100, Some(400))],
                vec![(THE_SPAWN, 200, 100)],
                every_30s(0, 500),
                200,
            ),
            (
                "a hold released before it was sighted clamps to nothing",
                0,
                500,
                vec![(300, Some(100))],
                vec![],
                every_30s(0, 500),
                500,
            ),
            (
                "beats whose clock was set back clamp to no gap",
                0,
                70,
                vec![],
                vec![],
                Some(vec![0, 30, 10, 40]),
                70,
            ),
            (
                "a now before the last line reads zero",
                500,
                100,
                vec![],
                vec![],
                Some(vec![0, 30]),
                0,
            ),
            (
                "a run with no beats is unsupervised",
                0,
                1000,
                vec![],
                vec![],
                Some(vec![]),
                0,
            ),
            (
                "a run with no beats counts from the adopting supervisor's first beat",
                0,
                1060,
                vec![],
                vec![],
                Some(vec![1000, 1030, 1060]),
                60,
            ),
            (
                "a line after the first beat is supervised from the line",
                1010,
                1060,
                vec![],
                vec![],
                Some(vec![1000, 1030, 1060]),
                50,
            ),
            (
                "no beat source reads wall clock with no records",
                0,
                1000,
                vec![],
                vec![],
                None,
                1000,
            ),
            (
                "no beat source reads the holds alone",
                0,
                1000,
                vec![(100, Some(300))],
                vec![],
                None,
                800,
            ),
            (
                "no beat source reads a now before the last line as zero",
                500,
                100,
                vec![],
                vec![],
                None,
                0,
            ),
        ] {
            let now = at(now);
            let run_events: Vec<Event> = holds
                .iter()
                .flat_map(|&(held, released)| hold_records(at(held), released.map(at)))
                .collect();
            let progress_events: Vec<Event> = retries
                .iter()
                .map(|&(spawn, when, delay)| {
                    record_at(TYPE_API_RETRY, api_retry(spawn, delay * 1000), at(when))
                })
                .chain(beats.iter().flatten().map(|&beat| {
                    record_at(TYPE_SUPERVISOR_BEAT, SupervisorBeat::default(), at(beat))
                }))
                .collect();
            let beat_times = beats.as_ref().map(|_| beat_times(&progress_events));

            let read = silent_time(
                at(last_line),
                now,
                &hold_intervals(&run_events, now),
                &retry_delays(&progress_events, THE_SPAWN),
                beat_times.as_deref(),
            );

            assert_eq!(read, Duration::from_secs(silent), "{case}");
        }
    }

    /// THE EVENTS: a hold starts at its earliest `RunHeld` since the last `RunReleased`, and an
    /// open hold runs up to `now`. Each row also reads the ledger's open hold, so the reader and
    /// the fold agree on when an open hold started.
    #[test]
    fn a_runs_hold_intervals_run_from_the_earliest_sighting_to_the_release_or_now() {
        const HELD: &str = TYPE_RUN_HELD;
        const RELEASED: &str = TYPE_RUN_RELEASED;
        let now = at(1000);
        for (case, log, spans) in [
            ("no record", vec![], vec![]),
            ("a record of another type", vec![("E", 5)], vec![]),
            (
                "a released hold",
                vec![(HELD, 10), ("E", 15), (RELEASED, 20)],
                vec![span(10, 20)],
            ),
            ("an open hold", vec![(HELD, 10)], vec![span(10, 1000)]),
            (
                "a repeated sighting keeps the earliest",
                vec![(HELD, 10), (HELD, 15), (RELEASED, 20)],
                vec![span(10, 20)],
            ),
            (
                "a repeated sighting of an open hold keeps the earliest",
                vec![(HELD, 10), (HELD, 15)],
                vec![span(10, 1000)],
            ),
            (
                "a release of no hold",
                vec![(RELEASED, 5), (HELD, 10), (RELEASED, 20)],
                vec![span(10, 20)],
            ),
            (
                "a repeated release",
                vec![(HELD, 10), (RELEASED, 20), (RELEASED, 30)],
                vec![span(10, 20)],
            ),
            (
                "two holds",
                vec![(HELD, 10), (RELEASED, 20), (HELD, 30), (RELEASED, 40)],
                vec![span(10, 20), span(30, 40)],
            ),
            (
                "a released hold then an open one",
                vec![(HELD, 10), (RELEASED, 20), (HELD, 30)],
                vec![span(10, 20), span(30, 1000)],
            ),
        ] {
            // A hold is dated by its valid time, as the ledger dates it: the store's own stamp
            // differs on every record here.
            let log: Vec<Event> = log
                .iter()
                .map(|&(type_, secs)| Event {
                    recorded_at: at(999),
                    ..record_at(type_, RunHeld::default(), at(secs))
                })
                .collect();

            let read = hold_intervals(&log, now);

            assert_eq!(read, spans, "{case}");
            assert_eq!(
                read.iter()
                    .find(|span| span.end == now)
                    .map(|span| span.start),
                crate::ledger::project(&log)
                    .unwrap()
                    .hold
                    .map(|hold| hold.since),
                "{case}: the ledger's open hold"
            );
        }
    }

    /// A retry's delay runs from when the store recorded it for what it announced, for the spawn
    /// that announced it; a record that does not read is no delay.
    #[test]
    fn a_spawns_retry_delays_run_from_the_record_for_the_delay_it_announced() {
        let mine = |delay_ms, when| Event {
            valid_from: at(999),
            ..record_at(TYPE_API_RETRY, api_retry(THE_SPAWN, delay_ms), when)
        };
        let log = [
            mine(1500, at(10)),
            record_at(TYPE_API_RETRY, api_retry("v/implementer#0", 1500), at(20)),
            record_at(TYPE_SUPERVISOR_BEAT, SupervisorBeat::default(), at(30)),
            Event::new(TYPE_API_RETRY, b"not a retry".to_vec()),
            mine(0, at(40)),
        ];
        assert_eq!(
            retry_delays(&log, THE_SPAWN),
            vec![
                Span {
                    start: at(10),
                    end: at(10) + Duration::from_millis(1500)
                },
                span(40, 40)
            ]
        );
        assert_eq!(retry_delays(&[], THE_SPAWN), Vec::<Span>::new());
    }

    /// A beat is dated by the store's stamp, which is all it carries.
    #[test]
    fn a_runs_beats_read_as_their_recorded_times_in_order() {
        let beat = |when| Event {
            valid_from: at(999),
            ..record_at(TYPE_SUPERVISOR_BEAT, SupervisorBeat::default(), when)
        };
        let log = [
            beat(at(10)),
            record_at(TYPE_API_RETRY, api_retry(THE_SPAWN, 0), at(20)),
            beat(at(30)),
        ];
        assert_eq!(beat_times(&log), vec![at(10), at(30)]);
        assert_eq!(beat_times(&[]), Vec::<SystemTime>::new());
    }

    /// A silence is past its bound strictly above it, and a zero bound is no bound: the rule
    /// spec 138's obligation age bound states too, so each row holds `past_bound` and
    /// `obligations::overdue` over the bound a workflow of those seconds declares to one answer.
    #[test]
    fn past_bound_is_strictly_above_a_bound_and_never_above_no_bound() {
        use rigger_domain::{config::Defaults, obligations};
        for (case, silent, bound, past) in [
            ("one under", 59, 60, false),
            ("at the bound", 60, 60, false),
            ("one over", 61, 60, true),
            ("no bound, however long the silence", 99_999, 0, false),
            ("no bound and no silence", 0, 0, false),
        ] {
            let silent = Duration::from_secs(silent);
            let declared = Defaults {
                obligation_age_bound: bound,
                ..Defaults::default()
            };
            assert_eq!(
                (
                    past_bound(silent, Duration::from_secs(bound)),
                    obligations::overdue(silent, obligations::bound(&declared)),
                ),
                (past, past),
                "{case}"
            );
        }
    }

    /// When each spawn's marker was last touched, to the instant, where its request says it lives; a
    /// spawn with no marker is missing.
    #[test]
    fn marker_touches_are_the_instants_and_miss_a_spawn_with_no_marker() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let marked = park_bounded(&store, "marked-unit", 300);
        park_bounded(&store, "unmarked-unit", 300);
        touched(root, &marked.id);
        let marker = marker_path(root, TEST_RUN, &marked.id).unwrap();
        let instant = at(1_000) + Duration::from_millis(250);
        let file = std::fs::File::options().write(true).open(marker).unwrap();
        file.set_modified(instant).unwrap();
        let events = run_log(&store);
        let wave = spawn::step_result(&events).unwrap().wave;
        assert_eq!(wave.len(), 2);
        let touches = marker_touches(&events, root, TEST_RUN, &wave);
        let expected = std::collections::BTreeMap::from([(marked.id, instant)]);
        assert_eq!(touches, expected);
        let missing = marker_touches(&events, "", TEST_RUN, &wave);
        assert_eq!(missing.len(), 0, "no scratch root holds a marker");
    }

    /// A marker's age reads through the hold intervals it is handed, and an empty slice reads
    /// wall clock: only `rigger status` hands it any.
    #[test]
    fn marker_ages_read_through_the_hold_intervals_and_an_empty_slice_reads_wall_clock() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().to_str().unwrap();
        let store = Store::open(":memory:").unwrap();
        let parked = park_bounded(&store, "aged-unit", 300);
        let touched_at = touched(root, &parked.id);
        let after = |secs: u64| touched_at + Duration::from_secs(secs);
        let events = run_log(&store);
        let wave = spawn::step_result(&events).unwrap().wave;
        for (case, holds, age) in [
            ("no intervals", vec![], 17 * 3600 + 600),
            (
                "a released 17 h hold",
                vec![Span {
                    start: after(300),
                    end: after(300 + 17 * 3600),
                }],
                600,
            ),
        ] {
            let ages = marker_ages(
                &events,
                root,
                TEST_RUN,
                &wave,
                after(17 * 3600 + 600),
                &holds,
            );
            assert_eq!(
                ages.into_iter().collect::<Vec<_>>(),
                vec![(parked.id.clone(), age)],
                "{case}"
            );
        }
    }
}
