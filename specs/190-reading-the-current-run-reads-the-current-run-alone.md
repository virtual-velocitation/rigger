# 190 - reading the current run reads the current run alone

## Goal

`read_current_run` (`crates/rigger-domain/src/run/read.rs:111`) answers the current run's events
and its id as `current_of` (read.rs:122) over `read_run` (read.rs:71). `read_run` makes three
store calls: the boundary lookup, the carried-over knowledge (`CARRY_OVER_TYPES`) from position 0,
and the run's slice from the boundary with `PERCEPTION_TYPES` refused. `current_of` keeps the
events from the last `RunStarted` on, so the carried-over rows before the boundary are read and
then dropped.

Measured on this repository's store on 2026-12-16: the carried-over read hands back 34,059 rows in
0.299 s, its query plan sorts with `USE TEMP B-TREE FOR ORDER BY`, and the call writes two
`/var/tmp/etilqs_*` files of about 78 MB each; the slice hands back 63 rows in 0.007 s. The
dashboard's `/api/state` spends 0.27 to 0.29 s in its events read (`dash_read_run`,
`src/cli/dashboard.rs:543`, one `read_current_run` call), and `rigger status --json` takes 0.30 s.

This spec makes exactly these true, and nothing else:

1. `read_current_run` makes two store calls: the boundary lookup and the run's events from the
   boundary with `PERCEPTION_TYPES` refused. The carried-over read from position 0 is gone from it.
2. For one store state, its answer (the current run's events and the run's id) equals HEAD's
   (THE IDENTITY).
3. `read_run`, `read_run_at_head`, `read_current_run_id` and `read_current_run_typed` make the
   store calls they make at HEAD.
4. On the counting store double, one `read_current_run` costs the run's own events
   (`OneShotFixture::run_events`), where at HEAD it costs `OneShotFixture::cost()`.

OUT: the readers of `read_run` and `read_run_at_head`, which fold the carry-over and keep their
three calls: `watch_poll_over` (`src/cli/mod.rs:3746`), the obligations read
(`src/cli/observe.rs:673`), the orphan sweep (`src/cli/run.rs:1361`, `:1398`), `Sidecar::read`
behind `rigger peers` (`crates/rigger-driver/src/sidecar.rs:385`), `check_emit`
(`crates/rigger-graph-sqlite/src/contextgraph/mod.rs:183`), `run_store`'s writers (`:90`, `:179`,
`append_at_head` `:547`) and `read_current_hold_at_head` (read.rs:208). Narrowing a caller's
read; an index for the carried-over read's sort; caching a read between calls.

## Design

**EXISTING MECHANISMS.**

