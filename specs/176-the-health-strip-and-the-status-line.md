# 176 - The health strip and the status line

Spec 325 builds the health strip with its budget chip.

## Goal

The console's health strip is two grey dots, and the status line `console::statusline`
(`crates/rigger-console/src/console/mod.rs`) names the first unfinished unit and nothing about it,
counts the producer, the critique gate and each run-once stage as units, and says nothing of the
spawns the run admitted. A person glancing at the page or at the editor's line cannot tell whether
agents beat, whether the store can be read, or which step a unit is on: a failed store read reaches
no page at all (`serve_console_stream`, `crates/rigger-dash/src/dash.rs`, retries it in silence).

This spec makes exactly these true, and nothing else:

1. The health strip shows three signals of the run, heartbeats, frontier and churn, each with its
   figure.
2. It shows two signals of the page's own reads, dash and store, and a failed store read reaches the
   page with its text.
3. A budget chip shows the run's tokens at the position.
4. The status line names a running step, a per-unit lane's before any other, counts the per-unit
   lanes alone and ends in the admitted spawns, one text on the page, in `rigger status` and in the
   editor.

OUT: the dock and `console::frontier` (spec 175); the drive lane (173); a budget cap, since
`defaults.budget` is refused at its line (`reject_retired_key`,
`crates/rigger-config-files/src/config_store.rs`) and nothing replaced it; the card of an instance
whose store cannot be read (97). The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 176 relies on | What spec 176 changes in it |
|---|---|---|
| 183 | the health and statusline fragments, `STATE.run`, `FRAMES`, `connectStream`, the one function that fills the page from a snapshot | `FRAMES` gains the `store` and `heartbeat` rows; that function tries again after a failure; `goTo` sets `STATE.live` from the position |
| 173 | the `liveness` object and `stale`, VIEW INPUTS, `console::rounds`, `console::spawns_admitted` | nothing |
| 174 | `console::figure_at`, `STATE.run.usage` and the page's one stream | nothing |
| 175, 193 | `console::frontier`; `console::working_now`, which passes over a unit's requests made before its latest `UnitIntegrated` or `UnitEscalated` and keeps a later one; `window.rigger.clock`, `scrub_track`'s `at` | nothing |
| 95 | `DagRecorded.plan` | `DagUnit` gains `under` |
| 184, 186 | `RunState::left_at_its_end`, which `statusline` already passes over; `console::running_step` | the choice of a unit's running record leaves `running_step` and both read it |
| 187 | `RunState.owners`, the landed and total count over a set of ids | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1, 3 | none | |
| 2 | 1 | it adds the chip to 1's view and fragment |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `blocker::awaits_finding_audit` | `crates/rigger-domain/src/blocker.rs` | churn |
| `console::fold`, `RunState::unit_tally`, `owes_an_unstarted_unit`, `done` | `console/mod.rs`, `crates/rigger-domain/src/ledger.rs` | the status line's facts; `fold`'s signature stands |
| `console_turn_route`'s provider error, `serve_console_stream`'s poll | `dash.rs` | where a failed read is known |
| `dash_attach_run`, `dash_attach_inputs` | `src/cli/dashboard.rs` | an attached instance's read, whose error they drop (`unwrap_or_default`) |

**THE RUN'S SIGNALS, decided.** `view("health", {position, liveness, usage})` answers three signals,
each ok, warn or bad with its figure, and the budget chip:
- `heartbeats <k> of <n>`: of the spawns `console::working_now` answers, those whose liveness entry
  carries no `stale`; bad when one does. A request a retry replaced is in neither number;
- `frontier <age> ago`: the age `console::frontier` answers, spec 175's function; warn while it is
  idle;
- `churn <n> awaiting audit`: the units `blocker::awaits_finding_audit` holds of at the position;
  warn at one or more.

Heartbeats and the frontier's age describe the head as last read. Below it, where the page passes no
liveness object, while `dash` or `store` is not ok, and for a frontier with no age, each is its name
in the mock's grey with no figure; churn reads the position as ever. The cursor on the head is the
head however it got there: `goTo` sets `STATE.live` from the position.

**THE PAGE'S SIGNALS, decided.** `dash` and `store` are states of the page's own reads, not of the
run, so the page keeps them outside `STATE.run`, no core view answers them, and they read the same
at every position.
- `dash` is the stream's state: ok while the `EventSource` is open, warn while it reconnects or is
  closed, and warn once no frame of any kind has come for 45 s, three of the server's heartbeats,
  which gain a row in `FRAMES`. Its `open` and `error` are the source's own events and no frames, so
  `connectStream` handles them beside `FRAMES`, and each change of either dot runs `render`.
- `store` is the server's last read of the run, its events, its progress lines and its turns: ok, or
  bad with the first error of the three as its tooltip. `dash_read_progress` and the read of the
  turns hand their error on in place of an empty answer; a `progress.db` that does not exist is no
  error. The stream gains a `store` frame, `{error}`, null for reads that succeeded: it opens with a
  null one, then sends one whenever a poll's answer differs from the last frame's. The snapshot
  serves the run while only progress or turns fail, with the same `store` value.

