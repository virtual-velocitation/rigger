# 140 - the conductor's gates and prompt context are their own modules

## Goal

`crates/rigger-conductor/src/conductor.rs` is 16,739 lines beside its child modules
`conductor/{lessons,attempts,build_env,events,faults}.rs`. Two more regions in it are leaves: each
calls out only to items that stay in conductor.rs, none of which calls back into it, or to those
five modules, and every caller reaches it by a method call on a `RunCtx` (`self.` or `ctx.`) that
resolves the same from a child module. Inbound counts the production call sites outside the region.

| Region | Lines | What moves | Inbound sites (callers) | Outbound | Region-only fields | Shared fields |
|---|---|---|---|---|---|---|
| prompt-context | 436 | 18 RunCtx methods | 22 (10) | 6 method sites (`template_shape` x2, `partitions_by_blast`, `read_current_run`, `reviewer_has_build_cache`, `emit_keyed`); 25 sites to 17 free items | none | `cfg`, `deps` |
| gates | 906 | 5 free items, 16 RunCtx methods | 12 (7); `attempts.rs` calls one | 15 method sites (`postmerge_unit_dir`, then `build_env.rs`, `events.rs` and `lessons.rs` methods); 65 sites to 26 free items | `gate_tracker`, `gate_verdicts`, `green_digests`, `verdict_key`, `settled`, `live_units` | `taxonomy`, `cfg`, `deps`, `run_id`, `replayed_keys` |

Region-only: no production read outside the region (the RunCtx literals in `drive` and
`RunCtx::for_test` write each). Test sites in `conductor/tests.rs` keep their spelling (P4).
This spec moves each region, unchanged, into a child module of `conductor`: 1,342 lines leave
conductor.rs, and no behaviour, name, order or signature changes. Neither region calls the other.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Child-module privacy | Rust: a child sees its ancestors' private items, imports and fields | Each module opens with `use super::*;`, so every moved body compiles with its text unchanged; the parent's `build_env` and `faults` re-exports reach it the same way. |
| Production-boundary reader (`production_files`) | `tests/common/fixtures/production_boundary.rs` | A `mod <m>;` with no test `cfg` is production, so each module is audited as conductor.rs is; `the_production_boundary_reader_reads_the_conductor_crate_by_its_test_gates` (`src/cli/setup.rs`) keeps its excluded list. |
| Stream appender and graph-open audits (`PROJECT_STREAM_APPENDS`, `GRAPH_OPENS`) | `tests/boundary_audit.rs:1039`, `:1055` | Neither region names `STREAM` or opens the graph, so both lists keep their rows. |
| Prompt-surface sweep (`sweep`, `split_from_prompt_bearing`, `ALLOW_LIST`) | `tests/prompt_surface_sweep.rs` | Neither region spells a `TOKENS` entry, so the split-file path rule sweeps both modules: conductor.rs stays prompt-bearing by `use crate::prompt_surface::*;` (line 29). A registered text matches by content in any file, so prompt-context's literals need nothing. Seven conductor.rs entries re-key to `crates/rigger-conductor/src/conductor/gates.rs`, in one OperatorMessage row and one ToolOutput row after faults.rs's: OperatorMessage `:92` and ToolOutput `:121` to `:126`. OperatorMessage `:98` (`the code store was not advanced to the landed merg`) stays keyed to conductor.rs. |
| Conductor layout test (`LEAF_REGIONS`, `misplaced_leaf_items`) | `tests/boundary_audit.rs:500`, `:617` | Each criterion adds its region's row, as THE LAYOUT TEST states. |
| Red-before-green gate | `.rigger/gates/red-before-green.sh` | Each unit's layout row is the test change before its first source commit. |

**THE REGIONS.** Each module is `crates/rigger-conductor/src/conductor/<m>.rs`. A free fn or
const moves with its region when every mention of it, docs and `conductor/tests.rs` included, is
inside what moves; the rule reads no type, trait impl, static or macro. So `LiveUnit` (2161) and
its `impl Drop` (2166), the one type whose every mention is in what moves (`live_unit`), stay in
conductor.rs: gates.rs names it and builds its struct literal, as a child module sees its
parent's private types and fields. conductor.rs declares no static, trait or macro.

- prompt-context to `prompt_context.rs`, the RunCtx methods at 12043-12495: `build_system_prompt`,
  `ground_query`, `implementer_agent`, `plan_protocol`, `grounded_blast_radius`,
  `grounded_blast_radius_stamped`, `grounded_blast_radius_at`, `graph_tiered`, `grounded_seed`,
  `record_blast_radius`, `build_prompt`, `build_review_prompt`, `review_base_prompt`,
  `review_gate_evidence`, `build_prompt_with_failure`, `seeded_subgraph`, `review_resume_task`,
  `graph_context`. `conductor/tests.rs` names each of its 17 free callees, so none moves.
  `advance_code_store`, next below, stays: it formats no prompt, and its one caller is
  `integrate_and_emit`.
