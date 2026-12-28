# 208: The git interface reads git's state, not its wording

## Goal

rigger decides what happened in a commit, a merge and a cherry-pick by looking for English phrases
in what git prints. A newer git, or a git set to another language, words them differently, and
rigger then takes another branch without saying so. It reads each state from git itself.

## What exists today

- `crates/rigger-worktree-git/src/worktree.rs` branches on these phrases in git's output: "nothing
  to commit" (`:554`, `:833`, `:1284`), "not possible to fast-forward" (`:1326`), "would be
  overwritten by merge" (`:1334`, and `:2143`, which also reads the list of files under it),
  "previous cherry-pick is now empty" (`:1505`, `:1544`), "could not apply" and "after resolving the
  conflicts" (`:1528`, `:1529`).
- Tests that carried git's wording were changed to ask git at test time when git 2.56 reworded some
  of it. The production branches were left.

## Constraints

- What rigger does in each state does not change, and a person is still told which files a merge
  would overwrite.
- No event type is added (`.rigger/gates/content.sh:27`).
- The mechanism is the builder's: an exit status, a plumbing command, a ref git keeps while an
  operation is under way.

## Done when

- [ ] No branch of the git interface depends on a phrase git prints.
  - Each state above is decided without reading git's messages: nothing to commit, a merge that
    cannot fast-forward, files a merge would overwrite and which they are, an empty cherry-pick, and
    a cherry-pick stopped on a conflict.
  - A test drives each state with git's messages in another language and gets the outcome it gets
    in English.

## Out

- Git's wording quoted to a person as git gave it.
- The gate scripts under `.rigger/gates/`.
