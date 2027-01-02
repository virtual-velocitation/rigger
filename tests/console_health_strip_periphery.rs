//! Periphery for the two dots of the console's health strip (spec 325): `dash`, whether the page is being
//! updated, and `store`, whether the record can be read. The served page's own script is run under node,
//! over the stand-in browser of `console_page`, whose stream opens, drops and sends what a test says, and
//! a saved copy of a run is, for that it asks for nothing.
//!
//! NOT OWNED HERE: what the stream sends (`dash_console_stream_periphery`), what `/liveness` answers
//! (`dash_liveness_periphery`), and the rail's line over a dropped stream (`console_needs_you_periphery`).

use crate::common;
use crate::console_page::{drive_page, drive_this_page, file_in, run_of};

use common::fixtures::ev;
use common::served::get_raw_reading_run;
use rigger::run::list::Archive;

/// The driver's `dots`, which fails unless the strip shows just the two states given, each beside its own
/// word and in words that say no other state of it, `why` among the store's where that is given;
/// `stopped`, the rail's line that the page stopped updating, null while it shows none; `frame`, which
/// streams one frame; `drop`, which drops the stream; `liveness`, which answers the one ask of `/liveness`
/// that waits; and `HEALTHY`, `unread`, `REFUSED` and `LOST`, what it is answered with.
pub const STRIP: &str = r#"
const SAID = new Map();
const chip = function(name){ const e = document.getElementById(name + "Chip"), said = e.getAttribute("aria-label");
  same([e.within, e.getAttribute("title")], [null, said], name + " says one thing under the pointer and to assistive technology");
  const state = e.className, before = SAID.get(name + said);
  if (!said || (before && before !== state)) throw new Error(name + " says " + state + " as it says " + before + ": " + said);
  SAID.set(name + said, state);
  return { state: state, text: e.textContent, said: said }; };
const dots = function(dash, store, when, why){
  const shown = [chip("dash"), chip("store")];
  same(shown.map(function(c){ return [c.state, c.text]; }), [["sig " + dash, "dash"], ["sig " + store, "store"]], when);
  if (why) same([shown[1].said.includes(why), shown[1].said], [true, shown[1].said], when + ": why"); };
const stopped = function(){ return saidBy(["needsStopped"])[0]; };
const frame = function(kind, data){ source.on[kind]({ data: JSON.stringify(data || {}) }); };
const read = function(why){ frame("read", { failed: why }); };
const drop = function(){ source.readyState = 0; source.onerror(); };
const HEALTHY = function(ask){ ask(true, "healthy"); };
const unread = function(why){ return function(ask){ ask(false, why, 503); }; };
const REFUSED = function(ask){ ask(false, "no such page", 404); };
const LOST = function(ask){ ask.lost("Failed to fetch"); };
const liveness = async function(how){ same(askedLiveness.length, 1, "one ask waits"); how(askedLiveness.shift()); await settle(); };
const opened = async function(){ await settle(); source.onopen(); read(null); };
"#;

