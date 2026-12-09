# 149 - the relaunch lines say only what is true

## Goal

Two printed lines claim more than the code that prints them knows.

- **The unrecorded-relaunch line.** `revive` (`src/cli/relaunch.rs`) stamps `relaunched_at` into the
  step lock's record before it launches, and a relaunched driver writes its own record over the
  stamp. A check that finds the stamp past `GRACE` in a free lock prints "rigger: the relaunch of
  run <run> made <N>s ago never started a driver, so rigger left the run stopped; relaunch it by
  hand: <command>". It knows only that no driver has recorded itself in the lock since the stamp and
  none holds it now: "never started a driver" is false for a relaunch that refused before its take,
  and "left the run stopped" for one still before its take.
- **The record-left line.** `rigger watch` prints `DRIVER_RECORD_LEFT`
  (`crates/rigger-domain/src/watch.rs`), "its driver died and left its record in the step lock;
  `rigger status` relaunches it", for anything left in a free step lock. For a stamp inside `GRACE`,
  another project's record or contents that do not parse, `rigger status` relaunches nothing.

This spec changes exactly these: the two lines' bytes; the doc comment on `DRIVER_RECORD_LEFT` (the
unrecorded line's `format!` in `revive` has none and gains none); the test constant and registry
rows that pin each line's old bytes; and the resume skill's words that quote or paraphrase the two
old lines. No predicate, branch or order changes. It makes no claim about any other sentence.

## Design

**THE UNRECORDED LINE, decided here.** `revive`'s stamp branch prints, on stderr as now: `rigger:
the relaunch of run {run} stamped in the step lock {N}s ago (rigger sends a relaunch's output to
{out}) is past the {G} s grace (GRACE) a relaunch is given to take that lock, and no driver has
recorded itself in it since or holds it now, so rigger relaunched nothing; relaunch it by hand:
{command}`. Here `{run}` is `record.run`, `{N}` `since(at).as_secs()`, `{out}` `output.display()`,
`{G}` `GRACE.as_secs()` and `{command}` `record.by_hand()`. The binding `let output =
dir.join(DRIVER_OUTPUT_FILE)` moves above the stamp branch, so the branch and the launch name one
path; it reads nothing. The branch's `starting` test, clear and return are unchanged. The stamp is
what the check read, so "stamped {N}s ago" holds in every state; the parenthesis names the path
every launch is handed (`launcher.launch`), not what this relaunch wrote. The other clauses hold in
each state that reaches the branch, a relaunch refused before its take, one still before it, one
killed between its take and `KeptRecord::keep` or whose `keep` write failed, and one whose stamping
check ended or whose launch failed and whose clear lost the lock: in each, no record replaced the
stamp and the branch launches nothing. The line does not say the record was cleared, since
`lock.replace` can fail.

**THE RECORD-LEFT LINE, decided here.** `DRIVER_RECORD_LEFT` is `no driver holds the step lock, and
a record is left in it; \`rigger status\` from the main checkout decides whether to relaunch the
run`, which `watch` prints as `heartbeat staleness: run - <it> (respond: rigger-resume-a-run)`. Its
branch, first in `detect`'s signal 2, its magnitude 0 and the `driver_record_left` predicate (any
non-empty contents of a free lock, `watch_poll_over` in `src/cli/mod.rs`) are unchanged, so
`Dedup::step` prints its switches as now. What `rigger status` from the main checkout does with the
free lock's contents, the first that applies: another project's record or one that does not parse it
clears, saying nothing; a stamp inside `GRACE` it leaves, saying nothing; a stamp past it gets THE
UNRECORDED LINE; a relaunched driver dead inside `BACKOFF` it clears, printing the died-again line;
a record of a credential the invoker lacks it keeps, printing the credential line; a record whose
binary is gone it clears, printing the binary line; any other record it relaunches or says its
launch failed, saying nothing if its stamp write fails. From a linked worktree `rigger status`
relaunches nothing, so the line names the main checkout. A hold no probe ends, the operator's and
the conductor's included, never meets this line, since `watch` reports the hold in its place, nor
does a done run. The constant's doc, given whole: "What `rigger watch` says, while the run is not
done and no hold that no probe ends is open, of a free step lock with anything left in it: `watch`
relaunches nothing, so it names the invocation that decides whether to relaunch the run." Its two
conditions are the ones `detect` tests (`!run.done()`, `!hold_probe::is_probed`).

**THE PINS, decided here.**

