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
- `Work::altered_in` (`worktree.rs:5362`) already asks whether a commit holds any part of
  some work, by merging the work's undoing into it.
- A landing `rigger watch` found speaks for what the run's pieces landed, and `item_landed`
  leaves git to answer for it. Of the three measured items it was found for 315 alone.
- The table in `on_the_base_reads_the_base_as_it_is_and_landed_since_all_it_was_since_the_item_left`
  (`worktree.rs:12136`) holds the shapes. Its fixture makes nearly every commit in one second.

## Constraints

- THE QUESTION, decided here so no piece has to. With T the item's tip and B the commit its
  recorded base resolves to, the item has landed where T is in B's history, or where both
  hold:
  - A commit of the base, made after the tip, is the item. Some commit C on B's first-parent
    line that T's history lacks, with first parent P, has another tree than P; has a
    committer date later than T's; and git's merge of T into P has no conflict and gives
    exactly C's tree. The commits are tried oldest first, and the first match ends the
    search.
  - The base as it stands holds nothing the item took back. The item's own line is the
    first-parent commits of T, T aside, back to the first that is on B's first-parent line;
    call that one N. It is walked whether or not B's history holds those commits, since a
    base that took an earlier state by a merge commit holds them. Git merges each such
    commit Y into T over N, taking T's side where the two conflict inside a file, and going
    on with the tree git writes where a conflict remains (a file one changed and the other
    deleted). Where that tree is T's, Y asks nothing. Where it is another, it holds work the
    item took back, and git's merge of T into B over that tree must have no conflict and
    must change nothing in B.
- No commit of the base that would match is passed over, the squash onto a file the base
  renamed included. A commit that changes no path that T or a commit of its own line
  changed against its first parent, the base's renames of those paths followed, cannot be
  the item and is not merged, so the merges asked do not grow with what the base gained
  elsewhere. The difference between N's tree and T's is not that list: it lacks a path the
  item changed and put back. One command judges an item once, however many of its branches
  ask.
- A commit of the base dated in the same second as the tip, or earlier, is no match. The
  dates are committer dates. Tests step the dates of the commits they make.
- An item that is kept says which of three it is: no commit of the base made after its tip
  is the item; the base holds work the item took back; or git cannot tell whether it does
  (the last merge above has a conflict).
- An item that gained commits after a landing a person recorded keeps today's sentence, and
  a landing a person recorded speaks first, as today. What `item_landed` asks of the run's
  records does not change.
- Where git refuses a merge it is asked for, as an older git may the taking of one side, the
  item is kept in git's words, as every answer git gives in place of one is today.
- The base is judged at the one commit it resolved to when the judging began.
- The question reads git alone. It needs no start of the run and no landing on record, so it
  judges an item of a run begun before landings were recorded like any other.
- The sweep at a run's start goes by the same answer, since it calls `item_landed`.
- `on_the_base` goes with its last caller. Its table keeps its rows for `landed_since`.
- The merge that finds what the item took back is the one `Work::altered_in` begins with,
  used again and not written a second time.
- On a log restored from an older copy the item is judged as it stands in git now. Where a
  later run left commits no commit of the base is, the item is kept. Where a later run was
  begun and left no commit, the item holds nothing its base lacks and may go.
- Judging writes nothing, so a reset that ends before it deletes judges again from git.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] `item_landed` asks git THE QUESTION in place of `on_the_base`, through one new function
  beside it in `worktree.rs` that answers which of four it is: landed, or one of the three
  kept answers. Landed as one piece, because the function's only caller is `item_landed`.
  This criterion owns what a reset and the sweep at a run's start ask of git about an item.
  A table test of the function, its dates stepped, proves landed for: a squash; that squash
  once the base rewrote its lines; a squash made after the base moved past the item's last
  merge of it; a squash carrying fixes committed on the item at its landing; a squash onto a
  file the base had renamed; a rebase of several commits that touch separate files; the
  second of two squashes of one item; two squashes with a merge of the base between them,
  the second carrying a drop, once with other work and once with the drop alone; an item that
  added a file, dropped it and added it again before
  its only squash, where the base later deleted the file; and an item that, before its only
  squash, dropped a file it had added, rewrote a line of its own, or edited and then deleted
  a file the base had. It proves kept as "no commit of the base made after its tip is the
  item" for: a commit made after the squash that deletes a file the squash added, that
  restores a line, and that undoes all of it; a third run that undoes only the second of two
  squashed runs; a file added again after its deletion landed; an item whose work never
  reached the base; an item with no change beside an empty commit of the base; a squash carrying a fix
  the item never held; and a squash dated in the tip's own second and one second before it,
  beside one a second after that lands. It proves kept as "the base holds work the item took
  back" for: a deletion followed by a second squash of later work; one commit adding two
  files, the base dropping one, and the item dropping both before a second squash of other
  work; that shape with a rewritten line in place of the dropped file, so the commit
  conflicts with the tip; two pull requests squashed after the item dropped what the second
  brought; those two where the base took the second by a merge commit; and three states of
  an item made before the base took the first two by merge commits. It proves kept as "git cannot tell" for an item that changed a line and put
  it back before its only squash, where the base then rewrote the line. Tests of
  `rigger reset --runs` on real repositories, their dates stepped, prove that it deletes an
  item squashed onto a base that then rewrote its lines, with no landing on record; that it
  keeps an item holding an undo made after its squash; and that on a log lacking the item's
  newest run it keeps an item holding that run's unlanded commit.

## Out

- Shapes that are kept though nothing in them is lost. Each is deleted today, at least while
  the base leaves the item's other lines alone:
  - an item that merged its base again after it landed and holds nothing more;
  - an undo that itself landed in a later squash of its own, where the item had not merged
    its base before it made the undo, so that git's merge of the tip leaves the undone work
    in place and no commit matches;
  - an item whose commits add up to no change;
  - a squash carrying a change the item never held;
  - a rebase whose commits change one line twice;
  - an item that changed a line and put it back before its only squash, where the base then
    rewrote the line;
  - a squash dated in the tip's second or before it, as where the forge's clock and the
    clone's disagree.
  - an item that merged its base while the base held a file the base then took out, and was
    squashed, where the base later put the file back.
- An undo that landed, where the base then wrote the undone work again by its own hand: kept
  as "the base holds work the item took back", and kept today too.
- What frees a kept item that landed. A landing recorded by hand does, as today, for a run
  begun since landings were recorded. For an earlier run rigger takes no such record: the
  person who knows the item landed removes its tree and its branch with git, and the reset's
  line names the item.
- Unlanded work a reset lets go, where today it is kept. In each the item's last commit was
  made before the base took the two earlier states it reverses, and neither trees nor dates
  tell it from an item that landed once and whose base then changed the same thing by its
  own hand:
  - an item adds a file, drops it and adds it again, and the base then takes the add and
    the drop, the drop by a rebase or a commit by hand, since a squash cannot land it;
  - an item sets a line, sets it again and puts it back to the first, and the base then
    takes the two earlier states, by a rebase or by a squash whose conflict was settled on
    the forge;
  - an item changes a line, then the line beside it, and puts the second back, and the base
    then takes the two earlier states the same way.
  The reset's line prints the tip, and `git branch` restores it until git prunes the commit.
- Reading a pull request's merged state.
- What `rigger status` and `rigger watch` say of a landing: they go by the pieces' commits,
  so status may say a landing was not found of an item a reset lets go.
- A forge whose squash is not git's own merge: such an item is kept.
