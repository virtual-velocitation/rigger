# 186 - The theater's gates, rounds and lane states

## Goal

Spec 173 draws each spawn as a card. A person watching a run still cannot see on the console which
gates passed, which is running, or what state a unit is in, though `rigger status` prints that state
in words (`blocker::classify`, `crates/rigger-domain/src/blocker.rs`) and the log holds each
verdict. That a gate is running is recorded nowhere: `run_gates_at`
(`crates/rigger-conductor/src/conductor/gates.rs`) appends a `GateVerdict` when a gate ends and
nothing when it begins.

This spec makes exactly these true, and nothing else:

1. The conductor records each gate it begins to run for a unit or at the run's end, before the
   gate's command starts.
2. Each lane that has a gates cell draws there its gates' recorded verdicts and a running gate from
   its record, and every lane shows its running step.
3. Each lane reads the one state the fold gives its unit, its pile of recorded rounds, and its
   outcome.

OUT: the cards, the rounds' own reading and the drive lane (spec 173); the state of a lane whose
unit has not started (187); the dock (175); the status line (176). The visual contract is the
planned side of `docs/design/mission-control-mock.html`.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 186 relies on | What spec 186 changes in it |
|---|---|---|
| 95 | `view("theater", ..)`, its lanes, cells and rows, the fixtures | the view fills the gates and outcome cells |
| 184 | `RunState::left_at_its_end`, and `classify` as it leaves it | `classify` reads one unit through the function this spec takes out of it |
| 173 | `console::rounds`, `contextgraph::latest_gate_run`, the cards, `spawn::working` | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the fold that answers the state passes over 1's record that names no unit |
| 3 | 1, 2 | a running chip reads 1's record; the running step and the subtitle read 2's state and its phrase, and until 3 lands the subtitle is empty |
| 4 | 1, 2, 3 | |

**THE GATE START, decided.** `run_gates_at` appends one `UnitStatus` right before it runs a gate's
command (`run_gate_with_taxonomy`), and none for a gate it answers without running it: a replayed
verdict, a cache hit, a skip. The record holds the unit's `id`, the status `gate-start`, the `gate`,
the `attempt`, and as `verdict` the replay key the gate's `GateVerdict` will be recorded under, the
post-merge and re-verify keys included. It is appended through `emit_keyed` under `<that
key>/start`, so a gate a dead driver left unfinished and a relaunch runs again has one start.
`run_deferred_gates` appends the same record right before it runs a deferred gate, under that gate's
verdict key, with an empty `id`: it names no unit, and `RunState::apply` and `metrics` pass over a
`UnitStatus` that names none. Like `review-round-start` it is no `ledger::Status` and carries no
`evidence`, so no fold of the log moves on it. A gate is running from its `gate-start` until a
`GateVerdict` holds the key it names, or until the unit's next `UnitFailed`, `UnitEscalated` or
`UnitIntegrated`, since a start an ended attempt left open never gets its verdict. The run of a
`rigger gate` request (`gate_request`) records no start, since no lane draws its verdict.

**THE LANE'S UNIT, decided.** A lane reads one unit's record, the unit it is drawn for, and every
state below is that unit's. The producer's lane, when its loop has a critique gate, reads the
critique gate's once `RunState.units` holds it, and the producer's own until then. `round N` is
always the number `console::rounds` gives the round a record was made in, over the unit that record
names; for a `gate-start` it is the number its `GateVerdict` would take if it were recorded there,
so a gate that opens a round counts in the round it opens.

**THE GATES CELL, decided.** It has one chip per declared gate:
- `running` while the gate's latest `gate-start` for the unit has no verdict;
- else its verdict in `latest_gate_run` for the unit, pass or fail, and `round N · <time of its
  latest verdict>`, or `not run`, N the round that verdict was recorded in. While round 2's agents
  work the cell still shows round 1's run, labelled `round 1`.

