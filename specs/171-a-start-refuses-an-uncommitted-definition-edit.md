# 171 - a start refuses an uncommitted definition edit

## Goal

After spec 167 a run reads its definition from its item's tree, so an edit of a definition file left
uncommitted at the main checkout (the desk) reaches no run of that item, and a start drives the item
without it, saying nothing of the edit it leaves out.

This spec makes exactly these true, and nothing else:

1. A start in a repository, `--adopt` included, that passes the base refusals of spec 164's THE
   START step (5) refuses while `git status` at the desk lists a path of the workflow, a
   `.rigger/agents/*.md`, a `.rigger/instructions/*.md` other than its README, or a helper copy
   under `.claude/agents/` that the desk holds with bytes past git's clean filters the commit its
   item starts from does not hold, or has deleted where that commit holds it, naming each such
   path and that commit, with the item and its tree path for an existing item and the base for one
   cut from it, and saying to have the item start from a commit that carries the change or to undo
   it at the main checkout.
2. Such a start also refuses, naming what failed, when it cannot read that list, that commit or a
   listed path's bytes, a symbolic link at a listed path included.
3. A start (1) or (2) refuses makes no item.
4. An untracked or ignored helper copy holding the text `rigger setup` writes is no such path.

OUT: a desk edit of a file `definition_hash` does not fold (the docs overlay, a gate's script, the
seat, `.rigger/project.id`); a desk path `git status` does not list (one past a symbolic link, one
marked skip-worktree or assume-unchanged); a definition path the commit holds as a symbolic link,
the file it points to, and a desk file that replaces such a link with its text; a definition path
git lists in a case other than its pathspec's (a case-insensitive filesystem's `.rigger/Agents`);
`rigger critique`, `rigger gate` by hand and `rigger prime`, which read the desk.

## Design

**RELIES ON.**

| Spec | What spec 171 relies on | What spec 171 changes in it |
|---|---|---|
| 148 | a relaunch's output is in `.rigger/driver.out` (`DRIVER_OUTPUT_FILE`, `src/cli/relaunch.rs`), which `rigger status` and `rigger watch` name; a relaunch refused after the step lock empties its kept record | nothing |
| 163 | `item_tree_name(repo, item)` | nothing |
| 164 | THE START (3): the adoption refusal of a listed tree off the item; (5): the plan (`planned_run_branch_setup`: `Reused` for an existing item, `CreatedFromBase` from the base, `CreatedFromHead` from `HEAD`) and the base refusals, `refuse_when_base_unreachable` refusing a `CreatedFromHead` with no `HEAD`; (6): the item's tree at `<scratch>/<item_tree_name(main, item)>`, `main` the desk's main checkout as `discover` answers it (`Site::main_root`), a deleted tree added again there, `create` clearing a directory git does not list there (`clear_leftover_at`), and (6) refusing the item checked out at another path | nothing |
| 165 | its name refusals in (5), before the plan; ON ITS ITEM: `refuse_unless_on_branch`, which the adoption refusal calls at (3) and `anchor_run_branch` at (6), naming the tree's state and the switch | nothing |
| 167 | C1's `commit_definitions`, whose exempt tests all refuse at or before the base refusals of (5); THE CONFIGURATION: the tree's load drives the run, the desk's load the critic; C2's rows (4), (5) and (6), which refuse on THE KEY; THE DOCS: a live run takes an edit on its item with `--rebase-definition` | THE RE-PIN |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `definition_hash` (`:171`), `load_instructions` (`:99`), `INSTRUCTIONS_README` (`:142`) | `crates/rigger-config-files/src/config_store.rs` | the files `definition_pathspecs` names |
| `WORKFLOW_FILE` (`:26`), `RIGGER_DIR` (`:22`) | `crates/rigger-domain/src/config.rs` | the workflow's pathspec |
| `HELPER_AGENTS` (`:65`), `HELPER_AGENTS_DIR` (`:78`), `resolved_helpers` (`:105`) | `crates/rigger-driver/src/hooks.rs` | the helper paths and their embedded text |
| `status_read` (`:4543`), `STATUS_Z` (`:4513`), `status_records` (`:1786`) | `crates/rigger-worktree-git/src/worktree.rs` | `uncommitted_files`' read |
| `object_id` (`Result<Option<String>, Error>`, fail closed, `:1893`) | `worktree.rs` | T, and T's blob at each path |

