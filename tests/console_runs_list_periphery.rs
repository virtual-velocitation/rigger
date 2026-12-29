//! Periphery tests for spec 212: the console's Briefing tab lists the project's runs. The built
//! binary's dash is asked for the list over a real project, before and after `rigger reset --runs`
//! moved the earlier runs' plans to the episode archive, with that archive gone or unreadable, and
//! while runs are recorded beside another project's; the route is proven to be asked for by
//! itself; and the served page's own script is run under node, over a stand-in browser built from
//! the served markup, for what a person reads in the tab and when the page asks again. A project
//! with no run and a store that cannot be read each say so in the place of the list.

use crate::common;
use crate::vm_harness::vm_harness;

use common::cli::{
    append_run_events, read_run_events, rigger_command, rigger_file, run_rigger_envs,
    seed_on_the_run, seed_run_events, start_run, temp_project, temp_rigger_project,
};
use common::fixtures::{
    at, ev, ev_at, stamped, unreadable_archive, NOT_A_DATABASE, NOT_A_DATABASE_BYTES,
};
use common::served::{
    body_of, fetch_served, get_raw, get_raw_reading_runs, header_value, http_probe,
    node_harness_claims_on, served_console_body, split_response, started_dash, EPHEMERAL_DASH,
};
use rigger::contextgraph::Graph;
use rigger::dash::{ReapedChild, RunsView};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::Event;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::{Archive, RUN_LIST_TYPES};
use rigger::run::TYPE_RUN_STARTED;
use serde_json::{json, Value};
use std::path::Path;

/// The route the page asks for the list.
const RUNS: &str = "/api/console/runs";

