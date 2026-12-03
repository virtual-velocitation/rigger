# 141 - the conductor's review, planning and speculation are their own modules

## Goal

`crates/rigger-conductor/src/conductor.rs` is 15,360 lines beside its child modules
`conductor/{lessons,attempts,build_env,events,faults,prompt_context,gates}.rs`. Its main
`impl RunCtx<'_>` block (3934-12271) has 107 methods in eight regions; `for_test` is the other's.
Inbound and Outbound count the method-call sites between regions, the free fn `drive` as a caller.

| Region | Methods | Lines | Spans | Inbound sites (from) | Outbound sites (to) | This spec |
|---|---|---|---|---|---|---|
| run-wave | 17 | 616 | 3935-4566 | 43 (review 12, stage 12, planning 7, `drive` 5, integration 5, speculation 2) | 2 (stage 2) | stays: the hub |
| stage execution | 17 | 2,232 | 9: 4568-4744, 4803-4869, 4951-5009, 5732-5983, 6085-7089, 7125-7143, 7215-7731, 7972-8025, 11652-11741 | 15 (review 6, planning 3, integration 3, run-wave 2, speculation 1) | 44 (speculation 17, run-wave 12, review 5, adoption 4, infra-retry 4, integration 2) | stays: `run_single_stage`, `run_speculation` |
| infra-retry | 3 | 97 | 5985-6083 | 4 (stage 4) | 1 (integration 1) | stays |
| review | 19 | 1,769 | 4: 4746-4801, 4871-4949, 5011-5730, 8027-8955 | 7 (stage 5, planning 2) | 18 (run-wave 12, stage 6) | criterion 1 |
| speculation | 10 | 333 | 3: 7091-7123, 7145-7213, 7733-7970 | 17 (stage 17) | 5 (run-wave 2, adoption 2, stage 1) | criterion 3 |
| planning | 8 | 1,005 | 2: 8957-9439, 11743-12270 | 4 (`drive` 4) | 13 (run-wave 7, stage 3, review 2, adoption 1) | criterion 2 |
| integration | 28 | 1,712 | 9441-11179 | 4 (stage 2, `drive` 1, infra-retry 1) | 9 (run-wave 5, stage 3, adoption 1) | HELD |
| adoption | 5 | 466 | 11181-11650 | 8 (stage 4, speculation 2, integration 1, planning 1) | 0 | stays |

The three that move, with their free items and every outbound site:

| Region | Lines | What moves | Inbound sites (callers) | Outbound | Region-only fields | Shared fields |
|---|---|---|---|---|---|---|
| review | 1,834 | 5 free items, 19 RunCtx methods | 7 (5: `spawn_sdet_author` 2, `run_single_stage`, `run_speculation`, `run_fan_out_stage`, `plan_critique_loop` 2) | 43 method sites: 18 to kept methods (`read_current_run` x8, `agent_model` x2, `stage_agent` x2, `spawn_host`, `unit_width`, `assert_isolated_cwd`, `choice_in_force`, `continue_prior_session`, `record_session`), 25 to child modules' (events 9, prompt_context 6, build_env 5, lessons 3, gates 1, attempts 1); 56 sites to 37 free items | none | `cfg`, `deps`, `run_id`, `prior_attempts`, `replayed_keys` |
| planning | 1,029 | 4 free items, 8 RunCtx methods | 4 (1: `drive`) | 35 method sites: 11 to kept methods (`read_current_run` x3, `agent_model` x2, `spawn_host`, `partition_holds_apart`, `remove_or_say`, `review_only_worktree`, `template_shape`, `land_if_landed`), 2 to review's `run_reviewer`, 22 to child modules' (events 12, prompt_context 4, build_env 3, lessons 2, attempts 1); 27 sites to 22 free items | none | `cfg`, `deps`, `run_id`, `prior_attempts` |
| speculation | 333 | 10 RunCtx methods | 17 (2: `run_speculation` 16, `run_stage` 1) | 12 method sites: 5 to kept methods (`agent_model` x2, `remove_or_say`, `agent_isolated`, `resume_phase`), 7 to child modules' (`emit_keyed_meta` x6, `max_retries_for`); 23 sites to 16 free items | none | `cfg`, `deps`, `landed` |