**CONSIDERED AND NOT USED.** Omitting ignored files: `RUNTIME_IGNORES` (`src/cli/setup.rs:436`)
ignores `.claude`, so an edited helper copy would pass unseen. A warning that goes on for a relaunch
by adoption of a reused item: the run would drive units under a definition the desk has since
changed without carrying the change, where the refusal drives none until the operator commits or
undoes it. Joining `uncommitted_rigger_advisory` (`src/cli/validate.rs:653`): it reads all of
`.rigger`, only tracked edits, and only advises. A recipe per tree state: each is wrong in a state
that reaches the refusal. Copying the desk's file into {tree} copies nothing for a deletion, so the
start refuses again, and reverts {item}'s own change and {tree}'s uncommitted edit at that path; one
chosen from the plan commits onto another branch in a {tree} off {item}, stages in no worktree of
{item} at a directory git does not list, and adds no tree for {item} checked out elsewhere; a
`--base` naming the desk's commit carries every desk commit the base lacks. Reading {tree}'s state
first to choose one: it repeats spec 165's `refuse_unless_on_branch` and spec 164's (6) checks,
which the next start reaches once the edit is committed or undone.

**THE REFUSAL, decided here.** `uncommitted_files(dir, pathspecs) -> Result<Vec<UncommittedFile>,
Error>` (new, `worktree.rs`, with `UncommittedFile { path, untracked, blob: Option<String> }`) is
one `status_read(dir, ["--untracked-files=all", "--ignored=traditional", "--no-renames"],
pathspecs)`: each path once, in git's order, `untracked` when every status record of the path is
`??` or `!!`. `--no-renames` turns rename and copy detection off whatever `status.renames` says, so
a staged rename lists its deleted source and its added destination, and a copy's unchanged source is
no edit. A warning beside the records is an error naming it. `status_read` (`:4543`) decodes git's
standard output with `String::from_utf8_lossy` (`:4551`) and keeps no bytes, so `StatusRead`
(`:4523`) gains `stdout: Vec<u8>`, that output as git gave it, beside `records`, which its five
callers (`commit_refusal`, `own_commits_refusals`, `path_is_dirty`, `tracked_changes`,
`uncommitted_paths`) go on reading. `uncommitted_files` splits `stdout` at NUL, each field one
record under `--no-renames`, and checks each record's path bytes (past its `XY `) with
`std::str::from_utf8` before the `None` rule below: a record failing it is an error naming the path,
shown through `String::from_utf8_lossy`, never a path with a `None` blob; once every record passes,
`records` holds those bytes unchanged and `status_records` reads it. `definition_pathspecs()` names
paths under both `.rigger` and `.claude`, so the read's common prefix is the root and git opens no
absent directory: on git 2.43.0 a read over the whole list in a tree with no `.rigger/agents`,
`.rigger/instructions` or `.claude` lists the workflow alone and warns nothing, where one glob over
an absent directory alone warns `could not open directory`, as `status_read`'s doc says. A listed
path gets `None` exactly when no file stands at it in the desk's worktree (`symlink_metadata`
answers not-found), whatever its records say; every other gets its blob id from one `git hash-object
-- <paths>`, through the clean filters and `core.autocrlf`; a symbolic link (whose target `git
hash-object` would hash, where `git add` stores the link's text) is an error naming it, and a path
git cannot hash is an error naming it in git's words.

`definition_pathspecs() -> Vec<String>` (new, `src/cli/mod.rs`) names what `definition_hash` folds:
`.rigger/workflow.yml`, `:(glob).rigger/agents/*.md` with `:(exclude).rigger/agents/.md`,
`:(glob).rigger/instructions/*.md` with `:(exclude).rigger/instructions/README.md` and
`:(exclude).rigger/instructions/.md`, and `.claude/agents/<file>` per `HELPER_AGENTS`, each built
from its constant (`agents` has none and is the one literal, as in `definition_hash`). A `:(glob)`
`*` matches a file named `.md`, which `definition_hash` and the instruction loader skip
(`Path::extension` is `None`, `config_store.rs:119`, `:194`), so the two `.md` excludes keep it out.

`refuse_an_uncommitted_definition(repo, item, tree, cmd, base, planned) -> Res` (new,
`src/cli/mod.rs`), `tree` the path (6) answers, `<scratch>/<item_tree_name(main, item)>`, runs last
in (5), after the base refusals, on every plan, `--adopt` included, so a refused start makes no
item. T is `object_id(repo, "{r}^{commit}")`, `r` being `refs/heads/{item}` for `Reused`, `base` for
`CreatedFromBase` and `HEAD` for `CreatedFromHead`; `refuse_when_base_unreachable` refuses before it
when neither the base nor `HEAD` resolves, so T resolves on every plan that reaches it, and a T that
does not is a failed read. A listed path P is an edit T would not carry when its blob and
`object_id(repo, "{T}:{P}")` differ, one present and the other absent included; a helper path whose
`untracked` holds and whose raw bytes, no filter applied, match its `HELPER_AGENTS` text byte for
byte (what `rigger setup` writes, and what `resolved_helpers` gives a tree holding no copy) is no
edit, whatever T holds; a tracked copy is compared as any path is. The compare is byte-exact past
the clean filters on purpose: a definition reaches a run by commit or, on `Reused`, as {tree}'s
working file (spec 167's Corner), so an edit the pin's canonical text (`canonical_definition_text`)
ignores refuses too. Any failed read refuses, naming it.

Otherwise the refusal prints its plan's line below, `{paths}` every such path in git's order. It
says the main checkout's uncommitted definition edit is not in T and gives one instruction, with no
command, that holds whatever state {tree} is in: the next start passes this refusal once T carries
the desk's bytes at each listed path, a deletion included, or once `git status` lists none of them;
undoing an untracked path deletes it.

| Plan | Line |
|---|---|
| `Reused` | `{cmd}: the main checkout's uncommitted definition edit of {paths} is not in {item} at {T}, whose tree path is {tree}, and the run reads its definitions from {item}: bring the change onto {item} or undo it at the main checkout` |
| `CreatedFromHead` | `{cmd}: the main checkout's uncommitted definition edit of {paths} is not in HEAD at {T}, which {item} starts from, and the run reads its definitions from {item}: commit the change at the main checkout or undo it there` |
| `CreatedFromBase` | `{cmd}: the main checkout's uncommitted definition edit of {paths} is not in {base} at {T}, which {item} starts from, and the run reads its definitions from {item}: start from a commit that carries the change or undo it at the main checkout` |

**THE RE-PIN, decided here.** Spec 167's criterion-2 rows (4), (5) and (6) start with a desk edit of
`.rigger/workflow.yml` their item's start commit lacks, so they refuse here first, naming that path,
with no item made in (5), where they refused on THE KEY; this spec's landing re-pins them, and this
spec owns them from then on.

**THE TESTS, decided here.** A test whose desk holds, at a start, a definition edit its item's start
commit lacks, other than THE RE-PIN's three rows, commits it at the desk before that start or, where
its point is that the run reads the item's copy and not the desk's, undoes it there, its outcome
unchanged.

**THE DOCS, decided here.** The refusal's line names its own remedy, an instruction with no command;
`skills/rigger-resume-a-run/SKILL.md` stays, saying a refusal names its own remedy, and spec 167's
quick start already says to commit what `rigger setup` writes under `.rigger/`. `status_read`'s doc
names every caller, `uncommitted_files` and `tracked_changes` included, and `StatusRead`'s says
`records` is git's standard output as lossy text and `stdout` its bytes as git gave them.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the criterion OWNS. No new event type, config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls: `uncommitted_files`,
  `definition_pathspecs` and the refusal land in the one criterion with the call.
- An operator line the criterion adds that `tests/prompt_surface_sweep.rs` qualifies takes its
  `ALLOW_LIST` entry in it.

## Done when

- [ ] a test proves A START REFUSES AN UNCOMMITTED DEFINITION EDIT. An `uncommitted_files` table in
  `worktree.rs`: a modified, a staged, an untracked and an ignored file each listed once, the
  untracked and ignored ones alone `untracked`; a deleted tracked file with `None`; a staged `git
  mv` listing both paths; a copy under `status.renames=copies` listing its destination alone; a path
  outside the pathspecs unlisted; `definition_pathspecs()` over a tree holding the workflow alone
  listing it with no warning, and one glob over an absent directory alone an error naming git's
  warning; a link, dangling or not, and (on Unix, unless the effective uid is 0) an unreadable
  directory under a pathspec and a modified tracked agent with mode 000 each an error naming it, the
  last in git's words; (on Linux, where a file name may hold any bytes) an untracked
  `.rigger/agents/<non-UTF-8>.md` an error naming it, shown lossily, never listed with `None`. A
  table in `src/cli/mod.rs`: for each edit of a fixture project (the workflow, a top-level and a
  nested agent, a nested instruction (`.rigger/instructions/sub/x.md`), an agent `.txt`, an agent
  and an instruction each named `.md`, an instruction, the instructions README, a helper copy,
  another `.claude/agents` file, a seat file, `notes.txt`), `definition_hash` over its files and
  helpers moves exactly when `uncommitted_files` over `definition_pathspecs()` lists the path. In
  `tests/cli.rs`, each a `CreatedFromHead` start (no `origin`, no `--base`) unless named: a
  desk-modified workflow, an untracked agent, an agent ignored by a `.rigger/` line in the file
  `core.excludesFile` names, a staged rename of an agent (naming both paths), an instruction
  committed and then deleted at the desk, an edited helper copy `rigger setup` wrote (ignored by its
  `.claude` line) and a committed helper copy edited, or edited back to its embedded text, each
  refuse a start without `--adopt` with the `CreatedFromHead` line naming the path and T, making no
  item, and the desk-modified workflow committed at the main checkout then passes; a
  `CreatedFromBase` start (`--base` naming a commit without the edit) refuses with that plan's line
  naming the base and T, making no item, and passes with `--base` naming a commit that carries the
  edit; an untracked instruction that is a symbolic link to `notes.txt` refuses naming the link,
  making no item; a reused item, an `--adopt` relaunch and a reused item whose tree directory was
  deleted each refuse with the `Reused` line naming the path, T, the item and its tree; for the
  reused item, the edit committed onto the item in its tree then passes, as does the edit undone at
  the main checkout; setup's untouched helper copies, the instructions README and `notes.txt` refuse
  nothing, nor, in a project that commits `.claude/settings.json` (so `write_gitignore_entries`,
  `src/cli/setup.rs:474`, writes no `.claude` line), an untracked helper copy holding its embedded
  text; there a helper copy committed with other text and edited back at the desk to its embedded
  text still refuses. Spec 167's criterion-2 rows (4), (5) and (6) refuse here first, naming
  `.rigger/workflow.yml`, with no item made in (5), and every other existing test passes on this
  tree, outcomes unchanged. This criterion OWNS `uncommitted_files`, `UncommittedFile`,
  `StatusRead`'s `stdout`, `definition_pathspecs`, `refuse_an_uncommitted_definition` and its call,
  their `ALLOW_LIST` entries, the tests THE TESTS names, these rows, and spec 167's rows (4) to (6)
  from its landing.

## Notes

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| spec 167's `a_start_drives_its_items_configuration_and_keeps_one_scratch_root`, rows (4), (5) and (6) (`tests/cli.rs`) | each refuses on THE KEY, (5)'s item made from `Y` | each refuses here first naming `.rigger/workflow.yml`, no item made in (5) (THE RE-PIN) |
| that table's other rows; the tests spec 167's C1 commits or exempts and its C2 commits onto an item | commit their definitions before each start, or refuse at or before the base refusals of (5) | unchanged, but a test THE TESTS names, which commits or undoes its desk edit, outcome unchanged |
| `uncommitted_paths`', `tracked_changes`', `path_is_dirty`'s, `commit_refusal`'s and `own_commits_refusals`' tests (`worktree.rs`), whose functions read `StatusRead`'s `records` alone; the `definition_hash` and `load_instructions` tests; `a_run_halts_on_a_helper_copy_changed_mid_run`, `a_run_reads_its_helpers_from_the_run_branch_it_checks_out`, `every_launch_of_a_run_defines_the_helpers_from_the_items_copies` (as spec 164 names and re-pins them) | | unchanged, but a test THE TESTS names |
| `tests/prompt_surface_sweep.rs`'s `ALLOW_LIST` | | the refusal's lines come |

**Corners.**

- Existing data: `scaffold_project` writes the model guidance file (`SCAFFOLD_MODEL_GUIDANCE`) again
  where a project deleted it, as `write_seed_agents` (`src/cli/setup.rs:312`) writes each seed agent
  the workflow names that no project agent defines, and the next start refuses naming each until it
  is committed or deleted again.
- An untracked or ignored desk helper copy holding its embedded text passes whatever T holds, an
  item's own committed copy included, so setup's untouched copies never refuse; an edited one
  refuses until T carries it or it is undone; once a refreshed binary changes the embedded text, an
  older setup copy refuses until deleted (setup writes the new text) or committed.
- A desk edit whose blob T holds passes; a committed desk definition the item lacks passes, and
  reaches a run once committed onto its item, as spec 167 decides.
- A refused relaunch by adoption (`rigger status`, `rigger prime`, `rigger release`, the login
  entry) empties its kept record and leaves its refusal in `.rigger/driver.out`, which `rigger
  status` and `rigger watch` name (spec 148); the operator follows its line and relaunches by
  hand.
- Concurrent: a desk edit made after the refusal's read reaches no run of the item (spec 167), and a
  `HEAD` or base moved between (5) and (6) starts the item from the commit (6) resolves; the next
  start judges the desk against it.
- A `Reused` tree's own uncommitted definition edit is spec 167's: the run loads it, and this
  compare (the desk's bytes against T's) does not judge it, so a desk edit copied uncommitted into
  {tree} still refuses, T lacking it.
- A start without `--adopt` whose {tree} git lists off {item}, detached or on another branch (an
  `--adopt` one refuses at spec 164's (3) first), gets the `Reused` line, which holds there; once
  the change is on {item} or undone, the next start reaches spec 165's `refuse_unless_on_branch`,
  which names the tree's state and the switch.
- A directory at {tree} git does not list gets the `Reused` line, {tree} being the path (6)
  answers; once the change is on {item} or undone, the next start reaches (6), where spec 164's
  `create` clears it (`clear_leftover_at`) and adds the item's tree.
- {item} checked out at another path, the desk included, gets the `Reused` line, which holds there;
  once the change is on {item} or undone, the next start reaches (6), which refuses naming that
  checkout.
- Once T carries the change, a run already started takes it as spec 167 decides, with
  `--rebase-definition`.
- A definition path past a symbolic link at the desk (`.claude` a link) and one marked skip-worktree
  or assume-unchanged are not listed (git 2.43.0, checked live) and pass; neither reaches a run,
  which reads the item's tree, and only the start's critic reads the second, as `rigger critique`
  would.
- Line endings: `git hash-object` applies `core.autocrlf` and the clean filters but not `git add`'s
  rule that keeps CRLF where the index's blob at that path holds a CR, so such a path can refuse
  where `git add` would store T's blob; undoing it at the main checkout ends that refusal, which
  this spec accepts.

## Landing order

C1 alone, after specs 163, 164, 165 and 167.

## Before launch (operator)

1. Specs 163, 164, 165 and 167 are landed and installed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned, and push.

## After landing (operator)

1. With nothing under the definition paths uncommitted at the desk, `git pull --ff-only`, `cargo
   install`, then `rigger setup`, and commit or delete what it wrote under `.rigger/`.
