# 139 - the conductor's leaf regions are their own modules

## Goal

`crates/rigger-conductor/src/conductor.rs` is 18,091 lines. Five regions in it are leaves: each
calls out only to items that stay in conductor.rs or that another criterion here moves, and
every caller reaches it by a bare name or a `self.` method call that resolves the same from a
child module. Inbound counts the production call sites in conductor.rs outside the region.

| Region | Lines | What moves | Inbound sites (callers) | Outbound | Region-only fields | Shared fields |
|---|---|---|---|---|---|---|
| lessons | 59 | 2 RunCtx methods | 10 (10) | `emit`, `emit_keyed`, `RunCtx::read_current_run` | none | none |
| budget | 260 | 10 RunCtx methods | 18 (7) | 16 sites to 11 items: `git_step`, `refusal_text`, `marked`, `CAUSE_GIT_REFUSED`, `UNIT_RETRY_MARKER`, `emit`, `emit_meta`, `emit_lesson`, `PriorFailure`, `OpenAttempt`, `gate_verdict_high_water` | `prior_failure`, `prior_keeps`, `prior_resume_bound` | `prior_attempts`, `compensation_attempts`, `compensation_feedback`, `cfg`, `rechosen` |
| build-env | 179 | 6 free fns, 6 RunCtx methods | 32 (19); `canary_store.rs` imports one | none | `gate_address`, `run_base` | `cfg`, `deps` |
| events | 206 | 1 free fn, 11 RunCtx methods | 69 (39) | `infra_fault` x2, `without_halt_markers`, `keyed_events_lost` | none | `deps`, `run_id`, `replayed_keys` |
| failure-accounting | 646 | 53 free items, 5 methods of 2 of them | 191 (68); `held.rs` and one rigger-driver test import four | `unit_status_marks`, `DEGENERATE_MARKER` | none | none |

Region-only: no production read outside the region (the RunCtx literals in `drive` and
`RunCtx::for_test` write each). Test sites in `conductor/tests.rs` keep their spelling (P4).
This spec moves each region, unchanged, into a child module of `conductor`: 1,350 lines leave
conductor.rs, and no behaviour, name, order or signature changes. Every other region calls into
several of the five or holds the run loop, so none is a leaf, and it stays in conductor.rs.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Child-module privacy | Rust: a child sees its ancestors' private items, imports and fields | Each module opens with `use super::*;`, so every moved body compiles with its text unchanged. |
| Glob re-export | Rust: `pub use m::*` re-exports each item at its own visibility | Keeps the `crate::conductor::<item>` imports in `canary_store.rs:28-29`, `held.rs:53` and `crates/rigger-driver/src/driver/replay.rs:291`. |
| Production-boundary reader (`production_files`) | `tests/common/fixtures/production_boundary.rs` | A `mod <m>;` with no test `cfg` is production, so each module is audited as conductor.rs is; `the_production_boundary_reader_reads_the_conductor_crate_by_its_test_gates` (`src/cli/setup.rs`) keeps its excluded list. |
| Stream appender audit (`PROJECT_STREAM_APPENDS`, `imports_project_stream`) | `tests/boundary_audit.rs:805-817`, `:908` | The events criterion re-keys its one conductor.rs row to `crates/rigger-conductor/src/conductor/events.rs:append_and_fold_batch`. |
| Prompt-surface sweep (`sweep`, `prompt_bearing`, `ALLOW_LIST`) | `tests/prompt_surface_sweep.rs` | No region spells a `TOKENS` entry, so a moved literal keeps its sweep by one split-file predicate beside `prompt_bearing`: a production `<dir>/<stem>/<name>.rs` is prompt-bearing when `<dir>/<stem>.rs` is, and `sweep` reads a file when either holds. A crate root's or a `mod.rs`'s files never match the path form. At 20c06cd2f it reaches no file (the one match, `conductor/tests.rs`, is test-only), and conductor.rs stays prompt-bearing (lines 29, 60-61, 67, 3506). Entries are re-keyed, never dropped: ToolOutput `:133` and `:134` to `crates/rigger-conductor/src/conductor/attempts.rs`; OperatorMessage `:61` (`{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?} returned N`), `:67` to `:70`, `:74`, `:75` and `:103` to `crates/rigger-conductor/src/conductor/faults.rs`. `:65` (`{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?}: the revie`) stays keyed to conductor.rs. Lessons, build_env and events hold no qualifying literal. THE ATTEMPT BUDGET IS ITS OWN MODULE, the first unit to move a swept literal, owns the predicate; THE FAILURE ACCOUNTING IS ITS OWN MODULE does not. |
| Red-before-green gate | `.rigger/gates/red-before-green.sh` | Each unit's layout row is the test change before its first source commit. |

