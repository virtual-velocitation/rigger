# 257: An OS's, a code host's, a build tool's and a store's facts live in its adapter

## Goal

rigger is to run on any OS and beside any build tool, code host or store. What is specific to one of them belongs in
its adapter, behind an interface, and nowhere else. At `e9a26832da` that is not so. Outside the adapters, 24 places
that a reading of the tree listed, and 8 more that it missed, type such a word, and so do 27 lines of `src/` that name
a store where spec 255 leaves them:

- The command line branches on the OS (`src/cli/mod.rs:737`, `src/cli/critique.rs:365`), and so does the code store
  (`crates/rigger-code-store/src/sync_dir.rs:29`, `published.rs:69`).
- The command line runs one code host's program and reads its answer (`mod.rs:4390`), and the domain names it
  (`crates/rigger-domain/src/watch.rs:252`, `ledger.rs:1576`).
- The directories of build caches are called after one build tool (`crates/rigger-domain/src/spawn.rs:47`,
  `crates/rigger-domain/src/worktree.rs:241`).
- The domain holds one store's variable (`spawn.rs:1127`), and its rendered pages the names of two stores and three
  OSes (`crates/rigger-domain/src/docs.rs:384`, `:1580`).
- The command line's help types both stores' names (`src/main.rs:590`).

The promise: each of these facts is in one adapter, and the build fails the next time such a word is typed outside it.

## What exists today

- **Who may name whom.** An interface that others call is the domain's, and only the root builds an adapter (spec
  256).
- **The guards there are.** `tests/boundary_audit.rs` derives the adapters from the tree and holds who names one (spec
  256), and a store's to the store's home in the root, `src/cli/store.rs` and `src/cli/store/` (spec 255). And
  `literal_outside` (`tests/common/source_audit.rs:77`) keeps `/proc`, `HOME` and a shell to one file each. None reads
  for a `cfg` on an OS, or for a tool's or a store's word.
- **Two interfaces that are nearly there.** `watch_poll` is already handed what reads the CI, as a closure that
  answers `watch::CiProbe`. `DocsContext` already carries into the rendered pages a fact that is an adapter's
  (`push_start_command`).
- **The command that opens a pull request** is written in the domain. `RunState::release_ready` works out the head
  branch, trims `origin/` from the base and types GitHub's command. Its caller says by a `HandOver` how the run is
  landed.
- `SpawnRequest::cargo_target_dir` (`spawn.rs:858`) is written and no code reads it.

## Design

### The guard

**One rule is added to `tests/boundary_audit.rs`: an adapter's words stay in it.** It is a table. A row names a
family, the pattern of its words, which files it reads and the family's home. A word found outside its home fails the
suite, by file, word and the line the word itself is typed on.

| Family | Words | Reads | Home | Lands with |
|---|---|---|---|---|
| OS | `unix`, `windows`, `target_os` or `target_family` in a condition; `std::os`, `std::env::consts`; in a text, `Linux`, `macOS`, `Windows`, `systemd` | all | `crates/rigger-os/` | 1 |
| Code host | in a text, `gh` as a word, `api.github.com` | all | `crates/rigger-worktree/src/github.rs` | 2 |
| Build tool | `cargo` in small letters, `CARGO_TARGET` | all | `crates/rigger-worktree/src/retired_names.rs`, `scaffold/` | 3 |
| Store | `sqlite`, `kurrent`, in any case | all | `crates/rigger-persistence/`, `crates/rigger-graph/`, `src/cli/store.rs`, `src/cli/store/` | 4 for `crates/`, 5 for `src/` |

- It reads names and text literals of production code, by the tokens the audit has (`ProductionFile::tokens`), and not
  comments or tests, as the scans beside it do. It reads each text that code embeds with `include_str!` as part of the
  file that embeds it, and the files under `scaffold/`. So "all" is `src/`, `crates/*/src/`, those texts and
  `scaffold/`.
- It reads what a literal says and not how it is typed, so a word after an escape such as `\n` is seen. In a literal
  of many lines it names the word's line, not the literal's first.