Each is a leaf as spec 140 defines one: it calls out only to items that stay in conductor.rs, none
of which calls back into it directly or through other kept methods (review reaches 9, planning 21,
speculation 6), or to child modules, and every caller reaches it by a method call on a `RunCtx`
(`self.` or `ctx.`) that resolves the same from a child module. No child module calls into the
three. Region-only: no production read outside the region. Test sites in `conductor/tests.rs`
(review 10, planning 20, speculation 4) keep their spelling (P4). This spec moves each region,
unchanged, into a child module of `conductor`: 3,196 item lines leave conductor.rs, which ends at
12,121 lines, and no behaviour, name, order or signature changes.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Child-module privacy | Rust: a child sees its ancestors' private items, imports and fields | Each module opens with `use super::*;`, so every moved body compiles with its text unchanged; the parent's `build_env` and `faults` re-exports reach it the same way, and a moved method's call into another region resolves on `RunCtx` wherever that method lives. |
| Production-boundary reader (`production_files`) | `tests/common/fixtures/production_boundary.rs` | A `mod <m>;` with no test `cfg` is production, so each module is audited as conductor.rs is; `the_production_boundary_reader_reads_the_conductor_crate_by_its_test_gates` (`src/cli/setup.rs`) keeps its excluded list. |
| Stream appender, graph-open and spawn audits (`PROJECT_STREAM_APPENDS`, `GRAPH_OPENS`, `SPAWN_SITES`) | `tests/boundary_audit.rs:1089`, `:1105`, `:1496` | No region names `STREAM`, opens the graph or names `Command`, so the three lists keep their rows. |
| Prompt-surface sweep (`sweep`, `split_from_prompt_bearing`, `ALLOW_LIST`) | `tests/prompt_surface_sweep.rs` | Review and planning spell `SpawnOpts`, a `TOKENS` entry, so each module is prompt-bearing by its own text; speculation spells none and is swept by the split-file path rule, conductor.rs staying prompt-bearing by `use crate::prompt_surface::*;` (line 29). A registered text matches by content in any file. A conductor.rs entry re-keys to a module when its text prefixes a literal that moves there; the line numbers below are read before any criterion lands, and a unit finds each entry by that rule: review OperatorMessage `:67`, `:80`, `:100` and ToolOutput `:120`, `:121`, `:123`; planning OperatorMessage `:85`, `:86`, `:87`, `:99` and ToolOutput `:124`, `:125`; speculation OperatorMessage `:62`, `:63`, `:83`, `:84`. `:67` (`stage {stage:?} {tier} {agent:?}: the reviewe`) also occurs inside `verdictless_reviewer`'s literal but prefixes `no_verdict_line`'s alone, and `:68` stays. A module's rows sit in path order after gates.rs's, OperatorMessage then ToolOutput, so planning.rs's land between gates.rs's and review.rs's. |
| Conductor layout test (`LEAF_REGIONS`, `misplaced_leaf_items`) | `tests/boundary_audit.rs:501`, `:667` | Each criterion adds its region's row, as THE LAYOUT TEST states. |
| Red-before-green gate | `.rigger/gates/red-before-green.sh` | Each unit's layout row is the test change before its first source commit. |

**THE REGIONS.** Each module is `crates/rigger-conductor/src/conductor/<m>.rs`. A free fn or
const moves with its region when every mention of it, docs and `conductor/tests.rs` included, is
inside what moves; the rule reads no type, trait impl, static or macro, and no type is confined to
one region. conductor.rs declares no static, trait or macro.

- review to `review.rs`: free `no_verdict_line`; RunCtx `select_review_panel`, `log_review_tier`,
  `reviewer_spawn_opts`, `review_round_start_sha`, `round_delta`, `reuse_approve`,
  `review_packet`, `review_unit`, `split_reject`, `guard_review_round_tree`,
  `guard_review_round_tree_on_tier_err`, `run_fan_out_review_loop`,
  `run_review_agents_concurrently`, `run_finding_reviewer`, `run_reviewer`,
  `gating_spawn_emitted_approve`, `review_spawn_errored`, `reviewer_result_is_degenerate`,
  `run_adjudicator`; free `rejects_without_required`, `CONVERGED`, `approve_reused`,
  `reusable_approve`. Stay: `review_round_start_key`, `round_delta_base`, `later_round_finders`
  (`conductor/tests.rs` names each), `verdictless_reviewer` (tests.rs and `faults.rs` name it) and
  `review_evidence` (review, planning and speculation each call it).
