# 142 - the conductor's adoption and infra-retry are their own modules

## Goal

`crates/rigger-conductor/src/conductor.rs` is 12,121 lines beside ten child modules under
`conductor/`. Its main `impl RunCtx<'_>` block (3907-9100) has 70 methods in five regions;
`for_test` is the other's. Inbound counts the method-call sites into a region from the other
regions, the child modules and the free fn `drive`; Outbound counts sites into the other regions.

| Region | Methods | Lines | Spans | Inbound sites (from) | Outbound sites (to) | This spec |
|---|---|---|---|---|---|---|
| run-wave | 17 | 616 | 3908-4539 | 45 (review.rs 12, stage 12, planning.rs 7, `drive` 5, integration 5, speculation.rs 2, prompt_context.rs 2) | 2 (stage 2) | stays: not a leaf |
| stage execution | 17 | 2,232 | 3: 4541-5098, 5200-6797, 9010-9099 | 17 (review.rs 6, planning.rs 3, integration 3, run-wave 2, prompt_context.rs 2, speculation.rs 1) | 22 (run-wave 12, adoption 4, infra-retry 4, integration 2) | stays: `run_single_stage`, `run_speculation` |
| infra-retry | 3 | 97 | 5100-5198 | 4 (stage 4) | 1 (integration 1) | criterion 2 |
| integration | 28 | 1,712 | 6799-8537 | 5 (stage 2, `drive` 1, infra-retry 1, gates.rs 1) | 9 (run-wave 5, stage 3, adoption 1) | HELD |
| adoption | 5 | 466 | 8539-9008 | 8 (stage 4, speculation.rs 2, integration 1, planning.rs 1) | 0 | criterion 1 |

The two that move, with their free items and every outbound site:

| Region | Lines | What moves | Inbound sites (callers) | Outbound | Region-only fields | Shared fields |
|---|---|---|---|---|---|---|
| adoption | 480 | 1 free item, 5 RunCtx methods | 8 (7: `start_and_run_stage`, `run_stage`, `run_single_stage`, `stage_worktree`, `spawn_conflict_resolution_implementer`, planning's `harvest_proposed`, speculation's `speculates` 2) | 3 method sites, all to events.rs (`emit_keyed_meta` x2, `emit_keyed_together`), none to a kept method; 39 sites to 18 free items | `prior_status`, `integrate_attempted` | `cfg`, `deps`, `prior_attempts` |
| infra-retry | 97 | 3 RunCtx methods | 4 (1: `run_single_stage`) | 2 method sites: integration's `integrate_and_emit`, events.rs's `emit_keyed_meta`; 8 sites to 7 free items | none | `taxonomy` |

Each is a leaf as spec 140 defines one: it calls out only to items that stay in conductor.rs, none
of which calls back into it directly or through other kept items (over the crate-wide call graph
adoption reaches 28 kept fns, infra-retry 95, and none of them calls back), or to child modules,
and every caller reaches it by a method call on a `RunCtx` (`self.` or `ctx.`) that resolves the
same from a child module. Region-only: no production read outside the region. Test sites in
`conductor/tests.rs` (adoption 1, `ctx.resume_phase` at 22643; infra-retry none) keep their
spelling (P4). This spec moves each region, unchanged, into a child module of `conductor`: 577
item lines leave conductor.rs, which ends at 11,537 lines, and no behaviour, name, order or
signature changes.