| Mechanism | Where | Use |
|---|---|---|
| `read_run`: boundary lookup, carried-over `Only(CARRY_OVER_TYPES)` from 0, slice `Except(PERCEPTION_TYPES)` from the boundary, `merged_by_position` | read.rs:71-79 | unchanged |
| `read_current_run` | read.rs:111-116 | THE READ |
| `current_of`; `current_run` (slice from the last `RunStarted`); `current_run_id` (the latest `RunStarted`'s id) | read.rs:122; `crates/rigger-domain/src/run.rs:252`, `:291` | unchanged; THE IDENTITY rests on them |
| `read_from_boundary(store, stream, types)`: `last_position(.., RunStarted).unwrap_or(0)`, then `Only(types)` from it | read.rs:140-147 | takes a `TypeSelection` |
| `read_current_run_id`, `read_current_run_typed` | read.rs:131, :182 | pass `TypeSelection::Only(..)`; their reads unchanged |
| `TypeSelection` (`Copy`; `Only`, `Except`); `EventStore::read_stream_typed`, which hands events back in position order | `crates/rigger-domain/src/eventstore.rs:77`, `:803` | unchanged |
| `OneShotFixture` (`read`: the three calls; `reads(times)`; `cost()`) | `tests/common/fixtures/events.rs:1378` | gains `read_current` and `reads_of_the_run`; `reads` goes |

The callers of `read_current_run`, whose code is unchanged: `RunCtx::read_current_run`
(`crates/rigger-conductor/src/conductor.rs:4110`) with its method calls across `conductor.rs`,
`conductor/planning.rs`, `conductor/review.rs`, `conductor/lessons.rs` and
`conductor/prompt_context.rs`, and the direct calls at conductor.rs:1270, :3021, :3540, :3860;
`crates/rigger-conductor/src/held.rs:151`; `Server::read_current_run`
(`crates/rigger-dash/src/mcpserver.rs:436`, behind `current_run_id` :443 for `rigger_progress` and
`rigger_scratch`); `Driver::silence` (`crates/rigger-driver/src/driver/claude_code.rs:1426`);
`crates/rigger-driver/src/driver/replay.rs:201`; `src/cli/dashboard.rs:556`, :831, :865;
`src/cli/observe.rs:199`, :303; `src/cli/run.rs:424`, :559, :1312, :1329, :1365, :1572, :1841,
:2103; `released_past` (read.rs:250).

**CONSIDERED AND NOT USED.** Narrowing each caller to its own read: about 50 call sites would each
take a variant, where one change in `read_current_run` gives each the same answer. An index on
(stream, type, position) to drop the temporary B-tree: the carried-over read still hands back
34,059 rows that `current_of` drops. Caching the carried-over read between calls: a one-shot
command makes one call, and a cache adds state with no reaper.

**THE READ, decided here.** `read_from_boundary(store, stream, selection: TypeSelection<'_>)` reads
`selection` from the boundary. `read_current_run` is
`Ok(current_of(&read_from_boundary(store, stream, TypeSelection::Except(&PERCEPTION_TYPES))?))`.
`read_current_run_id` passes `TypeSelection::Only(&[TYPE_RUN_STARTED])` and
`read_current_run_typed` passes `TypeSelection::Only(types)`. `read_run` and `read_run_at_head`
keep their bodies.

**THE IDENTITY, decided here.** Write `b` for the boundary, `C` for HEAD's carried-over read and `R`
for the slice. HEAD answers `current_of(merged_by_position(C, R))`; this spec answers
`current_of(R)`.

1. `RunStarted` is not in `CARRY_OVER_TYPES`, so every `RunStarted` of the merge is one of `R`'s,
   and the last one, `L`, is the same event at the same position in both.
2. `current_run` keeps the events from `L` on. A row of `C` at a position at or after `L`'s is at
   or after `b` and was committed before `R`'s read began (HEAD reads `C` first), and
   `CARRY_OVER_TYPES` holds no perception type, so `R` holds that row at that position and the
   merge keeps one copy. `R` is in position order, so the merge's suffix from `L` is `R`'s.
3. `current_run_id` reads `L`'s run id in both.
4. With no `RunStarted`, both forms make the one read from 0 with `PERCEPTION_TYPES` refused.

A `RunStarted` appended between the boundary lookup and the slice read is in `R` in both forms,
and both answer the run it opens.

**THE DOCS, decided here.** The rustdoc of `read_current_run` (read.rs:107-108) names
`read_from_boundary` with the perception types refused in place of `read_run`; that of
`read_from_boundary` (read.rs:136-139) names the current-run read beside the hold and run-id reads;
that of `Server::read_current_run` (mcpserver.rs:431-434) drops "with the carried-over knowledge by
type". The test docs the Notes table names say two calls and the run's own events.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: `OneShotFixture::read_current` and `OneShotFixture::reads_of_the_run`. No new event
  type, config key, verb or flag.
- `read_run`'s three calls and its answer are unchanged; its tests (Notes) pin them.

## Done when

- [ ] a test proves THE CURRENT RUN IS READ FROM ITS BOUNDARY ALONE.
  `read_current_run_is_the_current_run_and_its_id_from_one_read`
  (`crates/rigger-store-sqlite/src/run_store.rs`) pins `read_current_run` over the one-shot fixture
  to `OneShotFixture::read_current`'s two calls (the `RunStarted` boundary lookup, then `Typed` from
  `boundary` with `ONE_SHOT_PERCEPTION_TYPES` refused, materializing `run_events`) with its answer
  unchanged, and each test of the Notes table expects its row's calls and counts.
  `OneShotFixture::reads_of_the_run(stream, reads)` splits a call sequence, compared `uncounted`,
  into a count of `read` and a count of `read_current`, `None` when a call fits no read. This
  criterion OWNS THE READ, `read_from_boundary`'s selection, `read_current` and `reads_of_the_run`
  with the deletion of `OneShotFixture::reads`, the re-pins of the Notes table and THE DOCS.

