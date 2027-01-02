//! Periphery for the `frontier` chip of the console's health strip (spec 325): how long ago the run last
//! moved, and whether nothing moves in it. What `console::figures` answers of the last move, over a log of
//! two runs read up to one moment after another; and what the chip shows of it: the served page's own script
//! is run under node, over the stand-in browser of `console_page` and the core the dash serves, its clock and
//! its stream being what a test says, or the built dash's over a run on record.
//!
//! NOT OWNED HERE: which records are signs that a run moved, and when nothing moves in it
//! (`rigger-domain`'s `matters`), and when the page stopped updating or a read of the record failed
//! (`console_health_strip_periphery`).

use crate::common;
use crate::console_health_strip_periphery::STRIP;
use crate::console_needs_you_periphery::QUICK;
use crate::console_page::{drive_page, over_the_served_core};

use common::cli::{
    backdate_store_file_by, dash_with, json_at, read_run_events, seed_on_the_run,
    temp_store_project,
};
use common::fixtures::{
    dated, decision, of_unit, positioned, requested_spawn, run_started, unit_status,
};
use common::served::{open_stream, read_frame};
use rigger::console::figures::figures;
use rigger::eventstore::Event;
use rigger::ledger::TYPE_UNIT_STARTED;
use rigger::run::RunHeld;
use serde_json::{json, Value};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// WHEN THE RUN LAST MOVED is the time of its newest record that is a sign of it, the last in the log
/// whatever its clock said, and is told beside the time of its newest record of all: at each moment as the
/// log stood then, and of the run that had last started by then, though the one before it moved later in its
/// own time.
#[test]
fn the_last_move_is_the_newest_sign_of_the_run_that_last_started() {
    let chosen = || decision(json!({"id": "d-1", "summary": "chosen"}));
    let held = || RunHeld::default().to_event().unwrap();
    // (the moment, the records that come by then, when the run last moved, when its newest was recorded)
    type Row<'a> = (&'a str, Vec<(u64, Event)>, u64, u64);
    let rows: Vec<Row> = vec![
        (
            "the first run, which an agent was asked for in",
            vec![
                (10, run_started("r0", &[])),
                (900, requested_spawn("z/implementer#0")),
            ],
            900,
            900,
        ),
        (
            "the second at its start",
            vec![(100, run_started("r1", &[]))],
            100,
            100,
        ),
        (
            "its newest record a sign",
            vec![(130, of_unit(TYPE_UNIT_STARTED, "a"))],
            130,
            130,
        ),
        (
            "its newest a hold and a decision",
            vec![(150, held()), (160, chosen())],
            130,
            160,
        ),
        (
            "a sign by a clock that was set back",
            vec![(120, unit_status("a", "green"))],
            120,
            120,
        ),
    ];
    let mut log = Vec::new();
    for (moment, records, moved, newest) in rows {
        log.extend(records.into_iter().map(|(second, e)| dated(e, second)));
        let answer = json!(figures(&positioned(log.clone()), &[], 3).expect("the log folds"));
        assert_eq!(
            [&answer["moved"], &answer["newest"]],
            [&json!(moved), &json!(newest)],
            "{moment}"
        );
    }
}

/// The second the run below started in.
const T: u64 = 1_767_000_000;

/// The record at `position` as the page is sent it, made `after` seconds from [`T`].
fn sent(position: u64, after: u64, type_: &str, data: Value) -> Value {
    json!({"type": type_, "data": data, "position": position, "recorded_at": T + after})
}

/// The run the page opens on, as the dash sends it: its last move is at 600 s and its newest record a
/// decision at 700 s, and the decision before that move came 300 s after the move before it.
fn a_run() -> Value {
    let events = [
        sent(11, 0, "RunStarted", json!({"run": "r1"})),
        sent(12, 60, "UnitStarted", json!({"id": "u"})),
        sent(13, 360, "DecisionMade", json!({"id": "d-1"})),
        sent(14, 600, "UnitStatus", json!({"id": "u", "status": "green"})),
        sent(15, 700, "DecisionMade", json!({"id": "d-2"})),
    ];
    json!({"events": events, "head": 15, "run_id": "r1"})
}

