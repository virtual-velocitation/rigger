//! Periphery for the times of the console's slider, under every view: what its readout says of the moment
//! it is at, and the labels of its hours. The served page's own script is run under node, over the stand-in
//! browser of `console_page` and the core the dash serves, in two zones, one at half an hour past the hour.
//!
//! NOT OWNED HERE: which hours are ticked and at which record (`rigger-console`'s `scrub_track`), and where
//! the knob, the ticks and the marks stand (`console_position_model_periphery`).

use crate::console_page::{drive_page, over_the_served_core};

/// A run of 1 January 2026, whose records stand far along the log, and the driver's `shows`, which fails
/// unless the readout says `words` after the time `seconds` into that day, where one is given, with that
/// time in full under the pointer, and the slider says the same time and the place `place` to assistive
/// technology; and `hours`, the text of each label and where it stands.
const TIMES: &str = r#"
const DAY = 1767225600, of = function(h, m, s){ return (h * 60 + m) * 60 + s; };
const clock = function(seconds){ return new Date((DAY + seconds) * 1000).toLocaleTimeString("en-GB", { timeZone: process.env.TZ, hour: "2-digit", minute: "2-digit" }); };
const record = function(position, seconds, type, data){ return { position: position, recorded_at: DAY + seconds, type: type || "DecisionMade", data: data || { id: "d-" + position } }; };
Object.assign(SNAPSHOT, { run_id: "r1", head: 10000, events: [
  record(9000, of(13, 10, 0), "RunStarted", { run: "r1" }), record(9100, of(14, 5, 0)), record(9110, of(15, 1, 0)),
  record(9120, of(16, 2, 0)), record(9990, of(17, 4, 40)), record(10000, of(17, 5, 0))] });
const get = function(id){ return document.getElementById(id); };
const shows = function(before, seconds, words, place, when){
  const full = seconds === null ? "" : timeSaid(DAY + seconds);
  const time = seconds === null ? "" : clock(seconds) + " " + full.split(" ").pop() + " . ";
  cursor(before + time + words, when);
  same([get("cursor").title, get("range").getAttribute("aria-valuetext")], [full, full ? full + " . " + place : place], when + ", in full"); };
const hours = function(){ return get("ticks").kids.map(function(k){ return [k.textContent, k.style.left]; }); };
const comes = function(wire){ source.on.event({ data: JSON.stringify(wire) }); };
"#;

/// Drive the page with `acts` in both zones.
fn drive_in_two_zones(acts: &str, claim: &str) {
    let state = tempfile::tempdir().unwrap();
    for tz in ["America/Chicago", "Asia/Kolkata"] {
        let acts = over_the_served_core(state.path(), &format!("await settle();\n{acts}"));
        drive_page("", tz, true, &format!("{TIMES}\n{acts}"), claim);
    }
}

/// THE READOUT SAYS WHEN THE MOMENT SHOWN WAS, in the reader's zone, which it names, and how far before live
/// that is, which grows as records come; and where no time is known, it gives none.
#[test]
fn the_readout_says_the_time_at_the_cursor_and_how_far_before_live_it_is() {
    let acts = r##"
        shows("LIVE ", of(17, 5, 0), "event 10000/10000", "event 10000/10000", "live");
        slide(9990); shows("", of(17, 4, 40), "event 9990/10000 . 20s before live", "event 9990/10000", "20 seconds back");
        slide(9115); shows("", of(15, 1, 0), "event 9115/10000 . 2h 04m before live", "event 9115/10000", "hours back, between two records");
        location.hash = "#/plan?at=1"; await settle(); shows("", null, "event 1/10000 . replay", "event 1/10000", "before the start");
        slide(9990); comes(record(10010, of(17, 6, 30))); shows("", of(17, 4, 40), "event 9990/10010 . 1m before live", "event 9990/10010", "a record comes");
        comes({ position: 10020, type: "DecisionMade", data: { id: "d" } });
        shows("", of(17, 4, 40), "event 9990/10020 . replay", "event 9990/10020", "the newest has no time");
        key("End"); shows("LIVE . ", null, "event 10020/10020", "event 10020/10020", "live, with no time");
    "##;
    drive_in_two_zones(acts, "the readout says the time at the cursor");
}

/// EACH HOUR IS LABELLED with the time it has in the reader's zone, over its tick, but where the label would
/// overlap the one kept before it: that one is left out, and its tick stays. What fits follows the width.
#[test]
fn each_hour_is_labelled_where_its_label_fits() {
    let acts = r#"
        const ticks = function(){ return get("rail").kids.filter(function(k){ return k.className === "tick"; }).map(function(k){ return k.style.left; }); };
        const wide = function(px){ get("ticks").clientWidth = px; window.fire("resize"); };
        const all = [[14, "10%"], [15, "11%"], [16, "12%"], [17, "99%"]].map(function(t){ return [clock(of(t[0], 0, 0)), t[1]]; });
        wide(5000); same(hours(), all, "50 px apart"); same(ticks(), all.map(function(t){ return t[1]; }), "each over its tick");
        wide(2500); same(hours(), [all[0], all[2], all[3]], "25 px apart, the third clear of the first"); same(ticks().length, 4, "every tick stays");
        wide(300); same(hours(), [all[0], all[3]], "3 px apart"); same(ticks().length, 4, "every tick stays, narrower");
    "#;
    drive_in_two_zones(acts, "each hour is labelled where its label fits");
}


/// THE KEYS OF THE FOCUSED SLIDER go from event to event, over the positions between that hold none, to the
/// first one held and to live.
#[test]
fn the_focused_slider_steps_from_event_to_event() {
    let drive = r#"
        Object.assign(SNAPSHOT, { events: [{ position: 10 }, { position: 14 }, { position: 40 }], head: 40 });
        await settle();
        const range = document.getElementById("range");
        const press = function(k, held){ let kept = false;
          range.fire("keydown", Object.assign({ key: k, preventDefault: function(){ kept = true; } }, held)); return [range.value, kept]; };
        same(press("ArrowLeft"), ["14", true], "left"); same(press("ArrowDown"), ["10", true], "down");
        same(press("ArrowRight"), ["14", true], "right"); same(press("ArrowUp"), ["40", true], "up");
        same(press("Home"), ["10", true], "home"); cursor("event 10/40 . replay", "at the first event held");
        same(press("End"), ["40", true], "end"); cursor("LIVE . event 40/40", "live");
        same(press("ArrowLeft", { altKey: true }), ["40", false], "the browser's own way back");
    "#;
    drive_page("", "UTC", true, drive, "the focused slider steps by event");
}


/// THE PLAY BUTTON shows what pressing it does: pause while it plays, and play again once stopped or at the
/// head.
#[test]
fn the_play_button_shows_pause_while_it_plays() {
    let drive = r#"
        await settle(); slide(1);
        const play = document.getElementById("play"), sign = function(){ return play.textContent; };
        play.click(); same(sign(), "\u23f8", "it plays"); play.click(); same(sign(), "\u25b6", "stopped");
        play.click(); same(sign(), "\u23f8", "it plays again"); __tick(); same([sign(), __tick], ["\u25b6", null], "at the head");
    "#;
    drive_page("", "UTC", true, drive, "the play button shows what it does");
}