- `tests/cli.rs`: `NEVER_STARTED` gives way to `UNRECORDED`, `driver.out) is past the 30 s grace
  (GRACE) a relaunch is given to take that lock, and no driver has recorded itself in it since or
  holds it now, so rigger relaunched nothing; relaunch it by hand: rigger run`, whose doc, given
  whole, is "What the stderr line says from the output file's name on: the relaunch is past the
  grace a relaunch is given to take the step lock, no driver has recorded itself in it since or
  holds it now, and rigger relaunched nothing." Its row expects stderr to hold
  `format!("{}{UNRECORDED}", std::path::MAIN_SEPARATOR)`, bound before the rows.
- `tests/prompt_surface_sweep.rs`: the `crates/rigger-domain/src/watch.rs` row of `ALLOW_LIST` swaps
  `its driver died and left its record in the step lock; \`rigge` for `no driver holds the step
  lock, and a record is left in it; \``. `src/cli/relaunch.rs` has no row, and the sweep reads
  production text only, so a test's literal needs none.

**THE SKILL WORDS, decided here.** The `rigger-resume-a-run` paragraph in
`crates/rigger-domain/src/docs.rs`, rendered by `rigger docs` into
`skills/rigger-resume-a-run/SKILL.md`, changes in two spans; the rest keeps its bytes.

- **Span one, the quoted words only.** "for a driver that left its record it names `rigger status`
  as what brings it back" becomes "for a record left in the step lock while no driver holds it, it
  names `rigger status` from the main checkout as what decides whether to relaunch the run".
- **Span two, the quoted clause out and a sentence after.** "A driver that dies again within ten
  minutes of its relaunch, a relaunch that never started, or one whose recorded binary no longer
  exists is left stopped, and the line names the command that relaunches it by hand." becomes "A
  driver that dies again within ten minutes of its relaunch, or one whose recorded binary no longer
  exists, is left stopped, and the line names the command that relaunches it by hand. The line that
  says a relaunch stamped in the step lock is past the grace a relaunch is given to take that lock,
  and that no driver has recorded itself in it since or holds it now, says rigger relaunched nothing
  and names the file rigger sends a relaunch's output to and the command to relaunch the run by
  hand." The kept sentence still speaks of lines `revive` prints: the died-again line says rigger
  left the run stopped and names the by-hand command, as the binary line does.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, signal, record field, read, stat, step-lock take, item or doc
  comment; rigger writes no new byte; `{out}` prints through `Path::display`, OS-agnostic.
- Every other line `revive`, `unrelaunched_release` and `watch` print keeps its bytes, as do `status
  --line` and `status --json`.

## Done when

- [ ] THE UNRECORDED LINE IS TRUE: `revive`'s stamp branch prints THE UNRECORDED LINE's bytes,
  naming `output`, whose binding moves above the branch. In `tests/cli.rs`, `NEVER_STARTED` gives
  way to `UNRECORDED` with the bytes and doc THE PINS give, and the row of
  `an_invocation_relaunches_only_a_dead_driver_it_has_not_just_relaunched` named `a relaunch that
  never started` becomes `a relaunch stamped past its grace`, keeping its fixture and
  `Left::Cleared` and expecting stderr to hold `UNRECORDED` behind `std::path::MAIN_SEPARATOR`; the
  old line fails it, and so does one that prints the bare file name or no output path. This
  criterion OWNS the `format!`, the binding's move, `UNRECORDED` with its doc and that row, in
  `src/cli/relaunch.rs` and `tests/cli.rs`; the other line and the skill words are criteria THE
  RECORD-LEFT LINE IS TRUE's and THE SKILL QUOTES THE NEW LINES's, NOT this one's.
- [ ] THE RECORD-LEFT LINE IS TRUE: `DRIVER_RECORD_LEFT` holds the bytes and the doc THE RECORD-LEFT
  LINE gives; `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once` gains the row
  `(true, true, None, &open, now, vec![dead_driver("no driver holds the step lock, and a record is
  left in it; \`rigger status\` from the main checkout decides whether to relaunch the run", 0)])`,
  which the old bytes fail; and the `ALLOW_LIST` row carries the prefix THE PINS give. This
  criterion OWNS the constant, its doc, that row and the sweep prefix, in
  `crates/rigger-domain/src/watch.rs` and `tests/prompt_surface_sweep.rs`; the other line and the
  skill words are criteria THE UNRECORDED LINE IS TRUE's and THE SKILL QUOTES THE NEW LINES's, NOT
  this one's.
