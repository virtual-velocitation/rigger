# 231: A new project that is not rigger

## Goal

A person sets rigger up in a project of their own: another language, one local repository, no
remote. Setup puts nothing in the project's git hooks. A wrong key in the workflow is answered with
the keys that are right. A question waiting for an answer is said by `rigger status`. A finished run
hands over commands that work without a remote. A criterion is never called too long.

This serves "The declared process is enforced, whatever it is" and "One record" (`docs/vision.md`).

## What exists today

Seen in a small Node project built end to end, and read in the code.

- `rigger setup` writes the docs pre-commit hook into every repository (`install_precommit_hook`,
  `src/cli/setup.rs:706`, called at :975). The hook (`precommit_block`, `src/cli/mod.rs:6426`)
  is for rigger's own repository: it refuses a commit whose tracked skills and handbook pages differ
  from a fresh render. Elsewhere none is tracked, yet each commit runs a `rigger` found under
  `$CARGO_TARGET_DIR` or `./target` before the one on `PATH`, renders every document, and is
  refused when that binary is too old to check.
- An unknown workflow key is reported as `gates.test.command: unknown key`. The parser's own error
  names the accepted keys and `parse_yaml_naming_unknown_keys` drops them
  (`crates/rigger-domain/src/config.rs:115-119`).
- `rigger status` said "Nothing needs a human right now" while `rigger owed` and `rigger watch`
  showed an open question about the run's spec. The list is the `dock` of
  `crates/rigger-console/src/console/mod.rs:129`, which knows a question only through a piece that
  waits for it. This question held no piece.
- A done run prints `git push origin ...` and `gh pr create ...` whatever the repository has
  (`release_ready`, `crates/rigger-domain/src/ledger.rs:1233`). `rigger watch` prints "CI not read:
  gh api failed: ... no git remotes found" (`run_tip_ci`, `src/cli/mod.rs:4182`).
- A start given no base takes `origin/main` (`resolve_run_base`, `src/cli/mod.rs:403`). Where that
  does not resolve the run is cut from `HEAD`, but `origin/main` is still recorded as its base, so
  the hand-over names a `main` that may not exist and the work is never found landed.
- `rigger validate` calls a criterion over-long when its first line passes 240 characters
  (`MAX_CRITERION_LEN`, `crates/rigger-domain/src/spec.rs:192`, read at :281). The same words
  wrapped over two lines pass. Its reason, a planner that copies the text badly, is gone: a unit is
  paired by the criterion's id (`PLAN_PAIRING`, `crates/rigger-conductor/src/prompt_surface.rs:40`).

## Constraints

**The hook follows the documents.** Setup installs the docs hook only where the worktree it runs in
tracks at least one path of `rendered_docs`, asked of git's index at the top of that worktree, where
git runs the hook. Where git cannot answer, setup fails in git's words and leaves the hook as it was.

**An installed hook is taken back.** Where nothing is tracked, setup removes the block an earlier
setup wrote and says so. What stands outside the block stays byte for byte. A file left with only
its shebang line is deleted. A hooks directory outside the repository, as a `core.hooksPath` can
name, may serve other projects: setup removes nothing there.

**The parser's list is the list.** The keys named with an unknown key are the ones the parser gives
for that place, never a list kept beside it. The key's dotted path stays first and unchanged. A
retired key may be among them; using one is refused with its own reason, as today.

**One list of what needs a person.** The open questions join the `dock`, so `rigger status`, its
status line and the console page keep saying the same thing. They are the questions
`open_about_run` answers. One that a listed piece already waits on is not listed again. Each reads
as `questions::one_line` writes it. An open question makes the status line's last word `needs-you`,
as any entry but a hold does. How the page's fold matches a question to the spec is the builder's.

