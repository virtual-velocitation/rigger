# 153 - the text scan reads its tree source's listing and counts what it skips

## Goal

The lookup's text section (`text::scan` in `crates/rigger-grounder/src/lookup/text.rs`) walks the
tree with `walk_guarded`, which is `rigger_store::walk::walk_scoped`: a path with a dot-named part
is never read unless `ALWAYS_IN_SCOPE` names it, and a file a `.gitignore` in the tree matches is
never read even when git tracks it. So `lookup runs-on` answers lines from `specs/` and `tests/` and
none from `.github/workflows/rust.yml`, which git tracks and which holds it.

The scan searches under `BinaryDetection::quit(b'\x00')`. In grep-searcher 0.1.17 that checks a
file with no byte-order mark for a NUL in its first 64 KiB (`DEFAULT_BUFFER_CAPACITY`) and searches
no line of it when one is there. Past those bytes it checks only matched lines, so a NUL on one ends
the search at that line and a NUL on a line that does not match is never seen. A file that starts
with a UTF-8 or UTF-16 byte-order mark is decoded first and checked in its decoded bytes. The reply
never says a search stopped, and a file the scan cannot read is dropped unsaid.

This spec changes exactly these: a `TreeSource::text_files` method with its `GitTreeSource`,
`DirTreeSource`, `MemSource` and `Comparing` implementations; `tree_source` in `src/cli/mod.rs` and
its three callers (the light-lane `open_head`, `cmd_graph_lookup` in `src/cli/graph.rs`, `cmd_mcp`
in `src/cli/dashboard.rs`); `TreeLookup::new`, the text half of `TreeLookup::lookup` and
`text::scan`; the text section's scope line and a skip line; the docs and tests that pin those.

OUT: a name that is not UTF-8 (the non-UTF-8 spec counts it); the prose half's files
(`prose::files`, the prose spec); cutting or paging the text lines (the cut chain); `CodeStore`'s
constructors and the code store's own listing (`TreeSource::list`, `changed_against_worktree`);
`TEXT_PER_FILE`, `TEXT_TOTAL`, `TEXT_CHARS` and the truncation line; which lines a file holding a
NUL byte answers, which stays grep-searcher's rule above; `RIGGER_GRAPH`'s tool text, which names no
text scope.

## Design

**THE LISTING, decided here.**
`TreeSource::text_files(&self, worktree: &Path) -> Result<Vec<String>, String>` in
`crates/rigger-domain/src/code_view.rs`: the files of `worktree` a text scan reads, `/`-separated,
named from the top of `worktree`'s checkout (its git top level, else the directory itself),
byte-wise path-sorted, each once. The listing decides what the tree holds as a file; `scan`'s check
at read time (THE SCAN) only guards the read.

