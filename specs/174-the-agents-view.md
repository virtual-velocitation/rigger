# 174 - The Agents view

Spec 324 replaces this spec. Nothing is left here to build.

## Goal

A person who sees a stale or failing card on the Theater cannot open that agent. The console's
Agents tab is a placeholder, though spec 99 records each spawn's turns and spec 180 serves them; the
page's stream client (`connectStream`, `crates/rigger-dash/src/console.html`) opens with no turn
cursor and drops every progress line.

This spec makes exactly these true, and nothing else:

1. The core answers the run's spawns as a list, and one spawn as a header and two ordered lists, its
   transcript and its events, at a position.
2. The page's stream carries each progress line, turn and figure of the run shown, keeps the turn
   cursor spec 180 states, and follows the open spawn.
3. The Agents page draws the list, the spawn and its unit's diff, and a spawn opens there by one
   function from a card, the list, the palette and a link.

OUT: any write route; the cards (spec 173); the code endpoint (185); the Courtroom's code pane (96);
the health strip's `store` signal (176). The visual contract is the planned side of
`docs/design/mission-control-mock.html`.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 174 relies on | What spec 174 changes in it |
|---|---|---|
| 99 | `TranscriptTurn`, its closed block kinds and its indexes | nothing |
| 180 | the transcript route and `TRANSCRIPT_PAGE`; `spawn_turns` and `turn_head`; the stream's `turn_since` and `follow`, its `turn` and `usage` frames; `progress::SpawnUsage::figure`; THE CURSOR's duties, which it hands to this spec | nothing |
| 183 | the agents fragment, `window.rigger`, the one run the session and `STATE.run` hold, `FRAMES` and its redraw | `FRAMES` gains the `progress`, `turn` and `usage` rows; the shell's `connectStream`, hash and palette (criterion 2) |
| 95 | the rule for a unit's criterion | nothing |
| 173 | the wire's `meta.spawn`; `spawn::working`; `SpawnRequest.agent`; `STATE.run.liveness` and VIEW INPUTS; the theater's cards | a card gains its click |
| 185 | `GET /api/code?unit=<id>`, its answer and the texts of its 400 and 404 | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | `openSpawn` asks 1's view whether the id is a spawn of the run |
| 3 | 1, 2 | it draws 1's views over the state 2 keeps |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `spawn::ended_by`, `SpawnResult::is_error` | `crates/rigger-domain/src/spawn.rs` | whether and how a spawn ended |
| `connectStream`, `boot`, `source.onerror`, `parseHash`, `updateHash`, `runPaletteCommand` | `crates/rigger-dash/src/console.html` | the stream client, the link and the palette |

**THE AGENT MODEL, decided.** Both views fold the events up to the position they are given (spec
95), never the session's ambient state; the session holds one run (spec 183), so neither filters by
run.

`view("agents", {position})` answers the run's spawns grouped by unit, newest request first, each
with its id, persona and state: working (`spawn::working`), failed (its `ended_by` result is
`is_error`) or done.

`view("agent", {position, spawn, turns, progress, usage, liveness})` answers `null` for an id no
`SpawnRequested` of those events names, so a link from another run selects nothing. A request with
no recorded `agent` takes `lens_agent_of`, else its role token, as persona. Otherwise:
- the header (THE AGENTS PAGE);
- the transcript, in the progress store's order: the prompt turn, with the persona, the unit's
  criterion and the prompt the request recorded behind a disclosure, byte for byte, or `no prompt
  recorded`; one turn per `TranscriptTurn`, by launch; and each `AgentProgress` line of the spawn as
  a highlighted turn at its time. A spawn with no turns shows `no transcript recorded`. Below the
  head the list holds the records up to the time of the event at the position;
- the events, in the run stream's order: each `ReviewFinding` and `DecisionMade` whose `meta.spawn`
  is the spawn, at its time, a finding with its summary and what it is `about` as recorded text; the
  diff reference, which names the unit and decides nothing, since whether there is a change to show
  is spec 185's answer, `no commit recorded yet` among its texts; and the result turn: the
  `SpawnResult` output and `meta.turns`, with the spawn's figure, or the result's `error` for a
  failed spawn. A working spawn has no result turn.

The two lists are never merged: the two stores' positions are not comparable, and the wire's times
are whole seconds. The diff is the unit's, one per unit, since a speculation's candidates share the
unit's records.

