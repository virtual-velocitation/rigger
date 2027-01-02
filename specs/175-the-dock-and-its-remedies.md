# 175 - The dock and its remedies

Spec 322 replaces this spec's deferred gate, heartbeat, idle and release-ready entries and its
resume command. Spec 323 replaced its Next: the rail's Next block draws what `console::next` answers.
Left here: the Run section, buttons and remedies, the manual review entry and the tone colours.
Spec 325 builds the Run section, so it is no longer left here.

## Goal

The console's dock is a placeholder. A person cannot see on the page what the run does next, what
waits on them, or what to do about it: `console::dock` (`crates/rigger-console/src/console/mod.rs`)
lists four kinds of entry whose remedy is prose in the entry's detail. A stale agent, a failed
deferred gate and a run paused for a person's review are no entry at all.

This spec makes exactly these true, and nothing else:

1. One table gives each kind of entry that needs a person its buttons, each a label and the command
   it stands for.
2. The Needs you list holds every entry that stands at the position, among them a failed deferred
   gate, a unit a person must review, a stale agent, a run that has stopped moving and a run ready
   to release; `rigger status` prints each of them the log alone answers.
3. The Next list holds one line per lane that has not ended, read from the lane's one state.
4. The Run section and the dock's markup draw on the page, every button drawn and disabled.

OUT: what a click on a button performs (spec 172, which removes `disabled`); the health strip and
the status line (176); the dock while the Fleet tab is shown (97); and two defects of
`RunState::release_ready`, which the dock shows as `rigger status` does: it answers once every unit
has landed though a deferred gate has yet to run, `RunState::done` reading only a recorded failure;
and it keeps answering after the run's work is merged, since the log records no merge. The visual
contract is the planned side of `docs/design/mission-control-mock.html`.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98,
177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 175 relies on | What spec 175 changes in it |
|---|---|---|
| 183 | the dock fragment, `window.rigger`, `STATE.run`, the redraw at every frame | the dock placeholder and its row of the placeholder test |
| 193 | the `at` form of a time, `window.rigger.clock` and `words` | `words` joins one part more, an age |
| 95 | the theater's sections and lanes, `console::title_of`, the snapshot's `declaration` and its `changed`, `run_branch` and the fetch that reads the snapshot again | that fetch takes every value of the snapshot that is the run's |
| 173 | the `liveness` object with `stale`, VIEW INPUTS, `spawn::working`, `console::rounds`, `console::spawns_admitted`, a card's persona | nothing |
| 186 | `blocker::unit_state`, `console::running_step`, the duration's wording | nothing |
| 197 | `console::frontier`, `console::working_now`, `console::deferred_owed`, the `frontier idle` entry of the `dock` facet and its detail's parts | that entry gains its title and its buttons |
| 187 | `Waiting` and its needs, `Ready`, the count over the template's owners | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | each entry carries the buttons 1's table gives its kind |
| 3 | 2 | 2 owns the view's inputs and its reply |
| 4 | 2, 3 | it draws 2's and 3's lists |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `console::dock`, `AttentionEntry`, `attention_kind_rank`, the `ATTENTION_*` kinds | `crates/rigger-console/src/console/mod.rs`, `crates/rigger-domain/src/ledger.rs` | the kinds the log alone answers, now six, which `rigger status` prints from the same call |
| `RunState::release_ready`, `ReleaseReady::pr_command` | `ledger.rs` | the release-ready entry and its two lines |
| `DeferredGateFailed {gate, evidence}`, `RunState::deferred_gate_failed` | `crates/rigger-conductor/src/conductor/gates.rs`, `ledger.rs` | the recorded failure; its verdict is replayed on every later step, so it stands for the run |
| `referenced_id`, `file_of` | `crates/rigger-domain/src/contextgraph/query.rs` | the file a finding's `about` entry names |
| `RunState.manual_review` | `ledger.rs` | the units a person must review |
| `RunState::done` | `ledger.rs` | which start resumes the run |
| `RunHeld.needs_person`, which `run_store.rs`'s `escalated` sets as a hold is recorded | `crates/rigger-domain/src/run.rs`, `crates/rigger-store-sqlite/src/run_store.rs` | whose a hold is |

