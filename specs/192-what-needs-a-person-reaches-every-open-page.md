# 192 - What needs a person reaches every open page

Spec 322 replaces the `since` rows of this spec's deferred gate, heartbeat, idle and release-ready
kinds. Left here: the frame across projects, the inbox and notifications.

## Goal

The dock (spec 175) says what a run needs of a person, and the Fleet (97) shows how the machine's
projects stand, but a project that escalates, is held or is ready to release is still seen only by
someone who opens it. A person on another page, or in another tab, is told nothing.

This spec makes exactly these true, and nothing else:

1. Every open page of the console receives what needs a person on each listed project, whatever
   project it shows and whether or not that project's store can be read.
2. The Fleet tab shows them as one inbox, and its label their count on every tab.
3. With consent, each entry that enters is one browser notification.

OUT: what a button performs (spec 172); a notification channel other than the browser's; a project
on another machine; being told by a dash that has ended: `rigger run` starts a dash that lives as
long as its run (docs/architecture.md, section 7), so what enters as that run ends is promised on a
page of a `rigger dash` a person starts. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98,
177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 192 relies on | What spec 192 changes in it |
|---|---|---|
| 183 | `FRAMES`, `connectStream` | `FRAMES` gains the `attention` row |
| 175, 193 | the dock's Needs you entries, their buttons and their markup, the details that hold an `{age}` part; `words` | an entry gains `run`, `subject` and `since` |
| 197 | `console::frontier` and its last move, `deferred_owed` | nothing |
| 176 | the snapshot's repeated fetch, the `heartbeat` frame, the page's `dash` signal | while the snapshot fails the page holds a stream of this spec's frame |
| 196 | `read_retained`, a project's name and id, the read of the dash's own project, the snapshot's 5 s, the `project` and `projects` the page keeps | nothing |
| 97 | the provider that reads a project and its time limit, the `ItemLanded` record, the fleet fragment | the strip, the cards and the dock's sections gain what the drawing has of attention; the Fleet tab's label a count |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the inbox draws 1's frame |
| 3 | 1, 2 | consent is asked in 2's inbox, over 1's frame |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `serve_console_stream`, its heartbeat tick | `crates/rigger-dash/src/dash.rs` | when the frame is due |
| `--exit-on-stdin-close` | `src/cli/dashboard.rs` | how a dash knows it ends with its run |

**THE FRAME, decided.** The stream gains one frame, `attention`: `{now_ms, ends_with_run,
projects}`. `ends_with_run` is whether this dash was started with `--exit-on-stdin-close`.
`projects` is the snapshot's list (spec 196), the dash's own project first when it is in no entry,
each with its registry id, or none, its name, its root, whether it is live and its heartbeat's
second, and `entries`: the Needs you entries its own dock holds at the head, with their buttons. Two
differences keep it true across projects:
- the release-ready entry is left out while `console::deferred_owed` (spec 197) answers a gate, as
  the project's card leaves it out, so it enters when the last one passes; and when the log holds
  the run's `ItemLanded` record (spec 97), so work known to be landed is not asked for again;
- a project whose store cannot be read or did not answer has one entry, `store unreachable`, its
  detail the error, with no button.

What is read of a project is its latest run alone: its events, its liveness, its run branch and base
and its declaration, by the provider the Fleet reads through, under its limit, and the projects side
by side, so one that is slow delays the frame by that limit and no more. The dash's own project,
known by its root as spec 196 knows it, is read by the read its own page has, listed or not, so its
store is the one its dock reads.