A turn draws by the kind of its recorded blocks alone; no tool name, command or output is given a
meaning:

| Block | Drawn as |
|---|---|
| `text` | paragraphs |
| `tool_call` | a chip with its `name`, and its `input` as one line per key, a string verbatim |
| `tool_result` | a terminal block of `content`, then `<omitted> bytes left out` and `tail` when capped, marked failed when `is_error` |
| `thinking` | `thinking · <bytes> bytes` |
| `compact` | a marked line with its token counts |
| `other` | its `type` |

A turn with a `parent` is indented under a `sub-agent` mark.

**THE FIGURE AT A POSITION, decided.** A spawn has one token figure, `SpawnUsage::figure`, which the
page reads from the snapshot's `spawn_turns[].usage` and the `usage` frame, never from an event. The
page keeps `STATE.run.usage`, each spawn's latest. `console::figure_at(events, usage, spawn, live)`
answers the figure's four counts summed when `ended_by` answers a result among `events` or `live`
holds, and none otherwise: the figure describes the head. A working spawn's is a lower bound (spec
180). Every token sum the console shows is a sum of this one figure (specs 176, 96 and 97).

**THE PAGE'S STREAM, decided.** The stream client is spec 183's `connectStream` and its `FRAMES`
table; this spec adds three rows and the turn cursor, and it alone sets `turn_since` and `follow`.
Specs 176, 96 and 97 read the `usage` it feeds and build no cursor. The page keeps `progress`,
`turns` and `usage` in `STATE.run`, so a run that begins clears them, and each frame redraws by
183's rule.
- Progress. `STATE.run.progress` is the snapshot's list, and the `progress` row adds a line whose
  position it does not hold. The stream opens with `progress_since` at the highest it holds, or the
  snapshot's `progress_head`. A `progress` frame needs no run: the server reads the progress of the
  run its events name and writes a poll's `event` frames first, so a new run's line follows the
  `RunStarted` that cleared the old run's.
- The cursor. `connectStream` gains `&turn_since=<cursor>`, and `&follow=<spawn>` while a spawn is
  followed, each value through `encodeURIComponent`, and closes the stream it replaces. The cursor
  is the snapshot's `turn_head`, raised to the highest `position` of any `usage` frame applied or
  held, never the transcript route's `next`; it is kept outside `STATE.run`, the turn store's
  positions rising across runs. `boot` opens at it with no `follow`. The closed-stream re-fetch
  takes the new snapshot's `turn_head` and `spawn_turns` as it takes `head`, reopens at the new
  cursor, then opens the open spawn again when the run is the one shown.
- The order. To follow a spawn the page fixes the cursor, reopens with `follow` and `turn_since` at
  it, and only then walks the transcript route from 0 by `next` to an empty page; so every turn at
  or before the cursor is in the walk and every later one a frame. Following another spawn does the
  same; following none reopens at the cursor without `follow`. Closing the open spawn ends its walk.
  A page of an ended walk, or of one that is not the latest started, is dropped, and a page whose
  `run_id` is not the run shown is dropped and ends its walk; each page kept redraws, and until the
  walk ends the view reads `transcript not read yet`.
- Repeats. A `turn` frame whose key (`run`, `spawn`, `launch`, `index`) the page holds is dropped,
  whether the walk or a browser's own reconnect brought it first; a `usage` frame sets its spawn's
  figure whole.
- Another run. Spec 180 writes a poll's `turn` and `usage` frames before its `event` frames, so one
  can precede its run's start. A frame whose `run` is not the run shown, the latest `RunStarted`'s
  the page holds, is held under its run, outside `STATE.run`. When a `RunStarted` begins a run, by
  183's `beginRun`, the page closes the open spawn, which was the old run's even under the same id,
  clearing the selection, the link and the follow with it; applies the frames held under the new
  run; and drops those of every other.

`openSpawn(id)`, in the shell beside the state it sets, is the one way a spawn opens: it selects the
spawn, shows the Agents view, writes the link and, for a working spawn, follows it by The order,
else follows none and walks its transcript. The palette's `agent` command and a restored link call
it, the last once `boot` has applied the link's position. The link holds the id percent-encoded
(`#/agents/u1%2Fimplementer%230`) and `parseHash` decodes it, keeping a segment that does not decode
as written. An id the view answers `null` for opens nothing and reads `no such agent in this run`.