- A condition on an OS is one in a `cfg`, a `cfg!`, the first argument of a `cfg_attr`, and what stands before `=>` in
  an arm of `cfg_select!`. An arm's body is read as any other code. `std::os` and `std::env::consts` are found in a
  grouped import too, `use std::{os::unix::fs::MetadataExt, io};`.
- A home is where the family's facts are, not a list of exceptions. The tool's second is the template set a Rust
  project chooses. The store's are its two adapters and the one place of the root that chooses between stores. No row
  has a list of files that may break it, and none may be added.
- The compiler does the rest. Each constant exists in its adapter alone.
- The dependency `memmap2` joins `SOLE_HOLDERS` as `rigger-os`'s, so no other manifest needs a table for an OS.

### The OS, the code host, the build tool, the store

**Two questions of a file go to `rigger-os`**, in `file_facts`. `read_by_others(path)` answers how others can read the
file and what closes it, both in words (`mode 644`, `chmod 600 <path>`), and nothing where no one else can, the file
cannot be read, or the OS does not say. `changed_at(path)` answers when a file came to hold what it holds. The command
line keeps its sentence, and puts those words in it.

**The code store's two per-OS parts go to `rigger-os` too**: making a directory's entries durable (`dir_sync`) and
mapping a file (`mapped_file`). `rigger-os` is the one home of an OS's facts, and that a crate is itself an adapter
makes no second one. `rigger-code-store` may then depend on `rigger-os` in `deny.toml`, for a technical facility, as
spec 256 allows. What `mapped_file` answers is a type of `rigger-os`, so no other crate names `memmap2`. Both modules
have the lane condition of what they replace. Mapping stays `unsafe` to call, and the reason that it is sound stays
with `Published`, which knows that a published file is never written.

**What CI says is asked of a reader.** The domain owns the interface beside its answer, `watch::CiProbe`: `CiReader`,
whose one question is what CI says of a commit of a repository. `rigger-worktree` holds the one that asks GitHub,
since that crate already knows a repository and its remote; 90 lines are no crate. The command line keeps finding the
run branch's tip and that there is no remote. `CiProbe::Red` carries how to read the failed checks' logs, and the
watch prints it where `Signal::CiRed`'s line has it today, so the line does not change.

**The command that opens a pull request is the code host's.** It comes in through `HandOver`: `HandOver::PullRequest`
carries the words, a value that takes a base and a head and gives the command. It is plain data, a line with a place
for each, so a `HandOver` is still copied and compared. The domain goes on working out the head branch, trimming
`origin/` and writing the `git push` line, which is git's. What asks only how a run is landed (`matters.rs:358`) asks
by the case and not by the words. GitHub's words stand beside its reader, in `crates/rigger-worktree/src/github.rs`,
and the root hands them on:

- `hand_over` (`src/cli/mod.rs:435`) and `cmd_dash` (`src/cli/dashboard.rs:341`) answer with them.
- `Release::unasked` (`crates/rigger-servers/src/dash.rs:1063`) takes them as an argument, and so does `route`, its
  one caller in production code. So `rigger-servers` types none and needs no dependency for them.

**A build cache is called a build cache.** The shared one is the directory `build-cache` and a unit's is
`build-cache-<slug>`. `target`, `cargo-target` and `cargo-target-<slug>` are names an older rigger or a build tool
gave a cache. `retired_names` holds them and the directories a walk for a stray store passes over, and it is the one
answer to "is this entry a cache, and whose" (`unit_scratch_slug` moves there, since only the walks ask). Every walk
that reports, measures, passes over or removes a cache asks it, so an old name is treated as the new one is:

- `rigger reset --build-cache` and the end of a run take the shared cache under either name, and the remains of either
  that a stopped removal left. Each is taken by itself, under the lock that lies beside it (`<name>.lock`): a free one
  is removed and a busy one is left, whichever name it has. `target` is removed at a run's end without a lock, as
  today.
- A unit's cache of the old name goes with the unit's tree, with its store fence.
- Starting a run removes the old-named caches of its units, live ones included, once it has ended what an earlier
  driver left running, since it builds in the new ones. Each counts in the number the start prints (`reclaimed N
  orphaned scratch entries`). The cache of a tree git keeps stays, as its tree does.
