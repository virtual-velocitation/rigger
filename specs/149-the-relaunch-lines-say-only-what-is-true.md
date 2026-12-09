# 149 - the relaunch lines say only what is true

## Goal

Two lines that name a dead driver's relaunch state more than the code that prints them knows.

- **The unrecorded-relaunch line.** `revive` (`src/cli/relaunch.rs:590`) stamps `relaunched_at`
  into the step lock's record before it launches, and a relaunched driver writes its own record
  over the stamp at `KeptRecord::keep` (`src/cli/run.rs:1137`). A check that finds the stamp past
  `GRACE` in a free lock prints (`relaunch.rs:628-634`) "rigger: the relaunch of run <run> made
  <N>s ago never started a driver, so rigger left the run stopped; relaunch it by hand:
  <command>". It knows only that no driver has recorded itself in the lock since the stamp and
  none holds it now. "Never started a driver" is false for a relaunch that refused before its
  take, its refusal in `driver.out`, or was killed between its take and `keep`; "left the run
  stopped" is false for one still before its take, which takes the lock after the check.
- **The record-left line.** `rigger watch` prints `DRIVER_RECORD_LEFT`
  (`crates/rigger-domain/src/watch.rs:139-140`), "its driver died and left its record in the step
  lock; `rigger status` relaunches it", for any non-empty contents of a free step lock
  (`watch_poll_over`, `src/cli/mod.rs:3665-3668`). In seven of the eight cases THE RECORD-LEFT
  LINE tabulates, `rigger status` relaunches nothing, and for a record of another project or one
  that does not parse, "its driver died" is not known either.

This spec changes the bytes of each line, and of every doc, comment and skill sentence that
repeats their claims, to what the code knows. No predicate, branch or order changes.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| `revive`'s stamp branch | `relaunch.rs:623-635` | Its `format!` prints THE UNRECORDED LINE. Its starting test, its clear and its return are unchanged. |
| `revive`'s output path | `let output = dir.join(DRIVER_OUTPUT_FILE)`, `relaunch.rs:675` | The binding moves above the stamp branch, so the stamp branch and the relaunched line name one binding. It is a path, not a read. |
| `GRACE` | `relaunch.rs:56-57` | Value unchanged; its doc is DOCS A UNIT WRITES's. |
| `DRIVER_RECORD_LEFT` | `watch.rs:137-140` | Its bytes become THE RECORD-LEFT LINE, its doc DOCS A UNIT WRITES's. Its branch, first in signal 2 (`detect`, `watch.rs:622-623`), and its magnitude 0 are unchanged. |
| `driver_record_left` | built at `mod.rs:3665-3668`; field doc `watch.rs:379-380` | The predicate is unchanged: any non-empty contents of a free lock, a starting relaunch's stamp included. The field doc is DOCS A UNIT WRITES's. |
| The response | `(respond: rigger-resume-a-run)`, every `DeadDriver` line | Unchanged. It already points at the skill, so the line adds no pointer. |
| Prompt-surface sweep (`ALLOW_LIST`) | `tests/prompt_surface_sweep.rs:264-282` | The `watch.rs` row's prefix at `:269` becomes `no driver holds the step lock, and a record is left in it; \``. `relaunch.rs` has no row. |
| Resume skill source | `crates/rigger-domain/src/docs.rs:1075-1077`, `:1092-1099`, `:1122` | Three spans change, as THE SKILL SENTENCES give. `rigger docs` renders them into `skills/rigger-resume-a-run/SKILL.md`. |

**MECHANISMS CONSIDERED AND NOT USED.**

- **A per-case record-left line**: telling the eight cases apart needs the later `rigger status`'s
  environment, a stat, a canonicalize and the invoker's checkout, each a new read.
- **A stat of `driver.out`, a pid or a probe in the unrecorded line**: a new read or record field,
  and the stopped line (`stopped_relaunch_line`) already says what the file holds.
- **Moving the held check after the stamp branch**: a check under a hold would clear a past-grace
  stamp, and `rigger release` would then find nothing to relaunch; a new corner.
- **Reading a starting stamp as no record left**: it routes a relaunch still starting into
  `stopped_relaunch`, which says the driver ended.

