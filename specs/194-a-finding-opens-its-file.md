# 194 - A finding opens its file

## Goal

A finding on the Courtroom names a file, and the page shows the path alone. `GET /api/code`
(`crates/rigger-dash/src/dash.rs`) answers a unit's change as a diff and no file, so a person who
reads a finding has to leave the console to see the code it speaks of.

This spec makes exactly these true, and nothing else:

1. `GET /api/code` answers a file of a unit's change, for a file a finding of that unit names.
2. A location on the Courtroom opens that file in a pane beside its finding, at the line it cites.

OUT: the diff (specs 174 and 185); which file an entry names (96); the run's spec (172); a file no
finding of the unit names. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 194 relies on | What spec 194 changes in it |
|---|---|---|
| 183 | `STATE.run`, `window.rigger` | nothing |
| 185 | `CodeSource`, its table of a unit's change, WHAT REACHES GIT | the table's choice becomes a function that two reads call; the route gains the `file` form |
| 96 | `console::court::location`, the court fragment and the locations it draws | a location that names a file becomes a link |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the pane reads 1's answer |
| 3 | 1, 2 | |

**THE FILE FORM, decided.** `GET /api/code?unit=<id>&file=<path>[&line=<n>]` answers `{unit, file,
commit, from, total, lines}`: at most 400 lines of the file, `from` the number of the first. They
begin 200 lines before `line` and no earlier than the file's first line; with no `line`, or one past
the end, at the first. `CodeSource` gains the read.
- The commit. The choice spec 185's table makes, a unit's recorded change, its standing tree or its
  recorded branch, becomes one function that answers the directory and the head commit, a recorded
  change's the `to` of its last pair. The diff and this read both call it. Where the table answers
  404 for a unit that landed with no recorded change, one landed before spec 185 or after a
  compensation or a red post-merge gate, this form reads the file at the unit's latest
  `UnitIntegrated.commit` when that is a hex id, a whole file being right where a partial diff would
  not be; every other 404 answers the same text. So a unit that changes files always shows one from
  a commit of its own, and `commit` says which; a reviewer read an earlier one when a later round
  changed it. A unit that only reviews, a critique gate or a standalone review stage, has no change:
  its file is read from its review tree's `HEAD`, the commit its reviewers read, while that tree
  stands, and answers 404 after.
- What reaches git. `unit` keeps 185's rule. `file` is percent-decoded once and answers 400, before
  any git process starts, unless it is the file of a location of a finding of that unit, by
  `console::court::location`, and none of its components is empty, `.` or `..`; `line` answers 400
  unless it is a number of 1 to 9 digits, from 1 up. The read is `git cat-file blob` of
  `<commit>:<file>`, `--end-of-options` before its arguments and the commit held to 185's hex rule,
  so it reads a recorded object and never a path on the disk: a symlink answers its target's name as
  text, and nothing outside the repository can be named.
- A path the commit does not hold answers 404 `no such file at <commit>`, and a blob with a NUL byte
  404 `not a text file`. Bytes that are not UTF-8 are replaced, never refused. Any other failed read
  answers 500 with git's words.

**THE CODE PANE, decided.** One pane under the decisions. A click on a location opens it with that
answer: the header names the file, `around line <n>` or `from its first line`, and the commit; the
lines are numbered, the cited one highlighted; a refusal shows its text. Drawing an answer brings
the cited line into view, or the first with none cited. It draws the answer to its latest request
alone, closes when another unit or round is picked, and shows the unit's change at the head whatever
the scrub position, which it says below the head. The pane and its pending request are members of
`STATE.run`, so a run that begins closes it and drops the answer.

**CONSTRAINTS WALK, decided.**
- empty: an empty file answers no line and a `total` of 0; a location that names no file is text and
  no link.
- repeated: one location clicked twice reads the file again and draws one pane.
- reverted: a compensated unit's file is read from its standing tree or branch again.
- DROPPED: a file the unit's change deleted answers 404 in the pane; a location of a critique gate
  or a standalone review stage answers 185's 404 once its review tree is gone.
- concurrent: the commit is resolved once for each request, so a branch that moves meanwhile splits
  no answer.
- crash-resume: the read holds nothing between requests.
- cold start: the pane starts closed, and a link does not hold it.
- existing data: a landing recorded with no commit and no change shows 185's text.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 1 replaces
section 5's `GET /api/code?file=&line=` line with this form, and criterion 2 adds this spec's row to
the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the store.
- The served page holds no fold, and inserts every string a route answers as text (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE FILE FORM: over a scratch repository, a unit that landed with its change
  recorded, one that landed with a commit alone, one with a standing tree and one with a branch
  alone each answer the file as their change has it, and a critique gate the file at its review
  tree's `HEAD`, then 404 with the tree gone, at a line, at none and at one past the end; a file the
  change deleted, a binary one and a unit with no change answer their 404; and a `file` of `../x`,
  `/etc/passwd`, `--output=<tmp>/x`, plain and encoded, one no finding of the unit names, a recorded
  finding's own `../x`, and a `line` of `0`, `-1` and `9999999999` each answer 400, with `<tmp>`
  empty; and a committed symlink to a file outside the repository answers the link's text. This
  criterion OWNS the `file` form and the function that picks a unit's commit.
- [ ] a test proves THE CODE PANE: under node, a location opens the pane with its lines, the cited
  one highlighted and scrolled into view, and its header; one with no line opens at the first; a 404
  shows its text; a slow answer to an earlier click, and one that comes after a `RunStarted`, are
  dropped; and a line holding `<script>` is text. This criterion OWNS the code pane and the
  location's link.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| spec 185's tests of its table | where that spec puts them | criterion 1: keep, over the function taken out |
| spec 96's test of the board's locations | where that spec puts it | criterion 2: keep, a location's text unchanged |

## Before launch (operator)

1. Specs 96 and 185 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
