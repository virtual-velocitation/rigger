# 319: The gate ratchet that only records, tests that prove nothing, and tests that never run

## Goal

Two audits of 30 Dec named dead weight to remove (rows R2 and R4 of the work list). Each entry
was traced against the code on 31 Dec before this spec was written, and most did not hold: of
R2's five features one is half built and the rest are in use or have approved work resting on
them, and of R4's "245 tests safe to remove on sight" seventeen are. This spec removes what the
trace left standing.

- The gate ratchet records and nothing acts on what it records. Every gate run updates a table
  the driver keeps in memory, and a third clean pass or a failure writes a `GatePromoted` or
  `GateDemoted` event. Nothing reads the table back, no command applies a promotion, and the
  pause for a person reads the workflow. The handbook, the README and the architecture say a
  failed gate demotes itself back to `manual`. This clone's own record holds 101
  `GatePromoted` and 3 `GateDemoted`.
- Seventeen tests prove nothing a person would miss: they read this repository's source as
  text and assert what it says, assert a constant equals the value written beside it, build a
  value and assert nothing, or assert that a thing removed months ago is still gone.
- Five tests return early unless a variable is set, and no workflow, gate or script sets it.
  Every run reports them passed.

## What exists today

- `record_gate` (`crates/rigger-conductor/src/conductor/gates.rs:987`) is the ratchet's one
  writer. It keeps a `Gate` per gate id in `gate_tracker`
  (`crates/rigger-conductor/src/conductor.rs:3787`, made empty at `:3317` and `:3968`), pushes
  a `HistoryEntry`, and answers whether this run promoted or demoted. Its two callers emit the
  events: an inline gate (`gates.rs:701`-`:713`) and a deferred one (`gates.rs:936`-`:948`).
- `GateRatchet` (`conductor.rs:1628`) is what a gate run tells `record_gate`. It is built where
  a gate is run (`conductor.rs:997`-`:1064`), where a run that edited its tree is refused
  (`gates.rs:676`) and for a deferred gate (`gates.rs:920`-`:934`).
  `GateRatchet::for_persistent_failure` (`conductor.rs:1653`) is the only reader of
  `demotes_on_persistent_failure` (`crates/rigger-domain/src/failure.rs:76`).
- `propose_promotion`, `next_autonomy`, `auto_demote`, `PROMOTE_THRESHOLD`, `HistoryEntry` and
  the field `Gate.history` (`crates/rigger-domain/src/gate.rs:117`-`:202`) are read by
  `record_gate` alone, and `Kind::ceiling`, `Autonomy::rank` and `Autonomy::as_str` by those
  and by the two events' payloads alone. `ceiling` and `as_str` are public, so the compiler
  does not report them unused. `Gate`, `Autonomy`, `Kind`, `Action` and `decide`
  (`gate.rs:155`) are used elsewhere and stay.
- A gate's `kind: elevated` differs from `core` only by that ceiling. The scaffold
  (`scaffold/rust/set.yml:8`), the demo workflow and `docs/architecture.md` section 3.2 use
  the word, and the comment on `Kind` (`gate.rs:15`-`:27`) says such a gate never becomes
  silent.
- Whether a stage pauses for a person is read from the workflow, the stage's `autonomy` or else
  `defaults.autonomy` (`effective_autonomy`, `conductor.rs:4952`), never from `gate_tracker`. A
  gate has no autonomy of its own in the workflow.
- Old records hold the two event types, and they are read: the type names
  (`crates/rigger-domain/src/ledger.rs:824`-`:825`), the list of a run's mechanics
  (`EPISODIC_TYPES`, `crates/rigger-domain/src/retention.rs:111`-`:112`) and the run feed
  (`crates/rigger-domain/src/run/opened/feed.rs:175`-`:176`).
