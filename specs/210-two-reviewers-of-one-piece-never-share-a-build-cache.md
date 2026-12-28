# 210: Two reviewers of one piece never share a build cache

## Goal

Two reviewers of one piece, reviewing at once, are handed the same build cache. With a build tool
that judges an artifact fresh by file time, one reviewer's test command then runs the binary the
other built and reports a result for code it never compiled. Each reviewer builds into a cache of
its own.

## What exists today

- A review spawn's build cache is chosen by role alone (`crates/rigger-conductor/src/conductor/review.rs:114`):
  every lens, the adversary and the adjudicator of a piece get the piece's review cache,
  `review-target-<slug>` (`UNIT_REVIEW_CACHE_PREFIX`, `crates/rigger-domain/src/spawn.rs:89`).
- The lenses of one review run at once, and their prompt tells them to build into that cache
  (`REVIEWER_BUILD_CACHE`, `crates/rigger-conductor/src/prompt_surface.rs:177`).
- Met twice on 2026-12-27 in this project: a lens's probe test, written to fail, passed because
  the run used the binary the other lens had just built. Both times the lens noticed and rebuilt.

## Constraints

- A reviewer's cache stays apart from the cache the piece's gates use, as today.
- Whatever removes a piece's review cache today removes every reviewer's cache with it. Nothing
  rigger writes is left without that removal.
- No command, flag or config key is added, and no build tool is named.
- The mechanism is the builder's.

## Done when

- [ ] Two reviewers of one piece that run at once are each handed a build cache no other reviewer
  of that piece is handed, and the piece's review cache holds both.
- [ ] The sentence a reviewer's prompt carries about its build cache says the cache is that
  reviewer's own.

## Out

- The cache a piece's builder and its gates share.
- What a reviewer does inside its own cache.
