# 195 - The dash's actions take a token only its owner can read

## Goal

Spec 172, which lands next, makes the console's buttons act. The dash tells its owner from any other
caller by nothing: every request from this machine's loopback passes `is_loopback_host`
(`crates/rigger-dash/src/dash.rs`), whatever account or page sent it. A secret in the snapshot would
not help, since any of them can read the snapshot, and one in a file would be in whatever an agent
of the owner's account prints.

This spec makes exactly these true, and nothing else:

1. A request to the dash's action paths is refused unless it presents a token the dash's owner has
   allowed.
2. The owner allows a browser's token by one command, `rigger dash --allow <code>`, with the code
   the page shows, once for a browser profile, a project and an address: reloads, new tabs, a
   browser's restart and the dash's own ask for nothing more.
3. The token is made in the browser and is in no file rigger writes, printed line, argument list or
   answer, and what rigger keeps of it cannot stand in for it.
4. No other page holds the console in a frame.

OUT: every action and what a button does (spec 172), so the buttons stay `disabled` on every page
until it lands; any check on a read, which stays as open as it is; a password, an account or a dash
on another machine. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98,
177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 195 relies on | What spec 195 changes in it |
|---|---|---|
| 183, 176 | the shell; the stream's `open` and its `heartbeat` frame | nothing |
| 175, 192 | the dock fragment and the Fleet inbox, their entries | each gains one line over its entries |
| 196 | the function that addresses a fetch to the page's project | nothing: a token is the dash's, so its request goes without an instance |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | its test makes the file 2's command makes |
| 2 | 1 | the command is proved by a dash that takes its file |
| 3 | none | |
| 4 | 1, 2 | the page shows 1's code and names 2's command |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `store_to_read_in` over `Site::here` | `src/cli/dashboard.rs`, `src/cli/mod.rs` | the one resolver of the store directory, for the dash and for the command |
| `inside_a_run` | `src/cli/relaunch.rs` | where the two flags are refused |
| `ring`, which `rigger-process` and `rigger-conductor` depend on | their `Cargo.toml` | SHA-256, by `ring::digest` |
| `write_atomic`, `WriteLock` | `crates/rigger-store/src/format.rs` | how the list is replaced whole, by one writer at a time |
| `RUNTIME_IGNORES` | `src/cli/setup.rs` | the files git is told to ignore |

**THE TOKEN AND ITS CODE, decided.** A token is 32 lower-case hexadecimal digits that the page makes
with `crypto.getRandomValues` and sends in the `X-Rigger-Action` header of a POST to an action path,
and nowhere else. A token the dash has not allowed waits: it is given a code, 12 hexadecimal digits
of a new `uuid`, the binary's dependency already. The dash holds the waiting tokens in memory alone,
at most 64, the one that asked longest ago going first. The code says nothing of the token, so it is
no secret.

The owner is whoever can write the store directory, since that account can already write the log and
the commands the workflow runs. So the owner allows a token by making one empty file there,
`dash-allow-<code>`. When a waiting token asks again, the dash looks for the file of that token's
code and no other; when it is there, the token is allowed and the file removed. There is nothing to
find: a page shows a code, the dash that gave it is the one that looks for it, and no other dash
knows it.

**WHAT IS REMEMBERED, decided.** `dash-allowed` in the store directory is the list of what was
allowed: one line per token, its SHA-256 in 64 lower-case hexadecimal digits, the latest last, 32 at
most, the first going when one more comes. A token is 128 random bits, so its digest leads back to
nothing, and a digest presented as a token is no token's form: an agent or another account that
reads the file, prints it or records it has nothing that acts. The dash looks for the code's file,
adds the line and then removes the file under one `WriteLock` on `dash-allow.lock` there, the list
replaced by `write_atomic`. It reads the list at each POST to an action path and keeps none of it,
so its own restart loses nothing and every dash of the store, on whatever port, reads the same one.

No file is the empty list. One that cannot be read, or holds a line of another form or more than 32,
allows nothing, and the 403 says so; so does a store directory that cannot be written, when a code's
file stands there and the line cannot be added, the token waiting on. A list that can be read goes
on allowing what it holds in a directory that cannot be written.

The dash resolves the store directory at each such read, as the command does, from the directory it
was started in, so one that started before its store existed finds it once it does.

What this leaves is said here. An agent runs in the owner's account and could allow a token of its
own, as it can already run the verbs; it cannot print one it finds, there being none in a file of
rigger's, a log, a terminal, an argument list, an answer, a frame or an export. And a browser hands
what it keeps for an address to whatever serves that address: a program of another account that
takes the dash's port while no dash is there, and that the person's browser then has open, can learn
the token and use it once a dash of that store is back. That is the price of a browser that is
remembered; `rigger dash --forget` ends it.