/// WHAT EACH DOT SAYS (spec 325) before the first answer, after an opening that failed, and while the page's
/// stream opens, tells of its reads, drops and opens again, at the newest moment and stepped back: `dash`
/// by the one condition the rail's line goes by, and `store` by the last word of each read of the record,
/// whatever `dash` shows.
#[test]
fn the_dots_say_whether_the_page_is_updated_and_whether_the_record_can_be_read() {
    // (the case, whether the core loads, what happens and what is shown)
    let cases = [
        (
            "until the stream opens nothing is known",
            true,
            r#"
            dots("stale", "stale", "before the first answer");
            await settle(); dots("stale", "stale", "read, and the stream not open yet");
            same([stopped(), askedLiveness.length], [null, 0], "and nothing is said or asked of it");
            source.onopen(); dots("good", "good", "open, before its first read is told");
            read(null); dots("good", "good", "its first read is told as good");
            same([stopped(), askedLiveness.length], [null, 0], "before the store is first asked");
            "#,
        ),
        (
            "an opening refused because the record could not be read",
            true,
            r#"
            const WHY = snapshotRefused = "dash: reading the store failed: <b>no store</b>";
            await settle(); dots("warn", "crit", "refused", WHY);
            await liveness(HEALTHY); dots("warn", "crit", "though the store answers healthy", WHY);
            same([stopped(), askedLiveness.length, source], [null, 0, null], "it is asked once, and the page stays so");
            "#,
        ),
        (
            "an opening refused for another cause",
            true,
            r#"
            snapshotRefused = "only a loopback Host"; snapshotStatus = 403;
            await settle(); dots("warn", "stale", "refused");
            await liveness(HEALTHY); dots("warn", "stale", "the store answers healthy");
            same([stopped(), askedLiveness.length], [null, 0], "it is asked once");
            "#,
        ),
        (
            "an opening whose core did not load, over a store that cannot be read",
            false,
            r#"
            await settle(); dots("warn", "stale", "not loaded");
            await liveness(unread("the record cannot be read: no store"));
            dots("warn", "crit", "the store says why", "the record cannot be read: no store");
            "#,
        ),
        (
            "an opening whose core did not load, and whose ask of the store is lost",
            false,
            r#"
            await settle(); await liveness(LOST); dots("warn", "stale", "lost", "Failed to fetch");
            "#,
        ),
        (
            "the store is asked at each heartbeat, and the last word stands",
            true,
            r#"
            await opened(); frame("heartbeat"); dots("good", "good", "asked");
            await liveness(HEALTHY); dots("good", "good", "healthy");
            frame("heartbeat"); await liveness(unread("the record did not answer"));
            dots("good", "crit", "it cannot be read", "the record did not answer");
            frame("heartbeat"); dots("good", "crit", "asked again", "the record did not answer");
            await liveness(LOST); dots("good", "crit", "an ask that is lost takes no word back", "the record did not answer");
            frame("heartbeat"); await liveness(HEALTHY); dots("good", "good", "healthy again");
            frame("heartbeat"); frame("heartbeat");
            const late = askedLiveness.shift(); await liveness(HEALTHY);
            unread("an older answer")(late); await settle(); dots("good", "good", "an older answer comes last");
            "#,
        ),
        (
            "an ask of the store that is refused or lost",
            true,
            r#"
            await opened(); frame("heartbeat"); await liveness(REFUSED); dots("good", "stale", "refused", "no such page");
            frame("heartbeat"); await liveness(LOST); dots("good", "stale", "lost", "Failed to fetch");
            frame("heartbeat"); await liveness(HEALTHY); dots("good", "good", "answered");
            frame("heartbeat"); await liveness(LOST); drop(); dots("warn", "stale", "dropped");
            source.onopen(); dots("good", "good", "a stream opens anew");
            "#,
        ),
        (
            "the stream's own read fails though the store answers healthy",
            true,
            r#"
            await opened(); read("row 7 is no record"); dots("good", "crit", "told", "row 7 is no record");
            frame("heartbeat"); await liveness(HEALTHY); dots("good", "crit", "the store answers healthy", "row 7 is no record");
            read("row 8 is no record"); dots("good", "crit", "for another reason", "row 8 is no record");
            read(null); dots("good", "good", "it reads again");
            "#,
        ),
        (
            "a failed read told before the stream dropped",
            true,
            r#"
            await opened(); read("row 7 is no record"); drop();
            dots("warn", "crit", "dropped", "row 7 is no record");
            source.onopen(); dots("good", "crit", "open again, before its first read is told", "row 7 is no record");
            read(null); dots("good", "good", "on a record that reads");
            "#,
        ),
        (
            "the stream drops and opens again, the slider stepped back",
            true,
            r#"
            await opened(); slide(1); dots("good", "good", "stepped back");
            drop(); dots("warn", "stale", "dropped"); key("ArrowRight"); dots("warn", "stale", "a step on");
            same(chip("dash").said.includes(stopped()), true, "it says what the rail says");
            source.onopen(); dots("good", "good", "open again"); same(stopped(), null, "the rail too");
            read("no store"); dots("good", "crit", "its read fails", "no store"); slide(1); dots("good", "crit", "stepped back", "no store");
            read(null); dots("good", "good", "it reads"); key("End"); dots("good", "good", "live");
            "#,
        ),
        (
            "a first connection that fails is a page that stopped updating",
            true,
            r#"
            await settle(); drop(); dots("warn", "stale", "failed");
            same([stopped() === null, chip("dash").said.includes(stopped())], [false, true], "as the rail says");
            source.onopen(); dots("good", "good", "open at last"); same(stopped(), null, "the rail too");
            "#,
        ),
        (
            "a closed stream whose run is read again",
            true,
            r#"
            await opened(); const closed = source;
            source.readyState = EventSource.CLOSED; source.onerror(); await settle();
            same(source === closed, false, "a stream is opened anew"); dots("warn", "stale", "not open yet");
            source.onopen(); dots("good", "good", "open");
            "#,
        ),
        (
            "a closed stream whose run cannot be read again",
            true,
            r#"
            await opened(); snapshotRefused = "dash: reading the store failed: no store";
            source.readyState = EventSource.CLOSED; source.onerror(); await settle();
            dots("warn", "crit", "refused", snapshotRefused);
            same(chip("dash").said.includes(stopped()), true, "it says what the rail says");
            "#,
        ),
    ];
    for (case, boots, acts) in cases {
        drive_page("#/plan", "UTC", boots, &format!("{STRIP}{acts}"), case);
    }
}

