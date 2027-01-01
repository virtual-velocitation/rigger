//! A run's MATTERS at a moment (spec 322): a gate that failed at its end, agents at work with no sign
//! of life, a run in which nothing moves, and finished work not merged. Each says who has it, since
//! when, and the moment it becomes the owner's, which is when it needs him.
//!
//! [`of`] is the one answer, which every surface that shows a matter calls. It reads no clock, file,
//! lock or git: each is a field of [`Reading`], so it answers for any moment.
//!
//! A DRIVER IS THERE while the run's latest supervisor beat is not [`liveness::unwatched`]. While one
//! is, rigger has what has stopped and the owner has it at the long time; with none nobody has it yet,
//! and the owner has it at the short time.

use std::collections::BTreeMap;
use std::time::SystemTime;

use rigger_domain::config::AllowedTimes;
use rigger_domain::questions::Waiting;
use rigger_domain::run::landing::Shown;

use crate::eventstore::Event;
use crate::ledger::ReleaseReady;

/// What is said beside the command that merges finished work git does not find on its base.
pub const MERGED_IN_ALTERED_FORM: &str =
    "it may have been merged in altered form, which git does not show";

/// What [`of`] answers from: the records of one run and what stood beside them at one moment.
#[derive(Clone, Copy)]
pub struct Reading<'a> {
    /// The run's own records.
    pub events: &'a [Event],
    /// What each piece that waits for its questions waits on, as `questions::waiting` answers.
    pub waiting: &'a BTreeMap<String, Waiting>,
    pub now: SystemTime,
    /// When the marker of each spawn was last touched, by spawn id ([`liveness::marker_touches`]).
    pub touched: &'a BTreeMap<String, SystemTime>,
    /// When each supervisor beat of the run landed, in log order ([`liveness::beat_times`]).
    pub beats: &'a [SystemTime],
    /// The run's hand-over where it is finished, with what git shows of its work on its base.
    pub release: Option<(&'a ReleaseReady, &'a Shown)>,
    /// What sets the stopped run going.
    pub way_on: &'a str,
    pub allowed: AllowedTimes,
}

/// What kind of matter it is. A run has at most one of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A gate at the run's end failed on the tree as it stands.
    GateFailed,
    /// Agents are at work, and nothing has shown a sign of life.
    NoSignOfLife,
    /// No agent is at work, and nothing says why the run does not move.
    NothingMoving,
    /// The run is finished and its work is not on its base.
    ReadyToMerge,
}

/// What a matter is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum About {
    /// The run as a whole.
    Run,
    /// The gates at the run's end, by id: those that failed, or those still to pass, which may be
    /// running.
    Gates(Vec<String>),
    /// The agents at work, by spawn id.
    Agents(Vec<String>),
    /// The piece whose checks started and may be running.
    Checks(String),
}

/// Who has a matter until it is the owner's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Rigger,
    NobodyYet,
}

/// Which of a project's two allowed times ([`AllowedTimes`]) a matter has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Length {
    Short,
    Long,
}

/// When a matter becomes the owner's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Due {
    pub at: SystemTime,
    pub length: Length,
    /// True where that time is the number the project set, false for rigger's own.
    pub of_project: bool,
    /// Whether the matter is the owner's at the moment read: from `at` on.
    pub is_owners: bool,
}

/// One matter of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matter {
    pub kind: Kind,
    pub about: About,
    /// When it began, as the record tells it.
    pub since: SystemTime,
    pub who: Who,
    pub due: Due,
    /// What to run, a line each, empty where there is nothing to run.
    pub commands: Vec<String>,
    pub caution: Option<&'static str>,
}

