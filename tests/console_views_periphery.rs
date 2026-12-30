//! Periphery tests for spec 300: each view of the console is one file of its own. The served page
//! holds each of the seven files once, in the order of the tabs, with the files that stand in a
//! view's place beside it ([`INSIDE`]); and its scripts are run under
//! node, over the stand-in browser of `console_page`, for what the frame tells a view and when, and
//! for what a person sees when a view's script or request fails: the reason in that view's own
//! place, and every other view, the time slider and the palette going on. The tests give a view a
//! second script of their own beside the one its file holds.

use crate::common;
use crate::console_page::{drive_page, drive_this_page};

use common::served::served_console_body;
use rigger::console::VIEWS;
use serde_json::json;
use std::path::Path;

/// `page` with `script` as one more script of each of `views`, run as a view's own is: handed
/// `page`, with the view's name in `VIEW`.
fn with_a_script_in(page: &str, views: &[&str], script: &str) -> String {
    let after_the_views = "<aside class=\"dock\"";
    assert_eq!(page.matches(after_the_views).count(), 1);
    let scripts: String = (views.iter())
        .map(|view| {
            format!("<script>view(\"{view}\", function (page) {{ const VIEW = \"{view}\"; {script} }});</script>")
        })
        .collect();
    page.replace(after_the_views, &format!("{scripts}{after_the_views}"))
}

/// A view's script that notes in `window.told` each thing the view is told, as `[the view, what it
/// was told, the position shown, whether that is live, the selection]`.
const WITNESS: &str = r#"
const note = function(what){ return function(){ const position = page.position();
  (window.told = window.told || []).push([VIEW, what, position.at, position.live, page.selection()]); }; };
page.onShown(note("shown")); page.onMoved(note("moved")); page.onSelected(note("selected"));
page.onRecorded(["UnitStarted", "UnitFailed"], note("recorded"));
"#;

/// The driver's `told`, which fails unless the views were told just `want` since it was last asked.
const TOLD: &str = r#"
const told = function(want, when){ same((window.told || []).splice(0), want, when); };
"#;

/// The files that stand in a view's place beside the view's own, as `(the view, the file, whether it
/// is put first inside the view's section or last)`.
const INSIDE: [(&str, &str, bool); 5] = [
    ("map", "system.html", true),
    ("map", "part.html", false),
    ("map", "part-records.html", false),
    ("map", "memory.html", false),
    ("map", "record.html", false),
];

/// ONE FILE A VIEW: the directory holds the seven views' files and those of [`INSIDE`] and nothing
/// else; each view's own file is the one section of its view; the page holds each once, in the
/// order of the tabs, what stands inside it in its place; and the frame holds none.
#[test]
fn each_view_is_one_file_and_the_page_holds_the_seven_in_the_order_of_the_tabs() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/rigger-dash/src");
    let entries = std::fs::read_dir(src.join("console")).expect("the views have a directory");
    let mut files: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let mut named: Vec<String> = (VIEWS.iter())
        .map(|(view, _)| format!("{view}.html"))
        .chain(INSIDE.iter().map(|(_, file, _)| file.to_string()))
        .collect();
    named.sort();
    assert_eq!(files, named);

    let page = served_console_body();
    let at_once = |text: &str| {
        let found: Vec<usize> = page.match_indices(text).map(|(at, _)| at).collect();
        assert_eq!(found.len(), 1, "the page holds this once: {text}");
        found[0]
    };
    let mut tabs = Vec::new();
    let mut held = Vec::new();
    for (view, _) in VIEWS {
        let read = |file: &str| std::fs::read_to_string(src.join("console").join(file)).unwrap();
        let mut file = read(&format!("{view}.html"));
        let section = format!("<section class=\"view\" data-view=\"{view}\"");
        assert_eq!(
            (
                file.matches("<section").count(),
                file.matches(&section).count()
            ),
            (1, 1),
            "{view}: {file}"
        );
        for (_, inside, first) in INSIDE.iter().filter(|(of, ..)| *of == view) {
            let inside = read(inside);
            assert!(!inside.contains("<section"), "{view}: {inside}");
            let opened = file.find(&section).unwrap();
            let body = opened + file[opened..].find('>').unwrap() + 1;
            let end = file.find("</section>").unwrap();
            file.insert_str(if *first { body } else { end }, &inside);
        }
        tabs.push(at_once(&format!("<button data-view=\"{view}\"")));
        held.push(at_once(&file));
    }
    assert!(tabs.is_sorted(), "the tabs are in the core's order");
    assert!(held.is_sorted(), "the views are in the order of the tabs");
    let frame = std::fs::read_to_string(src.join("console.html")).unwrap();
    assert_eq!(
        frame.matches("<section").count(),
        0,
        "the frame holds no view"
    );
}