## Notes

**Existing tests that touch these surfaces.**

| Test | Where | Disposition |
|---|---|---|
| `a_generation_ingested_after_the_run_started_is_absent_from_the_runs_slice` | read.rs:333 | its `read_current_run` expects two calls: the `CARRY_OVER_TYPES` `Typed` goes, the slice `Typed` from 2 materializing 3 stays; its `read_run` positions `[1, 3, 4, 10]` unchanged |
| `a_generation_ingested_with_no_run_started_is_absent_from_the_runs_slice`; the `current_of` table; the `Only` reads at read.rs:458, :475, :503, :572 | read.rs | unchanged |
| `read_current_run_is_the_current_run_and_its_id_from_one_read` | run_store.rs:1708 | `fixture.read_current(STREAM)`; doc :1704-1706 says two calls; its empty-store arm unchanged |
| `read_run_costs_the_runs_own_events_plus_the_typed_carry_over`, `read_run_is_a_log_prefix_whatever_a_concurrent_writer_appends_between_its_reads`, `read_run_with_no_run_started_reads_every_non_perception_event`, `read_run_hands_the_run_back_in_log_order_with_and_without_a_boundary` | run_store.rs:1622, :1663, :1746, :1789 | unchanged |
| `the_mcp_tools_read_the_run_from_its_boundary_and_the_carry_over_by_type` | mcpserver.rs:1287 | after `rigger_peers`, `fixture.read("run")` (:1310); after `rigger_scratch`, `[fixture.read("run"), fixture.read_current("run")].concat()` (:1322) and `fixture.cost() + fixture.run_events` (:1323); doc :1282-1286 says the scratch tool reads the run alone |
| the one-run read at mcpserver.rs:1855 | mcpserver.rs | unchanged (`read_run`) |
| `status_progress_and_the_dash_snapshot_read_the_run_from_its_boundary` | `src/cli/mod.rs:13626` | `fixture.read_current(conductor::STREAM)`, `fixture.run_events`; doc :13620-13624 |
| `a_watch_poll_reads_the_run_from_its_boundary_and_nothing_else` | `src/cli/mod.rs:13766` | unchanged (`read_run`) |
| `a_step_that_does_not_ingest_costs_the_run_and_the_typed_carry_over_per_read` | `crates/rigger-conductor/src/conductor/tests.rs:25805` | `reads_of_the_run` answers `(whole, current)` with `whole + current > 0`; `materialized` is `whole * cost() + current * run_events`; doc :25799-25803 |
| `a_step_that_parks_and_replays_reads_only_the_run_and_the_typed_carry_over` | conductor/tests.rs:25835 | its calls answer `Some` from `reads_of_the_run`; its `read_run` bound unchanged |
| `a_step_that_starts_a_criterion_unit_in_a_repo_reads_adoption_by_lifecycle_type` | conductor/tests.rs:25897 | `rest` answers `Some` from `reads_of_the_run`; the adoption read unchanged; doc :25890-25895 |
| `the_sidecar_reads_the_run_from_its_boundary_and_the_carry_over_by_type` | `crates/rigger-driver/src/sidecar.rs:552` | unchanged (`read_run`) |
| `every_mcp_peers_and_progress_call_reads_the_run_afresh_from_its_boundary` | `tests/one_shot_reads_periphery.rs:179` | the two peers reads stay `read`; the progress read is `after.read_current(STREAM)`; `materialized` is `fixture.cost() + after.cost() + after.run_events`; doc :172-178 |
| `a_current_run_read_through_a_shared_events_file_names_only_its_own_projects_run` | one_shot_reads_periphery.rs:758 | the no-run arm unchanged; the gamma arm (:825-826) `read_current`, `run_events`; doc :750-756 |
| `a_ledger_entry_in_the_run_stream_is_absent_from_the_current_run_read_through_the_namespace` | one_shot_reads_periphery.rs:1142 | its started arm (:1180-1196) loses the `CARRY_OVER_TYPES` `Typed`; its unstarted arm unchanged |
| the namespace and concurrency reads (:87, :836) and the hand-built log (:1066) | one_shot_reads_periphery.rs | unchanged: they read through `read_run` or the store |
| the binary and poisoned-log tests (:413, :519, :585, :631, :1287, :1341) | one_shot_reads_periphery.rs | unchanged: they bound the events a command materializes from above |
| `ReadsFailWhenArmed` and `LandsBehind` users | `tests/common/fixtures/events.rs:683`, `:872` | unchanged: armed by a flag and by appends, not by a call count |
| `a_release_behind_the_hosts_held_read_relaunches_the_session_naming_the_hold` | `tests/claude_code_stream_periphery.rs:5166` | unchanged: it pins no call sequence |

