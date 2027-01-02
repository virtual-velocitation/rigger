//! Periphery for spec 322, A RUN'S MATTERS AT A MOMENT: what `matters::of` answers over the log, the
//! supervisor beats, the markers and the workflow a real `rigger run` leaves on disk. Each moment is
//! given, so no test waits for an allowed time to run out.
//!
//! NOT OWNED HERE: the table of when each kind stands and ends over records made by hand
//! (`rigger-agent-host`'s `matters.rs` tests), and any surface that shows a matter (spec 322's other
//! criteria).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::common;

use common::cli::{
    a_run_ended_mid_unit, current_run_id_of, current_run_progress_events, emit_decision,
    hold_the_run, read_run_events, release_the_unit, run_on_arms, run_on_arms_beside,
    run_rigger_ok, unit_started, write_scaffold, HOLDING_WORKER_ARM, ISOLATED_WORKER,
};
use common::fixtures::{commit_definitions, temp_git_project_with_commit};
use rigger::config::AllowedTimes;
use rigger::contextgraph::TYPE_GATE_VERDICT;
use rigger::eventstore::Event;
use rigger::ledger::{self, HandOver, ReleaseReady};
use rigger::liveness;
use rigger::matters::{self, About, Due, Kind, Length, Matter, Reading, Who};
use rigger::progress::{self, TYPE_SPAWN_LAUNCHED, TYPE_SUPERVISOR_BEAT};
use rigger::questions;
use rigger::run::landing::Shown;
use rigger::spawn;
use serde_json::{json, Value};

const WAY_ON: &str = "the way on";

/// The one agent of the one piece each project here builds.
const AGENT: &str = "solo/implementer#0";

/// The short time each workflow here sets, in seconds, which is not rigger's own.
const SHORT: u64 = 700;

/// The least step past a moment.
const NANO: Duration = Duration::from_nanos(1);

/// A project whose workflow builds the one piece `solo` past the gate `ok`, which runs `check`, and
/// runs the gate `late`, which runs `last`, at the run's end.
fn project(check: &str, last: &str) -> tempfile::TempDir {
    let project = temp_git_project_with_commit();
    let workflow = format!(
        r#"defaults:
  grounder: nop
  allowed_time: {SHORT}
gates:
  ok: {{ run: "{check}", kind: core }}
  late: {{ run: "{last}", kind: deferred }}
stages:
  solo:
    agent: worker
    gates: [ok, late]
    on_pass: merge
"#
    );
    write_scaffold(project.path(), &[("worker", ISOLATED_WORKER)], &workflow);
    commit_definitions(project.path());
    project
}

/// What the current run of a project has on disk at one moment.
struct OnDisk {
    events: Vec<Event>,
    launches: Vec<Event>,
    beats: Vec<SystemTime>,
    touched: BTreeMap<String, SystemTime>,
    allowed: AllowedTimes,
}

impl OnDisk {
    fn read(root: &Path) -> Self {
        let run = current_run_id_of(root).expect("a started run");
        let events = rigger::run::current_run(&read_run_events(root)).into_owned();
        let launches = current_run_progress_events(root, TYPE_SPAWN_LAUNCHED);
        let wave = progress::open_requests(&events, &launches).unwrap();
        // Each marker is read under the root its request recorded, so the reader's own is not asked.
        let touched = liveness::marker_touches(&events, "", &run, &wave);
        let beats = current_run_progress_events(root, TYPE_SUPERVISOR_BEAT);
        let loaded = rigger::config_store::load(root.to_str().unwrap()).unwrap();
        OnDisk {
            beats: liveness::beat_times(&beats),
            touched,
            allowed: AllowedTimes::of(&loaded.workflow.defaults),
            events,
            launches,
        }
    }

    fn last_beat(&self) -> SystemTime {
        *self.beats.last().expect("the supervisor beat")
    }

    /// The newest record of `type_`.
    fn newest(&self, type_: &str) -> &Event {
        let mut events = self.events.iter();
        events
            .rfind(|event| event.type_ == type_)
            .unwrap_or_else(|| panic!("no {type_} on record"))
    }

