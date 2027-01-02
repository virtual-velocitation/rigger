//! Periphery tests for spec 304: the Knowledge view leads to the project's memory at `#/map/memory`.
//! The built binary's dash is asked for it over a record two clones write, where it answers what
//! `rigger peers` says in the same folder, over more records than that command prints and a reset of the
//! runs, over a project with no record and over a store that cannot
//! be read; the route is proven to read the memory alone; and the served page's own script is run
//! under node, over a stand-in browser built from the served markup, for how a person comes to the
//! memory and back, what is read of each record, how the list is narrowed and its address holds that,
//! how many it says fit, how more are asked for, how a new record comes in, and what stands in the
//! list's place where there is none.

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
use rigger_domain::telling::receipt;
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
/// them an obligation, a question with its answer and a claim on it, what a session was told, and the receipt
/// of what an orchestrator's session was given (spec 245),
/// WHEN the built dash is asked for the memory, whatever instance the request names, THEN it lists the
/// records `rigger peers` marks LIVE in the same folder and no other, the newest first, each with its
/// run, and counts those that command marks HISTORICAL; and asked for the historical records too, it
/// lists every record, each of those with the reason that command gives. It marks as the command does
/// whichever clone's run is the newest: a finding of the other clone's ended run is no earlier run's here.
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
        receipt("1", "a-group", "s", &[("d-old".to_string(), 1)], Vec::new()),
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
    let runs = ["run-b", "run-b0", "run-2", "run-1"];
    let counted =
        |of: usize| json!({"fit": of, "of": of, "in_force": 7, "historical": 3, "runs": runs});
    let holding = |of: usize, rows: &Value| {
        let mut answer = counted(of);
        answer["records"] = rows.clone();
        answer
    };
    assert_eq!(answer, holding(7, &json!(rows)));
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
    let whole = json_at(&served, &format!("{MEMORY}?historical=yes"));
    assert_eq!(whole, holding(10, &whole["records"]));
    let all = whole["records"].as_array().unwrap();
    let ids: Vec<&Value> = all.iter().map(|row| &row["id"]).collect();
    let newest_first = [
        "d-new",
        "d-restated",
        "d-outside",
        "f-of-b",
        "f-of-b0",
        "d-restated",
        "f-of-run-2",
        "f-of-run-1",
        "d-replaced",
        "d-old",
    ];
    assert_eq!(ids, newest_first);
    let reasons = |row: &Value| {
        let reason = row["mark"]["reason"].as_str()?;
        let (kind, id) = (row["kind"].as_str().unwrap(), row["id"].as_str().unwrap());
        Some(format!("{kind} {id} | HISTORICAL: {reason}"))
    };
    let mut marks: Vec<String> = all.iter().filter_map(reasons).collect();
    marks.sort();
    let mut told: Vec<String> = (printed
        .lines()
        .filter(|line| line.contains(" | HISTORICAL: ")))
    .map(|line| line.split(" | ").take(2).collect::<Vec<_>>().join(" | "))
    .collect();
    told.sort();
    assert_eq!((marks.len(), &marks), (3, &told), "{printed}");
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
    let none =
        json!({"records": [], "fit": 0, "of": 0, "in_force": 0, "historical": 0, "runs": []});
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
    let empty = r#"{"records":[],"fit":0,"of":0,"in_force":0,"historical":0,"runs":[]}"#;
    assert_eq!(std::str::from_utf8(body), Ok(empty));
}

