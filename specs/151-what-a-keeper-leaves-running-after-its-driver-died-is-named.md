# 151 - what a keeper leaves running after its driver died is named

## Goal

On Linux each session tree a `rigger run` driver launches is held by a keeper process
(`rigger-keeper`, `crates/rigger-process/src/child_tree/linux.rs`) that outlives its driver. When
the driver dies, the keeper reads its control pipe's end, ends the tree (`Keeper::end`), and
writes what that end left running (`Record::Residue`, `Record::Skipped`, `Record::Left`) on its
status pipe. No process reads that pipe any more, so each write fails and `tell` drops it, and the
keeper's own streams are `/dev/null` (`let_go_of_the_streams`): what the tree left running after
its driver died is said nowhere.

This spec changes exactly these: a `rigger run` driver hands each keeper it starts one file under
the store, `.rigger/keeper.out`; a keeper whose end it could not tell its driver appends there the
lines that name what the end left running; and three takers print those lines and remove the
file: `rigger status` on its human path, `rigger run` started by hand, and `rigger reset --runs`.

OUT: a keeper whose append itself fails; the keepers of sessions `rigger critique` and the canary
launch, which hand no file; Windows and macOS, where no keeper outlives its driver; `rigger
validate`'s advisory wording.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| The keeper's grammar (`serve`, `usage`, `PROBE`, `NAME`) | `child_tree/linux.rs` | gains one leading flag, `LEFT_RUNNING` |
| The keeper's command (`held`, `kept`, `as_keeper`) | `child_tree/linux.rs` | `kept` adds the flag and the file before the descriptors |
| The process-wide value set once at a driver's start (`record_driver_cgroup` over a `OnceLock`) | `reap.rs` | the same shape holds the file (`report_left_running_to`) |
| The lines an end is said in (`EndReport::lines`) | `reap.rs` | the keeper says its left-running lines through it |
| A failed status write (`tell`) | `child_tree/linux.rs` | answers whether it was written |
| The per-OS set (`detect`, `held`, `serve_if_asked` under `std::cfg_select!`) | `child_tree.rs` | gains `take_left_running` |
| The relaunched driver's output file (`DRIVER_OUTPUT_FILE`, `forget_driver_output`, `stopped_relaunch_line`) | `src/cli/relaunch.rs` | the new file sits beside it, and its takers sit beside that file's |
| The store's ignore list (`RUNTIME_IGNORES`) and byte count (`store_and_backup_bytes`) | `src/cli/setup.rs`, `src/cli/mod.rs` | each names the new file beside `driver.out` |
| The in-a-run guard (`inside_a_run`) | `src/cli/relaunch.rs` | keeps an agent's `rigger status` from taking the operator's lines |
| A waiting advisory lock through std (`hold_shared_lock`, `File::lock_shared`) | `crates/rigger-gates-shell/src/gate.rs` | the file's append and take wait through `File::lock` alike |

**MECHANISMS CONSIDERED AND NOT USED.**

- An environment variable naming the file: the keeper's main inherits the keeper's environment,
  so each agent session would carry it.
- A field of `Containment::Keeper`: the critique and the canary share that containment
  (`session_containment`) and hand no file.
- Claiming the file by renaming it before the read: a keeper that opened it before the rename
  writes into the claimed file after the read, and that line is lost.
- One file per keeper: each would need its own reaper, and the takers a listing.
- `HeldLock` (`crates/rigger-store-sqlite/src/lockfile.rs`): it only tries, a keeper must wait, and
  `rigger-store-sqlite` depends on `rigger-process`, not the reverse.