- planning to `planning.rs`: free `spec_defect_lesson_key`, `spec_defect_key`,
  `PROPOSAL_CHOOSER`; RunCtx `dag_unit_blast_radii`, `re_plan`, `re_plan_proposed`,
  `run_plan_critique_gate`, `plan_critique_loop`, `stopped_on_spec_defect`, `harvest_proposed`,
  `resolve_served_criterion`; free `part_coverage`. Stay: `TYPE_SCOPE_CREEP`, `spec_defect_halt`,
  `with_gate_hold`, `union_gates`, `build_dag_critique_prompt`, `re_plan_lead` (tests.rs names
  each), and integration, between the two method spans.
- speculation to `speculation.rs`: RunCtx `lane_refused`, `remove_lane`,
  `effective_speculation_width`, `speculates`, `lane_error`, `speculation_lane_worktree`,
  `record_lane_breaks`, `emit_speculation_winner_status`, `record_speculation_reject`,
  `cancel_speculation_candidates`. Stay: stage execution's `remove_or_say`, between `lane_refused`
  and `remove_lane`, and `STATUS_SPECULATION_CANCELLED` (tests.rs names it).

**THE MODULE SHAPE.** A module holds, in order: optional `//!` lines, `use super::*;`, the region's
free items that precede conductor.rs's main `impl RunCtx<'_>` block, one `impl RunCtx<'_> { .. }`
with its RunCtx methods, then its free items that follow that block. Items keep conductor.rs's
source order, doc comments, attributes and indentation (methods at four spaces, free items at none),
so P3 reads the removed lines and the module in one order: `no_verdict_line` and planning's first
three free items precede the impl, review's other four and `part_coverage` follow it. No
region-owned state struct, trait, wrapper or new type.

**VISIBILITY.** Every moved item is private at b67663d56 and becomes `pub(super)`: 46 in all
(review 24, planning 12, speculation 10). Uniform `pub(super)` is chosen over least privilege, as
in spec 140: one rule needs no per-item reader count, and P3 drops the keyword either way.
`pub(super)` reaches exactly `conductor`, a private conductor type's own scope, so a signature
naming one is no private-in-public error.

**THE PARENT'S LINES.** conductor.rs gains `mod planning;`, `mod review;` and `mod speculation;` in
its rustfmt-ordered `mod` group (`gates`, `lessons`, `planning`, `prompt_context`, `review`,
`speculation`) above `#[cfg(test)] mod tests;`, and no other line: every caller makes a method call
and conductor.rs names no moved free item, so a `use <m>::*;` would fail `-D warnings` as unused.
No new name is in scope in the conductor crate today: conductor.rs imports from
`rigger_domain::review` by full path (lines 43, 49), never `review` itself. A kept conductor.rs doc
that places moved code by position or path is accepted as is.

