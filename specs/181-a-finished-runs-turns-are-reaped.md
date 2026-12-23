# 181 - a finished run's turns are reaped

## Goal

Spec 99 records each line of an agent's session as a `TranscriptTurn` on its run's `turns/<run>`
stream of the progress store (`.rigger/progress.db`): a run's sessions, each tool result capped at
32 KB, megabytes a run. Nothing deletes a row of that store. `rigger reset --runs` moves the run
log's episodes to `.rigger/episodes.db` (`move_episodes`, `src/cli/hygiene.rs`, spec 143) and prunes
the graph, and neither touches `progress.db`. The dash reads the current run's turns alone (spec
180), so every earlier run's turns are bytes no reader reads, and `progress.db` grows run on run.

This spec makes exactly these true, and nothing else:

1. Each `rigger run` start, once its run is begun or adopted and while it holds the step lock,
   deletes from `progress.db` every `TranscriptTurn` of its project on a `turns/` stream other than
   its run's.
2. `rigger reset --runs`, with no live writer, deletes the same rows for the run its log names
   current, and reclaims the free space in `progress.db`'s file.
3. `rigger --help`'s `run` and `reset --runs` entries, the reset's docs and the rigger-reset-store
   and using-rigger skills say so.

OUT: the `progress/<run>` streams and every record on them, which `rigger evaluate` reads for any
run; the run log and its episodes; the raw stream file (spec 99); a finished run's turns over the
dash, the CLI or MCP; compacting `progress.db` at a run start; a count of reapable turns on `rigger
reset`'s menu; turns recorded under a project's legacy identity before its id was minted (Corners).

## Design

**RELIES ON.** Line numbers here are at `a37207ad5`.

| Spec | What spec 181 relies on | What spec 181 changes in it |
|---|---|---|
| 99, as redrafted | `TranscriptTurn` and `progress::TYPE_TRANSCRIPT_TURN`, recorded on `progress::turns_stream_of(run)` (`turns/<run>`) in `progress.db` alone, by the sink `run_cli` alone wires (`crates/rigger-domain/src/progress.rs`) | `turns_stream_of` formats `progress::TURNS_PREFIX`, which the reap reads (C1) |
| 180 | `open_existing_progress_db` (`src/cli/run.rs`), the one opener of a `progress.db` that may not exist, answering `None` for a missing file | nothing |
| 143 | `reset --runs`' episode move: `move_episodes`, `reclamation_lines` (`src/cli/hygiene.rs`), `Store::bytes_on_disk`, `Store::reclaim_space` (`crates/rigger-store-sqlite/src/eventstore/sqlite.rs`) | `reclamation_lines` takes the file's noun (C2) |
| 163 | `reset_runs`' re-read of the whole run stream after `close_landed_units`, inside `reap_project_items` (`hygiene.rs:1199`, `:1240`), under the probe's step lock | the re-read moves into `reset_runs`, which hands it to `reap_project_items` and reads the current run from it (C2) |
| 164, 165, 166 | edit `rigger run`'s start sweeps, the `--runs` help and the reset-store skill | nothing: this spec lands after them and its lines sit beside theirs |

Specs 109, 114, 117 and 125 are not landed; this spec relies on none of them.

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `Store::delete_derived` | `sqlite.rs:301` | `reap_turns` takes its shape: one immediate transaction answering the count deleted |
| the literal prefix predicate `substr(stream, 1, length(?1)) = ?1` | `has_stream_prefix` (`sqlite.rs:238`), `rename_stream_prefix` (`:261`, `:268`), `alias_histories` (`:707`), `plan_derived_prune` (`:801`) | spelled once as `STREAM_PREFIXED`, which they and `reap_turns` read |
| `Namespaced::scoped_name` | `crates/rigger-store-sqlite/src/eventstore/namespace.rs:106` | the project's whole `turns/` prefix and its kept stream's whole name |
| `open_progress_backend`, `progress_backend` | `src/cli/run.rs:299`, `:1051` | the run start's `progress.db` |
| `acquire_step_lock`, `fresh_run_if_requested`, the run-start sweeps, `stderr_line` | `run.rs:1015`, `:1138`, `:1127-1158`, `src/cli/mod.rs:433` | the lock the start holds; the run it keeps; where its reap sits; its line |
| `live_writer_facts`, `LiveWriterFacts::driver_dead` | `hygiene.rs:846`, `:825` | the reset's gate, under the probe's step lock |
| `move_episodes`, `reclamation_lines`, `RIGGER_DIR` | `hygiene.rs:1063`, `:599` | the reset's reap takes their shape and words |
| `run::current_run_id` | `crates/rigger-domain/src/run.rs:291` | the run the reset keeps |
| `ITEM_REAP`, `render_reset_store_skill`, the using-rigger render, `committed_registry_docs_are_in_sync_with_a_fresh_render` | `crates/rigger-domain/src/docs.rs:952`, `:960`, `:250`, `src/cli/mod.rs:7565` | the shared sentence both skills read, and its pin |

