//! Periphery (contract / API / integration) test for spec 94 criterion 3, THE POSITION
//! MODEL - proven at the level Design's own Notes name for a page-side criterion in this
//! spec: "the served page's source is asserted to call those ops and to carry the mock's
//! markup and tokens" (browser execution itself is outside the gate set; the logic these
//! calls drive - `fold_at`, `scrub_track` - is proven natively in `crates/rigger-console/src/console/mod.rs` and
//! `crates/rigger-console-wasm`'s own tests). This file mirrors `tests/console_shell_periphery.rs`'s
//! real-socket harness verbatim (see that file's own doc comment for why an in-process
//! `route(...)` call is not enough on its own).
//!
//! `dash` compiles on BOTH the default and `--no-default-features` lanes (nothing here is
//! feature-gated), so these tests run in both. No reference to any external tool or
//! project; hyphens, never em dashes.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at, over_the_served_core};

use common::cli::{
    rigger_file, run_rigger_ok, seed_run_events, start_run, temp_project, temp_store_project,
};
use common::served::next_record;
use common::served::{assert_console_body_carries, body_of, http_probe, open_stream};
use common::served::{assert_served_console_page_carries, served_console_body};
use rigger::run::TYPE_RUN_STARTED;
use serde_json::{json, Value};

rigger::test_cases! {
    /// THE POSITION MODEL loads the wasm core and drives it through the three fold ops named
    /// verbatim in the addendum's own data-plane diagram: `fold_reset(events)`, `fold_push(e)`,
    /// `fold_at(N)`.
    the_served_console_page_loads_the_wasm_core_and_calls_the_three_fold_ops:
        assert_served_console_page_carries(&["/console/core.wasm", "console_alloc", "console_call", "console_free", "fold_reset", "fold_push", "fold_at", "scrub_track"]);
}

rigger::test_cases! {
    /// THE POSITION MODEL loads the snapshot into `fold_reset` and follows the live stream with
    /// `since=` into `fold_push` (Design: "the page loads the snapshot into the core
    /// (`fold_reset`), pushes stream events (`fold_push`)").
    the_served_console_page_fetches_the_snapshot_and_follows_the_stream:
        assert_served_console_page_carries(&["/api/console/snapshot", "/api/console/stream", "since=", "EventSource("]);
}

/// THE POSITION MODEL's replay/keys (Design: "the play button replays from the cursor at
/// five events per second and stops at the head; space toggles play; the left and right
/// arrows step one event; `End` jumps to live").
#[test]
fn the_served_console_page_wires_replay_and_keyboard_controls() {
    let body = served_console_body();
    assert_console_body_carries(
        &body,
        &[
            "ArrowLeft",
            "ArrowRight",
            "\"End\"",
            "setInterval(",
            "1000 / 5",
        ],
    );
    // Space toggles play - proven via either the printable-space key or its named code,
    // never requiring a specific one of the two equally valid DOM spellings.
    assert!(
        body.contains("e.key === \" \"") || body.contains("\"Space\""),
        "the space key must toggle play/pause: {body}"
    );
}

rigger::test_cases! {
    /// THE POSITION MODEL's URL hash (Design: "The URL hash carries the view, the selection and
    /// the position (`#/theater?at=N`, ...) and is restored on load, so a moment is a link").
    the_served_console_page_restores_and_updates_the_url_hash:
        assert_served_console_page_carries(&["location.hash", "history.replaceState", "?at="]);
}

/// The page hands `fold_reset` the snapshot's records of questions from before the run beside its
/// feed (spec 202), and the run's launch records (spec 324), at both of its folds of a snapshot, the boot
/// and the re-fetch, so a piece a claim holds for a question asked before the run reads as waiting on the
/// page, and an agent launched again as at work.
#[test]
fn the_served_console_page_folds_each_snapshot_beside_its_earlier_questions_and_its_launches() {
    let drive = r#"
        const folded = [];
        CORE.fold_reset = function(given){ folded.push(given); return { dock: [] }; };
        SNAPSHOT.asked_before = [{ position: 0 }]; SNAPSHOT.launches = [{ position: 2 }];
        await settle();
        const both = { events: [{ position: 1 }, { position: 5 }], asked_before: [{ position: 0 }], launches: [{ position: 2 }] };
        same(folded, [both], "the boot");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        same(folded, [both, both], "the re-fetch");
    "#;
    let claim = "each fold of a snapshot is beside its earlier questions and its launches";
    drive_page("", "UTC", true, drive, claim);
}

