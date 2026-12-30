//! Periphery tests for spec 304: the Knowledge view leads to the project's memory at `#/map/memory`.
//! The built binary's dash is asked for it over a record two clones write, where it answers what
//! `rigger peers` says in the same folder, over more records than that command prints and a reset of the
//! runs, over a project with no record and over a store that cannot
//! be read; the route is proven to read the memory alone; and the served page's own script is run
//! under node, over a stand-in browser built from the served markup, for how a person comes to the
//! memory and back, what is read of each record, and what stands in the list's place where there is
//! none.

use crate::common;
use crate::console_page::{dash_over, drive_page, drive_this_page, json_at};

use common::cli::{
    clone_at, init_event_log, read_run_events, rigger_file, run_rigger_envs, run_rigger_ok,
    seed_on_the_run, temp_project, this_host,
};
use common::fixtures::{
    a_harm, a_question, answering, claiming, decision, ev_value, lens_finding, raising, stamped,
    started, NOT_A_DATABASE, NOT_A_DATABASE_BYTES, OF_B,
};
use common::served::{
    body_of, get_raw_reading_memory, header_value, http_probe, served_console_body, split_response,
};
use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED};
use rigger::eventstore::Event;
use rigger::run::stamp::META_CLONE;
use rigger::sidecar::Sidecar;
use rigger::spawn::META_SPAWN;
use serde_json::{json, Value};

/// The route the page asks for the memory.
const MEMORY: &str = "/api/console/memory";

/// What the page says where the memory holds no record at all.
const NOTHING_LEARNED: &str = "nothing learned yet; this fills as work is done";

/// The decision `id`, summarized `<id> is so`.
fn ruling(id: &str) -> Event {
    decision(json!({"id": id, "summary": format!("{id} is so")}))
}

/// GIVEN a record on which this clone has made two runs and another clone two since, with records of
/// each, one made outside a run, one from before the stamps, one replaced, one restated, and beside
/// them an obligation, a question with its answer and a claim on it, and what a session was told,
/// WHEN the built dash is asked for the memory, whatever instance the request names, THEN it lists the
/// records `rigger peers` marks LIVE in the same folder and no other, the newest first, each with its
/// run, and counts those that command marks HISTORICAL. It marks as the command does whichever
/// clone's run is the newest: a finding of the other clone's ended run is no earlier run's here.
#[test]
fn the_built_dash_lists_what_rigger_peers_says_is_in_force() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let ours = |run: &'static str| [run, clone.as_str(), host.as_str(), "engine"];
    let ended = ["run-b0", OF_B[1], OF_B[2], OF_B[3]];
    let of_a_spawn =
        |body: Value| ev_value(TYPE_DECISION_MADE, body).with_meta(META_SPAWN, "u1/implementer#0");
    let told = json!({"session": "s", "records": [{"id": "d-old", "position": 1}]});
    let owed = json!({"owner": "op", "reason": "r", "closes": "c"});
    for event in [
        ruling("d-old"),
        ruling("d-replaced"),
        started(ours("run-1")),
        stamped(lens_finding("f-of-run-1"), ours("run-1")),
        started(ours("run-2")),
        stamped(lens_finding("f-of-run-2"), ours("run-2")),
        stamped(ruling("d-restated"), ours("run-2")),
        started(ended),
        stamped(lens_finding("f-of-b0"), ended),
        started(OF_B),
        stamped(lens_finding("f-of-b"), OF_B),
        ruling("d-outside").with_meta(META_CLONE, clone.as_str()),
        ev_value(
            TYPE_LESSON_LEARNED,
            json!({"id": "d-restated", "summary": "said again"}),
        ),
        decision(json!({"id": "d-new", "summary": "<b>new</b>", "supersedes": "d-replaced"})),
        decision(json!({"id": "o-1", "summary": "due", "owed": owed})),
        decision(raising("q-1", "wait?", &a_question())),
        decision(answering("a-1", "q-1", "wait")),
        of_a_spawn(claiming("c-1", "q-1", a_harm())),
        of_a_spawn(json!({"id": "told-s-1", "summary": "Told session s", "told": told})),
    ] {
        seed_on_the_run(root, event);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answer = json_at(&served, MEMORY);

    let run = |id: &str| json!({"kind": "run", "id": id});
    let (outside, none) = (json!({"kind": "outside"}), json!({"kind": "not-recorded"}));
    // (the kind, the id, the summary, the run), newest first
    let in_force = [
        ("decision", "d-new", "<b>new</b>", none.clone()),
        ("lesson", "d-restated", "said again", none.clone()),
        ("decision", "d-outside", "d-outside is so", outside),
        ("finding", "f-of-b", "s", run("run-b")),
        ("finding", "f-of-b0", "s", run("run-b0")),
        ("finding", "f-of-run-2", "s", run("run-2")),
        ("decision", "d-old", "d-old is so", none),
    ];
    let log = read_run_events(root);
    let recorded = |id: &str| {
        let named = |e: &&Event| e.decode::<Value>().is_some_and(|body| body["id"] == id);
        rigger::console::unix_seconds(log.iter().rfind(named).unwrap().recorded_at)
    };
    let rows: Vec<Value> = (in_force.iter())
        .map(|(kind, id, summary, run)| {
            json!({"kind": kind, "id": id, "summary": summary, "at": recorded(id), "run": run,
                   "mark": null})
        })
        .collect();
    assert_eq!(answer, json!({"records": rows, "historical": 3}));
    let named = json_at(&served, &format!("{MEMORY}?instance=another"));
    assert_eq!(named, answer, "an instance changes nothing");

    let printed = run_rigger_ok(root, &["peers"]);
    let marked = |label: &str| -> Vec<(&str, &str)> {
        let mut lines: Vec<_> = (printed.lines())
            .filter(|line| line.contains(&format!(" | {label}")))
            .map(|line| {
                let (named, _) = line.split_once(" | ").unwrap();
                (named, line.rsplit_once(" | ").unwrap().1)
            })
            .collect();
        lines.sort();
        lines
    };
    let mut listed: Vec<(String, &str)> = (in_force.iter())
        .map(|(kind, id, summary, _)| (format!("{kind} {id}"), *summary))
        .collect();
    listed.sort();
    let listed: Vec<(&str, &str)> = listed.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    assert_eq!(marked("LIVE"), listed, "{printed}");
    assert_eq!(marked("HISTORICAL: ").len(), 3, "{printed}");
}

