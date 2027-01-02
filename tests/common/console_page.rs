//! The stand-in browser the console page's own script runs in under node, built from the served
//! markup, and the built binary's dash it is served by: what the suites of the console's views
//! share. Mounted once by `tests/all.rs`; a suite reaches it with `use crate::console_page;`.

use crate::common::cli::rigger_file;
pub use crate::common::cli::{dash_over, json_at};
use crate::common::fixtures::{at, ev, run_started};
use crate::common::served::{
    get_raw, header_value, node_harness_claims_on, page_blocks, served_console_body, split_response,
};
use crate::vm_harness::vm_harness;
use miniz_oxide::inflate::decompress_to_vec_zlib;
use rigger::code_view::Compared;
use rigger::composed::Label;
use rigger::console::theater::DeclaredStage;
use rigger::dash::GraphLabel;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore, Filter, Position};
use rigger::run::list::Archive;
use rigger::run::opened::OpenedRun;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the page `page` holds as a saved copy, as it stands in the page: `null` for the served one.
fn copy_as_held(page: &str) -> Value {
    let (_, held) = page.split_once("var COPY = ").expect("the page says it");
    // The value ends where the script goes on.
    Value::deserialize(&mut serde_json::Deserializer::from_str(held)).unwrap()
}

/// [`copy_as_held`] with its `answers` decompressed.
pub fn copy_in(page: &str) -> Value {
    let mut copy = copy_as_held(page);
    if !copy.is_null() {
        let held = copy["answers"]
            .as_str()
            .expect("what a copy holds is compressed");
        let opened = decompress_to_vec_zlib(&from_base64(held)).expect("as a zlib stream");
        copy["answers"] = serde_json::from_slice(&opened).unwrap();
    }
    copy
}

/// The bytes that `text`, base64 with its padding, stands for.
fn from_base64(text: &str) -> Vec<u8> {
    let sextet = |digit: u8| match digit {
        b'A'..=b'Z' => digit - b'A',
        b'a'..=b'z' => digit - b'a' + 26,
        b'0'..=b'9' => digit - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("no base64 digit: {digit}"),
    };
    (text.trim_end_matches('=').as_bytes().chunks(4))
        .flat_map(|digits| {
            let bits = (digits.iter().zip([18, 12, 6, 0])).fold(0, |bits, (digit, at)| {
                bits | u32::from(sextet(*digit)) << at
            });
            bits.to_be_bytes()[1..digits.len()].to_vec()
        })
        .collect()
}

/// All the text of the saved copy `file`: its page as it stands, and after it what it holds,
/// decompressed, which no search of the page alone finds.
pub fn all_text_of(file: &str) -> String {
    format!("{file}\n{}", copy_in(file)["answers"])
}

/// WHAT THE FILE HOLDS IS COMPRESSED IN IT: `words`, which the saved copy `file` holds, stand nowhere
/// in its page, and what it holds takes less room there than it would as written.
pub fn assert_held_compressed(file: &str, words: &str) {
    let written = copy_in(file)["answers"].to_string();
    assert!(written.contains(words), "premise: it holds {words:?}");
    assert!(!file.contains(words), "{words:?} stands in the page");
    let taken = copy_as_held(file)["answers"].as_str().unwrap().len();
    assert!(taken < written.len(), "{taken} of {}", written.len());
}

/// The page the raw answer `raw` hands over, as an HTML page whose length its headers say.
pub fn file_in(raw: &[u8]) -> &str {
    let (headers, body) = split_response(raw);
    let length = body.len().to_string();
    let said = ["Content-Type", "Content-Length"].map(|name| header_value(headers, name));
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(said, [Some("text/html; charset=utf-8"), Some(&length[..])]);
    std::str::from_utf8(body).unwrap()
}

/// This moment, in Unix seconds.
pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_secs()
}

