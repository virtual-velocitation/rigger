# 233: Rendered documents are checked where the tree is built

## Goal

Rigger's commit hook refuses a commit whose tracked rendered documents differ from a fresh render,
and it renders with whatever `rigger` it finds. A binary built from other sources proves nothing
about the tree being committed, and real work was refused on such a verdict in three ways. With the
scratch root set by hand, the hook missed the tree's build and judged with the installed binary:
three commits on 30 Dec 2026 and one on 31 Dec. On 31 Dec a clone's own build, made from an earlier
branch, refused a commit that touched one test and one gate script. And whenever main gains a change
to rendered text, every clone refuses hand commits until its installed binary is swapped, which
needs every live run paused; that forced one swap on 31 Dec.

After this, rigger puts no hook in a repository's commits, and `rigger setup` takes out the one an
earlier setup wrote. The documents are checked by the test gate and by CI, which build the tree they
judge, for every change to code or to the documents that reaches them.

This serves "The declared process is enforced, whatever it is" (`docs/vision.md`).

## What exists today

- `install_precommit_hook` (`src/cli/setup.rs`) writes the block `precommit_block` renders
  (`src/cli/mod.rs`), between two marker lines, through `compose_precommit_bytes`. Spec 231 installs
  it only where a path of `rendered_docs` is tracked, and otherwise takes the block back
  (`take_back_precommit_hook`, `without_precommit_block`).
- `committed_registry_docs_are_in_sync_with_a_fresh_render` checks the committed documents, as a unit
  test of the root package. The test gate (`.rigger/gates/test.sh`) runs it only for a change under
  `src/`. The templates are in `crates/rigger-domain/src/docs.rs`, so a change to them alone can pass
  every gate, and so can a hand edit of a document. CI runs the test once a week and never on a pull
  request.

## Constraints

**After spec 231.** This lands on 231 and keeps its take-back as it is, now run by every setup in a
repository, whatever is tracked: what stands outside the block stays byte for byte, a file left with
at most its shebang line is deleted, and a second setup changes nothing. As 231 has it, a hook that
lies outside the repository is not touched; a block there is deleted by hand.

**No condition is left.** Whether a document is tracked is no longer asked, and git's index is no
longer read for it. No hook is written, so no hooks directory is made.

**Setup clears it, a run does not.** A clone with the old hook keeps today's refusals, whatever
binary it has, until `rigger setup` is run there with a binary that has this. The worktrees of a run
share their repository's hook, so one setup there clears them all, from the next commit on.
`rigger run` leaves hooks alone: it is not what installed them. An older binary's setup writes the
block again, and the next setup with this one takes it out.

**What stays.** `rigger docs`, `rigger docs --check` with its line in the help, which an old hook
still asks for, and the drift failure of `rigger validate`.

**What this gives up.** A hand edit of a rendered document in a pull request that changes no code
starts no CI. Where no gate ran on it either, it is stopped only by `rigger validate`, by the weekly
CI run, or by the next change that runs the check. The author of that change then sees a red that is
not theirs, naming the document, and `rigger docs` and a commit of the result fix it.

**Every OS.** Removal uses the standard library's file calls and git's own answer for the hooks
directory, the same on Windows. The hook's shell text goes, so nothing here needs an interface.

No gate, CI job, command, event type or config key is added.

## Done when

- [ ] `rigger setup` writes no commit hook in any repository, and takes rigger's block out of one that
  has it. `install_precommit_hook`, `precommit_block`, `compose_precommit_bytes` and
  `tracks_a_rendered_doc` go, with whatever only they use, their tests, their messages and those
  messages' entries in `tests/prompt_surface_sweep.rs`; `take_back_precommit_hook` is what setup
  calls. Landed as one piece, because setup has one call that installs or takes back. Tests run setup
  in a repository that tracks a rendered document: with no hook, none is made; with an earlier
  setup's hook, the file goes and a commit of a drifted document that was refused goes through, in a
  linked worktree too; with a hook of the project's own after the block, that hook stays byte for
  byte and still runs. The tests of 231's take-back stay. Every text that says setup installs this
  hook, `docs/architecture-addendum-the-code-store.md` among them, is made true.
- [ ] A change that leaves a rendered document different from its render, or missing, fails the test
  gate, whether it changed a template in a crate or only the document. One that leaves it different
  also fails on a pull request that CI runs for. The check of the committed documents moves from the
  root package's unit tests to `tests/prompt_surface_sweep.rs`, which the gate already runs for every
  change to production code: it renders into an empty project with the built binary and compares each
  file. `selection` in `.rigger/gates/test.sh` picks that suite for a path under `skills/` or
  `docs/handbook/` too, proven by rows in the table of `tests/principle_gates_wiring.rs`. The CI job
  `install-nolock`, which already builds and runs the tree's binary, also runs its `docs --check`.
  Landed as one piece, because the CI step is configuration that no run can prove alone.

## Out

- Which paths start CI.
- `rigger validate` run by a binary older than the tree.
- Hooks of any other kind: the session hooks setup installs, and those of the project's own.