/// GIVEN more records in force than `rigger peers` prints before it says how many it left out, each
/// with a summary longer than its line holds, and one of a run that ended, WHEN the built dash is asked
/// for the memory, THEN it lists every one with its summary whole. `rigger reset --runs`, which takes
/// the ended run's decision out of the graph, takes nothing out of the memory.
#[test]
fn the_memory_is_whole_where_the_peers_reply_is_cut_and_outlives_a_reset_of_the_runs() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let (clone, host) = (clone_at(root).0, this_host());
    let of = |run: &'static str| [run, clone.as_str(), host.as_str(), "engine"];
    let long = "w".repeat(600);
    let long_of = |id: &str| json!({"id": id, "summary": long});
    seed_on_the_run(root, started(of("run-1")));
    let ended = long_of("d-ended").to_string();
    run_rigger_ok(root, &["emit", TYPE_DECISION_MADE, &ended]);
    seed_on_the_run(root, started(of("run-2")));
    let mut ids = vec!["d-ended".to_string()];
    for n in 0..90 {
        let id = format!("d-{n}");
        seed_on_the_run(root, stamped(decision(long_of(&id)), of("run-2")));
        ids.push(id);
    }
    ids.reverse();
    let state = tempfile::tempdir().unwrap();
    let holds_all = |when: &str| {
        let (_dash, served) = dash_over(root, state.path());
        let answer = json_at(&served, MEMORY);
        let read: Vec<(&str, &str)> = (answer["records"].as_array().unwrap().iter())
            .map(|r| (r["id"].as_str().unwrap(), r["summary"].as_str().unwrap()))
            .collect();
        let whole: Vec<(&str, &str)> = ids.iter().map(|id| (id.as_str(), long.as_str())).collect();
        assert_eq!(read, whole, "{when}");
        assert_eq!(answer["historical"], 0, "{when}");
    };
    let printed = run_rigger_ok(root, &["peers"]);
    let lines = printed.lines().filter(|line| line.contains(" | LIVE | "));
    assert!(lines.count() < ids.len(), "the reply is cut: {printed}");

    holds_all("before the reset");
    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok && out.contains("pruned 1 "), "{out}\n{err}");
    holds_all("after the reset");
}