- Every other command spares the old-named cache of a live unit. An older driver may be at work in it.

`rigger reset --build-cache` answers for each shared cache with the line it has today for that case: on stdout what it
reclaimed, on stderr that the cache is in use. The new name comes first. It is asked whether it stands or not, as
today, and the old one only where it stands. The command ends with the worse of the two: 1 where either is busy, and 0
otherwise.

`review-target-<slug>`, a unit's review cache, names no build tool and keeps its name.

The field `cargo_target_dir` is removed, since nothing reads it. A record that has it is read as before.

**The store's variable is the store's.** `CONN_ENV` moves to `rigger_persistence::eventstore`, a path that names no
store. The names a workflow may not declare under `build.env` are the domain's own (`RESERVED_ENV`) and those the
adapters read, which `BuildEnv::declared` is handed. `config_store::load` and `load_with_gate_requirements` take them
as an argument, beside the one spec 256 adds, and the root hands them to `parse_template_set`
(`src/cli/setup.rs:2357`) too, so a template set that declares one is refused before anything is written. So no caller
can leave them out, and the refusal says what it says today, for a name in any case of its letters. The conductor
checks the domain's names alone, since the configuration it is given was loaded.

### The texts

**Renderers stay where they are, and the words are handed in.** `DocsContext` gains the words of the store and of the
OS, from constants in those two adapters, each the same on every OS. `rigger docs --check` finds every committed page
as it was. `events.db` and rigger's other files are rigger's own names, and stay in the text.

**The store's words in `src/`.** After spec 255, which takes the questions, their refusals and the kinds' names into
the store's home, these stand outside it:

| What it is | Places |
|---|---|
| A text an operator reads | `src/main.rs:518`, `:590` to `:593`, `src/cli/critique.rs:215` |
| The name of the graph adapter's module, `contextgraph::sqlite` | `src/contextgraph/mod.rs:17`, `src/cli/mod.rs:17`, `:604`, `hygiene.rs:1107`, `:1109`, `:1110`, `:1113`, `:1115`, `setup.rs:12`, `:1337`, `:1342`, `:1459`, `:1460`, `:1511`, `:1515`, `:1524`, `:1561`, `:1626` |
| The name of the module that opens a store's file, `rigger::sqlite` | `src/lib.rs:238`, `hygiene.rs:1177`, `setup.rs:1557` |

- **A text takes the words.** `USAGE_TEXT` gets a place for each, and one function fills them, which `usage`,
  `usage_entry` and `usage_options` read. The values of `--eventstore`, there and in the refusal of `rigger critique`,
  come from the one table of the kinds' names in the home, and `sqlite:<path>` from what the home reads in
  `store.conn`. What a server's kind is called in prose, and its variable, are the adapter's constants. What is
  printed does not change.
- **The graph adapter's module is called `projector`**, for what it holds, so `rigger::contextgraph::projector` is its
  path. The name of the file changes with it.
- **`rigger::sqlite` goes.** Both of its callers outside the home say how long the graph's compaction waited.
  `projector` hands on `truncate_bound` for them, and the home names the opener in `rigger_persistence`.

### What an operator sees that is new

Everything printed or written is the same, byte for byte, but for this:

- New build caches are called `build-cache`. The first build after the update is a cold one.
- `rigger help` no longer names `gh` for `watch`: a CI that cannot be read is noted, whichever reader it has.

### Corners

- **A run in flight across the update.** Its records are read as before. Its units build cold once, and the relaunch
  removes their old caches first, so the disk never holds both. An older rigger reading a new request finds no
  `cargo_target_dir` and reads it as empty, as it may today.
- **Lanes and OSes.** `--no-default-features` and the core lane build. Windows has answers for `read_by_others`
  (nothing) and `changed_at` (the time of the last write), as today.
- **Tests** may spell a tool's, a store's or an OS's words. Those of several crates take GitHub's pull request command
  from one shared fixture.

Why not otherwise:

