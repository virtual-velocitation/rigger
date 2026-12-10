# 153 - the text scan reads its tree source's listing and counts what it skips

## Goal

The lookup's text section (`text::scan` in `crates/rigger-grounder/src/lookup/text.rs`) walks the
tree with `walk_guarded`, the graph's scope: a path with a dot-named part is never read, and a
file a `.gitignore` line matches is never read even when git tracks it. This repository tracks 46
paths with a dot-named part that the scan never reads; `lookup runs-on` answers lines from
`specs/` and `tests/` and none from `.github/workflows/rust.yml`, which git tracks and which holds
it. A file holding a NUL byte
answers only the lines before its first NUL, and a file the scan cannot read is dropped; neither
is said.

This spec changes exactly these: a `TreeSource::text_files` method with its `GitTreeSource`,
`DirTreeSource`, `MemSource` and `Comparing` implementations; `tree_source` in `src/cli/mod.rs`
and its three callers (the light-lane `open_head`, `cmd_graph_lookup`, `cmd_mcp`);
`TreeLookup::new` and `text::scan`; the text section's scope line and a skip line; the tests that
pin those.

OUT: a name that is not UTF-8 (the non-UTF-8 spec counts it); the prose half's files
(`prose::files`, the prose spec); cutting or paging the text lines (the cut chain);
`CodeStore`'s constructors and the code store's own listing (`TreeSource::list`,
`changed_against_worktree`); `TEXT_PER_FILE`, `TEXT_TOTAL`, `TEXT_CHARS` and the truncation line.

## Design

**THE LISTING, decided here.** `TreeSource::text_files(&self, worktree: &Path) ->
Result<Vec<String>, String>` in `crates/rigger-domain/src/code_view.rs`: the files of `worktree` a
text scan reads, `/`-separated, named from the top of `worktree`, path-sorted, each once.

**A GIT CHECKOUT, decided here.** `GitTreeSource::text_files` starts two listings at once from
`checkout_of(worktree)`, as `changed_against_worktree` starts its two, and parses each with
`fields()`: `ls-files --cached -z --full-name -- :/` (what the worktree's index holds: committed
and added) and `ls-files --others --exclude-standard -z --full-name -- :/` (the rest, less what
`.gitignore`, `.git/info/exclude` and `core.excludesFile` ignore). A path the index holds is kept
whatever its name, so `.github/workflows/rust.yml` and a force-added ignored file are read. A path
it does not hold is kept only when `in_scope` keeps it, so an untracked `.env` stays unread as
today. A kept path must also pass `regular()` under the top of the checkout, which drops a
symlink, a submodule, a deleted tracked file and a sparse checkout's skip-worktree entry: none is
a regular file the worktree holds. A path listed once per unmerged stage is kept once. A name that
is not UTF-8 is dropped here. A listing that fails fails `text_files`.

**A DIRECTORY WITH NO GIT, decided here.** The listing half of `dir_source.rs`'s `walk` becomes
`listed(root)`: the paths `walk_scoped` visits under `root`, named by `tree_path`, path-sorted.
`walk` and `DirTreeSource::text_files` both call it, so a directory's text scan reads the files
its tree lists, which are the files today's `walk_guarded` visits but for a name that is not
UTF-8, which `tree_path` drops. `MemSource` answers its files'
paths; the `Comparing` double answers its inner source's.

**THE PICK, decided here.** `tree_source(site: &Site, worktree: &Path) -> Result<Box<dyn
TreeSource + Send + Sync>, String>` in `src/cli/mod.rs`, outside the `symbols` gate, is the
light-lane `open_head`'s inline pick moved: `GitTreeSource` over `site.repository()`'s checkout
when there is one, else `DirTreeSource` over `worktree`. That `open_head` calls it.
`cmd_graph_lookup` and `cmd_mcp` build `TreeLookup::new(tree, tree_source(&site, &tree)?)` with
`tree` from `site.tree()`. `CodeStore` keeps its constructors.

**THE SCAN, decided here.** `TreeLookup::new(root, source)` holds the source (`Lookup` is `Send +
Sync`, so the box is too). Each `lookup` call lists `source.text_files(root)` once, and a listing
error fails the call with its text. `text::scan(root, files, terms)` reads each listed path under
`root` in listing order; `walk_guarded` leaves `scan`.