/// THE POSITION MODEL's retained-window recovery (CONSTRAINTS WALK, "Stream drop": "a gap
/// beyond the server's retained window triggers a snapshot re-fetch";
/// `adj-u94c3-r2-verdict-reject-retained-window-gap-refetch`). A real `EventSource` sets
/// `readyState` to `CLOSED` only for a DEFINITIVE server refusal (`write_retained_window_
/// gone`, `crates/rigger-servers/src/dash.rs`'s own `410`) - never for an ordinary dropped connection, which it
/// retries on its own with no page-side call at all (`readyState` stays `CONNECTING` for
/// that case, and this page must only say that it stopped updating then, or every routine
/// reconnect would refetch the whole snapshot). `onerror` must act on exactly that `CLOSED` signal by re-fetching
/// the snapshot, folding it fresh, and reopening the stream - never the bare no-op it was
/// before this fix.
#[test]
fn the_served_console_page_recovers_from_a_closed_stream_by_refetching_the_snapshot() {
    let body = served_console_body();
    assert!(
        !body.contains("source.onerror = function () {};"),
        "onerror must no longer be a bare no-op: {body}"
    );
    for needle in ["EventSource.CLOSED", "/api/console/snapshot", "fold_reset"] {
        assert!(
            body.contains(needle),
            "missing {needle:?} in the served console page: {body}"
        );
    }
}

/// THE KNOB OF THE SLIDER stands where the slider is, at the end of what is filled behind it, and is not
/// there while the page holds no moment to be at.
#[test]
fn the_knob_stands_at_the_moment_the_slider_is_at() {
    let drive = r#"
        const knob = function(){ const k = document.getElementById("knob");
          return [k.hidden, k.style.left === document.getElementById("fill").style.width && k.style.left]; };
        await settle(); cursor("LIVE . event 5/5", "premise: live"); same(knob(), [false, "100%"], "live");
        slide(1); same(knob(), [false, "0%"], "at the first event held");
    "#;
    let claim = "the knob stands at the moment the slider is at";
    drive_page("", "UTC", true, drive, claim);
    let drive =
        r#"await settle(); same(document.getElementById("knob").hidden, true, "with no moment");"#;
    drive_page("", "UTC", false, drive, "there is no knob with no moment");
}

/// ONE SCALE, from the first event held to the last, places the knob, the fill, the ticks, the marks and the
/// slider's own range, wherever in the log the run begins.
#[test]
fn the_knob_stands_on_the_tick_it_is_at() {
    let drive = r#"
        Object.assign(SNAPSHOT, { events: [{ position: 9000 }, { position: 9100 }, { position: 9400 }], head: 9400 });
        CORE.scrub_track = function(){ return { ticks: [{ position: 9100 }], marks: [{ position: 9100, kind: "verdict", color: "green" }] }; };
        await settle(); slide(9100);
        const get = function(id){ return document.getElementById(id); };
        same(get("rail").kids.map(function(k){ return [k.className, k.style.left]; }), [["tick", "25%"], ["mark mark-verdict", "25%"]], "the tick and the mark");
        same([get("knob").style.left, get("fill").style.width], ["25%", "25%"], "the knob is on them");
        same([get("range").min, get("range").max], ["9000", "9400"], "and the slider runs from the first event to the last");
    "#;
    drive_page(
        "",
        "UTC",
        true,
        drive,
        "the knob stands on the tick it is at",
    );
}

/// The driver's `shows`, which fails unless the page says `said` of the address (of its view, of its
/// moment, each null where nothing is said), shows just the view `view`, has the cursor at `at` and
/// keeps the address `kept`.
const SHOWS: &str = r#"
const said = function(){ return saidBy(["addressView", "addressMoment"]); };
const shows = function(want, view, at, kept, when){
  same(said(), want, when + ", what is said");
  same(shownViews(), [view], when + ", the view");
  cursor(at, when);
  same(location.hash, kept, when + ", the address");
};
"#;

/// What is said of a view the page does not have.
fn no_view(name: &str) -> Value {
    json!(format!("No view of this page is named {name}."))
}