/// The runs the project of the built-binary test holds, oldest first: one planned by a recorded
/// plan, one by proposals alone and naming no spec, one with no plan on record and nothing said of
/// what it set out to do, and the current one, planned and with nothing landed.
const SEED: [(&str, &str); 20] = [
    (
        TYPE_RUN_STARTED,
        r#"{"run":"r1","spec":"specs/1-a.md","criteria":["a"]}"#,
    ),
    ("DagRecorded", r#"{"units":["plan","u1","u2"]}"#),
    ("UnitStarted", r#"{"id":"plan"}"#),
    ("UnitIntegrated", r#"{"id":"plan"}"#),
    ("UnitStarted", r#"{"id":"u1"}"#),
    ("UnitIntegrated", r#"{"id":"u1"}"#),
    ("UnitStarted", r#"{"id":"u2"}"#),
    (TYPE_RUN_STARTED, r#"{"run":"r2","criteria":["b","c"]}"#),
    ("UnitStarted", r#"{"id":"plan"}"#),
    ("UnitProposed", r#"{"id":"u3","criterion":"b"}"#),
    ("UnitProposed", r#"{"id":"u4","criterion":"c"}"#),
    ("UnitIntegrated", r#"{"id":"plan"}"#),
    ("UnitStarted", r#"{"id":"u3"}"#),
    ("UnitIntegrated", r#"{"id":"u3"}"#),
    (TYPE_RUN_STARTED, r#"{"run":"r3"}"#),
    ("UnitStarted", r#"{"id":"u5"}"#),
    ("UnitIntegrated", r#"{"id":"u5"}"#),
    (TYPE_RUN_STARTED, r#"{"run":"r4","spec":"specs/4-d.md"}"#),
    ("DagRecorded", r#"{"units":["plan","u6"]}"#),
    ("UnitStarted", r#"{"id":"plan"}"#),
];

/// The built binary's dash over `root`, with the `host:port` it serves at.
fn dash_over(root: &Path, state: &Path) -> (ReapedChild, String) {
    let mut dash = rigger_command(root, &EPHEMERAL_DASH, &[], state);
    dash.env_remove("RIGGER_NO_DASH");
    started_dash(dash)
}

/// The list the dash at `served` answers the request `target` with.
fn runs_at(served: &str, target: &str) -> Value {
    let answer = http_probe(served, target).expect("the dash answers");
    serde_json::from_str(body_of(&answer)).unwrap_or_else(|e| panic!("{e}: {answer}"))
}

/// The list the built binary's dash serves of `root`.
fn served_runs(root: &Path, state: &Path) -> Value {
    let (_dash, served) = dash_over(root, state);
    runs_at(&served, RUNS)
}

/// GIVEN a project of four runs, WHEN its dash is asked for the list before `rigger reset --runs`,
/// after it, with the archive it wrote gone, and with that file no database, THEN each run reads
/// the same before and after the move; without the archive a moved plan is not recorded, and
/// beside an unreadable one no plan the log lacks is called that; and no read makes an archive.
#[test]
fn the_built_dash_lists_the_runs_with_the_plans_the_archive_holds() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let starts: Vec<u64> = read_run_events(root)
        .iter()
        .filter(|e| e.type_ == TYPE_RUN_STARTED)
        .map(|e| rigger::console::unix_seconds(e.valid_from))
        .collect();
    let list = |archive: Value, [r1, r2, r3]: [Value; 3]| {
        let current = json!({"kind": "counted", "landed": 0, "planned": 2});
        json!({"archive": archive, "runs": [
            {"set_out": {"kind": "spec", "spec": "specs/4-d.md"}, "started": starts[3], "count": current},
            {"set_out": {"kind": "not-recorded"}, "started": starts[2], "count": r3},
            {"set_out": {"kind": "criteria", "criteria": ["b", "c"]}, "started": starts[1], "count": r2},
            {"set_out": {"kind": "spec", "spec": "specs/1-a.md"}, "started": starts[0], "count": r1},
        ]})
    };
    let counted =
        |landed, planned| json!({"kind": "counted", "landed": landed, "planned": planned});
    let only = |kind: &str, landed| json!({"kind": kind, "landed": landed});
    let whole = || [counted(2, 3), counted(2, 3), only("plan-not-recorded", 1)];
    let without = |kind| [2, 2, 1].map(|landed| only(kind, landed));
    let archive = rigger_file(root, EPISODE_ARCHIVE);

    let before = served_runs(root, state.path());
    assert_eq!(
        before,
        list(json!({"state": "absent"}), whole()),
        "before the move"
    );
    assert!(!archive.exists(), "the read makes no archive");

    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(
        ok && archive.is_file(),
        "the reset moves the episodes: {out}\n{err}"
    );
    let after = served_runs(root, state.path());
    assert_eq!(
        after,
        list(json!({"state": "read"}), whole()),
        "after the move"
    );

    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
    }
    let gone = served_runs(root, state.path());
    assert_eq!(
        gone,
        list(json!({"state": "absent"}), without("plan-not-recorded")),
        "gone"
    );
    assert!(!archive.exists(), "the read makes no archive");

    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();
    let unreadable = served_runs(root, state.path());
    let named = archive.canonicalize().unwrap();
    let reason = unreadable_archive(named.display(), NOT_A_DATABASE);
    let state_of = json!({"state": "unreadable", "reason": reason});
    assert_eq!(
        unreadable,
        list(state_of, without("plan-unreadable")),
        "unreadable"
    );
}

/// A run `run` of the project "another", with a plan and a landing, in `root`'s log.
fn another_project_runs(root: &Path, run: &str) {
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    let started = json!({"run": run, "spec": "specs/another.md"}).to_string();
    let events = [
        (TYPE_RUN_STARTED, started.as_str()),
        ("DagRecorded", r#"{"units":["u1","u2","u3"]}"#),
        ("UnitIntegrated", r#"{"id":"u1"}"#),
    ];
    append_run_events(&Namespaced::new(&backend, "another"), &events);
}

/// GIVEN a log that holds another project's runs around this one's, WHEN one running dash is asked
/// for the list as a piece lands, is taken back and a later run starts, THEN each answer is what
/// the log holds by then of the dash's own project alone, whatever instance the request names.
#[test]
fn a_running_dash_lists_its_own_projects_runs_as_they_happen() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    start_run(root, "r1", "specs/1-a.md");
    seed_run_events(root, &[("DagRecorded", r#"{"units":["u1","u2"]}"#)]);
    another_project_runs(root, "x1");

    let (_dash, served) = dash_over(root, state.path());
    let listed = |target: &str| -> Vec<(Value, Value)> {
        let answer = runs_at(&served, target);
        let rows = answer["runs"].as_array().unwrap().iter();
        rows.map(|run| (run["set_out"]["spec"].clone(), run["count"].clone()))
            .collect()
    };
    let row = |spec: &str, landed: u64, planned: u64| {
        let count = json!({"kind": "counted", "landed": landed, "planned": planned});
        (json!(spec), count)
    };
    assert_eq!(listed(RUNS), [row("specs/1-a.md", 0, 2)], "as it opens");

    // (what is recorded, the landed count of the first run once it is)
    for (type_, landed) in [("UnitIntegrated", 1), ("UnitFailed", 0)] {
        seed_run_events(root, &[(type_, r#"{"id":"u1"}"#)]);
        assert_eq!(listed(RUNS), [row("specs/1-a.md", landed, 2)], "{type_}");
    }

    start_run(root, "r2", "specs/2-b.md");
    seed_run_events(root, &[("DagRecorded", r#"{"units":["u1"]}"#)]);
    another_project_runs(root, "x2");
    let both = [row("specs/2-b.md", 0, 1), row("specs/1-a.md", 0, 2)];
    for target in [RUNS.to_string(), format!("{RUNS}?instance=another")] {
        assert_eq!(listed(&target), both, "{target}");
    }
}

/// GIVEN two clones' runs live at once on one record (spec 215), their units named alike, WHEN one
/// running dash is asked for the list as each run's records land among the other's, THEN each row
/// counts what its own run planned and landed, wherever the other's start stands.
#[test]
fn a_running_dash_counts_each_live_run_by_its_own_records() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let a = |type_: &str, body: &str| {
        seed_on_the_run(
            root,
            stamped(ev(type_, body), ["a", "/work/a", "host-a", "engine"]),
        );
    };
    let b = |type_: &str, body: &str| {
        seed_on_the_run(
            root,
            stamped(ev(type_, body), ["b", "/work/b", "host-b", "console"]),
        );
    };
    a(TYPE_RUN_STARTED, r#"{"run":"a","spec":"specs/1-a.md"}"#);
    b(TYPE_RUN_STARTED, r#"{"run":"b","spec":"specs/2-b.md"}"#);
    a("DagRecorded", r#"{"units":["u1","u2"]}"#);
    b("DagRecorded", r#"{"units":["u1","u2","u3"]}"#);

    let (_dash, served) = dash_over(root, state.path());
    let assert_landed = |of_b: u64, of_a: u64, when: &str| {
        let answer = runs_at(&served, RUNS);
        let rows = answer["runs"].as_array().unwrap().iter();
        let listed: Vec<Value> = rows
            .map(|run| json!([run["set_out"]["spec"], run["count"]]))
            .collect();
        let count =
            |landed, planned| json!({"kind": "counted", "landed": landed, "planned": planned});
        let expected = [
            json!(["specs/2-b.md", count(of_b, 3)]),
            json!(["specs/1-a.md", count(of_a, 2)]),
        ];
        assert_eq!(listed, expected, "{when}");
    };
    assert_landed(0, 0, "both planned");
    a("UnitIntegrated", r#"{"id":"u1"}"#);
    assert_landed(0, 1, "the earlier run lands a piece");
    b("UnitIntegrated", r#"{"id":"u1"}"#);
    a("UnitIntegrated", r#"{"id":"u2"}"#);
    assert_landed(1, 2, "each lands another");
    b("UnitFailed", r#"{"id":"u1"}"#);
    assert_landed(0, 2, "the later run's piece is taken back");
}

/// GIVEN a project with no run, WHEN its dash is asked for the list, THEN it answers no runs and
/// makes no log, and answers the same over a log holding no start of its own. GIVEN the store then
/// cannot be read, THEN the answer is a 500 carrying why, never an empty list; and once it is
/// repaired the same dash answers the list again.
#[test]
fn a_running_dash_answers_no_runs_or_why_the_store_cannot_be_read() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let log = rigger_file(root, "events.db");
    let (_dash, served) = dash_over(root, state.path());
    let none = json!({"archive": {"state": "absent"}, "runs": []});
    assert_eq!(runs_at(&served, RUNS), none, "no log");
    assert!(!log.exists(), "the read makes no log");

    // A server that does not answer is refused in the words its own open fails with.
    let server = "kurrentdb://127.0.0.1:1?tls=false";
    let unanswered = rigger::eventstore::kurrentdb::Store::open(server)
        .err()
        .expect("nothing serves port 1")
        .to_string();
    // (what stands in .rigger, its text, why the store cannot be read)
    let broken = [
        (
            "events.db",
            std::str::from_utf8(NOT_A_DATABASE_BYTES).unwrap(),
            format!("event store: {NOT_A_DATABASE}"),
        ),
        ("store.conn", server, unanswered),
        (
            "workflow.yml",
            "store:\n  backend: nope\n",
            "the project config's store.backend is \"nope\"; only \"sqlite\" or \"kurrentdb\" are valid"
                .to_string(),
        ),
    ];
    for (file, text, why) in broken {
        std::fs::write(rigger_file(root, file), text).unwrap();
        let answer = http_probe(&served, RUNS).expect("the dash answers");
        assert_eq!(
            (answer.lines().next(), body_of(&answer)),
            (
                Some("HTTP/1.1 500 Internal Server Error"),
                format!("dash: reading the store failed: {why}").as_str()
            ),
            "{file}"
        );
        std::fs::remove_file(rigger_file(root, file)).unwrap();
        assert_eq!(runs_at(&served, RUNS), none, "{file} repaired");
    }

    another_project_runs(root, "x1");
    assert_eq!(runs_at(&served, RUNS), none, "no run of this project");
    seed_run_events(root, &[("UnitStarted", r#"{"id":"u1"}"#)]);
    assert_eq!(runs_at(&served, RUNS), none, "a record and no start");
}

/// A LOG OR AN ARCHIVE THAT CANNOT BE LOOKED AT is not an absent one: each stands as a link to
/// itself, which no user can follow, and the list says it cannot be read. A link to a file that
/// is not there is an absent log.
#[cfg(unix)]
#[test]
fn a_log_or_archive_that_cannot_be_looked_at_is_unreadable_and_not_absent() {
    use std::os::unix::fs::symlink;
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let log = rigger_file(root, "events.db");

    symlink("nowhere.db", &log).unwrap();
    let none = json!({"archive": {"state": "absent"}, "runs": []});
    assert_eq!(runs_at(&served, RUNS), none, "a link to no file");
    std::fs::remove_file(&log).unwrap();

    symlink("events.db", &log).unwrap();
    let why = |path: &Path| {
        let opened = Store::open(path.to_str().unwrap()).err();
        opened.expect("no user can follow the link").to_string()
    };
    let named = |file: &str| root.canonicalize().unwrap().join(".rigger").join(file);
    let answer = http_probe(&served, RUNS).expect("the dash answers");
    let reason = why(&named("events.db"));
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            format!("dash: reading the store failed: {reason}").as_str()
        ),
        "the log"
    );
    std::fs::remove_file(&log).unwrap();

    start_run(root, "r1", "specs/1-a.md");
    symlink(EPISODE_ARCHIVE, rigger_file(root, EPISODE_ARCHIVE)).unwrap();
    let archive = named(EPISODE_ARCHIVE);
    let sqlite = why(&archive);
    let sqlite = sqlite.strip_prefix("event store: ").unwrap();
    let list = runs_at(&served, RUNS);
    assert_eq!(
        (&list["archive"], &list["runs"][0]["count"]),
        (
            &json!({"state": "unreadable", "reason": unreadable_archive(archive.display(), sqlite)}),
            &json!({"kind": "plan-unreadable", "landed": 0})
        ),
        "the archive"
    );
}

/// THE LIST IS ASKED FOR BY ITSELF: its route answers from the runs provider with every other
/// provider refusing to be asked, and the snapshot the page already asks for is answered with the
/// runs provider refusing. A read that fails is a 500 carrying its reason, never an empty list,
/// and the page itself reads nothing.
#[test]
fn the_runs_route_reads_the_runs_alone_and_no_other_route_reads_them() {
    let read = || Ok(RunsView::of(&a_project_of_runs(), Archive::Read));
    let raw = get_raw_reading_runs(RUNS, read);
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(
        header_value(headers, "Content-Type"),
        Some("application/json")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(body).unwrap(),
        serde_json::to_value(read().unwrap()).unwrap()
    );

    let raw = get_raw_reading_runs(RUNS, || Err("the log is no log".to_string()));
    let (headers, body) = split_response(&raw);
    assert_eq!(
        headers.lines().next(),
        Some("HTTP/1.1 500 Internal Server Error")
    );
    assert_eq!(body, b"dash: reading the store failed: the log is no log");

    for unread in ["/api/console/snapshot", "/api/state"] {
        let answer = fetch_served(unread, &Graph::default());
        assert_eq!(answer.lines().next(), Some("HTTP/1.1 200 OK"), "{unread}");
    }
    let page = get_raw("/console");
    assert_eq!(
        split_response(&page).0.lines().next(),
        Some("HTTP/1.1 200 OK")
    );
}

/// A spec path carrying markup, which the page shows as the text it is.
const MARKUP: &str = "specs/<img src=x onerror=alert(1)>.md";

/// The start of the latest run of [`a_project_of_runs`], in Unix seconds: 23:30 on 1 January 2026
/// UTC, which is the next day in Tokyo and the same evening in New York.
const LATEST: u64 = 1_767_310_200;

/// Runs whose rows show every way a row reads: a spec with a counted plan, criteria alone, a
/// start naming neither, and starts and records that do not decode.
fn a_project_of_runs() -> Vec<Event> {
    let started = |body: Value| ev_at(0, TYPE_RUN_STARTED, body);
    let unit = |type_: &str, id: &str| ev_at(0, type_, json!({ "id": id }));
    let events = vec![
        ev(TYPE_RUN_STARTED, "{"),
        started(json!({"run": "r2"})),
        unit("UnitStarted", "a"),
        unit("UnitIntegrated", "a"),
        started(json!({"run": "r3", "criteria": ["the first <i>thing</i>", "the second"]})),
        ev("UnitStarted", "{"),
        started(json!({"run": "r4", "spec": MARKUP})),
        ev_at(0, "DagRecorded", json!({"units": ["a", "b", "c"]})),
        unit("UnitStarted", "a"),
        unit("UnitIntegrated", "a"),
    ];
    let head = events.len() as u64;
    let placed = events.into_iter().enumerate().map(|(i, mut event)| {
        event.position = i as u64 + 1;
        // The latest run's start is the seventh record, 60 seconds past the one before it.
        event.valid_from = at(LATEST + 60 * event.position - 60 * (head - 3));
        event
    });
    placed.collect()
}

/// The served page's elements the script reaches, as `[tag, id, data-view, the view it stands in,
/// hidden, the text it opens with]`, read from its markup.
fn page_elements(page: &str) -> Value {
    let markup = &page[page.find("<body>").unwrap()..page.find("<script>").unwrap()];
    let attr = |tag: &str, name: &str| {
        let from = tag.find(&format!(" {name}=\""))? + name.len() + 3;
        Some(tag[from..].split('"').next().unwrap().to_string())
    };
    let mut within = None;
    let mut elements = Vec::new();
    for (tag, text) in (markup.split('<').skip(1)).map(|t| t.split_once('>').unwrap_or((t, ""))) {
        let name = tag.split_whitespace().next().unwrap_or("");
        let (id, view) = (attr(tag, "id"), attr(tag, "data-view"));
        let hidden = tag.split_whitespace().any(|word| word == "hidden");
        if name == "section" {
            within = view.clone();
        }
        if id.is_some() || view.is_some() {
            elements.push(json!([name, id, view, within, hidden, text.trim()]));
        }
        if name == "/section" {
            within = None;
        }
    }
    json!(elements)
}

/// The stand-in browser, over the page's own elements (`__PAGE__`): an element the page does not
/// have is not found, markup set on any element is refused, and each request for the list waits in
/// `asked` until the driver answers it. `BOOTS` says whether the console's core and snapshot load.
const BROWSER: &str = r##"
process.env.TZ = "__TZ__";
const BOOTS = __BOOTS__;
function El(tag){ this.tagName = tag.toUpperCase(); this.kids = []; this.said = ""; this.hidden = false;
  this.attrs = {}; this.on = {}; this.style = {}; this.className = ""; }
El.prototype = {
  setAttribute: function(k, v){ this.attrs[k] = String(v); },
  getAttribute: function(k){ return k in this.attrs ? this.attrs[k] : null; },
  removeAttribute: function(k){ delete this.attrs[k]; },
  addEventListener: function(t, f){ (this.on[t] = this.on[t] || []).push(f); },
  fire: function(t, e){ (this.on[t] || []).forEach(function(f){ f(e || {}); }); },
  click: function(){ this.fire("click"); },
  appendChild: function(c){ this.kids.push(c); return c; },
  replaceChildren: function(){ this.kids = Array.from(arguments); this.said = ""; },
  querySelectorAll: function(){ return []; },
  focus: function(){},
  get textContent(){ return this.said + this.kids.map(function(k){ return k.textContent; }).join(""); },
  set textContent(v){ this.said = String(v); this.kids = []; },
  set innerHTML(v){ if (v !== "") throw new Error("markup was set: " + v); this.kids = []; },
};
const __ALL = __PAGE__.map(function(e){
  const el = new El(e[0]); el.id = e[1]; el.view = e[2]; el.within = e[3]; el.hidden = e[4]; el.said = e[5];
  if (e[2]) el.attrs["data-view"] = e[2];
  return el;
});
const __TABS = __ALL.filter(function(e){ return e.view && e.tagName === "BUTTON"; });
const __KEYS = new El("document");
const document = {
  documentElement: new El("html"), activeElement: null,
  createElement: function(tag){ return new El(tag); },
  getElementById: function(id){ return __ALL.find(function(e){ return e.id === id; }) || null; },
  querySelector: function(sel){
    const m = sel.match(/^nav\.tabs button\[data-view="(.*)"\]$/);
    return (m && __TABS.find(function(t){ return t.view === m[1]; })) || null; },
  querySelectorAll: function(sel){
    if (sel === "nav.tabs button[data-view]") return __TABS;
    if (sel === "section.view[data-view]") return __ALL.filter(function(e){ return e.tagName === "SECTION"; });
    throw new Error("no such selection: " + sel); },
  addEventListener: function(t, f){ __KEYS.addEventListener(t, f); },
};
const window = { matchMedia: function(){ return { matches: false }; } };
const localStorage = { getItem: function(){ return null; }, setItem: function(){} };
const location = { hash: "__HASH__" };
const history = { replaceState: function(a, b, hash){ location.hash = hash; } };
let __tick = null;
const setInterval = function(f){ __tick = f; return 1; };
const clearInterval = function(){ __tick = null; };
class TextEncoder { encode(s){ return Uint8Array.from(s, function(c){ return c.charCodeAt(0) & 255; }); } }
class TextDecoder { decode(b){ return String.fromCharCode.apply(null, b); } }
const WebAssembly = { instantiate: function(){
  const memory = { buffer: new ArrayBuffer(65536) };
  new Uint8Array(memory.buffer).set([123, 125]);
  return Promise.resolve({ instance: { exports: { memory: memory, console_alloc: function(){ return 16; },
    console_free: function(){}, console_call: function(){ return 2n; } } } });
} };
const SNAPSHOT = { events: [{ position: 1 }, { position: 5 }], head: 5 };
const asked = [];
const fetch = function(url){ return new Promise(function(resolve, reject){
  const answer = function(ok, body){ resolve({ ok: ok, status: ok ? 200 : 500,
    json: function(){ return Promise.resolve(body); }, arrayBuffer: function(){ return Promise.resolve(body); },
    text: function(){ return Promise.resolve(String(body)); } }); };
  answer.lost = function(why){ reject(new TypeError(why)); };
  if (url === "/api/console/runs") asked.push(answer);
  else if (!BOOTS) reject(new Error("down"));
  else answer(true, url === "/api/console/snapshot" ? SNAPSHOT : null);
}); };
let source = null;
class EventSource { constructor(url){ this.url = url; this.on = {}; this.readyState = 1; source = this; }
  addEventListener(t, f){ this.on[t] = f; } }
EventSource.CLOSED = 2;
"##;

/// What the drivers read and say: the rows as each cell's own texts, a note as its words or null
/// while it is hidden, and `same`, which fails the harness naming what differed.
const DRIVER_HELPERS: &str = r##"
const el = function(id){ const e = document.getElementById(id);
  if (!e || e.within !== "brief") throw new Error("the Briefing holds no element " + id); return e; };
const texts = function(e){ return e.kids.length ? e.kids.flatMap(texts) : [e.textContent]; };
const rows = function(){ return el("runs").kids.map(function(tr){ return tr.kids.map(texts); }); };
const note = function(id){ return el(id).hidden ? null : el(id).textContent; };
const same = function(got, want, what){ const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(what + "\n got " + g + "\nwant " + w); };
const settle = async function(){ for (let i = 0; i < 60; i++) await null; };
const tab = function(view){ document.querySelector('nav.tabs button[data-view="' + view + '"]').click(); };
const push = function(type){ source.on.event({ data: JSON.stringify({ type: type, position: 6 }) }); };
const run = function(drive){ drive().then(function(){ console.log("DROVE"); },
  function(e){ console.error(e.stack); process.exitCode = 1; }); };
"##;

/// Run `drive`, the body of an async function over [`DRIVER_HELPERS`], against the served console
/// page opened at `hash` in the zone `tz`, its core and snapshot loading when `boots`; `claim` is
/// what it proves.
fn drive_page(hash: &str, tz: &str, boots: bool, drive: &str, claim: &str) {
    let page = served_console_body();
    let browser = BROWSER
        .replace("__TZ__", tz)
        .replace("__BOOTS__", &boots.to_string())
        .replace("__HASH__", hash)
        .replace("__PAGE__", &page_elements(&page).to_string());
    let driver = format!("{DRIVER_HELPERS}\nrun(async function(){{ {drive} }});");
    let harness = vm_harness(&[&browser], &driver, "console-runs-list.js");
    node_harness_claims_on(&page, &harness, "DROVE", claim);
}

/// `drive` with the answers it hands the page: `LIST`, the served list of [`a_project_of_runs`],
/// and `ONE`, that of its latest run alone.
fn over_the_lists(drive: &str) -> String {
    let events = a_project_of_runs();
    let answer = |events: &[Event]| json!(RunsView::of(events, Archive::Read));
    format!(
        "const LIST = {}, ONE = {}; {drive}",
        answer(&events),
        answer(&events[6..])
    )
}

/// WHAT A ROW READS, in two zones: what the run set out to do as text, its start in the reader's
/// own zone, and its count, or what is not recorded or could not be read.
#[test]
fn the_briefing_lists_each_run_as_text_with_its_start_in_the_readers_zone() {
    let drive = over_the_lists(&format!(
        r#"
        asked[0](true, LIST); await settle();
        const when = function(seconds){{ return [new Date(seconds * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }})]; }};
        same(rows(), [
          [[{markup}], when({latest}), ["1 of 3 landed"]],
          [["spec not recorded", "the first <i>thing</i>", "the second"], when({latest} - 120), ["records could not be read"]],
          [["not recorded"], when({latest} - 300), ["1 landed, plan not recorded"]],
          [["its start could not be read"], when({latest} - 360), ["0 landed, plan not recorded"]],
        ], "the rows, latest first");
        same([note("runsToday"), note("runsArchive")], [null, null], "nothing to add to a whole, live list");
        "#,
        markup = json!(MARKUP),
        latest = LATEST,
    ));
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let claim = format!("the Briefing lists the runs as {tz} reads them");
        drive_page("#/brief", tz, true, &drive, &claim);
    }
}

/// THE ARCHIVE'S STATE is said over the rows, which still say what the log holds: nothing of one
/// that was read, that one is not there, or that one could not be read with its reason as text;
/// and a later whole answer takes the note away.
#[test]
fn the_briefing_says_what_stands_of_the_archive() {
    let mut events = a_project_of_runs();
    events.truncate(4);
    let answer = |archive| json!(RunsView::of(&events[1..], archive));
    let reason = "why <b>not</b>".to_string();
    let drive = format!(
        r#"
        const read = async function(answer){{ asked[asked.length - 1](true, answer); await settle();
          const saw = [note("runsArchive"), rows()[0][2]]; tab("brief"); return saw; }};
        same(await read({absent}), ["The archive of earlier runs' plans ({EPISODE_ARCHIVE}, beside the event log) is not there, so the plans are those the log holds.", ["1 landed, plan not recorded"]], "absent");
        same(await read({unreadable}), ["The archive of earlier runs' plans could not be read: why <b>not</b>", ["1 landed, plan could not be read"]], "unreadable");
        same(await read({read}), [null, ["1 landed, plan not recorded"]], "read");
        "#,
        absent = answer(Archive::Absent),
        unreadable = answer(Archive::Unreadable { reason }),
        read = answer(Archive::Read),
    );
    drive_page(
        "#/brief",
        "UTC",
        true,
        &drive,
        "the Briefing says the archive's state",
    );
}

/// WHEN THE PAGE ASKS: when the tab is shown and never while it is hidden, again on each event
/// of a type the list folds and on no other, and again once a dropped stream is opened anew.
#[test]
fn the_page_asks_for_the_runs_when_the_tab_shows_and_when_a_row_can_change() {
    let others = [
        "UnitStatus",
        "SpawnRequested",
        "GateVerdict",
        "DecisionMade",
        "RunHeld",
    ];
    let drive = over_the_lists(&format!(
        r#"
        await settle();
        same(asked.length, 0, "the page opens on another tab and asks for no runs");
        {folds}.forEach(push);
        same(asked.length, 0, "a hidden list follows nothing");
        tab("brief");
        same(asked.length, 1, "showing the tab asks");
        asked[0](true, LIST); await settle();
        same(rows().length, 4, "and draws the answer");
        let n = 1;
        for (const type of {folds}) {{
          push(type); n += 1;
          same(asked.length, n, type + " can change a row");
          asked[n - 1](true, LIST); await settle();
        }}
        {others}.forEach(push);
        same(asked.length, n, "no other event asks");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        same(asked.length, n + 1, "a stream opened anew asks");
        asked[n](true, LIST); await settle();
        tab("plan"); {folds}.forEach(push);
        same(asked.length, n + 1, "leaving the tab ends the following");
        "#,
        folds = json!(RUN_LIST_TYPES),
        others = json!(others),
    ));
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the page asks for the runs when a row can change",
    );
}

/// AN EVENT BETWEEN THE FIRST ANSWER AND THE STREAM is not lost: opened on the tab, the page asks
/// for the runs before its stream is open, so it asks once more when the stream is.
#[test]
fn a_page_opened_on_the_tab_asks_again_once_its_stream_is_open() {
    let drive = over_the_lists(
        r#"
        same([asked.length, source], [1, null], "the tab asks before the stream is open");
        asked[0](true, ONE); await settle();
        same([source.url, asked.length], ["/api/console/stream?since=5", 2], "the open stream asks once more");
        asked[1](true, LIST); await settle();
        same([asked.length, rows().length], [2, 4], "that answer stands and nothing waits");
        "#,
    );
    let claim = "a page opened on the tab asks again once its stream is open";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// ONE REQUEST UNDER WAY AND ONE WAITING: a burst of events asks once more when the answer under
/// way is in, so the list ends on the newest answer; and a request that failed does not stop the
/// next one.
#[test]
fn a_burst_of_events_asks_once_more_and_ends_on_the_newest_answer() {
    let drive = over_the_lists(
        r#"
        asked[0](true, ONE); await settle();
        same(asked.length, 2, "one request under way, the one the open stream asked");
        ["UnitStarted", "UnitIntegrated", "UnitFailed"].forEach(push);
        same(asked.length, 2, "and no other beside it");
        asked[1](true, LIST); await settle();
        same([asked.length, rows().length], [3, 4], "one more, once it is in");
        asked[2](true, ONE); await settle();
        same([asked.length, rows().length], [3, 1], "the newest answer stands and nothing waits");
        push("UnitStarted"); push("UnitStarted");
        asked[3](false, "dash: reading the store failed: x"); await settle();
        same(asked.length, 5, "a failed request leaves the waiting one to be made");
        asked[4](true, LIST); await settle();
        same(rows().length, 4, "whose answer is drawn");
        "#,
    );
    drive_page(
        "#/brief",
        "UTC",
        true,
        &drive,
        "a burst of events is one more request",
    );
}

/// THE LIST NEEDS NOTHING ELSE OF THE PAGE: with the console's core and snapshot failing to load,
/// the tab still asks for the runs and draws them, or says why it cannot, opened by a link or by
/// a click.
#[test]
fn the_runs_are_listed_when_the_rest_of_the_console_fails_to_load() {
    let drive = over_the_lists(
        r#"
        await settle(); tab("brief"); await settle();
        asked.forEach(function(answer){ answer(true, LIST); }); await settle();
        same([asked.length > 0, rows().length], [true, 4], "the runs are drawn");
        tab("brief"); asked[asked.length - 1](false, "why"); await settle();
        same([note("runsNone"), el("runsTable").hidden], ["The runs could not be read: why", true], "and why they are not");
        "#,
    );
    for hash in ["#/brief", ""] {
        drive_page(
            hash,
            "UTC",
            false,
            &drive,
            "the list stands without the core",
        );
    }
}

/// THE TIME SLIDER leaves the list as of today, and the page says so for as long as the slider is
/// back: moved, stepped, replaying, or opened there by a link.
#[test]
fn the_list_says_it_is_as_of_today_while_the_time_slider_is_back() {
    let drive = over_the_lists(
        r##"
        const TODAY = "As of today: the time slider does not move this list.";
        const back = function(when, said){ same([note("runsToday"), rows().length], [said, 4], when); };
        const range = document.getElementById("range");
        const slide = function(to){ range.value = String(to); range.fire("input"); };
        const key = function(k){ __KEYS.fire("keydown", { key: k, preventDefault: function(){} }); };
        asked[0](true, LIST); await settle();
        back("opened at a moment", TODAY);
        key("End"); back("back to live", null);
        slide(1); back("slid back", TODAY);
        slide(5); back("slid to the head", null);
        key("ArrowLeft"); back("stepped back", TODAY);
        key("End"); back("live again", null);
        document.getElementById("play").click(); back("replaying", TODAY);
        __tick(); back("the replay ended at the head", null);
        "##,
    );
    drive_page(
        "#/brief?at=1",
        "UTC",
        true,
        &drive,
        "the list says it is as of today",
    );
}

/// IN THE PLACE OF THE LIST: a project with no run reads "no runs yet", and a store that could not
/// be read says so with why, as text; neither leaves a row or a note of an earlier answer, the
/// first run takes the words' place, and showing the tab asks a store that was repaired again.
#[test]
fn the_briefing_says_no_runs_yet_or_why_they_could_not_be_read_in_place_of_the_list() {
    let answer = |events: &[Event], archive| json!(RunsView::of(events, archive));
    let unreadable = || Archive::Unreadable {
        reason: "why".to_string(),
    };
    let drive = over_the_lists(&format!(
        r#"
        const NOT_THERE = "The archive of earlier runs' plans ({EPISODE_ARCHIVE}, beside the event log) is not there, so the plans are those the log holds.";
        const BROKEN = "dash: reading the store failed: <b>why</b>";
        // [the words in the list's place, how many rows the table shows, the archive's note]
        const place = function(){{ return [note("runsNone"), el("runsTable").hidden ? null : rows().length, note("runsArchive")]; }};
        same(place(), [null, 0, null], "nothing is said before an answer");
        const show = function(){{ tab("brief"); }}, event = function(){{ push("RunStarted"); }};
        // (what happens, what asks, the answer, what stands in the tab)
        const steps = [
          ["a project with no run", null, [true, {none}], ["no runs yet", null, null]],
          ["its first run starts", event, [true, {first}], [null, 1, NOT_THERE]],
          ["the store cannot be read", event, [false, BROKEN], ["The runs could not be read: " + BROKEN, null, null]],
          ["the store is repaired", show, [true, LIST], [null, 4, null]],
          ["the dash is gone", event, ["lost", "Failed to fetch"], ["The runs could not be read: Failed to fetch", null, null]],
          ["a project with no run again", show, [true, {none}], ["no runs yet", null, null]],
          ["with an archive that cannot be read", show, [true, {unread}], ["no runs yet", null, "The archive of earlier runs' plans could not be read: why"]],
        ];
        // The first answer lets the open stream's own request be made, which the first step answers.
        asked[0](true, LIST); await settle();
        let n = 1;
        for (const [what, ask, [ok, body], stands] of steps) {{
          if (ask) ask();
          same(asked.length, n + 1, what + ": asked");
          if (ok === "lost") asked[n].lost(body); else asked[n](ok, body);
          n += 1; await settle();
          same(place(), stands, what);
        }}
        "#,
        none = answer(&[], Archive::Absent),
        first = answer(&a_project_of_runs()[6..], Archive::Absent),
        unread = answer(&[], unreadable()),
    ));
    drive_page(
        "#/brief",
        "UTC",
        true,
        &drive,
        "the Briefing says why it lists no run",
    );
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS, one dash over one project: "no runs yet"
/// before its log exists, the first run in those words' place, and, once the log can no longer be
/// opened, why it cannot in place of the row it listed, never "no runs yet".
#[test]
fn the_briefing_reads_the_built_dashs_own_answers_with_no_runs_and_with_an_unreadable_log() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answered = || {
        let answer = http_probe(&served, RUNS).expect("the dash answers");
        json!([answer.starts_with("HTTP/1.1 200 "), body_of(&answer)])
    };

    let none = answered();
    start_run(root, "r1", "specs/1-a.md");
    let first = answered();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("events.db{suffix}")));
    }
    // A directory stands where the log was: no user can open it as a file, root included.
    std::fs::create_dir(rigger_file(root, "events.db")).unwrap();
    let unreadable = answered();

    let drive = format!(
        r#"
        const read = async function([ok, body]){{
          asked[asked.length - 1](ok, ok ? JSON.parse(body) : body); await settle();
          const saw = el("runsTable").hidden ? note("runsNone") : [note("runsNone"), rows().map(function(row){{ return row[0]; }})];
          tab("brief"); return saw; }};
        same(await read({none}), "no runs yet", "no log");
        same(await read({first}), [null, [["specs/1-a.md"]]], "the first run");
        same(await read({unreadable}), "The runs could not be read: dash: reading the store failed: event store: unable to open database file: " + {log}, "an unreadable log");
        "#,
        log = json!(rigger_file(root, "events.db").canonicalize().unwrap()),
    );
    let claim = "the Briefing reads the built dash's answers";
    drive_page("#/brief", "UTC", true, &drive, claim);
}