Run-wave is not a leaf and stays: `run_wave` calls `start_and_run_stage` (4308), so stage
execution is reached from it, and `agent_model` calls `stage_agent` (3981). Of the 282 fns
run-wave reaches crate-wide, 24 call back into it, 9 of them kept conductor.rs methods
(`start_and_run_stage`, `run_single_stage`, `run_speculation`, `spawn_sdet_author`,
`continue_prior_session`, `integrate_and_emit`, `integrate_plan_commits_inner`,
`read_plan_landed`, `spawn_conflict_resolution_implementer`).

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Child-module privacy | Rust: a child sees its ancestors' private items, imports and fields | Each module opens with `use super::*;`, so every moved body compiles with its text unchanged, and a moved method's call into another region resolves on `RunCtx` wherever that method lives. |
| Production-boundary reader (`production_files`) | `tests/common/fixtures/production_boundary.rs` | A `mod <m>;` with no test `cfg` is production, so each module is audited as conductor.rs is; `the_production_boundary_reader_reads_the_conductor_crate_by_its_test_gates` (`src/cli/setup.rs`) keeps its excluded list. |
| Stream appender, graph-open and spawn audits (`PROJECT_STREAM_APPENDS`, `GRAPH_OPENS`, `SPAWN_SITES`) | `tests/boundary_audit.rs:1150`, `:1166`, `:1557` | Adoption's `read_lifecycle` names `STREAM` in a `read_stream_typed` call, a read no audit keys; neither region calls an `APPEND_CALLS` name or `.append(`, opens the graph or names `Command`, so the three lists keep their rows. |
| Prompt-surface sweep (`sweep`, `split_from_prompt_bearing`, `ALLOW_LIST`) | `tests/prompt_surface_sweep.rs` | Neither module spells a `TOKENS` entry, so the split-file path rule sweeps each, conductor.rs staying prompt-bearing. Neither holds a qualifying literal, so `ALLOW_LIST` keeps every entry where it is (THE ALLOW_LIST). |
| Conductor layout test (`LEAF_REGIONS`, `misplaced_leaf_items`) | `tests/boundary_audit.rs:501`, `:728` | Each criterion adds its region's row, as THE LAYOUT TEST states. |
| Red-before-green gate | `.rigger/gates/red-before-green.sh` | Each unit's layout row is the test change before its first source commit. |

**THE REGIONS.** Each module is `crates/rigger-conductor/src/conductor/<m>.rs`. A free fn or
const moves with its region when every mention of it, docs and `conductor/tests.rs` included, is
inside what moves; the rule reads no type, trait impl, static or macro, and no type is confined to
one region.

- adoption to `adoption.rs`: free `quarantine_record_key`; RunCtx `agent_isolated`,
  `read_lifecycle`, `land_if_landed`, `adopt_prior_criterion_branch`, `resume_phase`. Stay:
  `adoption_provenance_key` and `quarantine_branch_name` (the adoption periphery test,
  `tests/adoption_keys_on_criterion_periphery.rs`, names each) and `branch_is_foreign` (that
  test and `conductor/tests.rs` name it).
- infra-retry to `infra_retry.rs`: RunCtx `retry_infra_failure`, `integrate_under_infra_retry`,
  `emit_infra_mark`. No free item moves: each of the seven it calls is also called outside it.

**THE MODULE SHAPE.** A module holds, in order: optional `//!` lines, `use super::*;`, the region's
free items that precede conductor.rs's main `impl RunCtx<'_>` block, one `impl RunCtx<'_> { .. }`
with its RunCtx methods, then its free items that follow that block. Items keep conductor.rs's
source order, doc comments and indentation (methods at four spaces, free items at none), so P3
reads the removed lines and the module in one order: `quarantine_record_key` precedes the impl,
and no free item follows it. No region-owned state struct, trait, wrapper or new type.

**VISIBILITY.** Every moved item is private at 042453f92 and becomes `pub(super)`: 9 in all
(adoption 6, infra-retry 3), uniform as in specs 140 and 141.

**THE PARENT'S LINES.** conductor.rs gains `mod adoption;` and `mod infra_retry;` in its
rustfmt-ordered `mod` group (`adoption` before `attempts`, `infra_retry` between `gates` and
`lessons`) above `#[cfg(test)] mod tests;`, and no other line: every caller makes a method call
and conductor.rs names no moved free item, so a `use <m>::*;` would fail `-D warnings` as unused.
No item in the conductor crate is named `adoption` or `infra_retry`; `conductor/tests.rs` binds a
local `adoption`, a value, which a module name does not shadow. A kept conductor.rs doc that
places moved code by position or path is accepted as is.

