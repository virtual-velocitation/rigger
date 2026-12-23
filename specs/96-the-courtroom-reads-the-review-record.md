# 96 - The Courtroom reads the review record

## Goal

The log holds the review of every round: a `ReviewFinding` per finding, the adjudicator's
disposition (`spawn::Adjudication`, `crates/rigger-domain/src/spawn.rs`) and a `UnitFailed` per
rejected round. The console's Courtroom is a placeholder, so nobody can read that record as a case:
what a round raised, which findings stood, what the adjudicator ruled, and whether a third reject is
the first one's cause again. The adversary weighs the lenses' findings, but its record names files
and never the finding it weighs, so no reader can join the two.

This spec makes exactly these true, and nothing else:

1. An adversary records, on its `ReviewFinding`, which finding it weighs and its stance.
2. The Courtroom shows a unit's rounds, each round's findings with their stances and disposition,
   its verdict, and the decisions that govern the unit.
3. A unit with two or more rejected rounds shows whether they share a cause.

OUT: any verdict a reader derives, the record's own being the only one; opening the file a finding
names (194); the diff (specs 174 and 185); the Plan view (188) and the Briefing (189). The visual
contract is the planned side of `docs/design/mission-control-mock.html`, which spec 95's launch
commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 96 relies on | What spec 96 changes in it |
|---|---|---|
| 183 | the court fragment, `window.rigger`, `STATE.selection`, `STATE.run` | the court placeholder and its row of the placeholder test |
| 95 | the declaration's sections and their review cells, the theater's lanes, `console::title_of` | nothing |
| 173 | the wire's `meta.spawn`, `console::rounds`, the `liveness` object | nothing |
| 186 | what a unit's approval is, and the round each record is in | nothing |
| 197, 193 | `console::working_now`; `window.rigger.clock` and `words` | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the board threads 1's stances, and its `is_reject` reads 1's `compensated` |
| 3 | 2 | its lines draw under 2's board |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `review_protocol(actor, carries_cache)`, `REVIEW_FINDING_PROTOCOL` | `crates/rigger-conductor/src/conductor.rs`, `prompt_surface.rs` | the one text every lens and adversary prompt carries; it gains the stance for an adversary's |
| `spawn::review_step_of`, `unit_role_of`, `lens_agent_of` | `crates/rigger-domain/src/spawn.rs` | the step and the lens of the spawn that recorded a finding |
| `SpawnResult::adjudication`, `Adjudication`, `RequiredItem` | `spawn.rs` | the disposition, the cause, the required items |
| `drain_compensations`, `CAUSE_REJECT`, `UnitFailed` | `crates/rigger-conductor/src/conductor.rs`, `conductor/faults.rs`, `crates/rigger-domain/src/ledger.rs` | the record that takes a landed unit back |
| `contextgraph::query::file_of`, `sans_line_span` | `crates/rigger-domain/src/contextgraph/query.rs` | the file an entry names, and the line it cites |
| `round_findings_block`, `finding_line` | `crates/rigger-conductor/src/conductor.rs` | the round's findings by id, in the adjudicator's prompt |
| `BlastRadiusComputed`, `metrics::recorded_radius`, its one decoder | `crates/rigger-domain/src/metrics.rs` | the files of a unit; the decoder also answers `precise` |

**THE STANCE, decided.** A `ReviewFinding` gains one field, `weighs: {finding, stance}`, `finding`
the id of the finding it weighs and `stance` `uphold` or `refute`, left out by a finding that weighs
none. `about` keeps its meaning, the files. The contract text is one constant,
`prompt_surface::ADVERSARY_STANCE_PROTOCOL`, which `review_protocol` adds after
`REVIEW_FINDING_PROTOCOL` when `review_step_of(actor)` answers the adversary kind, so a unit's, a
critique gate's and a canary's adversary are each told it, for each finding their prompt lists, and
a lens is not. A unit's adversary prompt closes on `round_findings_block`, the list by id that the
adjudicator's closes on, so it is handed the ids it weighs. `finding_line` ends a record that has a
`weighs` in `upholds <id>` or `refutes <id>`. No persona file changes. The prompt grows by the
constant, at most 1 KiB, and by that list, the bytes the round's adjudicator prompt already carries
and no more. An adversary records its stances as findings today, in prose alone, so the graph's
fold, the metrics, the run notes, a later round's roster and the canary's score read such a record
as they do now. A `weighs` no reader can parse is none.