/// THE FILE IS WHOLE IN ITSELF: each of the page's faces and its core stand inside the saved copy
/// `file`, and it names nothing outside it to load, while the served page still asks the dash for them.
pub fn assert_whole_in_itself(file: &str) {
    let faces = |page: &str, from: &str| page.matches(&format!("src:url(\"{from}")).count();
    let counts = |page: &str| {
        [
            faces(page, ""),
            faces(page, "data:font/woff2;base64,d09GMg"),
        ]
    };
    assert_eq!(counts(&served_console_body()), [8, 0]);
    assert_eq!(counts(file), [8, 8], "every face opens as a woff2 does");
    let core = copy_as_held(file)["core"].as_str().unwrap().to_string();
    assert_eq!(
        &core[..10],
        "AGFzbQEAAA",
        "the core opens as a wasm module does"
    );
    for outside in ["http://", "https://", "@import", "<link", " src="] {
        assert!(!file.contains(outside), "{outside}");
    }
}

/// Words a saved record says on two lines, with markup that would end the script that holds it, a
/// path, a credential and a token the page itself is made from.
pub const MARKED_WORDS: &str =
    "a </script><b>bold</b> & /home/mia/work postgres://mia:hunter2@db/x\n__CONSOLE_VIEWS__";

/// `text` as a request names it: every character that is no letter or digit escaped.
pub fn escaped(text: &str) -> String {
    (text.bytes())
        .map(|b| match b.is_ascii_alphanumeric() {
            true => char::from(b).to_string(),
            false => format!("%{b:02X}"),
        })
        .collect()
}

/// The label of a read of `worktree` that `compared` says.
pub fn read_label(compared: Compared, withheld: usize) -> GraphLabel {
    GraphLabel::Read(Label {
        describes: "abc".to_string(),
        worktree: "the worktree".to_string(),
        compared,
        behind: None,
        withheld,
    })
}

/// 23:30 on 1 January 2026 UTC in Unix seconds, the next day in Tokyo: the time of every record of
/// a run made with [`run_of`].
pub const WHEN: u64 = 1_767_310_200;

/// `events` as a run, at positions 10, 20, ... and at [`WHEN`].
pub fn run_of(events: Vec<Event>, archive: Archive, latest: bool) -> OpenedRun {
    let place = |(i, mut e): (usize, Event)| {
        e.position = 10 * (i as Position + 1);
        e.valid_from = at(WHEN);
        e
    };
    OpenedRun {
        events: events.into_iter().enumerate().map(place).collect(),
        archive,
        latest,
    }
}