A verdict of a gate not declared is not drawn. An agent's gate verdicts show here only: the stage's
gates run after its agents end, so no agent's transcript holds one. A verdict under a key
`latest_gate_run` leaves out (`rigger gate`'s, a skipped gate's, the post-merge run's) is not drawn:
when a post-merge start's verdict is recorded the chip returns to the unit's verdict in
`latest_gate_run`, whatever the post-merge result, and a red one shows only as its round's chip in
the pile. A deferred gate's verdict is keyed `deferred/gate:<gate>` and names no unit and no round:
its chip, in each lane that declares it, shows that verdict and its time with no round, `running`
from its `gate-start` until then, and again from a re-verify's, and `not run` before that. It is no
lane's running step, since it runs for the whole run.

**THE RUNNING STEP, decided.** `console::running_step(run, lane)` answers the cell and row of the
lane's latest working card, and with no working card the gates cell while a chip of the unit's own
gates is `running`, else none. A unit whose state is `Landed`, `LeftAtItsEnd` or
`Blocked(Escalated)` has no running step and no tint. A card whose spawn a later `~retry` of the
same role and attempt replaced (`spawn::retry_of`) is not a working card here: spec 173's
`spawn::working` still answers a request that never got a result, so this is the running step's own
filter over 173's cards. Nor is one requested before the latest `UnitFailed` of the unit it names.
The running step is tinted and the lane subtitle reads `<cell title>[ · <row label>] · round N`, the
row label in the review cell alone, N the round of the card or of the `gate-start`. A lane with no
gates cell, a `Spawns` lane of spec 95's closing section or a run-once lane whose stage lost its
gates, reads the word `Gates` for a running gate of its unit and for a `done` of the gates, with no
chip and no tint. With no running step the subtitle reads the unit's state. While `unit_state`
answers `Held` it reads that state's phrase whether or not there is a running step, and the tint
stays on the running step: the spawn or gate that met an outage has no result recorded through the
hold.

**THE STATE, decided.** `blocker::unit_state(run, id, max_retries)`
(`crates/rigger-domain/src/blocker.rs`) answers the one state the fold holds of a unit, and none for
a unit not in `RunState.units`. `classify`'s reading of one unit moves into a function both call, so
a lane and `rigger status` read one answer, and `rigger status` prints from it the lines it prints
now. The order is the fold's, one state per unit; the view decides none of it:
- `Landed` when the status is `Integrated`;
- `LeftAtItsEnd` when `RunState::left_at_its_end` holds of it;
- `Held(kind)` while `RunState.hold` is open, `kind` what `classify` answers; an `Escalated` unit
  keeps its own state;
- `Blocked(kind)`, what `classify` answers.

`Kind::Building` and `Kind::Reviewing` gain `done`, the unit's last step whose result is recorded:
`Unit.last_step`, which a `SpawnResult` of the unit sets to its spawn's role token, a `GateVerdict`
of the unit (`unit_of_gate_key` of its replay key) to the gates, and a `UnitFailed` clears. A
`SpawnResult` or `GateVerdict` sets it only on a unit `RunState.units` already holds and creates
none, and a body that cannot be read is passed over. No line of `rigger status` prints it.

**THE PHRASES, decided.** One table in the theater view turns a state into the lane's words, and
nothing else in it chooses between them:

| State | The subtitle | The outcome cell |
|---|---|---|
| `Landed`, the critique gate's | `approved · round N` | `DAG approved` |
| `Landed`, any other | `landed <time> · <duration>` | the forms of THE ROUND PILE AND THE OUTCOME |
| `LeftAtItsEnd` | `approved · round N` | empty |
| `Held(kind)` | `held` | `kind`'s own |
| `Blocked(Escalated)` | `escalated` | `escalated` |
| `Blocked(ApprovedNotIntegrated)` | `approved · round N` | `approved · integrating` |
| `Blocked(RejectRecurrence)`, cause `reject` | `rejected · round N` | empty |
| `Blocked(RejectRecurrence)`, any other cause | `failed · <cause> · round N`, the cause its latest `UnitFailed` records | empty |
| `Blocked(Building)` or `Blocked(Reviewing)` with a `done` | `<cell title>[ · <row label>] done · round N` | empty |
| `Blocked(Building)` with none | `ready to build` | empty |
| `Blocked(Reviewing)` with none | `reviewing · round N` | empty |
| `Blocked(Resumed)` | `resumed · round N` | empty |

The cell and row of a `done` are those spec 173's cards give that role token, the row label in the
review cell alone, and the gates cell for the gates, or the word `Gates` in a lane without one. The
producer's lane reads `approved · round N` once the critique gate's `UnitIntegrated` is recorded,
since that landing is the gate's approval, and `landed` for its own until the critique gate starts.

The times are the recorded events' own `recorded_at`: `<time>` that of the unit's latest
`UnitIntegrated`, `<duration>` the span to it from the unit's first `UnitStarted`, as `1h 52m`, or
`7m` under an hour; a unit landed with no `UnitStarted` reads `landed <time>` alone. N is the round
of the one record the state comes from: the approval for an `approved` row; the latest `UnitFailed`
for `rejected` and `failed`; the last step's result for a `done`; for `Resumed` the last step's
result, else the latest `UnitFailed`; and for `Reviewing` with no `done`, which names no record, one
more than the unit's recorded `UnitFailed`s. A record made before any round opened is in none, and
its phrase drops ` · round N`. A `UnitFailed` that records no cause reads `unknown`, as `classify`
words it. A unit's approval is its latest `reviewed`, the status its plan's `ends` names, or its
latest `UnitIntegrated`, whichever stands last; a producer's own `UnitIntegrated` is none while its
loop has a critique gate, which has yet to rule on it.

**THE ROUND PILE AND THE OUTCOME, decided.** The pile holds one chip per recorded `UnitFailed` of
the lane's unit, `r<N> ✗`, its cause in the tooltip, in log order; and last, when the unit's
approval stands after its last `UnitFailed`, one chip `r<N> ✓`. So an approved unit's pile ends in a
check. An approval recorded before any round opened gives no chip, since no round of this run
approved it: a unit `land_if_landed` lands from an earlier run holds a `UnitStarted` and a
`UnitIntegrated` alone, and its lane reads `landed <time> · 0m` from the two, with `passed · no
artifact`. A `UnitFailed` recorded before any round opened gives `✗` with no `r<N>`. The pile is in
the review cell, in the outcome cell of a lane that draws no review cell, and in the `Spawns` cell
of a lane that has only that.

The outcome cell reads THE PHRASES' column, and a `Spawns` lane, which has none, draws no outcome.
For an `Integrated` unit that is `merged · <commit>`; `passed · no artifact` for the commit
`REVIEW_ONLY_NO_ARTIFACT`; `passed · nothing to land` for an empty one; and on the producer's lane
`DAG approved` once the critique gate's `UnitIntegrated` is recorded, or its own with no critique
gate, which is the one the conductor records with the stage name as its id.

**CONSTRAINTS WALK, decided.**
- empty: a lane with no started unit draws `not run` chips, no pile and no outcome, and its subtitle
  is empty until spec 187 fills it.
- repeated: every element is a fold of the log at a position, so a repeated frame redraws the same.
- reverted: a compensated unit folds to `Failed`: its outcome empties, its last step clears, its
  gates cell keeps its last run under that run's round, its pile loses the check and gains the
  recorded chip, and it reads the row of its recorded cause.
- DROPPED: a gate removed from a stage's `gates` draws no chip, whatever is recorded for it.
- concurrent: a speculation's candidates each record their gates under their own keys, and a chip
  reads the latest of them.
- crash-resume: a gate a dead driver left unfinished reads `running` until the relaunch records its
  verdict, as its card does for an unfinished spawn; the drive lane's beat says the driver is gone.
- cold start, existing data: a log written before this spec holds no `gate-start`, so its gates read
  their verdicts alone.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 3 rewrites
section 6.1's fold inputs to the gate starts and verdicts, `unit_state` and the recorded failures
and approvals, and adds this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No tool name, command or runner is mapped to a meaning in the console.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE GATE START: over a run with two gates, a `gate-start` naming each gate's
  verdict key stands before that gate's command runs and before its `GateVerdict`; a replayed, a
  cached and a skipped gate record none; an infrastructure rerun, a re-verified pass and the
  post-merge run each record one under their own key; a gate interrupted and run again records one;
  a deferred gate records one with an empty `id` before its command, and a `rigger gate` request
  none; and `ledger::project` answers the same state with the records and without them. This
  criterion OWNS the `gate-start` record.
- [ ] a test proves THE STATE, THE PHRASES and THE ROUND PILE AND THE OUTCOME: over spec 95's
  fixture streams and a unit in every `ledger::Status`, at its `ends`, under a resume grant and
  under an open hold, `unit_state` answers the state with its fields and the table its row for each
  lane, the last step's cell and row among them, `Gates done · round N` in a lane with no gates
  cell, and a resumed unit's N before and after its next step's result; a deferred verdict and an
  unreadable `SpawnResult` leave the units as they were; `rigger status` prints the lines it
  printed; N, the time and the duration are those of the recorded events; the row of the producer's
  lane is `landed`, then its critique gate's phrases, then `approved · round N`; the pile holds one
  chip per `UnitFailed`, a compensation's among them, also on a lane with no review cell, and ends
  in a check for a unit whose approval stands and for no other, a unit landed from an earlier run
  drawing no chip and a failure before any round `✗` alone; and the outcome reads each of its forms.
  This criterion OWNS `blocker::unit_state`, `Unit.last_step`, the table of phrases, the pile and
  the outcome.
- [ ] a test proves THE GATES CELL and THE RUNNING STEP: over those streams and a table of recorded
  units, a chip reads `running` from its record until its verdict, the post-merge run's and a
  speculation's among them, and then the unit's verdict in `latest_gate_run`, the pre-merge one
  after a post-merge run that ended green or red; a start an ended attempt left open reads its last
  verdict; a red gate's run still reads `round 1` in round 2; a deferred gate's chip reads `not
  run`, then `running` with no lane's step moved, then its verdict and time with no round; a gate
  not declared draws nothing; and the running step answers a working card's cell and row, else the
  running gates cell, else none, and none for a unit that landed, was left at its end or escalated
  with a request unanswered, nor for a request a later retry replaced or a `UnitFailed` followed;
  with no running step, and over one while the run is held, the subtitle reads the table's phrase
  for the unit's state; and a lane with no gates cell reads `Gates · round N` over a running gate
  with no chip and no tint. This criterion OWNS the gates cell, `console::running_step` and the lane
  subtitle.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests that filter `UnitStatus` by its status word or project a run that ran gates | `crates/rigger-conductor/src/conductor/tests.rs`, `tests/` | keep: `gate-start` is no word they read and moves no fold |
| `recorded_gate_outcome_reads_the_latest_gate_run_verdict_per_unit` | `crates/rigger-conductor/src/conductor/tests.rs` | keeps: it reads verdicts alone |
| `each_status_maps_to_its_kind_and_integrated_is_not_a_blocker` and the other tests of `classify` | `crates/rigger-domain/src/blocker.rs` | keep: `classify` answers what it answered, and the rows that build `Kind::Building` and `Kind::Reviewing` gain the new field |

## Before launch (operator)

1. Specs 173 and 184 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
