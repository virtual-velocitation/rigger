# 95 - The theater draws the declared workflow

## Goal

The console page cannot show the loops a project declares. Its Theater tab is a placeholder, the
core's `op_view` (`crates/console-core/src/lib.rs`) answers `units`, `blockers`, `dock` and
`statusline` alone, the snapshot (`console_snapshot_json`, `crates/rigger-dash/src/dash.rs`) carries
no declared workflow, and the log names a unit before it starts by its id alone
(`ledger::DagRecorded`).

This spec makes exactly these true, and nothing else:

1. `DagRecorded` carries, for each unit it names, the criterion, needs, agent and gates the
   conductor holds for it, and which of those gates wait for the end of the run.
2. The snapshot carries the declared workflow, projected once in the binary from the tree the run
   reads its configuration from, and the run's branch, which spec 175's dock reads.
3. `view("theater", ..)` answers the theater's sections, lanes and cells from that projection and
   the run's log at a position, and the page draws them.
4. A `Read from` disclosure shows the declaration and the declared word behind each title.

OUT: the cards, gate verdicts, lane states and drive lane (spec 173); the Agents view (174) and the
code endpoint (185); the dock (175); the health strip and status line (176); the other views (96,
97, 98, 177 to 179, 182). The visual contract ("the mock") is the planned side of
`docs/design/mission-control-mock.html`, which Before launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 95 relies on | What spec 95 changes in it |
|---|---|---|
| 167 | a run loads its configuration from its item's tree, and a landing re-pins the definition from that tree | nothing |
| 168 | `current_run_item(events)`, `run_branch_at(repo, events)`, and `DashInputs`' root, the repository root the request's inputs were read at | the snapshot route joins `/api/state` as a caller of `B` |
| 180 | `console_turn_route`, which serves the snapshot over its one `provider` call | its snapshot arm gains two fields |
| 183 | the theater fragment, `window.rigger`, the one run the session holds, the redraw at every frame | the theater placeholder; `STATE.run` gains the declaration |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1, 2 | none | |
| 3 | 1, 2 | it draws 1's record and 2's projection |
| 4 | 2, 3 | it adds two fields to 2's declaration and lists the titles 3 draws |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `workflow_text`, `parse_workflow` | `crates/rigger-config-files/src/config_store.rs` | the one read and the one parse behind `load_project_workflow`; `workflow_text` becomes `pub` |
| `definition_hash`, `hooks::resolved_helpers`, `run::effective_definition` | `config_store.rs`, `crates/rigger-driver/src/hooks.rs`, `crates/rigger-domain/src/run.rs` | the definition as it stands and the one in force, compared in the binary |
| `is_producer`, `critique_gate_name`, `is_fan_out`, `is_fan_out_template`, `first_stage_named`, `reviews_through_panel`, `ready_stages` | `crates/rigger-domain/src/wave.rs` | read by the projection in the binary; none moves |
| `Workflow::effective_review_panel`, `ReviewPanel::steps`, `ReviewStep::key` | `crates/rigger-domain/src/config.rs` | a stage's review rows and their labels; `key` becomes `pub` |
| `Kind::runs_inline` | `crates/rigger-domain/src/gate.rs` | which gates wait for the end of the run |
| `ledger::project`, `RunState.units`, `RunState.owed` | `crates/rigger-domain/src/ledger.rs` | the lanes |
| `spawn::item_tree_name`, `spawn::META_MARKER_ROOT`, `marker_root` | `crates/rigger-domain/src/spawn.rs`, `src/cli/mod.rs` | the item tree's directory under the scratch root the run recorded |

**THE PLAN IN THE LOG, decided.** `ledger::DagRecorded` gains `plan: BTreeMap<String, DagUnit>`,
`DagUnit {criterion, needs, agent, gates, deferred}`, defaulted and left off the wire when empty, so
an older record decodes as it does now. The conductor fills it where it writes the record
(`harvest_proposed`, `crates/rigger-conductor/src/conductor/planning.rs`) from the `Stage` it holds
under each id (`coverage`, `needs`, `agent`, `gates`), `deferred` the gates among them whose kind
does not run inline. For an id already integrated or terminal it writes the `DagUnit` of the latest
record that has one, when one does: a relaunch rebuilds such a unit from its first proposal and
skips its later refines, so the record alone still holds the plan it was built to. The conductor
appends when the units or that plan differ from the latest record (`ledger::recorded_dag`, which
answers the whole record). So a unit's criterion, needs, own agent and unioned gates are read from
the conductor's own answer, started or not, and no reader folds `UnitProposed` or derives a
baseline.

