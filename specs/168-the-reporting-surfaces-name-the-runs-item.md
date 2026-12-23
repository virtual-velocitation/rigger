# 168 - the reporting surfaces name the run's item

## Goal

After spec 164 a run lands on its item, `rigger/item/<stem>`, and a start refuses while `rigger-run`
exists, but `rigger status`, the dashboard and `rigger watch` still name or read `rigger-run`.

This spec makes exactly these true, and nothing else:

1. The run branch these surfaces read is the current run's item (`item_branch` of the stem of the
   spec its last `RunStarted` records) when the repository holds that branch, and `rigger-run`
   otherwise, so a project with no repository, and one whose current run started before spec 164,
   prints what it prints at HEAD.
2. `rigger status` prints its release-ready lines for that branch: `release-ready: run branch
   "<branch>" ...` and `git push origin <branch>:<head>`.
3. The dashboard's `/api/state` (`release_ready.run_branch` and `release_ready.pr_command`, which
   the page shows) and `rigger dash --export` name that branch, read at the root of the one attach
   the request resolved: for `?instance=<id>`, that instance's root.
4. `rigger watch` reads CI for that branch's tip.

OUT: the PR head `pr/<stem>-<id>` (spec 82) and the `gh pr create` line; the run's own last line
(spec 164 hands `print_run_state` the item); `rigger status --line`, `rigger status --json` and
`/api/console/snapshot`, which name no branch; the base an attached instance's lines name (the
dashboard's own, as now); `rigger reset`'s help (spec 166); `rigger gate` with no driver serving,
the gate scripts' `rigger-run` rung, a project's `red-before-green.sh` copied before spec 162 and
`rigger validate`'s count of item trees, each kept as at HEAD (THE SURFACES).

## Design

**RELIES ON.**

| Spec | What spec 168 relies on | What spec 168 changes in it |
|---|---|---|
| 82 | `pr_head_branch` (`crates/rigger-domain/src/ledger.rs:639`), the per-run head `pr/<stem>-<short id>` | nothing |
| 162 | `gate_once(.., run_branch)` hands `RIGGER_RUN_BRANCH` through `BuildEnv::with_var` (`crates/rigger-gates-shell/src/gate.rs:217`), which sets a non-empty value over the caller's environment and leaves the caller's for an empty one; `run_gate_for_information` (`crates/rigger-conductor/src/conductor.rs:1262`) hands it `""`; its OUT names the scripts' `rigger-run` fallback and consumers' copies of them here | nothing: THE SURFACES keeps both |
| 163 | `ITEM_BRANCHES`, `item_branch(stem)` (`ledger.rs:618`, `rigger/item/-no-spec` for an empty stem); `rigger reset --runs` removes an item tree, and with spec 169 names one no item names | nothing |
| 164 | a start's item is `item_branch(spec_stem(spec))`; THE START (1) refuses while `refs/heads/rigger-run` exists; UNTIL SPECS 166 TO 170's clause for spec 168; the naming audit's list, `src/cli/mod.rs:refuse_while_the_shared_run_branch_exists` in it | the clause's status, dashboard and watch parts close; its validate, driverless gate and pre-162 copy parts stay as it states them (THE SURFACES) |
| 165 | THE RENAMED SPEC: a start refuses to adopt a run whose recorded spec gives another item, so a run's item is `item_branch(spec_stem(..))` of its `RunStarted`'s spec | nothing |
| 166 | its orphan pass reads the current run's item as `item_branch(&current_run_spec(lifecycle))`; its C1 and C2 delete `reap_dead_run_branch` and `close_landed_units` from the naming audit; its OUT and Notes name `rigger validate`'s count and footprint tests here | that read calls `current_run_item`; the count and its tests stay as at HEAD |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `current_run_spec(events)` (`:10337`): the last `RunStarted`'s spec, stemmed, empty with none | `crates/rigger-conductor/src/conductor.rs` | THE ITEM |
| `branch_exists(repo, branch)` (`:1819`): `branch_present(..)` with a failed read answering no | `crates/rigger-worktree-git/src/worktree.rs` | whether the item is held |
| `RunState::release_ready(run_branch, base)` (`:1027`), `ReleaseReady::lines` (`:553`) | `ledger.rs` | unchanged, handed the branch |
| `release_ready_lines(run_events, run_branch, base)` (`:532`) | `src/cli/observe.rs` | status's lines, unchanged |
| `dash_resolve_attach(instance, registry_dir)` (`:784`): `Local`, `Instance(inst)` or `Empty`, from a fresh registry read; `graph_provider` (`:175`), `calls_provider` (`:206`), `state_graph_provider` (`:227`) and `provider` (`:249`) each call it | `src/cli/dashboard.rs` | `provider`'s resolve gives the root (THE ONE RESOLVE) |
| `run_tip_ci(repo, run_branch)` (`:3642`), `unread_ci_note` (`observe.rs:618`) | `src/cli/mod.rs` | unchanged, handed the branch |

