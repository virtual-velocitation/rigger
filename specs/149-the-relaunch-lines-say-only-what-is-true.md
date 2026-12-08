# 149 - the relaunch lines say only what is true

## Goal

Two lines that name a dead driver's relaunch state more than the code that prints them knows.

- **The unrecorded-relaunch line.** `revive` (`src/cli/relaunch.rs:590`) stamps `relaunched_at`
  into the step lock's record before it launches (`relaunch.rs:676-681`). A relaunched driver that
  takes the lock (`KeptRecord::hold`, `src/cli/run.rs:1008`) and keeps its record
  (`KeptRecord::keep`, `run.rs:1137`) writes its own record over the stamp, and one that ends short
  of a death empties it (`KeptRecord::drop`, `relaunch.rs:369`). A check that finds the stamp older
  than `GRACE` (`relaunch.rs:57`) in a free lock prints (`relaunch.rs:628-634`): "rigger: the
  relaunch of run <run> made <N>s ago never started a driver, so rigger left the run stopped;
  relaunch it by hand: <command>". The check knows only that no driver has recorded itself in the
  lock since the stamp and none holds it now. "Never started a driver" is false for a relaunched
  driver that refused before its take (the root check, the config lint, the host version, the spec
  read, the store resolution or a busy lock), whose refusal is in `driver.out`, and for one killed
  between its take and `keep`, where no drop runs. "Left the run stopped" is false for one still
  before its take, which takes the lock after the check and drives on. The past-grace row of
  `a_relaunch_inside_its_grace_reads_as_a_live_driver` (`tests/cli.rs:17191`) prints, from one
  `rigger status`, "never started a driver" on stderr and, on stdout, the line naming the file
  holding what that driver said.
- **The record-left line.** `rigger watch` prints `DRIVER_RECORD_LEFT`
  (`crates/rigger-domain/src/watch.rs:139-140`) for any non-empty contents of a free step lock
  (`watch_poll_over`, `src/cli/mod.rs:3665-3668`): "its driver died and left its record in the
  step lock; `rigger status` relaunches it". In seven of the eight cases THE RECORD-LEFT LINE
  tabulates, `rigger status` relaunches nothing, and for a record of another project or one that
  does not parse, "its driver died" is not known either.

This spec changes the bytes of each line to what its code knows, with every surface that pins the
old words. No predicate, branch or order changes.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| `revive`'s stamp branch | `relaunch.rs:623-635` | Its `format!` prints THE UNRECORDED LINE. Its starting test, its clear and its return are unchanged. |
| `revive`'s output path | `let output = dir.join(DRIVER_OUTPUT_FILE)`, `relaunch.rs:675` | The binding moves above the stamp branch, so the stamp branch and the relaunched line name one binding. It is a path, not a read. |
| `GRACE` | `relaunch.rs:56-57` | Value unchanged. Its doc becomes: "How long a relaunch is given to take the step lock: past it, a check that finds the relaunch's stamp in a free lock relaunches nothing and says so." |
| `DRIVER_RECORD_LEFT` | `watch.rs:137-140` | Its bytes become THE RECORD-LEFT LINE. Its doc becomes: "What `rigger watch` says of a record left in a step lock no driver holds: `watch` relaunches nothing, so it names the invocation that decides whether to." Its branch, first in signal 2 (`detect`, `watch.rs:622-623`), and its magnitude 0 are unchanged. |
| `driver_record_left` | built at `mod.rs:3665-3668`; field doc `watch.rs:379-380` | The predicate is unchanged: any non-empty contents, a starting relaunch's stamp included. The field doc's "which `rigger status` relaunches (or `rigger release`, under a hold no probe ends)" becomes "which `rigger status` from the main checkout decides whether to relaunch, a hold no probe ends being reported in its place". |
| The response | `(respond: rigger-resume-a-run)`, every `DeadDriver` line | Unchanged. It already points at the skill, so the line adds no pointer. |
| Streaming dedup (`Dedup::step`) | `watch.rs` | Unchanged; see DEDUP. |
| Prompt-surface sweep (`ALLOW_LIST`) | `tests/prompt_surface_sweep.rs:264-282` | The `watch.rs` row's prefix at `:269` becomes `no driver holds the step lock, and a record is left in it; \``. `relaunch.rs` has no row. |
| Resume skill source | `crates/rigger-domain/src/docs.rs:1076-1077`, `:1092-1095` | Two spans change, as THE SKILL SENTENCES give. `rigger docs` renders them into `skills/rigger-resume-a-run/SKILL.md`. |

**MECHANISMS CONSIDERED AND NOT USED.**