**THE COMMAND, decided.** `rigger dash --allow <code>` makes that file in the store directory of the
project it is run in, starts no dash, and prints `allowed: the page acts within 15 s`. `rigger dash
--forget` removes the list, under its lock and whatever it holds, with every code's file, and prints
`forgotten: every browser asks again`; the next POST of an open page is then refused. Each takes no
other flag beside it, is refused, changing nothing, in a project with no store and inside a run's
own spawn or gate, and fails with the error of a directory it cannot write. `--allow` is refused too
for a code that is not 12 lower-case hexadecimal digits. A code no token waits on leaves a file no
dash looks for; `--allow` first removes each code's file, and each `.dash-allowed.*.tmp` a dead
writer left, older than a day. `.rigger/dash-allow*` and `.rigger/.dash-allowed.*` join
`RUNTIME_IGNORES` and this repository's `.gitignore`.

**THE CHECK, decided.** The dash's action paths are those under `/api/actions/`. A POST to one is
answered on a thread of its own, as a stream is, its body read through the reader that read its
head, in this order:
- the loopback `Host` check every request passes;
- 403 `another page's request` when an `Origin` is there and is not `http://` and that `Host`, or
  when any of `Origin`, `Host` and `X-Rigger-Action` is there twice, whatever the token;
- 403 unless its `X-Rigger-Action` header is a token whose digest the list holds. The text for a
  waiting token is `run rigger dash --allow <code> in <directory>`, the directory the dash was
  started in; `this dash takes no action: <why>` when no store directory is there or it cannot be
  written, and for a list that cannot be read, which adds `; run rigger dash --forget in
  <directory>`; and `no token` for a header that is missing or no token's form;
- 415 unless its body is `application/json`, 413 past 64 KiB, 400 unless its `Content-Length` is a
  number and its body is one object, each status with its own phrase in `Response::reason`;
- the path's answer. Here `/api/actions/token` answers 200 `{}`, which says the token is allowed,
  and any other 404 `no such action`. Spec 172 adds its own.

A refused POST's body is read, to that bound and for 2 s at most, before the connection closes, so
its answer arrives. Any other method on these paths, a preflight among them, answers 405, as does a
POST to any other path, as now. `serve_on` and `handle_conn` take one more value, the owner's list
and the look for a code's file, implemented at the composition root (`src/cli/dashboard.rs`).

**THE FRAME HEADERS, decided.** Every page the dash serves carries `Content-Security-Policy:
frame-ancestors 'none'` and `X-Frame-Options: DENY`, so no other page holds the console in a frame
for a lured click. An editor's panel that shows a local address in a frame loses it, which is
accepted: a browser opens it.

**THE PAGE, decided.** The page keeps its token in `localStorage`, under `rigger.action-token`,
which a browser keeps for one address, the port with it, shares among its tabs and holds over a
restart. Each request reads it from there; a page that finds none writes a new one and reads again,
so two tabs that start at once end with the one written last. A private window has a storage of its
own that ends with it, and cleared storage is an empty one: each means a new token and a new code.
Where the storage is refused the token is the page's, for its life. The token is the browser's at
that address and not a project's: when a dash of another project serves there it is a token that
waits, with a code of its own, and the first project's list still holds it.

A tab holds a token once the dash has answered 200 to it. It posts `/api/actions/token` as it loads
and each time its stream opens, and, while the token waits, at each `heartbeat` frame and when the
window gains the focus, which it does as the person comes back from the terminal. A 200 makes the
token held; a 403 to it, an action's among them, makes it wait again, unchanged; a request that gets
no answer changes nothing, and the answer to an earlier request than the last is dropped. It sends
the header on a POST to an action path and on no other request.