The snapshot route's 500 sets `store` bad from its body. The one function that fills the page from a
snapshot (spec 183), which `boot` and the closed-stream re-fetch call, then fetches again every 5 s
until it answers, which sets `store` ok and opens the stream; `boot` wires the page's controls
before its first call, so a tab and the palette work meanwhile.

`dash_attach_run` answers its read's error in place of an empty run, and `dash_attach_inputs` with
it, so an attached instance's failed read is a failed read on each route that reads it, `/api/state`
too, as a local one's is. An attached instance with no store file stays an empty run, as the attach
flow's rule is.

**THE BUDGET CHIP, decided.** It keeps the mock's place and form, `budget <N>k tok`: N the whole
thousands, rounded down and ungrouped, of `console::tokens_at(events, usage, live)`, the sum of
`console::figure_at` over the run's spawns at the position; `live` is true exactly when the page
passed a liveness object. The figure of a working spawn is a lower bound until its result is
recorded (spec 180), and below the head one with no result that ended it, a session stopped for
silence among them, adds nothing. It is a chip, not a signal: it has no state and no cap.

**THE STATUS LINE, decided.** `console::statusline` stays the one formatter behind `rigger status`,
its `--line` form and the page. The line is `<focus> . <landed>/<total> units . <health> . <N>
spawns admitted`, the last field `console::spawns_admitted` over the run's `SpawnRequested` events,
which `console::fold` counts.
- The units are those `RunState.owners` holds, the units each expanded template stands for, and
  those the planner proposed under a template with no criterion of its own, which `owners` leaves
  out: `DagUnit` gains `under`, the template's name on such a unit (`unmatched_fanout_proposal`) and
  off the wire on any other, and no need reads it. `console::per_unit(run)` answers them, in id
  order, for this line and spec 188. They are the per-unit lanes, so the producer, the critique gate
  and the run-once stages are none of them: `0/3` while the critique gate reviews a DAG of three
  units. With no owners recorded, which is a run with no spec, a log an older binary wrote or the
  moment before the first `DagRecorded`, they are `unit_tally`'s, as at the base.
- The focus is the first of those units, in id order, with a running step, as `<unit> <declared
  word> r<N>` (`C2 review r3`): the running cell's declared word unchanged (not its title), which is
  `review` for a token `spawn::review_step_of` reads, `gates` for a running gate, and else the
  template's name, the key `RunState.owners` holds the unit under. N is the round of the running
  record; a record in no round drops ` r<N>`. With none of them running a step it is the first other
  unit that is, in id order, `review` and `gates` as above and in place of the template's name its
  stage's own, so a plan, a critique or a check-in at work is named: `plan-critique review r1` while
  a reviewer judges the plan, `checkin gates r1` while a check-in's gate runs. With nothing running
  it is the first of them that started and is neither integrated nor escalated nor
  `left_at_its_end`, alone, so it reads `-` until a unit starts; else `-`. With no owners recorded
  the focus is the base's.
- `<health>` is the word the base picks, the first that holds: `needs-you` (a dock entry whose kind
  is not `ledger::ATTENTION_HELD`), `held` (the run is held), `working` (a blocker is recorded, or
  no spec defect and `RunState::owes_an_unstarted_unit`), `done` (`RunState::done`), else `healthy`.
  The dock here is `console::dock`, the entries the log alone answers: the ones spec 175 adds from
  the liveness object are the page's, and would give the terminal and the page two words.

`console::running_records(run, events)`, taken out of spec 186's `running_step`, answers in one pass
each unit's running record, its latest spawn of `working_now`, else its open `gate-start`, and none
for a unit left at its end. A landing or an escalation ends only the records before it: a spawn or a
`gate-start` recorded before its unit's latest `UnitIntegrated` or `UnitEscalated` is passed over,
and one after it is running. So the planner at work again after a critique reject, its unit landed
already, is named by the name of the producer's stage, `plan plan r1` where stage and unit are
`plan`; `running_step` maps a record to a cell and row of a lane, and the focus to a word. So
neither the terminal nor the page parses the workflow for the line. A spawn or gate record whose
body cannot be read is passed over, as `spawn::working` passes it, and still counts as admitted, so
`fold` gains no error.

The page draws each ` . ` as ` · ` after the mock's lead `claude code statusline ›`, the health word
in the mock's colour, and at the right edge `live` at the head and `replay · <time>` below it, the
time `scrub_track`'s `at`, and `replay` alone with none. One text on the three surfaces holds once a
store exists; with none the terminal keeps its own `no run recorded` line.

**CONSTRAINTS WALK, decided.**
- empty: an empty run reads `- . 0/0 units . healthy . 0 spawns admitted`, `heartbeats 0 of 0`, a
  frontier with no figure, `churn 0 awaiting audit` and `budget 0k tok`.
- repeated: two calls over one log print one line; a store that keeps failing with one text sends
  one error frame.
- reverted: a compensated unit leaves the landed count; a store that reads again sends a null and
  the dot returns, or answers the fetch the page repeats; a released hold gives the word its next
  answer.
- DROPPED: a unit a re-plan supersedes leaves the owners and so the tally, and its spawns' tokens
  stay in the budget; a stage that left the declaration changes nothing here, the line reading the
  log alone.
