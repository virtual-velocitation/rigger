# 208: The git interface reads git's state, not its wording

## Goal

rigger decides what happened in a commit, a merge and a cherry-pick by looking for English phrases
in what git prints. A newer git words them differently, and rigger then takes another branch without
saying so. It reads each state from git itself.

## What exists today

- `crates/rigger-worktree-git/src/worktree.rs` branches on these phrases in git's output: "nothing
  to commit" (`:554`, `:833`, `:1284`), "not possible to fast-forward" (`:1326`), "would be
  overwritten by merge" (`:1334`, and `:2143`, which also reads the list of files under it),
  "previous cherry-pick is now empty" (`:1505`, `:1544`), "could not apply" and "after resolving the
  conflicts" (`:1528`, `:1529`).
- Every production git command is built in one place, which sets `LC_ALL=C` so the phrases stay
  English on every host (`git_in`, `crates/rigger-process/src/subprocess.rs:223`). That holds the
  language, not the wording of a later git.
- Tests that carried git's wording were changed to ask git at test time when git 2.56 reworded some
  of it. The production branches were left.

## Constraints

- What rigger does in each state does not change, and a person is still told which files a merge
  would overwrite. `LC_ALL=C` stays.
- No event type is added (`.rigger/gates/content.sh:27`).
- The mechanism is the builder's: an exit status, a plumbing command, a ref git keeps while an
  operation is under way.

## Done when

- [ ] No branch of the git interface depends on a phrase git prints.
  - Each state above is decided without reading git's messages: nothing to commit, a merge that
    cannot fast-forward, files a merge would overwrite and which they are, an empty cherry-pick, and
    a cherry-pick stopped on a conflict.
  - "Nothing to commit" is the state in which the commit would record no change, whatever else the
    checkout holds: untracked files or unstaged edits beside it do not make it an error.
  - The tests of each state pass as they do today, and a test fails if the production code of the
    git interface holds one of the phrases above.

## Out

- Git's wording quoted to a person as git gave it.
- The gate scripts under `.rigger/gates/`.