/// `drive` over the memory's place: `at`, an element of the Knowledge view by its id; `shown`, what
/// stands there, each paragraph as its words and each table as its label and its rows of cells, each
/// cell as its own texts; `links`, each link there as its words and address; `memory`, the answer that
/// holds `records` in force beside `historical`, with what `more` says of it; `record`, one record with
/// what `given` says of it; `answer`, which answers the latest request; `asks`, what the latest request
/// asks of the memory; `controls`, what each control says, in their order; `counted`, the words that say
/// how many fit, null while they are hidden; `goes`, which opens an address; and `again`, which leaves
/// the memory for the groups and comes back to it.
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
        const memory = function(records, historical, more){{ const n = records.length;
          return Object.assign({{ records: records, fit: n, of: n, in_force: n, historical: historical || 0, runs: [] }}, more); }};
        const record = function(given){{ return Object.assign({{ kind: "decision", id: "d-1", summary: "one", at: 1000000000,
          run: {{ kind: "outside" }}, mark: null }}, given); }};
        const answer = async function(ok, body){{ askedMemory[askedMemory.length - 1](ok, body); await settle(); }};
        const asks = function(){{ return askedMemory[askedMemory.length - 1].url.replace("/api/console/memory", ""); }};
        const controls = function(){{ return [at("memoryHistorical").textContent, at("memoryKind").value, at("memoryRun").value,
          at("memoryPart").value, at("memoryNoPart").getAttribute("aria-pressed")]; }};
        const counted = function(){{ return at("memoryCount").hidden ? null : at("memoryCount").textContent; }};
        const goes = async function(hash){{ location.hash = hash; await settle(); }};
        const again = async function(){{ for (const hash of ["#/map", "#/map/memory"]) await goes(hash); }};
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
        for (const under of ["#/map/memory/", "#/map/memory/x/y", "#/map/memory/records", "#/map/memory/x/record", "#/map/memory/record"]) {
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
/// of which none is in force, that, and how many are historical, above those where they are shown; with
/// none that fits what the list is narrowed to, that; and where the memory could not be read, why, as
/// text, while the rest of the page goes on and the next answer takes the words away. What stands stays
/// until the next answer, and an older answer never takes a newer one's place.
#[test]
fn an_empty_memory_or_one_that_cannot_be_read_says_so_in_the_lists_place() {
    let drive = over_the_memory(&format!(
        r##"
        const count = function(want, when){{ same(askedMemory.length, want, when); }};
        await settle(); count(2, "as the page opens and once the stream is open");
        const ROW = [["decision"], ["d-1", "one"],
          [new Date(1e12).toLocaleString(undefined, {{ dateStyle: "medium", timeStyle: "short" }})], ["recorded outside a run"]];
        const ONE = [["The records in force, newest first", HEAD, ROW]];
        const answered_at = async function(hash, given, want){{ await goes("#/map"); await goes(hash);
          await answer(true, given); same(shown(), want, hash); }};
        for (const [what, given, words] of [
          ["no record", memory([]), {nothing}],
          ["one historical", memory([], 1), "No record is in force: 1 is historical."],
          ["several historical", memory([], 12), "No record is in force: 12 are historical."],
        ]) {{
          await answer(true, given); same([shown(), counted()], [[words], null], what);
          await again(); same(shown(), [words], what + " stands");
        }}
        const WHY = "dash: reading the store failed: <b>why</b>";
        for (const [end, why] of [
          [function(asked){{ asked(false, WHY); }}, WHY],
          [function(asked){{ asked.lost("Failed to fetch"); }}, "Failed to fetch"],
        ]) {{
          end(askedMemory[askedMemory.length - 1]); await settle();
          same([shown(), counted(), at("memoryMore").hidden], [["The memory could not be read: " + why], null, true], why);
          same(failures("map").filter(function(said){{ return /failed:/.test(said); }}), [], "said once");
          slide(1); cursor("event 1/5 . replay", "the slider goes on"); key("End");
          await again(); await answer(true, memory([record({{}})], 0, {{ fit: 2, of: 2 }})); same(shown(), ONE, "read again");
          await again();
        }}
        const n = askedMemory.length; await again(); count(n + 1, "shown again it asks again");
        await answer(true, memory([record({{}})]));
        askedMemory[n - 1](true, memory([])); await settle(); same(shown(), ONE, "an older answer comes last");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        count(n + 2, "a stream opened anew asks"); await answer(true, memory([]));
        tab("plan"); push("DecisionMade"); await settle(); count(n + 2, "left, it asks for nothing");

        await goes("#/map/memory/lesson"); await answer(true, memory([], 3, {{ of: 4, in_force: 4 }}));
        same([shown(), counted()], [["No record fits what the list is narrowed to."], "Records in force that fit: 0 of 4."], "none fits");
        await answered_at("#/map/memory/lesson", memory([]), [{nothing}]);
        await answered_at("#/map/memory/lesson", memory([], 3), ["No record is in force: 3 are historical."]);
        const old = record({{ mark: {{ reason: "restated later", by: null }} }});
        const MARKED = [ROW[0], ["d-1", "one", "Historical: ", "restated later"], ROW[2], ROW[3]];
        await answered_at("#/map/memory/historical", memory([old], 1, {{ in_force: 0 }}),
          ["No record is in force: 1 is historical.", ["The records in force and historical, newest first", HEAD, MARKED]]);
        same(counted(), "Records that fit, in force or historical: 1 of 1.", "counted among all");
        await answered_at("#/map/memory/historical/lesson", memory([], 3, {{ of: 3, in_force: 0 }}),
          ["No record is in force: 3 are historical.", "No record fits what the list is narrowed to."]);
        await goes("#/map/memory/historical"); await goes("#/map/memory/record/d-1");
        await answer(true, memory([record({{}})])); await goes("#/map/memory/historical");
        same([shown()[0][0], counted()], ["The records in force and historical, newest first", "Records that fit, in force or historical: 1 of 1."],
          "answered while a record is open");
        "##,
        nothing = json!(NOTHING_LEARNED),
    ));
    let claim = "an empty memory says so in the list's place";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// THE ADDRESS HOLDS WHAT THE LIST IS NARROWED TO, and whether the historical records are shown, so a
/// link or a reload asks for the same list and its controls say it: a kind; a run, whatever its id
/// holds, or none in either reading; a path of the code, or no place; each alone or together, in any
/// order but the path, which is last. Any other word asks for nothing. Until the list for an address is
/// answered no other list stands under it.
#[test]
fn the_address_holds_what_the_list_is_narrowed_to() {
    const SHOW: &str = "Show historical records";
    const LEAVE: &str = "Leave historical records out";
    // (what follows `#/map/memory`, what is asked, what the controls say)
    let cases = [
        ("", "", [SHOW, "", "", "", "false"]),
        (
            "/historical",
            "?historical=yes",
            [LEAVE, "", "", "", "false"],
        ),
        (
            "/decision",
            "?kind=decision",
            [SHOW, "decision", "", "", "false"],
        ),
        ("/lesson", "?kind=lesson", [SHOW, "lesson", "", "", "false"]),
        (
            "/finding",
            "?kind=finding",
            [SHOW, "finding", "", "", "false"],
        ),
        (
            "/run/r%252F1%2525",
            "?run=r%2F1%25",
            [SHOW, "", "run/r%2F1%25", "", "false"],
        ),
        (
            "/run/50%25",
            "?run=50%25",
            [SHOW, "", "run/50%25", "", "false"],
        ),
        (
            "/run/my run",
            "?run=my%20run",
            [SHOW, "", "run/my%20run", "", "false"],
        ),
        (
            "/run/outside-a-run",
            "?run=outside-a-run",
            [SHOW, "", "run/outside-a-run", "", "false"],
        ),
        (
            "/outside-a-run",
            "?outside=yes",
            [SHOW, "", "outside-a-run", "", "false"],
        ),
        (
            "/run-not-recorded",
            "?unrecorded=yes",
            [SHOW, "", "run-not-recorded", "", "false"],
        ),
        ("/no-part", "?no_part=yes", [SHOW, "", "", "", "true"]),
        (
            "/part/src/",
            "?part=src%2F",
            [SHOW, "", "", "src/", "false"],
        ),
        (
            "/part/src/a b%3F.rs::T",
            "?part=src%2Fa%20b%3F.rs%3A%3AT",
            [SHOW, "", "", "src/a b?.rs::T", "false"],
        ),
        (
            "/part/record/no-part",
            "?part=record%2Fno-part",
            [SHOW, "", "", "record/no-part", "false"],
        ),
        (
            "/historical/decision/run/r-1/part/src/lesson",
            "?historical=yes&kind=decision&run=r-1&part=src%2Flesson",
            [LEAVE, "decision", "run/r-1", "src/lesson", "false"],
        ),
        (
            "/no-part/outside-a-run/lesson/historical",
            "?historical=yes&kind=lesson&outside=yes&no_part=yes",
            [LEAVE, "lesson", "outside-a-run", "", "true"],
        ),
        ("/part", "", [SHOW, "", "", "", "false"]),
        ("/part/", "", [SHOW, "", "", "", "false"]),
        ("/run", "", [SHOW, "", "", "", "false"]),
        ("/run/", "", [SHOW, "", "", "", "false"]),
        ("/record", "", [SHOW, "", "", "", "false"]),
        ("/x/y", "", [SHOW, "", "", "", "false"]),
    ];
    let followed = over_the_memory(&format!(
        r##"
        await settle();
        for (const [under, asked, says] of {cases}) {{
          await goes("#/map/memory/finding/no-part"); await answer(true, memory([record({{}})]));
          await goes("#/map/memory" + under);
          same([asks(), controls(), shown(), counted()], [asked, says, ["Reading the memory."], null], under);
        }}
        "##,
        cases = json!(cases)
    ));
    drive_page(
        "#/map",
        "UTC",
        true,
        &followed,
        "an address narrows the list",
    );
    // A reload opens the page at the address alone.
    for (under, asked, says) in &cases {
        let opened = over_the_memory(&format!(
            "await settle(); same([asks(), controls()], [{}, {}], 'opened');",
            json!(asked),
            json!(says)
        ));
        let hash = format!("#/map/memory{under}");
        drive_page(&hash, "UTC", true, &opened, &format!("a reload at {hash}"));
    }
}

/// THE OWNER NARROWS THE LIST with its controls, and each choice goes to the address that holds it with
/// the others, at the moment the slider shows: the kinds; the runs the records name, beside any run,
/// those recorded outside one and those whose run is not recorded, and one the address names that no
/// record does; a typed path, without the spaces around it, which gives way to no place and no place to
/// it. A new record leaves the run that is chosen and a path half typed as they are. A key pressed in a
/// choice or in the path is its own, never the page's, and Space on a focused button is the button's, which
/// it presses, while the page keeps its other keys there.
#[test]
fn the_owner_narrows_the_list_and_each_choice_is_in_the_address() {
    let drive = over_the_memory(
        r##"
        const options = function(id){ return at(id).kids.map(function(o){ return [o.value, o.textContent]; }); };
        const choose = async function(id, value){ at(id).value = value; at(id).fire("change"); await settle(); };
        const press = async function(id){ at(id).click(); await settle(); };
        const stands = function(want){ same(location.hash, "#/map/memory" + want, "the address"); };
        await settle();
        same(options("memoryKind"), [["", "Any kind"], ["decision", "decision"], ["lesson", "lesson"], ["finding", "finding"]], "kinds");
        const ANY = [["", "Any run"], ["outside-a-run", "recorded outside a run"], ["run-not-recorded", "run not recorded"]];
        same(options("memoryRun"), ANY, "no run is known yet");
        const RUNS = { runs: ["r/1%", "<b>", "outside-a-run"] };
        const NAMED = [["run/r%2F1%25", "r/1%"], ["run/%3Cb%3E", "<b>"], ["run/outside-a-run", "outside-a-run"]];
        await answer(true, memory([record({})], 0, RUNS));
        same([options("memoryRun"), at("memoryRun").value], [ANY.concat(NAMED), ""], "the runs");

        await choose("memoryKind", "finding"); stands("/finding"); same(asks(), "?kind=finding", "asked at once");
        await press("memoryHistorical"); stands("/historical/finding");
        await choose("memoryRun", "run/r%2F1%25"); stands("/historical/finding/run/r%252F1%2525");
        await choose("memoryPart", "  src/a b?.rs "); stands("/historical/finding/run/r%252F1%2525/part/src/a b%3F.rs");
        same(asks(), "?historical=yes&kind=finding&run=r%2F1%25&part=src%2Fa%20b%3F.rs", "all together");
        await press("memoryNoPart"); stands("/historical/finding/run/r%252F1%2525/no-part");
        same(controls(), ["Leave historical records out", "finding", "run/r%2F1%25", "", "true"], "no place");
        await choose("memoryPart", "src"); stands("/historical/finding/run/r%252F1%2525/part/src");
        await choose("memoryPart", " "); stands("/historical/finding/run/r%252F1%2525");
        await press("memoryNoPart"); await press("memoryNoPart"); stands("/historical/finding/run/r%252F1%2525");
        await choose("memoryRun", "outside-a-run"); stands("/historical/finding/outside-a-run");
        await choose("memoryRun", ""); await press("memoryHistorical"); await choose("memoryKind", ""); stands("");
        same(askedPart.length, 0, "no part is asked for");

        await goes("#/map/memory/run/gone"); await answer(true, memory([], 0, Object.assign({ of: 1 }, RUNS)));
        same([options("memoryRun"), at("memoryRun").value], [ANY.concat(NAMED, [["run/gone", "gone"]]), "run/gone"], "a run no record names");
        at("memoryPart").value = "half ty"; const drawn = at("memoryRun").kids[0];
        push("DecisionMade"); await settle(); await answer(true, memory([], 0, Object.assign({ of: 2 }, RUNS)));
        same([at("memoryPart").value, at("memoryRun").value, at("memoryRun").kids[0] === drawn], ["half ty", "run/gone", true], "left as they are");
        push("DecisionMade"); await settle(); await answer(true, memory([], 0, { of: 3, runs: ["new"] }));
        same([options("memoryRun"), at("memoryRun").value], [ANY.concat([["run/new", "new"], ["run/gone", "gone"]]), "run/gone"], "a new run");

        slide(1); await choose("memoryKind", "lesson"); stands("/lesson/run/gone?at=1");
        cursor("event 1/6 . replay", "at the slider's moment");
        same([at("memoryToday").hidden, asks()], [false, "?kind=lesson&run=gone"], "and it is today's memory");
        for (const focused of ["memoryKind", "memoryRun", "memoryPart"]) {
          document.activeElement = at(focused);
          for (const k of ["3", " ", "ArrowRight", "End"]) key(k);
          await settle(); stands("/lesson/run/gone?at=1"); same(__tick, null, "a key pressed in " + focused + " is its own");
        }
        const kept = [];
        for (const focused of ["memoryNoPart", "memoryHistorical", "memoryMore"]) {
          document.activeElement = at(focused);
          key(" ", { preventDefault: function(){ kept.push(focused); } });
          same([__tick, kept], [null, []], "Space is left to press " + focused);
          key("End"); stands("/lesson/run/gone"); slide(1);
        }
        "##,
    );
    let claim = "the owner narrows the list by its controls";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// HOW MANY FIT, AND ASKING FOR MORE: the list says how many records fit of how many it would show
/// unnarrowed; one cut short says how many of those that fit it shows, and a button asks for more until
/// every one is shown. The rows asked for stay when the list is asked for again, and are no longer asked
/// for once it is narrowed anew.
#[test]
fn the_list_says_how_many_fit_and_gives_more_when_asked() {
    let drive = over_the_memory(
        r##"
        const listed = function(){ return lines(at("memoryRead").kids[0]).length - 1; };
        const holds = function(n, fit, of){ return memory(Array.from({ length: n }, function(_, i){ return record({ id: "d-" + i }); }), 0,
          { fit: fit, of: of, in_force: of }); };
        const more = at("memoryMore");
        await settle(); same([more.hidden, counted()], [true, null], "while it is read");
        for (const [given, says, hidden] of [
          [holds(4, 4, 10), "Records in force that fit: 4 of 10.", true],
          [holds(1, 1, 1), "Records in force that fit: 1 of 1.", true],
          [holds(3, 4, 10), "Records in force that fit: 4 of 10. The newest 3 of the 4 are shown.", false],
        ]) { await answer(true, given); same([counted(), more.hidden, listed()], [says, hidden, given.records.length], says); await again(); }
        await answer(true, holds(3, 9, 10)); same([asks(), more.textContent], ["", "Show more records"], "cut short");
        more.click(); await settle(); same([asks(), listed()], ["?shown=3", 3], "more is asked for");
        await answer(true, holds(6, 9, 10));
        same([counted(), listed()], ["Records in force that fit: 9 of 10. The newest 6 of the 9 are shown.", 6], "and drawn");
        elapse(); await settle(); same(asks(), "?shown=3", "what was asked for stays");
        await answer(true, holds(6, 9, 10)); more.click(); await settle(); same(asks(), "?shown=6", "until all are shown");
        await answer(true, holds(9, 9, 10)); same([more.hidden, listed()], [true, 9], "all of them");
        await goes("#/map/memory/decision"); same([asks(), more.hidden], ["?kind=decision", true], "narrowed anew");
        "##,
    );
    let claim = "the list says how many fit and gives more";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// A NEW RECORD COMES IN BY ITSELF: the list is asked for again when a decision, a lesson or a finding
/// is recorded, once more when some came while it was asked for, and ten seconds after each answer,
/// since a record made outside this clone's run is told to no page. It does so while it is shown alone,
/// whether or not the last answer failed; and an answer that says the same redraws nothing.
#[test]
fn a_record_made_while_the_list_is_shown_appears() {
    let drive = over_the_memory(
        r##"
        await settle(); await answer(true, memory([record({})]));
        const ids = function(){ return links().map(function(l){ return l[0]; }); };
        let n = askedMemory.length;
        const asked = function(more, when){ n += more; same(askedMemory.length, n, when); };
        const news = [record({})];
        for (const type of ["DecisionMade", "LessonLearned", "ReviewFinding"]) {
          push(type); await settle(); asked(1, type);
          news.unshift(record({ id: type })); await answer(true, memory(news.slice()));
          same(ids(), news.map(function(r){ return r.id; }), type + " appears");
        }
        push("UnitStarted"); await settle(); asked(0, "another type changes no record");
        push("DecisionMade"); push("LessonLearned"); push("DecisionMade"); await settle(); asked(1, "one request is under way");
        await answer(true, memory(news.slice())); asked(1, "and one more, for what came meanwhile");
        await answer(true, memory(news.slice())); asked(0, "then none");

        const stood = at("memoryRead").kids[0];
        same(elapse(), [10000], "one wait stands"); await settle(); asked(1, "asked again after it");
        await answer(true, memory(news.slice())); same(at("memoryRead").kids[0] === stood, true, "nothing new, nothing redrawn");
        elapse(); await settle(); asked(1, "and again"); news.unshift(record({ id: "of-another-clone" }));
        await answer(true, memory(news.slice())); same(ids()[0], "of-another-clone", "what no page was told of appears");
        elapse(); await settle(); asked(1, "again"); await answer(false, "down"); same(shown(), ["The memory could not be read: down"], "down");
        same(elapse(), [10000], "a failure is asked again"); await settle(); asked(1, "after the failure");
        await answer(true, memory(news.slice())); same(ids().length, 5, "the list is back");

        for (const [elsewhere, go] of [
          ["the groups", function(){ return goes("#/map"); }],
          ["a record", function(){ return goes("#/map/memory/record/d-1"); }],
          ["another view", function(){ tab("plan"); return settle(); }],
        ]) {
          await go(); const waited = elapse(); push("DecisionMade"); await settle();
          same([waited.length <= 1, __waits.length], [true, 0], elsewhere); asked(0, elsewhere + ": nothing is asked");
          await goes("#/map/memory"); asked(1, "shown again after " + elsewhere); await answer(true, memory(news.slice()));
          same(__waits.length, 1, "and one wait stands");
        }
        "##,
    );
    let claim = "a new record appears without a reload";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS: that nothing is learned yet over a project with
/// no record; then, with the page left open, a record made at a terminal while no run is live, and one
/// of another clone; and, at an address that narrows the list, what the dash answers to just what the
/// page asks there.
#[test]
fn the_page_draws_the_built_dashs_own_answers() {
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let empty = json_at(&served, MEMORY);
    let lesson = r#"{"id":"l-1","summary":"a <b>lesson</b>","about":["src/a.rs:7"]}"#;
    run_rigger_ok(root, &["emit", TYPE_LESSON_LEARNED, lesson]);
    let one = json_at(&served, MEMORY);
    let theirs = json!({"id": "d-b", "summary": "theirs", "governs": ["src/a.rs::T"]});
    seed_on_the_run(root, stamped(decision(theirs), OF_B));
    let newer = json!({"id": "d-c", "summary": "newer", "supersedes": "d-b"});
    let two = json_at(&served, MEMORY);
    seed_on_the_run(root, decision(newer));
    // (the address, what the page asks there, the texts of each record it draws but when)
    let theirs = json!([
        ["decision"],
        ["d-b", "theirs", "Historical: ", "superseded by d-c"],
        ["run-b"]
    ]);
    let ours = json!([
        ["lesson"],
        ["l-1", "a <b>lesson</b>"],
        ["recorded outside a run"]
    ]);
    let newer = json!([["decision"], ["d-c", "newer"], ["run not recorded"]]);
    let narrowed = [
        ("part/src/a.rs", "?part=src%2Fa.rs", json!([ours])),
        ("part/./src/", "?part=.%2Fsrc%2F", json!([ours])),
        (
            "historical/part/src",
            "?historical=yes&part=src",
            json!([theirs, ours]),
        ),
        (
            "historical/run/run-b",
            "?historical=yes&run=run-b",
            json!([theirs]),
        ),
        ("outside-a-run", "?outside=yes", json!([ours])),
        (
            "run-not-recorded/no-part",
            "?unrecorded=yes&no_part=yes",
            json!([newer]),
        ),
        ("lesson", "?kind=lesson", json!([ours])),
    ]
    .map(|(under, asks, rows)| {
        let answer = json_at(&served, &format!("{MEMORY}{asks}"));
        json!([under, asks, answer, rows])
    });
    let drive = over_the_memory(&format!(
        r##"
        const rowsRead = function(){{ return shown()[0].slice(2).map(function(row){{ return row.filter(function(_, n){{ return n !== 2; }}); }}); }};
        await settle(); await answer(true, {empty});
        same(shown(), [{nothing}], "no record");
        elapse(); await settle(); await answer(true, {one}); same(rowsRead(), [{ours}], "one made at a terminal");
        elapse(); await settle(); await answer(true, {two});
        same(rowsRead(), [[["decision"], ["d-b", "theirs"], ["run-b"]], {ours}], "one of another clone");
        for (const [under, asked, given, rows] of {narrowed}) {{
          await goes("#/map/memory/" + under); same(asks(), asked, under);
          await answer(true, given); same(rowsRead(), rows, under);
        }}
        "##,
        nothing = json!(NOTHING_LEARNED),
        narrowed = json!(narrowed),
    ));
    let claim = "the page draws the built dash's own answers of the memory";
    drive_page("#/map/memory", "UTC", true, &drive, claim);
}

/// GIVEN more records than two answers hold, all of one run whose id holds what an address must escape,
/// the oldest of them replaced, and newer records that each miss one of the choices, WHEN the owner opens
/// the address that narrows the list to that run, a kind and a folder with the historical records shown,
/// and asks the built dash for more until there is no more, THEN each answer to just what the page asks
/// holds the newest that fit, never one that does not, and the page says how many of how many each time.
#[test]
fn the_owner_asks_the_built_dash_for_more_until_every_record_that_fits_is_shown() {
    const RUN: &str = "r+1/é 100%";
    let project = temp_project();
    let root = project.path();
    init_event_log(root);
    let ours = [RUN, OF_B[1], OF_B[2], OF_B[3]];
    let named = |id: &str, place: &str| json!({"id": id, "summary": id, "governs": [place]});
    for n in 1..=201 {
        let mut body = named(&format!("d-{n}"), "src/a.rs::T");
        if n == 2 {
            body["supersedes"] = json!("d-1");
        }
        seed_on_the_run(root, stamped(decision(body), ours));
    }
    let lesson = json!({"id": "l-1", "summary": "s", "about": ["src/a.rs"]});
    for missing in [
        stamped(ev_value(TYPE_LESSON_LEARNED, lesson), ours),
        stamped(decision(named("d-elsewhere", "srcs/a.rs")), ours),
        stamped(decision(named("d-of-another-run", "src/a.rs")), OF_B),
    ] {
        seed_on_the_run(root, missing);
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asks = "?historical=yes&kind=decision&run=r%2B1%2F%C3%A9%20100%25&part=src%2F";
    // (what the page asks, how many it then lists, what it says of them, whether there is no more)
    let steps = [
        ("", 100, " The newest 100 of the 201 are shown.", false),
        (
            "&shown=100",
            200,
            " The newest 200 of the 201 are shown.",
            false,
        ),
        ("&shown=200", 201, "", true),
    ]
    .map(|(more, listed, cut, whole)| {
        let asks = format!("{asks}{more}");
        let answer = json_at(&served, &format!("{MEMORY}{asks}"));
        let ids: Vec<String> = (0..listed).map(|n| format!("d-{}", 201 - n)).collect();
        let says = format!("Records that fit, in force or historical: 201 of 204.{cut}");
        json!([asks, answer, ids, says, whole])
    });
    let drive = over_the_memory(&format!(
        r##"
        await settle();
        const read = function(){{ return lines(at("memoryRead").kids[0]).slice(1).map(function(row){{ return row[1]; }}); }};
        for (const [asked, given, ids, says, whole] of {steps}) {{
          same(asks(), asked, "what the page asks"); await answer(true, given);
          same(read().map(function(cell){{ return cell[0]; }}), ids, asked);
          same([counted(), at("memoryMore").hidden], [says, whole], asked);
          at("memoryMore").click(); await settle();
        }}
        same(read()[200], ["d-1", "d-1", "Historical: ", "superseded by d-2"], "the oldest, last");
        "##,
        steps = json!(steps),
    ));
    let hash = "#/map/memory/historical/decision/run/r%252B1%252F%25C3%25A9%2520100%2525/part/src/";
    let claim = "the owner asks the built dash for more until every record is shown";
    drive_page(hash, "UTC", true, &drive, claim);
}
