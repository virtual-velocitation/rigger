# 193 - The console prints local time

The page's `whenText` and `clockText` replace this spec's clock, and the slider's readout and hour labels are built on
them, the distance before live worked out on the page. Left here: the time in a mark's tooltip.

## Goal

The console prints times in two ways and neither is the reader's: the scrubber's hour label is UTC
(`hour_ticks`, `crates/rigger-console/src/console/mod.rs`), and the views of specs 173, 174 and 186
answer a time as text, though a core view holds no zone. Every later view prints times too.

This spec makes exactly these true, and nothing else:

1. Every time the page prints is the browser's local time on a 24-hour clock, printed by one
   function.
2. The scrubber says what time the cursor stands at and how far that is before live.

OUT: an age and a duration, which are the same in every zone; any other change to what a view
answers. The visual contract is the planned side of `docs/design/mission-control-mock.html`, which
spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 193 relies on | What spec 193 changes in it |
|---|---|---|
| 183 | `window.rigger`, the scrubber fragment | `window.rigger` gains `clock` and `words` |
| 173, 174, 186 | the drive lane's latest time; the Agents view's times; a lane's `landed <time>` and a gate chip's time; the duration's wording | each time their views answer takes THE CLOCK's form |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the scrubber prints through 1's functions |
| 3 | 1, 2 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `scrub_track`, `ScrubTick`, `hour_ticks` | `crates/rigger-console/src/console/mod.rs` | the ticks and the marks |
| `paintTrack`, `renderCursor` | `crates/rigger-dash/src/console.html` | the scrubber's drawing |

**THE CLOCK, decided.** A core view answers a time as the recorded second, `{at: <seconds>}`, and
never as text; a phrase that holds a time it answers as a list of its parts in order, each a string
or an `at`. The shell has the one function that prints a time, `window.rigger.clock(at)`: `HH:MM` in
the browser's zone on a 24-hour clock whatever the browser's language; and
`window.rigger.words(parts)`, which joins a phrase through it and returns text. Every console view
and fragment prints a time through these two, those of specs 173, 174 and 186 included. An age or a
duration is not a time and stays text, in spec 186's wording, its `0m` under one minute among it.

**THE SCRUBBER, decided.** `ScrubTick` carries `at`, the second of its hour, in place of its `HH:00`
label; a mark's tooltip is a phrase that ends in the time of its event, when it has one; and
`scrub_track({position})` answers also `at`, the second of the latest event at or before the
position, and `before_live`, the duration from it to the head's, in spec 186's wording and, under
one minute, `<n>s`, so a cursor one event back never reads `0m`. The cursor reads `LIVE <time> ·
event <n>/<head>` at the head, and `<time> · event <n>/<head> · <duration> before live` below it.
The ticks stand where the UTC hours turn, so in a zone at a half-hour offset a tick reads `15:30`,
which is the time there.

**CONSTRAINTS WALK, decided.**
- empty: with no event the cursor keeps the text it has now and no tick is drawn.
- repeated: one position prints one text.
- reverted: a cursor put back at the head reads `LIVE` again.
- DROPPED: nothing is removed but the `HH:00` label.
- concurrent: two pages in two zones each print their own.
- crash-resume: a time is the record's own, so a relaunch changes none.
- cold start: the scrubber draws from the snapshot.
- existing data: an event with no recorded time gives no tick and a tooltip without one; a cursor
  before the first recorded time reads `event <n>/<head>` alone.

**DOCUMENT EDITS, decided.** Criterion 2 says in section 6.9 of
docs/architecture-addendum-mission-control.md that the ticks and every other time are local, gives
the cursor's two forms, and adds this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE CLOCK: under a fixed zone (`TZ`) the page harness prints a landed lane's, a
  gate chip's, the drive lane's and an Agents row's time as that zone's `HH:MM`, 15:05 and never
  3:05 PM, and in a second zone the second zone's; a phrase part holding `<img src=x>` is text; and
  no console view answers a time as text. This criterion OWNS `clock`, `words` and every earlier
  view's move to the form.
- [ ] a test proves THE SCRUBBER: the ticks, a mark's tooltip and the cursor's two forms read that
  clock, the cursor on a position no event holds, one 20 seconds before the head and one before any
  recorded time among them. This criterion OWNS `ScrubTick.at`, `scrub_track`'s two values and the
  cursor's text.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests of specs 173, 174 and 186 that read a time in a view's answer | where those specs put them | criterion 1: read the `at` form, their other assertions unchanged |
| `assert_hour_ticks`'s rows | `crates/rigger-console/src/console/mod.rs` | criterion 2: expect each tick's second in place of its label |
| `scrub_track_marks_an_integration_accent_and_tall`, `scrub_track_marks_unit_verdicts_red_and_green`, `scrub_track_marks_the_plan_critique_approval_distinctly` | same | criterion 2: a tooltip is its parts, the words unchanged |
| the `scrub_track` tests | `crates/console-core/src/lib.rs`, `crates/console-core/tests/exported_abi_periphery.rs` | criterion 2: read the changed reply |

## Before launch (operator)

1. Spec 174 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