**THE UNRECORDED LINE, decided here.** `revive`'s stamp branch prints, on stderr as today
(`relaunch_a_dead_driver`, `relaunch.rs:549-552`): `rigger: the relaunch of run {run} stamped in
the step lock {N}s ago (rigger sends a relaunch's output to {out}) is past the {G} s grace (GRACE)
a relaunch is given to take that lock, and no driver has recorded itself in it since or holds it
now, so rigger relaunched nothing; relaunch it by hand: {command}`. Here `{run}` is `record.run`,
`{N}` `since(at).as_secs()`, `{out}` `output.display()`, `{G}` `GRACE.as_secs()` and `{command}`
`record.by_hand()`. The stamp is what the check read, so "stamped {N}s ago" holds in every state.
The parenthesis names the one path every launch is handed (`relaunch.rs:691`), not what this
relaunch wrote, so it holds whether or not this relaunch launched, and when the file is empty or
`rigger reset --runs` reaped it. The other clauses hold in every state that reaches the branch:

| State | "no driver has recorded itself in it since or holds it now" | "relaunched nothing" |
|---|---|---|
| Refused before its take | true: no take | true: the branch returns before any launch |
| Still before its take | true at the check | true |
| Killed between its take and `keep`, or `keep`'s write failed (`relaunch.rs:322-362`) and it then died | true: `KeptRecord::hold` writes nothing, and a failed `keep` replaced no stamp | true |
| The stamping check ended between its stamp and its launch, or the launch failed and its clear lost the lock | true | true |

The line does not say the record was cleared, since `lock.replace` can fail.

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

In case 8 a failed launch or stamp write is still `rigger status` deciding. A hold no probe ends
never meets this line, since `watch` reports the hold in its place (`detect`, `watch.rs:643`), nor
does a done run. "A record" is whatever the free lock holds, parsed or not. The table test's
existing row `(true, true, out, &open, now, vec![left_line.clone()])` keeps a starting relaunch
on it.

**DOCS A UNIT WRITES, decided here.** Each row's words replace the site's; a doc or comment not
given whole keeps its other bytes, which name a fixture, the signal's name (`DeadDriver`), the
stopped branch or the held check's place, the last two OUT of scope.

| Site | Criterion | Words |
|---|---|---|
| `GRACE`'s doc, `relaunch.rs:56` | 1 | Whole: "How long a relaunch is given to take the step lock: past it, a check that finds the run's relaunch stamp in a free lock relaunches nothing and, unless the operator or the conductor holds the run, says so." |
| `UNRECORDED`'s doc, `tests/cli.rs:17314` | 1 | Whole: "What the stderr line of an invocation says, from the output file's name on, of a relaunch stamp past its grace that no driver has recorded itself in the step lock since." |
| `a_relaunch_inside_its_grace_reads_as_a_live_driver`'s doc, `tests/cli.rs:17186-17189` | 1 | Whole: "A RELAUNCH STILL STARTING IS A LIVE DRIVER: while a relaunch's stamp is inside the grace it is given to take the step lock, `rigger status` never says its driver ended before its run did and `rigger reset --runs` leaves its output; past that grace, with no driver recorded in the lock since, both say and reap as of a stopped driver." |
| `an_invocation_relaunches_only_a_dead_driver_it_has_not_just_relaunched`'s doc, `tests/cli.rs:18179-18183` | 1 | Whole: "A RUN SURVIVES ITS DRIVER, the cases that relaunch nothing: an invocation a run spawned or a gate fenced, one without a credential its dead driver ran on, a driver still alive, a relaunch still starting, one past its grace that no driver recorded itself from, a relaunched driver that died again at once, a record of another project, one that does not parse, and none at all; and the cases that do: one with that credential, and the one stamped case, a relaunched driver that lived long before it died." |
| `only_the_checking_verbs_relaunch_a_run_whose_driver_died`'s doc, second sentence, `tests/cli.rs:17925-17928` (criterion 1's file) | 1 | Whole: "Every other verb leaves the record alone and starts nothing, `watch` naming `rigger status` from the main checkout as what decides whether to relaunch the run; a held run and an invocation from a linked worktree start nothing either, and a record whose binary is gone is cleared, its line naming the command to run by hand." |
| `DRIVER_RECORD_LEFT`'s doc, `watch.rs:137-138` | 2 | Whole: "What `rigger watch` says of a record left in a step lock no driver holds, unless the run is done or a hold no probe ends is reported in its place: `watch` relaunches nothing, so it names the invocation that decides whether to." |
| `WatchInputs::driver_record_left`'s doc, `watch.rs:379-380` | 2 | Whole: "Whether a step lock no driver holds has anything left in it, a starting relaunch's stamp included: `rigger status` from the main checkout decides whether to relaunch the run, and a hold no probe ends is reported in its place." |
| `detect`'s signal-2 comment, `watch.rs:604-607` | 2 | Its second sentence, whole: "With the step lock free, signal 2 raises on the first of: anything left in the lock; a relaunched driver's output standing, which names the file holding what that driver said; the store quiet an hour with every heartbeat stale." |
| `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once`'s doc, `watch.rs:1257-1259` | 2 | Its first sentence, whole: "Anything left in a step lock no driver holds raises the dead-driver line at once, whatever the store's quiet, while the run is not done: `watch` names `rigger status` from the main checkout as what decides whether to relaunch the run." |
| The module doc `watch.rs:21`, `watch_poll`'s doc `mod.rs:3510-3511`, `watch_poll_over`'s doc `mod.rs:3635`, its comment `mod.rs:3660` | 2 | "the driver's record left in it", "the driver's record left in the lock" and "a driver's record left in the free lock" become "anything left in it", "anything left in the lock" and "anything left in the free lock"; each sentence otherwise lists the reads of the one take, which are unchanged. |
| `the_resume_skill_says_what_watch_names_of_a_dead_driver`'s doc, `docs.rs:2308-2311` | 3 | After `Spec 148: `, whole: "`rigger-resume-a-run` says what `rigger watch` names for each kind of dead driver, what to do about a relaunched driver that ended before its run did and when the dash-liveness line beside it ends, and what a check prints past a relaunch's grace and under a hold, and no longer says `rigger watch` names `rigger status` as what brings back a dead driver or that a relaunch never started." |

