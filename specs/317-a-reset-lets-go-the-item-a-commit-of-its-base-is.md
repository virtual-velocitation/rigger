# 317: A reset lets go the item a commit of its base is

## Goal

`rigger reset --runs` keeps items that landed and can delete an item that holds work found on
no base. Both come from the one question it asks of git: is the item's tip on the base as
the base stands now.

- Measured on 31 Dec on three landed items of one clone: the items of specs 315 and 307 were
  kept as "not on main", and the item of spec 312 read as landed only until main next changed
  its lines. Each was squashed onto main from a pull request whose head was the item's tip.
  The item of 315 stopped reading as on main 26 minutes after its squash and that of 307 after
  40, when later commits of main rewrote lines the squash had written. Earlier the same day a
  reset kept 15 landed items this way.
- An item whose later commits only undo work its base already took reads as on the base, since
  merging it changes nothing. A reset deletes it, and the undo is on no base.

## What exists today

- `item_landed` (`src/cli/mod.rs:5185`) judges an item for `reap_item`
  (`src/cli/hygiene.rs:1537`) and for the sweep at a run's start (`reap_dead_run_branch`,
  `src/cli/mod.rs:5091`). The item's last run must have recorded a base that resolves and
  must be done. Then a landing of that run a person recorded by hand speaks for the item
  where it gained no commit since (`:5200`). Of any other item git is asked `on_the_base`
  (`:5206`), and an item that fails is kept as "not on <base>" (`:5213`).
- `on_the_base` (`crates/rigger-worktree-git/src/worktree.rs:5119`) holds where the tip is in
  the base's history or merging the tip into the base changes nothing. `item_landed` is its
  only caller outside tests.
- A landing `rigger watch` found speaks for what the run's pieces landed, and `item_landed`
  leaves git to answer for it. Of the three measured items it was found for 315 alone.
- The table in `on_the_base_reads_the_base_as_it_is_and_landed_since_all_it_was_since_the_item_left`
  (`worktree.rs:12136`) holds the shapes: its rows "a second run that only deletes a file the
  landed run added", "only restores a line" and "undoes all" read as on the base.

## Constraints

- THE QUESTION, decided here so no piece has to. With T the item's tip and B the commit its
  recorded base resolves to, the item has landed where T is in B's history, or where both
  hold:
  - A commit of the base is the item. Some commit C on B's first-parent line that T's
    history lacks, with first parent P, has another tree than P, and git's merge of T into P
    has no conflict and gives exactly C's tree.
  - The item took back nothing C's parent held. For each commit Y on the item's own line
    (the first-parent commits of T that B's history lacks, T aside): where git's merge of Y
    into T, over the commit where Y left the base, has no conflict and changes T, the tip
    lacks work Y held. Call the merged tree T+. Git's merge of T+ into P, over the merge base
    of P and T, must have no conflict and must give another tree than C's.
- The search for C reads the base's first-parent commits oldest first, skips a commit that
  changes a path the item did not change since it left the base, and stops at the first
  match. Skipping can lose a match and never makes one.
- An item that is kept says which of three it is: no commit of the base is the item as it
  stands; the base held work the item took back; or git cannot tell whether it did (the
  last merge above has a conflict).
- The base is judged at the one commit it resolved to when the judging began.
- The question reads git alone. It needs no start of the run and no landing on record, so it
  judges an item of a run begun before landings were recorded like any other.
- A landing a person recorded by hand speaks first, as today, and what `item_landed` asks of
  the run's records does not change.
- The sweep at a run's start goes by the same answer, since it calls `item_landed`.
- `on_the_base` goes with its last caller. Its table keeps its rows for `landed_since`.
- A file an item added and dropped again before it landed does not keep it: the squash lacks
  the file, so putting it back changes the merge. A file dropped after the landing keeps it.
- On a log restored from an older copy the item is judged as it stands in git now. Where a
  later run left commits no commit of the base is, the item is kept. Where a later run was
  begun and left no commit, the item holds nothing its base lacks and may go.
- Judging writes nothing, so a reset that ends before it deletes judges again from git.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] `item_landed` asks git THE QUESTION in place of `on_the_base`, through one new function
  beside it in `worktree.rs` that answers which of four it is: landed, no commit of the base
  is the item, the base held work it took back, or git cannot tell. Landed as one piece,
  because the function's only caller is `item_landed`. This criterion owns what a reset and
  the sweep at a run's start ask of git about an item. A table test of the function proves
  landed for: a squash; that squash once the base rewrote its lines; a squash made after the
  base moved past the item's last merge of it; a squash carrying fixes committed on the item
  at its landing; a rebase of several commits; the second of two squashes of one item; and
  an item that dropped, before its squash, a file it had added. It proves kept, with which
  answer, for: a commit made after the squash that deletes a file the squash added, that
  restores a line, and that undoes all of it; that deletion followed by a second squash of
  later work of the item; an item whose work never reached the base; an item with no change
  beside an empty commit of the base; and a squash carrying a fix the item never held.
  Tests of `rigger reset --runs` on real repositories prove that it deletes an item squashed
  onto a base that then rewrote its lines, with no landing on record; that it keeps an item
  holding an undo made after its squash; and that on a log lacking the item's newest run it
  keeps an item holding that run's unlanded commit.

## Out

- An item that merged its base again after it landed and holds nothing more: kept.
- An undo that itself landed in a later squash of its own: kept.
- An item whose commits add up to no change: kept, where today it is deleted.
- A squash carrying a change the item never held: kept. A landing recorded by hand lets each
  of these four go, as today.
- Reading a pull request's merged state.
- What `rigger status` and `rigger watch` say of a landing: they go by the pieces' commits,
  so status may say a landing was not found of an item a reset lets go.
- A forge whose squash is not git's own merge: such an item is kept.