**THE DECLARATION IN THE SNAPSHOT, decided.** `serve_on` and `handle_conn` take one more provider,
`declaration: W`, `W: Fn(Option<&str>, &[Event]) -> Option<Declaration>`, which `console_turn_route`
calls for the snapshot alone, over the root and run events of its one `provider` call: no stream
poll and no other route reads the file. The binary's `W` reads the item's tree, `<scratch
root>/<item_tree_name>` for the item `current_run_item` answers, when the events hold a `RunStarted`
and that directory stands, and the root itself otherwise. One function, `run_item_tree(root,
events)`, finds that directory as the run's start made it: `item_tree_name` over
`Site::project_root` of the root, under the scratch root the latest of those events'
`SpawnRequested` that carries `META_MARKER_ROOT` recorded, never the dash's own environment, and
under `marker_root`'s for that root and its workflow's `defaults.workdir` only while none carries
it. `W` answers `None` with no root and when `workflow_text` finds no file, else the path of the
file it read and the parsed `Workflow`, or the error of the read or the parse. `cmd_dash`'s startup
`scratch_defaults` call stays as it is.

`dash::declared_theater(&Workflow)` projects the parsed workflow into `console::theater` types that
serialize both ways: a list of sections, each with its stage, whether it is per unit, and its cells
(THE THEATER). It runs in the binary, where `wave` is compiled, so no predicate moves to the core
lane and `Workflow` needs no serializer. The snapshot gains `declaration`: null with no file, else
`{path, sections, error}`, `sections` empty when `error` is set, to which THE READ FROM DISCLOSURE
adds `lines` and `changed`; and `run_branch`, 168's `B` over the same root and events. The page
keeps the declaration in `STATE.run` and reads it again, by a fetch of the snapshot from which it
takes nothing else, after a `RunStarted` and after each `UnitIntegrated` frame, since a landing is
what changes the item's file; an answer for a run no longer shown is dropped. The declaration
carries no budget: `defaults.budget` is refused by `Config::validate` (`reject_retired_key`) and no
field replaced it.

**THE THEATER'S SECTIONS, LANES AND CELLS, decided.** `view("theater", {position, declaration})`
folds the session's events up to `position`, or all of them with none, as `op_palette_commands`
does, never the ambient `session.current`; a fold that fails answers `op_view`'s `error` reply,
which the region shows. `RunState` gains `plan`, the latest record's. No stage, persona, role or
column name of a project is written in the view.
- Titles. `console::title_of(word)` shows a declared word in title case: the first letter of each
  word upper-cased, words split at `-`, `_` and spaces, each separator kept and nothing else changed
  (`plan-critique` reads `Plan-Critique`). It gives every column title, every section head and a
  lane's title where that is a stage name. The rows inside a cell stay the schema's keys as
  declared.
- Sections. The per-unit loop is the template the conductor expands, `first_stage_named(stages,
  is_fan_out_template)`; it draws one lane per unit under the head `Unit`. Every other stage is a
  run-once loop, one lane under the head `Run Once`, a second fan-out template among them. Sections
  follow the conductor's release order: `ready_stages` over the declared stages, called again with
  each answer added to the integrated and terminal sets until it answers none, every stage counted;
  a stage it never releases (an undeclared need, a cycle) comes last, by name.
- Producer and critique gate. The producer is `first_stage_named(stages, is_producer)`, the one the
  conductor pairs with the critique gate; any other stage that `produces` is a run-once lane with no
  review cell. The critique gate is `critique_gate_name`'s stage, whatever else that stage declares,
  as the conductor runs it. The critique gate draws no section: it is the producer loop's review
  cell.
- Unit lanes. The per-unit section appears once the run has started a unit no declared stage names,
  and from then holds a lane for every id of `RunState.units` and `RunState.owed` that no declared
  stage names, started or not, in id order, the order `rigger status` prints. A unit lane is titled
  `<unit id> · <criterion>`, the criterion from `RunState.plan`, else the unit's `spec_criterion`; a
  unit with neither shows its id. A lane's title is clamped to three lines, the full text in its
  `title` attribute. A run with no spec expands no template: when `RunState.units` holds the
  template's own name, the template draws one run-once lane.