- [ ] THE SKILL QUOTES THE NEW LINES: `docs.rs` carries the two spans THE SKILL WORDS give,
  `skills/rigger-resume-a-run/SKILL.md` is their render from this tree's binary (`rigger docs`), and
  `rigger validate`'s docs freshness check passes. In
  `the_resume_skill_says_what_watch_names_of_a_dead_driver`, the row `for a driver that left its
  record it names \`rigger status\` as what brings it back` turns to NOT held; span one's new words,
  span two's kept two-clause sentence and its new sentence join as held rows; and span two's old
  three-clause sentence joins as a NOT-held row, so a render that kept an old span fails. This
  criterion OWNS the two spans, the render and those five rows, in
  `crates/rigger-domain/src/docs.rs` and `skills/rigger-resume-a-run/SKILL.md`; the lines and their
  pins are criteria THE UNRECORDED LINE IS TRUE's and THE RECORD-LEFT LINE IS TRUE's, NOT this
  one's.

## Notes

**Corners:** an empty lock reaches neither line; `try_take` arbitrates two checks over one stamp,
the busy one saying nothing; a failed clear leaves the stamp, so the next check prints the line
again with `{N}` larger; neither line is persisted, so a revert or an earlier binary's stamp reads
alike; `{out}` displays with the OS's separator, which the row pins as `MAIN_SEPARATOR`.

**OUT of scope.** These keep their words. Some of them say more than the code knows, and this spec
does not claim to correct them.

- `src/cli/relaunch.rs`: the module doc; the docs of `GRACE`, `BACKOFF`, `DriverRecord::starting`,
  `relaunch_a_dead_driver` and `revive`; every line `revive` and `unrelaunched_release` print but
  THE UNRECORDED LINE; the held check's place before the stamp branch.
- `tests/cli.rs`: the docs of `only_the_checking_verbs_relaunch_a_run_whose_driver_died`,
  `a_relaunch_inside_its_grace_reads_as_a_live_driver` and
  `an_invocation_relaunches_only_a_dead_driver_it_has_not_just_relaunched`.
- `crates/rigger-domain/src/watch.rs`: the module doc; `WatchInputs::driver_record_left`'s doc;
  `detect`'s signal-2 comment; the name and doc of
  `a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once`; the doc of
  `a_dead_driver_is_reported_while_the_recorded_dag_owes_an_unstarted_unit`; `stopped_relaunch` and
  the quiet-hour line.
- `src/cli/mod.rs`: `watch_poll`'s doc, `watch_poll_over`'s doc and its comment on the take.
- `crates/rigger-domain/src/docs.rs`: `DRIVER_STOP_RULE` and its renders; every other sentence of
  the resume skill, its sentences on holds, the credential sentence and the sentence beginning "When
  that line says the run was left stopped" included; in span two's kept sentence, "within ten
  minutes of its relaunch", where `revive` measures the relaunch's age at the check; the doc of
  `the_resume_skill_says_what_watch_names_of_a_dead_driver`.
- `docs/handbook/authoring-loops.md`: its sentence on a driver that dies again within ten minutes.
- What `rigger status` and `status --line` say over a run with no driver; where `rigger prime`'s
  relaunch lines go; a failed launch said once (`revive`'s launch error arm); the step lock take's
  retry, which spec 147 owns.

None of these quotes either old line's bytes, so none moves into scope: `GRACE`'s doc ("reads it as
never started") and the `an_invocation_...` doc ("one that never started") describe a check's
reading and a fixture, and the "left stopped" sentence's words are the died-again and binary lines'.
No handbook page, `USAGE_TEXT` entry or other tracked skill holds "never started a driver", "a
relaunch that never started" or "left its record", and the `watch --once` row of
`only_the_checking_verbs_relaunch_a_run_whose_driver_died` checks only for `` `rigger status` ``,
which the new bytes keep.

## Landing order

1. THE UNRECORDED LINE IS TRUE and THE RECORD-LEFT LINE IS TRUE, in either order: they share no
   file, and each one's doc describes only its own line. Neither touches `docs.rs`, so the skill and
   its render are as at base, docs freshness holds, and every test passes.
2. THE SKILL QUOTES THE NEW LINES, after both: its words quote both new lines, so landing it earlier
   would describe bytes the tree does not print. Its test reads only `docs.rs`. Between the two
   steps the skill still paraphrases the old lines, as at base, which no gate reads against the
   lines; every order of the three criteria leaves one such interim, and this one never puts the
   skill ahead of the tree.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
