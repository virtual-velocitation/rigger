//! Periphery for spec 218's landing of a run: the built binary reads a done run in `rigger status`
//! before its work is on its base, once it is there, and once `rigger watch` has found and recorded it,
//! which it does once and for every run not yet found, another clone's and one whose plan a reset moved
//! to the archive included, and only once every piece's work is there; one recorded by hand, which a
//! run's agent may not do; the commit of the base each landing names for each of the run's pieces (spec
//! 221); the runs with no landing to find; that `rigger status` and the dashboard
//! offer a done run for release no longer once its landing is on record (spec 311), and `rigger run`
//! given again on it hands it over no longer once it has landed (spec 318); and that a run
//! in a repository with no remote is landed by the commands it hands over, and each run is handed over
//! for the base its start names (spec 231).

use crate::common;
use common::cli::{
    clone_at, current_run_id_of, fake_claude_env, install_fake_claude, lines_of, path_without,
    pin_identity, read_run_events, rigger_command, rigger_file, run_rigger, run_rigger_envs,
    run_rigger_ok, run_stream_identity, served_state, spawn_streaming_watch, stamps, this_host,
    with_run_store, write_spec_project, write_store_conn, REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::episodes::{move_the_archive_aside, EpisodeArchive};
use common::fixtures::{
    add_origin_main, commit_definitions, ev, ev_value, git_answer, git_ok_with_identity, git_out,
    stamped, temp_git_project_with_commit, wait_until_for, write_file, OwnedChild,
};
use common::served::{http_answer, served_ok_json, started_dash, EPHEMERAL_DASH};

use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::driver::SPAWN_ENV;
use rigger::eventstore::{utc, Event, ExpectedRevision};
use rigger::ledger::{
    TYPE_DAG_RECORDED, TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use rigger::registry;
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
    if git_answer(root, &["rev-parse", "--verify", "-q", on]).is_none() {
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

/// GIVEN a done run whose work is on its base and an episode archive that cannot be read or is another
/// log's, WHEN `rigger watch --once` looks, THEN it still answers, says on stderr that it did not look
/// and why, at each look, and records nothing, since whether each run is done is not known; once the
/// archive is moved aside the next look records it and says nothing of it; and once it is recorded no
/// look reads an archive, so none says anything of one put there again.
#[test]
fn a_watch_that_cannot_look_says_so_and_still_watches() {
    for kind in EpisodeArchive::EACH {
        let (dir, start) = project();
        let root = dir.path();
        let work = work_on(root, "rigger/item/r", "work");
        append(root, &run_of("r", "main", &start, Some(&work)));
        let landed = squash(root, "rigger/item/r");
        let look = || {
            let (_, err, ok) = run_rigger(root, &["watch", "--once"]);
            assert!(ok, "{kind:?}: {err}");
            let said = err.lines().filter(|line| line.contains("archive"));
            said.map(str::to_string).collect::<Vec<_>>()
        };
        let archive = kind.stands_beside(root);
        let why = kind.words(&archive.canonicalize().unwrap());
        for _ in 0..2 {
            let not_looked = format!("rigger: watch: landings not looked for: {why}");
            assert_eq!(look(), [not_looked], "{kind:?}");
            assert_eq!(landings(root), [], "{kind:?}");
        }

        let _aside = move_the_archive_aside(root);
        assert_eq!(look(), [""; 0], "{kind:?}: moved aside");
        let said: Vec<[String; 3]> = landings(root).into_iter().map(|(said, _)| said).collect();
        let found = [["r", "main", &landed].map(str::to_string)];
        assert_eq!(said, found, "{kind:?}: moved aside");

        kind.stands_beside(root);
        assert_eq!(look(), [""; 0], "{kind:?}: no run is awaited");
    }
}

/// GIVEN a watch already running beside an episode archive that cannot be read or is another log's, and a
/// done run whose work is on its base, WHEN it has said at two polls why it did not look, THEN nothing is
/// recorded and the archive's file is as it was; WHEN the archive is moved aside, THEN that same watch
/// records the landing, having said nothing else of the archive.
#[test]
fn a_running_watch_records_the_landing_once_the_archive_is_moved_aside() {
    for kind in EpisodeArchive::EACH {
        let (dir, start) = project();
        let root = dir.path();
        let work = work_on(root, "rigger/item/r", "work");
        append(root, &run_of("r", "main", &start, Some(&work)));
        let landed = squash(root, "rigger/item/r");
        let archive = kind.stands_beside(root);
        let as_it_was = std::fs::read(&archive).unwrap();
        let why = kind.words(&archive.canonicalize().unwrap());
        let not_looked = format!("rigger: watch: landings not looked for: {why}");

        let mut watch = OwnedChild::new(spawn_streaming_watch(root));
        let _printed = lines_of(watch.child().stdout.take().unwrap());
        let said = lines_of(watch.child().stderr.take().unwrap());
        for _ in 0..2 {
            let of_the_archive = || loop {
                let line = said.recv_timeout(Duration::from_secs(30));
                let line = line.expect("the watch says at each poll why it did not look");
                if line.contains("archive") {
                    return line;
                }
            };
            assert_eq!(of_the_archive(), not_looked, "{kind:?}");
        }
        assert_eq!(landings(root), [], "{kind:?}");

        let aside = move_the_archive_aside(root);
        let moved = std::fs::read(aside.path().join("episodes.db")).unwrap();
        assert!(moved == as_it_was, "{kind:?}: a poll changed the archive");
        let recorded = wait_until_for(1200, || !landings(root).is_empty());
        assert_eq!(watch.child().try_wait().unwrap(), None, "it still watches");
        assert!(recorded, "{kind:?}: the running watch records it");
        let found: Vec<[String; 3]> = landings(root).into_iter().map(|(said, _)| said).collect();
        assert_eq!(found, [["r", "main", &landed].map(str::to_string)]);
        let others = |line: &String| line.contains("archive") && *line != not_looked;
        let others: Vec<String> = said.try_iter().filter(others).collect();
        assert_eq!(others, [""; 0], "{kind:?}: moved aside");
    }
}

/// GIVEN a done run of two pieces on a remote's branch and a watch already running, WHEN the remote takes
/// one piece, THEN status says it cannot tell yet, and a watch records nothing; WHEN it takes the other,
/// THEN nothing changes until this clone fetches it, and then the running watch records the landing at
/// the remote branch's commit. Until it is found status says when this clone last fetched that branch,
/// a fetch that found nothing new included.
#[test]
fn a_running_watch_records_the_landing_once_every_pieces_work_is_fetched() {
    let (dir, start) = project();
    let root = dir.path();
    let remote = tempfile::tempdir().unwrap();
    add_origin_main(root, remote.path());
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    let [a, b] = ["a", "b"].map(|piece| work_on(root, "rigger/item/r", piece));
    let mut run = run_of("r", "origin/main", &start, Some(&a));
    let second = json!({"id": "v", "commit": b});
    run.push(ev(TYPE_UNIT_STARTED, r#"{"id":"v"}"#));
    run.push(ev_value(TYPE_UNIT_INTEGRATED, second));
    append(root, &run);
    // The remote takes `piece` as a commit of its own; named by its path, a push moves no `origin/main`.
    let url = remote.path().to_str().unwrap();
    let take = |piece: &str| {
        git(&["checkout", "-q", "main"]);
        git(&["cherry-pick", "-x", piece]);
        git(&["push", "-q", url, "main:main"]);
        git_out(root, &["rev-parse", "main"])
    };
    // Fetch, and date the fetch `ahead` seconds from now, past every time git keeps of a move.
    let now = std::time::SystemTime::now();
    let fetch = |ahead: u64| {
        git(&["fetch", "-q", "origin"]);
        let fetched = std::fs::File::options()
            .append(true)
            .open(root.join(".git/FETCH_HEAD"))
            .unwrap();
        let at = now + Duration::from_secs(ahead);
        fetched.set_modified(at).unwrap();
        format!(
            "origin/main was last brought up to date here at {}",
            utc(at)
        )
    };
    let mut watch = OwnedChild::new(spawn_streaming_watch(root));

    let as_of = fetch(1000);
    assert_eq!(
        told(root),
        [format!("not found on the main line; {as_of}")],
        "a fetch that found nothing new"
    );

    take(&a);
    let as_of = fetch(2000);
    let cannot_tell = [format!("cannot tell yet; {as_of}")];
    assert_eq!(told(root), cannot_tell, "one piece of two");
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(landings(root), [], "one piece of two");

    let whole = take(&b);
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(told(root), cannot_tell, "not fetched yet");
    assert_eq!(landings(root), [], "not fetched yet");

    fetch(3000);
    let recorded = wait_until_for(1200, || !landings(root).is_empty());
    assert_eq!(watch.child().try_wait().unwrap(), None, "it still watches");
    assert!(recorded, "the running watch records it");
    let said: Vec<[String; 3]> = landings(root).into_iter().map(|(said, _)| said).collect();
    assert_eq!(said, [["r", "origin/main", &whole].map(str::to_string)]);
}

/// The one landing on `root`'s record: the base's commit it names, and each piece it names with the
/// commit that brought it, in its order.
fn brought(root: &Path) -> (String, Vec<[String; 2]>) {
    let [(said, record)] = <[_; 1]>::try_from(landings(root)).expect("one landing");
    let landed = record.decode::<Value>().unwrap()["landed"].clone();
    let pieces = landed
        .get("pieces")
        .map(|pieces| pieces.as_array().unwrap());
    let said_of = |piece: &Value| ["unit", "commit"].map(|key| piece[key].as_str().unwrap().into());
    let pieces = pieces.into_iter().flatten().map(said_of).collect();
    (said[2].clone(), pieces)
}

/// GIVEN a done run of three pieces, the last of which rewrote the line of the first, WHEN the base
/// takes them by a squash of the run, by one for each piece, by a merge commit or by a fast-forward, and
/// then moves on and rewrites them, THEN the landing `rigger watch` records names, for each piece in the
/// order they landed, the commit of the base that brought it; and WHEN this clone lacks the commit a
/// piece was made on, THEN the landing is recorded all the same and names none.
#[test]
fn a_landing_names_the_commit_that_brought_each_piece() {
    const ITEM: &str = "rigger/item/r";
    type Land<'a> = &'a dyn Fn(&Path, &[String; 3]) -> [String; 3];
    let whole = |root: &Path, how: &[&str]| {
        git_ok_with_identity(root, &[&["merge", "-q"], how, &[ITEM]].concat());
    };
    let at_main = |root: &Path| git_out(root, &["rev-parse", "main"]);
    let squashed: Land = &|root, _| {
        let landed = squash(root, ITEM);
        [(); 3].map(|_| landed.clone())
    };
    let each: Land = &|root, pieces| {
        pieces.each_ref().map(|piece| {
            git_ok_with_identity(root, &["cherry-pick", "--no-commit", piece]);
            git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
            at_main(root)
        })
    };
    let merged: Land = &|root, _| {
        whole(root, &["--no-ff", "-m", "land"]);
        [(); 3].map(|_| at_main(root))
    };
    let forwarded: Land = &|root, pieces| {
        whole(root, &["--ff-only"]);
        pieces.clone()
    };
    // (the case, how the base takes the run, whether this clone holds what the second was made on)
    let cases = [
        ("a squash of the run", squashed, true),
        ("a squash a piece", each, true),
        ("a merge", merged, true),
        ("a fast-forward", forwarded, true),
        ("made on a commit this clone lacks", squashed, false),
    ];
    for (case, land, held) in cases {
        let (dir, start) = project();
        let root = dir.path();
        let write = |file: &str, text: &str| {
            write_file(&root.join(file), text.as_bytes());
            git_ok_with_identity(root, &["add", file]);
            git_ok_with_identity(root, &["commit", "-q", "-m", text]);
            git_out(root, &["rev-parse", "HEAD"])
        };
        git_ok_with_identity(root, &["checkout", "-q", "-b", ITEM]);
        let pieces = [("a", "first\n"), ("b", "second\n"), ("a", "third\n")];
        let pieces = pieces.map(|(file, text)| write(file, text));
        git_ok_with_identity(root, &["checkout", "-q", "main"]);
        if case != "a fast-forward" {
            write("apart", "the base moves on\n");
        }

        let mut run = run_of("r", "main", &start, None);
        run.truncate(1);
        let lacked = "0123456789abcdef0123456789abcdef01234567".to_string();
        let second_on = if held { &pieces[0] } else { &lacked };
        let made_on = [&start, second_on, &pieces[1]];
        for ((unit, commit), made_on) in ["u", "v", "w"].iter().zip(&pieces).zip(made_on) {
            let evidence = json!({"sha": commit, "pre_merge": made_on});
            let merge = json!({"id": unit, "status": "integrate-landed", "attempt": 0, "evidence": evidence});
            let landed = json!({"id": unit, "commit": commit});
            run.push(ev_value(TYPE_UNIT_STARTED, json!({"id": unit})));
            run.push(ev_value(TYPE_UNIT_STATUS, merge));
            run.push(ev_value(TYPE_UNIT_INTEGRATED, landed));
        }
        append(root, &run);
        let places = land(root, &pieces);
        write("a", "the base rewrites it\n");
        write("b", "and this too\n");

        run_rigger_ok(root, &["watch", "--once"]);
        let named = ["u", "v", "w"].map(str::to_string).into_iter().zip(places);
        let named: Vec<[String; 2]> = named.map(|(unit, place)| [unit, place]).collect();
        let named = if held { named } else { vec![] };
        assert_eq!(brought(root), (at_main(root), named), "{case}");
    }
}

/// GIVEN a finished `rigger run` of two pieces, the second of which changed the file the first wrote,
/// WHEN the base takes the whole item in one squash, THEN the landing `rigger watch` records names that
/// commit for both, the first as the second brought it.
#[test]
fn a_squash_of_a_finished_run_is_named_for_each_of_its_pieces() {
    let dir = on_trunk("the work", &[]);
    let root = dir.path();
    add_piece_more(root, "[solo]");
    finished(root, &[], &[]);
    let work = git_out(root, &["show", "rigger/item/x:work.txt"]);
    assert_eq!(work, "work\nwork", "premise: each piece added its line");

    git_ok_with_identity(root, &["merge", "-q", "--squash", "rigger/item/x"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
    let landed = git_out(root, &["rev-parse", "trunk"]);
    run_rigger_ok(root, &["watch", "--once"]);
    let named = ["solo", "more"].map(|unit| [unit.to_string(), landed.clone()]);
    assert_eq!(brought(root), (landed.clone(), named.to_vec()));
}

/// GIVEN a finished `rigger run` of two pieces at work side by side, so the second to land merged the
/// first, WHEN the base takes the item by a squash, by one for each piece, by a merge commit or by a
/// fast-forward, and, another run started since, `rigger reset --runs` has moved the finished one's plan
/// to the archive before any watch looked, THEN the landing `rigger watch` then records names, in the order they landed, the commit of
/// the base that brought each: of a fast-forward, the second's own merge for both.
#[test]
fn pieces_that_ran_side_by_side_are_each_named_after_a_reset() {
    const ITEM: &str = "rigger/item/x";
    // Each piece writes a file of its own, once both are at work.
    const ARM: &str = r#"  *"Do the unit."*)
    unit="${RIGGER_SPAWN%%/*}"
    touch "$here/$unit.began"
    tries=0
    until [ -e "$here/solo.began" ] && [ -e "$here/more.began" ]; do
        tries=$((tries + 1))
        [ "$tries" -lt 600 ] || exit 1
        sleep 0.1
    done
    echo work > "$unit.txt"
    ;;
"#;
    let taken = |root: &Path, how: &[&str], what: &str| {
        git_ok_with_identity(root, &[&["merge", "-q"], how, &[what]].concat());
        git_out(root, &["rev-parse", "trunk"])
    };
    let squashed = |root: &Path, what: &str| {
        taken(root, &["--squash"], what);
        git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
        git_out(root, &["rev-parse", "trunk"])
    };
    type Land<'a> = &'a dyn Fn(&Path, &str) -> [String; 2];
    // (the case, how the base takes the item, given what the first piece landed as: what brought each)
    let cases: [(&str, Land); 4] = [
        ("a squash of the run", &|root, _| {
            let landed = squashed(root, ITEM);
            [landed.clone(), landed]
        }),
        ("a squash a piece", &|root, first| {
            [squashed(root, first), squashed(root, ITEM)]
        }),
        ("a merge", &|root, _| {
            let landed = taken(root, &["--no-ff", "-m", "land"], ITEM);
            [landed.clone(), landed]
        }),
        ("a fast-forward", &|root, _| {
            let landed = taken(root, &["--ff-only"], ITEM);
            [landed.clone(), landed]
        }),
    ];
    for (case, land) in cases {
        let dir = on_trunk("the work", &[]);
        let root = dir.path();
        add_piece_more(root, "[]");
        finished_on(root, ARM, &[], &[]);
        let first = git_out(root, &["rev-parse", &format!("{ITEM}^2")]);
        let landed_first = |unit: &str| {
            let file = format!("{first}:{unit}.txt");
            git_answer(root, &["show", &file]).is_some()
        };
        let order = match ["solo", "more"].map(landed_first) {
            [true, false] => ["solo", "more"],
            [false, true] => ["more", "solo"],
            held => panic!("premise, {case}: the second merged the first alone: {held:?}"),
        };

        let places = land(root, &first);
        // A reset archives the plan of a run its clone has started another after.
        let (path, host) = (clone_at(root).0, this_host());
        let whose = ["last", path.as_str(), host.as_str(), "ann"];
        append(
            root,
            &stamped_as(run_of("last", "trunk", &first, None), whose),
        );
        run_rigger_ok(root, &["reset", "--runs"]);
        let kept = read_run_events(root);
        let planned = kept.iter().any(|e| e.type_ == TYPE_DAG_RECORDED);
        assert!(!planned, "premise, {case}: the plan is in the archive");
        assert_eq!(landings(root), [], "{case}");

        run_rigger_ok(root, &["watch", "--once"]);
        let named = order.map(str::to_string).into_iter().zip(places);
        let named: Vec<[String; 2]> = named.map(|(unit, place)| [unit, place]).collect();
        let at = git_out(root, &["rev-parse", "trunk"]);
        assert_eq!(brought(root), (at, named), "{case}");
    }
}

/// A project, the commit it is at, and a directory holding a clone of it, `ran`, on the same record.
fn two_clones() -> (tempfile::TempDir, String, tempfile::TempDir) {
    let (dir, start) = project();
    pin_identity(dir.path(), "one-project");
    let beside = clone_beside(dir.path());
    (dir, start, beside)
}

/// A directory holding a clone, `ran`, of the project at `root`, on the same record.
fn clone_beside(root: &Path) -> tempfile::TempDir {
    let beside = tempfile::tempdir().unwrap();
    let from = root.to_str().unwrap();
    git_ok_with_identity(beside.path(), &["clone", "-q", from, "ran"]);
    let ran = beside.path().join("ran");
    std::fs::create_dir_all(ran.join(".rigger")).unwrap();
    pin_identity(&ran, &run_stream_identity(root));
    let record = rigger_file(root, "events.db");
    write_store_conn(&ran, &format!("sqlite:{}", record.display()));
    beside
}

/// `run`, each record stamped as made by the run, clone, host and person `whose` names.
fn stamped_as(run: Vec<Event>, whose: [&str; 4]) -> Vec<Event> {
    run.into_iter().map(|e| stamped(e, whose)).collect()
}

/// GIVEN two clones of a project on one record, one with a done run its own base has not got the work of,
/// WHEN the other's watch finds that work on the base in its repository, THEN it records the landing as
/// the first clone's run's and rigger's own, and status in the first tells it, though its base stands
/// where it stood.
#[test]
fn a_watch_records_the_landing_of_another_clones_run() {
    let (dir, start, beside) = two_clones();
    let watching = dir.path();
    let ran = beside.path().join("ran");
    let ran = ran.as_path();

    let work = work_on(ran, "rigger/item/r", "work");
    let (path, host) = (clone_at(ran).0, this_host());
    let whose = ["r", path.as_str(), host.as_str(), "ann"];
    let run = run_of("r", "main", &start, Some(&work));
    append(watching, &stamped_as(run, whose));
    git_ok_with_identity(ran, &["push", "-q", "origin", "rigger/item/r"]);
    let landed = squash(watching, "rigger/item/r");
    let not_found = format!(
        "not found on the main line; main was last brought up to date here at {}",
        main_moved(ran)
    );
    assert_eq!(told(ran), [not_found]);

    run_rigger_ok(watching, &["watch", "--once"]);
    let (said, record) = landings(watching).remove(0);
    assert_eq!(said, ["r", "main", landed.as_str()]);
    assert_eq!(stamps(&record), whose.map(Some));
    assert_eq!(riggers_own(&record), Some("rigger"));
    assert_eq!(git_out(ran, &["rev-parse", "main"]), start);
    let found = format!(
        "found at {}, on main at its commit {landed}",
        utc(record.recorded_at)
    );
    assert_eq!(told(ran), [found]);
}

/// GIVEN two ended runs whose landed work is on their base, one done and one that planned a piece it never
/// landed, WHEN `rigger reset --runs` has moved their plans to the archive, THEN a watch still records
/// the landing of the done one, and none of the other.
#[test]
fn a_run_whose_plan_was_archived_is_still_judged_done_by_it() {
    let (dir, start) = project();
    let root = dir.path();
    let work = work_on(root, "rigger/item/r", "work");
    let landed = squash(root, "rigger/item/r");
    let planned = |run: &str, units: Value| {
        let mut events = run_of(run, "main", &start, Some(&work));
        events.insert(1, ev_value(TYPE_DAG_RECORDED, json!({"units": units})));
        events
    };
    let runs = [
        planned("unfinished", json!(["u", "u-2"])),
        planned("done", json!(["u"])),
        run_of("last", "main", &start, None),
    ];
    append(root, &runs.concat());
    run_rigger_ok(root, &["reset", "--runs"]);
    let kept = read_run_events(root);
    assert!(
        kept.iter().all(|e| e.type_ != TYPE_DAG_RECORDED),
        "premise: the plans are in the archive"
    );
    assert_eq!(landings(root), []);

    run_rigger_ok(root, &["watch", "--once"]);
    let said: Vec<[String; 3]> = landings(root).into_iter().map(|(said, _)| said).collect();
    assert_eq!(said, [["done", "main", &landed].map(str::to_string)]);
}

/// The handoff `rigger status` prints of a done run `r` of one piece on `main`, in a project with no
/// remote.
const OFFER: [&str; 4] = [
    "release-ready: run branch \"rigger/item/r\" is ready to merge into \"main\" \
     (1 unit integrated)",
    "  git switch main",
    "  git merge rigger/item/r",
    "  open questions about its spec: none",
];

/// The command the console offers to release that run with.
const OFFERED_COMMAND: &str = "git switch main\ngit merge rigger/item/r";

/// [`OFFER`] and [`OFFERED_COMMAND`] of that run in a project with a remote.
const PUSHED: [&str; 4] = [
    "release-ready: run branch \"rigger/item/r\" is ready to open a PR to \"main\" \
     (1 unit integrated)",
    "  git push origin rigger/item/r:pr/r-r",
    "  gh pr create --base main --head pr/r-r",
    "  open questions about its spec: none",
];
const PUSHED_COMMAND: &str =
    "git push origin rigger/item/r:pr/r-r\ngh pr create --base main --head pr/r-r";

/// The ready-to-release handoff `rigger status` prints of `root`'s run, which closes what it says.
fn status_offers(root: &Path) -> Vec<String> {
    let status = run_rigger_ok(root, &["status"]);
    let offer = status
        .lines()
        .skip_while(|line| !line.starts_with("release-ready:"));
    offer.map(str::to_string).collect()
}

/// The command the console offers to release `root`'s run with: as the dash of that project serves
/// it, and as a dash of another project serves it for that one, attached. Its record is in the clone
/// at `holder`.
fn console_offers(root: &Path, holder: &Path) -> [Option<String>; 2] {
    let command = |state: Value| Some(state.get("release_ready")?["pr_command"].as_str()?.into());
    let state = tempfile::tempdir().unwrap();
    let instance = registry::Instance {
        project: run_stream_identity(root),
        root: root.to_string_lossy().into_owned(),
        store: registry::StoreIdentity::Local {
            path: rigger_file(holder, "events.db")
                .to_string_lossy()
                .into_owned(),
        },
        heartbeat_ms: registry::now_ms(),
        writer: registry::Writer::Driver,
    };
    registry::write(&registry::instances_dir(state.path()), &instance).unwrap();
    let other = temp_git_project_with_commit();
    let dash = rigger_command(other.path(), &EPHEMERAL_DASH, &[], state.path());
    let (_dash, served) = started_dash(dash);
    let view = format!("/api/state?instance={}", instance.id());
    let attached = served_ok_json(&view, http_answer(&served, &view));
    [command(served_state(root)), command(attached)]
}

/// Record the landing of the run `run` by hand, from the clone at `root`.
fn record_by_hand(root: &Path, run: &str) {
    let record = json!({
        "id": format!("d-{run}"),
        "summary": "Merged with a fix of its own.",
        "landed": {"run": run, "base": "main", "commit": "abc"},
    });
    let record = record.to_string();
    run_rigger_ok(root, &["emit", TYPE_DECISION_MADE, &record]);
}

/// GIVEN a done run whose work git does not show on its base, THEN `rigger status` and the console,
/// attached to the project or serving it, offer it for release, a landing on record of another run
/// notwithstanding; WHEN its own is recorded by hand, or found by rigger and then gone from the base,
/// THEN neither offers it.
#[test]
fn a_run_whose_landing_is_on_record_is_offered_for_release_no_more() {
    let found_by_rigger = |root: &Path, start: &str| {
        squash(root, "rigger/item/r");
        run_rigger_ok(root, &["watch", "--once"]);
        git_ok_with_identity(root, &["reset", "-q", "--hard", start]);
    };
    // (the case, the run whose landing is recorded by hand, none where rigger finds the run's own,
    // whether the run is offered then)
    let cases = [
        ("of another run", Some("r-0"), true),
        ("recorded by hand", Some("r"), false),
        ("found by rigger", None, false),
    ];
    for (case, recorded_by_hand, still_offered) in cases {
        let (dir, start) = project();
        let root = dir.path();
        let work = work_on(root, "rigger/item/r", "work");
        append(root, &run_of("r-0", "main", &start, Some(&start)));
        append(root, &run_of("r", "main", &start, Some(&work)));

        let command = || Some(OFFERED_COMMAND.to_string());
        assert_eq!(status_offers(root), OFFER, "{case}: none on record");
        assert_eq!(console_offers(root, root), [command(), command()], "{case}");

        match recorded_by_hand {
            Some(run) => record_by_hand(root, run),
            None => found_by_rigger(root, &start),
        }
        assert_eq!(landings(root).len(), 1, "{case}");
        let (printed, served) = match still_offered {
            true => (OFFER.to_vec(), [command(), command()]),
            false => (Vec::new(), [None, None]),
        };
        assert_eq!(status_offers(root), printed, "{case}");
        assert_eq!(console_offers(root, root), served, "{case}");
    }
}

/// GIVEN two clones of a project on one record, each with a done run git does not show on its base, WHEN
/// one records by hand the landing of the other's run, which is then no record of that run's own, THEN
/// neither `rigger status` nor the console offers that run for release, and both still offer its own.
/// Each is offered as its own clone is, the cloned one alone having a remote.
#[test]
fn a_landing_recorded_in_another_clone_takes_the_offer_back() {
    let (dir, start, beside) = two_clones();
    let recording = dir.path();
    let ran = beside.path().join("ran");
    let ran = ran.as_path();
    let host = this_host();
    for (root, run) in [(ran, "r"), (recording, "r-2")] {
        let work = work_on(root, &format!("rigger/item/{run}"), "work");
        let path = clone_at(root).0;
        let whose = [run, path.as_str(), host.as_str(), "ann"];
        let events = run_of(run, "main", &start, Some(&work));
        append(recording, &stamped_as(events, whose));
    }
    let command = || Some(PUSHED_COMMAND.to_string());
    assert_eq!(status_offers(ran), PUSHED);
    assert_eq!(console_offers(ran, recording), [command(), command()]);
    let own = (
        status_offers(recording),
        console_offers(recording, recording),
    );
    assert_eq!(own.0.len(), OFFER.len());
    assert!(own.1.iter().all(Option::is_some), "{:?}", own.1);

    record_by_hand(recording, "r");
    let (_, record) = landings(recording).remove(0);
    assert_ne!(stamps(&record)[1], Some(clone_at(ran).0.as_str()));
    assert_eq!(status_offers(ran), [""; 0]);
    assert_eq!(console_offers(ran, recording), [None, None]);
    let still = (
        status_offers(recording),
        console_offers(recording, recording),
    );
    assert_eq!(still, own);
}

/// A project with no remote on its one branch `trunk`, whose spec `specs/x.md` has the one criterion
/// `criterion`, all of it committed, in which each of `git` was then run.
fn on_trunk(criterion: &str, git: &[&[&str]]) -> tempfile::TempDir {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    git_ok_with_identity(root, &["branch", "-M", "trunk"]);
    let workflow = &REVIEWLESS_GIT_UNIT_WORKFLOW;
    write_spec_project(
        root,
        &[("worker", workflow.worker)],
        &format!("{}    coverage: {criterion}\n", workflow.body),
        "specs/x.md",
        &format!("# X\n\n## Done when\n\n- [ ] {criterion}\n"),
    );
    commit_definitions(root);
    for args in git {
        git_ok_with_identity(root, args);
    }
    dir
}

/// Commit to the workflow of `root` ([`on_trunk`]) a second piece, `more`, which waits for `needs`.
fn add_piece_more(root: &Path, needs: &str) {
    let workflow = rigger_file(root, "workflow.yml");
    let more = format!(
        "  more:\n    agent: worker\n    needs: {needs}\n    gates: [ok]\n    on_pass: merge\n"
    );
    let stages = std::fs::read_to_string(&workflow).unwrap() + &more;
    std::fs::write(&workflow, stages).unwrap();
    commit_definitions(root);
}

/// What `rigger run specs/x.md` of `root` prints, given `args` and `envs` too and no `cargo` on `PATH`,
/// once each of its pieces has added a line to `work.txt` and it has finished.
fn finished(root: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
    const ARM: &str = "  *\"Do the unit.\"*)\n    echo 'work' >> work.txt\n    ;;\n";
    finished_on(root, ARM, args, envs)
}

/// [`finished`], each of the run's pieces doing what the arm `arm` ([`install_fake_claude`]) says.
fn finished_on(root: &Path, arm: &str, args: &[&str], envs: &[(&str, &str)]) -> String {
    let scratch = tempfile::tempdir().unwrap();
    let (fake, _) = install_fake_claude(arm);
    let path = format!(
        "{}:{}",
        fake.path().join("bin").display(),
        path_without("cargo")
    );
    let envs = [&fake_claude_env(&path, scratch.path())[..], envs].concat();
    let args = [&["run", "specs/x.md"], args].concat();
    let (ended, err, ok) = run_rigger_envs(root, &args, &envs);
    assert!(ok, "the run succeeds; stderr: {err}\nstdout: {ended}");
    ended
}

/// The commands the hand-over in `printed` gives, each as a person would type it.
fn commands(printed: &str) -> Vec<String> {
    let lines = printed.lines();
    let handed = lines.skip_while(|line| !line.starts_with("release-ready:"));
    let commands = handed.filter_map(|line| line.strip_prefix("  "));
    let commands = commands.filter(|line| line.starts_with("git ") || line.starts_with("gh "));
    commands.map(str::to_string).collect()
}

/// Run each of the git `commands` in `root` as it stands.
fn run_as_they_stand(root: &Path, commands: &[String]) {
    for command in commands {
        let args: Vec<&str> = command.split(' ').skip(1).collect();
        git_ok_with_identity(root, &args);
    }
}

/// GIVEN a repository with no remote whose one branch is `trunk`, WHEN `rigger run` is started there
/// with no `--base` and no `cargo` on `PATH` and finishes, THEN its end, `rigger status` and the
/// dashboard's state give the same commands; WHEN those are run as they stand, on `trunk` or on a
/// branch the person moved to since, THEN the work is on `trunk`, `rigger status` tells the landing,
/// and neither it nor the dashboard hands the run over any more (spec 231).
#[test]
fn a_run_with_no_remote_is_landed_by_the_commands_it_hands_over() {
    const COMMANDS: [&str; 2] = ["git switch trunk", "git merge rigger/item/x"];
    for moved_on in [false, true] {
        let dir = on_trunk("the work", &[]);
        let root = dir.path();
        let ended = finished(root, &[], &[]);

        assert_eq!(commands(&ended), COMMANDS, "the end of the run: {ended}");
        assert_eq!(commands(&run_rigger_ok(root, &["status"])), COMMANDS);
        assert_eq!(
            served_state(root)["release_ready"]["pr_command"],
            COMMANDS.join("\n")
        );
        assert_eq!(told(root).len(), 1);
        assert!(told(root)[0].starts_with("not found"), "{:?}", told(root));

        if moved_on {
            git_ok_with_identity(root, &["checkout", "-q", "-b", "elsewhere"]);
        }
        run_as_they_stand(root, &commands(&ended));
        assert_eq!(git_out(root, &["show", "trunk:work.txt"]), "work");
        let there = "on trunk now, and not on record yet: `rigger watch` records it";
        assert_eq!(told(root), [there]);
        assert_eq!(status_offers(root), [""; 0]);
        assert_eq!(served_state(root).get("release_ready"), None);
    }
}

/// GIVEN a repository on its one branch `trunk` where `origin/main` does not resolve, WHEN a run there
/// is started from no branch, on a base that is no branch, on one its environment names, on a spec
/// that names only a file not there yet, or beside a remote, THEN it finishes, and its end, `rigger
/// status` and the dashboard's state hand over the same commands, for the base that start names: the
/// merge alone where that is no local branch, and the push and the pull request where there is a
/// remote; and the ones for no remote, run as they stand on the branch a person is on, land the work
/// on `trunk` (spec 231).
#[test]
fn a_finished_run_is_handed_over_for_the_base_its_start_names() {
    const MERGE: &str = "git merge rigger/item/x";
    const SWITCH_AND_MERGE: &[&str] = &["git switch trunk", MERGE];
    const ELSEWHERE: &[&str] = &["checkout", "-q", "-b", "elsewhere"];
    struct Row {
        case: &'static str,
        criterion: &'static str,
        git: &'static [&'static [&'static str]],
        args: &'static [&'static str],
        envs: &'static [(&'static str, &'static str)],
        /// `<head>` stands for the run's own pull request branch.
        commands: &'static [&'static str],
        /// The branch a person runs them on, or `None` where they need the remote.
        run_on: Option<&'static str>,
    }
    const DEFAULT: Row = Row {
        case: "",
        criterion: "the work",
        git: &[],
        args: &[],
        envs: &[],
        commands: SWITCH_AND_MERGE,
        run_on: Some("trunk"),
    };
    let rows = [
        Row {
            case: "started on no branch",
            git: &[&["checkout", "-q", "--detach"]],
            commands: &[MERGE],
            ..DEFAULT
        },
        Row {
            case: "--base names a tag",
            git: &[&["tag", "v1"]],
            args: &["--base", "v1"],
            commands: &[MERGE],
            ..DEFAULT
        },
        Row {
            case: "RIGGER_BASE names a branch not checked out",
            git: &[ELSEWHERE],
            envs: &[("RIGGER_BASE", "trunk")],
            run_on: Some("elsewhere"),
            ..DEFAULT
        },
        Row {
            case: "the spec names only a file not there yet",
            criterion: "the work is told in notes/work.md",
            ..DEFAULT
        },
        Row {
            case: "a remote with no main",
            git: &[&["remote", "add", "origin", "."]],
            commands: &[
                "git push origin rigger/item/x:<head>",
                "gh pr create --base trunk --head <head>",
            ],
            run_on: None,
            ..DEFAULT
        },
    ];
    for row in rows {
        let case = row.case;
        let dir = on_trunk(row.criterion, row.git);
        let root = dir.path();
        let ended = finished(root, row.args, row.envs);

        let run = current_run_id_of(root).expect("the finished run");
        let head = format!("pr/x-{}", &run[..12]);
        let expected = row.commands.join("\n").replace("<head>", &head);
        let status = run_rigger_ok(root, &["status"]);
        let served = &served_state(root)["release_ready"]["pr_command"];
        assert_eq!(commands(&ended).join("\n"), expected, "{case}: {ended}");
        assert_eq!(commands(&status).join("\n"), expected, "{case}: {status}");
        assert_eq!(served, &expected, "{case}: the dashboard");

        if let Some(branch) = row.run_on {
            git_ok_with_identity(root, &["checkout", "-q", branch]);
            run_as_they_stand(root, &commands(&ended));
            assert_eq!(git_out(root, &["show", "trunk:work.txt"]), "work", "{case}");
        }
    }
}

/// GIVEN a finished run, WHEN `rigger run` is given again before its work has landed, THEN it hands the
/// run over as its first end did; WHEN git shows the work merged into the base and no landing is on
/// record, or the base does not show it and its landing was recorded by hand, found by `rigger watch` or
/// recorded in another clone, THEN `rigger run` given again hands over nothing (spec 318).
#[test]
fn rigger_run_given_again_hands_a_finished_run_over_only_until_it_has_landed() {
    const COMMANDS: [&str; 2] = ["git switch trunk", "git merge rigger/item/x"];
    let merge = |root: &Path| run_as_they_stand(root, &COMMANDS.map(str::to_string));
    let found_by_rigger = |root: &Path| {
        let start = git_out(root, &["rev-parse", "trunk"]);
        merge(root);
        run_rigger_ok(root, &["watch", "--once"]);
        git_ok_with_identity(root, &["reset", "-q", "--hard", &start]);
    };
    let in_another_clone = |root: &Path, run: &str| {
        let beside = clone_beside(root);
        let ran = beside.path().join("ran");
        record_by_hand(&ran, run);
        let (_, record) = landings(root).remove(0);
        assert_eq!(stamps(&record)[1], Some(clone_at(&ran).0.as_str()));
    };
    type Land<'a> = &'a dyn Fn(&Path, &str);
    // (the case, how the run `run` of the project at `root` lands, whether its base then holds the work,
    // how many landings are on record)
    let cases: [(&str, Land, bool, usize); 4] = [
        ("merged, none on record", &|root, _| merge(root), true, 0),
        ("recorded by hand", &record_by_hand, false, 1),
        (
            "found by rigger",
            &|root, _| found_by_rigger(root),
            false,
            1,
        ),
        ("recorded in another clone", &in_another_clone, false, 1),
    ];
    for (case, land, on_base, on_record) in cases {
        let dir = on_trunk("the work", &[]);
        let root = dir.path();
        assert_eq!(commands(&finished(root, &[], &[])), COMMANDS, "{case}");
        let run = current_run_id_of(root).expect("the finished run");
        let again = finished(root, &[], &[]);
        assert_eq!(commands(&again), COMMANDS, "{case}, not landed: {again}");

        land(root, &run);
        let held = git_answer(root, &["show", "trunk:work.txt"]);
        assert_eq!(held, on_base.then(|| "work".to_string()), "{case}");
        assert_eq!(landings(root).len(), on_record, "{case}");

        let again = finished(root, &[], &[]);
        assert_eq!(commands(&again), [""; 0], "{case}, landed: {again}");
        assert_eq!(current_run_id_of(root), Some(run), "{case}: the same run");
    }
}
