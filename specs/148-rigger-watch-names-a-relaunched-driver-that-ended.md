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
  unit, a manual review, a plan-critique spec defect, a failed deferred gate), and the record is
  emptied the same way.

In each case what the driver said is in `driver.out`. `rigger status` prints a line naming that
file (`stopped_relaunch_line`, `relaunch.rs:731`). `rigger watch` raises nothing for this until
the store has been quiet an hour.

Its dead-driver signal reads a dead driver from two things only (`detect`,
`crates/rigger-domain/src/watch.rs:602`): a record left in a free lock, and a store quiet an hour
with every heartbeat stale.

No live driver serves the dash, so the one line `watch` does print is `dash liveness`. That line
sends the reader to restore the dash, not the run.

This spec makes `watch` raise its existing dead-driver line for this state, with the bytes `status`
prints, read inside the one take of the step lock `watch` already makes.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The stopped line (`stopped_relaunch_line`) | `src/cli/relaunch.rs:731` | Its first test becomes `relaunched_driver_output(rigger_dir) -> Option<PathBuf>`: the output file, while it holds something. `stopped_relaunch_line` keeps today's order: the `done` gate, then that test, then its `try_take`, then the starting test inside the take. It prints `watch::stopped_relaunch(&path)`. So `status` still takes the lock only when the file holds something, and its signature and bytes do not change. `keep`'s doc (`relaunch.rs:319-320`) names `rigger status` and `rigger watch` as what a hand driver's removal of the file silences. |
| The starting test (`a_relaunch_is_starting`) | `relaunch.rs:188` | Unchanged, and still read only inside `status`'s take. `watch` needs no starting test: its branch is reached only with an empty record, and a starting relaunch is a stamped record. |
| Watch's one take of the step lock | `watch_poll_over`, `src/cli/mod.rs:3657-3662` | The guard is read by reference: once for the record, as today, and once for `relaunched_driver_output(&loc.dir)` while the guard is held. Then it drops. This adds no take site. Unit 1 sets `relaunched_driver_output: None` in this function's `WatchInputs` literal (`mod.rs:3826`), and unit 2 replaces that `None` with the read. The `watch.rs` module doc's list of what the composition root reads (`watch.rs:17-22`) gains the output file. |
| `WatchInputs` | `watch.rs:355` | Gains `relaunched_driver_output: Option<&'a Path>`. |
| Signal 2's dead predicate | `watch.rs:602-611` | Gains one branch, between `DRIVER_RECORD_LEFT` and the quiet-hour line. It keeps the same `!run.done()` gate, the same unprobed-hold replacement, `Signal::DeadDriver`, subject `run`, and the response `rigger-resume-a-run`. |
| `DRIVER_RECORD_LEFT` | `watch.rs:137` | Unchanged. Its branch stays first. |
| Streaming dedup (`Dedup::step`) | `watch.rs:772-784` | Code unchanged: it keys on signal and subject and prints an anomaly whose magnitude differs from the one its key held on the previous poll. THE BRANCH gives the new line its own magnitude. |
| The stopped line's text | `relaunch.rs:741-744` | Moves, byte for byte, to `pub fn stopped_relaunch(output: &Path) -> String` in `watch.rs`, which criterion 1 alone owns. Unit 2 deletes the `format!` here when `stopped_relaunch_line` starts calling it. `status` and `watch` both print it. |
| Prompt-surface sweep (`ALLOW_LIST`) | `tests/prompt_surface_sweep.rs:264-281` | The `watch.rs` row gains the prefix `relaunched driver: ended before its run did; what it said is`. |
| Resume skill source | `crates/rigger-domain/src/docs.rs:1068-1076` | Two spans change, as THE SKILL SENTENCE gives. `rigger docs` renders them into `skills/rigger-resume-a-run/SKILL.md`. |

**MECHANISMS CONSIDERED AND NOT USED.**

- **A second take of the step lock in `watch`, or calling `stopped_relaunch_line` whole from it.**
  That takes the lock twice per poll and widens the window in which a poll's take collides with a
  driver's. The fact is read inside the take `watch` already makes.
- **A heartbeat or beat-age test.** A driver that refused before keeping its record never beat.
  The quiet hour is the slow path that already exists.