- Where the ratchet is stated today: `docs/handbook/README.md:31`,
  `docs/handbook/agentic-sdlc.md:60`, `docs/handbook/authoring-loops.md:133`,
  `docs/handbook/best-practices.md:55`, `docs/spec-conformance.md:34`, `README.md:9`,
  `docs/architecture.md:154`, `:294`, `:352`-`:354`, `:530` (section 4.3) and `:1440`, the
  comment at `.rigger/workflow.yml:92`-`:95`, and the comment on `Kind`.
- Tests that prove the ratchet and something that stays, in one body: in
  `crates/rigger-conductor/src/conductor/tests.rs`,
  `a_flaky_gate_rerun_is_a_pass_with_warning_that_never_demotes`,
  `a_product_gate_failure_is_not_rerun_and_demotes_as_before`,
  `an_authored_infra_rule_with_limit_zero_at_an_inline_gate_holds_the_ratchet`,
  `an_inline_gate_red_across_every_rerun_holds_for_infra_and_demotes_for_flaky`,
  `a_gate_that_changes_the_tree_while_the_driver_runs_it_records_a_non_pass_and_no_green` and
  `a_default_infra_fault_at_a_deferred_gate_does_not_demote`; in
  `crates/rigger-domain/src/failure.rs`, `class_governs_rerun_and_demotion`. They hold the
  proof of rerun counts, the flaky mark, the infra halt, the failure's cause and the deferred
  failure event.
- The five tests behind a variable nothing sets:
  `wasm32_artifact_exports_exactly_the_three_abi_functions`
  (`crates/console-core/tests/exports.rs:94`, `RIGGER_CONSOLE_CORE_ABI_VERIFY`),
  `embedded_artifact_matches_a_fresh_independent_nested_build`
  (`crates/rigger-dash/src/dash.rs:6179`, `RIGGER_CONSOLE_WASM_EMBED_VERIFY`),
  `rigger_core_lane_verify_rederives_a_clean_native_and_wasm_build`
  (`tests/core_lane_purity_audit.rs:268`, `RIGGER_CORE_LANE_VERIFY`),
  `rigger_compiler_pass_verify_rederives_a_clean_strict_build_on_both_lanes`
  (`tests/compiler_pass_stage1_audit.rs:36`, `RIGGER_COMPILER_PASS_VERIFY`, which also needs
  the `cargo minify` tool; it is that file's only test and the only reader of
  `docs/audit/stage1-compiler-pass.json`) and `the_read_budgets_hold_on_the_release_binary`
  (`tests/read_budgets.rs:411`, `RIGGER_READ_BUDGETS`), the only test that times the read
  budgets.
- The whole suites run weekly and by hand in the `test` job of `.github/workflows/rust.yml`
  (`:92`). That job already runs one test alone by its exact name in a step of its own
  (`:126`-`:127`).
- `tests/console_wasm_build_periphery.rs` sets `RUSTC_WRAPPER`, `RUSTFLAGS` and
  `CARGO_ENCODED_RUSTFLAGS` on the test process it shares with the core-lane test, which
  starts `cargo` without the lock that guards them.

## Constraints

- Hyphens, not em dashes.
- Every gate green.
- No new event type, and none removed: `GatePromoted` and `GateDemoted` keep their names, their
  place in `EPISODIC_TYPES` and their lines in the run feed, so a record that holds them reads
  as it does today.
- No criterion here adds a test that a removed thing is absent. Such a test is what criterion
  2 removes.
- A test file left with no test goes, with the line that declares it and any entry naming it
  in `.rigger/workflow.yml`. A helper left with no caller goes with the test that was its last
  caller. A file header or comment that describes a removed test or names a removed variable is
  corrected by the piece that removes it.
- No test is removed for failing. A test this spec makes run that then fails is reported in
  the hand-back with its output, and stays.

## Done when