/// The served page's elements the script reaches, as `[tag, id, data-view, the view it stands in,
/// hidden, the text it opens with]`, read from its markup.
fn page_elements(page: &str) -> Value {
    let mut markup = page[page.find("<body>").unwrap()..].to_string();
    for block in ["style", "script"]
        .map(|tag| page_blocks(page, tag))
        .concat()
    {
        markup = markup.replace(block, "");
    }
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
/// have is not found, markup set on any element is refused, and each request for the runs waits in
/// `asked`, each for what is owed in `askedOwed`, for the agents in `askedAgents`, each for one
/// of them in `askedAgent` with its `url`, for the projects in `askedFleet`, each about one run in `askedRun` with its `url`, each for the project's workflow
/// in `askedWorkflow`, each for the parts typed words name in `askedWords`, each for one part of the
/// code in `askedPart` with its `url`, each for the records of one part in `askedPartRecords` with its
/// `url`, each for the code as groups in `askedGroups` with its `url`, each
/// for the line about the whole system in `askedSystem`, each for the project's memory in
/// `askedMemory` with its `url`, each for the records of one id in `askedRecord` with its `url`, each
/// for the meetings on specs and pieces in `askedRoom` with its `url`, each for the project's messages in
/// `askedMessages` with its `url` and each
/// for the file of the project's understanding in `askedUnderstanding` with its `url` and each for the
/// run's state in `askedState` and each for whether the record can be read in `askedLiveness`, until the
/// driver answers it, with the `headers` it first put on it, under their names in lower case. A wait set
/// with `setTimeout` stands in `__waits` until the driver runs it, by itself or with every other by
/// `elapse`. A click on a fold's summary opens the fold or closes it, which is told after the click is.
/// An address set on `location`, or by a click on a link, is told as a browser tells it, as is one put
/// in the place of the last by `location.replace`, which `replaced` holds in order, and
/// one written through `history` is not. `broughtIntoView` is the element last scrolled to, which a driver
/// sets to null to stand for a reader who has scrolled away. The `bottom` a driver sets on an element is where
/// its lower edge stands on the screen, 0 until then, and the `top` its upper one, below everything until
/// then. `document.fonts` is told by a driver that fonts have come, and
/// an element whose size the page watches, by its `resized`, that it has another.
/// An element of a drawing is made in the namespace its `svg` has, under its name as written, and has its
/// class by attribute alone.
/// The core answers an operation with what the driver put in `CORE` for it, or with nothing. `BOOTS`
/// says whether the console's core and snapshot load, and `snapshotRefused`, once the driver sets it,
/// is what each later request for the snapshot is refused with, under the status `snapshotStatus`. `fetched` is the address of every
/// request the page made, in order. A dialog is `open` from `showModal` to `close`, which Escape calls in a
/// browser, and `downloads` is each file a link handed over, as its name and the file itself. What a page
/// decompresses with is node's own, which takes turns of the event loop to answer.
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
  click: function(){ this.fire("click");
    if (this.download) downloads.push([this.download, __files.get(this.href)]);
    else if (this.tagName === "A") location.hash = this.getAttribute("href");
    else if (this.tagName === "SUMMARY") { this.parent.open = !this.parent.open; this.parent.fire("toggle"); } },
  open: false,
  showModal: function(){ if (this.open) throw new Error("the dialog is open"); this.open = true; },
  close: function(){ this.open = false; },
  appendChild: function(c){ this.kids.push(c); c.parent = this; return c; },
  prepend: function(c){ c.remove(); this.kids.unshift(c); c.parent = this; },
  remove: function(){ const self = this, from = this.parent; this.parent = null;
    if (from) from.kids = from.kids.filter(function(k){ return k !== self; }); },
  insertBefore: function(c, at){ c.remove(); const n = at ? this.kids.indexOf(at) : this.kids.length;
    this.kids.splice(n, 0, c); c.parent = this; return c; },
  get isConnected(){ return this.parent ? this.parent.isConnected : __ALL.includes(this); },
  get children(){ return this.kids; },
  replaceChildren: function(){ this.kids = Array.from(arguments); this.said = ""; },
  querySelectorAll: function(){ return []; },
  focus: function(){},
  scrollIntoView: function(){ broughtIntoView = this; },
  getBoundingClientRect: function(){ return { bottom: this.bottom || 0, top: "top" in this ? this.top : Infinity }; },
  get lastElementChild(){ return this.kids[this.kids.length - 1] || null; },
  get textContent(){ return this.said + this.kids.map(function(k){ return k.textContent; }).join(""); },
  set textContent(v){ this.said = String(v); this.kids = []; },
  set innerHTML(v){ if (v !== "") throw new Error("markup was set: " + v); this.kids = []; },
};
let broughtIntoView = null;
const downloads = [], __files = new Map();
const URL = {
  createObjectURL: function(file){ const url = "blob:" + __files.size; __files.set(url, file); return url; },
  revokeObjectURL: function(url){ __files.delete(url); } };
const SVG_SPACE = "http://www.w3.org/2000/svg";
const __ALL = __PAGE__.map(function(e){
  const el = new El(e[0]); el.id = e[1]; el.view = e[2]; el.within = e[3]; el.hidden = e[4]; el.said = e[5];
  if (e[2]) el.attrs["data-view"] = e[2];
  if (e[0] === "svg") el.namespaceURI = SVG_SPACE;
  return el;
});
const __TABS = __ALL.filter(function(e){ return e.view && e.tagName === "BUTTON"; });
const __KEYS = new El("document");
const document = {
  documentElement: new El("html"), activeElement: null, fonts: new El("fonts"),
  createElement: function(tag){ return new El(tag); },
  createElementNS: function(space, tag){ if (space !== SVG_SPACE) throw new Error("no such namespace: " + space);
    const el = new El(tag); el.namespaceURI = space; el.tagName = tag;
    Object.defineProperty(el, "className", { value: "", writable: false }); return el; },
  getElementById: function(id){ return __ALL.find(function(e){ return e.id === id; }) || null; },
  querySelector: function(sel){
    const m = sel.match(/^(nav\.tabs button|section\.view)\[data-view="(.*)"\]$/);
    const of = m && document.querySelectorAll(m[1] + "[data-view]");
    return (of && of.find(function(e){ return e.view === m[2]; })) || null; },
  querySelectorAll: function(sel){
    if (sel === "nav.tabs button[data-view]") return __TABS;
    if (sel === "section.view[data-view]") return __ALL.filter(function(e){ return e.tagName === "SECTION"; });
    throw new Error("no such selection: " + sel); },
  addEventListener: function(t, f){ __KEYS.addEventListener(t, f); },
};
const window = new El("window");
window.matchMedia = function(){ return { matches: false }; };
const localStorage = { getItem: function(){ return null; }, setItem: function(){} };
const location = { at: "__HASH__", get hash(){ return this.at; },
  set hash(hash){ if (hash === this.at) return; this.at = hash;
    Promise.resolve().then(function(){ window.fire("hashchange"); }); },
  replace: function(hash){ replaced.push(hash); this.hash = hash; } };