**CONSIDERED AND NOT USED.** Keying the reap on `RunArchived` (spec 114): not landed, and it writes
none on a server-backed log or outside git. Deleting an earlier run's `progress/<run>` stream whole:
`.rigger/gates/evaluate.sh`'s `progress_rows` reads it for any run, and spec 143 keeps earlier runs
evaluable. A delete on the `EventStore` interface: `progress.db` is always the sqlite `Store`
(`open_progress_backend`), and a server-backed implementation would have no caller. Reaping at a
run's teardown: a run killed or out of quota tears nothing down, and the next start runs either way.
Compacting `progress.db` at each run start: `reclaim_space` rewrites the whole file through a copy
in memory, and sqlite reuses the freed pages for the next run's turns. A deleted line for a count of
0: it would print at every start and every reset. Deleting in batches, each its own transaction: the
literal prefix uses no index, so each batch would scan the file again. A second read of the run
stream for the reset's current run: spec 163 already re-reads it under the same lock.

**THE DELETE, decided here.** `Store::reap_turns(prefix, keep) -> Result<usize, Error>`
(`sqlite.rs`, beside `delete_derived`) deletes, in one immediate transaction, every row whose stream
starts with `prefix` (matched literally through `STREAM_PREFIXED`, so a `_` or `%` in a project id
is no wildcard), whose stream is not `keep`, and whose type is `progress::TYPE_TRANSCRIPT_TURN`, and
answers how many; a failure rolls the whole of it back. `STREAM_PREFIXED` is a `const &str` in
`sqlite.rs`, read by the five queries above and this one. `reap_earlier_turns(progress: &Store,
identity, current) -> Result<usize, Error>` (`src/cli/mod.rs`) is the one call both triggers make:
the prefix is `Namespaced::scoped_name(identity, progress::TURNS_PREFIX)`, `keep` is
`Namespaced::scoped_name(identity, &progress::turns_stream_of(current))`, and an empty `current`
deletes nothing and answers 0. `progress::TURNS_PREFIX` is `"turns/"`. `turn_reap_line(reaped:
Result<usize, &dyn std::fmt::Display>) -> Option<String>` (`src/cli/mod.rs`, beside it) is the one
spelling of what a reap says, a failed open and a failed delete each handing it its error, and each
trigger prefixing its own command: a count above 0 answers `deleted <n> transcript turn(s) of
earlier runs from .rigger/progress.db`, an error `kept earlier runs' transcript turns: <error>`, and
0 answers `None`.

