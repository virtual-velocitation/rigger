# 148 - rigger watch names a relaunched driver that ended

## Goal

A relaunched driver, one that `revive` started for a run whose driver died, writes its output to
`.rigger/driver.out`. It can end before its run does and leave no record in the step lock, in
three ways:

- **Before it keeps its record.** The relaunched `rigger run` takes the step lock, then refuses
  before `KeptRecord::keep` (`src/cli/run.rs:1137`). Definition drift at `enforce_definition_pin`
  is one such refusal; the adoption, critique and base refusals and a store error are others. The
  unkept record's drop writes `""` over it (`KeptRecord::drop`, `src/cli/relaunch.rs:369`).
- **After it keeps its record.** An interrupt, a panic or an error outside the drive's hold path
  ends it, and the record is emptied the same way.
- **By returning.** The drive returns with its run not done, stopped for a person (an escalated
  unit, a manual review, a spec defect, a failed deferred gate), and the record is emptied the
  same way.

In each case what the driver said is in `driver.out`. `rigger status` prints a line naming that
file (`stopped_relaunch_line`, `relaunch.rs:731`). `rigger watch` raises nothing for this until
the store has been quiet an hour.

Its dead-driver signal reads a dead driver from two things only (`detect`,
`crates/rigger-domain/src/watch.rs:602`):

- a record left in a free lock;
- a store quiet an hour with every heartbeat stale.

The relaunched driver also served the dash, so the one line `watch` does print is `dash liveness`.
That line sends the reader to restore the dash, not the run.

This spec makes `watch` raise its existing dead-driver line for this state, with the bytes `status`
prints, read inside the one take of the step lock `watch` already makes.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The stopped line (`stopped_relaunch_line`) | `src/cli/relaunch.rs:731` | Its first test becomes `relaunched_driver_output(rigger_dir) -> Option<PathBuf>`: the output file, while it holds something. `stopped_relaunch_line` keeps today's order: the `done` gate, then that test, then its `try_take`, then the starting test inside the take. It prints `watch::stopped_relaunch(&path)`. So `status` still takes the lock only when the file holds something, and its signature and bytes do not change. |
| The starting test (`a_relaunch_is_starting`) | `relaunch.rs:188` | Unchanged, and still read only inside `status`'s take. `watch` needs no starting test: its branch is reached only with an empty record, and a starting relaunch is a stamped record. |
| Watch's one take of the step lock | `watch_poll_over`, `src/cli/mod.rs:3657-3662` | The guard is read by reference: once for the record, as today, and once for `relaunched_driver_output(&loc.dir)` while the guard is held. Then it drops. This adds no take site. |
| `WatchInputs` | `watch.rs:355` | Gains `relaunched_driver_output: Option<&'a Path>`. |
| Signal 2's dead predicate | `watch.rs:602-611` | Gains one branch, between `DRIVER_RECORD_LEFT` and the quiet-hour line. It keeps the same `!run.done()` gate, the same unprobed-hold replacement, `Signal::DeadDriver`, subject `run`, and the response `rigger-resume-a-run`. |
| `DRIVER_RECORD_LEFT` | `watch.rs:137` | Unchanged. Its branch stays first. |
| The stopped line's text | `relaunch.rs:741-744` | Moves, byte for byte, to `pub fn stopped_relaunch(output: &Path) -> String` in `watch.rs`. `status` and `watch` both print it. |
| Prompt-surface sweep (`ALLOW_LIST`) | `tests/prompt_surface_sweep.rs:264-281` | The `watch.rs` row gains the prefix `relaunched driver: ended before its run did; what it said is`. |
| Resume skill source | `crates/rigger-domain/src/docs.rs:1068-1076` | One sentence changes. `rigger docs` renders it into `skills/rigger-resume-a-run/SKILL.md`. |

**MECHANISMS CONSIDERED AND NOT USED.**

- **A second take of the step lock in `watch`, or calling `stopped_relaunch_line` whole from it.**
  That takes the lock twice per poll and widens the window in which a poll's take collides with a
  driver's. The fact is read inside the take `watch` already makes.
- **A heartbeat or beat-age test.** A driver that refused before keeping its record never beat.
  The quiet hour is the slow path that already exists.
- **A new signal or a new line.** The state is a dead driver. `Signal::DeadDriver` and its response
  already name the skill that handles one.
- **Suppressing `dash liveness` while the dead-driver line fires.** The dash is down, so that line
  is true. The skill says which comes first.
- **A record or event written when a relaunched driver ends.** `driver.out` already holds the fact.
- **Changing the statusline, `status --line` or `--json`.** That is a separate question; see Notes.

**THE BRANCH, decided here.**

- **Order.**
  1. A record left in a free lock gives `DRIVER_RECORD_LEFT`.
  2. Otherwise, a free lock with `relaunched_driver_output` `Some(path)` gives
     `stopped_relaunch(path)`.
  3. Otherwise, the quiet-hour conjunction gives its line.
  4. Otherwise, nothing.

  A poll raises at most one `DeadDriver` anomaly.