One thread of the dash makes the frame, on a tick of 15 s while a stream is open, and each stream
sends the latest one at its opening, one made then when the latest is older than the tick, and after
that each that differs from the last it sent in anything but `now_ms` and the seconds of heartbeats.
An age travels as the second it counts from, so a standing entry sends nothing as it ages, and one
whose detail or buttons change is sent. A project's fold that fails is that project's `store
unreachable`, and the thread goes on. A stream opened from a position reads its run before its
header, to choose 200 or 410, and that stays: it may hold the opening for the 5 s of spec 196's
limit and no longer. After its header it reads its own run on one more thread and writes `attention`
and `heartbeat` while that read is out. So on an open stream a store that is slow, the page's own
too, holds back neither frame, and the open pages read each store once a tick.

An entry's identity is its project's root, made canonical, its run id, its kind, its subject, which
is the unit it names, the spawn of a stale heartbeat, the gate of a failed deferred gate, or `run`,
and `since`, the recorded time its condition began: criterion 1 adds that field, `run` and `subject`
where each entry is made.

| Kind | `since`, the time of |
|---|---|
| held | the hold's first `RunHeld` |
| escalated, spec defect | the unit's latest `UnitEscalated` |
| deferred gate failed | its first `DeferredGateFailed` |
| manual review | the unit's latest `ManualReview` |
| reject recurrence | the `UnitFailed` that brought the unit to the bound, since its last green |
| heartbeat stale | the spawn's last beat, or its `SpawnRequested` with none |
| frontier idle | the frontier's last move |
| release-ready | the latest `UnitIntegrated`, or the later pass of a deferred gate |
| store unreachable | none |

`/api/console/stream?only=attention` sends this frame and `heartbeat` alone and reads no run. While
its snapshot fails (spec 176), a store that never answers among the causes since spec 196 answers
its 500 after 5 s, the page holds that stream, and closes it when the snapshot answers and the run's
own opens. That stream drives the page's `dash` signal (spec 176) as the run's does.

**THE INBOX, decided.** The page keeps the latest frame outside `STATE.run`, since it is no one
run's, and takes `projects` from it as it does from a `heartbeat` (spec 196), whichever has the
later `now_ms`. From it alone it draws the strip's `Needs you` count, each card's `<n> needs you`,
the count after the Fleet tab's label, which no tab hides and which is left out at zero, and the
inbox: one item per entry, in the list's order, headed by its project, with its directory for two of
one name, in the dock's markup with its buttons, or `Nothing needs a human anywhere.` Every button
is drawn `disabled` with its command as its title, as the dock's are; spec 172, the console's
buttons act, makes them act. With `ends_with_run` the inbox ends in `This page's server ends with
its run. Start rigger dash to be told afterwards.` While the Fleet tab is shown the dock holds the
drawing's second section too, `Attention routing`, with the drawing's sentence.

**THE NOTIFICATIONS, decided.** The tab keeps, for each project the latest frame lists, `{read,
unreachable}`: the identities of the last frame in which its store was read, none before the first,
and whether `store unreachable` stands. `console::entered(kept, frame)`, a facet of `view`, answers
`{entered, kept}`: the entries to notify and what to keep next. A project whose store was read
enters each identity `read` does not hold, and `read` becomes the frame's, but for the first read of
a project that was unreachable and never read before in this tab: whenever it was listed, that one
enters nothing, since what it holds may have stood for days; a project that was not read keeps its
`read`, and enters its one entry only when `unreachable` did not stand; a project the frame does not
list is dropped from what is kept. The page shows one notification for each, in the list's order:
the project, the entry's title, and its first button's label when it has one, tagged by its
identity, with `renotify`, so one that enters again alerts again; with its directory for two of one
name. A click on it brings the page to the front and opens that project's console. The first frame a
tab ever receives notifies nothing. A tab keeps `kept` in its session storage, so a stream that
reconnects, a reload and a change of project each compare with them: what entered meanwhile is
notified once and what stood already never again. The inbox asks for consent once, by a button,
since a browser grants it only to a click; a prompt closed with no choice leaves the button, and
with consent refused or unavailable it says once that notifications are off.