/// GIVEN a project with no log, WHEN its dash is asked for the memory, THEN it answers one that holds
/// nothing and makes no log. GIVEN the store then cannot be read, THEN the answer is a 500 that says
/// why, never an empty memory, and once it is repaired the same dash answers again.
#[test]
fn a_project_with_no_record_has_an_empty_memory_and_a_broken_store_says_why() {
    let project = temp_project();
    let root = project.path();
    std::fs::create_dir_all(rigger_file(root, "")).unwrap();
    let state = tempfile::tempdir().unwrap();
    let log = rigger_file(root, "events.db");
    let (_dash, served) = dash_over(root, state.path());
    let none = json!({"records": [], "historical": 0});
    assert_eq!(json_at(&served, MEMORY), none, "no log");
    assert!(!log.exists(), "the read makes no log");

    std::fs::write(&log, NOT_A_DATABASE_BYTES).unwrap();
    let answer = http_probe(&served, MEMORY).expect("the dash answers");
    let why = format!("dash: reading the store failed: event store: {NOT_A_DATABASE}");
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (Some("HTTP/1.1 500 Internal Server Error"), why.as_str())
    );
    std::fs::remove_file(&log).unwrap();
    assert_eq!(json_at(&served, MEMORY), none, "repaired");
}

/// THE MEMORY IS ASKED FOR BY ITSELF: its route answers from the memory's provider alone, every other
/// refusing to be asked.
#[test]
fn the_memorys_route_reads_the_memory_alone() {
    let raw = get_raw_reading_memory(MEMORY, || Ok(Sidecar::default()));
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(
        header_value(headers, "Content-Type"),
        Some("application/json")
    );
    assert_eq!(body, br#"{"records":[],"historical":0}"#);
}

/// `drive` over the memory's place: `at`, an element of the Knowledge view by its id; `shown`, what
/// stands there, each paragraph as its words and each table as its label and its rows of cells, each
/// cell as its own texts; `links`, each link there as its words and address; `memory`, the answer that
/// holds `records` in force beside `historical`; `record`, one record with what `given` says of it;
/// `answer`, which answers the latest request; and `again`, which leaves the memory for the groups and
/// comes back to it.
fn over_the_memory(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "map") throw new Error("the Knowledge view holds no element " + id); return e; }};
        const within = function(e){{ return [e].concat(e.kids.flatMap(within)); }};
        const lines = function(table){{ return table.kids.flatMap(function(part){{ return part.kids.map(function(tr){{ return tr.kids.map(texts); }}); }}); }};
        const shown = function(){{ return at("memoryRead").kids.map(function(kid){{
          return kid.tagName === "TABLE" ? [kid.getAttribute("aria-label")].concat(lines(kid)) : kid.textContent; }}); }};
        const anchors = function(){{ return within(at("memoryRead")).filter(function(e){{ return e.tagName === "A"; }}); }};
        const links = function(){{ return anchors().map(function(a){{ return [a.textContent, a.getAttribute("href")]; }}); }};
        const memory = function(records, historical){{ return {{ records: records, historical: historical || 0 }}; }};
        const record = function(given){{ return Object.assign({{ kind: "decision", id: "d-1", summary: "one", at: 1000000000,
          run: {{ kind: "outside" }}, mark: null }}, given); }};
        const answer = async function(ok, body){{ askedMemory[askedMemory.length - 1](ok, body); await settle(); }};
        const again = async function(){{ for (const hash of ["#/map", "#/map/memory"]) {{ location.hash = hash; await settle(); }} }};
        const HEAD = [["Kind"], ["Record"], ["Recorded"], ["Run"]];
        {drive}"##
    )
}