- *A scan for each word, in a file of its own, as for `/proc`.* One table says it all, and a family is one row.
- *A clippy list in place of the table.* It can refuse a path, and neither a literal nor a `cfg`.
- *A second interface for the pull request's command.* Nothing outside is asked for it. It is a value.
- *Reading only texts in `src/`.* A store's word in a name would then pass.
- *Keeping the old directory names.* They are wrong for every project that is not Rust, and the cost of the change is
  one cold build.

## Constraints

- No command, flag, key, event type or crate is added. One field of an event is no longer written.
- A criterion that only moves code changes no assertion of a test but a path. Text that is to stay is held by the
  tests that hold it today.
- Each criterion leaves every gate green alone. Hyphens, not em dashes.

## Done when

Landing order: 1 to 5. The first brings the rule with the OS's row, and the second to the fourth each bring their
family's, which they leave with no finding. They need the first alone. The fourth's row reads `crates/`. The fifth
widens it to `src/` and needs the fourth.

- [ ] No production code outside `rigger-os` asks which OS it is on, and the suite fails where some does
  (`warn_if_conn_file_is_exposed`, `changed_at`, `sync_dir`, `Published`, `SOLE_HOLDERS`). This criterion OWNS the new
  rule of `tests/boundary_audit.rs` with its OS row, `file_facts`, `dir_sync` and `mapped_file` in
  `crates/rigger-os/src`, the OS words of `DocsContext` and the change to `deny.toml` and `SOLE_HOLDERS`. The cases of
  the rule stand in one table, over a small tree. Reported, by file and line: a `cfg`, a `cfg!`, a `cfg_attr` and an
  arm of `cfg_select!` on an OS; a path in `std::os` and one in `std::env::consts`, each plain and in a grouped `use
  std::{..}`; a word in a literal, one that follows `\n`, one on a later line of a long literal, at its own line; and
  one in an embedded text. Not reported: the same in the home, in a comment and in a test, a method called `windows`,
  a `.windows(2)` in the body of a `cfg_select!` arm, and a `cfg_attr` on a feature. Tests beside `file_facts` hold a
  file its group alone can read, one that others alone can, one that neither can, which are today's cases of
  `conn_file_is_group_or_other_readable`, a missing one, and the time of a file written earlier and moved in. The
  tests of the code store and of the docs pass with no change but paths, and `rigger docs --check` is clean.
- [ ] What CI says of a commit is asked through an interface, whose one implementation is GitHub's reader, and the
  command that opens a pull request is handed in (`run_tip_ci`, `ci_probe_from_gh_read`, `ci_probe_from_check_runs`,
  `CiProbe`, `CiRed`, `HandOver`, `release_ready`, `Release::unasked`, `hand_over`, `cmd_dash`). This criterion OWNS
  `CiReader`, `crates/rigger-worktree/src/github.rs`, the words a red check is answered with, those of
  `HandOver::PullRequest` and the three places that answer it, the entry of `watch` in `USAGE_TEXT`, and the guard's
  row for a code host. The tests that read GitHub's answers move with the reader, unchanged. A test beside
  `watch::detect` holds, with a reader that is not GitHub's, that the line of a red check prints that reader's words,
  and one holds GitHub's line as it is today. A test beside `release_ready` holds that a hand-over whose words are not
  GitHub's prints those words, with the head and the trimmed base in them, after the same `git push` line.
  `release_ready_handoff_surfaces_on_status_for_a_done_run` in `tests/cli.rs`, `tests/dash_release_ready.rs` and
  `tests/run_landing_periphery.rs` change no expected text. The rule's table gains: `gh` in a command, `gh` after `\n`
  and `api.github.com`, reported; `through`, a link to `github.com` and the home, not.