const replaced = [];
const history = { replaceState: function(a, b, hash){ location.at = hash; } };
class ResizeObserver { constructor(told){ this.told = told; } observe(e){ e.resized = this.told; } }
let __tick = null;
const setInterval = function(f){ __tick = f; return 1; };
const clearInterval = function(){ __tick = null; };
const __waits = [];
const setTimeout = function(f, ms){ const wait = { f: f, ms: ms }; __waits.push(wait); return wait; };
const clearTimeout = function(wait){ const at = __waits.indexOf(wait); if (at !== -1) __waits.splice(at, 1); };
class TextEncoder { encode(s){ return Uint8Array.from(s, function(c){ return c.charCodeAt(0) & 255; }); } }
class TextDecoder { decode(b){ return String.fromCharCode.apply(null, b); } }
const CORE = {};
const WebAssembly = { instantiate: function(){
  const memory = { buffer: new ArrayBuffer(65536) }, ANSWER = 32768;
  let free = 0;
  const read = function(ptr, len){ return new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len)); };
  return Promise.resolve({ instance: { exports: { memory: memory, console_free: function(){},
    console_alloc: function(len){ free += len; return free - len; },
    console_call: function(op, opLen, input, inputLen){
      const answer = CORE[read(op, opLen)], given = JSON.parse(read(input, inputLen));
      const bytes = new TextEncoder().encode(JSON.stringify(answer ? answer(given) : {}));
      new Uint8Array(memory.buffer).set(bytes, ANSWER);
      free = 0;
      return (BigInt(ANSWER) << 32n) | BigInt(bytes.length); } } } });
} };
const SNAPSHOT = { events: [{ position: 1 }, { position: 5 }], head: 5 };
let snapshotRefused = null, snapshotStatus = 500;
const asked = [], askedOwed = [], askedAgents = [], askedAgent = [], askedFleet = [], askedRun = [], askedWorkflow = [];
const askedWords = [], askedPart = [], askedGroups = [], askedSystem = [], askedMemory = [];
const askedPartRecords = [], askedRecord = [], askedUnderstanding = [], askedRoom = [], askedMessages = [], fetched = [], askedState = [], askedLiveness = [];
const atob = function(text){ return process.mainModule.require("buffer").Buffer.from(text, "base64").toString("latin1"); };
const fetch = function(url){ fetched.push(url); return new Promise(function(resolve, reject){
  const answer = function(ok, body, status){ resolve({ ok: ok, status: status || (ok ? 200 : 500),
    headers: { get: function(name){ return (answer.headers || {})[name.toLowerCase()] ?? null; } },
    json: function(){ return Promise.resolve(body); }, arrayBuffer: function(){ return Promise.resolve(body); },
    blob: function(){ return Promise.resolve(body); },
    text: function(){ return Promise.resolve(String(body)); } }); };
  answer.url = url;
  answer.lost = function(why){ reject(new TypeError(why)); };
  if (url === "/api/console/runs") asked.push(answer);
  else if (url === "/api/console/owed") askedOwed.push(answer);
  else if (url === "/api/console/understanding/file") askedUnderstanding.push(answer);
  else if (url === "/api/console/agents") askedAgents.push(answer);
  else if (url.startsWith("/api/console/agent?")) askedAgent.push(answer);
  else if (url === "/api/instances") askedFleet.push(answer);
  else if (url === "/api/state") askedState.push(answer);
  else if (url === "/liveness") askedLiveness.push(answer);
  else if (/^\/api\/console\/run[?/]/.test(url)) askedRun.push(answer);
  else if (url === "/api/console/workflow") askedWorkflow.push(answer);
  else if (url.startsWith("/api/console/words?")) askedWords.push(answer);
  else if (url.startsWith("/api/console/groups?")) askedGroups.push(answer);
  else if (url === "/api/console/system") askedSystem.push(answer);
  else if (url.startsWith("/api/console/part?")) askedPart.push(answer);
  else if (url.startsWith("/api/console/part/records?")) askedPartRecords.push(answer);
  else if (/^\/api\/console\/memory(\?|$)/.test(url)) askedMemory.push(answer);
  else if (url.startsWith("/api/console/memory/record?")) askedRecord.push(answer);
  else if (/^\/api\/console\/room(\?|$)/.test(url)) askedRoom.push(answer);
  else if (/^\/api\/console\/messages(\?|$)/.test(url)) askedMessages.push(answer);
  else if (!BOOTS) reject(new Error("down"));
  else if (url === "/api/console/snapshot" && snapshotRefused !== null) answer(false, snapshotRefused, snapshotStatus);
  else answer(true, url === "/api/console/snapshot" ? SNAPSHOT : null);
}); };
[globalThis.Response, globalThis.DecompressionStream] =
  process.mainModule.require("vm").runInThisContext("[Response, DecompressionStream]");