/// A VIEW THAT FAILS SAYS SO IN ITS OWN PLACE, each of the seven in turn: what its script throws at
/// its start, on being shown, on the position moving, on the selection changing and on an event
/// being recorded, and what its request fails with, each with its reason. Through all of it another
/// view is shown and told what it follows, the slider moves and the palette runs a command; and
/// each failure but the start's goes when the act that failed next runs whole.
#[test]
fn a_view_that_fails_says_why_in_its_own_place_and_the_rest_of_the_page_goes_on() {
    let faults = r#"
    const fail = function(why){ return function(){ if (!window.mended) throw new Error("no " + why); }; };
    page.onShown(fail("shown")); page.onMoved(fail("moved")); page.onSelected(fail("selected"));
    page.onRecorded(["UnitStarted"], fail("recorded"));
    page.onShown(function(){ return window.mended ? null : Promise.reject(new TypeError("Failed to fetch")); });
    throw new Error("no start");
    "#;
    let served = served_console_body();
    for (at, (view, _)) in VIEWS.iter().enumerate() {
        let (other, label) = VIEWS[(at + 1) % VIEWS.len()];
        let page = with_a_script_in(&served, &[view], faults);
        let page = with_a_script_in(&page, &[other], WITNESS);
        let command = json!({"kind": "view", "id": other, "label": label});
        let drive = format!(
            r##"{TOLD}
            const VIEW = "{view}", OTHER = "{other}";
            CORE.palette_commands = function(){{ return {{ commands: [{command}] }}; }};
            const says = function(reasons, when){{ same(failures(VIEW),
              reasons.map(function(why){{ return "This view failed: " + why; }}), when); }};
            says(["Error: no shown", "Error: no start"], "as the page opens");
            await settle();
            const OPEN = ["Error: no moved", "Error: no shown", "Error: no start", "TypeError: Failed to fetch"];
            says(OPEN, "once the page is loaded"); cursor("LIVE . event 5/5", "loaded");
            push("UnitStarted");
            says(["Error: no moved", "Error: no recorded"].concat(OPEN.slice(1)), "an event is recorded");
            cursor("LIVE . event 6/6", "the stream goes on");
            location.hash = "#/" + VIEW; await settle();
            const ALL = ["Error: no moved", "Error: no recorded", "Error: no selected"].concat(OPEN.slice(1));
            says(ALL, "the selection changes");
            slide(1); cursor("event 1/6 . replay", "the slider goes on");
            told([], "the other view is not shown yet");

            key("k", {{ ctrlKey: true }});
            same(document.getElementById("paletteOverlay").hidden, false, "the palette opens");
            document.getElementById("paletteInput").fire("keydown", {{ key: "Enter", preventDefault: function(){{}} }});
            same([document.getElementById("paletteOverlay").hidden, location.hash], [true, "#/" + OTHER + "?at=1"], "and runs its command");
            key("End"); push("UnitStarted"); await settle();
            told([[OTHER, "shown", 1, false, []], [OTHER, "moved", 6, true, []],
              [OTHER, "moved", 6, true, []], [OTHER, "recorded", 6, true, []]], "the other view goes on");
            same(failures(OTHER), [], "and says no failure");
            says(ALL, "the failures stand while their view is hidden");

            window.mended = true;
            tab(VIEW); await settle();
            says(["Error: no moved", "Error: no recorded", "Error: no selected", "Error: no start"], "shown whole");
            slide(1); await settle();
            says(["Error: no recorded", "Error: no selected", "Error: no start"], "moved whole");
            location.hash = "#/" + VIEW + "/y"; await settle();
            says(["Error: no recorded", "Error: no start"], "selected whole");
            push("UnitStarted"); await settle();
            says(["Error: no start"], "recorded whole");
            "##
        );
        let claim = format!("a failing {view} view says why and stops nothing else");
        drive_this_page(&page, &format!("#/{view}/x"), "UTC", true, &drive, &claim);
    }
}

