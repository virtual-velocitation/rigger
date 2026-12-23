# 178 - The run-activity overlay

## Goal

The Knowledge tab (spec 177) draws the code as it stands and nothing of what the run does to it. The
log says where each unit works: the conductor records a unit's blast radius at each attempt
(`BlastRadiusComputed`, `crates/rigger-conductor/src/conductor/prompt_context.rs`). No page shows
it, so a person cannot see on the map which code a unit is at work around, or that two units work
beside each other.

This spec makes exactly these true, and nothing else:

1. The core answers, at a position, the files each unit in flight works in and whether it is
   building.
2. The Code lens rings those files' entities and the Files lens those files, and each pulses a
   building unit's.
3. A toggle turns the overlay off, a hint says what is lit, and the rail's `Changing right now`
   lists it.

OUT: which file an agent is editing this minute, which no record says: `FileTouched` is recorded
when a unit lands (`integrate_and_emit`, `crates/rigger-conductor/src/conductor.rs`), and a turn's
tool calls are given no meaning on this console; the `safe` list of the radius, the schedule's own;
any change to the graph. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 178 relies on | What spec 178 changes in it |
|---|---|---|
| 177 | the lens bar, the canvas, the Files lens on the tab, the rail | `Changing right now` gets its files; the frame takes one input more |
| 98 | the legend's `amber ring` row | nothing |
| 186, 176 | `blocker::unit_state`; `console::running_records` | nothing |
| 95, 183 | the fixture streams; the redraw at every frame | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | it draws the set 1 answers |
| 3 | 1, 2 | it words that set, and its toggle withholds the input 2 adds and clears 2's marks |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `BlastRadiusComputed` `{id, precise, safe}`, `metrics::recorded_radius` | `crates/rigger-domain/src/metrics.rs` | the files a unit's own seeds name, `precise`, and the larger set the wave partition keeps units apart by, `safe` |
| `op_map_frame`, `changing_right_now` | `crates/console-core/src/lib.rs`, `crates/rigger-console/src/console/map.rs` | the frame, and the rail's list over a set of entity ids |
| `contextgraph::node_file` | `crates/rigger-domain/src/contextgraph/` | the file of an entity's id |

**THE ACTIVITY FOLD, decided.** `console::activity(run, events, declaration)`, beside the map and
not in it, which stays a function of the graph alone, answers, over the events up to the position,
one entry per unit in flight: its id, the `precise` files of its latest `BlastRadiusComputed`, and
whether it is building. The units are the run's started units whose entry in `RunState.plan` names
an `agent`, the stage's own, in id order, but the declared producer and one the latest `DagRecorded`
no longer names. So a run-once stage that changes files, a check-in with an agent, has an entry; a
critique gate and a standalone review stage, whose stages have no agent, though a gate's
`UnitStarted` names its adjudicator, a producer, which plans, and a unit a re-plan replaced have
none. The rule reads no owners, so it holds in a run that recorded none. A unit with no entry in the
plan, as in a log recorded before spec 95, has one here when it recorded a `BlastRadiusComputed`,
which no gate and no review stage does. With no declaration that parses the producer is told by its
landing alone, which comes before the first of the others starts; until then it has an entry. One of
them is in flight when it has started and its state is none of `Landed`, `LeftAtItsEnd` and
`Blocked(Escalated)`. It is building while its running record (`console::running_records`) is a
spawn that is no review's, an implementer or a test author, and the run is not held; under gates,
under review and between steps it is not. `precise` is read and `safe` is not, because `safe` is the
schedule's margin: in this repository it names a hundred files and more for a unit that changes two,
and lighting them would light the map. So a ring says where a unit was put to work, not what it will
change.

`view("activity", {position, declaration})` answers those entries. `map_frame` takes a further
input, `activity`, and marks each drawn entity whose file an entry names, `ring`, and `pulse` when a
building entry does. The Files lens marks its file nodes by the same answer: the tab sets the mark
on the nodes already drawn, with no read, layout or fit, and the old page draws none. A call walk
carries no mark.

**THE RING AND THE PULSE, decided.** A marked entity or file node carries the legend's amber ring,
and a building unit's pulse, as the drawing's do; all of it stands still under
`prefers-reduced-motion`, which the page's script reads, since a canvas takes no rule of the
stylesheet. The canvas pulse repaints the last frame's answer without asking the core, and only
while a drawn entity pulses. A file two units name is lit once and pulses when one of them is
building. An entity the frame does not label is not drawn, so it carries no ring; the mark never
changes which are.