let source = null;
class EventSource { constructor(url){ this.url = url; this.on = {}; this.readyState = 1; source = this; }
  addEventListener(t, f){ this.on[t] = f; } }
EventSource.CLOSED = 2;
"##;

/// What the drivers read and say: the rows of a list as each cell's own texts, a note as its words or null
/// while it is hidden, `failures`, each failure said in a view's place, sorted, `cursor`, which fails
/// unless the page says it is at just that moment, `saidBy`, what each of the elements named says or null
/// while it is hidden, `shownViews`, the views that show, `pick`, which opens the palette and runs its first
/// command, `elapse`, which runs every wait that stands and answers how long each was set for in
/// milliseconds, `until`, which waits through turns of the event loop for what `holds` to say so,
/// `settle`, which lets all that is under way be done, a saved copy's opening, which ends in a view
/// that shows, included, `timeSaid`, how the page writes the time `seconds` after the epoch in the zone it
/// is opened in, `same`, which fails the harness naming what differed, and `chip`, the state, text
/// and words of the strip's chip of a name, which fails unless the chip says one thing under the pointer and
/// to assistive technology and shows one state for each thing it says.
const DRIVER_HELPERS: &str = r##"
const el = function(id){ const e = document.getElementById(id);
  if (!e || e.within !== "brief") throw new Error("the Briefing holds no element " + id); return e; };
const texts = function(e){ return e.kids.length ? e.kids.flatMap(texts) : [e.textContent]; };
const rows = function(list){ return el(list || "runs").kids.map(function(tr){ return tr.kids.map(texts); }); };
const note = function(id){ return el(id).hidden ? null : el(id).textContent; };
const same = function(got, want, what){ const g = JSON.stringify(got), w = JSON.stringify(want);
  if (g !== w) throw new Error(what + "\n got " + g + "\nwant " + w); };
const timeSaid = function(seconds){ return new Date(seconds * 1000).toLocaleString(undefined, { timeZone: process.env.TZ,
  year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hourCycle: "h23", timeZoneName: "short" }); };
const until = async function(holds){ const wait = process.mainModule.require("timers").setTimeout;
  for (let i = 0; i < 10000 && !holds(); i++) await new Promise(function(done){ wait(done, 1); }); };
const settle = async function(){ await until(function(){ return !COPY || shownViews().length > 0; });
  for (let i = 0; i < 60; i++) await null; };
const tab = function(view){ document.querySelector('nav.tabs button[data-view="' + view + '"]').click(); };
const push = function(type){ source.on.event({ data: JSON.stringify({ type: type, position: 6 }) }); };
const key = function(k, held){ __KEYS.fire("keydown", Object.assign({ key: k, preventDefault: function(){} }, held)); };
const slide = function(to){ const range = document.getElementById("range"); range.value = String(to); range.fire("input"); };
const failures = function(view){ return document.querySelector('section.view[data-view="' + view + '"]').kids
  .map(function(k){ return k.textContent; }).sort(); };