/// What is said of the moment `named`, past the last, 5.
fn past_last(named: u32) -> Value {
    json!(format!(
        "The address named moment {named}, past the last; moment 5 is shown."
    ))
}

/// AN ADDRESS THAT NAMES WHAT THE PAGE DOES NOT HAVE SAYS SO (spec 305), opened at or followed in
/// an open page: a view it has none of, with the name the address gave, and a moment past the last,
/// which shows the last. Every other address says nothing of itself.
#[test]
fn an_address_that_names_no_view_or_a_moment_past_the_last_says_so() {
    let (live, at_last) = ("LIVE . event 5/5", "event 5/5 . replay");
    let null = Value::Null;
    // (the address, what is said of its view and of its moment, the view it names where the page
    // has it, the cursor, the address then kept)
    let cases = [
        (
            "#/plan?at=4",
            [null.clone(), null.clone()],
            Some("plan"),
            "event 4/5 . replay",
            "#/plan?at=4",
        ),
        (
            "#/plan?at=5",
            [null.clone(), null.clone()],
            Some("plan"),
            at_last,
            "#/plan?at=5",
        ),
        (
            "#/plan?at=6",
            [null.clone(), past_last(6)],
            Some("plan"),
            at_last,
            "#/plan?at=5",
        ),
        (
            "#/plan?at=0",
            [null.clone(), null.clone()],
            Some("plan"),
            "event 0/5 . replay",
            "#/plan?at=0",
        ),
        (
            "#/brief/nope?at=1",
            [null.clone(), null.clone()],
            Some("brief"),
            "event 1/5 . replay",
            "#/brief/nope?at=1",
        ),
        (
            "#/nowhere/x",
            [no_view("nowhere"), null.clone()],
            None,
            live,
            "#/nowhere/x",
        ),
        (
            "#/Plan",
            [no_view("Plan"), null.clone()],
            None,
            live,
            "#/Plan",
        ),
        (
            "#/nowhere?at=99",
            [no_view("nowhere"), past_last(99)],
            None,
            at_last,
            "#/nowhere?at=5",
        ),
        (
            "#/%3Cb%3E%20x",
            [no_view("<b> x"), null.clone()],
            None,
            live,
            "#/<b> x",
        ),
    ];
    for (address, said, view, at, kept) in cases {
        for (how, opened, standing) in [
            ("opened at", address, "fleet"),
            ("sent to", "#/theater", "theater"),
        ] {
            let follow = if opened == address {
                String::new()
            } else {
                format!("await settle(); location.hash = {};", json!(address))
            };
            let drive = format!(
                "{SHOWS}{follow} await settle(); shows({said}, {view}, {at}, {kept}, {how});",
                said = json!(said),
                view = json!(view.unwrap_or(standing)),
                at = json!(at),
                kept = json!(kept),
                how = json!(how),
            );
            let claim = format!("a page {how} {address} says what it does not have of it");
            drive_page(opened, "UTC", true, &drive, &claim);
        }
    }
}

/// WHAT IS SAID OF AN ADDRESS GOES once the person is led somewhere: an address the page has, a
/// tab, or, for a moment, the slider. A view is judged before the run has loaded, a moment only
/// once it has.
#[test]
fn what_is_said_of_an_address_goes_once_the_page_is_led_elsewhere() {
    let drive = format!(
        r##"{SHOWS}
        same(said(), [{nowhere}, null], "before the run has loaded");
        await settle();
        const go = async function(address){{ location.hash = address; await settle(); }};
        const both = [{nowhere}, {past}], moment = [null, {past}], none = [null, null];
        shows(both, "fleet", "event 5/5 . replay", "#/nowhere?at=5", "once it has, its own rewrite followed by nothing");
        await go("#/plan");
        shows(none, "plan", "LIVE . event 5/5", "#/plan", "an address the page has");
        await go("#/nowhere"); tab("room");
        shows(none, "room", "LIVE . event 5/5", "#/room", "a tab");
        await go("#/plan?at=99"); await go("#/plan/x?at=1");
        shows(none, "plan", "event 1/5 . replay", "#/plan/x?at=1", "another address of the same view");
        await go("#/plan?at=99"); tab("room");
        shows(none, "room", "event 5/5 . replay", "#/room?at=5", "a tab after a moment");
        await go("#/room?at=99");
        shows(moment, "room", "event 5/5 . replay", "#/room?at=5", "said again");
        slide(1);
        shows(none, "room", "event 1/5 . replay", "#/room?at=1", "the slider");
        "##,
        nowhere = no_view("nowhere"),
        past = past_last(99),
    );
    let claim = "what is said of an address goes once the page is led elsewhere";
    drive_page("#/nowhere?at=99", "UTC", true, &drive, claim);
}

