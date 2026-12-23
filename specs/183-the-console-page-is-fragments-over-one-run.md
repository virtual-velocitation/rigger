# 183 - The console page is fragments over one run

## Goal

The console page is one file (`crates/rigger-dash/src/console.html`) whose seven tabs, dock and
health strip are placeholders, and three things in it stop any later view from being right. A view
has no place of its own. When a new run starts while the page is open, `op_fold_push`
(`crates/console-core/src/lib.rs`) appends its events to the earlier run's, so every fold answers
two runs at once. And `connectStream` listens for the `event` frame alone and `render` runs from
`goTo` alone, so no other frame the server sends reaches the page or redraws it.

This spec makes exactly these true, and nothing else:

1. The served page is the shell plus one fragment per region, and a fragment calls the core and is
   redrawn through one handle the shell exports.
2. The page and its core session hold one run, and begin again at the next `RunStarted`.
3. Every frame the page applies redraws it, through one table of frame kinds.

OUT: every view's drawing (specs 95, 173 to 179, 96 to 98, 182, 186); the `liveness` row of the
table (173); the `progress`, `turn` and `usage` rows and the stream's turn cursor (174).

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179. This spec relies on spec
180 for the stream it reads, whose client half, THE CURSOR, stays spec 174's.

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | its test reads `STATE.run` through `window.rigger.state` |
| 3 | 1, 2 | its redraw runs 1's draws, and its `event` row begins a run by 2 |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `console_page` | `crates/rigger-dash/src/dash.rs` | gains the assembly |
| `callOp`, `STATE`, `render`, `goTo`, `connectStream`, `source.onerror`, `boot` | `crates/rigger-dash/src/console.html` | the shell's script; none is copied |
| `run::current_run` | `crates/rigger-domain/src/run.rs` | the cut of a run's events, now the core session's too |
| `run_page_harness`, `page_script` | `tests/common/served.rs` | runs the page's first script under node, unchanged |

**THE PAGE IS ONE FRAGMENT PER REGION, decided.** `console_page` replaces one marker comment per
region, `<!-- fragment:<name> -->`, in the shell with that region's markup,
`crates/rigger-dash/src/console/<name>.html` (fleet, theater, agents, court, map, plan, brief, dock,
health, statusline). A fragment that draws has a script beside it, `<name>.js`, and `console_page`
splices those scripts at one marker inside the shell's own `<script>`, after `window.rigger` is
assigned and before `boot()`. So the page stays one document with one script, and no external URL.
Each file is embedded with `include_str!`.

The shell exports one object, `window.rigger = {call, state, on}`: `callOp`, `STATE`, and `on(name,
draw)`, which registers a region's draw function. `render` runs the draw of the shown view and of
the regions no tab hides (dock, health, statusline), and a tab click runs `render`. A draw that
throws shows its error in its own region and stops no other. The status line is the first fragment
with a script: its paint leaves `render` for `statusline.js`, registered through `on`.

**ONE RUN, decided.** One rule, stated here and read by every later console spec: the core session
holds one run, and no view filters by run for itself. `op_fold_reset` and `op_fold_push` keep
`run::current_run` of the events they are handed or extend, so a pushed `RunStarted` leaves the
session with that event alone, which is what the server's own slice then holds.

The page does the same through one function, `beginRun()`: it does to each value the page holds at
the base what this table says. `STATE.run` holds every value a later spec keeps for a run (the
declaration, the liveness object, progress, turns, figures), so being a member of it is what clears
it.

| Value | At `beginRun` |
|---|---|
| `STATE.positions` | emptied |
| `STATE.run` | replaced with an empty object |
| `STATE.playing`, `STATE.playTimer` | the replay stops (`stopPlaying`) |
| `STATE.live`, `STATE.cursor`, `STATE.head` | live, both at 0 until the frame or the snapshot that began the run sets them |
| `STATE.selection` | emptied, since it names a unit or a spawn of the earlier run |
| `PALETTE.commands`, `PALETTE.filtered`, `PALETTE.highlight` | emptied and the palette closed (`closePalette`), since its entries name the earlier run's units and spawns |
| `STATE.view`, the theme | kept: a tab and a colour scheme belong to the person, not to a run |