    /// When the gate `late` last gave its verdict. A driver also records a verdict that names no gate,
    /// once a battery of them is done.
    fn late_answered(&self) -> SystemTime {
        let late = |event: &&Event| {
            event.type_ == TYPE_GATE_VERDICT
                && event
                    .decode::<Value>()
                    .is_some_and(|said| said["gate"] == "late")
        };
        let verdict = self.events.iter().rfind(late);
        verdict.expect("the gate's verdict").recorded_at
    }

    /// The matters at `now`, of the run with the hand-over `release`.
    fn handed_over(
        &self,
        now: SystemTime,
        release: Option<(&ReleaseReady, &Shown)>,
    ) -> Vec<Matter> {
        let waiting = questions::waiting(&self.events);
        matters::of(&Reading {
            events: &self.events,
            waiting: &waiting,
            now,
            touched: &self.touched,
            progress: &self.launches,
            beats: &self.beats,
            release,
            way_on: WAY_ON,
            allowed: self.allowed,
        })
        .unwrap()
    }

    fn matters(&self, now: SystemTime) -> Vec<Matter> {
        self.handed_over(now, None)
    }

    /// The same run with its supervisor beating each 30 s from its last beat until `until`.
    fn driven_until(mut self, until: SystemTime) -> Self {
        while self.last_beat() < until {
            self.beats.push(self.last_beat() + Duration::from_secs(30));
        }
        self
    }
}

/// A matter of nobody's yet, of the short time the project set.
fn nobodys(kind: Kind, about: About, since: SystemTime, commands: &[&str]) -> Matter {
    Matter {
        kind,
        about,
        since,
        who: Who::NobodyYet,
        due: Due {
            at: since + Duration::from_secs(SHORT),
            length: Length::Short,
            of_project: true,
            is_owners: false,
        },
        commands: commands.iter().map(|line| line.to_string()).collect(),
        caution: None,
    }
}

/// That `matter` is the one matter `read` answers a moment before it becomes the owner's, and is his
/// at that moment.
fn assert_owners_from_its_moment(read: impl Fn(SystemTime) -> Vec<Matter>, matter: Matter) {
    let at = matter.due.at;
    assert_eq!(
        read(at - NANO),
        std::slice::from_ref(&matter),
        "before its moment"
    );
    let due = Due {
        is_owners: true,
        ..matter.due
    };
    assert_eq!(read(at), [Matter { due, ..matter }], "at its moment");
}

/// GIVEN a run whose driver was ended while its agent was at work, WHEN its matters are read, THEN
/// there is none while the driver's last beat is 90 s old or less, and past that one matter names the
/// agent, with no sign of life since the latest of that beat, the agent's request and the last touch
/// of its marker, and is the owner's at the project's own short time; a decision made at a terminal
/// moves none of it; there is none while an operator holds the run; and once he lets it go the
/// owner's moment is later by exactly the time it was held.
#[test]
fn a_run_whose_driver_was_ended_mid_agent_is_a_matter_but_while_it_is_held() {
    let project = project("true", "true");
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let ended = a_run_ended_mid_unit(root, scratch.path(), &[], |driver| {
        driver.kill().unwrap();
        driver.wait().unwrap();
    });
    release_the_unit(ended.fake.path());

    let left = OnDisk::read(root);
    let touched: Vec<&str> = left.touched.keys().map(String::as_str).collect();
    assert_eq!(touched, [AGENT], "the host touched its agent's marker");
    let asked = left.newest(spawn::TYPE_SPAWN_REQUESTED).recorded_at;
    let since = asked.max(left.last_beat()).max(left.touched[AGENT]);
    let about = || About::Agents(vec![AGENT.to_string()]);
    let silent = || nobodys(Kind::NoSignOfLife, about(), since, &[WAY_ON]);

    let watched = left.last_beat() + liveness::SUPERVISED_BEAT_GAP;
    assert_eq!(left.matters(watched), [], "a driver is there");
    assert_eq!(left.matters(watched + NANO), [silent()], "none is");
    assert_owners_from_its_moment(|now| left.matters(now), silent());

    emit_decision(root, &json!({"id": "d", "summary": "s"}));
    hold_the_run(root);
    let held = OnDisk::read(root);
    let long_after = since + Duration::from_secs(1_000_000);
    assert_eq!(held.matters(long_after), [], "an operator holds the run");

    run_rigger_ok(root, &["release"]);
    let released = OnDisk::read(root);
    let from = released.newest(rigger::run::TYPE_RUN_HELD).valid_from;
    let to = released.newest(rigger::run::TYPE_RUN_RELEASED).valid_from;
    let held_for = to.duration_since(from).unwrap();
    assert!(!held_for.is_zero(), "the hold took time");
    let mut later = silent();
    later.due.at += held_for;
    assert_owners_from_its_moment(|now| released.matters(now), later);
}

