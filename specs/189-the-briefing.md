# 189 - The Briefing

Spec 323 replaces this spec's two criteria. Nothing is left here to build.

## Goal

A person who was away from a run has no page to read about it. The dock says what comes next and the
Courtroom holds one round at a time, but nothing on the console says in one place what landed, what
was rejected and why, and what was decided. The log holds every one of those as text somebody
recorded: `UnitIntegrated`, the adjudicator's `SpawnResult`, `DecisionMade`. The console's Briefing
tab is a placeholder.

This spec makes exactly these true, and nothing else:

1. The core writes a run's brief at a position out of recorded text and a fixed set of sentences.
2. The Briefing page shows it.

OUT: any text a model writes; any figure of its own, each being the one another view prints; a brief
of more than one run (the Fleet is spec 97's); any route. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 189 relies on | What spec 189 changes in it |
|---|---|---|
| 183 | the brief fragment, `window.rigger`, `STATE.run` | the brief placeholder and its row of the placeholder test |
| 95, 187 | `console::title_of`, `blocker::fan_out_released` | nothing |
| 173, 174, 176 | `console::rounds`, `console::spawns_admitted`; `STATE.run.usage`; `console::tokens_at`, `per_unit`; `running_records`, whose record of a landed unit is one made after its landing | nothing |
| 186, 187 | `blocker::unit_state`, the round each state is in, the duration's wording | nothing |
| 175, 193 | the dock's Next lines, its manual review and release-ready entries, which units the conductor integrates; `window.rigger.words` | nothing |
| 197 | `console::frontier`, `working_now`, which counts the producer's re-plan by the same rule, `deferred_owed` | nothing |
| 96 | the ruling text of a round's verdict card, `ledger::is_reject`, `console::court::author` | nothing |
| 188 | `Elapsed` and its rule for now | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | |
| 3 | 1, 2 | |

**THE BRIEF, decided.** `view("brief", {position, declaration, liveness, usage, run_branch, base})`
folds the events up to the position and answers the parts below, each sentence as spec 193's list of
strings and times. A part with nothing to say is left out, heading and all, and with no event at the
position the brief is the one sentence `No run is recorded.` Now is spec 188's. The run is
release-ready here when the dock at that position holds the release-ready entry and
`console::deferred_owed` (spec 197) answers no gate.
- The headline: `Spec <stem> is release-ready`, else `Spec <stem> - where things stand at <time>`,
  the stem `ledger::spec_stem` of the run's spec, the time that of the latest event at the position.
  A run with no spec reads `This run` for `Spec <stem>`.
- The metadata line: `Run <id> · <duration> elapsed · <spawns> · <N>k tokens · <landed> of <total>
  units landed`. The id is `ledger::short_run_id`'s; the duration is spec 188's `Elapsed`;
  `<spawns>` is the count of `SpawnRequested` as spec 173's `console::spawns_admitted` prints it;
  the tokens are `console::tokens_at`; the count is over `console::per_unit`, the status line's own.
  A log with no `RunStarted` drops the id.
- The summary (THE SUMMARY).
- `Landed`: per landed unit of `console::per_unit` and per landed run-once stage, in the order of
  its latest `UnitIntegrated`, `<unit> - <criterion> landed at <time> (<commit>), <n> rejects before
  approval.`, n its `ledger::is_reject` records, `1 reject` at one, the commit in spec 186's words
  for a landing with none; a unit with no criterion drops ` - <criterion>`, and one whose landing
  carries `landed_from` reads `<unit> - <criterion> was landed by an earlier run.` A producer's own
  landing approves nothing, so while its critique gate has not integrated neither has a line, and
  then the two have one, the gate's: `<Critique gate> approved the plan at <time>, <n> rejects
  before approval.` A producer with no critique gate has its own line as any stage has.
- `Rejects and why`: per `is_reject` record, in log order, `<unit> round <N> rejected - <sentence>`:
  the first sentence of the ruling spec 96's verdict card shows for that round, else of the record's
  own `review_reason`. That is, of the first line that is neither empty nor a heading, less a
  leading list mark, up to and with its first `.`, `!` or `?` before a space or the line's end, else
  the whole line; `no ruling text recorded` with no text.
- `Decisions taken`: the latest record of each `DecisionMade` id of the run that no later one of
  another id `supersedes` and that is no obligation (`obligations::is_obligation`), those of the
  operator first, then in log order, `<id> (<who>): <summary>`, `<who>` spec 96's
  `console::court::author`.
- `What happens next`: the dock's Next lines at that position, from the function the dock's view
  calls.
- `Release`, when the run is release-ready: `Every unit is integrated and its gates passed. Ship
  from a fresh head, never the run branch:` and the two lines of `ReleaseReady::pr_command`.

A unit is named by its id, and a stage's own by `console::title_of`. No role or stage name of a
project is written in the view.

**THE SUMMARY, decided.** It opens with `The run is held. ` while `RunState.hold` is open. Then the
first of these that holds:
- no unit has started: `No unit has started.`;
- the run is done: `All <total> units are integrated.`, `The one unit is integrated.` at one, the
  metadata line's total, and `The run is release-ready.` when it is, or `Its deferred gates have not
  finished.` while one is owed;
- `fan_out_released` answers false: `<Stage> is escalated and waits for a human.` for the producer
  or the critique gate whose state is `Blocked(Escalated)`; else, by which of them has a running
  record (`console::running_records`), `<Producer> is decomposing the spec; <critique gate> has not
  yet released the fan-out.` or `<Critique gate> is reviewing the plan and has not yet released the
  fan-out.`, and with neither or while held `<Critique gate> has not yet released the fan-out.` A
  planner planning again after the gate's reject has a running record, so that run reads the first
  sentence again and counts it among the agents at work;
- else one clause per started or planned unit of `per_unit`, in its order, then one per other
  started unit that has not landed, joined by `; `.

After it: `A deferred gate failed at the end of the run.` with `RunState.deferred_gate_failed`; `The
run stopped on a spec defect.` with `RunState.spec_defect`; and, unless the run is done or held,
`<n> agents are working right now.`, n the spawns `console::working_now` answers, `1 agent is` at
one, or, while spec 197's frontier is idle for want of a beat, `The driver has not reported since
<time>; <n> agents had not finished.`, the time `beat_ms`, dropped when it is null.

One table gives a unit its clause, the first row that fits, N being spec 186's round for the record
the row reads:

| The unit | Clause |
|---|---|
| the latest `DagRecorded` no longer names it and it has not landed | `<unit> was replaced by a re-plan` |
| has a `manual review` entry on the dock | `<unit> waits for a person's review` |
| `Landed` | `<unit> is landed` |
| `Held` | `<unit> is held` |
| `LeftAtItsEnd` | `<unit> is approved` |
| `Blocked(Escalated)` | `<unit> is escalated and waits for a human` |
| `Blocked(ApprovedNotIntegrated)`, or `Blocked(Resumed)` with the status `Reviewed` | `<unit> is approved and integrating`; `<unit> is approved` when spec 175's rule says the conductor does not integrate it |
| its running record is a review spawn's | `<unit> is in review round <N>` |
| any other running record, no `UnitFailed` yet | `<unit> is being built` |
| the same, after one | `<unit> is being remediated after round <N>`, N the failed one's |
| `Waiting(needs)` | `<unit> waits on <needs>`, the needs as spec 187 words them |
| `Ready` | `<unit> is ready to build` |
| `Blocked(Reviewing)` | `<unit> is in review round <N>` |
| `Blocked(RejectRecurrence)`, its latest `UnitFailed` an `is_reject` | `<unit> was just rejected in round <N> and is heading back to build` |
| the same, a compensation | `<unit> was taken back and is heading back to build` |
| the same, any other cause | `<unit> failed round <N> (<cause>) and is heading back to build` |
| `Blocked(Resumed)` | `<unit> was resumed after its escalation` |
| `Blocked(Building)` | `<unit> has started` |

An approved unit stands before its running record, since the gates that run on it then are part of
its integration. For any other the running record stands before the state, since a unit's status
moves only when a step ends: through the whole rebuild after a reject the log still folds to failed,
and the reject is `just` made only until that rebuild starts. A clause with no recorded round drops
the words that name one.

**THE PAGE, decided.** The brief fragment draws the parts with the drawing's headings and type, each
time through `window.rigger.words`, and under them the drawing's line: `Generated from the event log
at this scrubber position - the same words the agents and the adjudicator recorded, curated into one
page.` Every string goes in as text. The release lines are text a person copies, never a button, the
dock holding the buttons.

**CONSTRAINTS WALK, decided.**
- empty: a run with no unit reads its headline, its metadata line, `No unit has started.` and what
  happens next.
- repeated: a unit rejected twice has two lines, one per round; a decision recorded twice under one
  id is one line, the later record's; a unit landed twice reads its later landing.
- reverted: a compensated unit leaves `Landed`, and its clause is `was taken back`; its failure is
  no reject, so `Rejects and why` does not list it.
- DROPPED: a unit a re-plan superseded before it started is nowhere in the brief; one superseded
  after keeps its rejects, has its own clause and leaves the count with the owners.
- concurrent: two units landing in one second are listed in log order; a run with units both held
  and landed reads both.
- crash-resume: a relaunch adds nothing to the brief until it records something, and a dead driver's
  agents are never said to work.
- cold start: the brief draws once the snapshot has loaded, at the link's position. It needs no
  declaration but for a stage's title, which is then its name.
- existing data: with no owners recorded the count is `RunState::unit_tally`'s, as the status line's
  is; a compensation recorded before spec 96 is listed as a reject; a run recorded before spec 99
  counts each spawn's result figure.

**DOCUMENT EDITS, decided.** Criterion 1 rewrites docs/architecture-addendum-mission-control.md
section 6.6: admitted spawns for steps, the sources of each part, the release lines' condition; adds
this spec's row to the Delivery table and takes the brief out of row 97's.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; no route.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE BRIEF and THE SUMMARY: over spec 95's fixture streams at several positions,
  and a table of units in every row of the clause table, one rebuilding after a reject and one
  approved with a gate running among them, `view("brief", ..)` answers each part in order with its
  words, times and figures; a run that is done with a deferred gate owed and one that is
  release-ready read their own headline and Release; a run whose producer works, whose critique gate
  reviews, rejects and is planned for again, with `1 agent is working right now.` and no `Landed`
  line, is held, then escalates reads its sentence, and its one line once the gate approves; and one
  with no gate its producer's clause; a dead driver's run and a failed deferred gate read theirs; a
  ruling with one sentence, two, a heading first, a list number and none gives its first; a
  superseded decision and an obligation are absent, and one the conductor wrote names it; an empty
  log reads its one sentence; and a part with nothing in it is left out. This criterion OWNS
  `view("brief", ..)` and its table of clauses.
- [ ] a test proves THE PAGE: under node the served fragment draws every part of that answer, the
  times in the browser's zone, at the head and at a scrubbed position, a `usage` frame moves the
  tokens, and a ruling, a decision and a criterion each holding `<img src=x onerror=alert(1)>`
  appear as text. This criterion OWNS the brief fragment.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 2 drops the brief row |

## Before launch (operator)

1. Spec 188 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