- [ ] A gate run records no promotion and no demotion, and nothing a reader is handed says one
  happens. `record_gate`, `GateRatchet`, `gate_tracker`, `propose_promotion`, `next_autonomy`,
  `auto_demote`, `PROMOTE_THRESHOLD`, `HistoryEntry`, `Gate.history`,
  `demotes_on_persistent_failure`, `Kind::ceiling`, `Autonomy::rank` and `Autonomy::as_str`
  are gone, and neither `GatePromoted` nor `GateDemoted` is emitted. A test that proves the
  ratchet alone goes. In a test that proves the ratchet and something that stays, the seven
  named above among them, the assertions about a promotion or a demotion go, the rest of the
  body stays as it is, and a name that states a demotion is changed to say what the test
  still proves. `kind: elevated` stays an accepted word, so a workflow that says it loads as
  before, and it now acts as `core` does; the comment on `Kind` says so. Every passage listed
  under What exists today as stating the ratchet says what is true: autonomy is declared on a
  stage or in `defaults`, never on a gate, and a run never changes it; section 4.3 of
  `docs/architecture.md` says the ratchet was designed and is not built. Whether a gate
  passed, whether it was flaky, what a failure is classed as and whether a stage pauses for a
  person are unchanged. This criterion adds no test: its proof is that the tests which read
  the two event types from an old record (in `tests/event_classes_are_one_table.rs`,
  `tests/event_classes_periphery.rs` and `tests/console_run_feed_periphery.rs`) and the tests
  of the pause (`manual_stage_pauses_while_an_auto_stage_integrates`,
  `a_templates_autonomy_reaches_its_baseline_and_proposed_units`) pass with no change to
  them. Landed as one piece, because the pages are the statement of the behaviour the code
  change ends and a reviewer reads one against the other. This criterion OWNS the ratchet,
  its tests and those passages; the tests criterion 2 lists are NOT this one's.
- [ ] The seventeen tests listed under Notes are removed, and no test is added or reworded in
  their place. Nothing else in their files changes beyond what Constraints allows: a helper
  or import left unused, and a header or comment that describes a removed test. This
  criterion OWNS that list; a test that names the gate ratchet is criterion 1's, and a test
  behind a variable is criterion 3's.
- [ ] No run reports a pass for a test that checked nothing for want of a variable.
  `wasm32_artifact_exports_exactly_the_three_abi_functions`,
  `embedded_artifact_matches_a_fresh_independent_nested_build`,
  `rigger_core_lane_verify_rederives_a_clean_native_and_wasm_build` and
  `the_read_budgets_hold_on_the_release_binary` are each marked `#[ignore]` with the reason,
  in place of the early return and the variable, so every run shows them ignored. The `test`
  job of `.github/workflows/rust.yml` runs each of the first three alone, by its exact name
  with `--ignored`, in a step of its own, as it already does for another test; run alone, the
  core-lane test shares its process with no test that sets compiler variables. The
  read-budgets test gets no step: its timings need a quiet machine, so it is run by hand, and
  its file header and `docs/architecture-addendum-the-code-store.md:1004` give the command.
  `rigger_compiler_pass_verify_rederives_a_clean_strict_build_on_both_lanes` is removed with
  its file and `docs/audit/stage1-compiler-pass.json`. The builder runs each of the three
  steps' commands once as the job would and gives the output as evidence, since no gate runs
  the weekly job. This criterion OWNS those five tests and those three steps.

## Notes

The seventeen tests of criterion 2, each with why it proves nothing:

Source read as text:
- `tests/store_resolution.rs` `the_single_resolver_exists_and_the_old_per_command_helper_is_retired`:
  asserts two function signatures are in `src/main.rs` and an old name is not.
- `tests/projections_stay_local.rs`
  `the_graph_and_progress_projections_open_via_the_local_sqlite_constructors` and
  `the_event_log_resolver_and_server_adapter_never_touch_a_projection_path`: assert which words
  share a line of the source; two other tests in the file prove the behaviour.
- `tests/kurrentdb_contract_test_surface.rs`
  `the_contract_test_is_present_and_never_gated_on_a_cargo_feature` and
  `the_contract_test_skips_only_without_a_container_runtime`: assert the text of a test and of
  a test fixture.