- Cells, left to right, a block the stage does not declare drawing none: (a) the stage's agents,
  titled by the stage name, for a stage with an `agent`: the row `agent` (the unit's planned agent,
  else the stage's), and the row `test_author` when `defaults.test_author` is set and
  `reviews_through_panel` holds of the stage, since the conductor spawns a test author in no
  producer and in no standalone review stage; (b) `gates`, one chip per declared gate, a unit lane's
  from its plan when it has one, a gate of a deferred kind marked `runs once, at the end of the run`
  (a unit lane's by its plan's `deferred`), and on a producer's lane its deferred gates alone, since
  the conductor integrates a producer before any gate step; (c) the review cell, titled `review`, or
  by the critique gate's stage name, one row per step labelled by its key, a lens step's agents side
  by side, and from the second step of a kind the label `<key> step <k>`; (d) the outcome, on every
  lane but the closing section's, titled by the stage's `on_pass`, else its `produces`, else
  `merge`, which is what the conductor reads an absent `on_pass` as.
- Panels. A stage `reviews_through_panel` answers draws the steps of its `effective_review_panel`, a
  tiered panel its full steps. A critique gate draws its own `adversary` then `adjudicator`, the two
  `plan_critique_loop` spawns. A standalone review stage draws `fan_out_lenses` as the lens step,
  then its `adversary` and `adjudicator`, no cell (a), and its review cell comes before its gates
  cell, the order `run_fan_out_review_loop` runs them.
- No declared home. With no declaration, one that does not parse, or no template for the run's
  units, each recorded id no declared stage names draws one lane titled by its id in a closing
  section headed `Not In The Declaration`, with one cell, `Spawns`.

**THE READ FROM DISCLOSURE, decided.** Under the lanes, `Read from <path>` shows the declaration's
`defaults.test_author`, `defaults.review` and `stages` as one `key: value` line per declared field.
`config_store::declared_lines(text)` answers those lines from the file's own YAML, in file order, so
a declared default is a line and an absent key is none: each key is its dotted path
(`stages.<name>.gates`), a list of words is in brackets, an empty or null value is shown as written,
a string of several lines is joined to one, and an entry of a list of maps is numbered from 0 as
`rigger validate` numbers it (`defaults.review.steps[1].adversary`). It reads no other key, `store`
among them. Below it a table gives each title on the page beside the declared word it is given from
and that word's source, one row per distinct three, in drawing order: `stages.<name>`,
`stages.<name>.on_pass`, `stages.<name>.produces`, a schema key, `the run's log` for a unit lane or
an undeclared id, or `fixed in code` for `Unit`, `Run Once`, `Spawns`, `Not In The Declaration` and
an outcome no key declares.

When the declaration's `changed` is set the first line reads `the declaration changed since this run
started`. The binary computes `changed` in `W`: `definition_hash` over the tree `W` read differs
from `run::effective_definition` of the run events, both of them known. It is computed there because
the hash in force is re-pinned through event meta, which the wire's closed subset does not carry
(spec 173), so the core gains no fold and the wire no key. It describes the head at the last read of
the declaration, at any scrub position. With `error` set the disclosure shows the error; with no
declaration it reads `no workflow file`.

**CONSTRAINTS WALK, decided.**
- empty: a run with no units draws its run-once sections; with no review block, no review cell.
- repeated: two snapshots of an unchanged file carry equal declarations.
- reverted: a definition edited and restored reads unchanged, and the changed line goes.
- DROPPED: a stage removed from the declaration after it ran draws as an undeclared id: a unit lane
  while a template stands, else the closing section. A gate removed from it loses its chip on a
  run-once lane; a unit lane keeps the gates its recorded plan holds.
- concurrent: a run started while a page is open replaces the run on it (spec 183), its declaration
  read again.
- crash-resume: a relaunch over an unchanged DAG and plan appends no record, a refined unit that has
  since landed or escalated among them.
- cold start: the page draws from the snapshot, then redraws at each frame.
- existing data: a run whose records carry no plan titles an unstarted unit by its id and draws the
  template's agent and gates; one with no pinned definition never shows the changed line.

**DOCUMENT EDITS, decided.** Criterion 3 rewrites docs/architecture-addendum-mission-control.md
section 6.1's columns to the derivation above and names the mock's file as the contract. Criterion 2
adds the two fields to section 5's snapshot diagram. Criterion 1 corrects the docs that say a record
is made only when the set of units changes (`TYPE_DAG_RECORDED`, `harvest_proposed`). Criterion 3
also adds this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository; the dash writes no store.
- The served page holds no fold: every figure on it comes from a core view, and every string from a
  view is inserted as text (`textContent`), never as markup.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE PLAN IN THE LOG: a run whose planner proposes a unit with its own agent and
  an added deferred gate records, before a unit starts, that unit's criterion, needs, agent, unioned
  gates and `deferred`, and a baseline unit's; a refine that changes only a unit's needs appends one
  more record and a repeated harvest none; and a relaunch after a refined unit landed appends none.
  This criterion OWNS `DagUnit`, `DagRecorded.plan`, `recorded_dag`'s answer and the conductor's
  write.
- [ ] a test proves THE DECLARATION IN THE SNAPSHOT: over a repository whose item tree and main
  checkout declare different workflows, the served snapshot's `declaration` holds the item tree's
  path and sections, and the main checkout's once that tree is gone; no file answers null and an
  unparseable one its error; a `W` that counts its calls reads one per snapshot and none per stream
  poll; and `run_branch` is 168's answer. `dash::declared_theater` answers a table over the fixture
  workflows of the Notes, a `needs` cycle, an undeclared need and a critique gate that declares
  `strategy: fan-out` among its rows. This criterion OWNS `W`, `Declaration`, `declared_theater`,
  the `console::theater` types and the two snapshot fields.
- [ ] a test proves THE THEATER'S SECTIONS, LANES AND CELLS: over each fixture of the Notes at the
  positions they name, `view("theater", ..)` answers the drawing listed there, the same after a
  later event is pushed; `console::title_of` answers a table (hyphenated, underscored, already
  capitalised, a first letter outside ASCII, empty); and the served page draws the sections, a
  criterion holding `<img src=x>` appearing as text, and draws a landed change of the declaration
  after the `UnitIntegrated` frame. This criterion OWNS the theater view, its section, lane and cell
  rules, `RunState.plan`, `console::title_of`, the theater fragment, the page's read of the
  declaration and the addendum's section 6.1 columns.
- [ ] a test proves THE READ FROM DISCLOSURE: `declared_lines` answers a table (a map-form panel, a
  list-form panel, a declared `max_retries: 0`, a stage's own `review`, a `store` block left out);
  the view answers one row per title with its word and source; and the served `changed`, with the
  page's line, is set over an edited file, and clear once a recorded re-pin names that file's hash,
  once the edit is restored, and for a run with no pin. This criterion OWNS `declared_lines`, the
  declaration's `lines` and `changed`, and the disclosure.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

Fixtures, workflow texts with recorded streams, reused by spec 173:

| Fixture | Drawing criterion 3 asserts |
|---|---|
| this repository's shape | `Plan`, then `Implement`, then `Checkin`; a chip per gate, a planner-added deferred one marked; a `test_author` row on all but the producer; no `Unit` section before the first unit starts, then a titled lane per unit, started or not |
| no critique gate, a per-unit stage that reviews through a list-form panel repeating a kind | the later step labelled `<key> step <k>`; no review cell on the producer's lane |
| no review block, no `on_pass` | no review cell; the outcome titled `Merge` |
| a template with its own `review`, a second template, a standalone review stage | unit lanes drawing the template's own panel; the second template a run-once lane; the standalone stage's review cell before its gates, with no agents cell |
| the first fixture run with no spec | `Implement` as one run-once lane and no `Unit` section |
| the first fixture with a workflow that does not parse, and with none | every recorded id in the closing section |

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `view_of_an_unbuilt_view_model_answers_with_an_error_reply` | `crates/console-core/src/lib.rs` | criterion 3: asks for `no-such-view` |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 3 drops the theater's row |
| `console_snapshot_endpoint_filters_events_carries_progress_liveness_and_definitions` | `crates/rigger-dash/src/dash.rs` | keeps: the new fields are additive |
| `harvest_records_the_dag_it_holds_each_time_the_set_changes` | `crates/rigger-conductor/src/conductor/tests.rs` | criterion 1: its assertions stay; its name and doc say the set or the plan |
| the rows of spec 168 asserting `/api/console/snapshot` never calls `B` | `tests/dash_release_ready.rs` | criterion 2: the snapshot calls it once, with the root and run events |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 2: hands a `W` answering `None` |

## Before launch (operator)

1. Specs 99, 167, 168, 180, 181 and 183 are landed.
2. Commit the built page as `docs/design/mission-control-mock.html` and this spec on `main`, in
   place of `specs/95-theater-agents-and-the-dock.md`, with `tests/spec_lint.rs` re-pinned.