- **The gate is the one `status`'s line has: the run is not done.** The branch reads no other
  state of the run. A driver that returns with its run stopped for a person (an escalated unit, a
  manual review, a spec defect, a failed deferred gate) also empties its record (`run_cli`'s drive
  loop breaks on `Ok`, `src/cli/run.rs:1235-1278`), and the line is true there: no driver runs,
  the run is not done, and the file holds what the driver said. A filter on those stops would also
  silence a driver that crashed while other units were still pending beside an escalated one,
  since the conductor drives every unit it can before it returns.
- **The domain requires `step_lock_free` for the new branch.** The caller passes `Some` only from
  inside a take that succeeded. The domain's own check keeps the predicate true on its own terms.
- **An unprobed hold** replaces the branch with the held signal, as it does today. A done run
  raises nothing.
- **The line** is `heartbeat staleness: run - relaunched driver: ended before its run did; what it
  said is in <path> (respond: rigger-resume-a-run)`. `<path>` is
  `loc.dir.join(DRIVER_OUTPUT_FILE)` as displayed, the same path `status` prints.

**THE SKILL SENTENCE, decided here.**

- **What it replaces:** "`rigger watch` relaunches nothing: it names the dead driver and `rigger
  status` as what brings it back".
- **What it says instead**, these bytes: "`rigger watch` relaunches nothing: for a driver that
  left its record it names `rigger status` as what brings it back, and for a relaunched driver
  that ended before its run did it names the file holding what that driver said, which nothing
  relaunches by itself: read that file whole and act on what it names (a refusal names its own
  remedy, as definition drift names `--rebase-definition`; a stop the run made for a person, an
  escalated unit, a spec defect, a manual review or a failed deferred gate, is answered first),
  then relaunch the same driver on the same spec by hand, without `--fresh`; a `dash liveness`
  line beside it ends when the driver returns, since the driver serves the dash".
- The rest of the paragraph keeps its bytes.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, signal, record, cache or step-lock take site.
- OS-agnostic. The output file is read through the standard metadata call `stopped_relaunch_line`
  already makes. No behaviour is specific to one OS or one language.
- Bytes and reapers: rigger writes no new byte. `driver.out` keeps its reapers:
  - each relaunch overwrites it;
  - a driver started by hand removes it;
  - `rigger reset --runs` reaps it.
- These keep their bytes:
  - `status`'s stopped line;
  - `DRIVER_RECORD_LEFT`;
  - the quiet-hour line;
  - `revive`'s lines;
  - `status --line`, `status --json` and `prime`.
- Line numbers are read at c16a3613d; a unit finds code by its name.

## Done when

- [ ] A RELAUNCHED DRIVER'S END IS A DEAD DRIVER: the table test
  `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once` in `watch.rs` gains an
  `output` column, and its rows assert the whole set of `DeadDriver` and held anomalies `detect`
  raises. Rows: a free lock, no record and output `Some`, exactly one `DeadDriver` whose detail is
  `stopped_relaunch(path)`, where today's predicate raises nothing; a free lock, no record and no
  output, nothing, where a predicate that read every free, empty lock as dead raises; a free lock,
  a record left and output `Some`, `DRIVER_RECORD_LEFT` alone, one anomaly; the lock held, no
  record and output `Some`, nothing; a free lock, no record, output `Some` and an operator hold,
  the held signal and no `DeadDriver`; a free lock, no record, output `Some`, the store quiet an
  hour and every heartbeat past 30 m, the stopped line and not the quiet-hour line; a free lock,
  no record, output `Some`, one unit escalated and one pending, exactly one `DeadDriver`, the
  stopped line, where a branch that filtered on the log's stops raises none. The done-run assert
  after the table passes output `Some` and still raises nothing. One more row pins
  `stopped_relaunch(Path::new("/p/.rigger/driver.out"))` to the literal `relaunched driver: ended
  before its run did; what it said is in /p/.rigger/driver.out`. This criterion OWNS
  `relaunched_driver_output` on `WatchInputs`, the branch, `stopped_relaunch`, Signal 2's comment
  in `detect` (`watch.rs:587-592`), which gains the new branch, the `relaunched_driver_output:
  None` line in the other thirteen `WatchInputs` literals of `watch.rs`'s tests, the sweep prefix
  row, and the test's new rows. The reading of the fact in the CLI is criterion WATCH READS THE
  OUTPUT INSIDE ITS ONE TAKE's, NOT this one's.
- [ ] WATCH READS THE OUTPUT INSIDE ITS ONE TAKE: a table-driven periphery test in `tests/cli.rs`,
  `watch_names_a_relaunched_driver_that_ended_with_the_line_status_prints`, starts each row from
  `a_project_whose_driver_died` and runs `invoke_over_record` with an empty record. Rows: with
  `driver.out` holding a line, the whole line holding `STOPPED_RELAUNCH` is taken from `rigger
  status`'s stdout, and `rigger watch --once`'s stdout and stderr together hold `heartbeat
  staleness: run - `, then that same line, then ` (respond: rigger-resume-a-run)`, while `watch`
  recorded no relaunch and left the record empty; with `driver.out` empty, `watch` prints no
  `heartbeat staleness` line, since the fixture's run is minutes old so the quiet hour cannot
  fire, and a predicate that keyed on a free, empty lock prints here; with `driver.out` holding a
  line and the test holding the lock (`hold_step_lock`), no `heartbeat staleness` line and no
  `STOPPED_RELAUNCH`. `a_relaunch_inside_its_grace_reads_as_a_live_driver` passes unchanged: it
  pins `status`'s starting test, which stays inside `status`'s take, and `watch` has none to pin,
  since a starting relaunch is a stamped record and the record branch comes first. This criterion
  OWNS `relaunched_driver_output(rigger_dir)` in `relaunch.rs`, `stopped_relaunch_line` calling it
  and `watch::stopped_relaunch`, `watch_poll_over`'s read of the fact inside its take with its
  comment, and the test. The branch is criterion A RELAUNCHED DRIVER'S END IS A DEAD DRIVER's, NOT
  this one's.
- [ ] THE RESUME SKILL NAMES THE LINE: the `docs.rs` paragraph carries the sentence THE SKILL
  SENTENCE gives, `skills/rigger-resume-a-run/SKILL.md` is its render from this tree's binary
  (`rigger docs`), and `rigger validate`'s docs freshness check passes. A table test in `docs.rs`'s
  tests, `the_resume_skill_says_what_watch_names_of_a_dead_driver`, reads the whitespace-normalized
  render, and its rows pair a text with whether the render holds it: `relaunched driver that ended
  before its run did`, held; `read that file whole and act on what it names`, held; `a refusal
  names its own remedy`, held; `a stop the run made for a person`, held; `without \`--fresh\``,
  held; `it names the dead driver and \`rigger status\` as what brings it back`, NOT held, so a
  render that kept the old clause and appended the new one fails the last row. The test reads the
  render through the closure in
  `the_skills_route_a_run_stopped_on_a_spec_defect_through_critique_then_relaunch`
  (`docs.rs:2275`), lifted to one test helper that both tests call, so the read is spelled once.
  This criterion OWNS the sentence, the render, the lift and the test. The signal is the first two
  criteria's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: an empty or missing `driver.out` raises nothing. A driver started by hand removes
  that file when it keeps its record, so an interrupted hand-started driver raises nothing here.
  Its operator saw the interrupt, and the quiet hour reports it later.