- **A per-case record-left line.** `watch` could parse the record it already reads and tell a
  starting stamp or a died-again record. The credential case needs the environment of the later
  `rigger status`, the binary case a stat, the foreign case a canonicalize and the linked-worktree
  case the invoker's checkout: new reads. A line that is specific in some cases and generic in
  others is two mechanisms.
- **A stat of `driver.out` in the unrecorded line**, to say what it holds. That is a new read, and
  the stopped line (`stopped_relaunch_line`), printed by the same `rigger status` once the record
  is cleared and the file holds something, already says it.
- **A pid or a probe to tell a refused relaunch from a slow one**: a new read or record field.
- **The held check after the stamp branch.** The reorder would clear a held run's stamp at a
  check, so `rigger release`'s After check finds an empty record and relaunches nothing, while the
  manual-hold line says `rigger release` relaunches it. That is a new corner, so it is not done.
- **Reading a starting stamp as no record left.** That would route a relaunch still starting into
  the stopped branch, `stopped_relaunch`, which says the driver ended.

**THE UNRECORDED LINE, decided here.** `revive`'s stamp branch prints, on stderr as today
(`relaunch_a_dead_driver`, `relaunch.rs:549-552`): `rigger: the relaunch of run {run}, made {N}s
ago with its output directed to {out}, is past the {G} s grace (GRACE) a relaunch is given to take
the step lock, and no driver has recorded itself in that lock since or holds it now, so rigger
relaunched nothing; relaunch it by hand: {command}`. Here `{run}` is `record.run`, `{N}`
`since(at).as_secs()`, `{out}` `output.display()`, `{G}` `GRACE.as_secs()` and `{command}`
`record.by_hand()`. Each clause is true in every state that reaches the branch:

| State | "output directed to {out}" | "no driver has recorded itself since or holds it now" | "relaunched nothing" |
|---|---|---|---|
| Refused before its take | true: every launch is handed `output` (`relaunch.rs:691`) | true: no take | true: the branch returns before any launch |
| Still before its take | true | true at the check | true |
| Killed between its take and `keep` | true | true: `hold` writes nothing | true |
| A failed launch whose clear failed | true | true | true |

The line names where the output went, not what it holds, so it stays true when the file is empty
or `rigger reset --runs` has reaped it. It drops "never started a driver" and "left the run
stopped", and it does not say the record was cleared, since `lock.replace` can fail.

**THE RECORD-LEFT LINE, decided here.** `DRIVER_RECORD_LEFT` is `no driver holds the step lock,
and a record is left in it; \`rigger status\` from the main checkout decides whether to relaunch
the run`, so `watch` prints `heartbeat staleness: run - no driver holds the step lock, and a record
is left in it; \`rigger status\` from the main checkout decides whether to relaunch the run
(respond: rigger-resume-a-run)`.

| Case the free lock's contents are | What `rigger status` from the main checkout does | Old line | New line |
|---|---|---|---|
| 1. A stamp inside `GRACE` | says nothing and leaves it | false | true |
| 2. A stamp past `GRACE` | prints THE UNRECORDED LINE, relaunches nothing | false | true |
| 3. A relaunched driver dead inside `BACKOFF` | clears it, prints the died-again line | false | true |
| 4. A record of a credential the invoker lacks | keeps it, prints the credential line | false | true |
| 5. A record whose binary is gone | clears it, prints the binary line | false | true |
| 6. Another project's record, or one that does not parse | clears it, says nothing | false | true |
| 7. Any record, `rigger status` run from a linked worktree | says nothing, relaunches nothing | false | true: the line names the main checkout |
| 8. A record none of the above | relaunches the run | true | true |

The table names the outcomes the old line got wrong, not every outcome: a failed launch, a failed
stamp write, or the manual-hold line under a hold `watch` does not report is also what `rigger
status` decided, so the new line holds there too. A hold no probe ends never meets this line:
`watch` reports the hold in its place (`detect`, `watch.rs:643`). The table test's existing row
`(true, true, out, &open, now, vec![left_line.clone()])` keeps a starting relaunch on this line
and off the stopped branch, and passes unchanged.

**DEDUP, decided here.** The record-left line keeps its signal, subject, branch and magnitude 0.
One constant's bytes replace another's, so no key or magnitude changes and the switches among the
record-left line (0), the stopped line (1) and the quiet-hour line (0) print as they do now. A
streaming `watch` runs one binary, so it never sees both forms for one run. THE UNRECORDED LINE is
a check's stderr line, never a `DeadDriver` anomaly, so no dedup reads it. A `rigger status` that
clears a past-grace stamp while `driver.out` holds something moves the next poll from the
record-left line (0) to the stopped line (1), which prints: that switch exists now.

