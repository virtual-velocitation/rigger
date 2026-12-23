# 185 - The code endpoint answers a unit's change

## Goal

The dash's route table (`route_hiding`, `crates/rigger-dash/src/dash.rs`) has no code route, so a
person watching a run cannot see from the console what a unit changed. The conductor shows that
change to every reviewer (`RunCtx::review_packet`), and knows the range of each landing as it makes
it, but `UnitIntegrated` records one commit and no range.

This spec makes exactly these true, and nothing else:

1. `UnitIntegrated` records the change its integration landed only when that is every landing the
   unit made in the run, and none otherwise. A unit that landed and was rolled back or compensated,
   whose integration a crash interrupted once a landing was under way, whose run tip moved under a
   landing pass, or that landed again at a later attempt shows no change. That is the price of never
   showing part of one.
2. `GET /api/code?unit=<id>` answers that recorded change, or, for a unit not integrated, the change
   the conductor shows a reviewer of its tree.
3. Nothing in the request reaches git unchecked.

OUT: the page that draws it (spec 174); any file read, which spec 96's code pane decides against a
unit's tree; the whole-file form (172); any write route; any reading of a landed range from the rows
the conductor records for its own resume, which this spec counts and does not change; the range of a
planner's landed commits, which `integrate_plan_commits` picks one at a time.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
a500d7a6a79f876bfbca88ef083876afc63b4992. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 185, 174, 175, 176, 96, 97, 172, 98, 177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 185 relies on | What spec 185 changes in it |
|---|---|---|
| 95 | `DagRecorded.plan` and `DagUnit` | `DagUnit` gains `check_in` |
| 168 | `run_branch_at(repo, events)` and `DashInputs`' root | `/api/code` joins the callers of `B` |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the endpoint reads 1's recorded change |
| 3 | 1, 2 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `RunCtx::integrate_and_emit`, `Integration`, `RunCtx::record_landed` | `crates/rigger-conductor/src/conductor.rs` | where each landing's `pre_merge` and sha are both in hand |
| `RunCtx::record_landing_intent`, `STATUS_INTEGRATE_LANDING_INTENT` | `crates/rigger-conductor/src/conductor.rs` | the row the merge loop records right before `Worktree::land`, its one call |
| `Unit`, `RunState::apply` | `crates/rigger-domain/src/ledger.rs` | the fold the endpoint reads |
| `RunCtx::review_packet`, `Worktree::fork_point`, `Worktree::diff_files` | `crates/rigger-conductor/src/conductor/review.rs`, `crates/rigger-worktree-git/src/worktree.rs` | the whole change a reviewer is shown; its read becomes one free function both call, and `fork_point`, whose one caller outside tests is that read, is deleted |
| `run::current_run_base_tip`, `is_check_in` | `crates/rigger-domain/src/run.rs`, `wave.rs` | where a check-in's change begins |
| `SpawnRequest.dir` | `crates/rigger-domain/src/spawn.rs` | the recorded path of the tree a unit's spawn works in |

**THE RECORDED CHANGE, decided.** `UnitIntegrated` gains `changes`, a list of `{from, to}` commit
pairs in landing order, defaulted and left off the wire when empty; `ledger::Unit` gains the same
list, which each `UnitIntegrated` sets. `Integration` carries it from `integrate_and_emit` to the
three places that append `UnitIntegrated` for a landed unit: `run_single_stage`'s two and
`run_speculation`'s.

Inside `integrate_and_emit`, each landing of the merge loop adds the pair it hands `record_landed`,
the run branch's tip right before that landing and the landed commit. So an ordinary landing gives
one pair, a mixed conflict's resolution and its owed regeneration two, and a sibling that landed
between them is in neither.

The list is whole or it is absent. `integrate_and_emit` returns it only when the run's log records
no compensation of the unit (a `UnitFailed` with `META_COMPENSATED`) and its
`integrate-landing-intent` rows for the unit, across all its attempts, are exactly one of these:
- one row, which this call wrote;
- two rows, which this call wrote for a mixed conflict's resolution and then its regeneration.

In every other case it returns none, `UnitIntegrated` records no list, and the endpoint answers 404
`no change recorded`. The test counts rows and reads no git history. A row this call wrote is one
its `record_landing_intent` appended: a second call at the same attempt starts its passes at 1
again, and the key of a pass an earlier call recorded appends nothing. Nothing rebuilds a missing
part from the log or from git.

**THE CODE ENDPOINT, decided.** The dash gains `CodeSource` (`crates/rigger-dash/src/dash.rs`), a
read-only interface with one method, implemented at the composition root (`src/cli/dashboard.rs`).
`handle_conn` serves `/api/code?unit=<id>` over the root and run events of its one `provider` call
and the branch `B` answers for them. The request names a unit and no commit; the answer is `{unit,
changes}`, each change `{from, to, files}`, a file its path, status, line counts and patch.

| The unit | Answer |
|---|---|
| folds to `Integrated` with recorded changes | one change per pair, in order, each through `whole_change` at the root |
| folds to `Integrated` with none | 404 `no change recorded` |
| is not integrated, and the `dir` of its latest `SpawnRequested` that has one stands | one change, `whole_change` in that tree, as `review_packet` shows it |
| is not integrated, with no such `dir` standing, and the `Unit.branch` it recorded still exists | one change, `whole_change` at the root |
| any other the run names | 404 `no commit recorded yet` |

