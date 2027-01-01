# 318: A landed run is offered no more, a planner's pieces wait for it, and the sweep lists no message

## Goal

Three small things earlier work found and left owed are closed.

- `rigger run` given again on a finished run whose work has landed still prints the commands
  that open its pull request. `rigger status` and the console stopped offering such a run with
  spec 311. Found at spec 311's check-in on 31 Dec.
- In a project whose workflow declares no plan critique, a run relaunched while its planner is
  unfinished can start the pieces the planner proposed beside the planner. Read in the code on
  31 Dec and never run. This project declares the gate, and so does a new project's scaffold.
- The sweep of message literals lists every operator message by its opening words: 387
  prefixes in 35 rows over 28 files. A reworded message must be edited there too. On 31 Dec
  one landed with its entry stale and main was red for 27 minutes (pull request #407, fixed by
  #409), and the same night it failed a run's check-in. The owner's rule is that no test
  asserts what wording says.

## What exists today

- `print_run_state` (`src/cli/run.rs:2663`) is what `rigger run` prints a run's state with,
  called once (`src/cli/run.rs:1742`). It takes `to_land: impl FnOnce() -> HandOver` and wraps
  it as `|| Some(to_land())` (`src/cli/run.rs:2693`), so `release_ready`
  (`crates/rigger-domain/src/ledger.rs:1342`), which offers nothing where `to_land` answers
  `None` (`:1352`), is always told there is work to land. The caller passes
  `|| hand_over(&project, &release_base)` (`src/cli/run.rs:1747`), and `hand_over`
  (`src/cli/mod.rs:433`) reads only the remote and the base.
- `rigger status` answers `None` for a landed run (`src/cli/observe.rs:473`): landed is git
  showing the work merged into the base, or the landing on record (`Landings::landed`,
  `src/cli/merged.rs:85`; `on_record`, `src/cli/merged.rs:73`), the record read among the
  run's own events and among the decisions of the whole record (`landing::of`,
  `crates/rigger-domain/src/run/landing.rs:196`).
- `rigger run` on unchanged criteria adopts the latest run, done or not (`adopted_run`,
  `crates/rigger-domain/src/run.rs:310`), and nothing between there and `print_run_state`
  ends early for a done run. No test runs `rigger run` again on a landed run:
  `a_run_whose_landing_is_on_record_is_offered_for_release_no_more`
  (`tests/run_landing_periphery.rs:644`) asks `rigger status` and the console.
- A proposed unit's needs are what the planner gave it, siblings only, plus the plan-critique
  gate where one is declared: `with_gate_hold`
  (`crates/rigger-conductor/src/conductor.rs:9061`) adds nothing where the gate is `None`. It
  is called where a proposal is first folded and where a refined one is
  (`crates/rigger-conductor/src/conductor/planning.rs:1079`, `:830`), both in
  `harvest_proposed` (`:662`), which folds proposals from the log without asking whether the
  planner's session ended.
- A baseline unit needs the planner's stage (`crates/rigger-domain/src/wave.rs:362`), and a
  proposal that covers its criterion replaces it. `ready_stages`
  (`crates/rigger-domain/src/wave.rs:568`) reads needs alone.
- A relaunched conductor folds the logged proposals before any wave
  (`crates/rigger-conductor/src/conductor.rs:3470`), then runs what is ready (`:3491`,
  `:3496`): with no gate, the planner's stage and its proposals together. In one process the
  same happens where the planner parks or ends without integrating, since the fan-out is
  released from the start (`:3478`).
- `sweep` (`tests/prompt_surface_sweep.rs:1114`) does two things. A qualifying literal of a
  crate's `prompt_surface` module that no registry group carries is a violation (`:1125`).
  Any other qualifying literal of a prompt-bearing file is accounted against `ALLOW_LIST`
  (`:50` to `:634`) by `account` (`:1160`). The file also holds
  `the_sweep_reads_every_registry_module` (`:664`) and the check of the committed documents,
  `every_committed_rendered_document_is_its_render` (`:1294`, spec 233).