**NO REGION STATE STRUCT.** Adoption's `prior_status` and `integrate_attempted` are read only by
`resume_phase`; infra-retry has no region-only field. As in specs 139 and 140 they stay on
`RunCtx`: a struct would regroup the four `RunCtx` literals (`drive` at 3167, `RunCtx::for_test`
at 3840, `conductor/tests.rs` at 11400 and 21835) and respell the 22642 write, outside P4's files.

**FORMATTING.** `pub(super) ` pushes no signature past 100 columns, so rustfmt changes no moved
line; the parent's `mod` group needs no rustfmt change. Neither region carries an attribute.

**THE ALLOW_LIST.** A qualifying literal has 40 characters and a space; adoption's longest,
`{unit}/{criterion_id}/{spec}/quarantined`, has 40 and no space, and infra-retry's are shorter.
No entry's text prefixes a literal of either region (578 conductor.rs literals read, adoption 28,
infra-retry 5), so neither criterion re-keys one. The entries nearest in theme stay, each the
prefix of a kept item's literal: `recovered a halted spawn's tree as commit {}` and `{trees} kept
as {}, off the unit's branch` (`impl PriorFailure`), `{}: the session ended without handing over
(no {AUTHOR_HANDO` (`impl HandoverMiss`), `all {width} speculation candidates crashed or lost to
infras` (`impl LostLanes`), `rigger: kept the worktree at {} (branch {}): {}` (`remove_or_say`)
and `integrate {}: the run branch moved under every one of {pass}` (`integrate_and_emit`); the
three infra-retry texts are faults.rs's and keyed there.

**THE LAYOUT TEST.** Each criterion adds its region's `(module path, names)` row to `LEAF_REGIONS`
in landing order after speculation's: adoption, infra-retry. A row's names are its module's free
items and RunCtx methods in module order, each declared once in conductor.rs at 042453f92 and in
no child module: no row needs the doc's exception, and each is red before its move, green after.

**THE PROOF.** Each unit runs these at its tip against its base `B`, `M` its module's file name:

- P1 LAYOUT AND SWEEP: `cargo test --test boundary_audit each_leaf_region` and
  `cargo test --test all prompt_surface_sweep::every_qualifying_literal` pass.
- P2 TEST LIST: `cargo test -p rigger-conductor --lib -- --list` prints the same lines (the same
  names and count) at `B` and at the tip.
- P3 BYTES: the pipeline below exits 0: the moved text equals the module's once `pub(super) `
  and the module's frame lines are dropped, with whitespace stripped except on a line holding a
  `"` or ending in `\`, which compares verbatim but for its indentation, so a string literal's
  whitespace is compared. Every literal line in the two regions is such a line (no raw string).
- P4 CALL SITES: `git diff --name-only "$B"` lists only conductor.rs, the module and
  `tests/boundary_audit.rs`; the P4 pipeline prints nothing.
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
- Each module inherits the `cfg` on `pub mod conductor`
  (`crates/rigger-conductor/src/lib.rs:18-19`).
- P3 and P4 read raw `git diff` output; under a proxy that rewrites it, run its pass-through.
- Line numbers are read at 042453f92; a unit finds code by its name and an entry by its text.

## Done when

- [ ] THE ADOPTION OF PRIOR WORK IS ITS OWN MODULE: `adoption.rs` holds `quarantine_record_key`,
  then adoption's five RunCtx methods in one `impl RunCtx<'_>` block, each `pub(super)`, and
  conductor.rs gains `mod adoption;` and nothing else. `LEAF_REGIONS` gains its row; no
  `ALLOW_LIST` entry changes. P1 to P5 pass with `M=adoption.rs`. This criterion OWNS the module
  and the adoption row. The infra-retry row is criterion 2's, and adoption's callers in stage
  execution, integration, planning.rs and speculation.rs keep their text, NOT this one's.
- [ ] THE INFRA RETRY IS ITS OWN MODULE: `infra_retry.rs` holds infra-retry's three RunCtx
  methods, each `pub(super)`, in one `impl RunCtx<'_>` block, and conductor.rs gains
  `mod infra_retry;` and nothing else. `LEAF_REGIONS` gains its row after adoption's; no
  `ALLOW_LIST` entry changes. P1 to P5 pass with `M=infra_retry.rs`. This criterion OWNS the
  module and the infra-retry row. The adoption row is criterion 1's, and `run_single_stage`, its
  one caller, and `integrate_and_emit`, its one kept callee, stay where they are, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: infra-retry moves no free item and has no region-only field.
- **Repeated**: P1 to P5 are pure reads; a moved region leaves no item in conductor.rs.
- **Reverted**: a revert restores conductor.rs byte for byte; no store or fingerprint moves.
- **DROPPED**: nothing; no `ALLOW_LIST` entry is keyed to a moved literal, P3 compares every
  removed byte, and P1 pins each moved name.
- **Concurrent**: no production code reads conductor.rs's path; units land one at a time.
- **Crash-resume**: a half-moved tree fails P1 or the compile; P2 to P4 read only git and cargo.
- **Cold start**: the next graph build re-extracts the changed files; `rigger setup` re-grounds.
- **Existing data**: an unbuilt spec that cites conductor.rs by line is re-cited before its own
  launch. Recorded decisions, lessons and findings keep their text and conductor.rs anchor and
  reach moved items by name lookup only; that loss is accepted.

**What stays in conductor.rs after this spec (11,537 lines), and what each move owes first:**

- **Run-wave** (17 methods, 616 lines), left out here: not a leaf, as the Goal shows; `run_wave`
  drives stage execution, which calls it at 12 sites, so it moves with stage execution or after.
- **Stage execution** (17 methods, 2,232 lines in 3 spans): the god functions `run_single_stage`
  and `run_speculation` drive the other regions and are split first.
- **Integration** (28 methods, 1,712 lines): HELD on the ruling about a run-owned integration
  tree. It is otherwise leaf-shaped: of the 72 fns it reaches crate-wide, only gates.rs's
  `run_gates_at` calls back, by a method call from a child module.
- **The gates state struct**: `conductor/tests.rs:11400` and `:21835` build `RunCtx` through one
  constructor first; that spec then owes gates' six fields and adoption's `prior_status` and
  `integrate_attempted`, with their call sites and the `drive` and `RunCtx::for_test` literals.
- **Free items and types** (6,914 lines outside the main impl: 155 fns, 68 consts, 36 structs,
  10 enums, 23 impl blocks, 4 type aliases): no one-concern run, as spec 141 measured at
  b67663d56; not re-measured here.

**Not pins, checked at 042453f92:** the `DEFERRED_DOMAIN_ITEMS` rows on conductor.rs
(`validate_acyclic`, `assert_no_ungated_fanout_unit`) name items that stay; `.rigger/gates`,
`.rigger/workflow.yml` and the `prompt_groups` labels name no moved item;
`tests/adoption_keys_on_criterion_periphery.rs:2` places `adopt_prior_criterion_branch` at
the conductor under `src/`, a path that predates the conductor crate, as do its other placements:
it narrates a past round, and a test file enters the graph as one pointer node; the kept docs at
conductor.rs 3881, 11029 and 11147 link `RunCtx::land_if_landed`, which resolves on `RunCtx`
wherever the method lives; each "above" and "below" in a moved doc points inside its own fn; the
escaped-continuation test reads conductor.rs's first `\` continuation (1078), which stays; no
`TYPE_` declaration moves, so the ledger's one-spelling test reads the same; the moved spans hold
no U+2014 and no no-os-kill shape, so the content gates pass their re-added lines. The mutation
gate is wired to no stage (`.rigger/workflow.yml`); wired before launch, its `--in-diff` would
read every moved body as changed, a scope the operator rules then.

## Landing order

One at a time: each edits conductor.rs's `mod` group and `LEAF_REGIONS`, and the criteria cite
code by name only, so no move shifts a line a later criterion reads.

1. THE ADOPTION OF PRIOR WORK IS ITS OWN MODULE (8 inbound, 3 of them from child modules).
2. THE INFRA RETRY IS ITS OWN MODULE (4 inbound, all from `run_single_stage`).

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`) if they move.
2. After landing, rebuild and install the binary and run `rigger setup` here.
