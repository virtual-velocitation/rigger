# 197 - The dock reads the run's frontier

Spec 322 replaces this spec's idle entry, its rule for which agents are at work and its rule for
a run held by an outage whose driver died. Left here: `RunHeld.probed`.

## Goal

Nothing the console folds says whether a run still moves. `console::dock`
(`crates/rigger-console/src/console/mod.rs`) lists what the log records, so a run whose driver died,
or one left with nothing in flight, reads as one that needs nobody. The rule that says which spawns
are at work is inside `console::running_step` (spec 186), and it counts no re-plan, since the
producer has landed by then.

This spec makes exactly these true, and nothing else:

1. One function answers the spawns at work at a position, a re-plan among them.
2. One function answers how long ago a run last moved, whether a driver still owes it a move, and
   whether nobody is making it.
3. The dock's answer holds one entry for a run that has stopped moving.

OUT: the entry's title, its buttons and its drawing, and every other entry (spec 175, which lands
next); the health strip's use of the two functions (176); relaunching a driver, which the verbs do
as now. The visual contract is the planned side of `docs/design/mission-control-mock.html`, which
spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98,
177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 197 relies on | What spec 197 changes in it |
|---|---|---|
| 95 | `RunState.plan` and its `DagUnit.deferred` | nothing |
| 173 | the `liveness` object with `now_ms`, `beat_ms` and `stale`, VIEW INPUTS, `spawn::working` | nothing |
| 184 | `RunState::left_at_its_end` | nothing |
| 187 | `RunState.owners`, the units a need on an expanded template stands for | nothing |
| 186 | `console::running_step`, the `gate-start` record, a gate chip's reading | the rule by which `running_step` passes over a request leaves it as `console::working_now`, which both call |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the frontier asks 1 whether a spawn is at work |
| 3 | 1, 2 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| the `dock` facet of `view`, `console::dock`, `AttentionEntry`, `attention_kind_rank` | `crates/console-core/src/lib.rs`, `crates/rigger-console/src/console/mod.rs`, `crates/rigger-domain/src/ledger.rs` | the answer that gains the entry; `console::dock`, which `rigger status` prints, does not |
| `DEAD_DRIVER_HEARTBEAT_BOUND` (30 minutes) | `crates/rigger-domain/src/watch.rs`, which the core lane does not compile | moves to `progress.rs`, re-exported at its old path. Watch's dead driver needs a free step lock and a quiet hour too; the core cannot read a lock, so the dock says idle and never dead |
| `RunState::done`, `RunState::spec_defect_reason`, `RunState.manual_review` | `ledger.rs` | when a driver owes the run nothing |
| `RunHeld.needs_person`, set as a hold is recorded (`escalated`); `hold_probe::is_probed`, which the core lane does not compile | `crates/rigger-domain/src/run.rs`, `hold_probe.rs`, `crates/rigger-store-sqlite/src/run_store.rs` | whose a hold is; whether a driver's probe ends it, which the record gains |

**THE SPAWNS AT WORK, decided.** `console::working_now(run, events)` answers those `spawn::working`
answers, less a request that a later `~retry` of the same role and attempt replaced, one made before
the latest `UnitFailed`, `UnitIntegrated` or `UnitEscalated` of its unit, one of a unit that is
`RunState::left_at_its_end` or that an earlier `DagRecorded` named and the latest does not, and a
re-plan's, its role `replan`, once a later `SpawnRequested` of another id stands, or a later
`UnitIntegrated` or `UnitEscalated` of a critique gate: the conductor runs a re-plan alone, and a
relaunch never runs one again, so either record says it is over. A request made after a landing
counts, so a planner that plans again after the critique gate's reject is at work, though its unit
landed. A session stopped for silence never records a result, so without that rule one healed hang
would read as a spawn at work for the rest of the run.

**THE FRONTIER, decided.** `console::frontier(run, events, liveness)` answers `{age, open, idle}` at
the head, and none below it or in a run with no event.

The age is `now_ms` less, and never below zero, the time of the latest `SpawnRequested`,
`SpawnResult`, `GateVerdict`, `UnitStatus`, `UnitFailed`, `UnitIntegrated`, `RunReleased` or
`RunStarted`, the records a driver leaves as it moves a run. `ManualReview`, which the wait below
reads, joins `CONSOLE_EVENT_TYPES`, so the page's session holds it.

It is open while the run owes work, unless one of two things stands: a
`RunState::spec_defect_reason`, since a run stopped on its spec goes on by an amended one, or a hold
that a person or the orchestrator ends. What a run owes is the first of these it has:
- its first `DagRecorded`, while it is not `done` and no unit has integrated, as one has in a log
  older than that record;
- a unit, of `RunState.owed`, or of `units` when no `DagRecorded` stands, that has not integrated,
  escalated or been `left_at_its_end`, waits for no person's review and needs, through any number of
  units, none that does. The needs are its entry's in `RunState.plan`, else its latest
  `UnitStarted`'s, and one that `RunState.owners` holds stands for each of its owners. A unit waits
  for a person's review while it is in `RunState.manual_review` with no `SpawnRequested` after its
  latest `ManualReview`. A unit that waits on an escalated one is owed: the run has stopped, and the
  escalation says why. So is one that ends with no recorded end, the three shapes spec 184 leaves
  out of `left_at_its_end`;
