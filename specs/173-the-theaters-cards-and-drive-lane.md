# 173 - The theater's cards and drive lane

## Goal

Spec 95 draws the Theater's sections, lanes and cells, empty. A person watching a run still cannot
see on the console which agent works where, or whether the driver is alive. The log holds it and
`rigger status` folds it (`progress::consolidate`), but the page's events carry no meta
(`console_event_wire`, `crates/rigger-dash/src/dash.rs`), so no gate verdict finds its unit, and the
`liveness` frame carries wall-clock ages alone, only while one exists, and none for an attached
instance.

This spec makes exactly these true, and nothing else:

1. An event on the console's wire carries two of its meta values, its spawn and its replay key, and
   the console core reads a unit's latest gate run by the conductor's own selection.
2. The snapshot and the `liveness` frame carry, for each working spawn, the activity `rigger status`
   folds and whether the spawn is stale by the driver's rule, beside the server's time and the
   supervisor's latest beat.
3. Each spawn of a unit's latest round is a card in the lane, cell and row its recorded unit and
   role token pick.
4. The drive lane shows the supervisor's beat, each recorded hold and release, and the admitted
   spawns.

OUT: the sections, lanes, cells, titles and disclosure (spec 95); the gates cell, the running step,
the round pile, the outcome and the lane states (186); the card click and the Agents view (174); the
dock (175); the status line (176). The visual contract is the planned side of
`docs/design/mission-control-mock.html`.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 173 relies on | What spec 173 changes in it |
|---|---|---|
| 95 | `view("theater", {position, declaration})`, its lanes, cells and rows, the fixtures | the view gains the `liveness` input and draws the cards; the disclosure's table gains `Drive`, `fixed in code` |
| 183 | the one run the session holds, `STATE.run`, `FRAMES` and its redraw | `FRAMES` gains the `liveness` row |
| 180 | `console_turn_route`, which builds the snapshot | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1, 2 | none | |
| 3 | 1, 2 | `console::rounds` reads 1's replay key and moved `unit_of_gate_key`; a card at the head reads 2's entry |
| 4 | 2, 3 | the beat's age is 2's, read through 3's view input |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `unit_gate_runs`, `unit_of_gate_key`, `gate_key_attempt`, `GateVerdictData`, `recorded_gate_outcome` | `crates/rigger-conductor/src/conductor.rs` | the gate-run selection; all but the last move |
| `spawn::ended_by`, `latest_results_lenient`, `spawn_role`, `review_step_of`, `lens_agent_of` | `crates/rigger-domain/src/spawn.rs` | whether a spawn ended, and what its id says |
| `role_and_agent` | `crates/rigger-dash/src/dash.rs` | moves to `spawn.rs`, `pub`, unchanged |
| `progress::consolidate`, `AgentActivity` | `crates/rigger-domain/src/progress.rs` | what a working spawn is doing, and its ages |
| `marker_ages`, `silent_time`, `hold_intervals`, `retry_delays`, `beat_times`, `past_bound` | `crates/rigger-driver/src/liveness.rs` | the ages outside holds, and the driver's stop rule |

**THE WIRE, decided.** `console_event_wire` adds `meta`, holding `spawn` (`spawn::META_SPAWN`) and
`replay_key` (`META_REPLAY_KEY`) when the event has them, and no other key: the subset is closed.
This spec reads `replay_key`; `spawn` is carried for spec 174, which places findings and decisions
by it. `WireEvent` (`crates/console-core/src/lib.rs`) reads those two, defaulted, and `into_event`
puts them in `Event.meta`, so a core fold finds them where the binary's does. This replaces decision
d-u94c2-wire-event-shape's exclusion of meta; the docs of both sides say so.

`unit_gate_runs`, `unit_of_gate_key`, `gate_key_attempt`, `GateVerdictData` and `META_REPLAY_KEY`
(`crates/rigger-domain/src/ingest.rs`) move unchanged to `contextgraph`, which every lane compiles,
beside `TYPE_GATE_VERDICT`, with their old paths re-exported. `contextgraph::latest_gate_run(events,
unit)` is the first half of `recorded_gate_outcome`, lifted out: the unit's latest attempt and rerun
ordinal with, per gate, its latest verdict and time, a gate run again at that attempt
(`reverify_key`) answering by the later record. `recorded_gate_outcome` reads it.

**THE LIVENESS ENTRY, decided.** `spawn::working(events)` answers the wave items of every recorded
request whose latest result is absent or a liveness fault, `ended_by`'s rule read over one pass of
`latest_results_lenient`, so a spawn re-run after a liveness fault is working and a result body that
cannot be read costs its own spawn alone. It takes `step_result(..).wave`'s place in `consolidate`
and in the three age reads that feed it (`cmd_status`'s in `src/cli/observe.rs`,
`dash_read_liveness`, `dash_attach_inputs`), so the terminal and the page name one set. `rigger
watch` and `/api/state`'s `step` keep `step_result`, whose frontier they report.
`dash_read_liveness` passes `hold_intervals` as `cmd_status` does, and `dash_attach_inputs` reads an
instance's ages the same way, each marker under the root its request recorded and no fallback root.