`beginRun` runs before a `RunStarted` frame is pushed, and in the one function `boot` and the
closed-stream re-fetch both fill the page from a snapshot by. `boot` applies the link's position and
selection after that fill, and the re-fetch does the same when the snapshot opens at the position
the page's run opened at, so a dropped stream costs a person neither.

**EVERY FRAME REDRAWS, decided.** The shell holds one table, `FRAMES`, from a frame's kind to the
function that applies the frame to `STATE` and the core. `connectStream` adds one listener per row,
and after a row's function runs `render` at the cursor, which a live page first moves to the head.
So a frame that moves no position redraws the page as a position change does, scrubbed or live. This
spec's one row is `event`. A frame whose position the page already holds changes nothing. A later
spec adds a row and never a listener.

**CONSTRAINTS WALK, decided.**
- empty: a page with no run holds no positions and an empty `STATE.run`, and draws its placeholders.
- repeated: a `RunStarted` frame delivered twice begins the run once, its position being held.
- reverted, DROPPED: a run's events leave the page only at the next `RunStarted` or a re-fetch.
- concurrent: two pages each hold their own session.
- crash-resume: a relaunch that adopts its run records no `RunStarted`, so the page keeps the run.
- cold start: the page draws from the snapshot, then at each frame.
- existing data: a store with no `RunStarted` is held whole, as `run::current_run` answers it.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites the Delivery table of
docs/architecture-addendum-mission-control.md to one row for each console spec committed at its own
tree, which are `specs/84`, `93` to `99`, `180`, `181` and this one, each titled as that file's
first line reads, and replaces the count sentence with one that states no number. A later spec adds
or rewrites its own row in its own document edits, so no criterion here names a spec the tree does
not hold.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE PAGE IS ONE FRAGMENT PER REGION: `console_page` holds each fragment file's
  text in its place and no marker; under node (`run_page_harness`) the status line's registered draw
  runs at a position change and at a tab click, and a draw that throws shows its error in its own
  region while the others run. This criterion OWNS the split, the assembler, `window.rigger`,
  `render`'s choice of draws, the statusline fragment and the Delivery table.
- [ ] a test proves ONE RUN: in `console-core`, a `RunStarted` pushed over an earlier run's events
  leaves `fold_push`'s reply, `scrub_track` and `palette_commands` answering the new run alone, and
  a reset handed two runs keeps the later; and under node a `RunStarted` frame leaves a scrubbed,
  replaying page with an open palette live, with that palette closed and no position, selection,
  palette entry or `STATE.run` member of the earlier run, and a repeat of that frame changes
  nothing. This criterion OWNS the cut in `op_fold_reset` and `op_fold_push`, `beginRun` and
  `STATE.run`.
- [ ] a test proves EVERY FRAME REDRAWS: under node with `EventSource` stubbed, an `event` frame
  reaches the core and runs the shown region's draw at the head on a live page and at the unmoved
  cursor on a scrubbed one. This criterion OWNS `FRAMES` and `connectStream`'s listeners.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `console_route_serves_the_shell_page_with_mock_regions_and_both_theme_token_blocks`, `console_route_never_references_an_external_url` | `crates/rigger-dash/src/dash.rs` | keep: they read the assembled page |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 1 corrects the agents placeholder to spec 174 and the dock's to 175; each later spec drops its own row |
| `the_served_console_page_recovers_from_a_closed_stream_by_refetching_the_snapshot` | `tests/console_position_model_periphery.rs` | keeps |

## Before launch (operator)

1. Specs 99, 180 and 181 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