- **A new signal or a new line.** The state is a dead driver. `Signal::DeadDriver` and its response
  already name the skill that handles one.
- **Suppressing `dash liveness` while the dead-driver line fires.** No live driver serves the dash,
  and a relaunch refused before keep never started one (`start_run_dashboard`, `run.rs:1197`, runs
  after keep at `:1137`), so that line is true. The skill says which comes first.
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
  manual review, a plan-critique spec defect, a failed deferred gate) also empties its record
  (`run_cli`'s drive loop breaks on `Ok`, `src/cli/run.rs:1235-1278`), and the line is true there:
  no driver runs, the run is not done, and the file holds what the driver said. A filter on those
  stops would also silence a driver that crashed while other units were still pending beside an
  escalated one, since the conductor drives every unit it can before it returns.
- **The domain requires `step_lock_free` for the new branch.** The caller passes `Some` only from
  inside a take that succeeded. The domain's own check keeps the predicate true on its own terms.
- **An unprobed hold** replaces the branch with the held signal, as it does today. A done run
  raises nothing.
- **The line** is `heartbeat staleness: run - relaunched driver: ended before its run did; what it
  said is in <path> (respond: rigger-resume-a-run)`. `<path>` is
  `loc.dir.join(DRIVER_OUTPUT_FILE)` as displayed, the same path `status` prints.
- **Magnitude.** The stopped line's anomaly carries magnitude 1; `DRIVER_RECORD_LEFT` and the
  quiet-hour line keep 0. `Dedup::step` prints an anomaly whose magnitude changed, so streaming
  `watch` prints a switch between the stopped line and either other line, both ways. Nothing else
  reads a `DeadDriver` magnitude: `Anomaly::line` prints none, and no test asserts it.

**THE SKILL SENTENCE, decided here.**

- **What it replaces:** "`rigger watch` relaunches nothing: it names the dead driver and `rigger
  status` as what brings it back, and it reports", and in the parenthetical before it, "which
  `rigger status` names while it holds".
- **What it says instead**, these bytes: "`rigger watch` relaunches nothing: for a driver that
  left its record it names `rigger status` as what brings it back, for a store quiet an hour it
  names the dead driver, and for a relaunched driver that ended before its run did it names the
  file holding what that driver said, which nothing relaunches by itself: read that file whole and
  act on what it names (a refusal names its own remedy, as definition drift names
  `--rebase-definition`; a stop the run made for a person, an escalated unit, a manual review or
  a failed deferred gate, is answered first, and a spec defect as the paragraph on spec defects
  says), then relaunch the driver as the next paragraph says, without `--fresh`, and a `dash
  liveness` line beside it ends once a live driver serves the dash again. `rigger watch` also
  reports", and in the parenthetical, "which `rigger status` and `rigger watch` name while it
  holds".
- The rest of the paragraph keeps its bytes.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, signal, record, cache or step-lock take site.
- OS-agnostic. The output file is read through the standard metadata call `stopped_relaunch_line`
  already makes. No behaviour is specific to one OS or one language.
- Bytes and reapers: rigger writes no new byte. `driver.out` keeps its reapers: each relaunch
  overwrites it, a driver started by hand removes it, and `rigger reset --runs` reaps it.
- These keep their bytes: `status`'s stopped line, `DRIVER_RECORD_LEFT`, the quiet-hour line,
  `revive`'s lines, `status --line`, `status --json` and `prime`.
- Line numbers are read at c16a3613d; a unit finds code by its name.

## Done when

- [ ] A RELAUNCHED DRIVER'S END IS A DEAD DRIVER: the table test
  `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once` in `watch.rs` gains an
  `output` column, and its rows assert the whole set of `DeadDriver` and held anomalies `detect`
  raises, as whole `Anomaly` values, magnitude included (a held anomaly's is its `RunHeld` count).
  Rows: a free lock, no record and output `Some`, exactly one `DeadDriver` of magnitude 1 whose
  detail is `stopped_relaunch(path)`, where today's predicate raises nothing; a free lock, no
  record and no output, nothing, where a predicate that read every free, empty lock as dead
  raises; a free lock, a record left and output `Some`, `DRIVER_RECORD_LEFT` alone at magnitude 0,
  one anomaly; the lock held, no record and output `Some`, nothing; a free lock, no record, output
  `Some` and an operator hold, the held signal and no `DeadDriver`; a free lock, no record, output
  `Some`, the store quiet an hour and every heartbeat past 30 m, the stopped line and not the
  quiet-hour line; a free lock, no record, output `Some`, one unit escalated and one pending,
  exactly one `DeadDriver`, the stopped line, where a branch that filtered on the log's stops
  raises none; a free lock, no record, no output and the store quiet an hour, the quiet-hour line
  at magnitude 0. The done-run assert after the table passes output `Some` and still raises
  nothing. One more row pins `stopped_relaunch(Path::new("/p/.rigger/driver.out"))` to the
  literal `relaunched driver: ended before its run did; what it said is in /p/.rigger/driver.out`.
  A table test of steps among `watch.rs`'s dedup tests,
  `dedup_prints_each_dead_driver_line_the_first_poll_it_appears`, feeds one `Dedup` what `detect`
  raises at each step, never a hand-built `Anomaly`, so the magnitudes are the branch's own: a free
  lock with a record left, `DRIVER_RECORD_LEFT` printed; no record and output `Some`, the stopped
  line printed, which magnitude 0 would suppress; the same again, nothing printed; no record, no
  output, the store quiet an hour and every heartbeat past 30 m, the quiet-hour line printed, which
  a `Dedup` that printed only on an increase would suppress. This criterion OWNS
  `relaunched_driver_output` on `WatchInputs` with its `None` in `watch_poll_over`'s literal and in
  every full-field `WatchInputs` literal of `watch.rs`'s tests, `empty_inputs` included (a
  `..empty_inputs` literal inherits it), the branch with its magnitude, `stopped_relaunch`, Signal
  2's comment in `detect` (`watch.rs:587-592`), which gains the new branch, the `Anomaly` and
  `Dedup::step` docs, which say a changed magnitude prints again and one signal's lines may carry
  different magnitudes, the sweep prefix row, the table's new rows and the dedup test. The reading
  of the fact in the CLI is criterion WATCH READS THE OUTPUT INSIDE ITS ONE TAKE's, NOT this one's.
- [ ] WATCH READS THE OUTPUT INSIDE ITS ONE TAKE: a table-driven periphery test in `tests/cli.rs`,
  `watch_names_a_relaunched_driver_that_ended_with_the_line_status_prints`, starts each row from
  `a_project_whose_driver_died` and runs `invoke_over_record` with an empty record. Rows: with
  `driver.out` holding a line, the whole line holding `STOPPED_RELAUNCH` is taken from `rigger
  status`'s stdout, and `rigger watch --once`'s stdout and stderr together hold `heartbeat
  staleness: run - `, then that same line, then ` (respond: rigger-resume-a-run)`; with
  `driver.out` empty, `watch` prints no `heartbeat staleness` line, since the fixture's run is
  minutes old so the quiet hour cannot fire, and a predicate that keyed on a free, empty lock
  prints here; with `driver.out` holding a line and the test holding the lock (`hold_step_lock`),
  no `heartbeat staleness` line and no `STOPPED_RELAUNCH`. The rows pin the printed lines only;
  streaming dedup is criterion 1's. `a_relaunch_inside_its_grace_reads_as_a_live_driver` passes
  unchanged: it pins `status`'s starting test, and `watch` has none (the Concurrent corner says
  why). This criterion OWNS `relaunched_driver_output(rigger_dir)` in `relaunch.rs`,
  `stopped_relaunch_line` calling it and calling `watch::stopped_relaunch` in place of its
  `format!`, `keep`'s doc, `watch_poll_over`'s read of the fact inside its take, which replaces
  unit 1's `None`, with its comment, the `watch.rs` module doc's list of reads, and the test. The
  branch is criterion A RELAUNCHED DRIVER'S END IS A DEAD DRIVER's, NOT this one's.
- [ ] THE RESUME SKILL NAMES THE LINE: the `docs.rs` paragraph carries the two spans THE SKILL
  SENTENCE gives, `skills/rigger-resume-a-run/SKILL.md` is its render from this tree's binary
  (`rigger docs`), and `rigger validate`'s docs freshness check passes. A table test in `docs.rs`'s
  tests, `the_resume_skill_says_what_watch_names_of_a_dead_driver`, reads the whitespace-normalized
  render, and its rows pair a text with whether the render holds it: `relaunched driver that ended
  before its run did`, held; `read that file whole and act on what it names`, held; `a refusal
  names its own remedy`, held; `a spec defect as the paragraph on spec defects says`, held;
  `relaunch the driver as the next paragraph says, without \`--fresh\``, held; `which \`rigger
  status\` and \`rigger watch\` name`, held; `it names the dead driver and \`rigger status\` as
  what brings it back`, NOT held, so a render that kept the old clause and appended the new one
  fails the last row. The test reads the render through `normalize_ws(&skill_body(name, &ctx))`,
  and the closure at `docs.rs:2276-2279` is replaced by the same call, so the read is spelled once.
  This criterion OWNS the two spans, the render, the closure's replacement and the test. The
  signal is the first two criteria's, NOT this one's.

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
- **Windows**: a driver frees the lock before its last line reaches `driver.out`, so a poll
  between the two can find the file still empty and raise nothing; a run whose last unit lands
  between `watch`'s read of the run and its take can raise the line over a done run. Each lasts
  one poll, and `status` agrees.
- **Crash-resume**: a later relaunch overwrites `driver.out`, and the lock it holds silences the
  line. A run that is done raises nothing. A hand relaunch removes the file at `keep`; one refused
  before `keep` leaves the earlier file, which both surfaces keep naming, since its refusal went
  to its operator's terminal.
- **Repeated**: each poll reads the file again. Streaming `watch`'s `Dedup` prints the stopped line
  the first poll it appears, even right after another `DeadDriver` line, and does not repeat an
  unchanged stopped line in the same process; `--once` prints it every time.
- **A driver that returns with its run not done** raises the line, as `status` prints its own
  there; THE BRANCH says why. A stop's own line, an escalated unit's for one, still prints beside
  it. A coverage-gap halt leaves `done()` true, so neither surface raises the line.
- **A log that will not project**: `detect` reads it as a run not done (`unwrap_or_default`) while
  `status` errors, so `watch` prints the line there, as it does signal 2's other two lines.
- **Both lines**: a record left with output standing gives `DRIVER_RECORD_LEFT` alone. Which
  remedy that line names is out of scope.

**OUT of scope:**

- The statusline word over a driverless run (`status` and `status --line` read `working`).
- `revive`'s unstarted-relaunch wording, and `DRIVER_RECORD_LEFT`'s remedy for a record `revive`
  will not relaunch.
- Where `prime`'s relaunch lines go.
- The take's own patience.
- A failed launch call, which leaves `driver.out` empty.
- The watch skill's signal 2 sentence (`docs.rs:1267-1269`) names an in-flight agent whose worker
  is gone, which neither `DRIVER_RECORD_LEFT` nor this line needs.

**Not pins, checked at c16a3613d:**

- `stopped_relaunch_line` has one caller, `cmd_status` (`src/cli/observe.rs:401`).
- `driver_record_left` is built only in `watch_poll_over` and in `watch.rs`'s tests.
- `WatchInputs` is built at `src/cli/mod.rs:3826` and in `watch.rs`'s tests, by full-field
  literals, `empty_inputs` among them, and by `..empty_inputs` literals.
- `.claude/skills/` is untracked; `rigger setup` installs it.
- `USAGE_TEXT`'s watch entry and the handbook state no dead-driver condition.
  `WatchInputs::driver_record_left`'s doc is unchanged.
- The drift refusal (`enforce_definition_pin`, `src/cli/run.rs:191-195`) names its own remedy,
  `--rebase-definition` or restoring the definition.

## Landing order

1. A RELAUNCHED DRIVER'S END IS A DEAD DRIVER. It declares the field, `None` at the CLI's
   literal, the branch and `stopped_relaunch`.
2. WATCH READS THE OUTPUT INSIDE ITS ONE TAKE. It fills the field.
3. THE RESUME SKILL NAMES THE LINE, after 2, since its sentence holds only once `watch` reads the
   file. It touches only `docs.rs` and the render.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here, so `.claude/skills/`
   carries the new sentence.