- [ ] A build cache is named for what it is, and one of an older name is found wherever a new one is
  (`UNIT_CACHE_PREFIX`, `SHARED_BUILD_CACHE_NAME`, `shared_build_cache_guard_path`, `unit_scratch_slug`,
  `scratch_siblings`, `reclaim_shared_build_cache`, `reclaim_run_scratch`, `reclaim_orphans_at_start`,
  `cargo_target_dir`). This criterion OWNS the names, `crates/rigger-worktree/src/retired_names.rs`, the removal of
  the field and the guard's row for a build tool. Tests in tables, each row once under the new name and once under the
  old, hold: a dead unit's cache is reported, measured and removed; a live unit's is spared by `rigger reset
  --build-cache` and `rigger validate`; a unit's goes with its tree, its fence too; the shared one is removed under
  its own lock, and left while a build holds that lock; what a stopped removal left is removed; a walk for stray
  stores enters neither. Through the built binary, `rigger reset --build-cache` with both shared caches standing holds
  what is left, the lines and the exit status: both free, the new one busy and the old one free, the old one busy and
  the new one free, and both busy. One holds that a run's start removes a live unit's old-named cache, counts it in
  the line it prints and keeps the new one, and keeps that of a tree git keeps. One reads a recorded request that has
  the field. The rule's table gains: `cargo-target` and `CARGO_TARGET_DIR`, reported; `CARGO_PKG_VERSION`,
  `review-target-`, the home and a file under `scaffold/`, not.
- [ ] No crate but the store's adapters types a store's word (`CONN_ENV`, `RESERVED_ENV`, `BuildEnv::declared`,
  `parse_template_set`, `config_store::load`, `load_with_gate_requirements`, `DocsContext`, `EPISODE_MOVE`). This
  criterion OWNS the variable's home, the names handed to `BuildEnv::declared` and to the two loads, what
  `parse_template_set` hands on, the store's words in the rendered texts, and the guard's row for a store, which reads
  `crates/`. `KURRENTDB_CONN` keeps its row in the shared table `REFUSED_DECLARATIONS`, whose readers hand the name
  in, so `rigger init` and `rigger setup` still refuse a template set that declares it before anything is written. The
  tests beside `BuildEnv` gain a name handed in, in two cases of its letters, and one that is not handed in, which is
  accepted. A test through the built binary holds that `rigger validate` refuses `KURRENTDB_CONN` under `build.env` in
  today's words. `rigger docs --check` is clean. The rule's table gains: `KURRENTDB_CONN` and `SQLite` in a literal
  and a name that holds `sqlite`, reported; `sql`, `current` and each of the two adapters, not.
- [ ] No file of `src/` but those of the store's home types a store's word (`USAGE_TEXT`, `usage_entry`,
  `usage_options`, `cmd_critique`, `truncate_bound`). This criterion OWNS the places the Design lists, each other one
  that stands in `src/` at launch, found by the row itself, the rename of the graph adapter's module with the paths
  that name it, the end of `rigger::sqlite`, and the widening of the store's row to `src/`. A test through the built
  binary, written before the words move, holds the four passages of `rigger help` that name a store, the same of
  `rigger help run` and `rigger help reset`, and the refusal of `rigger critique` with no spec. The tests of the graph
  and of its rebuild change nothing but paths. The rule's table gains: a store's word in a literal and in a name in a
  file of `src/cli/`, reported; the same in `src/cli/store.rs` and in `src/cli/store/`, not.

## Notes

- **This lands after specs 256 and 255.** The first changes the same audit, the same loads, `deny.toml` and the lane
  condition of `sync_dir`. The second makes the store's home in the root, and its one table of the kinds' names.
  `CiReader` is the domain's, as spec 256 asks. Their checks hold who names whom. This one holds which words stand
  where, and they share no list.
- Lines are cited as they stand on the main line at `e9a26832da`, before specs 256 and 255 are built. The named item
  decides.
- The pages of `docs/` and this repository's own `.rigger/` name the tools this project uses. The guard does not read
  them, but for the texts the binary embeds.

## Out

- **The agent host's facts**, which are spec 258's: its login variables, two of which `RESERVED_ENV` goes on holding
  until then, its tools, its failures, its hooks, its files, its models and its name in code and texts.
- The places in `src/cli/` that branch on the store, which are spec 255's.
- Renaming a crate, and the other names that misstate contents, `xml_text.rs`'s place among them.
- Moving the renderers of documents out of the domain.
- A comment that names a tool or an OS where the code beside it no longer does. Those beside what this moves are put
  right with it.