**THE ITEM, decided here.** `current_run_item(events) -> String` (new, `conductor.rs`, beside
`current_run_spec`) is `ledger::item_branch(&current_run_spec(events))`. `run_branch_at(repo:
Option<&str>, events) -> String` (new, `src/cli/mod.rs`) answers it when
`worktree::branch_exists(repo, &item)`, else `RUN_BRANCH`: the one place a reporting surface names
`rigger-run`. `None`, a directory holding no repository, a failed read and a repository holding no
such branch each answer `RUN_BRANCH`. The git read stays in the binary, off `conductor.rs`, whose
module doc keeps it off the adapters. Spec 166's orphan pass reads the current run's item through
`current_run_item`.

**THE SURFACES, decided here.**

| Surface | At HEAD | After |
|---|---|---|
| `rigger status`'s release-ready lines | `status_over` hands `release_ready_lines` `RUN_BRANCH` (`observe.rs:405`) | hands `run_branch_at(Some(&loc.repo_root()), run_events)` |
| `rigger status --line`, `--json`; `/api/console/snapshot` (`console_snapshot_json`, `crates/rigger-dash/src/dash.rs:2892`) | name no branch | unchanged |
| `/api/state`'s `release_ready` | `cmd_dash` hands `serve_on` (`dash.rs:3680`) `RUN_BRANCH` (`dashboard.rs:383`), which `handle_conn` (`:3760`) hands `route_hiding` (`:3292`), `state_json` (`:2851`) and `build_state` (`:1322`) | THE ONE RESOLVE |
| `rigger dash --export` | `render_export(.., RUN_BRANCH, ..)` (`dashboard.rs:300`) | `render_export(.., &run_branch_at(root.as_deref(), &events), ..)`, over `provider(None)`'s answer |
| `rigger gate` with no driver serving | `run_gate_for_information` hands `gate_once` `""`, so `RIGGER_RUN_BRANCH` comes from the caller's environment alone, and with none each script's ladder decides (`.rigger/gates/red-before-green.sh:36`, `.rigger/gates/content.sh:62`: `rigger-run`, then `origin/main`) | unchanged: with no unit driven, the gated tree is as likely the item's own tree or the main checkout as a unit's, and the held item is wrong for both: in the item's tree the merge base is `HEAD`, so every check passes over no commit; in `main` after a squash-merged run, the item's start point puts `main`'s later commits in the range. The `rigger-run` rung stays: a project that started a run since spec 164 holds no `rigger-run`, so the ladder goes on to `origin/main`. A `red-before-green.sh` copied before spec 162 stays the project's: `scaffold_project` writes a set's file only when absent (`write_if_absent`, `src/cli/setup.rs:281`) |
| `rigger validate`'s worktree total | counts no item tree | unchanged: `rigger reset --runs` (specs 163 and 169) names and removes item trees |
| `rigger watch`'s CI | `cmd_watch` reads `run_tip_ci(&loc.repo_root(), RUN_BRANCH)` (`observe.rs:585`) before `watch_poll` (`mod.rs:3627`) reads the run | `watch_poll` and `watch_poll_over` (`:3739`) take `ci: impl FnOnce(&[Event]) -> watch::CiProbe`, which `watch_poll_over` calls once with the run's events it read; `cmd_watch`'s answers `run_tip_ci(&repo, &run_branch_at(Some(&repo), events))` and prints `unread_ci_note`'s note as now |

**THE ONE RESOLVE, decided here.** At HEAD each per-instance closure in `cmd_dash` resolves the
attach itself; the run branch is read instead at the root of the attach `provider` resolved for
the request. `DashInputs` (`dash.rs:864`) gains a fourth element, the repository root its inputs
were read at: `provider`'s `Local` arm answers `Some(loc.repo_root())`, `dash_attach_inputs`
(`dashboard.rs:880`) `Some(inst.root.clone())`, `Empty` `None`. `serve_on` and `handle_conn` take
`run_branch: B`, `B: Fn(Option<&str>, &[Event]) -> String`, for `run_branch: &str`, and
`handle_conn` calls it only beside `state_graph_provider`, for `/api/state`, with the root and the
run's events (`DashInputs`' first element) of its one `provider` call, handing `route_hiding` the
answer; every other arm hands `""`, which no route but `/api/state` reads (`dash.rs:3355`). The
binary hands `run_branch_at` as `B`. `route`, `route_hiding`, `state_json` and `build_state` keep
`&str`. The docs of `DashInputs`, `serve_on` (`dash.rs:3655`) and `handle_conn` (`:3744`) say what
the root is and that a route reading the branch, `/api/state` and any later one acting on it,
calls `B` over the root and run events of its own one `provider` call, never a second resolve,
and that no route reading the branch is handed `""`.

