# 263: Showing a part does not search for work the main line cannot hold

## Goal

`rigger graph --show` of a part is where a writer, a reviewer and a person are sent for what that part is for, and it
is slow. For `docs/architecture.md`, a file with accounts of four runs, it took 5.8 to 7.1 seconds and started 583 git
processes. For `tests/all.rs`, which has one pending account, it took 6.6 seconds and started 567. A lookup takes 0.3 to
0.5 second, and `--show` of a file with no account about 1.6.

Of the 583, 561 were asked for one run of seven pieces, and took 4.0 of 6.0 seconds. That run was not on the main line,
and no commit had come onto the main line since it began, so there was nothing to find. Every run in that state costs
as much again at each read of a file it changed.

The promise: of work the main line cannot have taken, told by the paths it changed, a show says so with no merge. Where
no commit came onto the main line since the work was made, it does not search at all. Every answer is the one given
today.

By the trace, the 583 become 51. These remain:

| Processes | Asked by |
|---|---|
| 2 | the open of the graph: what differs from the head's tree, and the untracked files |
| 2 | `names`: what the file was called before |
| 4 | `InRepo::brought`: the base's commit, once for each run searched |
| 22 | `brought`: whether this clone holds a piece's commit, once for each piece of the four runs |
| 7 | `places`: whether the main line's history holds a piece, once for each piece of the run |
| 14 | `places`: where a piece, and what it was made on, left the main line, twice for each piece of the run |

The count still grows, as it does today, with:

- the pieces of each run on record that answered about the part: the last three rows above;
- the accounts of the part, whose order is asked pair by pair;
- the runs on record, where a commit reached the file after its account landed: what each of their pieces changed, and
  whether one that has no known place may be there, which is asked with merges;
- the runs that no landing on record names and whose paths the main line did change, which are searched with merges;
- the bases those runs recorded, the names the file has had, and the corrections on record.

These stay as they are.

## What exists today

Lines are of `f03c53c95a`, in `crates/rigger-worktree/src/worktree.rs` where no other file is named.

- Where no landing on record names a piece, `Run::on_line` (`crates/rigger-domain/src/run/part_accounts.rs:1176`) asks
  for the whole run (`MainLine::brought`), which comes to `places` (`:5289`). For each piece that looks for the commit
  of the main line that took it: by history, as a squash (`taken_by`, `:5893`; `taken_unseen`, `:5907`), and as the
  piece alone, in the form each later piece of its run left it (`taken_alone`, `:5815`). Each step is a `merge-tree`, a
  `diff-tree` of its tree, or a commit written with `hash-object` for the next merge (`commit_of`, `:4889`).
- `first_holding` (`:5245`) passes over a commit until the main line has changed every path the work changes, since a
  path it left alone merges as it did. `taken_by` and `taken_unseen` ask merges before they come to that test
  (`lacking`, `:5231`), and `taken_alone` makes every later piece's form, whether or not any commit can pass it. The 561
  are these.
- `landed_since` (`:5136`) judges one piece of work and asks `lacking` of the base as it stands (`:5188`).

## Design

**Nothing since, nothing to find.** Each search ends by its own leaving point. The search for the work ends where no
commit came onto the main line since the piece's tip left it. The search for the piece alone ends where none came since
what the piece was made on left it, which may be earlier: a piece may merge the main line in before its tip.

**Paths first.** A commit of the main line lacks some work, and is told so with no merge, where one path the work changed
stands in that commit as it stood in the commit the work is merged over: a merge would put the work's version there. It
is asked of two things, and either settles it, since work is held only where all of it is:

- **A piece's own change**, of any commit. It is merged over what the piece was made on. What a later piece was made on
  is the earlier piece's commit, so a path its own run had changed before differs from it even where the main line never
  touched that path, and this alone does not settle such a piece.
- **The whole item**, of the base as it stands, where git names one commit alone as where the item left the base. A path
  that stands in the base as it stood there, and that the item leaves otherwise, was not taken. This settles a piece
  that only rewrote what its run had changed before. A path that a piece puts back is no change of the item's, and tells
  nothing. Of an earlier commit of the main line the whole item is NOT asked by paths: where a side branch was merged
  later, git merges over an older commit there, and may find the work held. Nor is it where git names more than one.

Where neither settles it, a merge does, as today.

**The one exception** holds wherever the rule is asked, in `taken_by` and `taken_unseen` as in `landed_since`. A path the
work added is asked of a merge where the commit holds, at a path that the commit the work is merged over lacks, a file
whose last name is the added file's. Git may follow a renamed directory and find the work there. That a file of that
name stands elsewhere in the commit the work is merged over does not matter.

**Where the rule is asked.** It answers in place of a merge wherever a yes or a no is all that is wanted: in `taken_by`,
`taken_unseen` and `landed_since`. The test on paths that `first_holding` has stays as it is, and so do the merges it
makes of a commit that passes, since which commit it asks next follows from what the last merge found. So `places` goes
on naming no commit for a squash made after the main line renamed the directory. `taken_by` asks whether the main line
held the work before only where some commit passes that test. `taken_unseen` asks of the base as it stands before it
walks the line, as today.