`stale` is the driver's stop rule and no second one: `past_bound` of the request's `max_wall_clock`
and `silent_time` from the marker's last touch, with the three inputs `Driver::silence`
(`crates/rigger-driver/src/driver/claude_code.rs`) passes, the run's `hold_intervals`, the spawn's
`retry_delays` and `Some(beat_times)`. So a session waiting out an announced retry, or one no
supervisor watched, is not stale, and the displayed age, outside holds alone, can pass the bound
while `stale` is false. A spawn with no marker is not stale. Both are read in the binary, where the
marker is: the ages in `DashInputs` become an age and a stale mark for each working spawn.

The snapshot's `liveness` and the stream's `liveness` frame become one object, `{now_ms, beat_ms,
working}`: the server's time; the latest `SupervisorBeat`'s time, null with none; and one entry per
working spawn, its `AgentActivity` with `stale`. The frame goes out on every liveness tick, an empty
`working` included, so the page's clock and beat never freeze between spawns.

**VIEW INPUTS, decided.** The theater, the Agents view (spec 174), the dock (175) and the health
strip (176) take the events at the scrubber's position and, at the live position alone, this object.
The page keeps it as `STATE.run.liveness`, set from each snapshot and, through a `liveness` row in
spec 183's `FRAMES`, from each frame, so each frame redraws the page and the clock runs while no
event lands. A liveness entry describes the head, so below it the page passes none, and a run that
has just begun has none until its first frame; with none no view draws an age, a phrase or a stale
mark. At the head every age is taken against `now_ms`; no view reads a clock of its own.

**ROUNDS, decided.** `console::rounds(events, unit)` reads a unit's rounds from the log's order,
never from an attempt number. A round opens at the unit's first `SpawnRequested` or gate verdict
(`unit_of_gate_key` of its replay key), and at the first of either after a `UnitFailed`; every
record of the unit up to the next opening belongs to it, and rounds count from 1. So the candidates
of a speculation are one round, whether or not one wins and whatever attempts its records carry; an
infrastructure rerun, which records no `UnitFailed`, stays in its round; and a card, a gate verdict
and a `UnitFailed` each carry the round they were recorded in. `rigger status` counts attempts, of
which a speculation spends several in one round, so its number can be higher.

**THE CARDS, decided.**
- Lane. A spawn's recorded `unit` picks it, by spec 95's rule for a unit's lane; the critique gate's
  unit is drawn in the producer's lane.
- Cell and row. A token `review_step_of` reads goes to the review cell's k-th step of its kind;
  `ROLE_SDET_AUTHOR` to the `test_author` row; any other token to the `agent` row. A card whose cell
  or row its lane does not draw, the block having left the declaration after it ran, makes the lane
  draw it, a review step under its own label `<key> step <k>`. In a `Spawns` lane every card is in
  the `Spawns` cell.
- Persona. `SpawnRequest` gains `agent`, the id of the `AgentDef` it was built from
  (`agent::spawn_request`), left off the wire when empty. The card names the persona the request
  declared; the role token shows only in its tooltip. `spawn::role_and_agent` words that tooltip. A
  request recorded before the field reads `lens_agent_of`, else the row's declared agent, else its
  role token.
- Round. A cell holds the cards of the lane's latest round, by ROUNDS over the unit each spawn
  names; an earlier round's spawns are reached by scrubbing and in the Agents view. A producer's
  lane holds two units' cards, each unit's by its own latest round: a critique reject is recorded
  under the critique gate's name and the re-plan under the producer's, so the plan and every re-plan
  are cards of the producer's one round. Cards of one row are in request order.
- State. Working (in `spawn::working` at the position), failed (its `ended_by` result `is_error`),
  or done. At the head a working card adds its entry's `latest_activity` as recorded, its
  `liveness_age_s` and a stale mark when the entry is stale; a spawn with none reads `grounding`,
  whether its entry has no activity yet or the object has no entry for it.

**THE DRIVE LANE, decided.** The drive lane, drawn after the last section under the title `Drive`,
is the driver's own record: at the head the age of `beat_ms`, or `no beat recorded` when it is null;
one mark per `RunHeld` event and one per `RunReleased` event, as recorded, so a hold a later cause
moved has a mark for each `RunHeld`; and one badge per admitted spawn (`SpawnRequested`) numbered in
admission order, the latest highlighted, with `<N> spawns admitted · latest <time>`. Each printing
of the count goes through `console::spawns_admitted(n)`: `1 spawn admitted` at one, else `<n> spawns
admitted`, so `rigger status` prints the same (spec 176).