**DEDUP, decided here.** The record-left line keeps its signal, subject, branch and magnitude 0,
so `Dedup::step` prints the switches among it (0), the stopped line (1) and the quiet-hour line (0)
as now. THE UNRECORDED LINE is a check's stderr line, never a `DeadDriver` anomaly.

**THE SKILL SENTENCES, decided here.** Each exception is the predicate its code tests: `watch`'s
are `!run.done()` and `!hold_probe::is_probed` (a hold no probe ends); `revive`'s are
`manually_held` (`read_manual_hold`: a hold any `RunHeld` of which is by the operator or the
conductor), tested before every line but the empty, busy, foreign and linked-worktree returns,
and `since(revived_at) < BACKOFF`, the relaunch's age at the check, not at the death, skipped
when `check.released`. A `model_not_found` hold is by the host: no probe ends it, and it is not
manual.

- **Span one** (`docs.rs:1075-1077`): "`rigger watch` relaunches nothing: for a driver that left
  its record it names `rigger status` as what brings it back" becomes "`rigger watch` relaunches
  nothing: until the run is done, and save under a hold no probe ends, which it reports in their
  place, for a record left in a step lock no driver holds, it names `rigger status` from the main
  checkout as what decides whether to relaunch the run".
- **Span two** (`docs.rs:1092-1099`): "A driver that dies again within ten minutes of its
  relaunch, a relaunch that never started, or one whose recorded binary no longer exists is left
  stopped, and the line names the command that relaunches it by hand." becomes "A driver a check
  finds dead again within ten minutes of its relaunch, unless `rigger release` makes the check, or
  one whose recorded binary no longer exists, is left stopped, and the line names the command that
  relaunches it by hand. A check that finds a relaunch's stamp past the grace it is given to take
  the step lock, with no driver recorded in that lock since and none holding it, relaunches
  nothing, and its line names the file a relaunch's output goes to and the command that relaunches
  the run by hand."; the credential sentence after it keeps its bytes and is followed by "Under
  the operator's or the conductor's hold, each of these checks prints in place of its line that
  the run is held; under a `model_not_found` hold, which no probe ends either, it prints its
  line." That one sentence states `manually_held` for the died-again, binary, unrecorded and
  credential lines alike.
