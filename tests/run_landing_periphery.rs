//! Periphery for spec 218's landing of a run: the built binary reads a done run in `rigger status`
//! before its work is on its base, once it is there, and once `rigger watch` has found and recorded it,
//! which it does once and for every run not yet found; one recorded by hand, which a run's agent may
//! not do; and the runs with no landing to find.

use crate::common;
use common::cli::{read_run_events, run_rigger, run_rigger_envs, run_rigger_ok, with_run_store};
use common::fixtures::{
    ev, ev_value, git_ok_with_identity, git_out, temp_git_project_with_commit, write_file,
};

use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::driver::SPAWN_ENV;
use rigger::eventstore::{utc, Event, ExpectedRevision};
use rigger::ledger::{TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED};
use rigger::run::stamp::riggers_own;
use rigger::run::{RunStarted, META_RUN_ID, STREAM, TYPE_RUN_STARTED};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// A project on the branch `main`, its store made, and the commit it is at.
fn project() -> (tempfile::TempDir, String) {
    let dir = temp_git_project_with_commit();
    git_ok_with_identity(dir.path(), &["branch", "-M", "main"]);
    common::cli::seed_store(dir.path());
    let start = git_out(dir.path(), &["rev-parse", "HEAD"]);
    (dir, start)
}

/// Commit the file `name` to the branch `on` of `root`, made from `main` where there is none, and
/// answer that commit, `main` checked out again.
fn work_on(root: &Path, on: &str, name: &str) -> String {
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    if common::fixtures::git_answer(root, &["rev-parse", "--verify", "-q", on]).is_none() {
        git(&["branch", on, "main"]);
    }
    git(&["checkout", "-q", on]);
    write_file(&root.join(name), name.as_bytes());
    git(&["add", name]);
    git(&["commit", "-q", "-m", name]);
    git(&["checkout", "-q", "main"]);
    git_out(root, &["rev-parse", on])
}

/// Take the branch `from` into `main` of `root` by a squash, and answer the commit `main` is then at.
fn squash(root: &Path, from: &str) -> String {
    git_ok_with_identity(root, &["merge", "-q", "--squash", from]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
    git_out(root, &["rev-parse", "main"])
}

/// The records of the run `run` on `base`, its item at `start` when it began, whose one piece landed
/// `commit`, or is at work where there is none.
fn run_of(run: &str, base: &str, start: &str, commit: Option<&str>) -> Vec<Event> {
    let started = RunStarted {
        run: run.to_string(),
        spec: format!("specs/{run}.md"),
        base: base.to_string(),
        base_tip: start.to_string(),
        ..Default::default()
    };
    let landed = |commit| ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "u", "commit": commit}));
    let mut events = vec![
        started.to_event().unwrap(),
        ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
    ];
    events.extend(commit.map(landed));
    events
}

/// Append `events` to `root`'s run stream.
fn append(root: &Path, events: &[Event]) {
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, events).unwrap();
    });
}

/// The landing records on `root`'s record: the run each names, its base and commit, and the record.
fn landings(root: &Path) -> Vec<([String; 3], Event)> {
    let of = |event: Event| {
        let landed = event.decode::<Value>()?.get("landed")?.clone();
        let said = |key: &str| landed[key].as_str().unwrap().to_string();
        Some((["run", "base", "commit"].map(said), event))
    };
    let events = read_run_events(root).into_iter();
    (events.filter(|e| e.type_ == TYPE_DECISION_MADE))
        .filter_map(of)
        .collect()
}

/// What `rigger status` says of the landing of `root`'s run, a line each time it does.
fn told(root: &Path) -> Vec<String> {
    let status = run_rigger_ok(root, &["status"]);
    let said = status
        .lines()
        .filter_map(|line| line.strip_prefix("landing: "));
    said.map(str::to_string).collect()
}

/// When git last moved the branch `main` of `root`, as a person is told it.
fn main_moved(root: &Path) -> String {
    let entry = git_out(
        root,
        &["log", "-g", "-1", "--date=unix", "--format=%gd", "main"],
    );
    let secs = entry.trim_start_matches("main@{").trim_end_matches('}');
    utc(UNIX_EPOCH + Duration::from_secs(secs.parse().unwrap()))
}