**THE AUDIT, decided here.** `only_the_callers_and_the_kept_readers_name_run_branch`
(`tests/boundary_audit.rs:1867`) lists `src/cli/mod.rs:run_branch_at` from C1, and drops
`src/cli/observe.rs:status_over` (C1), `src/cli/dashboard.rs:cmd_dash` (C2) and
`src/cli/observe.rs:cmd_watch` (C3), each in the criterion that removes its name.

**CONSIDERED AND NOT USED.** `B` resolving the attach itself: a second registry read can answer
`Empty` after `provider` read an instance's done run, and an empty branch makes `pr_command` `git
push origin :pr/<stem>-<id>`, which deletes the remote head. The branch in `DashInputs`: the console
stream calls `provider` every 200 ms (`dash.rs:4146`, `:4160`). A provider for `/api/state` alone:
it spells `provider`'s arms twice. The held item for the driverless gate (THE SURFACES). Item
trees in `rigger validate`'s worktree total: they move the dead share's denominator
(`footprint_advisories`) and the advisory threshold with it, silencing spec 77's dead-worktree
warning. No line when neither branch is held: a project with no repository, and a run started
before spec 164, would print other than at HEAD. The item as the PR head: spec 82's per-run head
keeps a merged PR's deleted remote head off the next run's branch. A second store read in
`cmd_watch`: `watch_poll_over` reads the run once (spec 101). A presence check at each caller: the
rule would stand at four calls.

**THE TESTS, decided here.** Each caller of `serve_on` or `handle_conn` other than C2's rows hands
`|_, _| "rigger-run".to_string()`, each provider answering `DashInputs` answers `None` as its root,
and each caller of `watch_poll` or `watch_poll_over` other than C3's rows hands `|_|
watch::CiProbe::NoRunTip`, outcomes unchanged.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the criterion OWNS. No new event type, config key, verb, flag or route.
- No interim tree carries a non-test function no non-test code calls.
- The naming audit passes on each interim tree.

## Done when

- [ ] a test proves THE STATUS NAMES THE ITEM. A table in `src/cli/mod.rs` over `run_branch_at`,
  each over a store whose last `RunStarted` names `specs/x.md`: a repository holding
  `rigger/item/x` answers it; one holding `rigger-run` alone, one with no commits, a directory
  holding no repository under `GIT_CEILING_DIRECTORIES`, and `None` answer `rigger-run`; a run with
  no spec and `rigger/item/-no-spec` held answers that. In `tests/cli.rs`,
  `the_real_spec_argument_persists_on_a_real_run_and_reaches_the_status_pr_head` expects
  `release-ready: run branch "rigger/item/<stem>"` and `git push origin rigger/item/<stem>:{head}`
  where it expects `rigger-run`, and the release-ready tests over a repository with no commits
  still print `rigger-run`. This criterion OWNS `current_run_item`, `run_branch_at`,
  `status_over`'s call, spec 166's read through `current_run_item`, the audit's `run_branch_at`
  and `status_over` lines, and these rows.
- [ ] a test proves THE DASHBOARD NAMES THE ITEM. In `tests/dash_release_ready.rs`, `serve_on`
  handed a provider answering a done run with root `Some("/r")` unselected and `Some("/a")` for
  `a`, and a `B` recording its calls and answering `rigger/item/x`: `/api/state` calls it once with
  `Some("/r")` and the provider's events, `/api/state?instance=a` once with `Some("/a")`, each
  answering `release_ready.run_branch` `rigger/item/x` and a `pr_command` starting `git push origin
  rigger/item/x:`; `/api/console/snapshot`, `/api/instances`, `/api/graph` and the page never call
  it. In `tests/cli.rs`, in the shape of
  `dash_landing_lists_instances_and_attach_serves_each_instance_store`: an instance whose root holds
  its done run's item answers `/api/state?instance=<id>` naming the item, the dashboard's own
  project, holding no item, names `rigger-run`, and `rigger dash --export` in the instance's root
  names the item. This criterion OWNS `DashInputs`' root and each
  provider arm's, `B` in `serve_on` and `handle_conn`, the binary's `B`, the export's call, the
  docs THE ONE RESOLVE names, THE TESTS' dashboard callers and providers, the audit's `cmd_dash`
  line, and these rows.
- [ ] a test proves WATCH READS THE ITEM'S CI.
  `a_watch_poll_reads_the_run_from_its_boundary_and_nothing_else` hands a `ci` that records its
  calls: one call, with the fixture's run events, and its store reads unchanged.
  `the_run_tip_ci_needs_a_run_branch_and_reads_unknown_when_gh_cannot_read_it` gains a row: in a
  repository holding the current run's item and no `rigger-run`, `run_tip_ci(repo,
  &run_branch_at(Some(repo), events))` reads `Unknown` with its reason, where `run_tip_ci(repo,
  RUN_BRANCH)` reads `NoRunTip`. This criterion OWNS `ci`'s closure type, `cmd_watch`'s closure,
  THE TESTS' watch callers, the audit's `cmd_watch` line, and these rows.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `release_ready_lines_surface_only_on_a_done_run`, its unfinished-run row and the `release/2.0` base row (`observe.rs:969`, `:1021`, `:1079`) | hand `RUN_BRANCH` | unchanged |
| `the_real_spec_argument_persists_on_a_real_run_and_reaches_the_status_pr_head` (`tests/cli.rs:27019`) | `git push origin rigger-run:{head}` (`:27108`) | the item (C1) |
| `release_ready_handoff_surfaces_on_status_for_a_done_run` (`tests/cli.rs:26875`), `release_ready_hands_off_a_unique_per_run_pr_head_naming_the_spec_stem_and_run_id` (`:26944`) | a repository with no commits (`temp_store_project`), `rigger-run` | unchanged |
| `tests/dash_release_ready.rs` (`"rigger-run"` to `serve_on`, asserted at `:147`, `:244`) | a `&str` | a `B` answering `rigger-run` and a root of `None`, outcomes unchanged, beside C2's rows |
| the other `serve_on` callers (`dash.rs:4880`, `tests/common/served.rs:74`, `:141`, `tests/dash_calls_route_periphery.rs:181`, `tests/dash_console_stream_periphery.rs:135`, `tests/dash_kg_graph_route.rs:1378`, `tests/dash_run_tree_spine.rs:209`), `handle_conn`'s test calls (`dash.rs`) and every provider answering `DashInputs` | `"rigger-run"`, three elements | THE TESTS |
| `render_export`'s callers (`dash.rs:7912`, `:7951`, `tests/subject_lens_overlay_serving_seam.rs:150`), the `build_state` tests (`dash.rs:10482`, `:10488`, `:10507`) | | unchanged: both keep `&str` |
| the watch tests handing `watch::CiProbe::NoRunTip` (`mod.rs:13612`, `:13773`, `:13970`, `:14129`, `:14212`, `:14256`) | a value | THE TESTS |
| `tests/build_env_authority_periphery.rs`, the `scan_residue_*` and `scratch_footprint_totals_*` tests, the validate footprint test, `crates/rigger-console/src/console/mod.rs:951`'s test-module `release_ready("rigger-run", ..)` | | unchanged (THE SURFACES) |
| `only_the_callers_and_the_kept_readers_name_run_branch` | five sites once spec 166 lands | three: `<top level>`, `refuse_while_the_shared_run_branch_exists`, `run_branch_at` |

**Corners.**

- A done run whose item `rigger reset --runs` deleted (spec 163) prints `rigger-run`'s lines, as at
  HEAD; its work has landed.
- A repository holding `rigger-run` and the current run's item reads the item. A run with no spec,
  and a store with no `RunStarted`, read `rigger/item/-no-spec`; the second has no done run, so no
  release-ready line, and `rigger watch` reads that branch's CI when the repository holds it.
- An `Empty` attach reads no store, so no line reads its `rigger-run`. An instance leaving the
  registry after `provider`'s resolve draws an empty graph, as at HEAD; its branch is read at the
  root `provider` answered.
- A project directory with no repository of its own inside another repository's tree reads that
  repository's refs, as `run_tip_ci` does at HEAD.
- Cost: each `/api/state` request runs one git read beside its graph read; no other route and no
  stream poll runs one.

## Landing order

C1 first, then C2 and C3 in any order, after specs 164, 165 and 166.

## Before launch (operator)

1. Specs 163, 164, 165 and 166 are landed and installed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned, and push.

## After landing (operator)

1. `git pull --ff-only`, `cargo install`, then `rigger setup`.