- concurrent: each open page's stream compares its own last `store` frame; `rigger status` and the
  page fold one log at one position to one line; two units with a running step give the first in id
  order.
- crash-resume: a dead driver's run reads `frontier` warn by spec 175's second rule and its spawns
  still count as heartbeats, since nobody watched their silence; a restarted server's stream opens
  with a null `store` frame again.
- cold start: before the first frame `dash` and `store` are the mock's grey, and the rest draws from
  the snapshot.
- existing data: a DAG recorded before `under` counts its owners alone; a run recorded before spec
  99 has no turns, so each figure is its result's; a run with no `gate-start` has no focus on its
  gates.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 1 rewrites
section 6.8's five signals and gives section 5 the `store` frame, criterion 2 rewrites 6.8's budget
chip, and criterion 3 rewrites 6.8's status line and the line in section 1's drawing from step age
to admitted spawns, its focus the running step and its count the per-unit lanes, and adds this
spec's row to the Delivery table. Criterion 1 also strikes the hold from the health strip in
docs/architecture-addendum-claude-code-integration.md, which the drive lane shows, and corrects the
doc comments of `dash_attach_run`, `dash_attach_inputs` and `serve_console_stream`.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; one new stream frame.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE RUN'S SIGNALS and THE PAGE'S SIGNALS: at several positions of a recorded
  stream `view("health", ..)` answers the three signals with their figures and states, a stale spawn
  bad and a replaced one in neither number, an idle frontier warn, one unit awaiting its audit warn,
  and heartbeats and frontier with no figure below the head; over a real socket a provider that
  fails, fails again with the same text, then reads gives three `store` frames in all, null, the
  error, null, and a progress store that is no database gives its error with the run still served;
  an attached instance whose store file is no database answers its error and one with no store file
  an empty run; and the served page draws the five dots, `dash` warn while its source reconnects and
  after 45 s with no frame, and after two failed snapshots draws the run the third holds. This
  criterion OWNS the five signals, the `store` and `heartbeat` rows of `FRAMES`, the repeated fetch,
  `dash_attach_run`'s error and the health fragment.
- [ ] a test proves THE BUDGET CHIP: `console::tokens_at` sums `console::figure_at` over a run's
  spawns at a table of positions, a working spawn's counting at the head alone; and on the served
  page a `usage` frame moves the chip. This criterion OWNS `console::tokens_at` and the chip.
- [ ] a test proves THE STATUS LINE: over fixture streams with recorded owners the line reads the
  focus, the count, the word and the spawns for an implementer, a test author, a running gate, a
  lens, the critique gate's round, a unit between two steps, a proposed unit no criterion matches, a
  check-in alone at work, a producer planning again after its unit landed, a landed run and an
  escalated unit, one unreadable spawn body among them; with no owners it reads the base's focus and
  count; `rigger status --line` prints that text over the same log; and the page draws it with
  `live` at the head and `replay` and the time below. This criterion OWNS `console::statusline`,
  `console::per_unit`, `console::running_records`, `DagUnit.under`, the count of spawns in
  `console::fold` and the statusline fragment.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `dock_and_statusline_are_clean_on_an_empty_run`, `done_and_the_statusline_count_what_the_run_owes`, the `statusline_*` rows of the `test_cases!` table | `crates/rigger-console/src/console/mod.rs` | criterion 3: read the line with its spawn count |
| `fold_reset_answers_console_folds_own_facts`, `view_answers_a_single_named_facet` | `crates/console-core/src/lib.rs` | criterion 3: the same |
| `rigger_status_reports_nothing_needs_you_on_a_clean_run`, `console_dock_and_statusline_are_reachable_directly_over_a_real_store_round_trip`, `rigger_status_shows_a_person_the_hold_in_its_held_line_statusline_and_needs_you_section` | `tests/console_status_periphery.rs` | criterion 3: the same |
| the four `*_without_materializing_*` tests that read the line | `tests/one_shot_reads_periphery.rs` | criterion 3: the same |
| `reset_runs_closes_a_dead_run_whose_checkin_is_landed_on_the_run_branch` and the tests that reach `assert_left_open` | `tests/reset_runs_closes_landed_run_periphery.rs` | criterion 3: the same |
| `status_line_on_a_clean_run`, `status_counts_landed_of_owed_and_says_done_only_when_every_owed_unit_landed` | `tests/statusline_command_periphery.rs` | criterion 3: the same; the owed count stands where no owners are recorded |
| `dash_attach_unknown_or_since_gone_instance_serves_empty_not_the_local_run`, `dash_attach_to_shared_instance_never_creates_a_store_under_its_root` | `tests/cli.rs` | keep: an absent store is an empty run |
| the 16 ms fold budget test and its fixture | `crates/console-core/src/lib.rs` | criterion 3: its 10,000 events gain recorded owners, spawns and gate starts |
| the tests that take the next frame after connecting | `tests/dash_console_stream_periphery.rs` | criterion 1: read past the `store` frame, their assertions unchanged |

## Before launch (operator)

1. Spec 175 is landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
