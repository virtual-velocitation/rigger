//! Periphery for spec 322, A PROJECT SETS THE TWO ALLOWED TIMES: a project whose on-disk
//! `.rigger/workflow.yml` declares the keys passes the built `rigger validate`, and the whole
//! configuration loaded from it answers the times.
//!
//! NOT OWNED HERE: the table of the cases of one time (`rigger-config-files`' `config_store.rs`
//! tests), and any reader of the times (spec 322's other criteria).

use std::time::Duration;

use crate::common;

use common::cli::{run_rigger_ok, temp_project, write_scaffold};
use rigger::config::{AllowedTime, AllowedTimes};
use rigger::watch::{DEAD_DRIVER_HEARTBEAT_BOUND, DEAD_DRIVER_QUIET_BOUND};

/// Given a project that declares one allowed time or both, when the operator runs
/// `rigger validate`, then it exits 0, and the loaded project answers each declared time as its
/// own number and the other as rigger's.
#[test]
fn a_project_declaring_its_allowed_times_validates_and_loads_them() {
    let projects = |secs| AllowedTime {
        time: Duration::from_secs(secs),
        of_project: true,
    };
    let riggers = |time| AllowedTime {
        time,
        of_project: false,
    };
    // (the declared keys, the short time, the long time)
    let cases = [
        (
            "allowed_time: 7",
            projects(7),
            riggers(DEAD_DRIVER_QUIET_BOUND),
        ),
        (
            "allowed_time_long: 11",
            riggers(DEAD_DRIVER_HEARTBEAT_BOUND),
            projects(11),
        ),
        (
            "allowed_time: 7, allowed_time_long: 11",
            projects(7),
            projects(11),
        ),
    ];
    let dir = temp_project();
    let root = dir.path();
    for (keys, short, long) in cases {
        write_scaffold(
            root,
            &[("worker", "---\nid: worker\n---\nBuild it.\n")],
            &format!("defaults: {{ {keys} }}\nstages:\n  build:\n    agent: worker\n"),
        );
        run_rigger_ok(root, &["validate"]);
        let loaded = rigger::config_store::load(root.to_str().unwrap()).expect(keys);
        assert_eq!(
            AllowedTimes::of(&loaded.workflow.defaults),
            AllowedTimes { short, long },
            "{keys}"
        );
    }
}