/// GIVEN a done run, WHEN its work is not on its base, THEN `rigger watch` records nothing and `rigger
/// status` says it was not found and when the base was last brought up to date; WHEN it is there, THEN
/// status says so and records nothing, the first watch records the landing at the base's commit, as
/// rigger's own and that run's, and no later one again; status then tells it by the record's own time,
/// also once the base no longer holds the work; and no list of what agents decided does.
#[test]
fn the_first_watch_to_find_a_done_runs_work_on_its_base_records_the_landing() {
    let (dir, start) = project();
    let root = dir.path();
    let work = work_on(root, "rigger/item/r", "work");
    append(root, &run_of("r", "main", &start, Some(&work)));

    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(landings(root), []);
    let as_of = format!(
        "main was last brought up to date here at {}",
        main_moved(root)
    );
    let not_found = format!("not found on the main line; {as_of}");
    assert_eq!(told(root), [not_found]);

    let landed = squash(root, "rigger/item/r");
    let there = "on main now, and not on record yet: `rigger watch` records it";
    assert_eq!(told(root), [there]);
    assert_eq!(landings(root), [], "status records nothing");

    for look in 0..2 {
        let printed = run_rigger_ok(root, &["watch", "--once"]);
        assert!(!printed.contains("landing"), "{look}: {printed}");
        assert_eq!(landings(root).len(), 1, "{look}");
    }
    let (said, record) = landings(root).remove(0);
    assert_eq!(said, ["r", "main", landed.as_str()]);
    assert_eq!(riggers_own(&record), Some("rigger"));
    assert_eq!(record.meta[META_RUN_ID], "r");
    let found = format!(
        "found at {}, on main at its commit {landed}",
        utc(record.recorded_at)
    );
    assert_eq!(told(root), [found.as_str()]);

    git_ok_with_identity(root, &["reset", "-q", "--hard", &start]);
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(told(root), [found.as_str()], "found stays found");
    assert_eq!(landings(root).len(), 1);
    for listing in [&["peers"][..], &["prime"]] {
        let listed = run_rigger_ok(root, listing);
        assert!(!listed.contains("the whole work of run"), "{listing:?}");
    }
}