**THE SKILL SENTENCES, decided here.**

- **Span one** (`docs.rs:1076-1077`): "for a driver that left its record it names `rigger status`
  as what brings it back" becomes "for a record left in a step lock no driver holds, it names
  `rigger status` from the main checkout as what decides whether to relaunch the run".
- **Span two** (`docs.rs:1092-1095`): "A driver that dies again within ten minutes of its
  relaunch, a relaunch that never started, or one whose recorded binary no longer exists is left
  stopped, and the line names the command that relaunches it by hand." becomes "A driver that dies
  again within ten minutes of its relaunch, or one whose recorded binary no longer exists, is left
  stopped, and the line names the command that relaunches it by hand. A check that finds a
  relaunch past the grace it is given to take the step lock, with no driver recorded in that lock
  since and none holding it, relaunches nothing, and, unless a hold no probe ends stands on the
  run, its line names the file the relaunch directed its output to and the command that relaunches
  the run by hand."
- The rest of the paragraph keeps its bytes.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, signal, record field, cache, read, stat, step-lock take or
  signal sent to a process.
- OS-agnostic. `{out}` is printed through `Path::display`, as the relaunched line prints it. No
  behaviour is specific to one OS or one language.
- Bytes and reapers: rigger writes no new byte. The stamp, the clear and `driver.out` keep their
  writers and reapers.
- These keep their bytes: `revive`'s relaunched, failed-launch, manual-hold, died-again,
  credential and binary lines, `unrelaunched_release`'s line, the stopped line, the quiet-hour
  line, `status --line` and `status --json`.
- Line numbers are read at 25f7b95ed; a unit finds code by its name.

## Done when

- [ ] THE UNRECORDED RELAUNCH LINE: `revive`'s stamp branch prints THE UNRECORDED LINE's bytes,
  naming `output`, whose binding moves above the branch. In `tests/cli.rs`, `NEVER_STARTED` and its
  doc give way to `UNRECORDED`, `driver.out, is past the 30 s grace (GRACE) a relaunch is given to
  take the step lock, and no driver has recorded itself in that lock since or holds it now, so
  rigger relaunched nothing; relaunch it by hand: rigger run`, and the row of
  `an_invocation_relaunches_only_a_dead_driver_it_has_not_just_relaunched` named `a relaunch that
  never started` becomes `a relaunch past its grace that no driver recorded itself from`,
  expecting `Some(UNRECORDED)` with `Left::Cleared`. The old line fails that row, and so do a line
  that keeps "left the run stopped" (false for a relaunch still before its take), one that says
  "no driver took the step lock" (false for one killed between its take and `keep`) and one that
  omits the output path. The docs of that test (`tests/cli.rs:18179-18183`, "one that never
  started") and of `a_relaunch_inside_its_grace_reads_as_a_live_driver` (`:17186-17189`, "the
  relaunch never started") say "one past its grace that no driver recorded itself from" and "no
  driver has recorded itself in the lock since the relaunch". This criterion OWNS the `format!`,
  the binding's move, `GRACE`'s doc, `UNRECORDED` with its doc, the renamed row and the two test
  docs; the watch line is criterion THE RECORD-LEFT LINE NAMES WHAT DECIDES's and the skill
  criterion THE RESUME SKILL SAYS WHAT THE LINES SAY's, NOT this one's.
- [ ] THE RECORD-LEFT LINE NAMES WHAT DECIDES: `DRIVER_RECORD_LEFT` holds THE RECORD-LEFT LINE's
  bytes with the doc Design gives, `WatchInputs::driver_record_left`'s doc is Design's, and the
  table test `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once` gains one row,
  `(true, true, None, &open, now, vec![dead_driver("no driver holds the step lock, and a record is
  left in it; \`rigger status\` from the main checkout decides whether to relaunch the run", 0)])`,
  whose literal the old bytes fail and so does "... `rigger status` relaunches it or says why not",
  false for a relaunch still starting, where `rigger status` says nothing. The table test's doc
  says `watch` names the invocation that decides whether to relaunch the run, in place of "names
  what brings it back". The `watch.rs` row of `ALLOW_LIST` carries the new prefix Design gives.
  This criterion OWNS the constant's bytes and doc, the field doc, the table test's doc and new
  row, and the sweep prefix; the `driver_record_left` predicate, signal 2's order and the magnitude
  are unchanged and no criterion's, `revive`'s line is criterion THE UNRECORDED RELAUNCH LINE's and
  the skill criterion THE RESUME SKILL SAYS WHAT THE LINES SAY's, NOT this one's.
- [ ] THE RESUME SKILL SAYS WHAT THE LINES SAY: the `docs.rs` paragraph carries the two spans THE
  SKILL SENTENCES give, `skills/rigger-resume-a-run/SKILL.md` is its render from this tree's binary
  (`rigger docs`), and `rigger validate`'s docs freshness check passes. In
  `the_resume_skill_says_what_watch_names_of_a_dead_driver`, the row `for a driver that left its
  record it names \`rigger status\` as what brings it back` turns to NOT held, and three rows join:
  `for a record left in a step lock no driver holds, it names \`rigger status\` from the main
  checkout as what decides whether to relaunch the run`, held; `relaunches nothing, and, unless a
  hold no probe ends stands on the run, its line names the file the relaunch directed its output
  to`, held; `a relaunch that never started`, NOT held. A render that kept either old span beside
  the new one fails a NOT-held row, and one that said `rigger status` relaunches the record fails
  the first held row. The test's doc says the
  skill names `rigger status` from the main checkout as what decides, and no longer says a
  relaunch never started. This criterion OWNS the two spans, the render, the test's rows and its
  doc; the lines are criteria THE UNRECORDED RELAUNCH LINE's and THE RECORD-LEFT LINE NAMES WHAT
  DECIDES's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: an empty or missing record reaches neither line (`revive`'s first test;
  `driver_record_left` false).