**AT A RUN START, decided here.** In `run_cli` (`src/cli/run.rs`), after the orphan sweep's `if let
Some(root) = sweep_root { .. }` block (`:1156-1158`) and outside it, since `progress.db` is local
for every store selection: `reap_earlier_turns(&progress_backend, &identity, &run)`, `run` being the
run `fresh_run_if_requested` began or adopted. A start adopts only the latest run
(`ensure_started_pinned`, `crates/rigger-store-sqlite/src/run_store.rs:170`; `--adopt` refuses any
other), so no earlier run of its log is resumed. It runs under the step lock the start took
(`:1015`), so no other driver writes a turn meanwhile. `turn_reap_line`'s line, if any, goes through
`stderr_line` prefixed `rigger run: ` (`run_cli`'s `command`, `run.rs:966`), and the run goes on, an
error retried at its next start. Nothing is compacted. Spec 77's constraint that the store and its
backups are never auto-deleted (`specs/77-disk-lifecycle.md:121`) covers store files and backups as
wholes, not rows a store's own reap retires, as `reset --derived`'s delete of derived events is.

**AT RESET --RUNS, decided here.** In `reset_runs` (`src/cli/hygiene.rs`), the whole-stream re-read
spec 163 makes inside `reap_project_items` (`:1240`) moves to `reset_runs`, right after
`close_landed_units` (`:998`): `reset_runs` reads it once, hands it to `reap_project_items` in place
of `store`, and reads the current run from it through `run::current_run_id`, so a run begun after
the reset's first read and ended before its probe is the one kept. After the moved lines print
(`:1007`) and before `std::mem::drop(probe)` (`:1008`), so the probe's step lock covers it, the turn
reap runs when `probe.facts.driver_dead()`, that re-read names a run, and
`open_existing_progress_db(&loc.file("progress.db"))` answers a store. It takes `bytes_on_disk`,
reaps through `reap_earlier_turns` with `loc.identity()?`, and reclaims through
`reclaim_space(before)` whatever the count, so pages a run start's reap freed return to disk too.
Two rules print its lines, each on its own: `turn_reap_line`'s line, prefixed `reset --runs: `; then
`reclamation_lines("reset --runs", ".rigger/progress.db", ..)` when `reclaim_space` rewrote the file
or failed, never when it found no free page (`compaction_ran` false with no error). So a count of 0
over free pages prints the reclamation line alone, a rerun after a failed reclamation retries it and
says so, and a count of 0 with no free page prints nothing. A failed open or delete prints
`turn_reap_line`'s kept line, skips the reclaim, and the reset goes on to the prune, a rerun
retrying it. With any live writer (`driver_dead()` false: a run holding the step lock, a live spawn
or a live driver registration) the reset skips the turn reap and prints nothing; the next `rigger
run` start or the next reset with no live writer deletes those turns. It runs for a server-backed
log too, since `progress.db` is local, keeping the run that log names. The prune's closing line,
which says the prune deletes no event from the log, stays: the log is `events.db`.

**THE WORDS, decided here.** `reclamation_lines` gains a `noun` parameter, written where four of its
arms say "the log file"; its callers in `delete_derived_events` (`hygiene.rs:572`) and
`move_episodes` (`:1090`), and its test helper `lines_of` (`:1699`), pass `"the log file"`, so their
lines keep their words. Its fifth arm, a database with no file behind it, which an opened
`progress.db` never reaches, keeps its words.

**COST, decided here.** A reap is one scan of `progress.db`'s rows, since the literal prefix uses no
index, under one write transaction; a run start makes it once. Between resets, `progress.db` holds
the current run's turns and the pages earlier runs' turns freed, which the next run's turns reuse;
`reset --runs` returns them to disk. `reset_runs` re-reads the run stream once after the close
whether or not a reap follows; spec 163 read it only when its item reap ran.

**THE DOCS, decided here.** C1: `src/main.rs`'s `rigger run` entry (`:213`) says each start deletes
earlier runs' transcript turns from `.rigger/progress.db` and says how many on stderr;
`docs/architecture-addendum-mission-control.md` §3 says each run start deletes earlier runs' turns,
so a finding's link to a turn opens while its run is current, and the Delivery table gains a row for
181; the `FootprintCategory` doc (`src/cli/mod.rs:4779-4785`) and `store_and_backup_bytes`' doc
(`:4965-4967`) say spec 77's constraint covers store files and backups as wholes, and that a run
start deletes earlier runs' turns inside `progress.db`. C2: `src/main.rs`'s `reset --runs` entry
(`:310-337`) gains a sentence: with no live writer it deletes earlier runs' transcript turns from
`.rigger/progress.db` and reclaims the file's free space, as each `rigger run` start deletes them;
`TURN_REAP` (`docs.rs`, beside `ITEM_REAP`) says the same and is read beside `{ITEM_REAP}` in the
using-rigger render (`:250`) and in `render_reset_store_skill` (`:1007`); the using-rigger sentence
that `reset --runs --derived` sheds "the dead-run graph rows, earlier runs' episodes and the derived
index" (`:286-287`) names earlier runs' turns; `render_reset_store_skill`'s count of files holding
"anything durable" (`:967-968`) and its `progress.db` bullet (`:986-990`) say that file's turns are
the current run's alone and its `progress/<run>` records are kept for any run, its menu sentence
(`:993-995`) says `--runs` deletes those turns and reclaims the free pages with no menu line of its
own, and the sentence after `{ITEM_REAP}` (`:1007`) says the reset's only writes to the log besides
the move are appends, as spec 163's check-in words it, the turn delete being in `progress.db`;
`skills/rigger-reset-store/SKILL.md`, `skills/using-rigger/SKILL.md` and
`docs/handbook/using-rigger.md` are re-rendered with the tree's binary; in `hygiene.rs`,
`cmd_reset`'s `--runs` bullet (`:9-12`) names the turn delete, its composition paragraph (`:36-46`)
says the turn reap is a third file's commit whose failure ends nothing, and `reset_runs`' doc
(`:916-958`) gains THE TURN REAP beside THE REAP and the re-read beside its whole-stream read.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: `Store::reap_turns`, `STREAM_PREFIXED`, `reap_earlier_turns`, `turn_reap_line`,
  `progress::TURNS_PREFIX`, `TURN_REAP`. No event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- No row of the run log, no `progress/<run>` row and no turn of the current run is deleted.
- An operator line or string a criterion adds to a file `tests/prompt_surface_sweep.rs` qualifies
  takes its `ALLOW_LIST` entry in that criterion.

## Done when

- [ ] a test proves A RUN START REAPS EARLIER RUNS' TURNS. A `Store::reap_turns` table in
  `sqlite.rs` over one store holding turns of project `alpha` on `turns/r1`, `turns/r2` and
  `turns/r3`, a `SpawnLaunched` on `turns/r1`, a turn on `progress/r1`, turns of project
  `alpha-turns` and of project `my_repo` beside `myXrepo`: reaping `alpha` keeping `turns/r3`
  deletes the turns of `r1` and `r2` alone and answers their count, and every other row keeps its
  position, stream, revision and bytes; reaping `my_repo` leaves `myXrepo`'s; a second reap answers
  0. The existing `has_stream_prefix_matches_literally_not_as_a_like_pattern` and
  `rename_stream_prefix_moves_history_preserving_revisions` pass over `STREAM_PREFIXED`. A
  `reap_earlier_turns` table in `src/cli/mod.rs`: an empty current deletes nothing; a current keeps
  its own stream. A `turn_reap_line` table: a count above 0, an error, and 0 with no line. In
  `tests/cli.rs`, through `rigger run` on a store whose `progress.db` holds an earlier run's turns
  and `progress/<earlier>` records: after the start, the earlier run's turns are gone, its
  `progress/<earlier>` records and the current run's turns stay, and stderr carries the deleted
  line, compared through a `tests/common/episodes.rs` helper `turns_deleted(command, n)` beside
  `moved`; `common::cli::usage_entry_lines` finds the turn sentence in `rigger --help`'s `rigger
  run` entry. This criterion OWNS `reap_turns`, `STREAM_PREFIXED`, `reap_earlier_turns`,
  `turn_reap_line`, `TURNS_PREFIX`, `turns_deleted`, the run start's call, the C1 docs and these
  rows; the reset's reap is criterion 2's, NOT this one's.
- [ ] a test proves RESET --RUNS REAPS THEM. In `tests/episodes_archived_periphery.rs`, over a
  `seed_episodes` store whose `progress.db` also holds turns of an earlier run, each larger than a
  page (a 32 KB tool result), and of the current one: with no live writer the reset deletes the
  earlier run's turns, keeps the current run's and every `progress/<run>` record, and prints
  `turns_deleted("reset --runs", n)` and a reclamation line naming `.rigger/progress.db` between the
  move's lines and the prune's, the file ending smaller; with the step lock held it deletes none and
  prints neither; a second reset prints neither; a store whose earlier turns a run start deleted
  prints the reclamation line alone; with no `progress.db` the reset prints neither and creates
  none; a `progress.db` that cannot be opened prints the kept line, the prune's line still follows
  and the reset exits 0. Beside `reset_runs_keeps_a_server_logs_episodes`, a server-backed row
  appends its current run's `RunStarted` to the server log, since the run kept is read from the
  selected log, and the reset deletes the earlier run's turns; it is skipped where no container
  runtime is reachable, as that test is. Its existing rows pass with their lines unchanged. The
  `lines_of` rows in `hygiene.rs` pass `"the log file"` with their lines unchanged, and a row with
  `".rigger/progress.db"` names it. `the_docs_name_the_episode_archive`, or a row beside it, finds
  the turn sentence in `rigger --help`'s `reset --runs` entry and in both committed skills. This
  criterion OWNS the re-read's move into `reset_runs` and `reap_project_items`' parameter, the
  reset's call, its lines, `reclamation_lines`' noun, `TURN_REAP`, the C2 docs and these rows.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| each `reset --runs` test in `tests/episodes_archived_periphery.rs`, `tests/reset_runs_closes_landed_run_periphery.rs`, `tests/cli.rs`, `tests/compaction_generations_periphery.rs`, `tests/obligation_fold_periphery.rs`, `tests/reset_derived_live_writer_guard_periphery.rs` | | unchanged: no store of theirs holds an earlier run's turn or a free page in `progress.db`, which nothing deletes from at HEAD, so the reset prints no turn line (C2) |
| each `rigger run` test in `tests/cli.rs` | | unchanged: no store of theirs holds an earlier run's turn, so the start prints no turn line (C1) |
| the second `rigger run` start of `tests/compaction_generations_periphery.rs` (`:4604-4611`), `tests/new_run_critique_refusal_periphery.rs` (`:341-347`, `:454`, `:612-627`, `:712-717`), `tests/plan_critique_spec_defect_stop_periphery.rs` (`:505-512`) and `tests/halted_spawn_wip_recovery_periphery.rs` | | unchanged: none compares stderr whole, and the deleted line goes to stderr alone (C1) |
| `tests/claude_code_stream_periphery.rs` (`:3798`) | | unchanged: it drives the host, never a run start (C1) |
| the `reap_items` and `item_landed` rows of spec 163 (`hygiene.rs`, `tests/reset_runs_closes_landed_run_periphery.rs`) | | unchanged: `reap_project_items` reaps over the stream `reset_runs` re-reads in its place (C2) |
| every test over `has_stream_prefix`, `rename_stream_prefix`, `alias_histories` and `plan_derived_prune` (`sqlite.rs`) | | unchanged over `STREAM_PREFIXED` (C1) |
| `committed_registry_docs_are_in_sync_with_a_fresh_render` (`src/cli/mod.rs:7565`) | | passes over the re-rendered skills (C2) |
| `tests/prompt_surface_sweep.rs`'s `ALLOW_LIST` | | an entry for each qualifying line a criterion adds |

**Corners.**

- Repeated: a log holding several `RunStarted` rows for one run id keeps that id's one stream; the
  reap reads ids, never spans.
- Empty: a `RunStarted` whose run is `""` keeps nothing and deletes nothing.
- Concurrent: a `rigger run` start and `reset --runs` each reap under the step lock, so neither runs
  beside the other or beside a driver. A writer that takes no step lock, a `rigger critique` host
  recording its critics' `SpawnLaunched` (`crates/rigger-driver/src/driver/claude_code.rs:386`),
  waits behind the reap's one transaction and the reset's rewrite up to `busy_timeout` (5 s,
  `crates/rigger-store-sqlite/src/sqlite.rs:21`); a launch that waits longer fails, as it would
  behind any long write, and the operator reruns the critique.
- The dash at a `--fresh` start: a dash still holding the previous run as current while the start
  deletes that run's turns reads a short or empty page as the end, and reseeds at its next read of
  the run (spec 180's run change).
- Run begun after the reset's first read and ended before its probe: the re-read after the close
  names it current, so its turns are kept.
- Live: a reset beside any live writer deletes nothing; the next start or reset with none does.
- Failure: a delete that fails rolls back whole; at a run start the run goes on and the next start
  retries, at a reset the prune goes on and a rerun retries.
- Existing data: a `progress.db` holding many earlier runs' turns (written between spec 99 and this
  spec) loses them at the first start; the next reset returns their pages to disk, holding the file
  in memory through `reclaim_space`'s copy.
- Another project sharing `progress.db`: its prefix differs, so its turns, current or not, stay.
- Legacy identity: turns recorded under a project's legacy basename identity before `rigger setup`
  minted its id keep that prefix (spec 99: no migration moves a turn), and the reap keys on the
  minted one, so they stay; they are bounded by the runs recorded before the mint, and no reader
  reads them.
- Two selections: the sqlite log and a server-backed log of one project share one `progress.db`
  (`open_progress_backend`) and one `turns/` prefix, and each trigger keeps the run its own log
  names; the turns belong to the project whatever its log, so a run resumed under the other
  selection shows no earlier turns.

## Landing order

After spec 99 as redrafted, spec 180 and specs 163 to 166: spec 99's commit on `main` is the
precondition, since the spec 99 there records no `turns/<run>` stream, and the reset opens
`progress.db` through spec 180's `open_existing_progress_db`. C1, then C2: C2's reset calls C1's
`reap_earlier_turns` and `turn_reap_line`.

## Before launch (operator)

1. Commit the spec 99 redraft on `main`.
2. Commit spec 180 on `main`.
3. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