- with no unit waiting for a person's review, a deferred gate. `console::deferred_owed(run, events)`
  answers those: each a unit's plan names (`DagUnit.deferred`) whose chip reads `not run` or
  `running`.

A hold a probe can end leaves the run open, since its live driver waits and probes, and with no
driver nobody does. `RunHeld` gains `probed`, set from the cause's row where `needs_person` is, true
when a probe can end the hold. The run is open under a hold that is `probed`, not manual and no
person's: an outage's. One both `probed` and a person's, a login's, is the person's.

It is idle when it is open, its age is at or past `DEAD_DRIVER_HEARTBEAT_BOUND`, and nobody is
moving it, by the first of these that holds, the second alone under a hold:
- `working_now` answers no spawn and no gate is running: `nothing in flight and no frontier move for
  <age>.`;
- no supervisor beat is newer than that bound, since a dead driver's spawns and gates never record
  an end: `no driver beat for <age> and no frontier move for <age>.`, or `no beat recorded and no
  frontier move for <age>.` with `beat_ms` null.

So a live driver's hour-long gate is not idle, and a run whose driver died mid-spawn is, though spec
173 marks no spawn of it stale: silence nobody watched is never the agent's.

**THE IDLE ENTRY, decided.** The closed set of kinds gains `ATTENTION_FRONTIER_IDLE`, ranked after
reject recurrence. The `dock` facet takes the liveness object and answers, after the entries of
`console::dock`, one entry of that kind while the frontier is idle. `AttentionEntry` gains `parts`,
left off the wire when empty, a detail in spec 193's form, which the page draws in place of
`detail`. The entry's is the sentence above as such a list, each `<age>` the part `{age:
<seconds>}`, the second it counts from, so a standing entry does not change as it ages.

**CONSTRAINTS WALK, decided.**
- empty: a run with no events has no frontier and no entry.
- repeated: two folds of one position with one liveness object answer equal frontiers.
- reverted: a unit a compensation takes back is owed again; a released hold starts the age again at
  the release.
- DROPPED: a unit or a deferred gate the latest `DagRecorded` no longer names is not owed.
- concurrent: with several spawns at work one is enough to keep the first rule from holding.
- crash-resume: a dead driver's run reads idle by the second rule, one that died before its first
  DAG, among the deferred gates or held by an outage included, and the relaunch's first record of
  the eight the age reads ends it. A re-plan its driver died in is over at the relaunch's next
  request.
- cold start: with no liveness object, as below the head, there is no frontier.
- existing data: a hold recorded before `probed` is taken as one no probe ends, so its run is not
  open. A log with no `gate-start` has no running gate, and a deferred gate's verdict recorded
  before spec 186 still pays it.

**DOCUMENT EDITS, decided.** Criterion 2 adds this spec's row to the Delivery table of
docs/architecture-addendum-mission-control.md, and the two idle rules to its section 6.8.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE SPAWNS AT WORK: over a recorded stream `console::working_now` answers a
  spawn at work and none for a replaced request, one made before its unit's failure, landing or
  escalation, one of a unit left at its end, one of a unit the latest DAG dropped, and a re-plan cut
  off by its driver's death, once another spawn is requested and once the gate escalates; a re-plan
  made after the producer's landing is answered, and `running_step` gives it the producer's lane.
  This criterion OWNS `console::working_now`.
- [ ] a test proves THE FRONTIER and THE IDLE ENTRY: `console::frontier` answers a table (a spawn
  working under a beating supervisor, a gate running under one, the same two with the last beat past
  the bound, none recorded, nothing in flight, a replaced spawn alone, one second under the bound,
  no DAG yet, a run held for a person, one held for the orchestrator, one held by an outage with a
  beat and with none, a released one, a run stopped on a spec defect, a re-plan at work, a unit
  paused for review, one that needs a paused one, by its id and by the template it was expanded
  from, a deferred gate owed, every unit landed); a hold each cause records holds `probed` as
  `is_probed` answers for it; and the `dock` facet answers one idle entry with its `parts` exactly
  when the frontier is idle, and none below the head. This criterion OWNS `console::frontier`,
  `deferred_owed`, `RunHeld.probed`, the bound's move, `ManualReview` on the console's list, `parts`
  and the idle entry.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| spec 186's tests of `running_step` | where that spec puts them | criterion 1: keep, and gain the re-plan |
| the tests of `console::dock` and `dock_and_statusline_are_clean_on_an_empty_run` | `crates/rigger-console/src/console/mod.rs` | keep: `console::dock` is unchanged |
| the tests that build or compare a whole `RunHeld` | `crates/rigger-domain/src/`, `crates/rigger-store-sqlite/src/run_store.rs`, `tests/` | criterion 2: gain `probed` |
| `console_event_filter_admits_only_the_named_run_lifecycle_types` | `crates/rigger-dash/src/dash.rs` | criterion 2: `ManualReview` joins the list |
| the tests that read `DEAD_DRIVER_HEARTBEAT_BOUND` | `crates/rigger-domain/src/watch.rs`, `src/cli/mod.rs` | keep: the old path stands |
| `view_answers_a_single_named_facet` | `crates/console-core/src/lib.rs` | keep: it asks for the status line alone |

## Before launch (operator)

1. Specs 187 and 193 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