**THE HAND-OFF, decided here.** `rigger_process::child_tree::report_left_running_to(file:
PathBuf)` keeps `file` in a process-wide `OnceLock`, the first a process keeps being the one it
holds. `run_cli` calls `report_left_running_to(cwd.join(&loc.dir).join(KEEPER_OUTPUT_FILE))`
right after `KeptRecord::hold`, before the run-start critique, so the path is absolute (the keeper
runs in its main's directory) and each session the driver launches is handed it. Linux's `held`
passes the kept file to `kept(keeper, program, left: Option<&Path>)`, which hands `as_keeper` the
flags `LEFT_RUNNING` (`"--left-running"`) and the file where one is kept. `as_keeper` takes its
flags as `&[&OsStr]`, so a path that is not UTF-8 passes whole.

**THE GRAMMAR, decided here.** A pure `asked(args: &[OsString]) -> Asked<'_>` answers what the
arguments ask: `Probe(status)` for `[PROBE, status]`; `Keep { left, status, control, program,
rest }` for `[LEFT_RUNNING, file, status, control, program, rest @ ..]` (`left` the file) and for
`[status, control, program, rest @ ..]` (`left` `None`), the flag's arm matched first; `Usage`
otherwise. `serve` matches on `asked` and goes on as now, the keeper's `keep` taking `left:
Option<PathBuf>` into `Keeper::left`. `usage` says THE USAGE LINE:

    rigger: rigger-keeper runs as `rigger-keeper [--left-running <file>] <status fd> <control fd> <program> [<argument>...]` or `rigger-keeper --probe <status fd>`, each fd an open descriptor above 2

**THE APPEND, decided here.** `tell` answers whether its line was written. `Keeper` gains `left:
Option<PathBuf>`. `Keeper::end` hands its report to `tell_the_end(status: &mut File, report:
EndReport, left: Option<&Path>, main: u32)` with `self.left`, which tells its records in the order
`Keeper::end` tells them, `Record::Ended` last, and, where any tell failed and `left` is given,
appends to `left` the lines `EndReport { residue, skipped, held_apart, ..Default::default()
}.lines(host)` says, `host` THE KEEPER'S HOST:

    rigger: a keeper that could not tell its driver (main pid {main})

`sent` and `faults` are not appended: they say what the end did, not what it left running. Where
those lines are empty, nothing is appended and no file is made.

**THE FILE, decided here.** In the Linux module, `append_left_running(file, lines)` opens `file`
to append, creating it, and hands it to `append_through(opened, file, lines)`: it takes the file's
lock (`File::lock`, which waits), and where the file it holds is no longer linked
(`MetadataExt::nlink` is 0, a take removed it while this waited) it opens `file` again and starts
over; otherwise it writes the lines, each ending in a newline, in one `write_all`, and lets the
lock go. `take_left_running(file) -> io::Result<Vec<String>>` opens `file` to read, answering an
empty list where it is not found, and hands it to `take_through(opened, file)`: it takes the lock,
answers an empty list where the file is no longer linked (another take removed it), otherwise
reads it whole, removes it while holding the lock, and answers its lines. So a line appended is
read by exactly one take. `take_left_running` joins the per-OS set: Linux's is this one, and
Windows's and each other OS's answer an empty list and touch nothing, since no keeper writes one
there. `rigger_process::child_tree::take_left_running` is the public call.

**THE NAME, decided here.** `KEEPER_OUTPUT_FILE = "keeper.out"` sits beside `DRIVER_OUTPUT_FILE`
in `src/cli/relaunch.rs`, its doc "The file under [`RIGGER_DIR`] a session's keeper appends what
its end left running to, when it could not tell its driver ([`left_running_lines`])."
`RUNTIME_IGNORES` gains `.rigger/keeper.out` after `.rigger/driver.out`, its doc bullet "the lines
a session's keeper appends when it could not tell its driver what its end left running, which
`rigger status`, a `rigger run` started by hand and `rigger reset --runs` print and remove".
`store_and_backup_bytes` counts it in the store, as it counts `driver.out`.

**THE TAKERS, decided here.** `left_running_lines(rigger_dir: &Path) -> Vec<String>` in
`src/cli/relaunch.rs` answers the lines `take_left_running` reads from `rigger_dir` joined with
`KEEPER_OUTPUT_FILE`, or, where the take fails, THE UNREAD LINE alone:

    rigger: what a session's keeper left running stays in {path}, which could not be read and removed ({error})

Three takers print each answered line, once:

- `cmd_status`, on its human path, right after `stopped_relaunch_line`'s line, on stdout, unless
  `inside_a_run()`. `--line` and `--json` take nothing.
- `KeptRecord::keep`, for a driver started by hand (`started_by_hand`), right after
  `forget_driver_output`, on stderr through `stderr_line`. A driver a relaunch started writes its
  stderr to `driver.out`, so it leaves the file to the verb whose check relaunched it: `rigger
  status` takes it in the same invocation, since its relaunch check runs before the verb.
- `reset_runs`, right after its removal of `driver.out` and whether or not a driver holds the step
  lock, on stdout. The `rigger reset --runs` paragraph of `crates/rigger-domain/src/docs.rs` adds
  that it prints and removes what a session's keeper left running (`.rigger/keeper.out`).

Each take removes the file: the takers are its reapers.

**PER OS, decided here.** Only Linux holds a tree in a process that outlives its driver. On Windows
a tree is held in a job (`Containment::Job`) that ends with its driver's handle, so nothing is left
to name. On macOS and the other OSes a tree is watched (`Containment::Watch`) by a thread of the
driver's own, which dies with it, so no process is left to name what the tree left; that is OUT.
`report_left_running_to` and the takers run on each OS; only Linux's take reads a file.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- One new file under the store, `.rigger/keeper.out`, reaped by each take; one keeper flag; no new
  event type, config key, verb, limit or constant beyond the file's and the flag's names.
- `EndReport::lines`'s wording, `tell`'s record encoding and the status pipe's records keep their
  bytes. The keeper reads and writes nothing new while its driver hears it.
- The file is locked through std's `File::lock`; `rigger-process` gains no dependency.
- Derived docs are rendered with this tree's binary.

## Done when

- [ ] a test proves A TAKE AND AN APPEND NEVER LOSE OR REPEAT A LINE: a Linux table over a
  temporary directory expects a take of a missing file to answer an empty list and make nothing,
  two appends then a take to answer the lines of both in order and remove the file, a second take
  to answer an empty list, an append through a handle opened before a take removed the file
  (`append_through`) to write its lines to a new file at the path, which the next take answers,
  and a take through a handle opened before another take removed the file (`take_through`) to
  answer an empty list. A test on each other OS expects `take_left_running` to answer an empty list
  and leave a file at the path as it was. This criterion OWNS `append_left_running`,
  `append_through`, `take_left_running` and `take_through` in each OS's arm, the public call, and
  these tests; when the keeper appends and who takes are the other criteria's, NOT this one's.
- [ ] a test proves A KEEPER ITS DRIVER CANNOT HEAR APPENDS ITS LINES: a table over `tell_the_end`
  hands it the writing end of an `io::pipe` and a path in a temporary directory, and expects, where
  the reading end is dropped and the report holds a residue, a skipped process and a held-apart
  one, the file to hold exactly the lines `EndReport::lines` says for those three under THE
  KEEPER'S HOST and no `sent` or fault, where the reading end is kept, the reader to read the
  records in the order `Keeper::end` tells them, `Record::Ended` last, and no file, where the
  reading end is dropped and the report holds only `sent` and faults, no file, and where the
  reading end is dropped and `left` is `None`, no file. This criterion OWNS `tell`'s answer,
  `tell_the_end`, `Keeper::left` (set to `None` in the keeper's `keep` until THE KEEPER IS HANDED
  ITS FILE hands it), `Keeper::end`'s call, and the table, in
  `crates/rigger-process/src/child_tree/linux.rs`; the file's protocol and the hand-off are criteria
  A TAKE AND AN APPEND NEVER LOSE OR REPEAT A LINE's and THE KEEPER IS HANDED ITS FILE's, NOT this
  one's.
- [ ] a test proves RIGGER STATUS PRINTS AND REMOVES THEM: a Linux table in `tests/cli.rs` over a
  `temp_store_project` whose `.rigger/keeper.out` holds two lines, run through `run_rigger` and
  `run_rigger_envs`, whose `rigger_courier` strips the in-a-run variables, expects `rigger status`
  to print both on stdout and remove the file, a second `rigger status` to print neither, `rigger
  status` with `INSIDE_A_SPAWN` to leave the file as it was, `rigger status --json` and `--line` to
  leave it as it was, and, with a directory at the path, THE UNREAD LINE naming it. The ignore
  table in `src/cli/setup.rs` gains `.rigger/keeper.out` matched by its own entry, and
  `store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups` counts a `keeper.out` in
  the store. This criterion OWNS `KEEPER_OUTPUT_FILE`, `left_running_lines`, THE UNREAD LINE,
  `cmd_status`'s print, the `RUNTIME_IGNORES` entry and its doc bullet, `store_and_backup_bytes`'s
  count, and these tests; the other takers are criteria A DRIVER STARTED BY HAND PRINTS AND REMOVES
  THEM's and RIGGER RESET --RUNS PRINTS AND REMOVES THEM's, NOT this one's.
- [ ] a test proves THE KEEPER IS HANDED ITS FILE: a table over `asked` expects `Probe` for the
  probe's two arguments, `Keep` with `left` `None` for a status, a control, a program and its
  arguments, `Keep` with the file for the same led by `--left-running <file>`, and `Usage` for no
  arguments, a lone flag, and a flag with no descriptors after its file. A test over `kept` with a
  file and without one reads the command's arguments (`Command::get_args`) and expects
  `--left-running` and the file before the two descriptor numbers where a file is given, and the
  descriptor numbers first otherwise. A test in `tests/child_tree.rs` runs `rigger_bin()` as
  `rigger-keeper` with no arguments and expects THE USAGE LINE on stderr and exit code 2. A Linux
  test in `tests/cli.rs` runs `rigger run` through `run_on_arms`, over the project and scratch root
  `run_hosts_its_agents_granting_each_launch_its_bound_tools` sets up, with an arm of its own that
  records the command line of its nearest ancestor whose argv[0] is `rigger-keeper`, read from
  `/proc`, and, where `common::session_containment()` is a keeper, expects `--left-running` followed
  by the project's `.rigger/keeper.out` as an absolute path. This criterion OWNS
  `report_left_running_to`, `LEFT_RUNNING`, `held`, `kept`, `as_keeper`'s flags, `asked`, `serve`,
  `usage`, THE USAGE LINE, the keeper's `keep` handing `left` to `Keeper::left`, `run_cli`'s call,
  and these tests; the append, the file and the takers are the other criteria's, NOT this one's.
- [ ] a test proves A DRIVER STARTED BY HAND PRINTS AND REMOVES THEM: a Linux test in
  `tests/cli.rs` runs `rigger run` through `run_recording`, over the project and scratch root
  `run_hosts_its_agents_granting_each_launch_its_bound_tools` sets up, with a line in
  `.rigger/keeper.out`, and expects that line on stderr and the file gone. A Linux test in
  `src/cli/relaunch.rs` holds a step lock in a temporary store whose record carries
  `relaunched_at` and whose `keeper.out` holds a line, calls `keep`, and expects the file as it
  was. This criterion OWNS `keep`'s take and print and these tests; `left_running_lines` is
  criterion RIGGER STATUS PRINTS AND REMOVES THEM's, NOT this one's.
- [ ] a test proves RIGGER RESET --RUNS PRINTS AND REMOVES THEM: a Linux table in `tests/cli.rs`
  over a `temp_store_project` whose `.rigger/keeper.out` holds a line expects `rigger reset --runs`
  to print it on stdout and remove the file, both with the step lock free and with it held
  (`hold_step_lock`). This criterion OWNS `reset_runs`'s take and print, the `rigger reset --runs`
  paragraph's sentence in `crates/rigger-domain/src/docs.rs` and the files rendered from it, and
  the table; `left_running_lines` is criterion RIGGER STATUS PRINTS AND REMOVES THEM's, NOT this
  one's.

## Notes

**Corners:**

- The lines name what the keeper's end left running at that end, not what runs when they are
  printed: a process named may have exited since.
- A driver that dies while its keeper tells its end reads some records and not others; the keeper
  appends its whole left-running lines, so a line the dying driver also printed may be said twice.
- A keeper whose end leaves nothing running appends nothing, so a driver's death leaves no file
  where its trees ended whole.
- A keeper ended outright (a KILL) runs no end and appends nothing.
- A relaunch made by `rigger prime`, `rigger release`, `rigger resume-unit` or a login leaves the
  file to the next taker, as its relaunched driver writes to `driver.out`.
- The run-start critique's sessions are launched after the hand-off, so their keepers are handed
  the file too.
- An agent's `rigger status` (`inside_a_run`) takes nothing, so the operator's lines wait for the
  operator's.
- A write that fails part way leaves a partial last line, which the next take prints as read.

**OUT of scope.**

- A keeper whose append itself fails (the store gone, the disk full): no process is left to say it.
- The sessions `rigger critique` and the canary launch, which call no `report_left_running_to`.
- Naming what a watched tree leaves on macOS and the other OSes after its driver died.
- `rigger validate`'s advisory on processes left under the scratch root, and its wording.
- The handbook's paragraphs on the keeper and on `rigger status`, which stay as they are.
- Reading each earlier dead driver's unit at a reap, which spec 150 decides.

## Landing order

1. A TAKE AND AN APPEND NEVER LOSE OR REPEAT A LINE: the file's functions, called by no one yet.
2. A KEEPER ITS DRIVER CANNOT HEAR APPENDS ITS LINES: `Keeper::left` is `None`, so nothing is
   appended yet.
3. RIGGER STATUS PRINTS AND REMOVES THEM: the name, its ignore entry and the first taker, before
   any keeper writes the file.
4. THE KEEPER IS HANDED ITS FILE: a driver's keepers start appending.
5. A DRIVER STARTED BY HAND PRINTS AND REMOVES THEM and RIGGER RESET --RUNS PRINTS AND REMOVES
   THEM, in either order, after 3.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