const cursor = function(want, when){ same(document.getElementById("cursor").textContent, want, when); };
const saidBy = function(ids){ return ids.map(function(id){
  const e = document.getElementById(id); return e.hidden ? null : e.textContent; }); };
const shownViews = function(){ return document.querySelectorAll("section.view[data-view]")
  .filter(function(e){ return !e.hidden; }).map(function(e){ return e.view; }); };
const pick = function(){ key("K", { metaKey: true });
  document.getElementById("paletteInput").fire("keydown", { key: "Enter", preventDefault: function(){} }); };
const elapse = function(){ const due = __waits.splice(0);
  due.forEach(function(wait){ wait.f(); }); return due.map(function(wait){ return wait.ms; }); };
const SAID = new Map();
const chip = function(name){ const e = document.getElementById(name + "Chip"), said = e.getAttribute("aria-label");
  same([e.within, e.getAttribute("title")], [null, said], name + " says one thing under the pointer and to assistive technology");
  const state = e.className, before = SAID.get(name + said);
  if (!said || (before && before !== state)) throw new Error(name + " says " + state + " as it says " + before + ": " + said);
  SAID.set(name + said, state);
  return { state: state, text: e.textContent, said: said }; };
const run = function(drive){ drive().then(function(){ console.log("DROVE"); },
  function(e){ console.error(e.stack); process.exitCode = 1; }); };
"##;

/// `page` with `script` as one more script of each of `views`, run as a view's own is: handed
/// `page`, with the view's name in `VIEW`.
pub fn with_a_script_in(page: &str, views: &[&str], script: &str) -> String {
    let after_the_views = "<aside class=\"dock\"";
    assert_eq!(page.matches(after_the_views).count(), 1);
    let scripts: String = (views.iter())
        .map(|view| {
            format!("<script>view(\"{view}\", function (page) {{ const VIEW = \"{view}\"; {script} }});</script>")
        })
        .collect();
    page.replace(after_the_views, &format!("{scripts}{after_the_views}"))
}

/// Run `drive`, the body of an async function over [`DRIVER_HELPERS`], against the served console
/// page opened at `hash` in the zone `tz`, its core and snapshot loading when `boots`; `claim` is
/// what it proves.
pub fn drive_page(hash: &str, tz: &str, boots: bool, drive: &str, claim: &str) {
    drive_this_page(&served_console_body(), hash, tz, boots, drive, claim);
}

/// [`drive_page`] against `page`.
pub fn drive_this_page(page: &str, hash: &str, tz: &str, boots: bool, drive: &str, claim: &str) {
    let browser = BROWSER
        .replace("__TZ__", tz)
        .replace("__BOOTS__", &boots.to_string())
        .replace("__HASH__", hash)
        .replace("__PAGE__", &page_elements(page).to_string());
    let driver = format!("{DRIVER_HELPERS}\nrun(async function(){{ {drive} }});");
    let harness = vm_harness(&[&browser], &driver, "console-page.js");
    node_harness_claims_on(page, &harness, "DROVE", claim);
}

/// `drive` over the core the driven saved copy holds, once that has loaded.
pub fn over_its_own_core(drive: &str) -> String {
    over_a_real_core(
        "globalThis.WebAssembly.instantiate",
        r#"location.hash !== """#,
        drive,
    )
}

/// `drive` over the core the dash serves, which node reads from the folder `state`, in place of the
/// stand-in, once the served page has loaded it, read its snapshot and opened its stream.
pub fn over_the_served_core(state: &Path, drive: &str) -> String {
    let wasm = state.join("core.wasm");
    std::fs::write(&wasm, split_response(&get_raw("/console/core.wasm")).1).unwrap();
    let path = json!(wasm);
    let instantiate = format!(
        r#"function(){{ return globalThis.WebAssembly.instantiate(
            process.mainModule.require("fs").readFileSync({path}), {{}}); }}"#
    );
    over_a_real_core(&instantiate, "source !== null", drive)
}