`worktree::whole_change(dir, onto, base, head)` is the one read of a unit's change: from `base` when
one is given and is an ancestor of `head`, else from the merge-base of `onto` and `head`, the read
`fork_point` made, with `diff_files(dir, from, to)`, the free function the method of that name now
calls, over that range. `review_packet` calls it for the packet's whole change, `onto` its
repository's head and `base` a check-in's run base, as at the base commit. The endpoint calls it for
a recorded pair with `from` as its `base`, and for a standing tree with the run's branch as `onto`,
the tree's `HEAD` as `head`, and `run::current_run_base_tip` as `base` when the unit's plan has
`check_in`; for a recorded branch it passes the same `onto` and `base` with `refs/heads/<branch>` as
`head`. `DagUnit` gains that field from `is_check_in` over the workflow as authored, the call
`review_packet` makes.

A commit the repository no longer holds, or a run's branch that is gone, answers 404 naming it. Any
other failed git read answers 500 with git's words, never an empty change.

**WHAT REACHES GIT, decided.** A page on any origin can send this GET, so nothing in it is passed on
unchecked. `unit` is percent-decoded once, and the route answers 400, before any git process starts,
unless it is then an id the run names, a key of `RunState.units` or a member of `RunState.owed`; the
value itself never reaches git. A commit id read from the log is used only when it is 40 or 64 hex
digits, and a recorded change that holds any other id answers 404 `no change recorded`; a branch is
used only as `refs/heads/<name>`. A unit's branch comes from the log, never from the request, and is
used only when the repository holds a ref of exactly that name; else the last row answers.
`whole_change` and `diff_files` pass `--end-of-options` before their revisions, `diff_files` its
`--` after them as now, so a revision that opens with `-` is one git refuses, never an option such
as `--output=<path>` that writes a file. The conductor's callers gain the same guard.

**CONSTRAINTS WALK, decided.**
- empty: a tree that holds no commit of its own answers one change with no files, a check-in's its
  run's change so far, as its reviewer would be shown; an integration with nothing to land records
  no change.
- repeated: a unit that integrates twice answers by its latest `UnitIntegrated` alone, and that one
  records no change, the first's row being held. A pass whose run tip moved under it wrote its row
  and landed nothing, so the pass that lands makes two rows and the unit records none.
- reverted: a compensated unit is no longer `Integrated`, so it answers by the table's last three
  rows, and its next integration records no change. So does the next one after a red post-merge gate
  rolled a landing back.
- DROPPED: a unit whose tree and branch are deleted after landing still answers, its commits being
  reached through the run's branch. An escalated unit, or one approved and never merged, loses its
  tree and keeps its branch, so it answers from the branch; one with neither answers the last row.
- concurrent: a sibling's landing moves the run's branch and no recorded pair. A racing speculation
  answers the tree of the lane whose spawn was requested last.
- crash-resume: an integration finished by a later process or a retry after its first landing intent
  was recorded records no change; one interrupted before that intent records its list. Between a
  landing and its `UnitIntegrated` the unit answers by its tree, whose commits are already on the
  run's branch, so its change has no files until the event is recorded.
- cold start: a run with no unit started and no DAG recorded names no id, and answers 400 for every
  one.
- existing data: a `UnitIntegrated` recorded before this spec holds no change; a plan with no
  `check_in` reads from the merge-base.
- cost: the route runs three `git diff` reads per change on the accept loop, and patches are whole.

**DOCUMENT EDITS, decided.** Criterion 2 rewrites docs/architecture-addendum-mission-control.md
section 5's `diff=` code route to the form above, and adds this spec's row to its Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- The route is read-only over the repository and the store.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE RECORDED CHANGE: over a scratch repository, a unit that lands once records
  one pair, whose diff is its own files and none of a sibling's that landed first; a mixed conflict
  with a sibling landing between its two landings records two; a speculation's winner and an
  integration interrupted after its approval and before its first landing intent, its conflict
  resolver's run among them, each record theirs; each of these records none: an integration resumed
  after its first landing intent, after its landing and before that was recorded, or between a mixed
  conflict's two landings, one whose run tip moved under a pass, and one at a later attempt after a
  red post-merge gate or a compensation; and the fold holds the latest event's list. This criterion
  OWNS `UnitIntegrated.changes`, `Integration`'s list and `Unit.changes`.
- [ ] a test proves THE CODE ENDPOINT and WHAT REACHES GIT: over a scratch repository and a recorded
  stream for each row of the endpoint's table, the route answers what the row states, the recorded
  change after the unit's tree and branch are deleted, an escalated unit's from its branch after its
  tree is removed, a compensated unit's and an owed one's 404 among them; a recorded branch of
  `--output=<tmp>/x` answers that 404; for a unit in review its one change holds the files and
  patches `review_packet` shows at the same head, a check-in's from the run's base; a `unit` of
  `--output=<tmp>/x`, plain and encoded, and an unknown one each answer 400; `whole_change` handed
  `--output=<tmp>/x` as `onto` or `head`, and `diff_files` handed it as a revision, answer an error;
  and `<tmp>` stays empty. This criterion OWNS `CodeSource`, the route, `whole_change`,
  `DagUnit.check_in` and the guard.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `diff_files_reads_each_changed_files_status_counts_and_patch_since_the_fork_point`, `diff_files_reads_a_type_change_as_one_file_holding_both_its_sections` | `crates/rigger-worktree-git/src/worktree.rs` | criterion 2: read the fork from `whole_change`'s `from`, `fork_point` being deleted; every other assertion unchanged |
| `the_review_packet_is_its_groups_on_each_branch` | `crates/rigger-conductor/src/conductor/tests.rs` | keeps |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 2: hands a `CodeSource` answering 404 |

## Before launch (operator)

1. Specs 95 and 168 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