- The test gate runs the suite for every change to production code or a rendered document
  (`.rigger/gates/test.sh:63`), its comment saying the suite "reads every production file's
  literals" (`:14`), as the comment at `tests/principle_gates_wiring.rs:1513` does.
  `.rigger/workflow.yml:118` names the file among those nearly every piece adds a line to.

## Constraints

- The three criteria share no code and no measured surface, and each lands alone. The sweep's
  criterion lands first, so neither other piece adds an entry to a list that is going.
- `rigger run` asks what `rigger status` asks, through the same functions, and answers the
  same on the same record and repository. It adds no reading of its own.
- A proposed unit's hold is worked out each time proposals are folded from the log, never
  read from a need the run recorded, so a run begun before this change waits too.
- Under a declared plan critique nothing changes: a proposed unit needs the gate, as today,
  and the planner's stage is not added to it.
- No new record kind and no new event type.
- No test asserts what a message says. A test of `rigger run` asks whether the hand-over
  commands are printed, as the tests of `rigger status` do.
- Hyphens, not em dashes.

## Done when

- [ ] The sweep suite (`tests/prompt_surface_sweep.rs`) holds no list of operator messages:
  `ALLOW_LIST`, `Category`, `Allowed`, `account` and `split_from_prompt_bearing` go with the
  tests and fixtures only they use, and `sweep` reports one thing, a qualifying literal of a
  crate's `prompt_surface` module that no registry group carries.
  `the_sweep_reads_every_registry_module` and `every_committed_rendered_document_is_its_render`
  stay as they are, and the test gate selects the suite as today. The file's header, the
  comment in `.rigger/gates/test.sh` and the one in `tests/principle_gates_wiring.rs` say what
  the suite reads now, and `tests/prompt_surface_sweep.rs` leaves `list_files` in
  `.rigger/workflow.yml`. The repository's own `prompt_surface` modules are still swept
  against the registry as it is and report nothing: the test that does it today,
  `every_qualifying_literal_of_a_prompt_bearing_file_is_registered_or_allow_listed`, stays
  under a name that is true of it. The tests that stay also prove, on made-up sources, that a
  module literal outside every group is reported and that one inside a group is not. This
  criterion owns the sweep suite and what names it.
- [ ] `rigger run` given on a done run offers its work only where `rigger status` would:
  `print_run_state` tells `release_ready` there is nothing to land where git shows the run's
  work merged into its base or its landing is on record, found by rigger or recorded by hand,
  in this clone or another (`Landings`, `on_record`), and then prints none of the lines that
  hand the run over. A done run that has not landed is handed over as today. A test in
  `tests/run_landing_periphery.rs` gives `rigger run` again on a finished run and proves the
  commands are printed before any landing; are not printed where git shows the work merged
  into the base and no landing is on record; and are not printed after a landing recorded by
  hand, after one `rigger watch --once` found, and after one recorded in another clone, each
  of those three with the base where git does not show the work. This criterion owns what
  `rigger run` prints of a done run.
- [ ] A unit the planner proposes waits for the plan-critique gate where the workflow
  declares one and for the planner's own stage where it declares none (`harvest_proposed`,
  `with_gate_hold`), on its first proposal and on a refined one alike. A run relaunched while
  its planner is unfinished starts no proposed unit until the planner's stage has integrated,
  and where the planner ends without integrating none starts, as no baseline unit does today.
  What such a run records of a proposed unit's needs names the planner's stage. Tests in
  `crates/rigger-conductor/src/conductor/tests.rs` enter a run with no gate from a log that
  holds the planner's proposals, one of them given again under its id, and no end of the
  planner's session, and prove that no proposed unit is started before the planner's stage
  integrates and each is after; that none is started where the planner escalates; and that
  with a gate declared a proposed unit's needs are what they are today. This criterion owns
  what a proposed unit waits for.

## Out

- A prompt written as a literal outside a `prompt_surface` module. The allow-list was what
  caught it: a long literal in a prompt-bearing file had to be registry text or a listed
  message. With the list gone no test catches it, and another guard for it is not in this
  spec.
- What `rigger run` says of where a run landed. `rigger status` tells it.
- Earlier specs that tell a piece to add an `ALLOW_LIST` entry. They are history and are not
  edited.
- A workflow with no planner: it has no proposed unit.