**A REJECT, decided.** `drain_compensations` takes back a landed unit by a `UnitFailed` with the
cause `reject`, and only its event's metadata tells it from a verdict. The body gains one field,
`compensated: true`, left off the wire otherwise (criterion 1), and `ledger::is_reject(event)`
answers whether a `UnitFailed` has the cause `reject` and is no compensation (criterion 2, whose
tabs are its first caller). Every count and list of rejects here and in specs 188 and 189 reads it.
A log written before the field counts a compensation as a reject.

**THE BOARD, decided.** `view("court", {position, unit, round, declaration, liveness})` folds the
events up to the position. A record belongs to the unit and round of the spawn that recorded it
(`meta.spawn`, or for a verdict the result's own id), by `console::rounds`; a finding recorded with
no spawn names no unit, so it is on no board. The emit callbacks of the test author and of
`run_speculation`'s implementer stamp `META_SPAWN`, as each other one does.
- Tabs: `<unit> · <n> rejects`, n its `is_reject` records, for each unit `RunState.units` holds
  whose lane has a review cell or which has a review spawn, in the theater's order; the producer's
  lane gives the critique gate's tab and none of its own. With no unit named, or one the run does
  not have, the board shows the unit of the latest review spawn, else the first tab.
- The round row: every round of the unit, `round <N>`, marked by the later of two records, rejected
  by a `UnitFailed` in it, whose cause is its tooltip, and approved by the unit's approval. The
  latest is shown until a person picks one.
- One tier per step of the unit's review cell in the declaration, labelled by the step's key, and
  `<key> step <k>` from the second step of a kind. A record goes to the step its spawn's role token
  names; a token naming a step the declaration lost opens a tier under that label. A unit whose lane
  has no review cell, the workflow being absent, unreadable or without its stage, draws the tiers
  its spawns' tokens name.
- A lens step's tier holds one card per finding its spawns recorded: the lens
  (`spawn::lens_agent_of` of its spawn's role token) as its colour stripe and its name, the
  finding's id, its location, its summary, and its disposition, the round's last disposition naming
  it (`upheld`, else `discarded`), or `open` with none. With none the tier reads `No findings
  recorded in this round.`
- Under a card its thread: every finding of the round whose `weighs` names it, `UPHOLD` or `REFUTE`
  and its summary, each labelled by its step. With no stance and an adversary step on the panel it
  reads `not weighed by the adversary` once the round has an adjudicator request or a mark, or once
  every spawn it requested of any adversary step, one at least, has a result; else `adversary has
  not weighed in yet`.
- The adversary: an adversary step's tier holds no card of its own and reads `its stances thread
  under the findings they weigh, each labelled by its step`.
- Under the board, every other finding: each of the round that is no lens card and no stance on a
  lens card or on a finding listed here for another reason, `recorded by the <role>`, `adversary` in
  an adversary's; so a stance on another stance, and one on a finding the round lacks, is listed.
  Each that has a `weighs` shows its stance and the id it weighs; and each of an earlier round that
  this round's verdict names, `from round <N>`. Each has its location, its disposition and its
  thread.
- The adjudicator step's tier holds the verdict card, from the round's last adjudicator result:
  `APPROVE` or `REJECT`, the round, the time, the cause, the required items, and as the ruling the
  result's output without its verdict line. The word is `APPROVE` when the round holds the unit's
  `reviewed` record, else `REJECT` when it holds an `is_reject` record, else `Adjudication.verdict`.
  So a `UnitFailed` that comes after the approve, a red gate, a conflict or a compensation, changes
  the round row's mark and tooltip and never the card. A card whose round holds a `reviewed` record
  ends in that record's evidence, which says when a reject converged or an earlier approve was
  reused; a round with no adjudicator result and that record draws its card from the record alone,
  and only when it holds no review spawn's request do its other tiers read `the approve was reused
  and no reviewer ran`; a standalone review stage with no adjudicator draws its tiers as any round.
- With no verdict and no mark the tier holds a `DELIBERATING` card while a review spawn of the round
  is in flight (`console::working_now`): the adjudicator's liveness entry's `latest_activity` at the
  head, else `the adjudicator is deliberating` when it is the one in flight, else `lenses and
  adversary still working`. With none it reads `no verdict recorded in this round yet`, and `this
  round ended with no verdict` once it is marked.

`Decisions governing this unit` lists the run's `DecisionMade` records that the unit's spawns
recorded (`meta.spawn`), the producer's with them on the critique gate's tab, or whose `governs`
names, by A LOCATION's file, one of the unit's files: those of its latest
`BlastRadiusComputed.precise`, of its findings' locations and of its verdicts' `required` items.
With none of these on the log it lists every operator ruling, under `this unit's files are not
recorded`. `console::court::author(event)` answers who made a decision: the persona of its spawn;
`conductor` for an id that begins `plan-intent:`, `plan-landed:` or `unmatched-proposal:`, three
constants the conductor's writers and this read share; else `operator`. Operator rulings come first,
then log order. The latest record of an id is the one shown; one that a later record of another id
`supersedes` is replaced in its place by that one; an obligation (`obligations::is_obligation`) is
not listed.

**A LOCATION, decided.** `console::court::location(entry)` answers an entry's file, `file_of` the
entry without its line span (`sans_line_span`), so `a.rs`, `a.rs:12` and `a.rs::f` are one file; and
the first line of the span, when it cites one of 1 to 9 digits from 1 up. A finding's entries are
its `about`, then its `file`, and its location is the first. Nearly every recorded finding names a
file and no line, so its location reads as the path alone; it never guesses a line from the text. An
entry that names no file, one with no extension among them, is shown as text. A finding's other
entries follow in the same form.

**THE FINDING AUDIT, decided.** For a unit with two or more rejected rounds, those with an
`is_reject` record, `view("audit", {position, unit})` groups what rejected them. A rejected round's
causes are its verdict's `required` items, `path` the file and `finding` the wording; with none,
every finding its disposition upholds, whichever round recorded it, but a record with a `weighs`, by
its location and its summary. Two causes join when either holds:
- their file is one file; a cause with no file joins by wording alone;
- `console::court::wording_overlap` of their texts is at or above 0.5: the Jaccard index of their
  word sets, the text lowercased and split on every character that is not alphanumeric, `_` or `:`,
  each piece trimmed of leading and trailing `:`. A piece of digits alone is the word `#`, any other
  of two or more characters is a word, and `the a an of to in is and or not it this that for on with
  be by as at` are left out. Two empty sets score 0.

The court fragment draws this view under the board, a block criterion 3 adds: it asks for the shown
unit at each draw, and inserts the lines and the tooltips as text. A group is a connected set of
causes under those joins, N the number of rejected rounds holding one of them. A group is a new
cause when N is 1 and one cause reached through N paths from 2 up. Its line is `<location> · one
cause · <N> paths (r<a>, r<b>, ...)` or `<location> · new cause · r<a>`, repeated causes first, its
causes' texts in the tooltip; `<location>` is its earliest cause's file, `(no file)` for none, with
` +<k>` for k others. A rejected round with no cause recorded has the line `r<a> · no cause
recorded`. A unit with two or more failed rounds and fewer than two rejected ones reads `no finding
audit: <n> failed rounds, <k> by review`, since the dock's reject recurrence counts every failure.
The wording overlap does not exist at the base, so the function is new, pure and in the core.

**CONSTRAINTS WALK, decided.**
- empty: with no tab the page reads `no unit has started`; a unit with no round shows its tab with
  `0 rejects` and `no round yet`; a round whose gates failed before its review shows its tiers'
  empty sentences, and its mark's cause; the audit draws nothing below two failed rounds.
- repeated: findings recorded twice under one id by one spawn's attempt are one card, the later
  record's. One id in two rounds is a card in each, and a stance threads in its own round.
- reverted: a compensated unit's round is marked rejected and adds no reject to the count; the audit
  leaves it out.
- DROPPED: a step or a lens the declaration lost keeps its tier. A superseded unit keeps its tab
  while it has a lane.
- concurrent: a speculation's candidates are one round, so their findings share its board, a stance
  or a disposition finds the card of its own candidate first, and its verdict is the last result's;
  findings of a tier are in log order.
- crash-resume: a relaunched adjudicator's later result is the one read, and one that ended with no
  verdict draws no card while its rerun works; a finding of the spawn it replaced stays, being of
  the round.
- cold start: a link naming a unit and round shows them once the snapshot has loaded, and the latest
  round for one the unit does not have.
- existing data: a record with no `weighs` is listed as the adversary's own; a disposition recorded
  before the verdict field has its word from the round's `reviewed` or reject record.

**DOCUMENT EDITS, decided.** Criterion 2 rewrites docs/architecture-addendum-mission-control.md
section 6.3: its review-record paragraph to `weighs`, `about` as files, `console::rounds` and the
recorded `Adjudication`; its drawing's `file:line` to a file; strikes section 3's sentence that a
finding's `about` opens a transcript; and rewrites the Delivery row spec 183 gave this number.
Criterion 3 rewrites 6.3's audit sentence and the drawing's audit line.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a view or a route answers as text
  (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE STANCE: the prompt served to a unit's adversary at either step, to a
  critique gate's and to a canary's carries `ADVERSARY_STANCE_PROTOCOL` once and a lens's does not;
  a unit's adversary prompt lists the round's findings by id, a stance among them reading `refutes
  f1`; a finding with a `weighs`, with none and with one of the wrong shape each fold into the graph
  and the metrics as they did; and a compensation's record carries `compensated` and a verdict's
  reject does not. This criterion OWNS the constant, `weighs` on the record and `compensated`.
- [ ] a test proves THE BOARD and A LOCATION: over a recorded stream whose panel repeats a kind,
  `view("court", ..)` answers the tabs with their counts, the rounds with their marks, each finding
  in its step's tier with its disposition, one that names it both ways among them, and each of its
  four threads; under the board an adversary's own finding, a stance on an unknown id, a second
  adversary's stance on the first's and an earlier round's finding upheld again; the verdict card of
  a reject, of one that converged, of an approve whose gate then went red, reading `APPROVE` in a
  round marked rejected, of a reused approve, of an approve by a stage with no adjudicator, whose
  lens cards stand, and of a result with no verdict line while its rerun works; the deliberating
  card at and below the head; the tabs over a declaration with an `error` and over none; and the
  governing decisions in order, one superseded, one an obligation, and those of a unit with no
  recorded file; each of the three authors; a location table (a path, one with a line, with a span,
  with an entity, a line of ten digits, a name that is no file, two entries, none) answers its file
  and line; `is_reject` answers a verdict's reject, a compensation, another cause and a compensation
  recorded with no mark; and on the served page a summary, a ruling and a decision each holding
  `<img src=x onerror=alert(1)>` appear as text. This criterion OWNS `console::court`'s board, the
  location, `is_reject` and the court fragment but its audit block.
- [ ] a test proves THE FINDING AUDIT: over a unit with five rejected rounds and a compensated one,
  two causes of one file are one cause through two paths, a third at another file that shares their
  wording joins them with ` +1`, one that shares neither is a new cause, a finding upheld again in a
  later round counts both, and a round with no cause has its line; a unit with two failed rounds and
  one rejected reads its sentence; and `wording_overlap` answers a table (one text twice, two that
  differ in a number and a stop word, a pair at the bound and one under it, a `a::b` path, two empty
  texts); and under node the court fragment draws the shown unit's lines, and another unit's once
  its tab is picked, a cause's text and a file each holding `<img src=x onerror=alert(1)>` as text.
  This criterion OWNS `view("audit", ..)`, `console::court::wording_overlap` and the fragment's
  audit block.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `the_conductor_protocols_are_their_groups_on_each_branch`, `every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in` | `crates/rigger-conductor/src/conductor/tests.rs` | criterion 1: gain an adversary's row; the two `review_protocol` rows keep |
| `CLASS_TABLE`, `prompt_groups` | `crates/rigger-conductor/src/prompt_surface.rs` | criterion 1: gain the constant, `CONTRACT` |
| `expected_tasks` and the tests that read it | `tests/critique_method_persona_periphery.rs` | criterion 1: the critique adversary's text gains the constant |
| the test of a compensated unit's record | `crates/rigger-conductor/src/conductor/tests.rs` | criterion 1: gains `compensated` |
| `review_agents_emit_findings_via_the_review_protocol` | `crates/rigger-conductor/src/conductor/tests.rs` | keeps |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 2 drops the court row |

## Before launch (operator)

1. Specs 175 and 186 are landed, and this file replaces `specs/96-courtroom-and-plan.md`.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
