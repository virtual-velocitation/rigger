# 151 - what a keeper leaves running after its driver died is named

## Goal

On Linux each session tree a `rigger run` driver launches is held by a keeper process
(`rigger-keeper`, `crates/rigger-process/src/child_tree/linux.rs`) that outlives its driver. When
the driver dies, the keeper reads its control pipe's end, ends the tree (`Keeper::end`), and
writes what that end left running (`Record::Residue`, `Record::Skipped`, `Record::Left`) on its
status pipe. No process reads that pipe any more, so each write fails and `tell` drops it, and the
keeper's own streams are `/dev/null` (`let_go_of_the_streams`): what the tree left running after
its driver died is said nowhere.

This spec changes exactly these: the store registers one file, `.rigger/keeper.out`; a `rigger
run` driver hands each keeper it starts that file; a keeper whose end it could not tell its driver
appends there the lines that name what the end left running; and two takers print those lines and
remove the file: `rigger status` on its human path and `rigger reset --runs`.

OUT: a driver's start, which prints nothing from the file; the keepers of the sessions `rigger
critique` and the canary launch; Windows and macOS; and the further cases the Notes name OUT.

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
| The store's ignore list (`RUNTIME_IGNORES`) and byte count (`store_and_backup_bytes`) | `src/cli/setup.rs`, `src/cli/mod.rs` | each names the new file beside `driver.out` |
| The in-a-run guard (`inside_a_run`) | `src/cli/relaunch.rs` | keeps an agent's `rigger status` and `rigger reset --runs` from taking the operator's lines |
| A waiting advisory lock through std (`hold_shared_lock`, `File::lock_shared`) | `crates/rigger-gates-shell/src/gate.rs` | the file's append and take wait through `File::lock` alike |

**MECHANISMS CONSIDERED AND NOT USED.**

- An environment variable naming the file: each agent session would inherit it from its keeper.
- A field of `Containment::Keeper`: the critique and the canary share it and hand no file.
- Claiming the file by renaming it before the read: a keeper that opened it before the rename
  writes into the claimed file after the read, and that line is lost.
- One file per keeper: each would need its own reaper, and the takers a listing.
- `HeldLock` (`rigger-store-sqlite`): it only tries, a keeper must wait, and that crate depends on
  `rigger-process`, not the reverse.

**THE NAME, decided here.** `KEEPER_OUTPUT_FILE = "keeper.out"` sits beside `DRIVER_OUTPUT_FILE`
in `src/cli/relaunch.rs`, its doc "The file under [`RIGGER_DIR`] a session's keeper appends what
its end left running to, when it could not tell its driver." `RUNTIME_IGNORES` gains
`.rigger/keeper.out` right after `.rigger/driver.out`, its doc bullet "the lines a session's
keeper appends when it could not tell its driver what its end left running, which `rigger status`
and `rigger reset --runs` print and remove". `store_and_backup_bytes` counts it in the store, as it
counts `driver.out`. This registration lands before any taker or keeper touches the file.

**THE HAND-OFF, decided here.** `rigger_process::child_tree::report_left_running_to(file:
PathBuf)` keeps `file` in a process-wide `OnceLock`, the first a process keeps being the one it
holds. `run_cli` calls `report_left_running_to(cwd.join(&loc.dir).join(KEEPER_OUTPUT_FILE))`
right after `KeptRecord::hold`, before the run-start critique, so the path is absolute (the keeper
runs in its main's directory) and each session the driver launches is handed it. Linux's `held`
reads that `OnceLock` itself, so no other OS carries an uncalled reader, and passes the kept file
to `kept(keeper, program, left: Option<&Path>)`, which hands `as_keeper` the flags `LEFT_RUNNING`
(`"--left-running"`) and the file where one is kept. `as_keeper` takes its flags as `&[&OsStr]`,
so a path that is not UTF-8 passes whole.

**THE GRAMMAR, decided here.** A pure `asked(args: &[OsString]) -> Asked<'_>` answers what the
arguments ask: `Probe(status)` for `[PROBE, status]`; `Keep { left, status, control, program,
rest }` for `[LEFT_RUNNING, file, status, control, program, rest @ ..]` (`left` the file) and for
`[status, control, program, rest @ ..]` (`left` `None`), the flag's arm matched first; `Usage`
otherwise, so arguments led by `LEFT_RUNNING` that the flag's arm does not match never fall to the
plain arm. `serve` matches on `asked` and goes on as now, the keeper's `keep` taking `left:
Option<PathBuf>` into `Keeper::left`. `usage` says THE USAGE LINE:

    rigger: rigger-keeper runs as `rigger-keeper [--left-running <file>] <status fd> <control fd> <program> [<argument>...]` or `rigger-keeper --probe <status fd>`, each fd an open descriptor above 2

**THE APPEND, decided here.** `tell` answers whether its line was written, and a record the status
pipe took counts as heard. `Keeper` gains `left: Option<PathBuf>`. `Keeper::end` hands its report
to `tell_the_end(status: &mut File, report: EndReport, left: Option<&Path>, main: u32)` with
`self.left`, which tells its records in the order `Keeper::end` tells them, `Record::Ended` last,
and, where any tell failed and `left` is given, appends to `left` the lines `EndReport { residue,
skipped, held_apart, ..Default::default() }.lines(host)` says, `host` THE KEEPER'S HOST:

    rigger: a keeper that could not tell its driver (main pid {main})

`sent` and `faults` are not appended: they say what the end did, not what it left running. Where
those lines are empty, nothing is appended and no file is made.

**THE FILE, decided here.** Only Linux's module defines `append_left_running`, `append_through`
and `take_through`, and each other OS's arm defines `take_left_running` alone, answering an empty
list and touching nothing, since no keeper writes the file there. `append_left_running(file,
lines)` opens `file` to append, creating it, and hands it to `append_through(opened, file,
lines)`: it takes the file's lock (`File::lock`, which waits), and where the file it holds is no
longer linked (`MetadataExt::nlink` is 0, a take removed it while this waited) it opens `file`
again and starts over; otherwise it writes the lines, each ending in a newline, in one
`write_all`, and lets the lock go. `take_left_running(file) -> io::Result<Vec<String>>` opens
`file` to read, answering an empty list where it is not found, and hands it to
`take_through(opened, file)`: it takes the lock, answers an empty list where the file is no longer
linked (another take removed it), otherwise reads it whole, decodes it lossily
(`String::from_utf8_lossy`), removes it while holding the lock, and answers its lines. So a read
that succeeds always removes the file, and a line appended is read by exactly one take.
`rigger_process::child_tree::take_left_running` is the public call.

**THE TAKERS, decided here.** `left_running_lines(rigger_dir: &Path) -> Vec<String>` in
`src/cli/relaunch.rs` answers the lines `take_left_running` reads from `rigger_dir` joined with
`KEEPER_OUTPUT_FILE`, or, where the take fails, THE UNREAD LINE alone, and takes nothing and
answers an empty list where `inside_a_run()`, the one home of that guard:

    rigger: what a session's keeper left running stays in {path}, which could not be read and removed ({error})

Two takers, the file's reapers, print each line `left_running_lines` answers, once, on stdout:

- `cmd_status`, on its human path (neither `--line` nor `--json`), right after it locates the
  store and before it reads the run store, so a status that cannot read the run store still takes.
- `reset_runs`, first, before its removal of the stale pruned copy (`forget_stale_copy`) and
  before `over_the_run_store_at`, whether or not a driver holds the step lock, so a reset that
  refuses on the stale copy, the graph or the probe still takes. The `rigger reset --runs`
  paragraph of `crates/rigger-domain/src/docs.rs` and the `rigger reset --runs` entry of
  `USAGE_TEXT` in `src/main.rs` each add that it prints and removes what a session's keeper left
  running (`.rigger/keeper.out`).

**PER OS, decided here.** Only Linux holds a tree in a process that outlives its driver. A Windows
job (`Containment::Job`) ends with its driver's handle, and a watch (`Containment::Watch`) on macOS
and the other OSes is a thread that dies with its driver (OUT). `report_left_running_to` and the
takers run on each OS; only Linux's take reads a file.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- One new file under the store, `.rigger/keeper.out`, reaped by each take; one keeper flag; no new
  event type, config key, verb, limit or constant beyond the file's and the flag's names.
- `EndReport::lines`'s wording, `tell`'s record encoding and the status pipe's records keep their
  bytes. The keeper reads and writes nothing new while its driver hears it.
- The file is locked through std's `File::lock`; `rigger-process` gains no dependency.
- No interim tree carries a non-test function that no non-test code calls.
- Derived docs are rendered with this tree's binary.

## Done when

- [ ] a test proves THE FILE IS REGISTERED IN THE STORE: the check-ignore table in
  `src/cli/setup.rs` expects `.rigger/keeper.out` matched by its own entry, the add-once table
  there gains a `.rigger/keeper.out` row beside
  `init_project_gitignores_the_relaunched_driver_output_idempotently`,
  `setup_writes_a_machine_independent_gitignore_under_a_hostile_global_config` in `tests/cli.rs`
  expects `.rigger/keeper.out` right after `.rigger/driver.out` in its ordered list, and
  `store_and_backup_bytes_splits_live_store_files_from_dot_bak_backups` counts a `keeper.out` in
  the store. This criterion OWNS `KEEPER_OUTPUT_FILE`, the `RUNTIME_IGNORES` entry and its doc
  bullet, `store_and_backup_bytes`'s count, and these rows; who writes the file and who takes it
  are the other criteria's, NOT this one's.
- [ ] a test proves A KEEPER ITS DRIVER CANNOT HEAR APPENDS ITS LINES: a table over `tell_the_end`
  hands it the writing end of an `io::pipe` and a path in a temporary directory, and expects, where
  the reading end is dropped and the report holds a residue, a skipped process and a held-apart
  one, the file to hold exactly the lines `EndReport::lines` says for those three under THE
  KEEPER'S HOST and no `sent` or fault, where the reading end is kept, the reader to read the
  records in the order `Keeper::end` tells them, `Record::Ended` last, and no file, where the
  reading end is dropped and the report holds only `sent` and faults, no file, and where the
  reading end is dropped and `left` is `None`, no file. A table over `append_left_running` in a
  temporary directory, reading the file directly, expects two appends to leave the lines of both
  in order, and an append through a handle opened before the file was removed (`append_through`)
  to write its lines to a new file at the path. This criterion OWNS `tell`'s answer,
  `tell_the_end`, `append_left_running` and `append_through`, `Keeper::left` (set to `None` in the
  keeper's `keep` until THE KEEPER IS HANDED ITS FILE hands it), `Keeper::end`'s call, and these
  tables, in `crates/rigger-process/src/child_tree/linux.rs`; the take and the hand-off are the
  other criteria's, NOT this one's.
- [ ] a test proves RIGGER STATUS PRINTS AND REMOVES THEM: a Linux table over a temporary
  directory expects a take of a missing file to answer an empty list and make nothing, two appends
  then a take to answer the lines of both in order and remove the file, a second take to answer an
  empty list, a take through a handle opened before another take removed the file
  (`take_through`) to answer an empty list, and a file whose last line ends part way through a
  multibyte character to be answered lossily and removed. A test on each other OS expects
  `take_left_running` to answer an empty list and leave a file at the path as it was. A Linux
  table in `tests/cli.rs` over a `temp_store_project` whose `.rigger/keeper.out` holds two lines,
  run through `run_rigger` and `run_rigger_envs`, whose `rigger_courier` strips the in-a-run
  variables, expects `rigger status` to print both on stdout and remove the file, a second `rigger
  status` to print neither, `rigger status` with `INSIDE_A_SPAWN` to leave the file as it was,
  `rigger status --json` and `--line` to leave it as it was, and, with a directory at the path,
  THE UNREAD LINE naming it. This criterion OWNS `take_left_running` in each OS's arm,
  `take_through`, the public call, `left_running_lines` and its `inside_a_run` guard, THE UNREAD
  LINE, `cmd_status`'s take and print, and these tests; the reset's take is criterion RIGGER RESET
  --RUNS PRINTS AND REMOVES THEM's, NOT this one's.
- [ ] a test proves THE KEEPER IS HANDED ITS FILE: a table over `asked` expects `Probe` for the
  probe's two arguments, `Keep` with `left` `None` for a status, a control, a program and its
  arguments, `Keep` with the file for the same led by `--left-running <file>`, and `Usage` for no
  arguments, a lone flag, and the flag and its file followed by none, one or two further
  arguments. A test over `kept` with a file and without one reads the command's arguments
  (`Command::get_args`) and expects `--left-running` and the file before the two descriptor
  numbers where a file is given, and the descriptor numbers first otherwise. A test in
  `tests/child_tree.rs` runs `rigger_bin()` as `rigger-keeper` with no arguments and expects THE
  USAGE LINE on stderr and exit code 2. A Linux test in `tests/cli.rs` runs `rigger run` through
  `run_on_arms`, over the project and scratch root
  `run_hosts_its_agents_granting_each_launch_its_bound_tools` sets up, with an arm of its own that
  records the command line of its nearest ancestor whose argv[0] is `rigger-keeper`, read from
  `/proc`, and, where `common::session_containment()` is a keeper, expects `--left-running`
  followed by the project's `.rigger/keeper.out` as an absolute path. This criterion OWNS
  `report_left_running_to`, `LEFT_RUNNING`, `held`, `kept`, `as_keeper`'s flags, `asked`, `serve`,
  `usage`, THE USAGE LINE, the keeper's `keep` handing `left` to `Keeper::left`, `run_cli`'s call,
  and these tests; the append, the file and the takers are the other criteria's, NOT this one's.
- [ ] a test proves RIGGER RESET --RUNS PRINTS AND REMOVES THEM: a Linux table in `tests/cli.rs`
  over a `temp_store_project` whose `.rigger/keeper.out` holds a line expects `rigger reset --runs`
  to print it on stdout and remove the file, both with the step lock free and with it held
  (`hold_step_lock`), and `rigger reset --runs` with `INSIDE_A_SPAWN` to leave the file as it was.
  This criterion OWNS `reset_runs`'s take and print, the sentence in the `rigger reset --runs`
  paragraph of `crates/rigger-domain/src/docs.rs` and the files rendered from it, the sentence in
  `USAGE_TEXT`'s `rigger reset --runs` entry, and the table; `left_running_lines` is criterion
  RIGGER STATUS PRINTS AND REMOVES THEM's, NOT this one's.

## Notes

**Corners:**

- The lines name what the keeper's end left running then: a process named may have exited since.
- A driver that dies before its keeper's last tell may read some records and not others; the
  keeper appends its whole left-running lines, so a line the dying driver also printed may be
  said twice.
- A keeper ended outright (a KILL) runs no end and appends nothing.
- An agent's `rigger status` or `rigger reset --runs` takes nothing: the lines wait for the operator.
- A take's lines are gone once taken, whatever reads the stream: a taker whose stdout reader has
  gone (`exit_quietly_when_stdout_closes`) removes lines no one reads.
- A write that fails part way leaves a partial last line, which the next take prints lossily.

**OUT of scope.**

- A driver's start, by hand or by a relaunch: it prints nothing from the file, which waits.
- A driver that dies after its keeper's last record landed in the status pipe and before reading
  it: every tell succeeded, so nothing is appended.
- A keeper that a later driver's start reap (`reconcile_open_launches`) ends while its own end
  still runs: it appends nothing, so a residue whose driver starts again within `END_BOUND` of its
  death is said nowhere.
- A keeper whose append itself fails (the store gone, the disk full): no process is left to say it.
- The sessions `rigger critique` and the canary launch, which call no `report_left_running_to`.
- Naming what a watched tree leaves on macOS and the other OSes after its driver died.
- `rigger validate`'s advisory on processes left under the scratch root, and its wording.
- The handbook's paragraphs on the keeper and on `rigger status`, and the rigger-resume-a-run
  skill (`render_resume_a_run_skill`), which stay as they are.
- Reading each earlier dead driver's unit at a reap, which spec 150 decides.

## Landing order

1. THE FILE IS REGISTERED IN THE STORE and A KEEPER ITS DRIVER CANNOT HEAR APPENDS ITS LINES, in
   either order: `store_and_backup_bytes` reads the name, `tell_the_end` calls the appends, and
   `Keeper::left` is `None`, so nothing is appended yet. The appends land with their caller.
2. RIGGER STATUS PRINTS AND REMOVES THEM, after both: the take lands with its first taker, so no
   interim tree holds it uncalled.
3. THE KEEPER IS HANDED ITS FILE, after 2: a driver's keepers start appending once a taker exists.
4. RIGGER RESET --RUNS PRINTS AND REMOVES THEM, after 2, in either order with 3.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary, run `rigger setup` here, and commit the
   `.gitignore` line it appends in a commit of its own.