**NO REGION STATE STRUCT.** No region has a region-only field: each field a moved method reads (the
Goal's Shared fields) is also read outside its region, so no struct is ruled.

**FORMATTING.** `pub(super) ` pushes five signatures past 100 columns: `no_verdict_line` (103),
`review_round_start_sha` (111), `stopped_on_spec_defect` (104), `lane_refused` (109) and
`speculation_lane_worktree` (102). rustfmt rewraps each with a trailing comma, and P3 reads `,)` as
`)`. `re_plan_proposed`'s lands at 97 columns and stays on one line. The parent's `mod` group needs
no rustfmt change, and criterion 2's re-pointed `spec.rs:11` doc line reaches 98 columns.

**THE LAYOUT TEST.** Each criterion adds its region's `(module path, names)` row to `LEAF_REGIONS`
in landing order after gates': review, planning, speculation. A row's names are its module's free
items and RunCtx methods in module order, each declared once in conductor.rs at b67663d56: no row
needs the doc's exception, and each is red before its move, green after. `LEAF_REGIONS` keeps its
name, doc and test names: spec 140's leaf calls out to kept items that never call back or to child
modules, and planning's two `run_reviewer` calls reach review.rs, a child module, as gates' calls
reach events.rs. The test reads only where each name is declared; a rename would change no check.

**THE PROOF.** Each unit runs these at its tip against its base `B`, `M` its module's file name:

- P1 LAYOUT AND SWEEP: `cargo test --test boundary_audit each_leaf_region` and
  `cargo test --test prompt_surface_sweep every_qualifying_literal` (a missed re-key fails) pass.
- P2 TEST LIST: `cargo test -p rigger-conductor --lib -- --list` prints the same lines (the same
  names and count) at `B` and at the tip.
- P3 BYTES: the pipeline below exits 0: the moved text equals the module's once `pub(super) `
  and the module's frame lines are dropped, with whitespace stripped except on a line holding a
  `"` or ending in `\`, which compares verbatim but for its indentation, so a string literal's
  whitespace is compared. Every literal line in the three regions is such a line (no raw string).
- P4 CALL SITES: `git diff --name-only "$B"` lists only conductor.rs, the module,
  `tests/boundary_audit.rs`, `tests/prompt_surface_sweep.rs`, and for criterion 2
  `crates/rigger-domain/src/spec.rs`; the P4 pipeline prints nothing.
- P5 LANES: the `lane-no-default` and `lane-core` gates (`.rigger/gates/lanes.sh`) pass.

```sh
norm() { grep -vE '^(//!|use |impl RunCtx<._> \{$|\}$)' | sed 's/pub(super) //' |
  awk '/"|\\$/ { sub(/^[ \t]+/, ""); printf "\n%s\n", $0; next }
       { gsub(/[ \t]+/, ""); printf "%s", $0 }' | sed 's/,)/)/g'; }
C=crates/rigger-conductor/src/conductor.rs
D='git diff -U0 --no-indent-heuristic --diff-algorithm=myers'   # pinned: no config moves a slider
$D "$B" -- "$C" | grep '^-' | grep -v '^---' | cut -c2- | norm > old             # P3
norm < "crates/rigger-conductor/src/conductor/$M" > new && cmp old new          # P3
$D "$B" -- "$C" | grep '^+[^+]' |
  grep -vE '^\+(pub(\(crate\))? )?(mod|use) [a-z_]+(::\*)?;$'                    # P4
```

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green. No new event
  type. OS-agnostic: source files move, and no OS facility is touched. No behaviour change,
  rename, reorder, signature change, new abstraction or trait; a unit changes only P4's files.
- Seven `#[allow(clippy::too_many_arguments)]` lines (review six, planning one) move unchanged
  with their methods, and P3 compares each as code. Each module inherits the `cfg` on
  `pub mod conductor` (`crates/rigger-conductor/src/lib.rs:18-19`).
- P3 and P4 read raw `git diff` output; under a proxy that rewrites it, run its pass-through.
- Line numbers are read at b67663d56 (e56a6a6e2 holds the same tree); a unit finds code by its
  name and an entry by its text.

## Done when

- [ ] THE REVIEW ROUND IS ITS OWN MODULE: `review.rs` holds review's free `no_verdict_line`, its
  nineteen RunCtx methods in one `impl RunCtx<'_>` block, then its four other free items, each
  `pub(super)`, and conductor.rs gains `mod review;` and nothing else. `LEAF_REGIONS` gains its row
  and `ALLOW_LIST` re-keys review's six entries to review.rs. P1 to P5 pass with `M=review.rs`.
  This criterion OWNS the module, the review row and those six re-keys. The planning and
  speculation rows and re-keys are their own criteria's, NOT this one's.