**The base a start names.** Where neither `--base` nor `RIGGER_BASE` is given and `origin/main`
does not resolve, the base recorded and handed over is the branch the main checkout is on. The run
is still cut from `HEAD`, with today's checks. A checkout on no branch, or on a run's own
`rigger/item/` branch, records what it records today.

**No remote is a way to work, not a fault.** A repository with no remote at all is asked of git
where the hand-over and the CI reading are made, and nothing is configured. One with any remote is
treated as today. `ledger.rs` stays pure: its caller tells it.

**In rigger's own repository** the documents are tracked, `origin/main` resolves and there is a
remote, so the hook, the base, the hand-over and the CI reading stay as they are. Three things
change there: the keys named with an unknown key, the open questions `rigger status` and the page
list, and the length advisory, which is gone. Nothing takes its place and no other lint changes.

**Tests.** The binary is run in a fresh git repository with no remote, with no `cargo` on `PATH`. A
test that pins what this spec changes changes with it or goes; none is written to a message's
wording. No flag, command, config key or event type is added.

## Done when

- [ ] `rigger setup` leaves no docs hook in a repository that tracks none of rigger's rendered
  documents, and keeps it in one that does. `install_precommit_hook` and `compose_precommit_bytes`
  are this criterion's. Tests run setup and read the hooks directory: a fresh repository has no
  `pre-commit`; one with a hook of its own keeps it byte for byte; one an earlier setup wrote to
  loses the block, and the file too when nothing else was in it; a hooks directory outside the
  repository is not touched; a repository that tracks one rendered document gets the hook as it is
  today and still refuses a drifted commit; a second setup changes nothing in any of them.
- [ ] A workflow with an unknown key is refused with the key's path and every key accepted there.
  `parse_yaml_naming_unknown_keys` is this criterion's. A test runs `rigger validate` on a gate
  written with `command` and finds each field of `Gate` in the refusal; a table does the same at the
  document's root, in a stage and in a list entry, and for a key whose own name holds the parser's
  words.
- [ ] While a question about the run's spec is open, `rigger status`, its `--line` form and the
  console page say that a person is needed, and `rigger status` and the page name the question.
  `dock` is this criterion's. Tests record a question that holds no piece, then its answer, and read
  all three before and after; rows cover a question asked before the run started, one about another
  spec, one a listed piece waits on, which is listed once, and a run with no spec.
- [ ] A finished run in a repository with no remote hands over commands that land its work there.
  They are `git switch <base>` and `git merge <run branch>`, or the merge alone where the base is no
  local branch, with the base the constraints name. Landed as one piece, because the commands are
  right only with the right base. `release_ready`, `ReleaseReady::lines` and
  `resolve_run_base` are this criterion's. A test starts a run with no `--base` in a repository whose
  one branch is not `main`, finishes it, runs the printed commands as they stand, and finds the work
  on that branch, the landing in `rigger status` and the hand-over gone. The end of `rigger run`,
  `rigger status` and the dash's `/api/state` give the same commands. A repository with a remote is
  given the push and the pull request as today.
- [ ] `rigger watch` says nothing of CI in a repository with no remote and runs no `gh` there.
  `run_tip_ci` is this criterion's. A test's `gh` on `PATH` records its calls: none without a remote,
  and with one a CI that cannot be read is still said.
- [ ] `rigger validate <spec>` gives no advisory for a criterion's length. `ShapeRule::OverLong` and
  `MAX_CRITERION_LEN` are removed with their tests, and the skill and handbook page that list the
  rules by name are rendered again. A test validates one criterion as a single long line and gets
  no advisory for it.

## Out

- The wording this trial found wrong or missing: gate syntax in the scaffolded workflow, links to
  handbook pages a project lacks, `--base` in the help, what to commit. It is changed by hand.
- The names `cargo-target` and `cargo-target.lock` in rigger's own cache directory: nothing there
  needs cargo, and renaming them would strand the build caches in use.
- The hook's own search for a tree-built `rigger`, and a hand-over for a remote not on GitHub.