- `tests/event_classes_periphery.rs` `retention_is_declared_under_the_feature_gate_ingest_carries`:
  asserts the line above three `mod` declarations.

A constant against the value beside it, or no assertion:
- `tests/kurrentdb_contract_test_surface.rs`
  `the_turn_to_start_a_container_is_one_file_for_the_whole_machine`.
- `crates/rigger-domain/src/progress.rs` `the_supervisor_beats_every_thirty_seconds`.
  `run_beats_on_its_runs_progress_stream_from_its_start_until_it_returns` (`tests/cli.rs`)
  expects exactly two beats of a worker that sleeps 38 seconds, so it fails on an interval
  far from thirty.
- `crates/rigger-domain/src/instructions.rs`
  `the_built_in_layer_is_the_law_then_the_working_discipline_then_communication`.
- `src/cli/mod.rs` `no_runs_message_points_at_rigger_run`: asserts two words of a message.
- `crates/rigger-console/src/console/map.rs`
  `build_never_uses_communityassigned_events_directly_only_the_folded_edge`: builds a value
  and drops it.

A thing removed long ago is still gone:
- `tests/old_page_gone_periphery.rs` `the_binary_holds_none_of_the_old_page` and
  `the_repository_holds_no_file_of_the_old_page` (spec 307). The third test of that file
  proves what the old page's addresses answer today and stays.
- `tests/turbovec_retired.rs` `no_source_still_gates_on_the_retired_turbovec_feature` (spec 57).
- `tests/turbovec_retired_cargo_boundary.rs`
  `cargo_rejects_the_retired_turbovec_feature_and_accepts_a_surviving_one` and
  `no_retired_embedding_or_onnx_crate_survives_in_either_lane_tree` (spec 57).
- `tests/kurrentdb_always_available.rs` `no_source_still_gates_on_the_retired_kurrentdb_feature`
  (spec 47).

## Out

- R2's other features. Speculative lanes, the playbook rebuild and the regenerate rules stay:
  each is reachable and the first two have approved work resting on them. The two graph column
  migrations stay too, and the Max seat agreed on 1 Jan: an empty file of the old shape still
  meets them, so removing them needs a new rule, for about fifty lines saved.
- Finishing the ratchet, so that a promotion can be applied and a demotion changes what a gate
  does. If the owner wants it, that is a spec of its own and criterion 1 is dropped.
- What `kind: elevated` should mean. It is left accepted and without effect; the scaffold and
  the demo workflow keep the word.
- The architecture addenda and the research notes that mention the ratchet. They are history
  and are not edited.
- `run_start_sweeps_run_under_the_lock_and_complete_before_any_worktree_add` (`tests/cli.rs`).
  It reads source as text, and it stays: no other test proves that a start halted on
  definition drift still sweeps its finished worktrees, or that `--fresh` is settled before
  the orphan sweep. A behaviour test in its place is not in this spec.
- `the_sqlite_event_log_backend_is_constructed_at_exactly_one_call_site`
  (`tests/store_resolution.rs`). It reads source as text, and it stays as a guard no behaviour
  test gives: a later command that opens a store of its own.
- What the compiler-pass test alone checked, `unreachable_pub` and a strict build of the root
  package with no default features. Nothing runs them today, so nothing that runs is lost.
- A weekly run of the read budgets. A shared runner's timings would make that test flaky.
- Flaky tests. The trace named none, and this spec adds none.
- Tests the trace marked for a closer look: a constant whose value is written to a store or a
  log (its test guards old records), the self-tests of the audit scanners and of test helpers,
  and the test-only module `blast_radius_eval`.
- The same behaviour proven through a second door. It has a row of its own on the work list.
- Tests that assert the wording of a prompt, a message or a rendered page. The pure ones and
  the shared helpers are spec 320; the rest are changed as they are touched.
