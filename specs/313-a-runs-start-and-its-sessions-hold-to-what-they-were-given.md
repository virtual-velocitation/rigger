# 313: A run's start and its sessions hold to what they were given

## Goal

Three small things go wrong around a run's start and the sessions it launches, each seen in a
real run and each still in the code. An agent told to write in its own scratch is refused there
by its own session. A run started again on an item it kept builds from a spec text older than
the one it was given. A relaunch after two dead drivers leaves the first one's processes
running. Each is closed.

## What exists today

- A session is launched with `--permission-mode default` and `--permission-prompts none`
  (`crates/rigger-driver/src/driver/mod.rs:396`, `:398`), so whatever would prompt is denied.
  Rigger's own write guard admits the session's folder and its scratch (`write_roots`,
  `crates/rigger-driver/src/driver/claude_code.rs:2247`), but nothing in the launch
  (`build_args`, `claude_code.rs:2299`) tells the session that its scratch is a folder it may
  write in. With `RIGGER_TMPDIR` set to a folder outside the project, the session's Write tool
  is refused in the agent's own scratch (seen in the spec 304 run on 29 Dec 2026). A shell
  command writes there.
- `rigger run` reads the criteria and the critiqued text from the spec file in the main
  checkout (`load_criteria`, `src/cli/run.rs:1288`). An item kept from an earlier start is
  reused untouched (`RunBranchSetup::Reused`, `run.rs:820`), and an agent is pointed at the
  item tree's copy of the spec where it has one
  (`crates/rigger-conductor/src/conductor/prompt_context.rs:545`). A spec amended on the base
  after the item was cut reaches the item only when a person commits it there
  (`crates/rigger-domain/src/docs.rs:1112`).
- A driver's record holds one service-manager unit, its own (`cgroup`,
  `src/cli/relaunch.rs:179`). A relaunch reads the unit of the record it found
  (`recorded_cgroup`, `relaunch.rs:207`) and then writes its own over it (`keep`,
  `relaunch.rs:353`). Its reaps end what is left in that one unit and hold apart, as a service
  manager's, a process in any other (`held_apart`, `crates/rigger-process/src/reap.rs:794`).
  Where two drivers died in a row, what the first left is held apart and left running. A spec
  for this was written as spec 150 and lost in an unrelated landing (its text is at commit
  `4d57a2f438`).

## Constraints

- A session is allowed nothing more than its own scratch. Its folder, its tools and what
  rigger's write guard refuses are unchanged.
- Editing a criterion of a live run's spec still orphans the run.
- A relaunch takes over the units of the dead drivers whose record it found, whatever run they
  drove, as it takes over the one today. No process is ended that a reap would not end today in
  such a unit, and a process in a unit no such record names is still held apart and named. A
  unit that no longer exists is dropped from the record.
- Linux alone is where a driver records a unit. Elsewhere a relaunch behaves as today.
- No new kind of record is added.

## Done when

- [ ] With the scratch root set to a folder outside the project, an agent's session writes a
  file in its own scratch with its file-writing tool, and is still refused a write in any other
  folder outside its own.
- [ ] `rigger run` on an item it reuses or is about to cut, where the item's copy of the spec
  and the text it was given differ, refuses to start, names the item and the spec, and says the
  two must be made the same and how. For an item about to be cut, its copy is the spec at the
  commit it is cut from, and the how names that ref. Where they are the same, or the item holds
  no copy, it starts as today. A
  relaunch rigger makes of a run already going (a release, an answer, an adoption, a login)
  starts as today and says the difference in one line. The handbook's steps for amending a spec
  mid-run say that the amendment goes on the run's branch and in the main checkout alike.
- [ ] Where two drivers died one after the other, the next driver's reaps end what each of
  them left in the unit it recorded, and hold apart only a process in a unit neither recorded.

## Out

- Bringing the base's commits, or a spec's newer text, into a reused item by itself.
- A mark that ties the saved archive of old runs to the log that wrote it.
- What a keeper prints after its driver died.
- Any agent host other than the one rigger launches today.