- gates to `gates.rs`: free `GATE_VERB_INFIX` (182), `gate_verb_key` (473), `reverify_key` (479),
  `deferred_gate_failed_key` (1452), `canonical_dir` (2172); RunCtx `gate_verdict_high_water`,
  `attempt_gates_started` (4052-4083); `emit_gate_skip`, `emit_gate_verdict`,
  `record_gate_verdict`, `recorded_verdict`, `settle_battery`, `live_unit`,
  `answer_gate_request`, `gate_request` (4312-4574); `run_gates`, `run_gates_at`,
  `classify_gate_failure` (9791-10052); `run_deferred_gates`, `surface_deferred_failure`,
  `record_gate` (10192-10518). `postmerge_unit_dir`, just above the third span, stays
  (`integrate_and_emit` reads it as the landing's reclaim root), as do `settle_stage`,
  `retry_infra_failure` and the free `classify_gate_failure` (965, `run_gate_with_taxonomy`'s).

**THE MODULE SHAPE.** A module holds, in order: optional `//!` lines, `use super::*;`, the
region's free items, then one `impl RunCtx<'_> { .. }` with its RunCtx methods. Items keep
conductor.rs's source order, doc comments and indentation (methods at four spaces, free items at
none). No region-owned state struct, trait, wrapper or new type.

**VISIBILITY.** Every moved item or method that is private at 00db94125 becomes `pub(super)`, and
a `pub` or `pub(crate)` one keeps its keyword; all 39 here are private. Uniform `pub(super)` is
chosen over least privilege, though some moved items have readers only inside their module: one
rule needs no per-item reader count, and P3 drops the keyword either way. `pub(super)` reaches
exactly `conductor`, a private conductor type's own scope, so a signature naming one
(`LiveUnit<'_>`) is no private-in-public error.

**THE PARENT'S LINES.** conductor.rs gains `mod prompt_context;` and `mod gates;` in its
rustfmt-ordered `mod` group above `#[cfg(test)] mod tests;`, and no other line: every caller
makes a method call and conductor.rs names no moved free item, so a `use <m>::*;` would fail
`-D warnings` as unused. Neither name is in scope in the conductor crate today. A kept
conductor.rs doc that places moved code by position or path is accepted as is.

**NO REGION STATE STRUCT, ruled per region.** Prompt-context has no region-only field. Gates'
six are read at 15 production sites, all in moved methods (`gate_tracker` 1, `gate_verdicts` 3,
`green_digests` 3, `verdict_key` 2, `settled` 3, `live_units` 3), and at 3 in
`conductor/tests.rs` (`ctx.gate_tracker` read at :21868, `ctx.gate_verdicts` and `ctx.settled`
written at :29068 and :29080), each a plain respelling; no two are locked together. But all four
RunCtx literals (`drive`, `RunCtx::for_test`, `conductor/tests.rs:11400` and `:21835`) set the
six among other fields, 24 initializers with 12 in tests.rs, and a struct regroups each set into
one nested literal, which no scripted respelling check covers. Both regions are OUT.

**FORMATTING.** `pub(super) ` pushes `grounded_blast_radius_stamped` and `review_base_prompt` past
100 columns; rustfmt rewraps each with a trailing comma, and P3 reads `,)` as `)`. No gates
signature crosses: `settle_battery`'s lands at exactly 100 columns and stays on one line, since
rustfmt's `max_width` is inclusive. Criterion 1 rewraps the comment sentence at
`grounder.rs:701-704` to 100 columns within those four lines.

**THE LAYOUT TEST.** Each criterion adds its region's `(module path, names)` row to `LEAF_REGIONS`
in landing order: prompt_context's after faults.rs's, then gates' after prompt_context's. "Leaf"
still describes both regions, so `each_leaf_region_of_the_conductor_is_its_own_module` checks
them unchanged. The names are the region's free items and RunCtx methods. The gates row leaves
out `classify_gate_failure`, with a one-line comment why: the free fn of that name stays, so the
parent check would report it. Criterion 2 also amends the `LEAF_REGIONS` doc
(`tests/boundary_audit.rs:498-499`) to state that exception: a method is left out when a kept
conductor.rs item declares the same name. Every other name is declared once in conductor.rs at
00db94125, so a row is red before its move, green after.

**THE PROOF.** Each unit runs these at its tip against its base `B`, `M` its module's file name:

- P1 LAYOUT: `cargo test --test boundary_audit each_leaf_region` passes. For criterion 2,
  `fn classify_gate_failure` also occurs once in conductor.rs (the free fn) and once in gates.rs.
- P2 TEST LIST: `cargo test -p rigger-conductor --lib -- --list` prints the same lines (the same
  names and count) at `B` and at the tip.
- P3 BYTES: the pipeline below exits 0: the moved text equals the module's once `pub(super) `
  and the module's frame lines are dropped, with whitespace stripped except on a line holding a
  `"` or ending in `\`, which compares verbatim but for its indentation, so a string literal's
  whitespace is compared. Every literal line in both regions is such a line (no raw string).
- P4 CALL SITES: `git diff --name-only "$B"` lists only conductor.rs, the module,
  `tests/boundary_audit.rs`, and `crates/rigger-grounder/src/grounder/symbols/grounder.rs` for
  criterion 1 or `tests/prompt_surface_sweep.rs` for criterion 2; the P4 pipeline prints nothing.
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
- No region item carries an attribute; each module inherits the `cfg` on `pub mod conductor`
  (`crates/rigger-conductor/src/lib.rs:18-19`).
- P3 and P4 read raw `git diff` output; under a proxy that rewrites it, run its pass-through.
- Line numbers are read at 00db94125; a unit finds code by its name.

## Done when

- [ ] THE PROMPT CONTEXT IS ITS OWN MODULE: `prompt_context.rs` holds prompt-context's eighteen
  RunCtx methods, each `pub(super)`, in one `impl RunCtx<'_>` block, and conductor.rs gains
  `mod prompt_context;` and nothing else. `LEAF_REGIONS` gains its row, and the comment at
  `crates/rigger-grounder/src/grounder/symbols/grounder.rs:704` places `grounded_seed` in
  `conductor/prompt_context.rs`. P1 to P5 pass with `M=prompt_context.rs`. This criterion OWNS
  the module, the prompt_context row and that comment. The gates row and the seven `ALLOW_LIST`
  re-keys are criterion THE GATE RUNNER IS ITS OWN MODULE's, NOT this one's.
- [ ] THE GATE RUNNER IS ITS OWN MODULE: `gates.rs` holds gates' five free items, then its sixteen
  RunCtx methods, each `pub(super)`, and conductor.rs gains `mod gates;` and nothing else.
  `LEAF_REGIONS` gains its row and its doc's exception as THE LAYOUT TEST states, and `ALLOW_LIST`
  re-keys the seven entries the Prompt-surface sweep row names to gates.rs. P1 to P5 pass with
  `M=gates.rs`. This criterion OWNS the module, the gates row, the `LEAF_REGIONS` doc's exception
  and the seven re-keys. The prompt_context row is criterion THE PROMPT CONTEXT IS ITS OWN MODULE's,
  and a gates state struct is a later spec's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: prompt-context reads no region-only field and moves no free item.
- **Repeated**: P1 to P5 are pure reads; a moved region leaves no item in conductor.rs.
- **Reverted**: a revert restores conductor.rs byte for byte; no store or fingerprint moves.
- **DROPPED**: nothing; the seven `ALLOW_LIST` entries are re-keyed, P3 compares every removed
  byte, and P1 pins each moved name.
- **Concurrent**: no production code reads conductor.rs's path; units land one at a time.
- **Crash-resume**: a half-moved tree fails P1 or the compile; P2 to P4 read only git and cargo.
- **Cold start**: the next graph build re-extracts the changed files; `rigger setup` re-grounds.
- **Existing data**: an unbuilt spec that cites conductor.rs by line is re-cited before its own
  launch. Recorded decisions, lessons and findings keep their text and conductor.rs anchor and
  reach moved items by name lookup only; that loss is accepted.
- **Gates state struct**: the spec that adds it first builds `conductor/tests.rs:11400` and
  `:21835` through one constructor, then owes 15 production and 3 test respellings and the
  `drive` and `RunCtx::for_test` literals.

**Not pins, checked at 00db94125:** the `DEFERRED_DOMAIN_ITEMS` rows on conductor.rs name items that
stay; `.rigger/gates` names no conductor path; the `prompt_groups` labels
(`prompt_surface.rs:605-747`) name free renderers that stay, and no moved method calls `fill` or
names a prompt const; `tests/gate_store_fence_periphery.rs` names `conductor::run_gates`, which
stays inside `conductor`, and `crates/rigger-gates-shell/src/gate.rs:1821` places
`run_fan_out_stage`, which stays; the `docs/` addenda, plans and research notes that place
`graph_context`, `build_prompt_with_failure` or `plan_protocol` in conductor.rs record a design as
written and are not rendered; the escaped-continuation test's first conductor.rs continuation (1112)
stays; the moved spans hold no U+2014, no no-os-kill shape and no `TYPE_` declaration, so the
content gates pass their re-added lines. The mutation gate is wired to no stage
(`.rigger/workflow.yml`); wired before launch, its `--in-diff` would read every moved body as
changed, a scope the operator rules then.

## Landing order

One at a time: each edits conductor.rs's `mod` group and `LEAF_REGIONS`.

1. THE PROMPT CONTEXT IS ITS OWN MODULE (22 inbound): its span and its `mod` line (16730 on) lie
   below every gates span, so the gates line numbers above still hold when the gate runner lands,
   and it edits no sweep entry.
2. THE GATE RUNNER IS ITS OWN MODULE (12 inbound, plus `attempts.rs`'s one).

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`) if they move.
2. After landing, rebuild and install the binary and run `rigger setup` here.