/// THE BRIEFING'S OWN REQUESTS FAILING, one lost and one refused: each reason is said in the
/// Briefing's place and in no other view's, while the slider moves, a replay runs and the palette
/// opens another view; and showing the Briefing again asks again.
#[test]
fn the_briefings_failed_requests_are_said_there_and_the_rest_of_the_page_goes_on() {
    let views = json!(VIEWS.map(|(view, _)| view));
    let drive = format!(
        r##"
        const REASONS = ["The runs could not be read: Failed to fetch", "What is owed could not be read: no store"];
        const says = function(when){{ same([note("runsNone"), note("owedNone")], REASONS, when);
          same({views}.map(failures), {views}.map(function(){{ return []; }}), when + ", and no view else"); }};
        CORE.palette_commands = function(){{ return {{ commands: [{{ kind: "view", id: "theater", label: "Theater" }}] }}; }};
        await settle();
        for (const n of [0, 1]) {{ asked[n].lost("Failed to fetch"); askedOwed[n](false, "no store"); await settle(); }}
        says("both requests failed"); cursor("LIVE . event 5/5", "live");
        slide(1); cursor("event 1/5 . replay", "the slider goes on");
        document.getElementById("play").click(); __tick(); cursor("LIVE . event 5/5", "a replay runs");
        slide(1); pick();
        const shown = {views}.filter(function(view){{ return !document.querySelector('section.view[data-view="' + view + '"]').hidden; }});
        same([shown, location.hash], [["theater"], "#/theater?at=1"], "the palette opens another view");
        says("behind another view");
        same([asked.length, askedOwed.length], [2, 2], "which asks for neither list");
        tab("brief");
        same([asked.length, askedOwed.length], [3, 3], "the Briefing shown again asks again");
        "##
    );
    let claim = "the Briefing's failed requests stop nothing else";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// A VIEW THAT FAILS AT EVERY NOTICE, shown throughout, stops neither a replay, which steps event by
/// event to its end, nor the stream, which is opened anew when it closes and goes on moving the page.
#[test]
fn a_view_failing_at_every_notice_stops_no_replay_and_no_recovery_of_the_stream() {
    let faults = r#"
    const fail = function(){ throw new Error("always"); };
    page.onShown(fail); page.onMoved(fail); page.onSelected(fail); page.onRecorded(["UnitStarted"], fail);
    "#;
    let page = with_a_script_in(&served_console_body(), &["theater"], faults);
    let drive = r#"
        await settle(); push("UnitStarted"); slide(1); cursor("event 1/6 . replay", "slid back");
        document.getElementById("play").click();
        __tick(); cursor("event 5/6 . replay", "the replay steps");
        __tick(); cursor("LIVE . event 6/6", "to the head");
        same(__tick, null, "where it ends");
        const closed = source; closed.readyState = EventSource.CLOSED; closed.onerror(); await settle();
        same([source !== closed, source.url], [true, "/api/console/stream?since=5"], "a closed stream is opened anew");
        cursor("LIVE . event 5/5", "at what the store holds");
        push("UnitStarted"); cursor("LIVE . event 6/6", "and moves the page"); await settle();
        same(failures("theater"), ["This view failed: Error: always"], "the one act that fails says so once");
    "#;
    let claim = "a view that always fails stops no replay and no stream";
    drive_this_page(&page, "#/theater", "UTC", true, drive, claim);
}

/// ONE ACT, ONE FAILURE: an act a view gives to several notices, and to several types of event, says
/// its failure once, and the next of any of them to run it whole takes that failure away.
#[test]
fn an_act_given_to_several_notices_says_one_failure_until_any_of_them_runs_it_whole() {
    let load = r#"
    const load = function(){ return window.down ? Promise.reject(new TypeError("Failed to fetch")) : Promise.resolve(); };
    window.down = true;
    page.onShown(load); page.onMoved(load); page.onSelected(load); page.onRecorded(["UnitStarted", "UnitFailed"], load);
    "#;
    let page = with_a_script_in(&served_console_body(), &["theater"], load);
    let drive = r##"
        const down = function(){ window.down = true; tab("theater"); slide(1); push("UnitStarted"); push("UnitFailed"); };
        const said = function(want, when){ same(failures("theater"), want, when); };
        await settle();
        for (const [when, notice] of [
          ["shown", function(){ tab("theater"); }],
          ["moved", function(){ slide(5); }],
          ["selected", function(){ location.hash = "#/theater/" + location.hash.length + "?at=1"; }],
          ["the first type recorded", function(){ push("UnitStarted"); }],
          ["the second type recorded", function(){ push("UnitFailed"); }],
        ]) {
          down(); await settle(); said(["This view failed: TypeError: Failed to fetch"], "failed before " + when);
          window.down = false; notice(); await settle(); said([], when);
        }
    "##;
    let claim = "one act says one failure";
    drive_this_page(&page, "#/theater", "UTC", true, drive, claim);
}

/// WHAT THE ADDRESS NAMES IS ONE THING HOWEVER IT WAS OPENED: a courtroom or an agent the palette
/// opens gives its view the selection its address gives when it is followed, so following that
/// address to another moment changes no selection.
#[test]
fn a_selection_is_the_same_from_the_palette_and_from_its_address() {
    let page = with_a_script_in(&served_console_body(), &["court", "agents"], WITNESS);
    for (kind, view, id, selection) in [
        ("courtroom", "court", "u-x", json!(["u-x"])),
        (
            "agent",
            "agents",
            "u-x/implementer#0",
            json!(["u-x", "implementer#0"]),
        ),
    ] {
        let command = json!({"kind": kind, "id": id, "label": id});
        let drive = format!(
            r##"{TOLD}
            CORE.palette_commands = function(){{ return {{ commands: [{command}] }}; }};
            await settle(); pick();
            told([["{view}", "shown", 5, true, {selection}]], "opened by the palette");
            same(location.hash, "#/{view}/{id}", "its address");
            location.hash += "?at=1"; await settle();
            told([["{view}", "moved", 1, false, {selection}]], "its address followed");
            "##
        );
        let claim = format!("one selection for the {kind} {id}");
        drive_this_page(&page, "#/plan", "UTC", true, &drive, &claim);
    }
}

/// WHAT IS SAID IS OF THE LATEST NOTICE: a request that ends after a newer one of the same notice
/// neither says its failure nor takes the newer one's away.
#[test]
fn an_older_request_that_ends_late_changes_nothing_that_is_said() {
    let page = with_a_script_in(
        &served_console_body(),
        &["map"],
        "page.onShown(function(){ return new Promise(function(done, lost){ (window.asks = window.asks || []).push([done, lost]); }); });",
    );
    let drive = r#"
        await settle();
        const asks = window.asks, said = function(want, when){ same(failures("map"), want, when); };
        same(asks.length, 2, "asked at its showing and once the stream is open");
        asks[1][0](); await settle(); asks[0][1](new Error("old")); await settle();
        said([], "an older failure");
        tab("map"); tab("map");
        asks[3][1](new Error("new")); await settle(); asks[2][0](); await settle();
        said(["This view failed: Error: new"], "an older success");
        tab("map"); asks[4][0](); await settle();
        said([], "a newer success");
    "#;
    let claim = "what a view says is of its latest request";
    drive_this_page(&page, "#/map", "UTC", true, drive, claim);
}

/// WHAT A VIEW IS TOLD, AND WHEN: while it is shown, and never while it is hidden, that it is shown,
/// again once the stream is open and once a closed one is recovered; that the position moved, by the
/// stream, the slider, the keys or a replay; that the selection changed; and that an event of a type
/// it names was recorded. An address set while the page is open is followed as one it opened at is,
/// ending a replay, and the page's own writing of the address is not followed.
#[test]
fn a_shown_view_is_told_what_happens_and_a_hidden_one_nothing() {
    let page = with_a_script_in(&served_console_body(), &["court", "map"], WITNESS);
    let drive = format!(
        r##"{TOLD}
        const court = function(what, at, live, selection){{ return ["court", what, at, live, selection]; }};
        const map = function(what, at, live){{ return ["map", what, at, live, []]; }};
        told([court("shown", 0, true, ["u1", "2"])], "as the page opens");
        await settle();
        told([court("moved", 1, false, ["u1", "2"]), court("shown", 1, false, ["u1", "2"])], "once the stream is open");
        push("UnitStarted"); push("UnitStatus");
        told([court("recorded", 1, false, ["u1", "2"])], "back in time, an event it names and one it does not");
        key("End"); push("UnitFailed");
        told([court("moved", 6, true, ["u1", "2"]), court("moved", 6, true, ["u1", "2"]),
          court("recorded", 6, true, ["u1", "2"])], "live");
        key("ArrowLeft"); slide(1);
        told([court("moved", 5, false, ["u1", "2"]), court("moved", 1, false, ["u1", "2"])], "stepped and slid");
        same(location.hash, "#/court/u1/2?at=1", "the address keeps the moment");
        await settle(); told([], "which the page does not follow");

        location.hash = "#/court/u2?at=5"; await settle();
        told([court("selected", 1, false, ["u2"]), court("moved", 5, false, ["u2"])], "another selection and moment");
        location.hash = "#/court/u2"; await settle();
        told([court("moved", 6, true, ["u2"])], "the same selection, live");
        document.getElementById("play").click();
        told([court("moved", 6, false, ["u2"])], "a replay starts");
        location.hash = "#/map?at=99"; await settle();
        told([map("shown", 6, false), map("moved", 6, false)], "another view, past the last event");
        same([__tick, location.hash], [null, "#/map?at=6"], "the replay ended");

        tab("court"); tab("court"); key("5");
        same(location.hash, "#/plan?at=6", "a digit opens its tab");
        told([court("shown", 6, false, []), court("shown", 6, false, [])], "a tab clicked twice, then left");
        CORE.palette_commands = function(){{ return {{ commands: [{{ kind: "courtroom", id: "u3", label: "u3" }}] }}; }};
        pick();
        told([court("shown", 6, false, ["u3"])], "a courtroom from the palette");
        same(location.hash, "#/court/u3?at=6", "which the address keeps");
        tab("court"); pick();
        told([court("selected", 6, false, []), court("shown", 6, false, []),
          court("selected", 6, false, ["u3"]), court("shown", 6, false, ["u3"])], "a selection left and taken in the same view");

        key("End"); told([court("moved", 6, true, ["u3"])], "live again");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        told([court("moved", 5, true, ["u3"]), court("shown", 5, true, ["u3"])], "a closed stream is recovered");
        "##
    );
    let claim = "a shown view is told what happens";
    drive_this_page(&page, "#/court/u1/2?at=1", "UTC", true, &drive, claim);
}

/// AN ADDRESS THE PAGE IS OPENED AT OR SENT TO BEFORE IT HAS LOADED: one naming no view leaves the
/// first tab shown, with no selection of its own, and stands as it was written; and one set while
/// the page loads is the one it opens at.
#[test]
fn an_address_set_before_the_page_has_loaded_is_the_one_it_opens_at() {
    let page = with_a_script_in(&served_console_body(), &["fleet", "plan"], WITNESS);
    // (the address set while the page loads, what is told by it, the address then kept)
    let cases = [
        (
            "#/nowhere/x",
            json!([
                ["fleet", "moved", 5, true, []],
                ["fleet", "shown", 5, true, []]
            ]),
            "#/nowhere/x",
        ),
        (
            "#/plan/z?at=1",
            json!([
                ["plan", "shown", 0, true, ["z"]],
                ["plan", "moved", 1, false, ["z"]],
                ["plan", "shown", 1, false, ["z"]]
            ]),
            "#/plan/z?at=1",
        ),
    ];
    for (address, tells, kept) in cases {
        let drive = format!(
            r##"{TOLD}
            told([["fleet", "shown", 0, true, []]], "as the page opens");
            location.hash = {address}; await settle();
            told({tells}, "once it has loaded");
            same(location.hash, {kept}, "the address");
            "##,
            address = json!(address),
            kept = json!(kept),
        );
        let claim = format!("a page sent to {address} while it loads opens there");
        drive_this_page(&page, "#/nowhere/x", "UTC", true, &drive, &claim);
    }
}

/// THE CORE'S ANSWER, through the page's one function that calls it: a view that asks before the
/// core has loaded says that it has not, and draws once it has; and one whose core never loads goes
/// on saying so while the Briefing's lists are asked for.
#[test]
fn a_view_that_needs_the_core_says_it_is_not_loaded_until_it_is() {
    let asks = "page.onShown(function(){ window.heard = page.callOp(\"an_op\", { a: 1 }); });";
    let page = with_a_script_in(&served_console_body(), &["theater"], asks);
    let missing = "This view failed: Error: the console core is not loaded";
    for (boots, said, heard) in [
        (true, json!([]), json!({"got": {"a": 1}})),
        (false, json!([missing]), json!("nothing")),
    ] {
        let drive = format!(
            r#"
            window.heard = "nothing";
            CORE.an_op = function(input){{ return {{ got: input }}; }};
            same(failures("theater"), [{missing}], "before it has loaded");
            await settle();
            same([failures("theater"), window.heard], [{said}, {heard}], "after");
            tab("brief");
            same([asked.length, askedOwed.length], [1, 1], "the Briefing asks");
            "#,
            missing = json!(missing),
        );
        let claim = "a view says that the core is not loaded";
        drive_this_page(&page, "#/theater", "UTC", boots, &drive, claim);
    }
}

/// The page as it is served, with no script of a test's: no view says a failure as it opens, is
/// shown, or is moved through.
#[test]
fn no_view_of_the_served_page_fails() {
    let views = json!(VIEWS.map(|(view, _)| view));
    let drive = format!(
        r#"
        await settle();
        for (const view of {views}) {{ tab(view); slide(1); key("End"); push("UnitStarted"); await settle();
          same(failures(view), [], view); }}
        "#
    );
    drive_page("", "UTC", true, &drive, "no view of the page fails");
}