/// THE KNOWLEDGE VIEW LEADS TO THE MEMORY AND THE MEMORY BACK: the groups' place holds a link to it,
/// and the memory's own a link to the groups, each at the moment the slider shows. At its address,
/// and at every address under it but a record's, the memory stands alone, whatever part has that id:
/// no group shows and no part is asked for. At a record's address the memory's list does not stand
/// either, and with no such address in place it is hidden and asks for nothing.
#[test]
fn the_knowledge_view_leads_to_the_memory_and_back() {
    let drive = over_the_memory(
        r##"
        const stands = function(){ return ["groups", "part", "memory"].filter(function(id){ return !at(id).hidden; }); };
        const leads = function(id){ return [at(id).textContent, at(id).getAttribute("href")]; };
        await settle();
        same([stands(), askedMemory.length], [["groups"], 0], "the groups at first");
        same(leads("groupsMemory"), ["The project's memory", "#/map/memory"], "with a link");
        slide(1); same(leads("groupsMemory")[1], "#/map/memory?at=1", "which keeps the moment");
        at("groupsMemory").click(); await settle();
        same([location.hash, stands(), askedMemory.length], ["#/map/memory?at=1", ["memory"], 1], "the memory opens");
        same([shown(), leads("memoryBack")], [["Reading the memory."], ["Back to the groups", "#/map?at=1"]], "and is awaited");
        same([at("memoryToday").hidden, at("memoryToday").textContent],
          [false, "As of today: the time slider does not move the memory."], "stepped back it is today's");
        key("End"); same([at("memoryToday").hidden, leads("memoryBack")[1]], [true, "#/map"], "live");
        const asked = askedGroups.length;
        for (const under of ["#/map/memory/", "#/map/memory/x/y", "#/map/memory/records", "#/map/memory/x/record"]) {
          location.hash = under; await settle(); same(stands(), ["memory"], under);
        }
        same([askedPart.length, askedGroups.length], [0, asked], "no part and no group is asked for");
        const count = askedMemory.length;
        for (const [other, places] of [["#/map/memory/record/d-1", []], ["#/map/src/memory", ["part"]], ["#/map/memory.rs", ["part"]]]) {
          location.hash = other; await settle(); same(stands(), places, other);
        }
        same([askedMemory.length, askedPart.map(function(a){ return a.url; })],
          [count, ["/api/console/part?id=src%2Fmemory", "/api/console/part?id=memory.rs"]], "hidden it asks for nothing");
        location.hash = "#/map/memory"; await settle(); at("memoryBack").click(); await settle();
        same([location.hash, stands()], ["#/map", ["groups"]], "the way back");
        "##,
    );
    let claim = "the Knowledge view leads to the memory and back";
    drive_page("#/map", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF EACH RECORD, in the order the answer has them, opened from the address
/// alone and whether or not the console's core loads: its kind, its id, its summary, when it was
/// recorded in the reader's own zone, and its run, or that it was recorded outside a run, or that its
/// run is not recorded. Its id leads to its own address, whatever the id holds, at the moment the
/// slider shows. A blank id or summary is said not to be recorded, and text that holds markup shows as
/// text.
#[test]
fn a_person_reads_each_record_in_force_and_goes_to_its_address() {
    let drive = over_the_memory(
        r##"
        await settle();
        await answer(true, memory([
          record({ kind: "lesson", id: "l/1 %2F?<b>", summary: "<i>three</i>", at: 1000003600, run: { kind: "run", id: "<b>r/1</b>" } }),
          record({ kind: "finding", id: "f-1", summary: "two" }),
          record({ run: { kind: "not-recorded" } }),
          record({ id: "", summary: "" }),
        ], 4));
        const when = function(seconds){ return new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }); };
        const T = when(1000000000);
        same(shown(), [["The records in force, newest first", HEAD,
          [["lesson"], ["l/1 %2F?<b>", "<i>three</i>"], [when(1000003600)], ["<b>r/1</b>"]],
          [["finding"], ["f-1", "two"], [T], ["recorded outside a run"]],
          [["decision"], ["d-1", "one"], [T], ["run not recorded"]],
          [["decision"], ["id: not recorded", "summary: not recorded"], [T], ["recorded outside a run"]]]], "the records");
        const LINKS = [["l/1 %2F?<b>", "#/map/memory/record/l/1 %252F%3F<b>"], ["f-1", "#/map/memory/record/f-1"],
          ["d-1", "#/map/memory/record/d-1"], ["id: not recorded", "#/map/memory/record/"]];
        same(links(), LINKS, "each leads to its address");
        if (document.getElementById("range").disabled !== false) return; // no run is loaded to step back in
        const stood = shown(); slide(1);
        same([links(), shown(), askedMemory.length],
          [LINKS.map(function(l){ return [l[0], l[1] + "?at=1"]; }), stood, 2], "at the slider's moment, and as it is today");
        anchors()[1].click(); await settle();
        same(location.hash, "#/map/memory/record/f-1?at=1", "followed");
        "##,
    );
    for (boots, tz) in [(true, "Asia/Tokyo"), (false, "America/New_York")] {
        let claim = format!("a person reads the memory in {tz}, the core loading: {boots}");
        drive_page("#/map/memory", tz, boots, &drive, &claim);
    }
}