**THE REGIONS.** Each module is `crates/rigger-conductor/src/conductor/<m>.rs`.

- lessons to `lessons.rs`: `emit_lesson`, `record_lesson`.
- budget to `attempts.rs` (conductor.rs already imports `crate::budget`): `effective_attempts`,
  `counted_attempts`, `logged_prior_failure`, `recorded_keeps`, `re_entry_failure`,
  `max_retries_for`, `remediation`, `charge_failed_attempt`, `charge_refused_work`,
  `kept_at_the_bound`.
- build-env to `build_env.rs`: free `build_env_of`, `build_budget_of`, `spawn_site`,
  `reviewer_carries_build_cache`, `shared_build_cache_paths_of`, `run_base_of`; RunCtx
  `build_env`, `reviewer_has_build_cache`, `run_base_env`, `spawn_env`, `build_budget`,
  `shared_build_cache_paths`.
- events to `events.rs`: free `event_with_meta`, read only inside the region; RunCtx `emit`,
  `append_and_fold`, `append_and_fold_batch`, `stamped`, `emit_with_actor`, `emit_meta`,
  `emit_agent`, `emit_keyed`, `emit_keyed_meta`, `keyed_event`, `emit_keyed_together`.
- failure-accounting to `faults.rs` (conductor.rs already imports `crate::failure`), the FAULTS
  ITEMS with the `impl RefusedRecord` (`reruns`, `task`) and `impl InfraRetries` (`recorded`,
  `after`, `exhausted`) blocks. From 2651-2789: `is_parked`, `is_interrupted`, `is_store_fault`,
  `carries_marker`, `marked`, `RefusedRecord`, `rerun_once_on_refusal`, `SpawnHalt`,
  `spawn_halt`, `is_parked_or_refused`. From 3050-3469: `MISMATCH_MARKER`,
  `PLAN_LANDING_MARKER`, `plan_landing_failed`, `LAND_REFUSED_MARKER`, `landing_refused`,
  `PROBE_FAULT_MARKER`, `probe_fault_halt`, `GIT_STEP_MARKER`, `git_step`, `checkout_branch`,
  `CONTENT_REFUSAL_MARKER`, `UNIT_RETRY_MARKER`, `without_refusal_markers`,
  `on_regenerable_paths`, `refused_unit_work`, `refusal_text`, `HALT_MARKERS`,
  `without_halt_markers`, `INFRA_MARKER`, `infra_fault`, `keyed_events_lost`,
  `SPAWN_CRASH_MARKER`, `spawn_crash`, `spawn_failed`, `spawn_crash_of`, `infra_crash`,
  `STATUS_INFRA_RETRY`, `STATUS_INFRA_HALT`, `infra_mark_key`, `infra_halt`, `handover_halt`,
  `InfraRetries`. From 15016-15102: `CAUSE_REJECT`, `CAUSE_INTEGRATE_CONFLICT`,
  `CAUSE_INFRA_SPAWN`, `CAUSE_INFRA_GATE`, `CAUSE_INFRA_REVIEW`, `CAUSE_INFRA_HANDOVER`,
  `CAUSE_GIT_REFUSED`, `HANDOVER_LAST_LINE_CHARS`, `is_infra_cause`, `review_failure_cause`,
  `gate_failure_cause`. The review helpers between the first two spans stay, as does
  `unit_started_payload`.

**THE MODULE SHAPE.** A module holds, in order: optional `//!` lines, `use super::*;` (followed
in events.rs alone by `use crate::run::STREAM;`, the stream audit's named import), the region's
free items, then one `impl RunCtx<'_> { .. }` with its RunCtx methods. Items keep
conductor.rs's source order, doc comments, attributes and indentation (methods at four spaces,
free items at none). No region-owned state struct, trait, wrapper or new type.

**VISIBILITY.** One rule: every moved item or method that is private at 20c06cd2f becomes
`pub(super)`, and a `pub` or `pub(crate)` one keeps its keyword. One that only its own module reads
is `pub(super)` too: its reach stops at `conductor`, and no lint the gates enable flags it. Fields
keep theirs, except `InfraRetries`'s `ordinal` and `misses` (conductor.rs reads them), which become
`pub(super)`.

**THE PARENT'S LINES.** conductor.rs gains one rustfmt-ordered group above `#[cfg(test)] mod tests;`
and no other line. `mod lessons;`, `mod attempts;` and `mod events;` stand alone: their callers make
method calls, and conductor.rs names no events item, so `use events::*;` would fail `-D warnings` as
unused. `mod build_env;` comes with `pub(crate) use build_env::*;` (free-fn callers,
`canary_store.rs`), `mod faults;` with `pub use faults::*;` (`held.rs`, the rigger-driver test). A
kept conductor.rs doc that places moved code by position or path is accepted as is.