**THE TOGGLE, THE HINT AND THE RAIL CHIPS, decided.** The lens bar gains the `Run activity overlay`
toggle, on when the tab opens, and its hint. The hint reads `in flight: <units> - blast radius lit`,
then, on the Code lens, ` · <n> files not on the map` for the distinct files the entries name of
which the map holds no entity, a document or a constants-only file among them; `in flight: <units> -
no blast radius recorded` when the entries name no file; `in flight: <units>` alone with the toggle
off; or `nothing in flight at this moment`. Turned off, the next frame takes no `activity` and the
camera stays. The toggle and the hint stay on the Concepts lens and keep their state across a lens
switch; there they light nothing, as the mock's Concepts lens does. The rail's `Changing right now`
is `changing_right_now`, which takes the entries and matches an entity by its file in the core, with
the toggle on or off; with entries and no such entity it reads `none of their files is on the map`.

The fold reads the log at the scrubber's position and the map is the graph as it stands (spec 177),
so a scrubbed page shows where the units of that moment worked, on today's code.

**CONSTRAINTS WALK, decided.**
- empty: with no unit in flight no mark is drawn, the hint says so, and the rail keeps the drawing's
  empty sentence; a unit whose radius is empty is named in the hint and lights nothing.
- repeated: each attempt of a unit records its radius again, and the latest is lit.
- reverted: a compensated unit is in flight again and its files ring until it lands.
- DROPPED: a file deleted from the tree is counted as not in the graph; a unit a re-plan superseded
  is in no entry, though it had started.
- concurrent: two units in one file light it once; two pages each keep their own toggle.
- crash-resume: a dead driver's unit stays in flight, and pulses while its running record is an
  implementer's, one a retry replaced being none; a held run's units ring and do not pulse; an
  approved unit that spec 184 leaves listed, one on that spec's OUT paths or one another stage still
  needs, stays ringed, and one left at its end carries no ring.
- cold start: the first frame after the snapshot takes the fold's answer, and a reload turns the
  toggle on.
- existing data: a run whose units recorded no radius rings nothing and names its units in the hint.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites the overlay's sentence in section 6.4 of
docs/architecture-addendum-mission-control.md to the precise radius and the building rule, striking
the touched files and the transcript's edits, and adds this spec's row to the Delivery table.
Criterion 2 gives section 4's `map_frame` its input, adds the building unit's pulse to section 8's
motions and corrects the doc of `MapFrameInput`, and criterion 3 that of `ChangingParams`.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; no new route.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE ACTIVITY FOLD: at several positions of spec 95's fixture streams it answers
  each unit in flight with its latest precise files and no safe one, building while its implementer
  or its test author works and not under a gate, a reviewer, a hold or between steps, nor by a
  request a retry replaced, a check-in whose agent works among them, and nothing for a landed, an
  escalated, an unstarted or a superseded unit, one left at its end, a producer or a critique gate,
  in a run with no owners recorded too; and after the producer's landing the same with a declaration
  that does not parse. This criterion OWNS `console::activity` and `view("activity", ..)`.
- [ ] a test proves THE RING AND THE PULSE: a frame given that answer marks the entities of its
  files, one under two units once, and a frame without it marks none and labels the same entities;
  and under node the canvas and the Files lens draw the ring and the pulse, and the ring alone under
  reduced motion. This criterion OWNS the frame's input, the two marks and their drawing.
- [ ] a test proves THE TOGGLE, THE HINT AND THE RAIL CHIPS: under node the hint names the units,
  counts a file two units name and the map lacks once, and reads each of its other forms; the toggle
  clears the marks with the camera unmoved, holds across a lens switch and lights nothing on
  Concepts; and the rail lists the entities of those files. This criterion OWNS the toggle, the hint
  and the rail's list.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `changing_right_now_filters_to_the_touched_set`, `changing_right_now_is_empty_when_nothing_is_touched` and the tests of `map_changing` | `crates/rigger-console/src/console/map.rs`, `crates/console-core/` | criterion 3: hand files in place of ids |
| the tests that call `frame` or `map_frame` | `crates/rigger-console/src/console/map.rs`, `crates/console-core/`, `tests/` | criterion 2: pass no activity, their assertions unchanged |
| `draw_list_json_carries_exactly_its_documented_field_names` | `tests/console_map_frame_wire_shape_periphery.rs` | criterion 2: gains `ring` and `pulse`, false with no activity |
| spec 177's test of the rail's four lists | where that spec puts it | criterion 3: gives `Changing right now` a unit in flight |

## Before launch (operator)

1. Spec 177 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