- [ ] THE PLANNING STAGE IS ITS OWN MODULE: `planning.rs` holds planning's three leading free items,
  its eight RunCtx methods in one `impl RunCtx<'_>` block, then `part_coverage`, each
  `pub(super)`, and conductor.rs gains `mod planning;` and nothing else. `LEAF_REGIONS` gains its
  row, `ALLOW_LIST` re-keys planning's six entries to planning.rs, and the doc at
  `crates/rigger-domain/src/spec.rs:10-11` places `resolve_served_criterion` in
  `src/conductor/planning.rs`. P1 to P5 pass with `M=planning.rs`. This criterion OWNS the module,
  the planning row, those six re-keys and that doc. The review and speculation rows and re-keys
  are their own criteria's, NOT this one's.
- [ ] THE SPECULATION LANES ARE THEIR OWN MODULE: `speculation.rs` holds speculation's ten RunCtx
  methods, each `pub(super)`, in one `impl RunCtx<'_>` block, and conductor.rs gains
  `mod speculation;` and nothing else. `LEAF_REGIONS` gains its row and `ALLOW_LIST` re-keys
  speculation's four entries to speculation.rs. P1 to P5 pass with `M=speculation.rs`. This
  criterion OWNS the module, the speculation row and those four re-keys. The review and planning
  rows are their own criteria's, and `run_speculation` is stage execution's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: speculation moves no free item, and no region reads a region-only field.
- **Repeated**: P1 to P5 are pure reads; a moved region leaves no item in conductor.rs.
- **Reverted**: a revert restores conductor.rs byte for byte; no store or fingerprint moves.
- **DROPPED**: nothing; the sixteen `ALLOW_LIST` entries are re-keyed, P3 compares every removed
  byte, and P1 pins each moved name.
- **Concurrent**: no production code reads conductor.rs's path; units land one at a time.
- **Crash-resume**: a half-moved tree fails P1 or the compile; P2 to P4 read only git and cargo.
- **Cold start**: the next graph build re-extracts the changed files; `rigger setup` re-grounds.
- **Existing data**: an unbuilt spec that cites conductor.rs by line is re-cited before its own
  launch. Recorded decisions, lessons and findings keep their text and conductor.rs anchor and
  reach moved items by name lookup only; that loss is accepted.

**Regions left in conductor.rs:**

- **Integration** is HELD: a run-owned integration tree, waiting on a ruling, rewrites it.
- **Stage execution** moves last: `run_single_stage` and `run_speculation` drive the other regions.
- Outside the agreed order: **run-wave** (the hub), **infra-retry** (calls integration), adoption.
- **No free-item module**: no doc heading sits over a run of free items, and each thematic run
  holds a type whose impl stays or serves several regions, so none is one concern.

**Not pins, checked at b67663d56:** the `DEFERRED_DOMAIN_ITEMS` rows on conductor.rs name items
that stay; `.rigger/gates` names no conductor path; the `prompt_groups` labels name no moved item;
`.rigger/workflow.yml:251` names `dag_unit_blast_radii` by name only; the `docs/` addenda and
evaluation record that place `run_adjudicator` or `harvest_proposed` in conductor.rs record a
design as written and are not rendered; the test-file docs that place a moved item in conductor.rs
(`tests/replan_episode_identity.rs` and the review-round, fan-out and adoption periphery tests)
narrate a past round by its commit, and a test file enters the graph as one pointer node; other
crates' and child modules' comments name moved items without a path; the escaped-continuation
test's first conductor.rs continuation (1090) stays; the moved spans hold no U+2014, no no-os-kill
shape and no `TYPE_` declaration, so the content gates pass their re-added lines. The mutation
gate is wired to no stage (`.rigger/workflow.yml`); wired before launch, its `--in-diff` would
read every moved body as changed, a scope the operator rules then.

## Landing order

One at a time: each edits conductor.rs's `mod` group, `LEAF_REGIONS` and `ALLOW_LIST`, and the
criteria cite code by name only, so no move shifts a line a later criterion reads.

1. THE REVIEW ROUND IS ITS OWN MODULE (7 inbound, 2 of them planning's calls to `run_reviewer`).
2. THE PLANNING STAGE IS ITS OWN MODULE (4 inbound, all from `drive`).
3. THE SPECULATION LANES ARE THEIR OWN MODULE (17 inbound, 16 from `run_speculation`).

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`) if they move.
2. After landing, rebuild and install the binary and run `rigger setup` here.