/// The matters of the run `reading` is of: a failed gate, what has stopped, then finished work. None
/// of a run with no record.
pub fn of(_reading: &Reading) -> Result<Vec<Matter>, serde_json::Error> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
    use crate::eventstore::META_REPLAY_KEY;
    use crate::ledger::{
        deferred_gate_verdict_key, HandOver, STATUS_CHECKS_START, STATUS_DOOR_CHECKS_START,
        STATUS_FIRST_CHECKS_START, TYPE_DAG_RECORDED, TYPE_DEFERRED_GATE_FAILED,
        TYPE_MANUAL_REVIEW, TYPE_SPEC_DEFECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
        TYPE_UNIT_INTEGRATED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
    };
    use crate::run::{RunHeld, RunReleased};
    use crate::spawn::{SpawnEvent, SpawnResult};
    use crate::test_support::{
        answering, asking_about, at, dated, ended_unmerged, ev_value, requested_spawn, run_started,
        unit_status,
    };
    use rigger_domain::config::AllowedTime;
    use rigger_domain::questions;
    use serde_json::json;
    use std::time::Duration;

    const WAY_ON: &str = "the way on";

    /// A short time of 600 s the project set and a long one of 3000 s that is rigger's own.
    const ALLOWED: AllowedTimes = AllowedTimes {
        short: AllowedTime {
            time: Duration::from_secs(600),
            of_project: true,
        },
        long: AllowedTime {
            time: Duration::from_secs(3000),
            of_project: false,
        },
    };

    /// The reading of `events` at `now`, its supervisor having beaten at `beats`, with no marker, no
    /// piece that waits for a question and no hand-over.
    fn reading<'a>(events: &'a [Event], beats: &'a [SystemTime], now: u64) -> Reading<'a> {
        Reading {
            events,
            waiting: const { &BTreeMap::new() },
            now: at(now),
            touched: const { &BTreeMap::new() },
            beats,
            release: None,
            way_on: WAY_ON,
            allowed: ALLOWED,
        }
    }

    /// Beats at each of `secs`.
    fn beats(secs: &[u64]) -> Vec<SystemTime> {
        secs.iter().map(|secs| at(*secs)).collect()
    }

    /// A beat every 30 s from `from` to `to`, as a supervisor leaves them.
    fn beating(from: u64, to: u64) -> Vec<SystemTime> {
        (from..=to).step_by(30).map(at).collect()
    }

    /// A matter nobody has yet, of the project's short time, which the way on ends.
    fn nobodys(kind: Kind, about: About, since: u64, owners: u64) -> Matter {
        Matter {
            kind,
            about,
            since: at(since),
            who: Who::NobodyYet,
            due: Due {
                at: at(owners),
                length: Length::Short,
                of_project: true,
                is_owners: false,
            },
            commands: vec![WAY_ON.to_string()],
            caution: None,
        }
    }

    /// A matter rigger has, of its own long time, with nothing to run.
    fn riggers(kind: Kind, about: About, since: u64, owners: u64) -> Matter {
        let nobodys = nobodys(kind, about, since, owners);
        Matter {
            who: Who::Rigger,
            due: Due {
                length: Length::Long,
                of_project: false,
                ..nobodys.due
            },
            commands: vec![],
            ..nobodys
        }
    }

    /// That `matter` is the one matter of `reading`, whatever its moment, and is the owner's exactly
    /// from its own: not a second before, at it, and a second after.
    fn assert_owners_from_its_moment(case: &str, reading: &Reading, matter: &Matter) {
        let second = Duration::from_secs(1);
        let moment = matter.due.at;
        for (now, is_owners) in [
            (moment - second, false),
            (moment, true),
            (moment + second, true),
        ] {
            let expected = Matter {
                due: Due {
                    is_owners,
                    ..matter.due
                },
                ..matter.clone()
            };
            let read = of(&Reading { now, ..*reading }).unwrap();
            assert_eq!(read, [expected], "{case}, at {now:?}");
        }
    }

    /// The kind of each matter of `reading`.
    fn kinds(reading: &Reading) -> Vec<Kind> {
        let matters = of(reading).unwrap();
        matters.into_iter().map(|matter| matter.kind).collect()
    }

    fn plan(units: &[&str], gates: &[&str], secs: u64) -> Event {
        let plan = json!({"units": units, "deferred": gates});
        dated(ev_value(TYPE_DAG_RECORDED, plan), secs)
    }

    /// The record of `type_` whose unit is `unit`.
    fn of_unit(type_: &str, unit: &str, secs: u64) -> Event {
        dated(ev_value(type_, json!({"id": unit})), secs)
    }

    fn started(unit: &str, secs: u64) -> Event {
        of_unit(TYPE_UNIT_STARTED, unit, secs)
    }

    fn landed(unit: &str, secs: u64) -> Event {
        of_unit(TYPE_UNIT_INTEGRATED, unit, secs)
    }

    fn escalated(unit: &str, secs: u64) -> Event {
        of_unit(TYPE_UNIT_ESCALATED, unit, secs)
    }

    /// The failure of `unit` at its first attempt.
    fn failed(unit: &str, secs: u64) -> Event {
        let failed = json!({"id": unit, "attempts": 1, "attempt": 0, "cause": "reject"});
        dated(ev_value(TYPE_UNIT_FAILED, failed), secs)
    }

    fn requested(id: &str, secs: u64) -> Event {
        dated(requested_spawn(id), secs)
    }

    fn answered(id: &str, secs: u64) -> Event {
        dated(SpawnResult::ok(id, "done").to_event().unwrap(), secs)
    }

    fn verdict(gate: &str, pass: bool, secs: u64) -> Event {
        let verdict = ev_value(TYPE_GATE_VERDICT, json!({"gate": gate, "pass": pass}));
        let key = deferred_gate_verdict_key(gate);
        dated(verdict.with_meta(META_REPLAY_KEY, key), secs)
    }

    /// A hold of `cause` by `by`, which needs a person where `needs_person`.
    fn held(cause: &str, by: &str, needs_person: bool, secs: u64) -> Event {
        let held = RunHeld {
            cause: cause.to_string(),
            by: by.to_string(),
            needs_person,
            ..RunHeld::default()
        };
        dated(held.to_event().unwrap(), secs)
    }

    /// The hold `rigger hold` takes.
    fn held_by_hand(secs: u64) -> Event {
        held("operator", "operator", true, secs)
    }

    /// The hold an outage takes, which a probe ends.
    fn held_by_outage(secs: u64) -> Event {
        held("overloaded", "host", false, secs)
    }

    fn released(secs: u64) -> Event {
        dated(RunReleased::default().to_event().unwrap(), secs)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    /// A run of `plan`, started at 0.
    fn run_of(plan: Event, rest: Vec<Event>) -> Vec<Event> {
        [vec![dated(run_started("r", &[]), 0), plan], rest].concat()
    }

    /// A run of `u` and `v`, `u` started at 2, then `rest`.
    fn run(rest: Vec<Event>) -> Vec<Event> {
        let plan = plan(&["u", "v"], &[], 1);
        run_of(plan, [vec![started("u", 2)], rest].concat())
    }

    /// A run whose one piece `u` landed at 2, the gates `e2e` and `lint` to pass at its end, then
    /// `rest`.
    fn at_its_end(rest: Vec<Event>) -> Vec<Event> {
        let plan = plan(&["u"], &["e2e", "lint"], 1);
        run_of(plan, [vec![landed("u", 2)], rest].concat())
    }

    /// A GATE FAILED AT THE RUN'S END is a matter from the earliest failure that stands, naming each
    /// failed gate and nothing to run: nobody's yet and the owner's at the short time with no driver
    /// there, rigger's and the owner's at the long time with one. A hold does not move its moment. It
    /// ends when the gate passes or a piece lands.
    #[test]
    fn a_gate_failed_at_the_runs_end_is_a_matter_until_it_passes_or_a_piece_lands() {
        let told = |secs: u64| {
            let failed = ev_value(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "e2e"}));
            dated(failed, secs)
        };
        let fails = || vec![verdict("e2e", false, 100), told(101)];
        let gates = |ids: &[&str]| About::Gates(names(ids));
        let untended = |ids: &[&str], since: u64| Matter {
            commands: vec![],
            ..nobodys(Kind::GateFailed, gates(ids), since, since + 600)
        };
        let tended = riggers(Kind::GateFailed, gates(&["e2e"]), 100, 3100);
        let died = beating(30, 90);
        // (the case, the run's records, its beats, its one matter)
        let rows = [
            (
                "no driver",
                at_its_end(fails()),
                died.clone(),
                untended(&["e2e"], 100),
            ),
            (
                "no driver, and it failed again at a later start",
                at_its_end([fails(), vec![verdict("e2e", false, 400)]].concat()),
                died.clone(),
                untended(&["e2e"], 100),
            ),
            (
                "no driver, and both failed",
                at_its_end([vec![verdict("lint", false, 50)], fails()].concat()),
                died.clone(),
                untended(&["e2e", "lint"], 50),
            ),
            (
                "no driver, and the run held since",
                at_its_end([fails(), vec![held_by_hand(150)]].concat()),
                died.clone(),
                untended(&["e2e"], 100),
            ),
            ("a driver", at_its_end(fails()), beating(30, 3090), tended),
        ];
        for (case, events, beats, matter) in rows {
            assert_owners_from_its_moment(case, &reading(&events, &beats, 0), &matter);
        }

        let passes = vec![verdict("lint", true, 100), verdict("e2e", true, 200)];
        let passed = at_its_end([fails(), passes].concat());
        assert_eq!(kinds(&reading(&passed, &died, 5000)), [], "the gate passed");

        let two = plan(&["u", "v"], &["e2e"], 1);
        let lands = [vec![landed("u", 2)], fails(), vec![landed("v", 200)]].concat();
        let landed = run_of(two, lands);
        assert_eq!(
            kinds(&reading(&landed, &died, 5000)),
            [Kind::NothingMoving],
            "a piece landed, so the gate is still to run"
        );
    }

    /// NO SIGN OF LIFE stands while agents are at work and no driver is there, from the newest of the
    /// last beat, the newest sign record and the last touch of those agents' markers. A beat no older
    /// than the supervised gap is a driver, however old the marker, and a result ends it.
    #[test]
    fn agents_at_work_with_no_driver_show_no_sign_of_life_since_the_latest_sign() {
        let agent = "u/implementer#0";
        let asked = |rest: Vec<Event>| run([vec![requested(agent, 100)], rest].concat());
        let marked = |touched: &[(&str, u64)]| -> BTreeMap<String, SystemTime> {
            let touched = touched.iter();
            touched
                .map(|(id, secs)| (id.to_string(), at(*secs)))
                .collect()
        };
        let decided = dated(ev_value(TYPE_DECISION_MADE, json!({"id": "d"})), 400);
        // (the case, the run's records, its beats, its markers, since when)
        let rows = [
            (
                "the last beat is the newest",
                asked(vec![]),
                beats(&[90, 120]),
                marked(&[(agent, 110)]),
                120,
            ),
            (
                "the marker is the newest",
                asked(vec![]),
                beats(&[90, 120]),
                marked(&[(agent, 150)]),
                150,
            ),
            (
                "a sign record is the newest",
                asked(vec![dated(unit_status("u", "green"), 160)]),
                beats(&[90, 120]),
                marked(&[(agent, 150)]),
                160,
            ),
            (
                "no beat and no marker",
                asked(vec![]),
                beats(&[]),
                marked(&[]),
                100,
            ),
            (
                "another agent's marker is no sign of these",
                asked(vec![]),
                beats(&[120]),
                marked(&[("v/implementer#0", 500)]),
                120,
            ),
            (
                "a decision made at a terminal is no sign",
                asked(vec![decided]),
                beats(&[120]),
                marked(&[]),
                120,
            ),
        ];
        let about = || About::Agents(names(&[agent]));
        for (case, events, beats, touched, since) in rows {
            let reading = Reading {
                touched: &touched,
                ..reading(&events, &beats, 0)
            };
            let matter = nobodys(Kind::NoSignOfLife, about(), since, since + 600);
            assert_owners_from_its_moment(case, &reading, &matter);
        }

        let (events, last) = (asked(vec![]), beats(&[120]));
        assert_eq!(kinds(&reading(&events, &last, 210)), [], "a beat 90 s old");
        assert_eq!(
            kinds(&reading(&events, &last, 211)),
            [Kind::NoSignOfLife],
            "a beat 91 s old"
        );
        let touched = marked(&[(agent, 101)]);
        let live = beating(30, 90_000);
        let quiet = Reading {
            touched: &touched,
            ..reading(&events, &live, 90_000)
        };
        assert_eq!(kinds(&quiet), [], "a live driver's agent, long quiet");
        let ended = asked(vec![answered(agent, 130)]);
        assert_eq!(kinds(&reading(&ended, &last, 215)), [], "it just answered");
        assert_eq!(
            kinds(&reading(&ended, &last, 1000)),
            [Kind::NothingMoving],
            "it answered long ago"
        );
    }

    /// WHO IS AT WORK: a request with no result, but one a later request of its unit and role at its
    /// attempt replaced, one from before its unit last failed, landed or escalated, and one of a unit
    /// the latest plan does not name. The lanes of a group run beside one another, so neither replaces
    /// the other.
    #[test]
    fn a_request_replaced_over_or_dropped_from_the_plan_is_no_agent_at_work() {
        let first = "u/implementer#0";
        let second = "u/implementer#1";
        let retry = "u/implementer#0~retry1";
        let turn = "u/implementer#0~turn1";
        let (lens, other) = ("u/lens:sdet#0", "v/implementer#0");
        let asked = || requested(first, 100);
        // (the case, the records after `u` started, the agents at work)
        let rows: [(&str, Vec<Event>, &[&str]); 16] = [
            (
                "two pieces",
                vec![asked(), requested(other, 101)],
                &[first, other],
            ),
            (
                "two roles of one piece",
                vec![asked(), requested(lens, 101)],
                &[first, lens],
            ),
            (
                "two lanes of one group",
                vec![asked(), requested(second, 101)],
                &[first, second],
            ),
            (
                "one replaced by one at work",
                vec![asked(), requested(retry, 101)],
                &[retry],
            ),
            (
                "one replaced by one that answered",
                vec![asked(), requested(retry, 101), answered(retry, 102)],
                &[],
            ),
            (
                "one replaced by a turn in the meeting",
                vec![asked(), requested(turn, 101)],
                &[turn],
            ),
            (
                "one its unit failed after",
                vec![asked(), failed("u", 101)],
                &[],
            ),
            (
                "one its unit landed after",
                vec![asked(), landed("u", 101)],
                &[],
            ),
            (
                "one its unit escalated after",
                vec![asked(), escalated("u", 101)],
                &[],
            ),
            (
                "one asked once its unit had failed",
                vec![asked(), failed("u", 101), requested(second, 102)],
                &[second],
            ),
            (
                "one another unit landed after",
                vec![asked(), landed("v", 101)],
                &[first],
            ),
            (
                "one the latest plan does not name",
                vec![asked(), plan(&["v"], &[], 101)],
                &[],
            ),
            (
                "one the latest plan names again",
                vec![asked(), plan(&["v"], &[], 101), plan(&["u"], &[], 102)],
                &[first],
            ),
            (
                "one that answered",
                vec![asked(), answered(first, 101)],
                &[],
            ),
            ("one just asked", vec![asked()], &[first]),
            (
                "one asked in a run that is done",
                vec![landed("u", 98), landed("v", 99), asked()],
                &[],
            ),
        ];
        let at_work = |events: &[Event]| -> Vec<String> {
            let matters = of(&reading(events, &[], 1000)).unwrap();
            let named = matters.into_iter().find_map(|matter| match matter.about {
                About::Agents(agents) => Some(agents),
                _ => None,
            });
            named.unwrap_or_default()
        };
        for (case, rest, agents) in rows {
            assert_eq!(at_work(&run(rest)), names(agents), "{case}");
        }
        let no_plan = [dated(run_started("r", &[]), 0), asked()];
        assert_eq!(at_work(&no_plan), names(&[first]), "a run with no plan yet");
    }

    /// WHICH RECORDS ARE SIGNS: each a driver leaves as it moves a run says it moved then, and no other
    /// does.
    #[test]
    fn a_run_last_moved_at_its_newest_record_a_driver_leaves_as_it_moves_it() {
        let of_u = |type_: &str| of_unit(type_, "u", 400);
        let resumed = json!({"unit": "u", "attempts_granted": 1});
        let of_gate = json!({"gate": "e2e"});
        let backdated = dated(unit_status("u", "green"), 400).with_valid_from(at(50));
        // (the records after the agent of `v` was asked for at 100, when the run last moved)
        let rows = [
            (vec![dated(run_started("r", &[]), 400)], 400),
            (vec![of_u(TYPE_UNIT_STARTED)], 400),
            (vec![dated(unit_status("u", "green"), 400)], 400),
            (vec![backdated], 400),
            (vec![requested("u/implementer#0", 400)], 400),
            (vec![answered("u/implementer#0", 400)], 400),
            (vec![verdict("e2e", false, 400)], 400),
            (vec![failed("u", 400)], 400),
            (vec![landed("u", 400)], 400),
            (vec![escalated("u", 400)], 400),
            (vec![held_by_hand(400), released(401)], 100),
            (vec![plan(&["u", "v"], &[], 400)], 100),
            (vec![dated(ev_value(TYPE_UNIT_RESUMED, resumed), 400)], 100),
            (
                vec![dated(ev_value(TYPE_DEFERRED_GATE_FAILED, of_gate), 400)],
                100,
            ),
            (vec![of_u(TYPE_MANUAL_REVIEW)], 100),
            (vec![of_u(TYPE_DECISION_MADE)], 100),
        ];
        for (rest, moved) in rows {
            let types: Vec<String> = rest.iter().map(|event| event.type_.clone()).collect();
            let events = run([vec![requested("v/implementer#0", 100)], rest].concat());
            let matters = of(&reading(&events, &[], 5000)).unwrap();
            let silent = matters
                .iter()
                .find(|matter| matter.kind == Kind::NoSignOfLife);
            assert_eq!(
                silent.map(|matter| matter.since),
                Some(at(moved)),
                "{types:?}"
            );
        }
    }

    /// NOTHING MOVING stands while no agent is at work and the newest sign record is older than the
    /// supervised gap. With a driver there it is rigger's from that record, with nothing to run, and
    /// names what may be running; with none it is nobody's yet from the newer of that record and the
    /// last beat, and the way on ends it. A hold's own records and a decision are no sign.
    #[test]
    fn a_run_nothing_moves_in_is_riggers_with_a_driver_and_nobodys_yet_without() {
        let checks = |status: &str| run(vec![dated(unit_status("u", status), 100)]);
        let died = || beats(&[90]);
        let live = || beating(30, 3090);
        let sent_back = vec![
            landed("v", 97),
            failed("u", 98),
            dated(ended_unmerged("u", 0), 100),
        ];
        let resumed = json!({"unit": "u", "attempts_granted": 1});
        let resumed = vec![
            escalated("u", 97),
            dated(ev_value(TYPE_UNIT_RESUMED, resumed), 98),
            landed("v", 100),
        ];
        let paused = dated(ev_value(TYPE_MANUAL_REVIEW, json!({"unit": "u"})), 97);
        let went_on = vec![
            paused,
            requested("u/implementer#0", 98),
            answered("u/implementer#0", 100),
        ];
        let about = |since: u64, about: About| riggers(Kind::NothingMoving, about, since, 3100);
        let untended = |since: u64| nobodys(Kind::NothingMoving, About::Run, since, since + 600);
        let piece = || About::Checks("u".to_string());
        // (the case, the run's records, its beats, its one matter)
        let rows = [
            (
                "a driver, an agent having answered",
                run(vec![
                    requested("u/implementer#0", 50),
                    answered("u/implementer#0", 100),
                ]),
                live(),
                about(100, About::Run),
            ),
            (
                "a driver in a piece's checks",
                checks(STATUS_CHECKS_START),
                live(),
                about(100, piece()),
            ),
            (
                "a driver in the checks before a piece lands",
                checks(STATUS_DOOR_CHECKS_START),
                live(),
                about(100, piece()),
            ),
            (
                "a driver in a check-in's first checks",
                checks(STATUS_FIRST_CHECKS_START),
                live(),
                about(100, piece()),
            ),
            (
                "a driver past a piece's checks",
                checks("verified"),
                live(),
                about(100, About::Run),
            ),
            (
                "a driver at the run's end, one gate passed",
                at_its_end(vec![verdict("lint", true, 100)]),
                live(),
                about(100, About::Gates(names(&["e2e"]))),
            ),
            (
                "a driver that died in a piece's checks",
                checks(STATUS_CHECKS_START),
                died(),
                untended(100),
            ),
            (
                "a driver that died at the run's end",
                at_its_end(vec![]),
                died(),
                untended(90),
            ),
            (
                "the last beat is the newer",
                checks("verified"),
                beats(&[130]),
                untended(130),
            ),
            (
                "no beat and no piece yet",
                vec![dated(run_started("r", &[]), 100)],
                beats(&[]),
                untended(100),
            ),
            (
                "a piece failed after its approval waits for the next start",
                run(sent_back),
                died(),
                untended(100),
            ),
            (
                "a piece handed back was resumed",
                run(resumed),
                died(),
                untended(100),
            ),
            (
                "a piece once paused for a person's review went on",
                run(went_on),
                died(),
                untended(100),
            ),
            (
                "a decision was made at a terminal since",
                run(vec![
                    dated(unit_status("u", "green"), 100),
                    dated(ev_value(TYPE_DECISION_MADE, json!({"id": "d"})), 400),
                ]),
                died(),
                untended(100),
            ),
        ];
        for (case, events, beats, matter) in rows {
            assert_owners_from_its_moment(case, &reading(&events, &beats, 0), &matter);
        }

        let (events, live) = (checks("green"), beating(30, 300));
        for (now, expected) in [(190, vec![]), (191, vec![Kind::NothingMoving])] {
            let read = kinds(&reading(&events, &live, now));
            assert_eq!(
                read,
                expected,
                "the newest sign record is {} s old",
                now - 100
            );
        }
        let moved = [events, vec![dated(unit_status("u", "verified"), 200)]].concat();
        assert_eq!(kinds(&reading(&moved, &live, 290)), [], "a new sign record");
    }

    /// WHAT ENDS NOTHING MOVING: a run that says why it stopped, by a spec defect, a failed gate at its
    /// end, an escalated piece, one that waits for a question or one paused for a person's review, and
    /// a run that is over, done or with a piece that ended unmerged.
    #[test]
    fn a_run_that_says_why_it_stopped_or_is_over_is_not_nothing_moving() {
        let defect = json!({"reason": "r"});
        let unmerged = || vec![dated(ended_unmerged("u", 0), 98), landed("v", 99)];
        let paused = |unit: &str| {
            let paused = json!({"id": unit, "unit": unit});
            dated(ev_value(TYPE_MANUAL_REVIEW, paused), 97)
        };
        let other = "v/implementer#0";
        let rows: [(&str, Vec<Event>, &[Kind]); 8] = [
            ("nothing says why", run(vec![]), &[Kind::NothingMoving]),
            (
                "a spec defect",
                run(vec![dated(ev_value(TYPE_SPEC_DEFECT, defect), 99)]),
                &[],
            ),
            (
                "a failed gate at its end",
                at_its_end(vec![verdict("e2e", false, 99)]),
                &[Kind::GateFailed],
            ),
            ("an escalated piece", run(vec![escalated("u", 99)]), &[]),
            (
                "a piece paused for a person's review",
                run(vec![paused("u")]),
                &[],
            ),
            (
                "a piece paused so beside one that was and went on",
                run(vec![
                    paused("u"),
                    paused("v"),
                    requested(other, 98),
                    answered(other, 99),
                ]),
                &[],
            ),
            (
                "every piece landed",
                run(vec![landed("u", 98), landed("v", 99)]),
                &[],
            ),
            (
                "one piece ended with its work unmerged",
                run(unmerged()),
                &[],
            ),
        ];
        for (case, events, expected) in rows {
            for (driver, beats) in [("no", beats(&[90])), ("a", beating(30, 5000))] {
                let read = kinds(&reading(&events, &beats, 5000));
                assert_eq!(read, expected, "{case}, {driver} driver there");
            }
        }
    }

    /// A PIECE THAT WAITS FOR A QUESTION ends nothing moving, whether or not the question or its answer
    /// is the run's own, until it goes on: the run is asked of as the dock is, from a read that holds
    /// the questions of every run.
    #[test]
    fn a_piece_waiting_for_a_question_asked_or_answered_outside_the_run_is_not_nothing_moving() {
        let decision = |body, secs: u64| dated(ev_value(TYPE_DECISION_MADE, body), secs);
        let asked = || decision(asking_about("q", "specs/x.md"), 1);
        let claim = json!({"id": "c", "summary": "s", "claim": {
            "question": "q", "ground": "harm", "harm": "it cannot be undone",
        }});
        let claimed = || {
            let claim = decision(claim.clone(), 60);
            claim.with_meta(crate::spawn::META_SPAWN, "u/implementer#0")
        };
        let went_on = json!({"id": "u", "status": "answered", "attempt": 1});
        let ran = |rest: Vec<Event>| {
            let agent = "u/implementer#0";
            let works = vec![requested(agent, 50), claimed(), answered(agent, 70)];
            run([works, rest].concat())
        };
        let unmerged = || dated(ended_unmerged("u", 0), 80);
        let answer = || decision(answering("a", "q", "go on"), 90);
        let on_it = || dated(ev_value(TYPE_UNIT_STATUS, went_on.clone()), 100);
        // (the case, the run's records, those of the log after it, the matters)
        type Row<'a> = (&'a str, Vec<Event>, Vec<Event>, &'a [Kind]);
        let rows: [Row; 3] = [
            ("asked before the run", ran(vec![unmerged()]), vec![], &[]),
            (
                "answered outside it, and not gone on with",
                ran(vec![unmerged()]),
                vec![answer()],
                &[],
            ),
            (
                "gone on with its answer",
                ran(vec![unmerged(), answer(), on_it()]),
                vec![],
                &[Kind::NothingMoving],
            ),
        ];
        for (case, events, after, expected) in rows {
            let log = [vec![asked()], events.clone(), after].concat();
            let waiting = questions::waiting(&log);
            assert_eq!(waiting.len(), 1, "{case}: {waiting:?}");
            let reading = Reading {
                waiting: &waiting,
                ..reading(&events, &[], 5000)
            };
            assert_eq!(kinds(&reading), expected, "{case}");
        }
    }

    /// A DRIVER THAT CAME BACK has the long time from its first beat after the gap nobody drove the run
    /// in, whatever is older: the matter still says since when, and a hold that began and ended in the
    /// gap adds nothing.
    #[test]
    fn a_driver_that_came_back_has_the_whole_long_time_from_its_first_beat() {
        let gone_twice = [beating(30, 120), beating(5000, 5090)].concat();
        let back = || [gone_twice.clone(), beating(50_000, 54_000)].concat();
        let in_the_gap = || vec![held_by_hand(1000), released(2000)];
        let green = || dated(unit_status("u", "green"), 100);
        let fails = || verdict("e2e", false, 100);
        let nothing = || riggers(Kind::NothingMoving, About::Run, 100, 53_000);
        let about = || About::Gates(names(&["e2e"]));
        let gate = || riggers(Kind::GateFailed, about(), 100, 53_000);
        let rows = [
            ("nothing moving", run(vec![green()]), nothing()),
            (
                "nothing moving, held in the gap",
                run([vec![green()], in_the_gap()].concat()),
                nothing(),
            ),
            ("a failed gate", at_its_end(vec![fails()]), gate()),
            (
                "a failed gate, held in the gap",
                at_its_end([vec![fails()], in_the_gap()].concat()),
                gate(),
            ),
        ];
        for (case, events, matter) in rows {
            assert_owners_from_its_moment(case, &reading(&events, &back(), 0), &matter);
        }

        // Beats 90 s apart are one watch, and 91 s apart are two.
        let events = run(vec![green()]);
        for (second, owners) in [(190, 3100), (191, 3191)] {
            let beats = [beats(&[100]), beating(second, second + 3000)].concat();
            let matter = riggers(Kind::NothingMoving, About::Run, 100, owners);
            let case = format!("beats at 100 and {second}");
            assert_owners_from_its_moment(&case, &reading(&events, &beats, 0), &matter);
        }
    }

    /// A HOLD THAT HOLDS THE RUN leaves neither stopped kind standing: a person's or the
    /// orchestrator's, and, while a driver is there to probe it, one a probe ends. Held by that one
    /// with no driver there, the run has stopped and the time it is held counts.
    #[test]
    fn neither_stopped_kind_stands_under_a_hold_but_one_nobody_is_there_to_probe() {
        let agent = "u/implementer#0";
        let at_work = |hold: Event| run(vec![requested(agent, 100), hold]);
        let idle = |hold: Event| run(vec![dated(unit_status("u", "green"), 100), hold]);
        let live = || beating(30, 5000);
        let login = |secs: u64| held("authentication_failed", "host", true, secs);
        let model = |secs: u64| held("model_not_found", "host", false, secs);
        for (case, hold, beats) in [
            ("by hand", held_by_hand(200), vec![]),
            ("for a login, which a probe ends too", login(200), vec![]),
            ("for the orchestrator", model(200), vec![]),
            ("by hand, a driver there", held_by_hand(200), live()),
            ("for an outage, a driver there", held_by_outage(200), live()),
        ] {
            for events in [at_work(hold.clone()), idle(hold)] {
                assert_eq!(kinds(&reading(&events, &beats, 5000)), [], "{case}");
            }
        }

        let agents = About::Agents(names(&[agent]));
        let untended = |kind, about| nobodys(kind, about, 100, 700);
        for (events, matter) in [
            (
                at_work(held_by_outage(200)),
                untended(Kind::NoSignOfLife, agents),
            ),
            (
                idle(held_by_outage(200)),
                untended(Kind::NothingMoving, About::Run),
            ),
        ] {
            let case = "for an outage, no driver there";
            assert_owners_from_its_moment(case, &reading(&events, &[], 0), &matter);
        }
    }

    /// TIME UNDER A HOLD NEVER COUNTS against the owner's: once released, what stood of it since the
    /// time began is added to his moment, and nothing of it from before.
    #[test]
    fn the_owners_moment_is_later_by_the_time_the_run_was_held_since_its_time_began() {
        let agent = "u/implementer#0";
        let asked = |hold: Vec<Event>| run([vec![requested(agent, 100)], hold].concat());
        let green = || dated(unit_status("u", "green"), 100);
        let idle = |hold: Vec<Event>| run([vec![green()], hold].concat());
        let once = || vec![held_by_hand(200), released(450)];
        let twice = || [once(), vec![held_by_outage(500), released(530)]].concat();
        let and_open = || [once(), vec![held_by_outage(500)]].concat();
        let agents = || About::Agents(names(&[agent]));
        let quiet = |since, owners| nobodys(Kind::NoSignOfLife, agents(), since, owners);
        let still = |since, owners| nobodys(Kind::NothingMoving, About::Run, since, owners);
        let tended = |owners| riggers(Kind::NothingMoving, About::Run, 100, owners);
        // (the case, the run's records, its beats, its one matter)
        let rows = [
            ("no sign of life", asked(once()), vec![], quiet(100, 950)),
            ("nothing moving", idle(once()), vec![], still(100, 950)),
            ("held twice", idle(twice()), vec![], still(100, 980)),
            (
                "held again by an outage nobody probes, which counts",
                idle(and_open()),
                vec![],
                still(100, 950),
            ),
            (
                "the time began within the hold",
                idle(once()),
                beats(&[300]),
                still(300, 1050),
            ),
            (
                "the hold was over before the time began",
                idle(once()),
                beats(&[460]),
                still(460, 1060),
            ),
            (
                "a driver there all along",
                idle(once()),
                beating(30, 3340),
                tended(3350),
            ),
            (
                "a driver that came back within the hold",
                idle(once()),
                [beats(&[30]), beating(400, 3440)].concat(),
                tended(3450),
            ),
        ];
        for (case, events, beats, matter) in rows {
            assert_owners_from_its_moment(case, &reading(&events, &beats, 0), &matter);
        }
    }

    /// FINISHED WORK NOT ON ITS BASE is ready to merge, nobody's yet and the owner's at the long time
    /// after the last piece landed or the last gate passed, with the commands that land it and the
    /// caution. It is none where git shows the work there, shows nothing to land or cannot tell, nor,
    /// handed over by a pull request, until the base was brought up to date since the work finished.
    #[test]
    fn finished_work_git_does_not_find_on_its_base_is_ready_to_merge() {
        let finished = at_its_end(vec![verdict("lint", true, 300), verdict("e2e", true, 200)]);
        let ungated = run(vec![landed("u", 90), landed("v", 100)]);
        let by = |hand_over: HandOver| ReleaseReady {
            run_branch: "rigger/item/x".to_string(),
            base: "main".to_string(),
            integrated_units: 1,
            hand_over,
            pr_command: "first\nsecond".to_string(),
            open_questions: None,
        };
        let (pull, merge) = (by(HandOver::PullRequest), by(HandOver::Merge));
        let alone = by(HandOver::MergeAlone);
        let absent = |secs: Option<u64>| Shown::NotThere(secs.map(at));
        let ready = |since: u64| Matter {
            due: Due {
                length: Length::Long,
                of_project: false,
                ..nobodys(Kind::ReadyToMerge, About::Run, since, since + 3000).due
            },
            commands: names(&["first", "second"]),
            caution: Some(MERGED_IN_ALTERED_FORM),
            ..nobodys(Kind::ReadyToMerge, About::Run, since, since + 3000)
        };
        // (the case, the run's records, its hand-over, what git shows, since when where it stands)
        let rows = [
            ("merged by hand", &finished, &merge, absent(None), Some(300)),
            (
                "merged where one is",
                &finished,
                &alone,
                absent(None),
                Some(300),
            ),
            (
                "no gate at its end",
                &ungated,
                &merge,
                absent(None),
                Some(100),
            ),
            (
                "a base brought up to date as it finished",
                &finished,
                &pull,
                absent(Some(300)),
                Some(300),
            ),
            (
                "a base brought up to date before it finished",
                &finished,
                &pull,
                absent(Some(299)),
                None,
            ),
            (
                "a base nobody knows the age of",
                &finished,
                &pull,
                absent(None),
                None,
            ),
            (
                "git cannot tell",
                &finished,
                &merge,
                Shown::CannotTell(Some(at(400))),
                None,
            ),
            (
                "it is there",
                &finished,
                &merge,
                Shown::There("c".to_string()),
                None,
            ),
            ("nothing to land", &finished, &merge, Shown::Nothing, None),
        ];
        for (case, events, release, shown, since) in rows {
            for beats in [beats(&[]), beating(30, 4000)] {
                let reading = Reading {
                    release: Some((release, &shown)),
                    ..reading(events, &beats, 4000)
                };
                match since {
                    Some(since) => assert_owners_from_its_moment(case, &reading, &ready(since)),
                    None => assert_eq!(of(&reading).unwrap(), [], "{case}"),
                }
            }
        }
        assert_eq!(
            kinds(&reading(&finished, &[], 4000)),
            [],
            "a run with no hand-over"
        );
        let shown = absent(None);
        let empty = Reading {
            release: Some((&merge, &shown)),
            ..reading(&[], &[], 4000)
        };
        assert_eq!(of(&empty).unwrap(), [], "a run with no record");
    }

    /// A failed gate and agents with no sign of life are two matters of one run, and a time past what
    /// a clock can hold is a moment all the same.
    #[test]
    fn a_run_has_one_matter_of_each_kind_that_stands_and_no_time_is_past_telling() {
        let events = run_of(
            plan(&["u", "v"], &["e2e"], 1),
            vec![
                landed("u", 2),
                verdict("e2e", false, 50),
                requested("v/implementer#0", 100),
            ],
        );
        let forever = AllowedTime {
            time: Duration::MAX,
            of_project: true,
        };
        let reading = Reading {
            allowed: AllowedTimes {
                short: forever,
                long: forever,
            },
            ..reading(&events, &[], 1_000_000)
        };
        let matters = of(&reading).unwrap();
        let said: Vec<(Kind, SystemTime, bool)> = matters
            .iter()
            .map(|matter| (matter.kind, matter.due.at, matter.due.is_owners))
            .collect();
        let after = |secs: u64| at(secs + u64::from(u32::MAX));
        let expected = [
            (Kind::GateFailed, after(50), false),
            (Kind::NoSignOfLife, after(100), false),
        ];
        assert_eq!(said, expected);
    }
}