**THE REMEDIES, decided.** `ledger::remedy_of(entry, subject)` is the one table from a kind to its
buttons, in order, each `{label, command}`, `subject` holding what the titles and commands name. The
change that adds it has the `dock` facet `view` answers today give each entry its title and buttons.
The closed set gains four kinds beside spec 197's, and `attention_kind_rank` orders the ten: held,
escalated, spec defect, `ATTENTION_DEFERRED_GATE_FAILED`, `ATTENTION_MANUAL_REVIEW`, reject
recurrence, `ATTENTION_HEARTBEAT_STALE`, `ATTENTION_FRONTIER_IDLE`, `ATTENTION_RELEASE_READY`,
released. The dock lists no `released` entry, so that kind has no row.

| Kind | Title | Buttons, label: command |
|---|---|---|
| held | `held` | `Release`: `rigger release` |
| escalated | `<unit> escalated (awaiting a human)` | `Read the lesson`: `rigger peers <file> ...`, over the files of the unit's latest round; `Amend spec`: the run's spec path, read-only; `Resume unit`: `rigger resume-unit <unit>`, for a unit with a branch of its own |
| spec defect | `<unit> stopped on a spec defect` | `Amend spec`: the run's spec path, read-only |
| deferred gate failed | `deferred gate failed · <gate>` | `Amend spec`: the run's spec path, read-only |
| manual review | `<unit> awaits a human` | `Resume run`: the resume command |
| reject recurrence | `reject recurrence · <unit>` | `Run finding audit`: `finding audit of <unit>`, which is spec 96's audit in the Courtroom and no verb; `Emit scope decision`: `rigger emit DecisionMade '<json>'` |
| heartbeat stale | `heartbeat stale · <spawn>` | `Check liveness`: `rigger status --json`; `Resume run`: the resume command |
| frontier idle | `frontier idle` | the two of heartbeat stale |
| release-ready | `release-ready` | `Push pr/ head` and `Open PR`: the two lines of `ReleaseReady::pr_command`, in order |

A button is drawn only with a command its verb accepts in the state it is drawn in. So the resume
command is chosen once, by `ledger::resume_command(run, changed)`, `changed` the declaration's (spec
95), whether the definition differs from the one the run pinned:
- none while `RunState::spec_defect_reason` holds, since every start then begins a new run or is
  refused; `Resume run` is left out and the way on is that entry's `Amend spec`;
- else `rigger run <spec>`, with `--adopt <run>` unless `RunState::done` holds, a deferred gate
  being what is left then: a start refuses to adopt a done run by its id, and one that names the
  unchanged spec goes on with it;