**NO REGION STATE STRUCT, ruled per region.** Lessons, events and failure-accounting have no
region-only field. Budget's three fields and build-env's two would change call sites: the
literals in `drive` and `RunCtx::for_test` write them, and `conductor/tests.rs` writes
`ctx.prior_resume_bound` (three sites) and `ctx.gate_address` (one). Every region is OUT.

**FORMATTING.** `pub(super) ` pushes `event_with_meta`, `emit_with_actor`, `emit_meta`,
`emit_keyed_together` and `spawn_env` past 100 columns; rustfmt rewraps each with a trailing comma,
and P3 reads `,)` as `)`.

**THE LAYOUT TEST.** `each_leaf_region_of_the_conductor_is_its_own_module`, in
`tests/boundary_audit.rs`, is a table with one `(module path, names)` row per region. Per row it
asserts that the module declares every name (`declares`), that conductor.rs declares none of them
(the pattern `\b(fn|const|static|struct|enum|type)\s+<name>\b`, which matches under any prefix:
`declares`'s shape without `trait` and `mod`, since `mod build_env;` would match), and that
conductor.rs holds `mod <m>;`. The names are the region's free items and RunCtx methods, never a
moved type's own methods (`fn after` also names another type's method at conductor.rs:815). Each
name is declared once in conductor.rs at 20c06cd2f, so a row is red before its move, green after.

**THE PROOF.** Each unit runs these at its tip against its base `B`, `M` its module's file name:

- P1 LAYOUT: `cargo test --test boundary_audit each_leaf_region` passes.
- P2 TEST LIST: `cargo test -p rigger-conductor --lib -- --list` prints the same lines (the same
  names and count) at `B` and at the tip.
- P3 BYTES: the pipeline below exits 0: the moved text equals the module's once whitespace,
  `pub(super)` and the module's frame lines are dropped.
- P4 CALL SITES: `git diff --name-only "$B"` lists only conductor.rs, the module,
  `tests/boundary_audit.rs` and, for criteria 2 and 5, `tests/prompt_surface_sweep.rs`; the P4
  pipeline prints nothing.
- P5 LANES: the `lane-no-default` and `lane-core` gates (`.rigger/gates/lanes.sh`) pass.

```sh
norm() { grep -vE '^(//!|use |impl RunCtx<._> \{$|\}$)' | tr -d '[:space:]' |
  sed 's/pub(super)//g; s/,)/)/g'; }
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
- No region item carries `cfg`, `cfg_attr` or `allow`; the `#[derive]`s on `RefusedRecord`,
  `SpawnHalt` and `InfraRetries` move with them, and each module inherits the `cfg` on
  `pub mod conductor` (`crates/rigger-conductor/src/lib.rs:18-19`).
- P3 and P4 read raw `git diff` output; under a proxy that rewrites it, run its pass-through.
- Line numbers are read at 20c06cd2f; a unit finds code by its name.

## Done when

- [ ] THE LESSON RECORDERS ARE THEIR OWN MODULE: `lessons.rs` holds `emit_lesson` and
  `record_lesson`, each `pub(super)`, in one `impl RunCtx<'_>` block, and conductor.rs gains
  `mod lessons;` and nothing else. P1 to P5 pass with `M=lessons.rs`. This criterion OWNS
  `each_leaf_region_of_the_conductor_is_its_own_module` with its lessons row, and the module.
  Every other row is its region's criterion's, NOT this one's.
- [ ] THE ATTEMPT BUDGET IS ITS OWN MODULE: `attempts.rs` holds budget's ten RunCtx methods, each
  `pub(super)`, and conductor.rs gains `mod attempts;` and nothing else. The sweep gains the
  split-file predicate the Prompt-surface sweep row rules, its `//!` names the predicate beside
  the token rule, and the table test `a_file_split_from_a_prompt_bearing_file_is_swept` shows a
  `<stem>/<name>.rs` swept beside a prompt-bearing `<stem>.rs` and unswept beside a plain one, a
  bearing `lib.rs` or a bearing `mod.rs`. `ALLOW_LIST` re-keys its two ToolOutput entries to
  attempts.rs. P1 to P5 pass with `M=attempts.rs`. This criterion OWNS the module, the attempts
  row, the predicate, its test and the two re-keys. The layout test is criterion THE LESSON
  RECORDERS ARE THEIR OWN MODULE's, NOT this one's.