/// GIVEN runs whose clone has started another since, WHEN `rigger watch` looks, THEN it records the
/// landing of each done one whose work is on the base it recorded, and of no other: not one whose work
/// is not there, one not done, one on another item, one from before landings were recorded, nor one
/// that left nothing to land.
#[test]
fn a_watch_records_the_landing_of_every_done_run_on_its_own_base() {
    let (dir, start) = project();
    let root = dir.path();
    let works = ["one", "two", "three"].map(|run| {
        let item = format!("rigger/item/{run}");
        work_on(root, &item, run)
    });
    git_ok_with_identity(root, &["branch", "release", &start]);
    let one = squash(root, "rigger/item/one");
    git_ok_with_identity(root, &["checkout", "-q", "release"]);
    git_ok_with_identity(root, &["merge", "-q", "--squash", "rigger/item/two"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
    git_ok_with_identity(root, &["checkout", "-q", "main"]);
    let two = git_out(root, &["rev-parse", "release"]);
    let [first, second, third] = works.each_ref().map(String::as_str);
    let mut before = run_of("before", "main", &start, Some(first));
    before[0].meta.remove("accounts");
    let runs = [
        before,
        run_of("one", "main", &start, Some(first)),
        run_of("two-on-main", "main", &start, Some(second)),
        run_of("two", "release", &start, Some(second)),
        run_of("three", "main", &start, Some(third)),
        run_of("going", "main", &start, None),
        run_of("on-an-item", "rigger/item/one", &start, Some(first)),
        run_of("nothing", "main", &start, Some(&start)),
        run_of("last", "main", &start, None),
    ];
    append(root, &runs.concat());

    run_rigger_ok(root, &["watch", "--once"]);
    let found: Vec<[String; 3]> = landings(root).into_iter().map(|(said, _)| said).collect();
    let expected = [["one", "main", &one], ["two", "release", &two]];
    assert_eq!(found, expected.map(|said| said.map(str::to_string)));
}

/// GIVEN a run with no landing to find, WHEN a person asks `rigger status`, THEN it says so, or
/// nothing while the run is going.
#[test]
fn a_run_with_no_landing_to_find_says_why() {
    let (dir, start) = project();
    let root = dir.path();
    let work = work_on(root, "rigger/item/r", "work");
    let old = |events: Vec<Event>| {
        let mut events = events;
        events[0] = ev_value(TYPE_RUN_STARTED, json!({"run": "old"}));
        events
    };
    let as_of = format!("last brought up to date here at {}", main_moved(root));
    let unknown = "when gone was last brought up to date here is not known";
    // (the case, the run, what is told of its landing)
    let cases = [
        ("going", run_of("a", "main", &start, None), None),
        (
            "from before",
            old(run_of("b", "main", &start, Some(&work))),
            Some("not recorded".to_string()),
        ),
        (
            "nothing to land",
            run_of("c", "main", &start, Some(&start)),
            Some("there was nothing to land".to_string()),
        ),
        (
            "on a base this clone does not hold",
            run_of("d", "gone", &start, Some(&work)),
            Some(format!("cannot tell yet; {unknown}")),
        ),
        (
            "of work this clone does not hold",
            run_of("e", "main", &start, Some("0123456789")),
            Some(format!("cannot tell yet; main was {as_of}")),
        ),
    ];
    for (case, run, line) in cases {
        append(root, &run);
        assert_eq!(told(root), Vec::from_iter(line), "{case}");
    }
}

/// GIVEN a done run whose landing git cannot show, WHEN it is recorded by hand, THEN one that is not a
/// landing, a run's agent's, or of a run that is not on record is refused, saying why, and records
/// nothing; the orchestrator's is recorded, `rigger status` tells it with who recorded it, and `rigger
/// watch` looks for that run no more.
#[test]
fn a_landing_recorded_by_hand_is_told_with_who_recorded_it() {
    let (dir, start) = project();
    let root = dir.path();
    let work = work_on(root, "rigger/item/r-1", "work");
    append(root, &run_of("r-1", "main", &start, Some(&work)));
    let landing = |run: &str| {
        json!({
            "id": "d-landed",
            "summary": "Merged with a fix of its own.",
            "landed": {"run": run, "base": "origin/main", "commit": "abc"},
        })
    };
    let mut no_commit = landing("r-1");
    no_commit["landed"]
        .as_object_mut()
        .unwrap()
        .remove("commit");
    // (the case, the spawn that emits, the record, why it is refused)
    let cases = [
        (
            "an agent's",
            Some("u/implementer#0"),
            landing("r-1"),
            Some("a run's agent made it, and it carries `landed`"),
        ),
        (
            "with no commit",
            None,
            no_commit,
            Some("its `landed` is not a landing"),
        ),
        (
            "of the start of a run's id",
            None,
            landing("r"),
            Some("no run on record that keeps its landing has that whole id (did you mean r-1?)"),
        ),
        ("by hand", None, landing("r-1"), None),
    ];
    for (case, spawn, record, refused) in cases {
        let mut envs = vec![("RIGGER_ORCHESTRATOR", "ann")];
        envs.extend(spawn.map(|spawn| (SPAWN_ENV, spawn)));
        let record = record.to_string();
        let (_, err, ok) = run_rigger_envs(root, &["emit", TYPE_DECISION_MADE, &record], &envs);
        assert_eq!(ok, refused.is_none(), "{case}: {err}");
        assert!(err.contains(refused.unwrap_or_default()), "{case}: {err}");
        let recorded = usize::from(refused.is_none());
        assert_eq!(landings(root).len(), recorded, "{case}");
    }
    let at = utc(landings(root)[0].1.recorded_at);
    let by_hand = format!("recorded by hand by ann at {at}, on origin/main at its commit abc");
    assert_eq!(told(root), [by_hand.as_str()]);

    squash(root, "rigger/item/r-1");
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(landings(root).len(), 1);
    assert_eq!(told(root), [by_hand]);
}

/// GIVEN a done run whose work is on its base and an episode archive that cannot be read, WHEN `rigger
/// watch --once` looks, THEN it still answers, says on stderr that it did not look and why, and records
/// nothing, since whether each run is done is not known; once the archive is gone it records it.
#[test]
fn a_watch_that_cannot_look_says_so_and_still_watches() {
    let (dir, start) = project();
    let root = dir.path();
    let work = work_on(root, "rigger/item/r", "work");
    append(root, &run_of("r", "main", &start, Some(&work)));
    squash(root, "rigger/item/r");
    let archive = common::cli::rigger_file(root, "episodes.db");
    write_file(&archive, b"no archive");

    let (_, err, ok) = run_rigger(root, &["watch", "--once"]);
    assert!(ok, "{err}");
    let said = "rigger: watch: landings not looked for: the episode archive ";
    let lines: Vec<&str> = err.lines().filter(|line| line.starts_with(said)).collect();
    assert_eq!(lines.len(), 1, "{err}");
    assert_eq!(landings(root), []);

    std::fs::remove_file(&archive).unwrap();
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(landings(root).len(), 1);
}