/// What the script reads the snapshot the dash at `served` sends by, from a file in the folder `state`: a
/// prompt of a driven run holds backticks, which the harness's own text cannot.
pub fn the_snapshot_sent(state: &Path, served: &str) -> String {
    let snapshot = state.join("snapshot.json");
    let sent = json_at(served, "/api/console/snapshot").to_string();
    std::fs::write(&snapshot, sent).unwrap();
    let path = json!(snapshot);
    format!(r#"JSON.parse(process.mainModule.require("fs").readFileSync({path}, "utf8"))"#)
}

/// `drive` once `loaded` holds, the page's core being the real one `instantiate` answers with.
fn over_a_real_core(instantiate: &str, loaded: &str, drive: &str) -> String {
    // The stand-in core steps aside for node's own, which takes turns of the event loop to answer.
    format!(
        r##"
        WebAssembly.instantiate = {instantiate};
        await until(function(){{ return {loaded}; }});
        {drive}"##
    )
}

/// `drive` with `open`, which opens the palette, `type`, which types a text into it, `press`, which
/// presses a key there, `ask`, which lets the pause in typing pass, and `shown`, what the palette
/// lists: each entry a person can choose as its own texts, the highlighted one after a `>`, and each
/// other line as its text. The core offers two commands, and the served page `SAVE` and then
/// `SAVE_WHOLE` after them.
pub fn over_the_palette(drive: &str) -> String {
    format!(
        r##"
        CORE.palette_commands = function(){{ return {{ commands: [
          {{ kind: "view", id: "plan", label: "Plan" }}, {{ kind: "agent", id: "u-1/implementer#0", label: "u-1/implementer#0" }}] }}; }};
        const PLAN = ["Plan", "view"], AGENT = ["u-1/implementer#0", "agent"], SAVE = ["Save the open run", "save"], SAVE_WHOLE = ["Save the project's understanding", "save"], NONE = "No matching command";
        const LOOKING = "Looking for the parts of the code these words name";
        const input = document.getElementById("paletteInput"), overlay = document.getElementById("paletteOverlay");
        const open = function(){{ key("k", {{ ctrlKey: true }}); }};
        const type = function(text){{ input.value = text; input.fire("input"); }};
        const press = function(k){{ input.fire("keydown", {{ key: k, preventDefault: function(){{}} }}); }};
        const ask = function(){{ same(elapse(), [250], "the pause in typing"); }};
        const items = function(){{ return document.getElementById("paletteList").kids; }};
        const shown = function(){{ return items().map(function(li){{
          if (li.getAttribute("role") !== "option") return li.textContent;
          return (li.getAttribute("aria-selected") === "true" ? [">"] : []).concat(li.kids.map(function(k){{ return k.textContent; }})); }}); }};
        const picked = function(cells){{ return [">"].concat(cells); }};
        const part = function(id, name, kind, at){{ return {{ id: id, name: name, kind: kind, at: at }}; }};
        const word = function(word, parts, more){{ return Object.assign(
          {{ word: word, parts: parts, reached: parts.length, nearest: [], tests_hidden: 0 }}, more); }};
        const found = function(words, withheld){{ return {{ words: words, asked: words.length, withheld: withheld || null }}; }};
        await settle();
        {drive}"##
    )
}

/// The stage `name`, which needs `needs`.
pub fn stage(name: &str, needs: &[&str], fans_out: bool) -> DeclaredStage {
    DeclaredStage {
        name: name.to_string(),
        needs: needs.iter().map(|need| need.to_string()).collect(),
        fans_out,
        gates: Vec::new(),
    }
}

/// A workflow of three stages, the last of them first by name: the stage `one` runs once, the
/// middle one fans out, and `checkin` runs once after it.
pub fn three_stages(one: &str) -> Vec<DeclaredStage> {
    vec![
        stage("checkin", &["implement"], false),
        stage("implement", &[one], true),
        stage(one, &[], false),
    ]
}

/// What reads a run for a view of the core: its records, the remediation bound and the stages.
type View<T> = fn(&[Event], u32, Vec<DeclaredStage>) -> Result<T, serde_json::Error>;

/// What the core answers of a run of `records` in the stages `declared`, by its view `of`.
pub fn started<T: Serialize>(
    of: View<T>,
    records: &[(&str, &str)],
    declared: Vec<DeclaredStage>,
) -> Value {
    let mut read = vec![run_started("r1", &[])];
    read.extend(records.iter().map(|(type_, body)| ev(type_, body)));
    answered(of, &read, declared)
}

/// What the core answers of the run `read`, which the page passes the stages `declared`, by its view `of`.
pub fn answered<T: Serialize>(of: View<T>, read: &[Event], declared: Vec<DeclaredStage>) -> Value {
    let mut answer = json!(of(read, 0, declared).expect("the records fold"));
    answer["run"] = json!("started");
    answer
}

/// The route the page asks for the meetings on specs and pieces.
pub const ROOM: &str = "/api/console/room";

/// What the built dash over `root` answers of the meetings, and of the one on the spec `spec` where one is
/// named.
pub fn room_of(root: &Path, spec: Option<&str>) -> Value {
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let asked = spec.map(|spec| format!("{ROOM}?spec={}", escaped(spec)));
    json_at(&served, asked.as_deref().unwrap_or(ROOM))
}

/// The messages and marks of the meeting `room` holds, each without its place and its time, which are
/// first held to be those of the record at that place in the log of `root`, in the log's order. Each word
/// a decision leads to stands as its seat and what that seat's turn, at the place named, says, and the turn a
/// seat's record was made in as whose the entry at the place named is and what it is. Each is held
/// to say that it decides something where it is a decision or an answer that says something, and no other.
pub fn told(root: &Path, room: &Value) -> Vec<Value> {
    let log = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    let all = log.read_all(0, Direction::Forward, &Filter::default());
    let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let recorded: BTreeMap<u64, u64> = (all.unwrap().iter())
        .map(|e| (e.position, secs(e.recorded_at)))
        .collect();
    let entries = room["meeting"]["entries"].as_array().unwrap();
    let places: Vec<u64> = entries.iter().map(|e| e["at"].as_u64().unwrap()).collect();
    assert!(places.is_sorted(), "in the order of the log: {places:?}");
    (entries.iter())
        .map(|entry| {
            let mut entry = entry.clone();
            let is_one = entry["kind"] == "decision" || entry["kind"] == "ruling";
            let decides = is_one || entry["answers"]["says"].is_string();
            let row = entry.as_object_mut().unwrap();
            assert_eq!(row.remove("decides"), Some(json!(decides)), "{row:?}");
            let at = row.remove("at").unwrap().as_u64().unwrap();
            let when = row.remove("when").unwrap().as_u64().unwrap();
            assert_eq!(when, recorded[&at], "when the record at {at} was made");
            let open = row.get_mut("open").and_then(Value::as_array_mut);
            for word in open.into_iter().flatten() {
                let mut turns = entries.iter().filter(|e| e["kind"] == "turn");
                let turn = turns.find(|turn| turn["at"] == word["at"]).unwrap();
                assert_eq!(turn["by"], word["seat"], "whose words are led to");
                *word = json!([word["seat"], turn["words"]]);
            }
            if let Some(turn) = row.get_mut("made_in") {
                let led_to = entries.iter().find(|e| e["at"] == *turn).unwrap();
                *turn = json!([led_to["by"], led_to["kind"]]);
            }
            entry
        })
        .collect()
}

/// A seat's turn that says `words`, which make it `says`, as the room is told it.
pub fn turn(seat: &str, says: &str, words: &str) -> Value {
    json!({"by": seat, "kind": "turn", "says": says, "words": words, "earlier_text": null,
        "after_the_end": false})
}

/// `drive` over the open page, with `drawn`, the transcript as each entry's own texts, `meetings`,
/// the list beside it as each one's texts, the one shown after a `>`, `links`, each link within an element, in
/// order, `fold`, what an entry of that list folds, and `pieces`, the line of each piece in it.
pub fn over_the_room(drive: &str) -> String {
    format!(
        r##"
        const list = function(id){{ return document.getElementById(id).kids; }};
        const drawn = function(){{ return list("roomTranscript").map(texts); }};
        const meetings = function(){{ return list("roomList").map(function(li){{
          const shown = li.kids[0].getAttribute("aria-current") === "true";
          return (shown ? [">"] : []).concat(texts(li)); }}); }};
        const links = function(e){{ return e.tagName === "A" ? [e] : e.kids.flatMap(links); }};
        const fold = function(li){{ return li.kids.find(function(e){{ return e.tagName === "DETAILS"; }}); }};
        const pieces = function(li){{ return fold(li).kids.find(function(e){{ return e.tagName === "UL"; }}).kids; }};
        await settle();
        same(askedRoom.length, 2, "asked at its showing and once the stream is open");
        {drive}"##
    )
}