- **Concurrent**: two checks over one stamp are arbitrated by `try_take`; the one that finds the
  lock busy says nothing. A hand relaunch beside a relaunch still before its take is serialized by
  the step lock: one driver takes it and the other refuses busy, its refusal on its own output. A
  relaunch slower than `GRACE` that takes the lock after the check drives on, which the line never
  denies.
- **Repeated**: a clear that fails leaves the stamp, and the next check prints the line again with
  a larger `{N}` and relaunches nothing again.
- **Revert**: neither line is persisted; a revert restores the old bytes and nothing reads them.
- **Existing data**: a stamp an earlier binary wrote has the same `relaunched_at` and reads alike.
- **Windows**: `{out}` displays with the OS's separator. `UNRECORDED` begins at `driver.out,`,
  which holds on every OS.
- **Where `rigger status` decides nothing**: an invocation inside a run (`inside_a_run`),
  `--line` and `--json` (`check_point`), a take another check holds, and a `RELAUNCH_ENV` knob
  naming no launcher. The record-left line names plain `rigger status` from the main checkout,
  which is the invocation that checks.

**OUT of scope:**

- What `rigger status` and `status --line` say over a run with no driver: they read the log only
  and print `working`.
- Where `prime`'s relaunch lines go: stderr only.
- A failed launch, said once and then forgotten.
- The step lock take's retry, which spec 147 owns.
- `unrelaunched_release`'s line (`relaunch.rs:719-723`, pinned at `tests/cli.rs:18016`): its
  "`rigger status` or `rigger release` from the main checkout relaunches it" is false in some cases.
- The held check's place in `revive`: the manual-hold line says `rigger release` relaunches a held
  run whose stamp is past grace, where the release prints THE UNRECORDED LINE. MECHANISMS
  CONSIDERED AND NOT USED says why it stays.
- The stopped line, printed beside this spec's line by one `rigger status` past grace, saying
  "ended" of a relaunch slower than `GRACE` that is still alive.
- `DriverRecord::starting`'s doc ("its driver is live"), `relaunch_a_dead_driver`'s doc, and
  `DRIVER_STOP_RULE` (`docs.rs:918-927`) with its copies in the handbook and the other skills,
  which state the general rule that the next `rigger status` brings a dead driver back.
- A slow relaunch whose stamp a check cleared reads at `keep` as started by hand and removes
  `driver.out`.

**Not pins, checked at 25f7b95ed:**

- `relaunch.rs` has no `ALLOW_LIST` row. `DRIVER_RECORD_LEFT` is read by `detect` and, by name
  only, by the table test and `dedup_prints_each_dead_driver_line_the_first_poll_it_appears`; no
  test pinned its bytes.
- No handbook page, `USAGE_TEXT` entry or other skill holds "never started a driver", "a relaunch
  that never started" or "left its record".

## Landing order

1. THE UNRECORDED RELAUNCH LINE and THE RECORD-LEFT LINE NAMES WHAT DECIDES, in either order: they
   share no file.
2. THE RESUME SKILL SAYS WHAT THE LINES SAY, after both, since its sentences describe their lines.
   It touches only `docs.rs` and the render.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here, so `.claude/skills/`
   carries the new sentences.