**SKIPS, decided here.** A listed path whose read answers `NotFound` left the tree after the
listing and is passed over uncounted. Any other read error counts the path unreadable. Bytes
holding a NUL anywhere count the path binary, and it is not searched: `BinaryDetection::quit`
goes, so no file answers the lines before its NUL. This is not `git grep -I`'s rule (a NUL in the
first 8000 bytes, plus attributes); it is one rule that holds for a NUL at any offset. `scan`
returns both counts beside the terms; one read serves every term, so the counts are per call.

**THE LINES.** `text_section`'s first line becomes `A literal, smart-case scan of your working
tree's regular files with UTF-8 names: those git tracks, and those git lists as neither tracked
nor ignored whose path has no dot-named part or is .rigger/workflow.yml (with no git, those
.gitignore keeps by that path rule).` It claims only what the listing holds: a symlink, a
submodule and a file inside an untracked nested repository are no regular file git lists. When
a count is nonzero the next line is `skipped: {binary} binary (holding a NUL byte), {unreadable}
unreadable`. Both lines are the same on the CLI and the `rigger_graph` tool, which serve one
reply.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool or record field. The scope line and the
  skip line are the only reply text this spec changes.
- A tree with no git reads the same files as today, less a name that is not UTF-8.
- A git checkout reads the files A GIT CHECKOUT lists and no other. Against today's walk, which
  honours only committed `.gitignore` files, that adds the files the index holds under a
  dot-named part or a `.gitignore` match, and drops a file `.git/info/exclude` or
  `core.excludesFile` ignores, a file inside an untracked nested repository (git lists that
  repository as one directory, which `regular()` drops) and a name that is not UTF-8.

## Done when

- [ ] A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE: a table test in
  `crates/rigger-worktree-git/src/tree_source.rs` proves `GitTreeSource::text_files`, over a
  fixture repository whose own config sets `core.excludesFile` to a file outside its worktree,
  lists the committed `.github/workflows/ci.yml`, a committed `build/keep.txt` that a `.gitignore`
  line matches, a file the index adds and an untracked `notes.txt`, path-sorted and each once, and
  lists no untracked `out/x` the `.gitignore` names, `ex/z` that `.git/info/exclude` names,
  `local.txt` that the excludes file names or `.env`, no deleted committed file and, on Unix, no
  committed symlink. Further rows prove a fixture with no commit lists its added file and
  `notes.txt`, and a linked worktree of the fixture lists its own files. Today no listing method
  exists. This criterion OWNS `TreeSource::text_files`'s declaration, `GitTreeSource`'s
  implementation with its two listings and its `in_scope` and `regular()` filters, and that test;
  the directory's listing is A DIRECTORY WITH NO GIT LISTS WHAT ITS WALK VISITS's and the lookup's
  use is A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS's, NOT this one's.
- [ ] A DIRECTORY WITH NO GIT LISTS WHAT ITS WALK VISITS: a table test in
  `crates/rigger-store/src/code/dir_source.rs` proves `DirTreeSource::text_files`, over a
  directory with no `.git` holding `src/a.rs`, `notes.txt`, `.rigger/workflow.yml`,
  `.github/workflows/ci.yml`, `.env`, a `.gitignore` naming `out/`, `out/x` and, on Unix, a
  symlink to `notes.txt`, lists exactly `.rigger/workflow.yml`, `notes.txt` and `src/a.rs` in
  that order, and that the paths it lists equal the paths of
  `DirTreeSource::list` for the tree `DirTreeSource::head` answers. This criterion OWNS `listed`,
  `walk`'s call of it, `DirTreeSource`'s, `MemSource`'s and `Comparing`'s `text_files`, and that
  test; `DirTreeSource::head` and `changed_against_worktree` keep their answers, pinned by their
  existing tests.
- [ ] A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS: a test in
  `tests/combined_lookup_periphery.rs` over a committed, built project holding
  `.github/workflows/ci.yml` with `runs-on: x`, a force-added `build/keep.txt` that its
  `.gitignore` matches with `runs-on: y`, and an untracked `.env` with `runs-on: z`, proves
  `rigger graph --lookup runs-on` and the `rigger_graph` tool's `lookup` of `runs-on` each answer
  a text section whose first line is THE LINES's scope line and that names `ci.yml` and
  `keep.txt` and not `.env`. A row in `crates/rigger-grounder/src/lookup/tests.rs` proves
  `text::scan` over a listing that omits a file the tree holds answers no line of that file. Today
  `ci.yml` and `keep.txt` answer nothing. In `tests/graph_read_git_calls.rs`, the lookup row of
  `one_open_runs_exactly_the_diff_and_the_untracked_listing` expects `ls-files --cached` and a
  second `ls-files --others` beside the open's two commands, and the golden of
  `a_reply_within_every_bound_is_laid_out_whole` carries the new scope line. The `scans` helper
  and `a_term_keeps_at_most_the_total_lines_across_its_files` list through
  `DirTreeSource::text_files`, so `an_ignored_file_is_not_scanned` keeps its meaning, and the
  test callers of `TreeLookup::new` in `crates/rigger-grounder/src/lookup/tests.rs` and
  `crates/rigger-dash/src/mcpserver.rs` pass a `DirTreeSource` over their root. This criterion
  OWNS `tree_source` and its three callers, `TreeLookup::new`'s source, `scan`'s listing
  parameter, the scope line, those two tests, those two re-pins and those test callers; the skip
  line is A LISTED FILE THE SCAN CANNOT SEARCH IS COUNTED's, NOT this one's.
- [ ] A LISTED FILE THE SCAN CANNOT SEARCH IS COUNTED: a table test in
  `crates/rigger-grounder/src/lookup/tests.rs` proves `text::scan` over a listing of `a.rs`
  holding `alpha`, `b.bin` holding `alpha` then a NUL byte, a directory `d`, and a path `gone.rs`
  no file holds answers `alpha`'s one line in `a.rs` and none in `b.bin`, with 1 binary and 1
  unreadable, and that the text section rendered from it prints
  `skipped: 1 binary (holding a NUL byte), 1 unreadable` as the line after the scope line, while a
  listing of `a.rs` alone prints no skip line. Today `b.bin` answers its line before the NUL and
  `d` is dropped unsaid. This criterion OWNS the NUL rule, the removal of
  `BinaryDetection::quit`, the `NotFound` pass-over, both counts on `scan`'s answer, the skip line
  in `text_section`, and that test.

## Notes

**Corners.** A file added and then deleted from the worktree before the commit is listed by the
index and dropped by `regular()`. A file the worktree edits is read as it stands. A file removed
between the listing and the read is passed over uncounted, so a scan racing an edit never fails.
A repeated lookup lists again: nothing is held between calls, so a revert or a cold start reads
the tree as it then stands. `a_spawn_server_answers_from_its_own_worktree` holds: `site.tree()`
is the spawn's worktree and `ls-files` runs there. `a_graph_that_cannot_be_opened_still_answers_text_and_prose`
holds: the pick reads `site.repository()`, not the graph. An empty listing answers every term's
`no line of your tree holds` line, as an empty walk does today. A file inside an untracked nested
repository is not read: git lists the repository as one directory entry, and the scope line
claims only the regular files git lists.

**Why the git rule and not the graph's scope.** A file the index holds is the project's own: its
CI, templates and agent definitions are what a lookup is asked about. An untracked file under a
dot-named path is a local secret more often than source (`.env`, `.npmrc`), so it stays out, as
it is today.

**Accepted as read.** An unmerged path is listed once, since `text_files` sorts and dedups the two
joined listings. A non-UTF-8 name is dropped, since the non-UTF-8 spec counts it.
`MemSource` and `Comparing` answer `text_files` with the paths they hold, being test doubles. The
light-lane `open_head` is the pick moved, which
`every_layout_git_finds_a_checkout_in_is_read_from_its_files` reaches in the light lane unchanged.

**Read budgets.** `tests/read_budgets.rs`'s `text_matches` reads the truncation line, which this
spec keeps, so its rows hold; the spec that answers this repository's questions whole runs them
at the end of the chain.

**OUT of scope.** The doc of `walk_guarded`, which still names the walks that use it (grep, the
symbol index, prose); `RIGGER_GRAPH`'s tool text, which names no text scope.

## Landing order

1. A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE, A DIRECTORY WITH NO GIT
   LISTS WHAT ITS WALK VISITS and A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS land as one unit:
   the trait method, its two production implementations and its one production caller arrive
   together, so none is uncalled.
2. A LISTED FILE THE SCAN CANNOT SEARCH IS COUNTED after it: its directory and missing-path rows
   need `scan`'s listing parameter.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