/// GIVEN a run rigger drove from its agent to its hand-over, WHEN its matters are read over what it
/// left on disk at each step, THEN an agent at work under a live driver is none; a long check is
/// rigger's, names its piece and has nothing to run; the gate that failed at the run's end is
/// nobody's yet once no driver is there, from its failing verdict; and once a later start passes that
/// gate the finished work is ready to merge from that pass, with the commands of its hand-over and
/// the caution, and is no matter without a hand-over.
#[test]
fn a_run_rigger_drove_has_the_matter_of_each_step_it_was_left_at() {
    let marks = tempfile::tempdir().unwrap();
    let mark = |name: &str| marks.path().join(name);
    let (checking, checked, mended) = (mark("checking"), mark("checked"), mark("mended"));
    let project = project(
        &format!(
            "touch {}; until [ -e {} ]; do sleep 0.05; done",
            checking.display(),
            checked.display()
        ),
        &format!("test -e {}", mended.display()),
    );
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();

    let (mut at_work, mut in_checks) = (None, None);
    let (out, err, _, _fake) =
        run_on_arms_beside(root, &["run"], scratch.path(), HOLDING_WORKER_ARM, |fake| {
            if at_work.is_none() && unit_started(fake).exists() {
                at_work = Some(OnDisk::read(root));
                release_the_unit(fake);
            }
            if in_checks.is_none() && checking.exists() {
                in_checks = Some(OnDisk::read(root));
                std::fs::write(&checked, "").unwrap();
            }
        });
    let long = Duration::from_secs(3600);
    let later = |left: &OnDisk| left.last_beat() + long * 2;

    let at_work = at_work.expect("the agent was seen at work");
    let now = later(&at_work);
    let at_work = at_work.driven_until(now);
    assert_eq!(at_work.matters(now), [], "a live driver's quiet agent");

    let in_checks = in_checks.expect("the checks were seen running");
    let now = later(&in_checks);
    let in_checks = in_checks.driven_until(now);
    let since = in_checks.newest(ledger::TYPE_UNIT_STATUS).recorded_at;
    let back = in_checks.beats[0];
    let riggers = Matter {
        who: Who::Rigger,
        due: Due {
            at: since.max(back) + long,
            length: Length::Long,
            of_project: false,
            is_owners: false,
        },
        ..nobodys(
            Kind::NothingMoving,
            About::Checks("solo".to_string()),
            since,
            &[],
        )
    };
    assert_owners_from_its_moment(|now| in_checks.matters(now), riggers);

    let failed = OnDisk::read(root);
    let failed_at = failed.late_answered();
    let late = || About::Gates(vec!["late".to_string()]);
    assert_owners_from_its_moment(
        |now| failed.matters(now),
        nobodys(Kind::GateFailed, late(), failed_at, &[]),
    );

    std::fs::write(&mended, "").unwrap();
    let (again, err_again, ok, _fake) =
        run_on_arms(root, &["run"], scratch.path(), HOLDING_WORKER_ARM);
    assert!(
        ok,
        "the mended run ends well: {out}\n{err}\n{again}\n{err_again}"
    );
    let done = OnDisk::read(root);
    let release = ledger::project(&done.events)
        .unwrap()
        .release_ready("the-item", "main", || Some(HandOver::Merge), || None)
        .expect("a finished run is handed over");
    let passed_at = done.late_answered();
    assert!(passed_at > failed_at, "it ran again");
    let commands = ["git switch main", "git merge the-item"];
    let merge = nobodys(Kind::ReadyToMerge, About::Run, passed_at, &commands);
    let merge = Matter {
        due: Due {
            at: merge.since + long,
            length: Length::Long,
            of_project: false,
            ..merge.due
        },
        caution: Some(matters::MERGED_IN_ALTERED_FORM),
        ..merge
    };
    let absent = Shown::NotThere(None);
    let ready = |now| done.handed_over(now, Some((&release, &absent)));
    assert_owners_from_its_moment(ready, merge);
    assert_eq!(done.matters(later(&done)), [], "no hand-over");
}