**THE AGENTS PAGE, decided.** The agents fragment draws the two views. `window.rigger` gains `open`,
the shell's `openSpawn`, which a click on a list entry and on a Theater card call.
- The header carries the spawn id, the persona, and `done · <duration>`, `failed · <duration>` or
  `working · <age since last turn>`; the age is taken at the head alone, against `now_ms`, from the
  latest turn or with none the request, and never reads below zero; and `<N>k tok`, N the thousands
  of `console::figure_at`, left out where it answers none. A stale entry (spec 173) marks it stale.
- `Follow live` keeps the newest turn in view and starts on for a followed spawn; off, the view
  holds its scroll. A redraw keeps an open disclosure and the code pane; opening another spawn
  resets both.
- The diff reference opens the code pane under the lists, with the endpoint's changes, each headed
  by its range, `no file changed` for one with no file, or the text of its 404 or 400, so the pane
  is never blank. It shows the unit's change at the head whatever the scrub position, and says so
  below the head. It draws the answer to its latest request alone.
- Everything drawn is untrusted: a prompt, a turn, a finding and a diff are what agents and the
  pages they fetched wrote. The views answer data and never markup, and the page puts every string
  in place with `textContent` on elements it creates, never `innerHTML`.

**CONSTRAINTS WALK, decided.**
- empty: a run with no spawns shows an empty list; an agent with no turns its prompt turn.
- repeated: a turn delivered twice is one turn; a request recorded once per spawn gives one header.
- reverted, DROPPED: a reverted unit's records stay in the lists at the positions that hold them;
  its diff is spec 185's answer.
- concurrent: two pages following one spawn each receive every `turn` frame.
- crash-resume: a relaunched spawn shows its turns under each launch in order; a spawn re-run after
  a liveness fault is working and is followed.
- cold start: a link to a working spawn follows it.
- existing data: a run recorded before spec 99 shows no turns, and each ended spawn its result's
  figure. Critics of a `rigger critique` session are in another store and never listed.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites docs/architecture-addendum-mission-control.md
section 6.2's turn, diff, finding, result and gate-evidence entries to the two lists and the block
table and adds this spec's row to the Delivery table; gate evidence is the theater's (186).

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold: every figure on it comes from a core view.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE AGENT MODEL: over recorded streams and turns, `view("agents", ..)` answers
  the groups, order and states, and `view("agent", ..)` the header and the two lists with each block
  kind of the table, an error result, a faulted spawn re-running, a position before the result, an
  absent prompt and transcript, and `null` for an id no request names; `console::figure_at` answers
  at the head, after the result and before it. This criterion OWNS both views and
  `console::figure_at`.
- [ ] a test proves THE PAGE'S STREAM: under node (`run_page_harness`, `fetch` and `EventSource`
  stubbed), the stream opens at the snapshot's `turn_head`, then at the highest `usage` position,
  never a page's `next`, and at the new snapshot's after a closed stream; the palette's command and
  a restored link follow a working spawn, which fixes the cursor, reopens at the exact encoded URL,
  then walks, so a turn appended between the two shows once; a repeated `turn` or `progress` frame
  is dropped; frames of another run are held until its `RunStarted` arrives, then applied, with
  every figure, turn, progress line and held frame of any other run dropped and the open spawn
  closed; a transcript page of another run is dropped; and an id of another run opens nothing. This
  criterion OWNS the three rows, `connectStream`'s cursor, `turn_since`, `follow` and
  `progress_since`, the page's `progress`, `turns`, `usage` and held frames, `openSpawn`, the
  encoded link and the palette's call.
- [ ] a test proves THE AGENTS PAGE: under node, a card and a list entry each open a working spawn;
  the page draws the list, the header, `Follow live`, a turn a `turn` frame alone brought, and the
  code pane, a 404's text among them; and a turn, a tool result, a finding and a diff line each
  holding `<img src=x onerror=alert(1)>` and `</script>` appear as text, with no `img` element
  created. This criterion OWNS the agents fragment, `window.rigger.open`, the card's click and the
  code pane.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `the_served_console_page_recovers_from_a_closed_stream_by_refetching_the_snapshot` | `tests/console_position_model_periphery.rs` | keeps |
| `the_served_console_page_resolves_every_palette_entry_kind_to_a_real_action` | `tests/console_palette_periphery.rs` | keeps: `runPaletteCommand` keeps its `agent` branch, whose body calls `openSpawn` |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 3 drops the agents row |

## Before launch (operator)

1. Specs 173 and 185 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