**Corners.**

- No `RunStarted`: one read from 0 with `PERCEPTION_TYPES` refused, as at HEAD; an empty stream
  answers no events and an empty id.
- A `RunStarted` appended between the two calls: THE IDENTITY's last paragraph.
- A carried-over row the current run records: in the slice, as at HEAD.
- A row a stale writer reissued after the boundary at a low revision: read where the log recorded
  it, as at HEAD (`read_stream_typed` anchors `from` on the boundary's position).
- The KurrentDB backend answers the same two `EventStore` calls; the change writes nothing.

**Merge risk.** Specs 164 to 171 edit `src/cli/mod.rs`,
`crates/rigger-store-sqlite/src/run_store.rs` and `crates/rigger-conductor/src/conductor/tests.rs`.
This spec edits test bodies and docs alone in those files (mod.rs:13616-13650,
run_store.rs:1704-1720, conductor/tests.rs:25799-25960), so a conflict there is textual.

## Landing order

C1 alone.

## Before launch (operator)

1. Commit, with this spec, the amendment of spec 101's stated cost in
   `specs/101-a-one-shot-command-folds-only-the-run-it-serves.md`, with `tests/spec_lint.rs`
   re-pinned:
   - Status (lines 3-7): append "Spec 190 narrows the one-shot cost below: `read_current_run`
     reads the boundary and the run's events from it, so a read of the current run alone costs
     the run's own events; `read_run` and `read_run_at_head` keep the run's events plus the typed
     carry-over."
   - Lines 47-48: "a repo step that does not ingest costs exactly the run's events plus the
     knowledge types plus the adoption lifecycle types, and nothing else" becomes "a repo step
     that does not ingest costs exactly the run's events per read, plus the knowledge types per
     `read_run` read, plus the adoption lifecycle types, and nothing else".
   - Line 184: "status reads the boundary and the typed carry-over and takes no step lock"
     becomes "status reads the boundary and the run's events from it and takes no step lock".
   - Lines 447-448: "must cost a one-shot command exactly the run's own events plus the
     carried-over typed events" becomes "must cost a one-shot command exactly the run's own
     events, plus the carried-over typed events for a `read_run` read".
   - Criterion 2's checkbox text stays as built; the Status sentence states its narrowing.

## After landing (operator)

1. Time `/api/state`'s events read and `rigger status --json` on this store, and record the two
   figures beside this Goal's.
