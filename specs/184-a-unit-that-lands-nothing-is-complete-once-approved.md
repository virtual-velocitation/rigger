# 184 - A unit that lands nothing is complete once approved

## Goal

A stage that declares an `on_pass` other than `merge` runs its gates and its review and lands
nothing. Once approved, its unit stays a blocker for good on `rigger status` and the console:
`blocker::classify` (`crates/rigger-domain/src/blocker.rs`) reads it as under review or waiting to
land, because no fact of the log says where the conductor leaves it.

This spec makes exactly these true, and nothing else:

1. The recorded plan says, for each unit the conductor leaves for good at a status short of landing,
   which status that is.
2. A unit at that status is no blocker, and is not the unit the status line names.

OUT:
- any new record on an approval, any change to a resume, and any change to a stage that lands. This
  spec changes what is read, never what a relaunch does.
- a standalone review stage (`is_fan_out`). `run_fan_out_review_loop`
  (`crates/rigger-conductor/src/conductor/review.rs`) returns before its `reviewed` when its stage
  lands nothing, whatever its panel, so an approved one stays `grounding`, or `failed` after an
  earlier reject, and no recorded status tells it from one still in review. It is listed as now.
- a panel with lenses or an adversary and no adjudicator. `verified` is recorded before that panel
  runs and nothing after it, so no recorded status says the panel has ended. It is listed as now.
- a speculation (`speculation_width` above 1). Its winner's `green`, `verified` and `reviewed` are
  appended one at a time before the losers go, and a relaunch after the first of them finds the unit
  past `Fresh`, so `speculates` answers false and `run_stage` drives the unit's own branch, lane
  0's, through `run_single_stage`. Its recorded status can therefore stand for a lane that did not
  win. It is listed as now.
- the run's tally and its `done`: such a unit landed nothing, so `RunState::unit_tally` counts it as
  owed and not landed. The old dashboard page (179) keeps its own words, and spec 186 owns how the
  theater draws the unit.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

It relies on spec 95 for `DagRecorded.plan`, `DagUnit` and `RunState.plan`. Specs 106, 108, 109,
110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

Criterion 1 needs none, criterion 2 needs 1, whose field it reads, and criterion 3 needs both.

**WHERE THE CONDUCTOR LEAVES A UNIT, decided.** Every path that approves a unit whose stage lands
nothing, and what the log holds when it returns:

| Path | Last status recorded | The rule |
|---|---|---|
| `run_single_stage`, an empty effective panel | `verified`, after which it returns | `ends` is `verified` |
| `run_single_stage`, a panel with an adjudicator | `reviewed`, after which it returns | `ends` is `reviewed` |
| `run_single_stage`, a panel with no adjudicator | `verified`, before the panel runs | OUT |
| `run_fan_out_review_loop` | none of its own | OUT |
| `run_speculation` | the winner's, or another lane's after a relaunch | OUT |
| a producer, the critique gate | the conductor integrates both whatever they declare | `ends` is empty |

`DagUnit` gains `ends`, that status word, left off the wire when empty. The conductor fills it where
it fills the plan (`harvest_proposed`, `crates/rigger-conductor/src/conductor/planning.rs`) through
one function beside `integrates` (`conductor.rs`), from the stage it holds: the table's word for a
stage that does not integrate, `reviews_through_panel` holds of, is not the critique gate and has an
effective speculation width of 1; and empty for every other. It is also empty for a unit another
stage of the DAG `needs`, by its own name or by its template's, while that stage is in neither the
`integrated` nor the `terminal` set `harvest_proposed` holds, since `need_satisfied`
(`crates/rigger-domain/src/wave.rs`) waits for an integration that never comes: that unit does hold
the run, and stays listed. A tiered panel whose light tier has no adjudicator records no `reviewed`
for a unit it routes there, so that unit stays listed too. `ends` is computed afresh from the DAG at
every harvest, for every id the DAG holds: spec 95's carry-over of the latest record's `DagUnit` for
an integrated or terminal id covers the other fields only.

**THE READING, decided.** `RunState::left_at_its_end(id)` (`crates/rigger-domain/src/ledger.rs`)
answers whether the unit's plan has a non-empty `ends` and its folded status is that word or
`reviewed`, since the conductor never reviews a `reviewed` unit again. It is the one test.
`classify` answers no blocker for such a unit, asking before it reads a resume grant, and
`console::statusline` (`crates/rigger-console/src/console/mod.rs`) skips it when it picks the unit
to name. With no other unit unfinished the health word is therefore `healthy`, not `working`. Every
other reader is unchanged.

**CONSTRAINTS WALK, decided.**
- empty: a stage with no `on_pass` lands, so its `ends` is empty and it reads as at the base.
- repeated, crash-resume: a relaunch drives the unit as at the base. Its `green`, `verified` and
  `reviewed` keys are held, so its status does not move and it stays off the list. A relaunch
  rebuilds a terminal unit from its first proposal, with needs a later refine dropped, so such a
  unit's needs empty no `ends`.
- re-pinned: a definition that changes the stage changes the plan, which the relaunch records before
  its first wave, so `ends` follows the stage in force and a unit it now lands is listed again. A
  unit left at `reviewed` whose stage then loses its panel records `verified` as its `ends`, keeps
  its `reviewed` status and stays off the list.
- reverted: a unit whose gates or review fail on a relaunch folds to `Failed` and is listed.
- DROPPED: a unit the latest plan does not hold reads as at the base.
- concurrent: units of one wave are each read from their own status.
- cold start, existing data: a record with no plan, or a plan with no `ends`, reads as at the base.

**DOCUMENT EDITS, decided.** Criterion 2 corrects the docs that say every unit short of integrated
is listed: `classify`, `Kind` and the module doc of `blocker.rs`, and `statusline`'s. It adds this
spec's row to the Delivery table of docs/architecture-addendum-mission-control.md.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves WHERE THE CONDUCTOR LEAVES A UNIT: over one workflow for each row of the table,
  and one whose stage another stage needs, by name and through the template, the `DagRecorded` a run
  appends carries the `ends` the row states; for the two rows that name a word, the unit's folded
  status after the run is that word, and a relaunch leaves it and appends no status; and a workflow
  re-pinned to `on_pass: merge` records an empty `ends` on its relaunch. This criterion OWNS
  `DagUnit.ends` and the function that fills it.
- [ ] a test proves THE READING: over a table of recorded states (at `ends`, short of it, past it to
  `Failed`, at it under a resume grant, no `ends`, no plan), `classify` lists every unit but the
  ones at their `ends`; the status line names none of those and reads `healthy` when no other unit
  is unfinished; and `rigger status` over the store of a run whose unit ends `verified` with no
  panel prints no blocker line. This criterion OWNS `RunState::left_at_its_end` and its two readers.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `on_pass_none_runs_gates_but_does_not_integrate`, the tests over `verify_only_cfg` | `crates/rigger-conductor/src/conductor/tests.rs` | keep: no status they assert changes |
| `each_status_maps_to_its_kind_and_integrated_is_not_a_blocker` | `crates/rigger-domain/src/blocker.rs` | keeps: its state holds no plan |

## Before launch (operator)

1. Spec 95 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