/// FRAMES THAT CEASE WHILE THE STREAM STAYS OPEN (spec 325) stop the page's updating as a drop does, for the
/// rail's line and the dot both, once none has come by the time a second heartbeat is due by the period the
/// stream told: since the last of them, whatever it told of, and until the next. A stream that told no
/// period is waited for by none.
#[test]
fn a_page_whose_frames_cease_says_so_since_the_last_one_until_one_comes() {
    let drive = format!(
        r#"{STRIP}
        const AT = 1767000000000; let at = AT; Date.now = function(){{ return at; }};
        const minute = function(at){{ return new Date(at).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }}); }};
        await opened(); same(__waits.length, 0, "no period is told");
        frame("period", {{ heartbeat_ms: 40 }}); same(__waits.map(function(w){{ return w.ms; }}), [80], "by the period told");
        frame("period", {{ heartbeat_ms: 15000 }});
        const frames = [["event", {{ type: "UnitStarted", position: 6 }}], ["progress"], ["launch"], ["liveness"],
          ["matters", {{ matters: [] }}], ["read", {{ failed: null }}], ["heartbeat"], ["period", {{ heartbeat_ms: 15000 }}]];
        for (const [kind, data] of frames) {{
          at = 60000 * Math.ceil(at / 60000) + 45000; frame(kind, data); dots("good", "good", kind + " comes"); same(stopped(), null, kind);
          const last = minute(at); at += 30000;
          same([elapse(), minute(at) === last], [[30000], false], "a second heartbeat is due after " + kind);
          dots("warn", "stale", "none came after " + kind);
          same([stopped().includes(last), chip("dash").said.includes(stopped())], [true, true], "since " + kind + ", as the rail says");
          slide(1); dots("warn", "stale", "stepped back"); key("End");
        }}
        frame("heartbeat"); same([stopped(), __waits.length], [null, 1], "they come again"); dots("good", "good", "they come again");
        drop(); source.onopen(); same(elapse(), [30000], "a stream that opens is waited for anew"); dots("warn", "stale", "and sends nothing");
        "#
    );
    drive_page("#/plan", "America/New_York", true, &drive, "frames cease");
}

/// A SAVED COPY ASKS FOR NOTHING (spec 325), and shows no strip, whether its core loads or not, which is when
/// the served page asks whether the record can be read.
#[test]
fn a_saved_copy_asks_nothing_of_the_store_and_shows_no_strip() {
    let run = run_of(
        vec![ev("RunStarted", r#"{"run":"r1"}"#)],
        Archive::Read,
        true,
    );
    let raw = get_raw_reading_run("/api/console/run/file?id=r1", move |_| {
        Ok(Some(run.clone()))
    });
    let no_core =
        r#"WebAssembly.instantiate = function(){ return Promise.reject(new Error("no core")); };"#;
    for (claim, before) in [("a copy", ""), ("a copy whose core does not load", no_core)] {
        let drive = format!(
            r#"{before} await settle();
            same([fetched, askedLiveness.length, source, __waits.length], [[], 0, null, 0], "nothing is asked");
            same(document.getElementById("health").hidden, true, "no strip");
            same(document.getElementById("statusline").hidden, {loads}, "premise: whether the core loads");"#,
            loads = before.is_empty(),
        );
        drive_this_page(file_in(&raw), "", "UTC", false, &drive, claim);
    }
}