While the tab holds none and an answer has come, the dock and the inbox each say once, over their
entries, when one of them has a button, `To act from this page, <text>`, the 403's text: `To act
from this page, run rigger dash --allow <code> in <directory>`. For a text that begins `this dash`
the line is that text alone.

**CONSTRAINTS WALK, decided.**
- empty: with no button in the dock or the inbox the line is not drawn; with no list every token
  waits.
- repeated: a code used twice allows once: the second file is one no dash looks for, which `--allow`
  removes a day on. A waiting token that asks again keeps its code, and a token allowed again after
  a `--forget` has one line.
- reverted: `--forget` takes back every browser's; a dash that ends takes its waiting tokens with
  it, which get new codes from the next.
- DROPPED: a code that names no waiting token, mistyped or from before the dash's restart, allows
  nothing, and the page still shows its own; a browser the bound pushed out waits again.
- concurrent: two tabs racing with one token have one code, and one allowing serves both, the second
  request reading, under the lock, the line the first added; two dashes on one store each look for
  their own codes' files and add to one list in turn; a caller that sends many tokens can push a
  waiting one out, which then gets a new code as it asks again, and never an allowed one.
- crash-resume: a dash that dies after it adds the line and before it removes the file has allowed
  the token, and the file is one no dash looks for.
- cold start: before its first answer a tab holds no token and draws no line; a page on a store that
  cannot be read asks the same.
- existing data: a list that is missing, unreadable or corrupt, and a directory that is read-only,
  are as WHAT IS REMEMBERED decides, and end no dash; a project set up before this spec gains the
  ignore lines at its next `rigger setup`.

**DOCUMENT EDITS, decided.** Criterion 2 adds the two flags to docs/architecture.md section 7 and to
the usage entry of `dash`. Criterion 1 corrects the docs in `dash.rs` that say the dash answers GET
alone, its 405 text among them, and the one that keeps a place in the snapshot for a token, and in
docs/architecture-addendum-mission-control.md strikes the action token from section 5's snapshot,
adds `POST /api/actions/token` there, puts the check in place of section 7's token, and adds this
spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no crate new to `Cargo.lock`; no call that differs by
  OS.
- Read-only over the repository and the store. What is written is the code's empty file, by the
  command, and the list with its lock; what is deleted is those files.
- The served page holds no fold, and inserts every string an answer holds as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE TOKEN AND ITS CODE, WHAT IS REMEMBERED and THE CHECK over a real socket: a
  new token gets 403 with a code, the same code when it asks again, and 200 once that code's file
  stands in the store directory, the file gone after and the list holding its SHA-256, a known
  digest for a known token; two requests at once with that token add one line; a dash started again,
  and one on another port of that store, answer it 200 at once; the digest sent as a token, another
  waiting token's file and a file of no code allow nothing; the 65th waiting token pushes out the
  first and the 33rd allowed one the oldest line; a list with a line of another form, one that is a
  directory and one that cannot be read each answer 403 with their text to a token they allowed, the
  dash serving on; a store directory that cannot be written keeps an allowed token acting and a new
  one waiting, with its text; a dash started before its store finds the file once both are there; an
  allowed token with an `Origin` of another site or another port, one with a header twice, a missing
  header, a wrong one of the same length and a shorter one get 403; a wrong content type, a body too
  long, one with no length and one that is no object get their status, an unknown action 404 and a
  preflight 405; and no answer, frame, file or line the dash makes holds a token. This criterion
  OWNS the tokens, their codes, the list, the look for a file and the action paths' check.
- [ ] a test proves THE COMMAND: `rigger dash --allow` with the code a served dash answered makes
  that dash allow the token, run from the project and from a subdirectory of it; `--forget` makes it
  refused at its next POST, over a corrupt list too; each is refused, and changes no file, with
  `--port` beside it, in a project with no store, which it leaves without one, and inside a run's
  spawn, and `--allow` for `../x` and for a code in capitals or too short; `--allow` removes a file
  of its form two days old and none of an hour; and git ignores the files. This criterion OWNS the
  two flags and the ignore lines.
- [ ] a test proves THE FRAME HEADERS: each page the dash serves, over a real socket, carries the
  two. This criterion OWNS the two headers.
- [ ] a test proves THE PAGE: under node a page with no token in `localStorage` makes one and asks
  at load, at each stream's opening, and while it waits at each `heartbeat` and at a focus; a 200
  ends the asking; a reload and a second tab ask with the same one, and two tabs that each wrote one
  end with one; an empty storage makes a new one and a storage that throws keeps it for the page; a
  403, an action's too, makes the token wait and leaves it as it is, and a late answer to an earlier
  request changes nothing; no request but an action path's POST carries the header, and the token's
  carries no instance; and the dock and the inbox draw the line once each, its text inserted as
  text, over an entry with a button in a tab that holds none, and not before an answer, nor in a tab
  that holds the token, nor over entries with no button. This criterion OWNS the page's token and
  the line.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `a_new_project_ignores_riggers_runtime_files_by_class_and_keeps_its_configuration` | `src/cli/setup.rs` | criterion 2: gains the file's row |
| `a_post_over_a_real_socket_is_refused_without_touching_the_store`, `the_graph_route_is_read_only_a_non_get_is_405`, `no_mutating_endpoint_exists` | `crates/rigger-dash/src/dash.rs` | keep: no path of theirs is an action path |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 1: hands an empty list and a look that finds no file |
| the node tests that load the shell over stubbed fetches | where specs 183, 175, 192 and 196 put them | criterion 4: their stub answers the token's POST, their assertions unchanged |

## Before launch (operator)

1. Spec 192 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