/// The driver's `moved`, which fails unless the chip is in just the state given, at the age given and in
/// words that say when the run last moved, `after` seconds from its start; `untold`, which fails unless it is
/// grey with no number, and answers its words; `comes`, which streams a record; `beat`, which lets `seconds`
/// pass and then streams a heartbeat; and `stand`, which streams the run's matters, one of each of `kinds`.
/// The page's clock is `at`, in seconds after the run's start.
const FRONTIER: &str = r#"
const moved = function(state, age, after, when){ const c = chip("frontier");
  same([c.state, c.text], ["sig " + state, "frontier " + age + " ago"], when);
  const last = new Date((T + after) * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  same([c.said.includes(last), c.said], [true, c.said], when + ": when it last moved"); };
const untold = function(when){ const c = chip("frontier"); same([c.state, c.text], ["sig stale", "frontier"], when); return c.said; };
const comes = function(position, after, type, data){
  source.on.event({ data: JSON.stringify({ type: type, data: data, position: position, recorded_at: T + after }) }); };
const beat = function(seconds){ at += seconds; frame("heartbeat"); };
const stand = function(kinds){ frame("matters", { matters: kinds.map(function(kind, n){
  return { kind: kind, about: kind === "no_sign_of_life" ? { agents: ["u/implementer#0"] } : "run", since: "2025-12-29T09:30:00Z", who: "nobody_yet", owners_at: "2025-12-29T09:40:00Z",
    allowed_time: "short", of_project: true, is_owners: n === 0, commands: [], caution: null }; }) }); };
"#;

/// HOW LONG AGO THE RUN LAST MOVED (spec 325), and amber exactly while the page holds that nothing moves in
/// it and shows the newest record: as time passes with no record, as records and matters come, as the slider
/// moves, and standing still while the page is not updated or the record not read.
#[test]
fn the_chip_shows_the_age_of_the_last_move_and_is_amber_while_nothing_moves() {
    let no_run = json!({"events": [], "head": 0, "run_id": ""});
    // (the case, what the page opens on, the clock then, what happens and what is shown)
    let cases = [
        (
            "the age grows with no record, and starts again from a sign",
            a_run(),
            659,
            r#"
            moved("stale", "0m", 600, "before any matters came"); stand([]); moved("good", "0m", 600, "none stands");
            beat(1); moved("good", "1m", 600, "a minute"); beat(3539); moved("good", "59m", 600, "a second short of an hour");
            beat(1); moved("good", "1h 00m", 600, "an hour"); beat(300); moved("good", "1h 05m", 600, "and five minutes");
            beat(82500); moved("good", "24h 00m", 600, "a day");
            comes(16, at, "DecisionMade", { id: "d-3" }); moved("good", "24h 00m", 600, "a decision is no sign");
            comes(17, at, "UnitStatus", { id: "u", status: "verified" }); moved("good", "0m", at, "a sign");
            const last = at; beat(120); moved("good", "2m", last, "which the age is counted from");
            comes(18, at + 90, "UnitStatus", { id: "u", status: "green" }); moved("good", "0m", at + 90, "by a clock ahead of the page's");
            "#,
        ),
        (
            "amber with the matter, and green once it ends",
            a_run(),
            900,
            r#"
            stand(["gate_failed", "no_sign_of_life", "ready_to_merge"]); moved("good", "5m", 600, "matters of other kinds");
            stand(["gate_failed", "nothing_moving"]); moved("warn", "5m", 600, "nothing moves, which is not the owner's yet");
            stand(["nothing_moving"]); beat(60); moved("warn", "6m", 600, "nor is it once it is his");
            stand([]); moved("good", "6m", 600, "it ends");
            "#,
        ),
        (
            "at an earlier moment the age is that moment's, and grey",
            a_run(),
            900,
            r#"
            stand(["nothing_moving"]); slide(13); moved("stale", "5m", 60, "stepped back");
            beat(600); moved("stale", "5m", 60, "which no time changes"); stand([]); moved("stale", "5m", 60, "nor a matter");
            key("ArrowRight"); moved("stale", "0m", 600, "at a sign");
            key("ArrowRight"); moved("good", "15m", 600, "the newest, reached by stepping");
            stand(["nothing_moving"]); moved("warn", "15m", 600, "where the matter stands");
            stand([]); moved("good", "15m", 600, "and ends"); stand(["nothing_moving"]);
            comes(16, at, "DecisionMade", { id: "d-3" }); moved("stale", "1m", 600, "a record comes while the slider stays");
            key("End"); moved("warn", "15m", 600, "live again");
            "#,
        ),
        (
            "the age stands still while the page is not updated",
            a_run(),
            900,
            r#"
            stand(["nothing_moving"]); drop(); at += 600; moved("warn", "5m", 600, "dropped");
            slide(13); moved("stale", "5m", 60, "stepped back"); key("End"); moved("warn", "5m", 600, "and live again");
            source.onopen(); moved("warn", "15m", 600, "open again");
            frame("period", { heartbeat_ms: 15000 }); at += 600; elapse();
            same(stopped() === null, false, "premise: its frames ceased"); moved("warn", "15m", 600, "its frames ceased");
            at += 600; slide(13); key("End"); moved("warn", "15m", 600, "and time passes"); beat(0); moved("warn", "35m", 600, "they come again");
            "#,
        ),
        (
            "the age stands still while a closed stream's run is read again",
            a_run(),
            900,
            r#"
            stand(["nothing_moving"]); const closed = source; at += 600;
            source.readyState = EventSource.CLOSED; source.onerror(); await settle();
            same(source === closed, false, "premise: the run was read again"); moved("warn", "5m", 600, "read again, its stream not open yet");
            source.onopen(); moved("warn", "15m", 600, "open");
            snapshotRefused = "dash: no store"; at += 600; source.readyState = EventSource.CLOSED; source.onerror(); await settle();
            same(stopped().includes(snapshotRefused), true, "premise: it could not be read"); moved("warn", "15m", 600, "it keeps what it had");
            "#,
        ),
        (
            "the age stands still while the record is not read",
            a_run(),
            900,
            r#"
            stand([]); read("row 7 is no record"); beat(600); moved("good", "5m", 600, "the stream's read failed");
            slide(13); key("End"); moved("good", "5m", 600, "and live again"); await liveness(HEALTHY);
            moved("good", "5m", 600, "though the store answers healthy"); read(null); moved("good", "15m", 600, "it reads");
            beat(0); await liveness(unread("no store")); beat(600); moved("good", "15m", 600, "the store says it cannot be read");
            await liveness(HEALTHY); moved("good", "25m", 600, "it can");
            "#,
        ),
        (
            "a moment before the start",
            a_run(),
            900,
            r#"
            stand(["nothing_moving"]); slide(10); const before = untold("before the start"); same(before === LOADING, false, before);
            slide(13); comes(16, 800, "RunStarted", { run: "r2" }); same(untold("another run starts while the slider stays"), before, "the same");
            key("End"); moved("warn", "1m", 800, "the new run's age, and the matter the rail still draws");
            "#,
        ),
        (
            "nothing moves a done run, and the one started after it has its own age",
            a_run(),
            900,
            r#"
            stand([]); comes(16, 800, "UnitIntegrated", { id: "u", commit: "c0ffee" });
            const done = untold("done"); same(done === LOADING, false, done);
            beat(600); same(untold("time passes"), done, "the same");
            slide(13); moved("stale", "5m", 60, "stepped back to before it was done");
            key("End"); same(untold("live again"), done, "the same");
            slide(16); comes(17, at, "DecisionMade", { id: "d-3" }); same(untold("done, at an earlier moment"), done, "the same");
            key("End"); stand(["nothing_moving"]); moved("warn", "11m", 800, "a matter that stands comes first");
            stand([]); same(untold("it ends"), done, "the same");
            comes(18, at, "RunStarted", { run: "r2" }); const again = at; beat(60); moved("good", "1m", again, "another run starts");
            "#,
        ),
        (
            "no run, and one that starts while the page is open",
            no_run,
            900,
            r#"
            const none = untold("no run"); same(none === LOADING, false, none); stand([]); same(untold("its matters come"), none, "the same");
            beat(600); same(untold("time passes"), none, "the same");
            comes(20, 1500, "RunStarted", { run: "r1" }); moved("good", "0m", 1500, "it starts");
            "#,
        ),
    ];
    let state = tempfile::tempdir().unwrap();
    for (case, snapshot, opened_at, acts) in cases {
        let acts = over_the_served_core(
            state.path(),
            &format!("await settle(); source.onopen(); read(null);\n{acts}"),
        );
        let drive = format!(
            r#"{STRIP}{FRONTIER}
            Object.assign(SNAPSHOT, {snapshot}); const T = {T}; let at = {opened_at};
            Date.now = function(){{ return (T + at) * 1000; }};
            const LOADING = untold("before the run is read");
            const place = function(id){{ return __ALL.indexOf(document.getElementById(id)); }};
            same([place("health") < place("frontierChip"), place("frontierChip") < place("dashChip")], [true, true], "in the strip, before the dots");
            {acts}"#
        );
        drive_page("#/plan", "America/New_York", true, &drive, case);
    }
}

/// A PAGE THAT COULD NOT READ THE RUN shows the chip grey with no number, and says why.
#[test]
fn the_chip_says_why_the_last_move_cannot_be_told() {
    let drive = format!(
        r#"{STRIP}{FRONTIER}
        snapshotRefused = "dash: <b>no store</b>"; await settle();
        const said = untold("the run is not read"); same([said.includes(snapshotRefused), said], [true, said], "why");"#
    );
    drive_page("#/plan", "UTC", true, &drive, "the run is not read");
}

/// WHAT THE BUILT DASH SENDS DRIVES THE CHIP: given a run with no driver whose last move is three hours and
/// five minutes old, when its console is open, then the chip has that age, and is amber by the matter the
/// dash streams; a decision that comes leaves it so; and once the driver's next record comes the age is
/// counted from that, green as the dash streams that the matter ended.
#[test]
fn the_chip_follows_what_the_dash_streams_of_a_run_that_stopped_and_moves_again() {
    let project = temp_store_project();
    let root = project.path();
    for event in [run_started("r1", &[]), of_unit(TYPE_UNIT_STARTED, "u")] {
        seed_on_the_run(root, event);
    }
    backdate_store_file_by(root, "events.db", Duration::from_secs(3 * 60 * 60));
    let newest = || {
        let events = read_run_events(root);
        let recorded = events.last().unwrap().recorded_at;
        recorded.duration_since(UNIX_EPOCH).unwrap().as_secs()
    };
    let stopped_at = newest();

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_with(root, state.path(), &QUICK);
    let snapshot = json_at(&served, "/api/console/snapshot");
    let mut stream = open_stream(served.parse().unwrap(), snapshot["head"].as_u64().unwrap());
    // Each record and word of the matters the dash sends, in its order, until it has sent `records` of the
    // one and its last of the other names just `kinds`, where any is waited for.
    let mut sent = |records: usize, kinds: Option<&[&str]>| -> Vec<Value> {
        let waited = Instant::now() + Duration::from_secs(30);
        let (mut frames, mut came, mut stands) = (Vec::new(), 0, kinds.is_none());
        while came < records || !stands {
            assert!(Instant::now() < waited, "the dash sent only {frames:?}");
            let frame = read_frame(&mut stream).expect("the stream goes on");
            match &frame.event[..] {
                "event" => came += 1,
                "matters" => {
                    let said: Value = serde_json::from_str(&frame.data).unwrap();
                    let said = said["matters"].as_array().unwrap().iter();
                    let said: Vec<_> = said.map(|matter| matter["kind"].clone()).collect();
                    stands = kinds.is_none_or(|kinds| json!(said) == json!(kinds));
                }
                _ => continue,
            }
            frames.push(json!([frame.event, frame.data]));
        }
        frames
    };
    let stops = sent(0, Some(&["nothing_moving"]));
    seed_on_the_run(root, decision(json!({"id": "d-1", "summary": "chosen"})));
    let decided = sent(1, None);
    seed_on_the_run(root, unit_status("u", "green"));
    let moves = sent(1, Some(&[]));

    let acts = format!(
        r#"
        const streams = function(frames){{ frames.forEach(function(f){{ source.on[f[0]]({{ data: f[1] }}); }}); }};
        await settle(); source.onopen(); read(null); moved("stale", "3h 05m", 0, "before any matters came");
        streams({stops}); moved("warn", "3h 05m", 0, "as the page connects");
        streams({decided}); moved("warn", "3h 05m", 0, "a decision");
        at = {again} + 60; streams({moves}); moved("good", "1m", {again}, "it moves again");"#,
        stops = json!(stops),
        decided = json!(decided),
        moves = json!(moves),
        again = newest() - stopped_at,
    );
    let drive = format!(
        r#"{STRIP}{FRONTIER}
        Object.assign(SNAPSHOT, {snapshot}); const T = {stopped_at}; let at = 11100;
        Date.now = function(){{ return (T + at) * 1000; }};
        {acts}"#,
        acts = over_the_served_core(state.path(), &acts),
    );
    // The harness holds the driver between backticks, and a command of a matter may name one.
    let drive = drive.replace('`', "\\u0060");
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the chip follows what the dash streams",
    );
}
