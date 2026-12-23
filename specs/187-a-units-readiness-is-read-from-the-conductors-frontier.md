# 187 - A unit's readiness is read from the conductor's frontier

## Goal

Spec 186 draws the state of each unit that has started. A person watching a run still cannot see why
the other lanes stand still: which units wait, on what, and which could start now. The conductor
answers that before every wave (`ready_stages`, `crates/rigger-domain/src/wave.rs`), and nothing
else can ask it: the predicate that says a need is met is private (`need_satisfied`), its module is
not compiled in the core lane the console builds in, and the table it reads for a need on the
per-unit template is a local of the conductor's loop (`fanout_criteria`,
`crates/rigger-conductor/src/conductor.rs`).

This spec makes exactly these true, and nothing else:

1. One function says which of a stage's needs are unmet and one whether the critique gate still
   holds the wave loop, and the conductor releases a stage by the two.
2. The log holds the units each expanded template stands for, so a fold of the log can ask that
   function the conductor's question.
3. A lane whose unit has not started reads `ready to build`, or what it waits on.

OUT: the state of a unit that has started (spec 186); the limits a ready stage can still wait under,
which are the wave width and a radius conflict; the dock's Next lines (175); any new line of `rigger
status`. The visual contract is the planned side of `docs/design/mission-control-mock.html`.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 187 relies on | What spec 187 changes in it |
|---|---|---|
| 95 | `DagRecorded.plan`, `RunState.plan`, `ledger::recorded_dag`, the sections of `declared_theater`, `console::title_of` | `DagRecorded` gains a field, a declared section its stage's `needs`, and the producer's the critique gate's name |
| 186 | `blocker::unit_state`, the lane's unit and subtitle | the state of a unit not started, which 186 leaves empty, and two rows of its table of phrases |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the record holds the owners 1's function reads |
| 3 | 1, 2 | |
| 4 | 1, 2, 3 | |

**THE PREDICATE, decided.** `blocker::unmet_needs(needs, owners, integrated)`
(`crates/rigger-domain/src/blocker.rs`, compiled in the core lane) answers the needs that are unmet,
in the order given. `owners(need)` answers the units a need on an expanded template stands for, and
nothing for any other name; `integrated(id)` whether a unit has integrated. A need with owners is
met when every one of them has integrated, and any other need when the unit of its own name has. It
is `need_satisfied`'s rule moved, and `need_satisfied` goes. `ready_stages` keeps its signature and
releases a stage that is not terminal and has no unmet need; its `owners` are read from the live
`stages` by criterion id, as at the base. So the conductor and the fold differ only in where the two
answers come from.

**THE GATE'S HOLD, decided.** `drive` (`crates/rigger-conductor/src/conductor.rs`) enters its wave
loop only once its flag `fan_out_released` is set, whatever a stage needs, and that flag is true
when no critique gate is declared or the gate has integrated. `blocker::fan_out_released(gate,
integrated)` answers that condition, and `drive` reads it, over the gate `critique_gate_name`
answers and its live set, in place of the flag.

**THE OWNERS IN THE LOG, decided.** `DagRecorded` gains `owners: BTreeMap<String,
BTreeSet<String>>`, defaulted and left off the wire when empty: for each template the conductor
expanded, the ids of the live stages that carry its criteria, by the lookup `ready_stages` makes.
The conductor fills it where it writes the record (`harvest_proposed`,
`crates/rigger-conductor/src/conductor/planning.rs`), and appends a record when the units, the plan
or the owners differ from the latest one. The template's criterion ids come from one function in
`wave.rs` over the declared stages and the run's criteria, which the conductor's loop reads for
`fanout_criteria` in place of building it inline. `RunState` gains `owners`, the latest record's.

**THE READINESS, decided.** `blocker::unit_state` takes the needs the lane's section declares and
the declared producer and critique gate, and answers, for a unit not in `RunState.units`, the first
of these that holds:
- `Held` with no kind while `RunState.hold` is open;
- `Waiting(needs)`, when it is not empty: the answer of `unmet_needs` over the unit's needs in
  `RunState.plan`, else the declared ones, with `RunState.owners` and the units whose status is
  `Integrated`; and last, once the declared producer has integrated, the critique gate while
  `fan_out_released` is false, when the unit's own unmet needs do not name it;
- `Ready`.

A need the conductor reverts folds to `Failed`, so it is unmet for both. Before the first
`DagRecorded` nothing has integrated and no owners are recorded, so a stage that declares no needs
is ready and any other waits on every need it declares.

**THE WORDS, decided.** The states add two rows to spec 186's table of phrases, each with an empty
outcome cell. `Ready` reads `ready to build`. `Waiting` reads `waiting on <needs>`, the unmet needs
joined by `, `, a stage by `console::title_of` and a unit by its id. In that list the template's own
entry carries a count, and a met template need is never worded. A run-once lane whose needed stage
is the per-unit template reads `waiting on <Stage> · <landed> of <total> units landed`, and with a
second need `docs` unmet `waiting on Implement · 1 of 3 units landed, Docs`. The count is that of
the template's owners, by `RunState::unit_tally`'s own rule: its body becomes a function over a set
of ids, which `unit_tally` calls over the units owed and started and the view over the owners. With
no owners recorded the entry reads `waiting on <Stage> · no units planned yet`. In a run with no
spec no template is expanded and the template is a unit of its own name, so a need on it reads as
any other need. The whole tally is not that count, since it holds the producer, the critique gate
and the run-once stages too.

**CONSTRAINTS WALK, decided.**
- empty: a stage with no needs is ready.
- repeated, crash-resume: a relaunch over an unchanged DAG appends no record, and the conductor
  seeds its integrated set from the same fold a lane reads.
- reverted: a unit a compensation takes back is unmet again for whatever needs it and has not
  started.
- DROPPED: a unit a re-plan supersedes leaves the owners with its stage, and the unit that replaces
  it enters them; a unit the latest record does not hold reads the needs its section declares.
- concurrent: a stage that is ready and waits for a wave slot reads `ready to build`. A stage that
  needs the producer alone waits on the critique gate while it reviews, and for good when it
  escalates; a relaunch made while the gate is open offers its planning wave the stages whose needs
  are met, so such a stage can start then.
- cold start, existing data: a record with no `owners` reads as one before the first: a need on the
  per-unit template reads `no units planned yet` until the relaunch's first harvest records them.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 3 adds the
readiness of a unit to section 6.1's fold inputs and this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No stage, persona or role name of a project is written in the predicate or the view.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE PREDICATE and THE GATE'S HOLD: over a table (no needs, a need met, one
  unmet, two of which one is unmet, a name nothing carries, a template with every owner integrated,
  with one open, and with one escalated), `unmet_needs` answers the unmet ones in order, and
  `ready_stages` releases exactly the stages for which it answers none; and `fan_out_released`
  answers for no gate, one open, one integrated and one escalated, and the wave loop runs only when
  it answers yes. This criterion OWNS THE PREDICATE and THE GATE'S HOLD: `blocker::unmet_needs`,
  `blocker::fan_out_released` and the conductor's use of both.
- [ ] a test proves THE OWNERS IN THE LOG: the first record of a run with a spec holds the baselines
  under the template's name; after a proposal supersedes a baseline the latest holds the proposal in
  its place, after a split it holds each part, and after a refine it holds the same owners; a
  relaunch over an unchanged DAG appends no record; and a run with no spec records no owners. This
  criterion OWNS `DagRecorded.owners`, `RunState.owners` and the function that answers a template's
  criterion ids.
- [ ] a test proves THE READINESS and THE WORDS: at each wave of a driven run with a planner, a
  critique gate, a run-once stage that needs the producer alone, dependent units, a run-once stage
  after them and a compensated unit, the units not started that the fold answers `Ready` for are
  those the conductor's own `ready_stages` answers over its live sets, and none that needs the
  producer while the gate is open; and over spec 95's fixture streams each lane with no started unit
  reads its words, before the first record, at `0 of 3`, `1 of 3` and with every unit landed, with a
  second need unmet beside the template's and with that need alone unmet, under a hold, and in a run
  with no spec. This criterion OWNS the two states, their words and the count's shared function.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests that call `ready_stages` and `wave_ready` | `crates/rigger-conductor/src/conductor/tests.rs`, `tests/fanout_template_needs_and_stage_retries_periphery.rs` | keep: the signatures and answers stand; criterion 1 corrects the doc comments that name `need_satisfied`, `contextgraph.rs`'s among them |
| `harvest_records_the_dag_it_holds_each_time_the_set_changes` | `crates/rigger-conductor/src/conductor/tests.rs` | keeps its assertions; its doc says the units, the plan or the owners |
| the tests of `unit_tally` and `RunState::done` | `crates/rigger-domain/src/ledger.rs` | keep: the tally answers what it answered |

## Before launch (operator)

1. Spec 186 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