- **Span three** (`docs.rs:1122`): "When that line says the run was left stopped, or a driver was
  stopped on purpose," becomes "When that line says to relaunch the run by hand, or a driver was
  stopped on purpose,". It covers each line that says `relaunch it by hand`: the unrecorded,
  died-again, credential, binary and failed-launch lines; the relaunched, manual-hold and
  `unrelaunched_release` lines say no such thing.
- The rest of each paragraph keeps its bytes.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, signal, record field, cache, read, stat, step-lock take or
  signal sent to a process. Rigger writes no new byte; the stamp, the clear and `driver.out` keep
  their writers and reapers.
- OS-agnostic: `{out}` is printed through `Path::display`, as the relaunched line prints it.
- These keep their bytes: `revive`'s relaunched, failed-launch, manual-hold, died-again,
  credential and binary lines, `unrelaunched_release`'s line, the stopped line, the quiet-hour
  line, `status --line` and `status --json`.
- Line numbers are read at 25f7b95ed; a unit finds code by its name.

## Done when

- [ ] THE UNRECORDED RELAUNCH LINE: `revive`'s stamp branch prints THE UNRECORDED LINE's bytes,
  naming `output`, whose binding moves above the branch. In `tests/cli.rs`, `NEVER_STARTED` gives
  way to `UNRECORDED`, `driver.out) is past the 30 s grace (GRACE) a relaunch is given to take that
  lock, and no driver has recorded itself in it since or holds it now, so rigger relaunched
  nothing; relaunch it by hand: rigger run`, and the row of
  `an_invocation_relaunches_only_a_dead_driver_it_has_not_just_relaunched` named `a relaunch that
  never started` becomes `a relaunch past its grace that no driver recorded itself from`,
  expecting `Left::Cleared` and stderr holding `UNRECORDED` behind `std::path::MAIN_SEPARATOR`,
  while the test's loop asserts no row's stderr holds `never started`. The old line fails that
  row, and so do a line that keeps "never started a driver" (false for a relaunch that refused
  before its take) or "left the run stopped" (false for one still before its take), one that says
  "no driver took the step lock" (false for one killed between its take and `keep`), and one that
  prints the bare file name or no output path. The criterion-1 rows of DOCS A UNIT WRITES replace
  their sites' docs. This criterion OWNS the `format!`, the binding's move, `UNRECORDED`, the
  renamed row, the loop's assertion and those docs; the watch line is criterion THE RECORD-LEFT
  LINE NAMES WHAT DECIDES's and the skill criterion THE RESUME SKILL SAYS WHAT THE LINES SAY's,
  NOT this one's.
- [ ] THE RECORD-LEFT LINE NAMES WHAT DECIDES: `DRIVER_RECORD_LEFT` holds THE RECORD-LEFT LINE's
  bytes, and the table test `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once`
  gains one row, `(true, true, None, &open, now, vec![dead_driver("no driver holds the step lock,
  and a record is left in it; \`rigger status\` from the main checkout decides whether to relaunch
  the run", 0)])`, whose literal the old bytes fail and so does "... `rigger status` relaunches it
  or says why not", false for a relaunch still starting, where `rigger status` says nothing. The
  `watch.rs` row of `ALLOW_LIST` carries the new prefix Design gives, and the criterion-2 rows of
  DOCS A UNIT WRITES replace their sites' docs and comments. This criterion OWNS the constant, the
  new row, the sweep prefix and those docs and comments; the `driver_record_left` predicate,
  signal 2's order and the magnitude are unchanged and no criterion's, `revive`'s line is
  criterion THE UNRECORDED RELAUNCH LINE's and the skill criterion THE RESUME SKILL SAYS WHAT THE
  LINES SAY's, NOT this one's.
