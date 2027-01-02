//! When a spawn's silence is a fault (spec 10, unit 3): a spawn carries a `max_wall_clock` bound and
//! its host touches a liveness marker as it works. A spawn silent past its bound is an
//! infrastructure fault - a HUNG agent that stopped making progress - so it can no longer stall a
//! wave invisibly.
//!
//! This module decides from records and from the marker times it is handed: the staleness rules
//! ([`is_stale`], [`past_bound`], [`silent_time`]), the rule for when a spawn is live
//! ([`live_spawn`]), and the readers of the recorded outcome ([`hung_spawns`], [`unended_spawns`]).
//! Where the markers are and when each was touched is an adapter's to read.
//!
//! A hung spawn is recorded as a no-attempt-charged liveness fault
//! ([`SpawnResult::liveness_fault`](crate::spawn::SpawnResult::liveness_fault), classified infra) and re-parked by the replay driver,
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

/// A spawn [`live_spawn`] found live: its id, how long ago its marker was last touched, and the
/// wall-clock bound that age was judged against ([`Duration::ZERO`] for an unbounded spawn, which
/// [`is_stale`] never calls stale).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSpawn {
    pub id: String,
    pub silent_for: Duration,
    pub bound: Duration,
}

/// THE rule for whether a requested spawn is LIVE (spec 101), spelled here once for every liveness
/// reader: the spawn has not ended ([`spawn::ended_by`]) - its latest result is absent or is a
/// liveness fault - and its liveness marker, last touched at `touched`, is not stale at `now`
/// against the spawn's OWN `max_wall_clock` ([`is_stale`]). A spawn with no marker is not live:
/// nothing proves a worker ever started it. An unbounded spawn's marker never goes stale. A real
/// result ends the spawn whatever its marker says.
///
/// The marker is weighed first, so the results are scanned only for a spawn whose marker is inside
/// its bound - the one case they can change the verdict of.
pub fn live_spawn(
    events: &[Event],
    req: &spawn::SpawnRequest,
    touched: Option<SystemTime>,
    now: SystemTime,
) -> Result<Option<LiveSpawn>, Error> {
    let Some(touched) = touched else {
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

/// What a use case asks of the files a spawn leaves beside its work.
pub trait SpawnMarkers: Sync {
    /// Whether the spawn `spawn_id` of `unit` was requested in `run_id`, has not ended, and no spawn
    /// of its unit is live at `now`, each marker read under the root its request recorded, else under
    /// `scratch_root`.
    fn is_halted(
        &self,
        events: &[Event],
        scratch_root: &str,
        run_id: &str,
        unit: &str,
        spawn_id: &str,
        now: SystemTime,
    ) -> Result<bool, Error>;

    /// The name `id` gives a file, its own for every id: none for an empty id.
    fn file_name(&self, id: &str) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::{SupervisorBeat, TYPE_SUPERVISOR_BEAT};
    use crate::run::{RunHeld, RunReleased, TYPE_RUN_HELD, TYPE_RUN_RELEASED};
    use crate::spawn::SpawnResult;
    use crate::test_support::at;

    /// A spawn is live exactly while its marker is inside its own bound and no real result ended it,
    /// and a result that does not read fails only the verdict it could have changed.
    #[test]
    fn a_spawn_is_live_while_its_marker_is_inside_its_bound_and_nothing_ended_it() {
        let recorded = |result: &SpawnResult| {
            let body = serde_json::to_vec(result).unwrap();
            vec![Event::new(spawn::TYPE_SPAWN_RESULT, body)]
        };
        let ended = recorded(&SpawnResult::ok(THE_SPAWN, "done"));
        let faulted = recorded(&SpawnResult::liveness_fault(THE_SPAWN, "hung", "infra"));
        let malformed = vec![Event::new(spawn::TYPE_SPAWN_RESULT, b"{}".to_vec())];
        // Each row: the events, the bound, when the marker was touched, and at 1000 s how long the
        // live spawn is silent, `None` where it is not live, or the read failing.
        for (case, events, bound, touched, live) in [
            (
                "inside its bound",
                &vec![],
                Some(300),
                Some(990),
                Ok(Some(10)),
            ),
            ("at its bound", &vec![], Some(300), Some(700), Ok(Some(300))),
            ("past its bound", &vec![], Some(300), Some(699), Ok(None)),
            ("no bound", &vec![], None, Some(0), Ok(Some(1000))),
            ("no marker", &vec![], Some(300), None, Ok(None)),
            ("a real result", &ended, Some(300), Some(990), Ok(None)),
            (
                "a liveness fault",
                &faulted,
                Some(300),
                Some(990),
                Ok(Some(10)),
            ),
            (
                "a result that does not read",
                &malformed,
                Some(300),
                Some(990),
                Err(()),
            ),
            (
                "one behind a stale marker",
                &malformed,
                Some(300),
                Some(1),
                Ok(None),
            ),
            (
                "one behind no marker",
                &malformed,
                Some(300),
                None,
                Ok(None),
            ),
        ] {
            let mut req =
                crate::test_support::test_request("u", "u", spawn::ROLE_IMPLEMENTER, 0, "");
            req.max_wall_clock = bound;
            let read = live_spawn(events, &req, touched.map(at), at(1000));
            let silent = read.map(|live| live.map(|live| live.silent_for.as_secs()));
            assert_eq!(silent.map_err(|_malformed| ()), live, "{case}");
        }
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
        use crate::{config::Defaults, obligations};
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
}