/// WITH NO MOMENT RECORDED there is no last to show: a moment the address names is said to name
/// nothing.
#[test]
fn a_moment_named_where_none_is_recorded_says_so() {
    let drive = format!(
        r##"{SHOWS}
        SNAPSHOT.events = []; SNAPSHOT.head = 0;
        await settle();
        shows([null, "The address named moment 3, and no moment was recorded."], "plan",
          "event 0/0 . replay", "#/plan?at=0", "no run recorded");
        "##
    );
    let claim = "a moment named where none is recorded says so";
    drive_page("#/plan?at=3", "UTC", true, &drive, claim);
}

/// THE LAST MOMENT IS THE RUN'S LAST NOW, not the one the page opened at: once the stream brings
/// moment 6, an address naming it is of a moment the run has, and one naming 7 is past it. What is
/// said is of the address that stands, so one unknown view's name takes the place of another's.
#[test]
fn an_address_is_judged_against_the_moment_the_stream_last_brought() {
    let drive = format!(
        r##"{SHOWS}
        await settle();
        const go = async function(address){{ location.hash = address; await settle(); }};
        await go("#/plan?at=6");
        shows([null, {past}], "plan", "event 5/5 . replay", "#/plan?at=5", "before moment 6 is recorded");
        push("UnitStarted"); await settle();
        await go("#/plan?at=6");
        shows([null, null], "plan", "event 6/6 . replay", "#/plan?at=6", "the moment the stream brought");
        await go("#/plan?at=7");
        shows([null, "The address named moment 7, past the last; moment 6 is shown."], "plan",
          "event 6/6 . replay", "#/plan?at=6", "one past it");
        await go("#/nowhere"); await go('#/no"where');
        shows([{quoted}, null], "plan", "LIVE . event 6/6", '#/no"where', "another unknown name");
        "##,
        past = past_last(6),
        quoted = no_view("no\"where"),
    );
    let claim = "an address is judged against the moment the stream last brought";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE HEADER NAMES THE RUN THE STATUS LINE DESCRIBES (spec 308), by its id and the spec it was
/// started from, as text, and by "spec not recorded" where its start records none. One that starts
/// while the page is open, after another or as the first, is named with the status line that
/// describes it and nothing read again; the slider moved back before its start names the earlier one.
#[test]
fn the_header_names_the_run_the_status_line_describes() {
    let first = json!({"id": "45426cd5-5ff", "spec": "specs/<b>308</b>.md"});
    let said_of_first = "run 45426cd5-5ff . specs/<b>308</b>.md";
    let recorded = json!({"id": "r2", "spec": "specs/2.md"});
    let unrecorded = json!({"id": "r2", "spec": ""});
    // (the run at the moments before 6, the run that starts at 6, what the header says of it)
    let cases = [
        (&first, &recorded, "run r2 . specs/2.md"),
        (&first, &unrecorded, "run r2 . spec not recorded"),
        (&Value::Null, &recorded, "run r2 . specs/2.md"),
    ];
    for (before, next, said_of_next) in cases {
        let earlier = |when: &str| match before {
            Value::Null => String::new(),
            _ => format!("says({}, 5, {when:?});", json!(said_of_first)),
        };
        let drive = format!(
            r#"
            CORE.fold_at = function(given){{ const at = given.position;
              return {{ statusline: "the line at " + at, run: at < 6 ? {before} : {next} }}; }};
            const says = function(run, at, when){{
              same(saidBy(["runid", "statusline"]), [run, "the line at " + at], when); }};
            await settle();
            {opened}
            const read = fetched.filter(function(url){{ return url === "/api/console/snapshot"; }}).length;
            push("RunStarted");
            says({said_of_next:?}, 6, "a run starts");
            slide(5);
            {back}
            slide(6);
            says({said_of_next:?}, 6, "forward again");
            same(fetched.filter(function(url){{ return url === "/api/console/snapshot"; }}).length, read, "nothing is read again");
            "#,
            opened = earlier("opened over a run"),
            back = earlier("back before its start"),
        );
        let claim = format!("the header says {said_of_next} once the status line describes it");
        drive_page("", "UTC", true, &drive, &claim);
    }
}

/// The run `rigger status` names in `root` and the status line it prints under it.
fn status_run_and_line(root: &std::path::Path) -> [String; 2] {
    let printed = run_rigger_ok(root, &["status"]);
    let mut lines = printed.lines().skip_while(|line| !line.starts_with("run "));
    [(); 2].map(|()| lines.next().expect(&printed).to_string())
}

/// GIVEN the console opened on a run of the built dash, over the core the dash serves, WHEN another
/// run starts while the page is open, THEN the header names each run by the id `rigger status` prints
/// and by its spec beside the status line `rigger status` prints of it, from the dash's own snapshot
/// and stream, and the slider moved back names the earlier one again. A spec recorded by its whole
/// path is told with no path on this machine, by its place in the project or, outside it, by its
/// file's name, on a dash started below the project's folder too.
#[test]
fn the_header_names_the_run_rigger_status_prints_over_the_built_dashs_core_and_stream() {
    const NEXT: &str = "9b0e7c21-0d3a-4c55-8f0e-2a6b1c9d4e7f";
    // (the spec the open run records and what the header says of it, the same of the run that
    // starts), ROOT being the project's folder
    let cases = [
        (
            ["specs/308-a.md", "specs/308-a.md"],
            (None, "spec not recorded"),
        ),
        (
            ["ROOT/specs/308-a.md", "specs/308-a.md"],
            (Some("ROOT-2/specs/b.md"), "b.md"),
        ),
        (
            ["ROOT-2/specs/b.md", "b.md"],
            (Some("ROOT/specs/308-a.md"), "specs/308-a.md"),
        ),
    ];
    for ([spec, told], (next_spec, next_told)) in cases {
        let project = temp_store_project();
        let root = project.path();
        let recorded = |spec: &str| spec.replace("ROOT", root.to_str().unwrap());
        start_run(
            root,
            "45426cd5-5ff1-4d37-aa19-ad48090f84a5",
            &recorded(spec),
        );
        seed_run_events(root, &[("UnitStarted", r#"{"id":"u"}"#)]);

        // Started below the project, so a place under the dash's own folder would not pass for one.
        let below = root.join("specs");
        std::fs::create_dir(&below).unwrap();
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(&below, state.path());
        let snapshot = json_at(&served, "/api/console/snapshot");
        let head = snapshot["head"].as_u64().unwrap();
        let mut stream = open_stream(served.parse().unwrap(), head);
        let first = status_run_and_line(root);
        assert_eq!(first[0], "run 45426cd5-5ff");

        let next = match next_spec {
            Some(spec) => json!({"run": NEXT, "spec": recorded(spec)}),
            None => json!({"run": NEXT}),
        };
        seed_run_events(root, &[(TYPE_RUN_STARTED, &next.to_string())]);
        let frame = next_record(&mut stream);
        let second = status_run_and_line(root);
        assert_eq!(second[0], "run 9b0e7c21-0d3");
        assert_ne!(
            first[1], second[1],
            "the two status lines tell the runs apart"
        );

        let header =
            |said: &[String; 2], spec: &str| json!([format!("{} . {spec}", said[0]), said[1]]);
        let drive = format!(
            r#"
            await settle();
            const says = function(want, when){{ same(saidBy(["runid", "statusline"]), want, when); }};
            says({opened}, "opened");
            source.on.event({{ data: {data} }});
            await settle();
            says({started}, "a run starts");
            slide({head});
            says({opened}, "back before its start");
            "#,
            opened = header(&first, told),
            data = json!(frame.data),
            started = header(&second, next_told),
        );
        let drive = format!(
            "Object.assign(SNAPSHOT, {snapshot});\n{}",
            over_the_served_core(state.path(), &drive)
        );
        let claim = format!("the header names a run of {spec} and then one of {next_spec:?}");
        drive_page("", "UTC", true, &drive, &claim);
    }
}

/// `NONE` and `UNREAD` in a driver: what the header says where no run is recorded and where that
/// could not be read.
fn said_with_no_run() -> String {
    format!(
        "const NONE = {}, UNREAD = {};",
        json!("no run recorded; start one with rigger run <spec>"),
        json!("the run could not be read")
    )
}

/// GIVEN the console page, WHEN its header names no run, THEN it says that none is recorded only
/// where a read answered so, says the run could not be read where it was not read, and says nothing
/// before the first read is answered or at a moment before the recorded run's start (spec 308). While
/// the page has stopped updating it does not say that none is recorded, and a run already named stays.
/// The footer says nothing of a run that was not read.
#[test]
fn the_header_that_names_no_run_says_only_what_was_read() {
    // `head` is what a fold at the head answers, and a fold at a moment before `from` holds no run.
    let stand_in = r#"
        const NAMED = "run r1 . specs/1.md";
        const says = function(want, when){ same(saidBy(["runid"]), [want], when); };
        const noRun = { dock: [], run: null }, unfolded = { error: "not folded" };
        const oneRun = { dock: [], run: { id: "r1", spec: "specs/1.md" } };
        let head = noRun, from = 0;
        CORE.fold_reset = CORE.fold_push = function(){ return head; };
        CORE.fold_at = function(given){ return given.position < from ? { run: null } : head; };
        const rereadRefused = async function(){
          snapshotRefused = "the store is gone";
          source.readyState = EventSource.CLOSED; source.onerror(); await settle(); };
    "#;
    // (the case, whether the core and snapshot load, what the page does and says)
    let cases = [
        (
            "none recorded",
            true,
            r#"
            says("", "before the first read is answered");
            await settle();
            says(NONE, "read");
            same(document.getElementById("runid").kids.map(function(k){ return [k.className, k.textContent]; }),
              [["mono", "rigger run <spec>"]], "the command stands apart");
            push("UnitStarted"); await settle(); slide(1);
            says(NONE, "a moment back");
            "#,
        ),
        (
            "the core and snapshot do not load",
            false,
            r#"
            says("", "before the first read is answered");
            cursor("", "the footer before the first read is answered");
            await settle();
            says(UNREAD, "not loaded");
            cursor("", "the footer, not loaded");
            "#,
        ),
        (
            "the snapshot is refused",
            true,
            r#"
            snapshotRefused = "no store"; await settle();
            says(UNREAD, "refused");
            "#,
        ),
        (
            "the core cannot fold what it was given",
            true,
            r#"
            head = unfolded;
            // As the core does, a fold at a moment answers from the nothing it holds.
            CORE.fold_at = function(){ return { run: null }; };
            await settle();
            says(UNREAD, "not folded");
            slide(1);
            says(UNREAD, "a moment back");
            "#,
        ),
        (
            "a moment before the recorded run's start",
            true,
            r#"
            head = oneRun; from = 3; await settle();
            says(NAMED, "read");
            slide(2); says("", "before its start");
            slide(3); says(NAMED, "at its start");
            "#,
        ),
        (
            "a run starts while the slider is back",
            true,
            r#"
            await settle(); slide(1);
            says(NONE, "none yet");
            head = oneRun; from = 6; push("RunStarted");
            says("", "it starts");
            slide(6); says(NAMED, "forward to it");
            "#,
        ),
        (
            "none recorded, then a record that cannot be folded",
            true,
            r#"
            await settle();
            head = unfolded; CORE.fold_at = function(){ return noRun; };
            push("UnitStarted");
            says(UNREAD, "not folded");
            "#,
        ),
        (
            "a run named, then a record that cannot be folded",
            true,
            r#"
            head = oneRun; await settle();
            head = unfolded; CORE.fold_at = function(){ return oneRun; };
            push("UnitStarted");
            says(NAMED, "not folded");
            "#,
        ),
        (
            "a run named, then a moment that cannot be folded",
            true,
            r#"
            head = oneRun; await settle();
            CORE.fold_at = function(){ return unfolded; };
            slide(2); says(NAMED, "not folded");
            "#,
        ),
        (
            "none recorded, then the run cannot be read again",
            true,
            r#"
            await settle(); await rereadRefused();
            says(UNREAD, "not read again");
            "#,
        ),
        (
            "none recorded, then the stream drops and opens again",
            true,
            r#"
            await settle();
            source.readyState = 0; source.onerror();
            says(UNREAD, "dropped"); slide(1); says(UNREAD, "a moment back");
            source.onopen();
            says(NONE, "open again");
            source.readyState = EventSource.CLOSED; source.onerror(); await settle();
            says(UNREAD, "closed, read again and not open yet");
            source.onopen();
            says(NONE, "opened anew");
            "#,
        ),
        (
            "a run named, then the stream drops",
            true,
            r#"
            head = oneRun; from = 3; await settle();
            source.readyState = 0; source.onerror();
            says(NAMED, "dropped");
            slide(2); says("", "before its start");
            "#,
        ),
        (
            "a run named, then it cannot be read again",
            true,
            r#"
            head = oneRun; from = 3; await settle(); await rereadRefused();
            says(NAMED, "not read again");
            slide(2); says("", "before its start");
            "#,
        ),
    ];
    for (claim, boots, acts) in cases {
        let drive = format!("{}{stand_in}{acts}", said_with_no_run());
        drive_page("", "UTC", boots, &drive, claim);
    }
}

/// GIVEN the built dash of a project with no run on record, WHEN its console opens over the core it
/// serves, THEN the header says that none is recorded, but not while the stream is dropped, the run
/// that starts while the page is open is named with no reload, and the slider moved back before its
/// start says nothing. GIVEN a record the dash cannot read, THEN its snapshot is refused, the header
/// says the run could not be read, never that none is recorded, and the footer says why (spec 308).
#[test]
fn the_built_dash_tells_no_run_recorded_from_a_run_it_could_not_read() {
    // (the case, what stands in the project, whether the dash can read the run from it)
    type Stands = fn(&std::path::Path);
    let cases: [(&str, Stands, bool); 4] = [
        ("no store", |_| {}, true),
        (
            "a store with no run",
            |root| seed_run_events(root, &[("UnitStarted", r#"{"id":"u"}"#)]),
            true,
        ),
        (
            "a store that is no database",
            |root| std::fs::write(rigger_file(root, "events.db"), "not a database").unwrap(),
            false,
        ),
        (
            "a workflow that cannot be read",
            |root| {
                seed_run_events(root, &[("UnitStarted", r#"{"id":"u"}"#)]);
                std::fs::write(rigger_file(root, "workflow.yml"), "stages: [").unwrap();
            },
            false,
        ),
    ];
    for (case, stands, readable) in cases {
        let project = temp_project();
        let root = project.path();
        std::fs::create_dir_all(root.join(".rigger")).unwrap();
        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        // Put there once the dash is up: it does not start over a workflow it cannot parse.
        stands(root);
        let answer = http_probe(&served, "/api/console/snapshot").expect("the dash answers");

        let drive = if readable {
            let snapshot = json_at(&served, "/api/console/snapshot");
            let mut stream =
                open_stream(served.parse().unwrap(), snapshot["head"].as_u64().unwrap());
            start_run(
                root,
                "45426cd5-5ff1-4d37-aa19-ad48090f84a5",
                "specs/308-a.md",
            );
            let frame = next_record(&mut stream);
            let before = serde_json::from_str::<Value>(&frame.data).unwrap()["position"]
                .as_u64()
                .unwrap()
                - 1;
            let drive = format!(
                r#"
                await settle();
                const says = function(want, when){{ same(saidBy(["runid"]), [want], when); }};
                says(NONE, "opened");
                source.readyState = 0; source.onerror();
                says(UNREAD, "the stream drops");
                source.onopen();
                says(NONE, "the stream opens again");
                source.on.event({{ data: {data} }});
                await settle();
                says("run 45426cd5-5ff . specs/308-a.md", "a run starts");
                slide({before});
                says("", "back before its start");
                "#,
                data = json!(frame.data),
            );
            format!(
                "{}Object.assign(SNAPSHOT, {snapshot});\n{}",
                said_with_no_run(),
                over_the_served_core(state.path(), &drive)
            )
        } else {
            assert!(
                answer.starts_with("HTTP/1.1 500 "),
                "{case}: the snapshot is refused: {answer}"
            );
            format!(
                r#"{}snapshotRefused = {}; await settle();
                same(saidBy(["runid", "cursor", "statusline"]),
                  [UNREAD, "", "console core failed to load: Error: " + snapshotRefused], "refused");"#,
                said_with_no_run(),
                json!(body_of(&answer)),
            )
        };
        let claim = format!("the header of a project with {case} says only what was read");
        drive_page("", "UTC", true, &drive, &claim);
    }
}
