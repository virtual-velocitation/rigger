# 316: A reset judges an item by what its run landed, and a reject's re-plan survives a hold

## Goal

Three faults of clean-up and of a held run are closed, and one question is answered.
`rigger reset --runs` deletes an item whose later commits only undo work its base already
took, though the undo is on no base. It keeps an item whose run landed as a squash once the
base has changed the same lines again: the work list reports fifteen landed items kept as
"not on main" on 31 December, by which of two causes it does not say. And a re-plan that a plan review's reject asked for is never made when a person
holds the run before it launches: after the release the next round reviews the unchanged
plan. The question was whether a reset on a log restored from an older copy can remove an
item a newer record would have kept.

## What exists today

- `rigger reset --runs` deletes an item on the answer of `item_landed`
  (`src/cli/mod.rs:5145`). The item's last run must be done on a base that resolves. Then a
  landing a person recorded by hand frees the item where it gained no commit since (`:5160`),
  and of any other item git is asked whether its tip is on the base (`on_the_base`, `:5166`).
- `on_the_base` (`crates/rigger-worktree-git/src/worktree.rs:4955`) answers yes where the tip
  is in the base's history or where merging it changes nothing. It reads the base as it is
  now and knows nothing of where the run began. Its own test table holds that a run which
  only deletes a file the landed run added, or only restores a line it changed, reads as on
  the base, and that a squash landing whose lines the base then rewrote reads as not.
- `landed_since` (`worktree.rs:5270`) asks the same of all the base was since the run's start
  commit, and answers the first as not there and the second as there. Only `rigger watch`
  asks it (`src/cli/merged.rs:56`), to record a landing it finds. `item_landed` leaves that
  record aside, since it speaks for the run's pieces and not for the whole item (`:5142`).
- Spec 311 left the undo case out by name: "An item whose commits only undo part of work its
  base took as a squash, where no landing is on record or the commits were made before it
  was recorded. Reset judges such an item by git as today."
- On a log restored from an older copy, read in the code and not run: the base, the tip, the
  tree and whether a driver is alive are read from git and the machine, not the log. So an
  older log can remove an item with unlanded work only where git already says the work is on
  the base, which is the undo case above, and it can remove the item of a newer run that has
  committed nothing. A landing recorded by hand frees an item with no question to git, and
  the commits made since are read from the branch's own log (`gained_since`).
- A plan review's round re-plans only for a reject its own call recorded. `plan_critique_loop`
  (`crates/rigger-conductor/src/conductor/planning.rs:238`) holds that reject in memory
  (`:283`): "a round entered from the log carries none, so it re-plans nothing."
- A re-plan parks before its request is written where a person holds the run and the driver
  was started to adopt it, as `rigger release` starts one (`HeldDriver::spawn`,
  `crates/rigger-conductor/src/held.rs:275`). The reject is on the log as a `UnitFailed` of
  the gate; no record says a re-plan is owed. The same is lost where a driver dies between
  the reject and the request, and where a re-plan was requested and never ended.
- The test `a_plan_critique_round_re_entered_in_a_later_process_opens_with_the_logged_reject`
  (`crates/rigger-conductor/src/conductor/tests.rs:54987`) holds today's behaviour: a parked
  re-plan, a round entered again, and a review told the plan is unchanged.

## Constraints

- A reset deletes an item only where git shows that the base took what the item's last run
  made, or a person recorded its landing by hand and the item gained no commit since. The
  record `rigger watch` makes frees no item.
- An item whose tip is in its base's history is landed, as today: an item left with no
  change is let go.
- An item a reset keeps is named with why, in git's words where git answered.
- Whether a reject is owed a re-plan is read from the log. Nothing held in memory is this,
  and no new kind of record is added.
- A gate a person resumed after it stopped on a defect of the spec re-plans as it does today.
- A project whose driver records no spawn re-plans as it does today.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] `rigger reset --runs` judges an item whose tip is not in its base's history by what the
  base took since the item's last run began (`item_landed`, `landed_since`), not by the base
  as it is now. It keeps an item whose commits since a squash landing only undo work the
  base took, naming why, and it deletes an item whose squash landing the base has since
  rewritten. This criterion owns what a reset asks of git about an item; a landing recorded
  by hand is read as today. A test proves each at the reset, with a run that only deletes a
  file its landed run added, one that only restores a line, and a squash whose lines the base
  then changed, and that an item git cannot tell of is kept and named.
- [ ] A round of a plan review that is entered from the log re-plans before it reviews, where
  the reject it answers is on the log and no re-plan for it has ended (`plan_critique_loop`,
  `re_plan`). This criterion owns when a round entered from the log re-plans. The test
  `a_plan_critique_round_re_entered_in_a_later_process_opens_with_the_logged_reject` is
  rewritten to it. A test proves it for a re-plan that parked on a person's hold before its
  request was written, for a driver that ended between the reject and the request, and for a
  re-plan that was requested and never ended, and that a round whose re-plan ended is not
  re-planned again.

## Out

- A squash landing git cannot tell of, where the pull request's merge of the base changed the
  run's own lines or the lines beside them. A landing recorded by hand frees it, as today.
- A run begun before landings were recorded, whose landing is refused for good.
- Reading a pull request's merged state.
- An item of a newer run that has committed nothing, removed by a reset on an older log.
- The unit branches a later start sweeps.
