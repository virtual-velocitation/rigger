//! A spawn's files under the scratch root: what each is named, its liveness marker and its scratch.
//!
//! The one authority for where they are. A host touches a spawn's marker as the spawn works and every
//! reader stats it through [`MarkerRoots`]; whether a marker so read means the spawn is live is the
//! domain's rule ([`live_spawn`]). A spawn's scratch is assigned at [`spawn_scratch_path`] and
//! reclaimed there.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rigger_domain::agent::SpawnOpts;
use rigger_domain::eventstore::{Error, Event};
use rigger_domain::liveness::{is_stale, live_spawn, silent_time, LiveSpawn, Span, SpawnMarkers};
use rigger_domain::spawn;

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
/// [`marker_path`], plus [`spawn_scratch_path`]), and several of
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
/// sweep uses this to recover the repo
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

/// The shared layout behind every root-scoped, per-spawn path: `<root>/<subdir>/[<sanitized
/// run_id>/]<sanitized spawn_id>`. Backs [`marker_path`], [`spawn_scratch_path`] and a host's own
/// per-spawn files, so the empty-`root` guard and the run/spawn nesting rule live in one place.
///
/// Returns `None` for an empty `root` (no scratch root configured: `Path::new("").join(subdir)`
/// would yield a RELATIVE path, scattering the caller's file into its own current directory), or
/// when `spawn_id` is empty, the one input [`marker_filename`] has no name for. An empty `run_id`
/// simply omits the run subdir (every caller's established no-run convention), keeping the path
/// stable for a caller outside any one run.
pub fn scratch_subpath(root: &str, subdir: &str, run_id: &str, spawn_id: &str) -> Option<PathBuf> {
    if root.is_empty() {
        return None;
    }
    let dir = Path::new(root).join(subdir);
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
pub fn marker_path(scratch_root: &str, run_id: &str, spawn_id: &str) -> Option<PathBuf> {
    scratch_subpath(scratch_root, MARKER_SUBDIR, run_id, spawn_id)
}

/// Touch `marker` (create it, or bump its mtime if it already exists): the one writer of a
/// spawn's liveness marker, which its host calls at launch, before the spawn's scratch is
/// written, and again on every line the session prints, so every reader sees the spawn live from
/// its launch. `None` (no scratch root, or a degenerate id [`marker_path`] declines) is a silent
/// no-op. Best-effort: a failed touch is a staler marker, never a reason to abort the spawn whose
/// life it proves.
pub fn touch_marker(marker: Option<&Path>) {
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
    pub fn marker_path(&self, run_id: &str, spawn_id: &str) -> Option<PathBuf> {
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
/// [`hold_intervals`](rigger_domain::liveness::hold_intervals), and every other surface passes an empty slice, which reads wall-clock age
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
        live.extend(live_spawn(
            events,
            req,
            roots.touched_at(run_id, &req.id),
            now,
        )?);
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
    let root = Path::new(scratch_root).join(MARKER_SUBDIR);
    any_fresh_file_under(&root, now, max_age)
}

/// The recursive freshness walk behind [`any_marker_fresh`]: true iff any REGULAR file under
/// `dir` (searched depth-first, following one level of run-id subdirectory the way
/// [`marker_path`] nests a spawn's marker below `MARKER_SUBDIR`) has an mtime within
/// `max_age` of `now`. A directory that cannot be listed, or a file whose mtime cannot be
/// read, is skipped rather than failing the whole scan - matching this module's established
/// "absent/unreadable degrades to no signal" idiom.
fn any_fresh_file_under(dir: &Path, now: SystemTime, max_age: Duration) -> bool {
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

/// Whether the named spawn is genuinely HALTED (spec 103, THE HALTED-SPAWN CHECKPOINT
/// decision) - the sole guard `run_single_stage`'s own per-window recovery commit
/// (`wip(<unit>): tree of halted spawn <id>`) checks before it captures a dirty unit
/// worktree as that commit. ALL three hold, or the caller leaves the tree and the branch
/// alone:
///
/// 1. `named_spawn_id` itself carries a recorded [`spawn::TYPE_SPAWN_REQUESTED`] -
///    a spawn that was never requested has nothing to have halted.
/// 2. it has not ended ([`spawn::ended_by`]) - a liveness fault does not count (a stop on a
///    silent stream is a diagnosis of the hang, not a genuine outcome, so the
///    SAME attempt is still presumed to resume against this tree).
/// 3. no spawn belonging to the SAME `unit` (any role, any attempt, the named one included)
///    is [`live_spawn`] - the one rule every liveness reader applies. A live spawn elsewhere
///    in the unit means the dirty tree is a sibling attempt's (or a later-stage spawn's)
///    ACTIVE work, never abandoned.
///
/// Reuses [`spawn::recorded`] and [`live_spawn`] (the same request authority and
/// live-spawn rule the reset guard's [`live_spawns`] reads) rather than standing up a second,
/// divergent notion of "still working".
/// Distinct from the worktree adapter's spawn fence (spec 83): that fence answers a coarser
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
        let touched = roots.touched_at(run_id, &req.id);
        if live_spawn(events, req, touched, now)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A spawn's files under the scratch roots of this machine.
pub struct SpawnFiles;

impl SpawnMarkers for SpawnFiles {
    fn is_halted(
        &self,
        events: &[Event],
        scratch_root: &str,
        run_id: &str,
        unit: &str,
        spawn_id: &str,
        now: SystemTime,
    ) -> Result<bool, Error> {
        spawn_is_halted(events, scratch_root, run_id, unit, spawn_id, now)
    }

    fn file_name(&self, id: &str) -> Option<String> {
        marker_filename(id)
    }
}

/// The scratch subdirectory a spawn's dedicated per-spawn scratch lives under, a sibling of
/// the worktrees and the `agent-live` liveness markers. It is the SAME `agent-scratch` tree
/// the clean-fixpoint reclaim clears (the shared scratch parent a worker parks build/verify
/// output under); a per-spawn dir nests one level deeper under it, keyed by run and spawn id.
/// Public so a command that runs a host outside a loop run (`rigger critique`, whose spawn
/// writes its system-prompt file here) removes the run directories it leaves.
pub const SPAWN_SCRATCH_SUBDIR: &str = "agent-scratch";

/// The dedicated scratch dir rigger assigns spawn `spawn_id` under `scratch_root`:
/// `<scratch_root>/agent-scratch/<sanitized run_id>/<sanitized spawn_id>` (an EMPTY `run_id`
/// omits the run subdir, mirroring [`marker_path`]).
///
/// The SINGLE authority for where a spawn's build/verify scratch lives, so what ASSIGNS it and the
/// reclaim on completion derive the SAME path (spec 34, criterion 1). It nests UNDER
/// `agent-scratch` (the scratch parent the clean-fixpoint reclaim already clears) so per-spawn
/// reclaim composes with it instead of introducing a second scratch tree. The `run_id` component
/// gives the scratch RUN IDENTITY: a re-run that reuses a unit-title slug computes the same spawn
/// id, but a different run gets a different subdir, so one run never reclaims another's scratch.
///
/// Returns `None` where [`scratch_subpath`] does. This path is a REMOVAL target
/// ([`crate::reap::reap_then_remove_dir`]), so the caller skips a `None` rather than joining a
/// no-op onto the registered root.
pub fn spawn_scratch_path(scratch_root: &str, run_id: &str, spawn_id: &str) -> Option<PathBuf> {
    scratch_subpath(scratch_root, SPAWN_SCRATCH_SUBDIR, run_id, spawn_id)
}

/// The scratch root a spawn's assigned worktree sits in: the PARENT of `opts.dir`, since the
/// conductor places every unit worktree at `<scratch_root>/rigger-wt-<slug>`
/// (`conductor::unit_worktree_dir`). `None` for a worktree-less spawn (`isolation: none`,
/// empty `dir`), which has no per-spawn scratch. The ONE derivation the park that ASSIGNS a
/// spawn its scratch and a blocking host's terminus that RECLAIMS it
/// ([`reclaim_finished_spawn_scratch`]) share, so the two can never resolve different roots.
pub fn spawn_scratch_root(opts: &SpawnOpts) -> Option<String> {
    if opts.dir.is_empty() {
        return None;
    }
    Path::new(&opts.dir)
        .parent()
        .map(|root| root.to_string_lossy().into_owned())
}

/// The reclaim ACTION itself: given an already-resolved `scratch_root`/`run_id`, reap spawn
/// `spawn_id`'s per-spawn `agent-scratch` dir (spec 34, criterion 1) through the one
/// reap-then-remove ([`crate::reap::reap_then_remove_dir`]), authorized under `scratch_root`.
///
/// The ONE reap authority every production site that ends a spawn converges on, so none can
/// diverge on what "reclaim a spawn's scratch" means: the `rigger result` courier (success,
/// reject, `--error`) and `rigger critique` in the binary, and the terminus of each blocking
/// host that records or returns a result without that courier
/// ([`reclaim_finished_spawn_scratch`], or under a scratch root of the host's own). Lives beside
/// [`spawn_scratch_path`] so assign and reclaim share one file.
///
/// Keyed on the SAME raw `spawn_id` at every call site - no unit/attempt extraction, so none
/// can ever diverge from how `spawn::spawn_id` mints it. A DEGENERATE id
/// ([`spawn_scratch_path`] returning `None`) is a no-op, never a fabricated path to reap.
///
/// A leaf an agent registered a git worktree inside is still removed whole: the nested
/// worktree is not the leaf itself, so a `git worktree remove` of the leaf would fail and fall
/// back to this same removal; the dangling admin entry it leaves is pruned by the next `git
/// worktree prune` the worktree lifecycle runs (every unit-worktree clear on any host).
pub fn reclaim_spawn_registered_scratch(scratch_root: &str, run_id: &str, spawn_id: &str) {
    if let Some(path) = spawn_scratch_path(scratch_root, run_id, spawn_id) {
        crate::reap::reap_then_remove_dir(&path, Path::new(scratch_root));
    }
}

/// The scratch directory a blocking host's spawn `opts` owns: [`spawn_scratch_path`] under the
/// scratch root its worktree sits in ([`spawn_scratch_root`]), the directory
/// [`reclaim_finished_spawn_scratch`] removes at the spawn's terminus. `None` for a
/// worktree-less spawn or a degenerate spawn id.
pub fn blocking_spawn_scratch_dir(opts: &SpawnOpts) -> Option<PathBuf> {
    spawn_scratch_path(&spawn_scratch_root(opts)?, &opts.run_id, &opts.id)
}

/// A blocking host's terminus reclaim: once the spawn `opts` names has finished (its process
/// exited, whatever its outcome), reclaim the scratch rigger names for it under the scratch
/// root its worktree sits in ([`spawn_scratch_root`]). A blocking host hands its result
/// straight back to the conductor in-process, never through the `rigger result` courier that
/// reclaims the scratch of a spawn it records, so without this every leaf would live for the
/// life of the clone. A worktree-less spawn has nothing to reclaim. Best-effort, like every
/// reclaim.
pub fn reclaim_finished_spawn_scratch(opts: &SpawnOpts) {
    if let Some(root) = spawn_scratch_root(opts) {
        reclaim_spawn_registered_scratch(&root, &opts.run_id, &opts.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    rigger_domain::test_cases! {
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
            Some(PathBuf::from(
                "/scratch/agent-live/run-7/u_2fimplementer_230"
            ))
        );
        // An empty run id (a caller outside a run) omits the run subdir - the no-run path.
        let p = marker_path("/scratch", "", "u/implementer#0");
        assert_eq!(
            p,
            Some(PathBuf::from("/scratch/agent-live/u_2fimplementer_230"))
        );
        // A run id carrying id-structure characters is encoded like a spawn id.
        let p = marker_path("/scratch", "run/7#a", "u/implementer#0");
        assert_eq!(
            p,
            Some(PathBuf::from(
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
            Some(PathBuf::from(
                "/scratch/agent-live/_2e_2e/u_2fimplementer_230"
            ))
        );
        assert!(p.unwrap().starts_with("/scratch/agent-live"));
        let p = marker_path("/scratch", "run-7", "..");
        assert_eq!(p, Some(PathBuf::from("/scratch/agent-live/run-7/_2e_2e")));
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
        // The ONE empty-root guard, proven once at the shared layer rather than trusting each
        // caller's own delegation.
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
            Some(PathBuf::from(
                "/scratch/agent-scratch/r1/u_2fimplementer_230"
            ))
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

    rigger_domain::test_cases! {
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
        std::fs::create_dir_all(Path::new(root).join(MARKER_SUBDIR)).unwrap();
        assert!(!any_marker_fresh(
            root,
            SystemTime::now(),
            Duration::from_secs(900)
        ));
    }

    #[test]
    fn spawn_scratch_path_hex_escapes_a_dotdot_id_so_it_can_never_escape() {
        // Regression for the spec-77 review reject: `cmd_result`'s positional spawn id carries
        // NO format validation beyond non-empty, so a spawn id can itself be ".."
        // (`rigger result ".." "<text>"`). `spawn_scratch_path` routes the raw id through
        // `marker_filename`, which hex-escapes `.` (spec 77 Design
        // `d77-injective-scratch-naming`) - prove it resolves to an ordinary, unique,
        // non-traversal leaf rather than a fabricated no-op or a walk past its registered root.
        assert_eq!(
            spawn_scratch_path("/scratch", "r1", ".."),
            Some(PathBuf::from("/scratch/agent-scratch/r1/_2e_2e"))
        );
    }

    #[test]
    fn spawn_scratch_path_is_none_rather_than_relative_for_an_empty_scratch_root() {
        // An empty root can never collapse `Path::new("").join(SPAWN_SCRATCH_SUBDIR)` into a
        // RELATIVE path under the caller's own current directory.
        assert_eq!(spawn_scratch_path("", "r1", "u/implementer#0"), None);
    }
}
