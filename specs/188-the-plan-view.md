# 188 - The Plan view

## Goal

The log holds a run's plan (`ledger::DagRecorded`, `crates/rigger-domain/src/ledger.rs`), when each
unit started and landed, what each spawn spent and what each gate answered. The console's Plan tab
is a placeholder, and the old page's `dag` table (`crates/rigger-dash/src/dash.html`) lists needs
and status without saying which chain of units holds the run up. So nobody can read on a page how
much is left, when it will be done at this pace, or which unit is spending the tokens.

This spec makes exactly these true, and nothing else:

1. The mean time a unit takes to land is read from the log, for this run and for the project's
   earlier ones.
2. The Plan view draws the units, their needs and the chain that holds the run up.
3. Six instruments show the run's progress, and the ETA names the mean it used.
4. Each unit's token burn shows over time, and a table shows each unit's gates.

OUT: any change to the plan; the state of a unit and a gate's chip, which specs 186 and 187 own and
this spec prints; the token figure (174, 176); a mean across the machine's projects, since a unit of
one project says nothing of another's; the Fleet's use of the ETA (97). The visual contract is the
planned side of `docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 188 relies on | What spec 188 changes in it |
|---|---|---|
| 183 | the plan fragment, `window.rigger`, `STATE.run` | the plan placeholder and its row of the placeholder test |
| 95 | `RunState.plan`, `console::title_of`, the `declaration` provider's place in `console_turn_route` | that route calls one more provider for the snapshot |
| 173 | `console::rounds`, the `liveness` object | nothing |
| 96 | `ledger::is_reject` | nothing |
| 175 | the page's second read of the snapshot | nothing |
| 186, 187 | `blocker::unit_state`, the outcome's words for a commit, the gate chip's reading, the duration's wording, `Waiting` and `Ready` | nothing |
| 174, 176 | `console::figure_at`, `console::tokens_at`, `STATE.run.usage`; `console::per_unit`, `console::running_records` | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1, 2 | none | |
| 3 | 1, 2 | the ETA reads 1's means, over the units of 2's view |
| 4 | 2, 3 | it draws 2's and 3's answers on the page |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `run::read::ADOPTION_TYPES`, `EventStore::read_stream_typed` | `crates/rigger-domain/src/run/read.rs`, `eventstore.rs` | the read of every run's lifecycle records by type, which the conductor's `read_lifecycle` makes |
| `UnitStarted.criterion_id`, `UnitIntegrated.landed_from` | `unit_started_payload`, `land_if_landed` (`crates/rigger-conductor/src/conductor.rs`, `conductor/adoption.rs`) | which units serve a criterion, and which landing was an earlier run's |
| `cycle::first_cycle` | `crates/rigger-domain/src/cycle.rs` | whether the needs hold a cycle, and one unit of it |

**THE MEAN, decided.** `ledger::integrated_unit_durations(events)`
(`crates/rigger-domain/src/ledger.rs`) answers one duration per unit that landed in its run, over
the events of any number of runs, each run from its `RunStarted`, or from its first event with none,
to the next. A unit counts when its `UnitStarted` names a `criterion_id`, no adoption of an earlier
run's work and no `continued_from`, its latest `UnitIntegrated` stands after its latest
`UnitFailed`, and that `UnitIntegrated` carries no `landed_from`, which is an earlier run's landing
recorded again in no time. `continued_from` is one new field of `UnitStarted`, which the conductor
writes where it writes the adoption: the earlier run's id, when the unit starts on its own standing
branch and that branch was last started in an earlier run; absent on any other start. So a unit
taken back leaves the mean until it lands again, and the rule reads nothing the page's events lack.
Its duration runs from its first `UnitStarted` of the run to that `UnitIntegrated`, the span spec
186 prints. The mean is their sum over their count.

The run's mean is over the events at the position. The project's is over its earlier runs: the
snapshot gains `project_mean`, `{seconds, units}`, the sum and the count, `{error}`, or null, which
the page keeps in `STATE.run`, spec 175's second read after a `RunStarted` filling it again.
`serve_on` and `handle_conn` take one more provider for it, called for the snapshot alone, whose
implementation at the composition root (`src/cli/dashboard.rs`) reads the store of the instance
named by `ADOPTION_TYPES` and cuts at the latest `RunStarted`. A project with no earlier landed unit
answers null, and a read that fails its `{error}`; it is no part of spec 176's `store` value, which
speaks of the reads the stream repeats. It describes runs that have ended, so it holds at every
position.

**THE DAG, decided.** `view("plan", {position, declaration, liveness, usage, project_mean})` folds
the events up to the position. Its units are `console::per_unit`'s, started or not, so the page's
two counts are one and the plan shows while the critique gate still reviews it; it needs no
declaration. In a run with no spec they are every unit the run owes. Each box holds the unit's
title, clamped to one line, and a caption, `<word>[ · <n> rejects][ · <commit>]`: n its `is_reject`
records, left out at zero, `1 reject` at one; the commit of a landed unit, or the words spec 186's
outcome has for a landing with none; and the word and colour of its state. A unit whose state is
`Blocked` and which has a running record (`console::running_records`) reads `reviewing` when the
record is a review spawn's and `building` for any other, since its status moves only when that step
ends. Else one table gives both, over the state `blocker::unit_state` answers:

| State | Word | Colour |
|---|---|---|
| `Landed` | `done` | done |
| `LeftAtItsEnd`, `Blocked(ApprovedNotIntegrated)` | `approved` | review |
| `Blocked(Reviewing)` | `reviewing` | review |
| `Blocked(RejectRecurrence)`, its latest `UnitFailed` an `is_reject` | `rejected` | review |
| any other `Blocked(RejectRecurrence)`, a compensation among them | `failed` | review |
| `Blocked(Building)`, `Blocked(Resumed)` | `building` | build |
| `Blocked(Escalated)` | `escalated` | escalated |
| `Held` | `held` | its kind's, none with no kind |
| `Waiting`, `Ready` | `blocked`, `ready` | none |

- Edges. A unit's needs are those its entry in `RunState.plan` holds, else its `UnitStarted.needs`;
  a unit with neither carries `needs not recorded yet`. An edge runs from each need that has a box.
  A need that names any other unit the run holds or owes, or a declared stage, draws none. Any other
  draws a loose edge from its name beside the box, marked `not in the plan`.
- The chain. The critical path is the longest chain by needs of units that still have to land, those
  neither `Landed` nor `LeftAtItsEnd`; of two as long, the one that comes first when they are
  compared unit by unit in id order. Its boxes and edges are drawn in the accent colour.
- The place. A box's column is the length of its longest chain of needs that have boxes, so a unit
  with none is in the first; its row is its index in id order among its column's boxes. The page
  places boxes and edges by the two and computes no layout.
- A cycle in the needs, found by `first_cycle`, is one line above the drawing, `these units wait on
  each other: <ids>`: the unit it answers and every unit that both needs and is needed by it,
  through any number of steps, in id order; a further line for the first cycle among the units no
  line names, until there is none. Then no path is marked, and each unit whose chain of needs
  reaches any cycle, its own units among them, stands in one column after the last, so every chain
  that is measured ends.

**THE INSTRUMENTS, decided.** They are those of the drawing, over THE DAG's units:
- `Units landed`: `<landed>/<units>`.
- `ETA to done`: over the units still to land, the sum of the mean less the time each has spent
  since its first `UnitStarted`, each never below zero, so one that overruns takes nothing from the
  rest. The mean is this run's once `integrated_unit_durations` answers one for it, else the
  project's, and the instrument names which, `run mean` or `project mean`. It reads the first that
  holds: `-` with no unit; `0m` with none still to land; `the project's mean could not be read`, the
  error its tooltip, when the run has no mean and the project's failed; `no unit's time is recorded
  in this project yet` with no mean; else the figure.
- `Rounds`: the sum over the units of the rounds `console::rounds` answers for each, and ` · <n>
  rej`, their `is_reject` records.
- `Elapsed`: from the `RunStarted`, or the first event with none.
- `Tokens`: `console::tokens_at`, in thousands.
- `Mean unit`: the run's mean, `-` with none.

Now is `now_ms` when the page passed a liveness object and the run is not `done`; for a `done` run
the time of the latest record a driver leaves as it moves a run (`SpawnRequested`, `SpawnResult`,
`GateVerdict`, `UnitStatus`, `UnitFailed`, `UnitIntegrated`) at or before the position; else the
time of the latest event at the position. So an ETA is what it was at that moment, and a finished
run's clock stands whatever decision, lesson or finding is recorded after it. An escalated unit
counts as still to land, since the run ends without it.

**THE TOKEN SERIES, decided.** Each unit has one series: a point per spawn of it that ended, at the
event of the result `spawn::ended_by` answers at the position, that adds the spawn's
`console::figure_at`, so a result recorded twice counts once; and at the head one last point at now
that adds the figures of its spawns with no such result. Its total is the last point's, in
thousands, and `0k` with no point, which draws no line. All series share one time axis, from the
run's start to now, and one scale, the largest total; when that is zero each lies at the base. A
result with no figure adds nothing.

**THE GATES TABLE, decided.** One row per unit and one column per gate that any of them declares, in
the declaration's order, then those it does not hold by name. A cell is spec 186's chip for that
unit and gate: pass, fail, `running` or `not run`; a gate the unit does not declare leaves it empty.

**CONSTRAINTS WALK, decided.**
- empty: with no unit the view reads `no plan recorded yet`, the instruments `0/0`, an ETA of `-`,
  `0 · 0 rej`, the elapsed time and the tokens the planner spent, and no table.
- repeated: a unit started again after a failure keeps its first start, so its duration holds every
  round.
- reverted: a compensated unit is `failed`, back among the units still to land, with no reject
  added, and its duration leaves the mean until it lands again.
- DROPPED: a unit a re-plan supersedes has no box, as it leaves the status line's count; its tokens
  stay in `Tokens`, and a need still naming it draws no edge once it had started and a loose one
  otherwise. A gate the declaration lost has the column of a unit whose plan still holds it, and
  none otherwise.
- concurrent: units in flight together each spend their own time, so the ETA is work left at one
  unit at a time, never the clock time of a wave; the drawing's sentence under the instruments says
  how it is worked out.
- crash-resume: every figure is a fold of the log at a position; the hours a run stood dead are in
  its units' durations, as they are on the clock; a spawn a dead driver left adds its turns' figure
  to the head's last point. A unit continued from an earlier run gives no duration, its span being
  this run's part alone.
- cold start: the page draws from the snapshot; `project_mean` comes with it.
- existing data: a run recorded before owners has `unit_tally`'s units; one recorded before spec 95
  draws its edges from `UnitStarted.needs`; a run recorded before `criterion_id` gives the project's
  mean no unit; a unit continued before `continued_from` was written counts by its partial span; an
  episode archive holds none of the five types, so moving earlier runs to it (`rigger reset --runs`)
  changes no mean; a compensation recorded before spec 96 carries no mark, so it counts and reads as
  a reject.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 2 rewrites
section 6.5's sources of the DAG and adds this spec's row to the Delivery table, and criterion 3
rewrites its two means in place of three, its ETA and its usage, one figure per spawn. Criterion 1
adds `project_mean` to section 5's snapshot diagram.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold and no layout, and inserts every string a view answers as text
  (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE MEAN: over two runs' events the function answers a unit's span from its
  first start through its rejected rounds, and none for a unit that serves no criterion, one landed
  from an earlier run, one continued from it, one compensated and not landed again, and one still
  open, the same from the page's own events; a second run of one spec over the standing branch the
  first left records `continued_from`, and a restart inside one run does not; and the served
  snapshot's `project_mean` holds the earlier runs' alone, null with none, `{error}` for a read that
  fails, and is held again after a `RunStarted` frame, over a provider that counts its calls, one
  per snapshot and none per stream poll. This criterion OWNS `ledger::integrated_unit_durations`,
  `UnitStarted.continued_from`, `project_mean` and its provider.
- [ ] a test proves THE DAG: over spec 95's fixture streams, one still in its critique among them,
  and a table of units in each state, one rebuilding after a reject and one compensated among them,
  `view("plan", ..)` answers each box's caption, colour, column and row, the edges, a loose edge, a
  unit whose needs are not recorded, the chain before and after its first unit lands, with a unit
  left at its end passed over, two chains as long that share their first unit, and two separate
  cycles of two with a unit behind one, their two lines, their columns and no chain; and with no
  declaration the same boxes. This criterion OWNS the view's units, edges, chain and table of words.
- [ ] a test proves THE INSTRUMENTS and THE TOKEN SERIES: at several positions the view answers each
  instrument, the ETA by the run's mean, by the project's, with neither, with a project's mean that
  could not be read, with one unit far over it, with nothing left to land and with no unit; a done
  run's `Elapsed` stands under a decision recorded two days later; and each unit's series has a
  point per ended spawn, one of them ended by a second result, and none with no figure, the head's
  last point adding a working spawn's figure and none below the head. This criterion OWNS the
  instruments and the series.
- [ ] a test proves THE GATES TABLE and the page: the view answers a cell per unit and gate over a
  red, a green, a running and an unrun gate and one a unit does not declare; and under node the
  served fragment draws the boxes, edges and chain, the instruments, the series and the table, with
  a unit title holding `<img src=x onerror=alert(1)>` as text. This criterion OWNS the table and the
  plan fragment.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 4 drops the plan row |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 1: hands a mean provider that answers none |
| the tests of the snapshot's fields | `crates/rigger-dash/src/dash.rs` | criterion 1: gain `project_mean` |

## Before launch (operator)

1. Specs 96 and 176 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
