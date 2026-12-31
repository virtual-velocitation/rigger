# 311: A landing on record is what every command goes by

## Goal

Spec 218 put on record when a done run's work reached its base, found by rigger or said by an
orchestrator where git cannot show it. `rigger status` reads that record for its landing line
and for nothing else. Its release-ready lines, the console and `rigger reset --runs` each still
ask git by a rule of their own, so a run that landed through a fix on its pull request is
offered for release for good and its item is never cleaned up. Those three read the record.

## What exists today

- A landing on record names the run, the base and the base's commit then (`Landed`,
  `crates/rigger-domain/src/run/landing.rs:53`), and whoever said it where that was not rigger
  (`Found`, `landing.rs:61`). `run::landing::of` (`landing.rs:195`) is the read `rigger status`
  prints its landing line from.
- Where git cannot show a landing, as after a fix made on the pull request alone, `rigger
  status` says "cannot tell yet" (`src/cli/observe.rs:660`) and an orchestrator records the
  landing by hand (`docs/architecture.md:408`).
- The release-ready lines of `rigger status` are left out when git shows the work on the base
  (`landings.merged`, `src/cli/observe.rs:456`; `release_ready_lines`, `observe.rs:732`, at
  `:742`). The dashboard asks the same (`src/cli/dashboard.rs:298`). Neither reads the record,
  so both go on offering the pull request of a run whose landing was recorded by hand.
- `rigger reset --runs` deletes an item when `item_landed` says so (`src/cli/hygiene.rs:1433`).
  `item_landed` (`src/cli/mod.rs:4975`) asks `on_the_base` (`mod.rs:4989`;
  `crates/rigger-worktree-git/src/worktree.rs:4948`), which is true when a merge of the item
  into the base changes nothing. It does not read the record, so it keeps an item whose landing
  was recorded by hand.
- A run's start sweep keeps a `rigger-wt-` tree that git has on an item branch and says so
  (`src/cli/mod.rs:4737`). The leftover scan (`scan_residue`, `mod.rs:5002`, at `:5017`) does
  not read that: `rigger validate` (`src/cli/validate.rs:738`) lists such a tree as a "worktree
  with no live unit" (`mod.rs:5316`) under the hint that the next run reclaims it or that it can
  be removed directly (`mod.rs:5389`). No form of `rigger reset` prints that list.

## Constraints

- A landing is recorded as spec 218 says and by whom it says. No new kind of record is added.
- A landing on record speaks for the whole item as its branch stood when the landing was
  recorded: a run's pull request is cut from that branch.
- Reset still deletes an item only when its last run is done, its tree is clean and no process
  holds it, and still names each item it keeps and why.
- An item whose last run recorded no base, or a base that names an item, is kept as today,
  whatever a landing on record says.
- A run's start asks the same question of an item before it deletes an old piece's branch, and
  goes by the same answer as reset. Which trees the start sweep keeps is unchanged.
- Where no landing is on record for a run, each of these commands goes by what git shows, as
  today.

## Done when

- [ ] For a done run whose landing is on record, found by rigger or recorded by hand, `rigger
  status` prints no release-ready lines and the console offers none. A done run with no landing
  on record that git does not show on its base reads as release-ready, as today.
- [ ] Where the landing of an item's last run is on record, `rigger reset --runs` deletes the
  item as it deletes one git shows on the base. Where the item's branch holds a commit made
  after that landing was recorded, reset keeps the item and names it with that reason.
- [ ] `rigger validate` does not list a `rigger-wt-` tree that git has on an item branch as a
  worktree with no live unit, and prints no hint to remove it. It names such a tree as the
  start sweep names it.

## Out

- An item whose commits only undo part of work its base took as a squash, where no landing is
  on record or the commits were made before it was recorded. Reset judges such an item by git
  as today.
- Finding more squash landings from git alone. Where git cannot tell, the landing is recorded
  by hand, as today.
- Recording a landing from the pull request's state at the hosting service.
- Bringing a spec amendment made on the base into an item a later run reuses.
- The review tree of a parked gate.