- and `--rebase-definition` when the definition changed or a unit waits for a person's review, which
  an edit of the workflow ends: a start without the flag is refused as definition drift. When it
  changed, the entry's detail ends in ` The workflow changed since this run began, and resuming
  takes the change.`

And `Resume unit` is left out for a unit whose entry in `RunState.plan` holds no `agent`, a critique
gate or a standalone review stage: it works in a throwaway tree and has no branch to resume.

The files of a unit's latest round are those its findings name: `file_of` the `referenced_id` of
each `about` entry of the `ReviewFinding`s `console::rounds` places in that round, each once, an
entry that names no file left out. `<json>` is printed as it stands, a place a person fills. With
none the command names no file, which reads every file's records. A button whose command names a
spec is left out when the run recorded none.

**NEEDS YOU, decided.** `view("dock", {position, declaration, liveness, run_branch, base})` answers
the three sections. Needs you holds, in `attention_kind_rank`'s order:
- the entries of `console::dock` at the position, each with its own detail. It gains the two below,
  so `rigger status` prints them from the same call and its word follows by the rule it has, `held`
  beside a `held` entry alone and `needs-you` beside any other;
- from `console::dock`, one entry per gate a `DeferredGateFailed` names, in log order: `<gate>
  failed at the end of the run: <the first line of its evidence>`, or up to the colon with none;
  `AttentionEntry` carries the gate, left off the wire when empty;
- from `console::dock`, one `manual review` entry per unit of `RunState.manual_review` with no
  `SpawnRequested` after its latest `ManualReview`: `its stage is declared manual - change its
  autonomy, then resume the run.`, since no verb approves one;
- one `heartbeat stale` entry per spawn `working_now` answers whose liveness entry carries `stale`
  (spec 173, the driver's own stop rule), in request order: `no beat for <age>, at or past the
  <bound> bound.`, the bound its request's `max_wall_clock`;
- spec 197's `frontier idle` entry while the frontier is idle;
- the release-ready entry, `every unit integrated.`, exactly when `RunState::release_ready` answers
  for `run_branch` and `base`, the function and the values `rigger status` prints its lines from:
  `base` is the one the run recorded, else the one the dash resolves, as `build_state` reads it.

A detail that holds an age is a list of parts, the age spec 197's `{age: <seconds>}`. This spec adds
that part to `window.rigger.words`, which prints it in spec 186's duration wording against the
latest `now_ms` the page holds.

The view adds every entry but `console::dock`'s, each needing a beat, the clock or the branch, which
the fold behind `rigger status` does not take; status has lines of its own for a beat's age and for
a release. Whose a hold is, `console::dock` reads as now, from `needs_person` of the hold's latest
`RunHeld`: a person's is listed, an operator's hold and a fault that came back after a release among
them; the orchestrator's, a conductor's first fault among them, is listed nowhere here, the status
line's `held` and the HELD line of `rigger status` naming it. With no entry at all the section reads
`Nothing needs a human right now. Walk away - you will be tapped.`

**NEXT, decided.** Next holds at most one line per lane, in the theater's order, for each lane whose
unit's state is none of `Landed`, `LeftAtItsEnd` and `Blocked(Escalated)`. A lane's unit is the one
spec 186 reads for it, and in the two rows of a working card the one that card's spawn names, so a
re-plan is the producer's; it is printed by its id, or by `console::title_of` when a declared stage
has that name. N is always spec 186's round. A unit with a `manual review` entry has no line. Else
the line is the first of these that fits:

| The lane | The line |
|---|---|
| its running step is a working card of the adjudicator kind (`spawn::review_step_of`) | `adjudicator rules on <unit> round N` |
| its running step is any other working card | `<persona> finishes round N on <unit>` |
| its running step is the gates | none |
| `Blocked(RejectRecurrence)` or `Blocked(Resumed)`, no record of the unit having opened a round since its latest `UnitFailed` | `<unit> re-spawns for round N+1`, N that failure's |
| `Waiting`, its one unmet need the per-unit template | `<stage> runs once every <needed stage> unit lands (<landed> of <total>)`, the count spec 187's over the owners, and `(no units planned yet)` with no owner recorded |
| any other `Waiting` | `<unit> unblocks when <needs> land`, the needs as spec 187 words them |
| `Blocked(ApprovedNotIntegrated)`, or `Blocked(Resumed)` with the status `Reviewed`, for a unit the conductor integrates: its stage's `on_pass` is `merge` or absent, or it is the producer or the critique gate | `<unit> <Outcome> is next, round N approved`, `<Outcome>` the lane's outcome cell title |
| `Ready`, or `Blocked(Building)` with no `done` | `<unit> is ready to build` (no spawn yet, needs landed) |
| any other state, `Held` among them when the lane has no running step | none |

A state whose record is in no round drops the words that name the round.

Then one run line, the first that holds: `deferred gate <gate> failed on the run branch` for the
first a `DeferredGateFailed` names; `deferred gates run on the run branch` while one of
`deferred_owed` is running, which it also does in a run with an escalated unit, or once every unit
the run owes has integrated and one is left; and `release-ready` when `release_ready` answers. The
line marked now is the first of a working card, else the first that is no `Waiting` lane's, else
none.

**THE RUN SECTION AND THE MARKUP, decided.** The Run section shows the spec's file name, the base,
the admitted spawn count through `console::spawns_admitted`, the agents in flight at the position
(`working_now`), the `DecisionMade` and the `ReviewFinding` records up to it, and the latest
decision's id and time; a value not recorded, or not read yet, leaves its row out. The dock fragment
owns what the page hands the view: it keeps the snapshot's `run_branch` and `base` in `STATE.run`
beside the declaration and passes the liveness object at the live position alone. Spec 95's second
read of the snapshot, after a `RunStarted`, takes every value of it that is the run's into
`STATE.run`, these two and those a later spec adds. The fragment draws the three sections in the
mock's markup. An entry's tone is the mock's: `crit` for escalated, spec defect and deferred gate
failed, `good` for release-ready, else `warn`. Each button is the mock's `.act`, the first of an
entry `primary`, its label as its text, its command as its `title`, and `disabled`.

**CONSTRAINTS WALK, decided.**
- empty: a run with no events shows the empty sentence, no Next line and zero counts; one with no
  lane has the run line alone.
- repeated: a gate's failure recorded twice is one entry, and so is a resumed unit that escalates
  again, an entry being a state and not a crossing.
- reverted: a unit a compensation takes back is `Blocked(RejectRecurrence)`, so it has its line
  again and the run line goes. A released hold leaves the list.
- DROPPED: a unit the latest `DagRecorded` no longer names, and one whose stage left the
  declaration, has the lane spec 95 gives it and its line by the same table; a deferred gate the
  plan no longer names is not owed.
- concurrent: several stale spawns are one entry each, and a replaced one none; lenses side by side
  give their lane one line, the latest card's.
- crash-resume: a relaunch replays a failed deferred verdict, so its entry stands; a dead driver's
  run has the idle entry until the relaunch's first record.
- cold start: the page draws from the snapshot. After a `RunStarted` frame there is no release-ready
  entry until the snapshot's second read answers.
- existing data: a finding that recorded no spawn is in no round and gives no file.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 4 rewrites
section 6.8's Next, Needs you and Run paragraphs to this design, strikes `halted` and the copyable
chips, and adds this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No stage, persona or role name of a project is written in a view.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE REMEDIES: `ledger::remedy_of` answers the table row by row with the unit,
  spawn, spec, run, files and release lines filled in, a unit whose latest round's findings name two
  files, one of them once by a line and once by an entity, giving two, and a run with no recorded
  spec giving no button that names one; over one run in each state the resume command tells apart, a
  spec defect beside a paused unit and a changed definition among them, running and done, and over
  an escalated unit with a branch and an escalated critique gate, each command is parsed by its
  verb's own parser and refused by none of that verb's checks for the run's state (an impossible
  adoption, a drifted definition, a missing branch); the `dock` facet answers them for each kind
  `console::dock` lists; and `attention_kind_rank` orders the ten kinds. This criterion OWNS
  `remedy_of`, `resume_command`, the four kinds and the rank.
- [ ] a test proves NEEDS YOU: at several positions of a recorded stream the list holds the entries
  the Design states with their titles, details and buttons, no `heartbeat stale` or `frontier idle`
  entry below the head, and the empty sentence with none; a run stopped on a failed deferred gate
  and one with a unit paused for review each have the entry there and, by the same line, in `rigger
  status`, whose word reads `needs-you`; a conductor's fault has no entry on either at its first
  hold and has one on both at the hold after a release; the release-ready entry stands at each
  position where status prints its lines and at no other; and under node `words` prints an `{age}`
  part against the page's latest `now_ms`. This criterion OWNS the Needs you section, the view's
  inputs and reply, `console::dock`'s two entries and the `{age}` part of `words`.
- [ ] a test proves NEXT: over the fixture streams of specs 186 and 187 each lane has the line of
  the first row that fits, or none, in the theater's order, with the working card's marked now
  though a waiting lane stands before it, a critique gate's round, a re-plan, a resumed unit between
  two steps and an approved unit that never lands among them; a run line reads the deferred gates
  while one is `not run` and while it runs, beside an escalated unit too, the failed gate after its
  failure, and `release-ready` after its pass. This criterion OWNS the Next section.
- [ ] a test proves THE RUN SECTION AND THE MARKUP: the section shows each value the Design names at
  a position; and the served page draws the three sections, each button an `.act` whose text is its
  label and whose `title` is its command, the first `primary`, each `disabled`, a unit id holding
  `<img src=x>` drawn as text; and it draws a release-ready, a stale and an idle entry from a
  snapshot, a second one after a `RunStarted` and a `liveness` frame. This criterion OWNS the Run
  section, the dock fragment, the page's inputs to it and the dock's row of the placeholder test.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests of `console::dock` and `dock_and_statusline_are_clean_on_an_empty_run` | `crates/rigger-console/src/console/mod.rs` | keep: the four kinds, their order and the rule for a hold stand |
| `a_spawn_the_api_refuses_holds_the_run_for_the_orchestrator_then_a_person`, `an_operator_hold_stops_a_run_for_good_until_its_release` | `tests/cli.rs` | keep, their assertions unchanged: a hold is listed only when it is a person's |
| the `rigger_status_*` tests, `console_dock_and_statusline_are_reachable_directly_over_a_real_store_round_trip` | `tests/console_status_periphery.rs` | keep: none seeds a manual review or a failed deferred gate |
| `done_and_the_statusline_count_what_the_run_owes` | `crates/rigger-console/src/console/mod.rs` | criterion 2: its failed deferred gate row reads `needs-you` in place of `healthy` |
| `view_answers_a_single_named_facet` | `crates/console-core/src/lib.rs` | keep: it asks for the status line alone |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 4 drops its dock row |

## Before launch (operator)

1. Spec 197 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