**CONSTRAINTS WALK, decided.**
- empty: a run with no spawns draws empty cells and `0 spawns admitted`.
- repeated: a card is keyed by its spawn id, so a repeated frame redraws it in place.
- reverted: a unit a compensation reverts keeps its last round's cards until its next spawn opens a
  round.
- DROPPED: a step the panel lost draws its card under its own label.
- concurrent: the K candidates of a speculation are K cards of one round, whether or not one wins.
- crash-resume: every card is a fold of the log at a position; a relaunched spawn keeps its card.
- cold start: the page draws from the snapshot's object until the first frame.
- existing data: an older request names its persona by the rule above.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 4 rewrites
section 6.1's drive lane from steps to admitted spawns (its drawing's `Drive step#1 .. step#12`, the
sentence listing every `StepTaken`, and `StepTaken` as a fold input) and adds this spec's row to the
Delivery table. Criterion 3 rewrites that section's card sentence, the text being the latest
progress line with no reading of a turn, and section 2's age paragraph, ages being drawn at the head
alone. Criterion 2 rewrites section 5's liveness entry.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository; the dash writes no store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No tool name, command or runner is mapped to a meaning in the console.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE WIRE: over the served snapshot and stream, an event stamped with a spawn, a
  replay key and a third meta value carries the first two alone; and in `console-core`, events
  pushed through `fold_push` give `latest_gate_run` the answer the binary's own events give, over a
  table (no verdict, a red then a green attempt, a rerun ordinal, a red before a trailing green, a
  gate verified again at one attempt, a deferred key it leaves out). This criterion OWNS the wire's
  `meta`, the gate-run selection's move and `latest_gate_run`.
- [ ] a test proves THE LIVENESS ENTRY: a spawn whose latest result is a liveness fault is working
  on `rigger status` and in the frame; an age read after a released hold leaves the hold out; an
  attached instance's working spawn has an age; `stale` answers a table over one silence past the
  bound (nothing excused, a hold, an announced retry delay, a stretch with no beat, no beat at all,
  no bound), true in the first row alone; and with no working spawn the frame still goes out with
  `now_ms` and the latest `beat_ms`. This criterion OWNS `spawn::working`, its four callers, the
  stale mark and the `liveness` object.
- [ ] a test proves THE CARDS: at several positions of spec 95's fixture streams each spawn of a
  unit's latest round sits in the lane, cell and row the Design states, for each lane shape spec 95
  draws, with its persona and state, a plan and its re-plan both among the producer's; the function
  `console::rounds` answers a table (a speculation that wins, one with no winner, one whose earlier
  lane broke, an infrastructure rerun, a compensation), all K candidates one round; an error result
  reads failed; the head's card carries its entry's phrase, age and stale mark and the same card
  below the head none; and on the served page a `liveness` frame with no event redraws a card's age,
  and a phrase holding `<img src=x>` is text. This criterion OWNS the cards, `console::rounds`,
  `SpawnRequest.agent`, the move of `role_and_agent`, `FRAMES`' `liveness` row and VIEW INPUTS.
- [ ] a test proves THE DRIVE LANE: it shows the beat's age at the head, `no beat recorded` with
  none, and neither below the head; one mark per `RunHeld` and one per `RunReleased`, a hold with
  two `RunHeld` events and one release giving three; and one numbered badge per `SpawnRequested`,
  the latest highlighted; and `console::spawns_admitted` answers at zero, one and two. This
  criterion OWNS the drive lane, its row in the disclosure, `console::spawns_admitted` and the
  addendum's drive lane text.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions` | `crates/rigger-dash/src/dash.rs` | criterion 2: reads the `liveness` object |
| `console_snapshot_is_served_over_a_real_socket_with_the_filtered_feed_and_definition` | `tests/dash_console_stream_periphery.rs` | criterion 2: reads the entry's `liveness_age_s` |
| `a_live_liveness_map_arrives_promptly_as_a_liveness_frame_naming_its_ages` | same | criterion 2: its fixture gains a `SpawnRequested` for the spawn it ages, and it reads the entry's `liveness_age_s` |
| `with_no_activity_the_stream_emits_only_prompt_heartbeats_never_a_liveness_frame` | same | criterion 2: expects frames with an empty `working` |
| each test that hands the dash a spawn's age | `crates/rigger-dash/src/dash.rs`, `tests/dash_console_stream_periphery.rs`, `tests/dash_run_tree_spine.rs` | criterion 2: hands the age with a stale mark of false; assertions unchanged |
| `consolidate_joins_frontier_progress_liveness_and_milestone` | `crates/rigger-domain/src/progress.rs` | keeps |
| `recorded_gate_outcome_reads_the_latest_gate_run_verdict_per_unit` | `crates/rigger-conductor/src/conductor/tests.rs` | keeps: it reads through the moved selection |
| the tests of `tests/dash_console_stream_periphery.rs` that take the next frame after connecting as an event or progress frame | same | criterion 2: read past `liveness` frames, their assertions unchanged |

## Before launch (operator)

1. Spec 95 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