**A GIT CHECKOUT, decided here.** `GitTreeSource::text_files` starts two listings at once from
`checkout_of(worktree)`, as `changed_against_worktree` starts its two, and parses each with
`fields()`: `ls-files --cached -z --full-name -- :/` (what the worktree's index holds: committed and
added) and the untracked listing `changed_against_worktree` already starts,
`ls-files --others --exclude-standard -z --full-name -- :/` (the rest, less what `.gitignore`,
`.git/info/exclude` and git's global excludes file ignore), whose arguments move to one constant
both start. A path the index holds is kept whatever its name, so `.github/workflows/rust.yml` and a
force-added ignored file are read. A path it does not hold is kept only when `in_scope` keeps it, so
an untracked `.env` stays unread as today. A kept path must also pass `regular()` under the top of
the checkout, which drops a symlink, a submodule, a deleted tracked file and a sparse checkout's
absent entry: none is a regular file the worktree holds. An untracked nested repository yields none
of its files. The joined listings are sorted and deduplicated, since `ls-files --cached` names an
unmerged path once per stage. A name that is not UTF-8 is dropped. A listing that fails fails
`text_files`. `tree_source.rs`'s module doc names the three methods that read the worktree.

**A DIRECTORY WITH NO GIT, decided here.** The listing half of `dir_source.rs`'s `walk` becomes
`listed(root)`: the paths `walk_scoped` visits under `root`, named by `tree_path`, path-sorted.
`walk` and `DirTreeSource::text_files` both call it, and `text_files` lists the `worktree` it is
given, so a directory's text scan reads the files today's `walk_guarded` visits: `list`'s paths and
those `walk` failed to read. `MemSource` answers its worktree map's paths, path-sorted as the map
holds them, and fails with `changed_against_worktree`'s error when no worktree is set. The
`Comparing` double answers its inner source's.

**THE PICK, decided here.**
`tree_source(site: &Site, worktree: &Path) -> Result<Box<dyn TreeSource + Send + Sync>, String>` in
`src/cli/mod.rs`, outside the `symbols` gate, is the light-lane `open_head`'s inline pick moved:
`GitTreeSource` over `site.repository()`'s checkout when there is one, else `DirTreeSource` over
`worktree`. That `open_head` calls it. `cmd_graph_lookup` and `cmd_mcp` build
`TreeLookup::new(tree, tree_source(&site, &tree)?)` with `tree` from `site.tree()`, the checkout's
top level. The pick runs once per process: `cmd_mcp` builds its lookup once for the server's life.
`CodeStore` keeps its constructors.

**THE SCAN, decided here.** `TreeLookup::new(root, source)` holds the source (`Lookup` is
`Send + Sync`, so the box is too). Each `lookup` call lists `source.text_files(root)` once, and its
text half is that listing and then `text::scan(root, &files, terms)`. A listing error is the text
half's error, so `budget::reply` answers the text section `not answered: ` and the listing's reason,
as it does today for a term that is no literal pattern, while the graph and prose sections answer as
before. `Lookup::lookup` still fails only when no term is non-empty, and its doc stays. `scan` takes
the listed paths in listing order, so text lines follow the byte-wise path order and the
`TEXT_TOTAL` cut keeps the first lines in it; `walk_guarded` leaves `scan`. Before reading a path,
`scan` checks its components under `root` from the top down with `symlink_metadata`. A component
that is a symlink passes the path over, as today's walk follows no symlink. A component that is
gone, or an ancestor that is no directory, passes it over: the path left the tree after the listing.
A read answering `NotFound` or `NotADirectory` passes it over for that reason too. A last component
present but no regular file (a directory, a FIFO, a socket) is not opened. A path passed over is not
counted.

**SKIPS, decided here.** `BinaryDetection::quit(b'\x00')` and the searcher's default byte-order-mark
sniffing stay, so which lines answer is today's rule, and a UTF-16 file with a byte-order mark still
answers its lines. A path counts binary exactly when the searcher reports binary data for it:
`search_file` passes a sink that hands each match to today's `Lossy` closure and records
grep-searcher's `Sink::binary_data` report, and `scan` counts the path once when a term's search of
it reported. A counted file may have answered lines before its search stopped, and those lines
stand. For a file with no byte-order mark, past its first 64 KiB the report comes only from a
matched line, so whether such a file counts depends on the terms, and the count is per call. A NUL
there on a line no term matches is never seen and never counted. A path whose last component is
present but no regular file counts unreadable, and so does a read error other than `NotFound` and
`NotADirectory`. `scan` answers both counts beside the terms' matches, and `budget::reply` takes
that answer.

**THE LINES.** `text_section`'s first line becomes `A literal, smart-case scan of your working
tree's regular files: those git's index holds, and those git neither holds nor ignores whose path
has no dot-named part or is {kept} (with no git, those its .gitignore files keep by that path rule).
No file is read through a symlink.`, with `{kept}` formatted from `ALWAYS_IN_SCOPE`. It describes
the listing: a listed path `scan` passes over had left the tree, or lay behind a symlink, when it
was read. When a count is nonzero the next line is `not searched whole: {binary} binary (the search
stopped at a NUL byte), {unreadable} unreadable`. Both lines are the same on the CLI and the
`rigger_graph` tool, which serve one reply.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool or record field. Beside which files are
  read, the reply text this spec changes is the scope line, the skip line, the order of the text
  lines and the text section's `not answered` line for a listing error.
- A tree with no git reads the files today's walk reads.
- A git checkout reads only files A GIT CHECKOUT lists, less those `scan` passes over. Against
  today's walk, which honours the `.gitignore` files in the tree and neither `.git/info/exclude`
  nor git's global excludes file (`walk_scoped` sets `git_exclude(false)` and `git_global(false)`),
  it adds the files the index holds under a dot-named part or matched by a `.gitignore` line, and
  drops a file `.git/info/exclude` or git's global excludes file ignores, a file inside an
  untracked nested repository and a file inside a committed submodule. A file behind a symlinked
  directory stays unread, as today's walk follows no symlink.

## Done when

- [ ] A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE: a table test in
  `crates/rigger-worktree-git/src/tree_source.rs` proves `GitTreeSource::text_files`, over a
  fixture repository whose own config sets `core.excludesFile` to a file outside its worktree,
  lists the committed `.github/workflows/ci.yml`, a committed `build/keep.txt` that a `.gitignore`
  line matches, a file the index adds and an untracked `notes.txt`, path-sorted and each once, and
  lists no untracked `out/x` the `.gitignore` names, `ex/z` that `.git/info/exclude` names,
  `local.txt` that the excludes file names or `.env`, no file of an untracked nested repository
  `inner/` that holds a commit of its own, no deleted committed file and, on Unix, no committed
  symlink. Further rows prove a fixture with no commit lists its added file and `notes.txt`, and a
  linked worktree of the fixture lists its own files. Today no listing method exists. This
  criterion OWNS `TreeSource::text_files`'s declaration, `GitTreeSource`'s implementation with its
  two listings, its `in_scope` and `regular()` filters and the untracked listing's one constant,
  `tree_source.rs`'s module doc, and that test; the directory's listing is A DIRECTORY WITH NO GIT
  LISTS WHAT ITS WALK VISITS's and the lookup's use is A LOOKUP SCANS THE FILES ITS TREE SOURCE
  LISTS's, NOT this one's.
- [ ] A DIRECTORY WITH NO GIT LISTS WHAT ITS WALK VISITS: a table test in
  `crates/rigger-store/src/code/dir_source.rs` proves `DirTreeSource::text_files`, over a
  directory with no `.git` holding `src/a.rs`, `notes.txt`, `.rigger/workflow.yml`,
  `.github/workflows/ci.yml`, `.env`, a `.gitignore` naming `out/`, `out/x` and, on Unix, a
  symlink to `notes.txt`, lists `.rigger/workflow.yml`, `notes.txt` and `src/a.rs` in that order
  and nothing else. Today no listing method exists. This criterion OWNS `listed`, `walk`'s call of
  it, `DirTreeSource`'s, `MemSource`'s and `Comparing`'s `text_files`, and that test;
  `DirTreeSource::head` and `changed_against_worktree` keep their answers, pinned by their
  existing tests, and `MemSource`'s failing answer is reached by A LOOKUP SCANS THE FILES ITS TREE
  SOURCE LISTS's listing-error row.
- [ ] A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS: a test in
  `tests/combined_lookup_periphery.rs` over a committed, built project holding
  `.github/workflows/ci.yml` with `runs-on: x`, a force-added `build/keep.txt` that its
  `.gitignore` matches with `runs-on: y`, and an untracked `.env` with `runs-on: z`, proves
  `rigger graph --lookup runs-on` and the `rigger_graph` tool's `lookup` of `runs-on` each answer
  a text section whose first line is THE LINES's scope line and that names `ci.yml` and
  `keep.txt` and not `.env`. A table test in `crates/rigger-grounder/src/lookup/tests.rs` proves
  `text::scan`, over a root holding `a.rs` and `left.rs` each with `alpha` and, on Unix, a symlink
  `ln` to a directory outside the root whose `f.rs` holds `alpha`, given a listing of `a.rs`,
  `gone.rs` that no file holds and, on Unix, `ln/f.rs`, answers `a.rs`'s line alone and does not
  fail. A row there proves `TreeLookup::lookup`, over a `MemSource` whose worktree is not set,
  answers a text section `not answered: a memory source has no worktree` beside graph and prose
  sections that answer, with `rigger-store`'s `doubles` feature as a dev-dependency of
  `rigger-grounder`. Today `ci.yml` and `keep.txt` answer nothing and `scan` takes no listing. In
  `tests/graph_read_git_calls.rs` the lookup row of
  `one_open_runs_exactly_the_diff_and_the_untracked_listing` expects `ls-files --cached` and a
  second `ls-files --others` beside the open's commands, with the expectation given per row, and
  the module doc, that test's doc and its assert message say so. The golden of
  `a_reply_within_every_bound_is_laid_out_whole` carries the new scope line. The `scans` helper and
  `a_term_keeps_at_most_the_total_lines_across_its_files` list through
  `DirTreeSource::text_files`, so `an_ignored_file_is_not_scanned` keeps its meaning, and the test
  callers of `TreeLookup::new` in `crates/rigger-grounder/src/lookup/tests.rs` and
  `crates/rigger-dash/src/mcpserver.rs` pass a `DirTreeSource` over their root. `text.rs`'s module
  doc names the tree source's listing, the comment in `Grep::search` in
  `crates/rigger-grounder/src/grounder/mod.rs` no longer names the lookups among `walk_guarded`'s
  users, and `docs/architecture-addendum-the-code-store.md`'s `TreeSource` listing and
  `GitTreeSource` row name `text_files` and `ls-files --cached`. This criterion OWNS `tree_source`
  and its three callers, `TreeLookup::new`'s source, the listing error's path into the text
  section, `scan`'s listing parameter and its read-time component check, the scope line, those
  tests and rows, the `doubles` dev-dependency, those re-pins and those test callers; the counts
  and the skip line are A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED's, NOT this one's.
- [ ] A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED: a table test in
  `crates/rigger-grounder/src/lookup/tests.rs` proves `text::scan` over a listing of `a.rs`
  holding `alpha`, `b.bin` holding `alpha` then a NUL byte, `u16.txt` holding `alpha` as UTF-16LE
  text after its byte-order mark, a directory `d`, and a path `gone.rs` no file holds, answers
  `alpha`'s line in `a.rs` and in `u16.txt` and none in `b.bin`, with 1 binary and 1 unreadable,
  and that the text section rendered from it prints
  `not searched whole: 1 binary (the search stopped at a NUL byte), 1 unreadable` as the line after
  the scope line, while a listing of `a.rs` alone prints no skip line. Today no count and no skip
  line exist. This criterion OWNS the binary count from the searcher's report and the sink that
  records it, the unreadable count, both counts on `scan`'s answer, the skip line in
  `text_section`, and that test; `BinaryDetection::quit` and the byte-order-mark sniffing stay.

## Notes

**Corners.** A file added and then deleted before the commit is listed by the index and dropped by
`regular()`. A file removed or replaced between the listing and the read is passed over, or
counted unreadable when it is a directory or a FIFO by then, so a scan racing an edit never fails,
and a path that is a FIFO when checked is not opened. Each lookup call lists again, so a revert
reads the tree as it then stands. The kind of source is picked once per process, so a `rigger mcp`
server started in a directory with no git reads it as a directory after `git init` until it
restarts, and one whose `.git` is removed answers its text section `not answered`.
`a_spawn_server_answers_from_its_own_worktree` holds: `site.tree()` is the spawn's worktree and
`ls-files` runs there. `a_graph_that_cannot_be_opened_still_answers_text_and_prose` holds: the pick
reads `site.repository()`, not the graph. An empty listing answers each term's
`no line of your tree holds` line, as an empty walk does today.

**Why the git rule and not the graph's scope.** A file the index holds is the project's own: its CI,
templates and agent definitions are what a lookup is asked about. An untracked file under a
dot-named path is a local secret more often than source (`.env`, `.npmrc`), so it stays out, as it
is today.

**Costs accepted.** Each lookup call runs `ls-files --cached` and an untracked listing beside the
open's own untracked listing, and the untracked listing lists each file of an untracked directory
git does not ignore, dot-named or not, before `in_scope` drops it. Reusing the open's listing means
holding the open's answer across the lookup, a second mechanism. On a case-insensitive filesystem an
index holding two paths that differ only in case names one file twice, and `scan` reads it under
each name. The symbols lane's `project_code_store` keeps its own git-or-directory match through
`CodeStore::in_repository` and `in_directory`, which root the store at the main checkout; folding it
into `tree_source` changes `CodeStore`'s constructors, which are OUT.

**Accepted as read.** `MemSource` and `Comparing` answer `text_files` with the paths they hold,
being test doubles. `DirTreeSource::text_files` lists the `worktree` it is given, which each
production caller builds the source over. A FIFO or a socket at a listed path takes the directory
row's branch. A submodule's gitlink entry names a directory under the checkout, which `regular()`
drops. The untracked listing's constant is reached by the existing `changed_against_worktree` tests.
The deduplication of an unmerged path is read, as no row holds a merge in progress.
A file with no byte-order mark whose NUL lies past its first 64 KiB counts only when a matched line
holds the NUL, which is the searcher's own rule that SKIPS keeps; the `u16.txt` row rules out
reading raw bytes for a NUL. The light-lane `open_head` is the pick moved, which
`every_layout_git_finds_a_checkout_in_is_read_from_its_files` reaches in the light lane unchanged.

**Read budgets.** `tests/read_budgets.rs`'s `text_matches` reads the truncation line, which this
spec keeps, so its rows hold.

## Landing order

1. A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE, A DIRECTORY WITH NO GIT
   LISTS WHAT ITS WALK VISITS and A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS land as one unit:
   the trait method, its production implementations and caller arrive together, so none is
   uncalled, and the read-time check and the listing error's path arrive with the first git scan.
2. A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED after it: its directory and missing-path
   rows need `scan`'s listing parameter.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