**CONSTRAINTS WALK, decided.**
- empty: with no project listed the frame holds the dash's own alone.
- repeated: an entry that stands through many ticks is sent once and notified once; the same kind
  and unit on two projects, or in two runs of one, are two entries, and so are two stale spawns of
  one unit.
- reverted: an entry that leaves drops out of the next frame; one that comes back, a unit that
  escalates again after its resume while no frame reached the tab among them, has a later `since`
  and so is entered anew.
- DROPPED: a project past the two days, or whose directory is gone, leaves the frame with its
  entries, and what the tab kept of it goes; listed again, its entries enter, unless its store
  cannot be read then, when its first good read enters nothing.
- concurrent: two open pages of one dash each notify under one tag per entry, so the browser shows
  one while it stands; pages of two dashes, at two ports, each ask for consent and each notify.
- crash-resume: a dead driver's run gains its `frontier idle` entry on the tick after the bound; a
  dash that restarts sends its frame at the stream's opening.
- cold start: the inbox reads `reading the projects` until the first frame has come, and its empty
  sentence only then.
- existing data: a run of an older binary has the entries its log answers.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 1 rewrites
section 5's `attention` frame, and criterion 2 section 6.7's inbox and its routing, and adds this
spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; one new frame, no route.
- Read-only over every repository and store: a read creates no store and appends no event.
- The served page holds no fold, and inserts every string a frame answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE FRAME: over a real socket and three projects, one release-ready, one held
  and one whose store is no database, a stream sends the entries on opening and nothing while they
  stand and age; one frame when one enters, when one leaves, when the detail of a standing one
  changes, when a store stops answering and when a project goes quiet; the release-ready entry is
  absent while a deferred gate is owed, enters as it passes and goes once its log holds an
  `ItemLanded`; a project whose fold fails has its `store unreachable` and the others their entries;
  a store that never answers delays no `event` frame, and the page's own, never answering, delays no
  `attention` and no `heartbeat` on an open stream, and a reconnect by 5 s at most; each kind's
  `since` is the table's, a unit that escalates twice having two; the dash's own project is read
  through the dash's own environment when a registry entry lists it too; unlisted, it is in the
  frame; and `only=attention` answers for an instance whose run cannot be read. This criterion OWNS
  the `attention` frame, the thread that makes it, an entry's `run`, `subject` and `since`, and the
  parameter.
- [ ] a test proves THE INBOX: under node the inbox, the strip's count, a card's and the tab label's
  read the frame, on a page whose snapshot fails too, which holds the `only=attention` stream until
  the snapshot answers; two projects of one name show their directories; an entry's age moves with a
  `heartbeat`, whose `now_ms` spec 196 gives it; the empty sentence and the line of a dash that ends
  with its run show as stated; and a detail holding `<img src=x onerror=alert(1)>` is text. This
  criterion OWNS the `FRAMES` row, the page's choice of stream, the inbox, the counts and the dock's
  second section.
- [ ] a test proves THE NOTIFICATIONS: `console::entered` answers a table (one that enters, one that
  stands, a second run's of the same kind and unit, a second hold, a second escalation of one unit,
  a project unreadable for one frame and for three, one unreadable in the first frame and one first
  listed later and unreadable, each then read, a project that leaves the list and returns, and what
  is kept after each); and under node a tab's first frame notifies nothing, an entry that enters
  notifies once, one with no button shows its title alone, a reconnect and a change of project each
  notify what entered meanwhile, a click opens the entry's project, and a refused consent shows its
  line once and no notification. This criterion OWNS `console::entered`, the consent and the
  notifications.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests that take the next frame after connecting | `tests/dash_console_stream_periphery.rs` | criterion 1: read past the `attention` frame, their assertions unchanged |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 1: hands the maker of a frame with no project |
| the tests of the entries of specs 175 and 197 | where those specs put them | criterion 1: gain `run`, `subject` and `since`, their assertions unchanged |

## Before launch (operator)

1. Spec 97 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