**The forms later pieces left.** A later piece's form is made from the one before it. It is not made only where no
commit can hold it and no later form that can be held rests on it. A commit can hold a form where it touches a path of
any change that makes the form up, and every path of the later piece's own change differs in it from what that piece
was made on. The changes that make a form up are those of the pieces up to and including that one, and what the run
merged in between them. Every commit since the piece left the main line is NOT the measure, and neither are those alone
that touch the later piece's own paths.

**No answer changes.** Which commit brought a piece, which account stands, each count and each "cannot tell" are those
of today, for the same records and a repository git can read.

**What keeps its merges.** `landed_since` still merges to learn what the work was made on, and to ask whether the base
may hold part of it.

**Who else gains.** Every caller of `brought`: a writer's launch, the emit guard, `rigger watch` as it records a landing,
and the peers lists. Every caller of `landed_since` has the rule on paths.

## Constraints

- No event type, command, flag, config key or dependency is added, and nothing is kept between two answers.
- No test holds a time. Which git commands a read starts is a behaviour.
- Nothing assumes a host, a store, a language or an operating system. Hyphens, not em dashes. Both feature lanes green.

## Out

Each is plan row R25's, and is decided by a measurement after this lands:

- git processes that live for a whole answer, and one line opened for each answer;
- merges made in batches;
- ancestry worked out from one read of the history;
- the read of the log before git is asked.

## Landing order

263 is built after spec 259, whose last piece moves `places` and `landed_since` to
`crates/rigger-worktree/src/main_line.rs`, and whose second moves the run of git and the reads of commits to `git.rs`
and `history.rs`. It is built before spec 261, which adds to this read questions that each ask where a run is. It shares
no function with 250, 252, 253 or 256.

It is one piece. `places` and `landed_since` ask the rule of one function, and the rule in `places` alone would leave two
answers to one question.

## Done when

- [ ] Work that the main line cannot have taken is told so with no merge (`places`, `taken_by`, `taken_unseen`,
  `taken_alone`, `lacking`, `landed_since`). This criterion OWNS the rule on paths, its exception, where each search ends,
  and which later forms are made. The test `work_the_main_line_cannot_have_taken_is_told_so_with_no_merge` in
  `tests/part_accounts_periphery.rs` holds, through the built binary traced by git (`traced_read`,
  `tests/graph_read_git_calls.rs`), that the answer is the file's pending accounts and the trace holds no `merge-tree`
  and no `hash-object`, of a file changed by a run of five pieces, each of which rewrote the last: where each piece also
  changed a path no other piece changed, with no commit on the main line since, and with one that changed the file and
  left each piece's own path alone; and where pieces 2 to 5 changed the file alone, with one commit on the main line
  since that touched nothing of the run's. Rows added to the table over `places` hold the place each piece has today:
  where piece 1 writes `a`, piece 2 rewrites `a` and adds `b`, piece 3 rewrites `a` and removes `b`, and the main line
  takes piece 3 alone; where pieces 1 and 2 both change `F` and `G`, piece 2 puts `F` back, and the main line takes
  piece 2's change to `G` alone; where a later piece rewrote the file and the squash took the earlier piece alone; where
  the squash is dated before the work; where a piece is made on an earlier one, the main
  line takes its change alone, and the piece merges the main line in before its tip, the commit that took it; where a
  piece added a file to a directory the main line renamed, none for a rename before the squash and the squash for a
  rename after it; and, where `merge.directoryRenames=true` is set, the squash where it is dated before the work and the
  rename came after it. A row added to the table over `landed_since` holds, with the same setting, `There` for a run made
  on earlier work of its item, where the main line renamed `d` to `e` before it squashed both, and the run added
  `d/mod.rs` beside an `x/mod.rs` that stood before it and moved `x/f` to `d/f`. Beside it
  `a_base_that_left_the_work_alone_is_not_merged` holds that `landed_since` answers `NotThere`, and that the tree git's
  merge of the run into the base as it stands would write is not in the repository after it, for a first run and for
  one made on earlier work, each with one commit on the base that touches nothing of theirs. The merge that finds what the
  run was made on stays there. The tables over `places` and `landed_since` pass as they are.

## Notes

- Measured with the installed `0.3.1+380.e51a8ec` and git 2.43.0 over a record server, each three times. The 51 is
  counted from the trace by what the Design no longer asks, and was not run. By the same count the 567 for `tests/all.rs`
  become 35, and both shows take about 2 seconds.
- A file with a pending account alone asks nothing of what reached it since, so the binary's rows start no merge by way
  of `may_hold`. A file with an account that stands would, once a commit of no run reached it.
- `tests/graph_read_git_calls.rs` is the seam through the binary, by `GIT_TRACE`. Beside `landed_since` nothing counts
  processes, and nothing is added to do it: `git merge-tree --write-tree` leaves the tree it writes in the repository, so a
  tree that is not there tells that the merge was not made. The test works the tree's id out in a copy.
- The comments on `places`, `taken_unseen` and `landed_since` say when a merge is made, and are read in review.