- [ ] THE RESUME SKILL SAYS WHAT THE LINES SAY: the `docs.rs` paragraphs carry the three spans THE
  SKILL SENTENCES give, `skills/rigger-resume-a-run/SKILL.md` is their render from this tree's
  binary (`rigger docs`), and `rigger validate`'s docs freshness check passes. In
  `the_resume_skill_says_what_watch_names_of_a_dead_driver`, the row `for a driver that left its
  record it names \`rigger status\` as what brings it back` turns to NOT held, and these rows
  join, held: `save under a hold no probe ends, which it reports in their place`; `for a record
  left in a step lock no driver holds, it names \`rigger status\` from the main checkout as what
  decides whether to relaunch the run`; `A driver a check finds dead again within ten minutes of
  its relaunch, unless \`rigger release\` makes the check`; `relaunches
  nothing, and its line names the file a relaunch's output goes to`; `Under the operator's or the
  conductor's hold, each of these checks prints in place of its line that the run is held`;
  `under a \`model_not_found\` hold, which no probe ends either, it prints its line`; `When that
  line says to relaunch the run by hand`; and NOT held: `a relaunch that never started`. A render
  that kept an old span beside the new one fails a NOT-held row, one that said `rigger status`
  relaunches the record fails the second held row, and one that named a hold no probe ends as
  `revive`'s exception fails the fourth. The test's doc is DOCS A UNIT WRITES's. This criterion
  OWNS the three spans, the render, the test's rows and its doc; the lines are criteria THE
  UNRECORDED RELAUNCH LINE's and THE RECORD-LEFT LINE NAMES WHAT DECIDES's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: reaches neither line (`revive`'s first test; `driver_record_left` false).
- **Concurrent**: `try_take` arbitrates two checks over one stamp, the busy one saying nothing;
  the step lock serializes a hand relaunch beside a relaunch still before its take, the loser
  refusing busy; a relaunch slower than `GRACE` drives on, which the line never denies.
- **Repeated**: a failed clear leaves the stamp; the next check prints the line again, `{N}` larger.
- **Revert and existing data**: neither line is persisted; an earlier binary's stamp reads alike.
- **Windows**: `{out}` displays with the OS's separator, which the row pins as `MAIN_SEPARATOR`.
- **Where `rigger status` decides nothing**: inside a run (`inside_a_run`), `--line` and `--json`
  (`check_point`), a take another check holds, and a `RELAUNCH_ENV` knob naming no launcher. The
  record-left line names plain `rigger status` from the main checkout, the invocation that checks.

**OUT of scope:**

- What `rigger status` and `status --line` say over a run with no driver; where `prime`'s relaunch
  lines go; a failed launch, said once; the step lock take's retry, which spec 147 owns.
- `unrelaunched_release`'s line (`relaunch.rs:719-723`): its "`rigger status` or `rigger release`
  from the main checkout relaunches it" is false in some cases.
- The held check's place in `revive` (MECHANISMS CONSIDERED AND NOT USED): the manual-hold line
  says `rigger release` relaunches a held run whose stamp is past grace, where the release prints
  THE UNRECORDED LINE, as do `detect`'s signal-2 comment and the table test's doc in `watch.rs`.
- The stopped line saying "ended" of a relaunch slower than `GRACE` that is still alive.
- `BACKOFF`'s doc, `revive`'s doc, the died-again line and the handbook's ten-minute sentence
  (`docs/handbook/authoring-loops.md:170`): each dates the second death, where the code reads the
  relaunch's age at the check; none repeats either line's claim.
- A stamped record's by-hand command names no credential, as the kept died-again line's does not.
- `DriverRecord::starting`'s doc, `relaunch_a_dead_driver`'s doc, the `relaunch.rs:6-8` module
  doc ("A record whose lock no driver holds is a driver that died ... the check relaunches it"),
  and `DRIVER_STOP_RULE` (`docs.rs:918-927`) with its copies: each states the general rule that
  the next check brings a dead driver back.
- A relaunch whose stamp a check cleared reads at `keep` as hand-started and removes `driver.out`.

**Not pins, checked at 25f7b95ed:** `relaunch.rs` has no `ALLOW_LIST` row; `DRIVER_RECORD_LEFT` is
read by `detect` and, by name, by two tests; no handbook page, `USAGE_TEXT` entry or other skill
holds "never started a driver", "a relaunch that never started" or "left its record".

## Landing order

1. THE UNRECORDED RELAUNCH LINE and THE RECORD-LEFT LINE NAMES WHAT DECIDES, in either order: they
   share no file.
2. THE RESUME SKILL SAYS WHAT THE LINES SAY, after both, since its sentences describe their lines.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