/// THE ONE DRAWING OF A RECORD'S ROW says why a historical record is one, in the words `rigger peers`
/// has for it, and those words lead to the record that replaced it where the memory holds it. The
/// frame offers it to every view: here a second script of the Knowledge view draws with it.
#[test]
fn a_historical_record_is_marked_with_its_reason_which_leads_to_what_replaced_it() {
    let page = served_console_body().replace(
        "<aside class=\"dock\"",
        "<script>view(\"map\", function (page) { window.page = page; });</script><aside class=\"dock\"",
    );
    let drive = over_the_memory(
        r##"
        await settle();
        const mark = function(reason, by){ return record({ mark: { reason: reason, by: by } }); };
        const table = window.page.recordsTable("Some", [
          mark("superseded by d/2", { id: "d/2", listed: true }),
          mark("superseded by <b>o-1</b>", { id: "<b>o-1</b>", listed: false }),
          mark("restated later", null),
          record({}),
        ], window.page.links());
        same([table.getAttribute("aria-label")].concat(lines(table).slice(1).map(function(cells){ return cells[1]; })),
          ["Some", ["d-1", "one", "Historical: ", "superseded by d/2"], ["d-1", "one", "Historical: ", "superseded by <b>o-1</b>"],
            ["d-1", "one", "Historical: ", "restated later"], ["d-1", "one"]], "the marks");
        const D = ["d-1", "#/map/memory/record/d-1"];
        same(within(table).filter(function(e){ return e.tagName === "A"; }).map(function(a){ return [a.textContent, a.getAttribute("href")]; }),
          [D, ["superseded by d/2", "#/map/memory/record/d/2"], D, D, D], "what they lead to");
        "##,
    );
    let claim = "a historical record is marked with its reason";
    drive_this_page(&page, "#/map/memory", "UTC", true, &drive, claim);
}

/// WHAT STANDS WHERE THERE IS NO LIST: with no record at all, that nothing is learned yet; with records
/// of which none is in force, that, and how many are historical; and where the memory could not be
/// read, why, as text, while the rest of the page goes on and the next answer takes the words away.
/// The memory is asked for each time it comes to be shown at its address, by no timer, what stands
/// staying until the answer, and an older answer never takes a newer one's place.
#[test]
fn an_empty_memory_or_one_that_cannot_be_read_says_so_in_the_lists_place() {
    let drive = over_the_memory(&format!(
        r##"
        const count = function(want, when){{ same(askedMemory.length, want, when); }};
        await settle(); count(2, "as the page opens and once the stream is open");
        const ONE = [["The records in force, newest first", HEAD, [["decision"], ["d-1", "one"],
          [new Date(1e12).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }})], ["recorded outside a run"]]]];
        for (const [what, given, words] of [
          ["no record", memory([]), {nothing}],
          ["one historical", memory([], 1), "No record is in force: 1 is historical."],
          ["several historical", memory([], 12), "No record is in force: 12 are historical."],
        ]) {{ await answer(true, given); same(shown(), [words], what); await again(); same(shown(), [words], what + " stands"); }}
        const WHY = "dash: reading the store failed: <b>why</b>";
        for (const [end, why] of [
          [function(asked){{ asked(false, WHY); }}, WHY],
          [function(asked){{ asked.lost("Failed to fetch"); }}, "Failed to fetch"],
        ]) {{
          end(askedMemory[askedMemory.length - 1]); await settle();
          same(shown(), ["The memory could not be read: " + why], why);
          same(failures("map").filter(function(said){{ return /failed:/.test(said); }}), [], "said once");
          slide(1); cursor("event 1/5 . replay", "the slider goes on"); key("End");
          await again(); await answer(true, memory([record({{}})])); same(shown(), ONE, "read again");
          await again();
        }}
        const n = askedMemory.length; await again(); count(n + 1, "shown again it asks again");
        await answer(true, memory([record({{}})]));
        askedMemory[n - 1](true, memory([])); await settle(); same(shown(), ONE, "an older answer comes last");
        same([elapse(), askedMemory.length], [[], n + 1], "no timer asks");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        count(n + 2, "a stream opened anew asks"); await answer(true, memory([]));
        tab("plan"); push("UnitStarted"); await settle(); count(n + 2, "left, it asks for nothing");
        "##,
        nothing = json!(NOTHING_LEARNED),
    ));
    let claim = "an empty memory says so in the list's place";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS: that nothing is learned yet over a project with
/// no record, then a record made at a terminal while no run is live, once the view is shown again.
#[test]
fn the_page_draws_the_built_dashs_own_answers() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let empty = json_at(&served, MEMORY);
    let lesson = r#"{"id":"l-1","summary":"a <b>lesson</b>","about":["src/a.rs"]}"#;
    run_rigger_ok(root, &["emit", TYPE_LESSON_LEARNED, lesson]);
    let one = json_at(&served, MEMORY);
    let drive = over_the_memory(&format!(
        r#"
        await settle(); await answer(true, {empty});
        same(shown(), [{nothing}], "no record");
        await again(); await answer(true, {one});
        same(shown()[0][2].filter(function(_, n){{ return n !== 2; }}), [["lesson"], ["l-1", "a <b>lesson</b>"], ["recorded outside a run"]], "one");
        "#,
        nothing = json!(NOTHING_LEARNED),
    ));
    let claim = "the page draws the built dash's own answers of the memory";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}