- **Concurrent**: the fact is read only while `watch` holds the step lock, so a driver that holds
  it is never read as ended. A relaunch inside its grace is a stamped record, so `watch` gives
  `DRIVER_RECORD_LEFT` there and never this line. This rests on `driver_record_left` reading a
  starting record as left, as it does today; a later change that reads it otherwise keeps this
  branch off a starting relaunch.
- **Crash-resume**: a later relaunch overwrites `driver.out`, and the lock it holds silences the
  line. A run that is done raises nothing. A hand relaunch removes the file.
- **Repeated**: each poll reads the file again. Nothing is persisted.
- **A driver that returns with its run not done** raises the line, as `status` prints its own
  there; THE BRANCH says why. A stop's own line, an escalated unit's for one, still prints beside
  it.
- **Both lines**: a record left with output standing gives `DRIVER_RECORD_LEFT` alone. Which
  remedy that line names is out of scope.

**OUT of scope:**

- The statusline word over a driverless run (`status` and `status --line` read `working`).
- `revive`'s unstarted-relaunch wording, and `DRIVER_RECORD_LEFT`'s remedy for a record `revive`
  will not relaunch.
- Where `prime`'s relaunch lines go.
- The take's own patience.
- A failed launch call, which leaves `driver.out` empty.

**Not pins, checked at c16a3613d:**

- `stopped_relaunch_line` has one caller, `cmd_status` (`src/cli/observe.rs:401`).
- `driver_record_left` is built only in `watch_poll_over` and in `watch.rs`'s tests.
- `WatchInputs` is built at `src/cli/mod.rs:3826` and in fourteen test literals in `watch.rs`,
  one of which is `empty_inputs`.
- `.claude/skills/` is untracked; `rigger setup` installs it.
- The watch skill's signal 2 sentence ("the driver quit, crashed, or the machine slept",
  `docs.rs:1267-1269`) stays true: a driver that returned quit. `USAGE_TEXT`'s watch entry and the handbook state no
  dead-driver condition. `WatchInputs::driver_record_left`'s doc is unchanged.
- The drift refusal (`enforce_definition_pin`, `src/cli/run.rs:191-195`) names its own remedy,
  `--rebase-definition` or restoring the definition.

## Landing order

1. A RELAUNCHED DRIVER'S END IS A DEAD DRIVER. It declares the field, the branch and
   `stopped_relaunch`.
2. WATCH READS THE OUTPUT INSIDE ITS ONE TAKE. It fills the field.
3. THE RESUME SKILL NAMES THE LINE, beside 2. It touches only `docs.rs` and the render.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here, so `.claude/skills/`
   carries the new sentence.