- [ ] THE BUILD ENVIRONMENT IS ITS OWN MODULE: `build_env.rs` holds build-env's six free fns,
  then its six RunCtx methods, visible as VISIBILITY states. conductor.rs gains
  `mod build_env;` and `pub(crate) use build_env::*;`. P1 to P5 pass with `M=build_env.rs`. This
  criterion OWNS the module and the build_env row. The test is criterion THE LESSON RECORDERS
  ARE THEIR OWN MODULE's, NOT this one's.
- [ ] THE EVENT APPENDERS ARE THEIR OWN MODULE: `events.rs` holds `event_with_meta`, then the
  eleven RunCtx methods, visible as VISIBILITY states, and conductor.rs gains `mod events;` and
  nothing else. `events.rs` carries the stream import THE MODULE SHAPE names, and
  `PROJECT_STREAM_APPENDS` re-keys its conductor.rs row to
  `crates/rigger-conductor/src/conductor/events.rs:append_and_fold_batch`, so
  `the_project_stream_appenders_and_graph_opens_are_the_listed_sites` passes. P1 to P5 pass with
  `M=events.rs`. This criterion OWNS the module, the events row, the import and the re-key. The
  test is criterion THE LESSON RECORDERS ARE THEIR OWN MODULE's, NOT this one's.
- [ ] THE FAILURE ACCOUNTING IS ITS OWN MODULE: `faults.rs` holds the FAULTS ITEMS and the two
  impl blocks with the visibility VISIBILITY states. conductor.rs gains `mod faults;` and
  `pub use faults::*;`, so `held.rs:53` and `replay.rs:291` keep their spelling. `ALLOW_LIST`
  re-keys the eight OperatorMessage entries the Prompt-surface sweep row names to faults.rs, and
  `:65` stays keyed to conductor.rs. P1 to P5 pass with `M=faults.rs`. This criterion OWNS the
  module, the faults row and the eight re-keys. The layout test is criterion THE LESSON
  RECORDERS ARE THEIR OWN MODULE's and the split-file predicate is criterion THE ATTEMPT BUDGET
  IS ITS OWN MODULE's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: lessons and failure-accounting read no RunCtx field; build-env calls nothing out.
- **Repeated**: P1 to P5 are pure reads; a moved region leaves no item in conductor.rs.
- **Reverted**: a revert restores conductor.rs byte for byte; no store or fingerprint moves.
- **DROPPED**: nothing; the ten `ALLOW_LIST` entries are re-keyed, and P3 counts every moved byte.
- **Concurrent**: no production code reads conductor.rs's path; units land one at a time.
- **Crash-resume**: a half-moved tree fails P1 or the compile; P2 to P4 read only git and cargo.
- **Cold start**: the next graph build re-extracts the six files; `rigger setup` re-grounds.
- **Existing data**: `specs/106-rigger-is-a-claude-code-plugin-and-the-run-is-detached.md:9`
  cites `:10513` and `specs/108-the-hive-consolidates-upward.md:15` cites `:12788`; each unbuilt
  spec is re-cited before its own launch. Recorded decisions, lessons and findings keep their
  text and conductor.rs anchor and reach moved items by name lookup only; that loss is accepted.

**Not pins, checked at 20c06cd2f:** the `DEFERRED_DOMAIN_ITEMS` rows on conductor.rs name items that
stay; `.rigger/gates` names no conductor path; the `prompt_groups` row
`"conductor::RefusedRecord::task"` (`prompt_surface.rs:644`) is a label; the docs name conductor.rs
only as a path, and none is rendered or names a moved item; the `conductor.rs` strings in dash,
grounder and periphery tests are fixtures; `land_refused`'s doc link to `LAND_REFUSED_MARKER`
(conductor.rs:13791) resolves through `pub use faults::*;`; the moved regions hold no U+2014, no
no-os-kill shape and no `TYPE_` declaration, so the content gates pass their re-added lines. The
mutation gate is wired to no stage (`.rigger/workflow.yml`); wired before launch, its `--in-diff`
would read every moved body as changed, a scope the operator rules then.

## Landing order

One at a time, fewest inbound sites first: each edits conductor.rs's `mod` group and the test.

1. THE LESSON RECORDERS ARE THEIR OWN MODULE (10): it creates the layout test.
2. THE ATTEMPT BUDGET IS ITS OWN MODULE (18).
3. THE BUILD ENVIRONMENT IS ITS OWN MODULE (32).
4. THE EVENT APPENDERS ARE THEIR OWN MODULE (69).
5. THE FAILURE ACCOUNTING IS ITS OWN MODULE (191): the earlier modules reach its items through
   `use super::*;` before and after it lands.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`) if they move.
2. After landing, rebuild and install the binary and run `rigger setup` here.
