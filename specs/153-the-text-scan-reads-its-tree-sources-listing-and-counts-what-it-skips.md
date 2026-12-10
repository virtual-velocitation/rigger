# 153 - the text scan reads its tree source's listing and counts what it skips

## Goal

The lookup's text section (`text::scan` in `crates/rigger-grounder/src/lookup/text.rs`) walks the
tree with `walk_guarded`, which is `rigger_store::walk::walk_scoped`: a path with a dot-named part
is never read unless `ALWAYS_IN_SCOPE` names it, and a file a `.gitignore` in the tree matches is
never read even when git tracks it. So `lookup runs-on` answers lines from `specs/` and `tests/` and
none from `.github/workflows/rust.yml`, which git tracks and which holds it.

The scan searches under `BinaryDetection::quit(b'\x00')`. In grep-searcher 0.1.17 that checks a file
with no byte-order mark for a NUL in its first 64 KiB (`DEFAULT_BUFFER_CAPACITY`), searching no line
of it when one is there, and past those bytes checks only matched lines, so a NUL on one ends the
search there and one on a line that does not match is never seen. A file that starts with a UTF-8 or
UTF-16 byte-order mark is decoded first and checked in its decoded bytes. The reply never says a
search stopped, and a file the scan cannot read is dropped unsaid.

This spec changes exactly these: `TreeSource::text_files` with its `GitTreeSource`, `DirTreeSource`,
`MemSource` and `Comparing` implementations; `tree_source` in `src/cli/mod.rs` and its three callers
(the light-lane `open_head`, `cmd_graph_lookup` in `src/cli/graph.rs`, `cmd_mcp` in
`src/cli/dashboard.rs`); `TreeLookup::new`, the text half of `TreeLookup::lookup` and `text::scan`;
the scope line, a skip line and `RIGGER_GRAPH`'s `text` clause; the docs, comments, tests and test
dependencies that name those.

OUT: a name that is not UTF-8 (the non-UTF-8 spec counts it); the prose half's files
(`prose::files`, the prose spec); cutting or paging the text lines (the cut chain); `CodeStore`'s
constructors and what the code store's own listings answer (`TreeSource::list`,
`changed_against_worktree`); `TEXT_PER_FILE`, `TEXT_TOTAL`, `TEXT_CHARS` and the truncation line;
the other texts naming where the text section reads, which name only the caller's tree and stay
true; which lines a file holding a NUL byte answers, which stays grep-searcher's rule above.

## Design

**THE LISTING, decided here.** `TreeSource::text_files(&self, worktree: &Path) ->
Result<Vec<String>, String>` in `crates/rigger-domain/src/code_view.rs`: the files of `worktree` a
text scan reads, `/`-separated, named from the top of `worktree`'s checkout (its git top level, else
the directory itself), byte-wise path-sorted, each once. The listing decides what the tree holds as
a file; `scan`'s check at read time (THE SCAN) only guards the read.

**A GIT CHECKOUT, decided here.** `GitTreeSource::text_files` starts two listings at once from
`checkout_of(worktree)`, as `changed_against_worktree` starts its two, and parses each with
`fields()`: `ls-files --cached -z --full-name -- :/` (the index: committed and added) and the
untracked listing `changed_against_worktree` already starts, `ls-files --others --exclude-standard
-z --full-name -- :/` (the rest, less what `.gitignore`, `.git/info/exclude` and git's global
excludes file ignore), whose arguments move to one constant both start. A path the index holds is
the project's own and is kept whatever its name, so `.github/workflows/rust.yml` and a force-added
ignored file are read. A path it does not hold is kept only when `in_scope` keeps it, so an
untracked `.env`, more often a local secret than source, stays unread as today. `in_scope`'s doc
says every tree source's `list` and a directory's `text_files` read through it, and a checkout's
`text_files` only for the paths its index does not hold. A kept path must also pass `regular()`
under the top of the checkout, which drops a symlink, a submodule, a deleted tracked file and a
sparse checkout's absent entry. An untracked nested repository yields none of its files. The joined
listings are sorted and deduplicated, since `ls-files --cached` names an unmerged path once per
stage. A name that is not UTF-8 is dropped. A listing that fails fails `text_files`.
`tree_source.rs`'s module doc names the three methods that read the worktree.

**A DIRECTORY WITH NO GIT, decided here.** The listing half of `dir_source.rs`'s `walk` becomes
`listed(root)`: the paths `walk_scoped` visits under `root`, named by `tree_path`, path-sorted.
`walk` and `DirTreeSource::text_files` both call it, and `text_files` lists the `worktree` it is
given, so a directory's text scan reads the files today's `walk_guarded` visits: `list`'s paths and
those `walk` failed to read. `MemSource` answers its worktree map's paths, path-sorted as the map
holds them, and fails with `changed_against_worktree`'s error when no worktree is set. The
`Comparing` double answers its inner source's.

**THE PICK, decided here.** `tree_source(site: &Site, worktree: &Path) -> Result<Box<dyn
TreeSource + Send + Sync>, String>` in `src/cli/mod.rs`, outside the `symbols` gate, is the
light-lane `open_head`'s inline pick moved: `GitTreeSource` over `site.repository()`'s checkout when
there is one, else `DirTreeSource` over `worktree`. That `open_head` calls it. It passes
`site.repository()`'s refusal on, so it joins `DISCOVERY_CALLS` in
`tests/repository_discovery_audit.rs`. `cmd_graph_lookup` and `cmd_mcp` build `TreeLookup::new(tree,
tree_source(&site, &tree)?)` with `tree` from `site.tree()`, the checkout's top level. The lookup's
pick runs once per process: `cmd_mcp` builds its lookup once, at start, as today. That departs from
`SiteOpens`'s rule that no open reads a discovery made before its own call, ruled so: `TreeLookup`
lives in `rigger-grounder`, which cannot reach `Site`, so a pick per call needs a picker handed to
it or a source parameter on `Lookup::lookup`, and a tree changes kind only when a repository is made
or removed around it; until it restarts, a server then reads its tree as a directory after `git
init`, or answers its text section `not answered` once `.git` is removed.

**THE SCAN, decided here.** `TreeLookup::new(root, source)` holds the source (`Lookup` is `Send +
Sync`, so the box is too), and the docs of `TreeLookup` and `TreeLookup::new` name it beside the
prose index, and the module doc's `text` bullet says the scan reads the files the tree source lists,
with no search index. Each `lookup` call lists `source.text_files(root)` once, and its text half is
that listing and then `text::scan(root, &files, terms)`. A listing error is the text half's error,
so `budget::reply` answers the text section `not answered: ` and the listing's reason, as it does
today for a term that is no literal pattern, while the graph and prose sections answer as before.
`Lookup::lookup` still fails only when no term is non-empty, and its doc stays. `scan` takes the
listed paths in listing order, so text lines follow the byte-wise path order and the `TEXT_TOTAL`
cut keeps the first lines in it; `walk_guarded` leaves `scan`, and the comment in `Grep::search`
names the symbol index and the prose lookup as its other users. Before reading a path, `scan` checks
its components under `root` from the top down with `symlink_metadata`. A component that is a symlink
passes the path over, as today's walk follows no symlink. A component that is gone, an ancestor that
is no directory, or a read answering `NotFound` or `NotADirectory` passes it over: the path left the
tree after the listing. A last component present, no symlink and no regular file (a directory, a
FIFO, a socket) is not opened. A path passed over is not counted.

**SKIPS, decided here.** `BinaryDetection::quit(b'\x00')` and the searcher's default byte-order-mark
sniffing stay, so which lines answer is today's rule, and a UTF-16 file with a byte-order mark still
answers its lines. A path counts binary exactly when the searcher reports binary data for it:
`search_file` passes a sink that hands each match to today's `Lossy` closure and records
grep-searcher's `Sink::binary_data` report, and `scan` counts the path once when a term's search of
it reported. A counted file may have answered lines before its search stopped, and those lines
stand. For a file with no byte-order mark, past its first 64 KiB the report comes only from a
matched line, so whether such a file counts depends on the terms, and the count is per call. A path
whose last component is present, no symlink and no regular file (a directory, a FIFO, a socket)
counts unreadable, and so does a read error other than `NotFound` and `NotADirectory`. `scan`
answers both counts beside the terms' matches, and `budget::reply` takes that answer.

**THE LINES.** `text_section`'s first line becomes `A literal, smart-case scan of your working
tree's regular files: those git's index holds, and those git neither holds nor ignores, outside a
nested repository or submodule, whose path has no dot-named part or is {kept} (with no git, those
its .gitignore files keep by that path rule). No file is read through a symlink.`, with `{kept}`
formatted from `ALWAYS_IN_SCOPE`. It describes the listing: a listed path `scan` passes over had
left the tree, or lay behind a symlink, when `scan` checked it. When a count is nonzero the next
line is `not searched whole: {binary} binary (the search stopped at a NUL byte), {unreadable}
unreadable`, on the CLI and the tool alike. In `crates/rigger-dash/src/prompt_surface.rs`, the
parenthesis after `RIGGER_GRAPH`'s `text` becomes `(the lines holding the term in the files the
section's first line names, scanned live)`, agreeing with the scope line; the tests comparing the
advertised text to that const hold.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool or record field. Beside which files are read,
  the reply changes only in the scope line, the skip line, the text lines' order (and so which lines
  the `TEXT_TOTAL` and `TEXT_CHARS` cuts keep) and the `not answered` line for a listing error, and
  the tool text only in `RIGGER_GRAPH`'s `text` clause.
- A tree with no git reads the files today's walk reads.
- A git checkout reads only files A GIT CHECKOUT lists, less those `scan` passes over. Against
  today's walk, which honours the tree's `.gitignore` files alone (`walk_scoped` sets
  `git_exclude(false)` and `git_global(false)`), it adds the index's files under a dot-named part or
  matched by a `.gitignore` line, and drops an untracked file `.git/info/exclude` or git's global
  excludes file ignores and a file inside an untracked nested repository or a committed submodule. A
  file behind a symlinked directory stays unread, as today's walk follows no symlink.

## Done when

- [ ] A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE: a table test in
  `crates/rigger-worktree-git/src/tree_source.rs` proves `GitTreeSource::text_files`, over a fixture
  repository whose own config sets `core.excludesFile` to a file outside its worktree, lists the
  committed `.github/workflows/ci.yml`, a committed `build/keep.txt` that a `.gitignore` line
  matches, a file the index adds and an untracked `notes.txt`, path-sorted and each once, and lists
  no untracked `out/x` the `.gitignore` names, `ex/z` that `.git/info/exclude` names, `local.txt`
  that the excludes file names or `.env`, no file of an untracked nested repository `inner/` that
  holds a commit of its own, no deleted committed file and, on Unix, no committed symlink. Further
  rows prove a fixture with no commit lists its added file and `notes.txt`, and a linked worktree of
  the fixture lists its own files. Today no listing method exists. This criterion OWNS
  `TreeSource::text_files`'s declaration, `GitTreeSource`'s implementation with its two listings,
  its `in_scope` and `regular()` filters and the untracked listing's one constant, `in_scope`'s doc,
  `tree_source.rs`'s module doc, and that test; the directory's listing is A DIRECTORY WITH NO GIT
  LISTS WHAT ITS WALK VISITS's and the lookup's use is A LOOKUP SCANS THE FILES ITS TREE SOURCE
  LISTS's, NOT this one's.
- [ ] A DIRECTORY WITH NO GIT LISTS WHAT ITS WALK VISITS: a table test in
  `crates/rigger-store/src/code/dir_source.rs`, whose test module runs on Unix, proves
  `DirTreeSource::text_files`, over a directory with no `.git` holding `src/a.rs`, `notes.txt`,
  `.rigger/workflow.yml`, `.github/workflows/ci.yml`, `.env`, a `.gitignore` naming `out/`, `out/x`
  and a symlink to `notes.txt`, lists `.rigger/workflow.yml`, `notes.txt` and `src/a.rs` in that
  order and nothing else. Today no listing method exists. This criterion OWNS `listed`, `walk`'s
  call of it, `DirTreeSource`'s, `MemSource`'s and `Comparing`'s `text_files`, and that test;
  `DirTreeSource::head` and `changed_against_worktree` keep their answers, pinned by their existing
  tests, and `MemSource`'s failing answer is reached by A LOOKUP SCANS THE FILES ITS TREE SOURCE
  LISTS's `MemSource` row.
- [ ] A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS: a test in `tests/combined_lookup_periphery.rs`
  over a committed, built project holding `.github/workflows/ci.yml` with `runs-on: x`, a
  force-added `build/keep.txt` that its `.gitignore` matches with `runs-on: y`, and an untracked
  `.env` with `runs-on: z`, proves `rigger graph --lookup runs-on` and the `rigger_graph` tool's
  `lookup` of `runs-on` each answer a text section whose first line is THE LINES's scope line and
  that names `ci.yml` and `keep.txt` and not `.env`, and that the tool's description holds THE
  LINES's `text` clause. A table test in `crates/rigger-grounder/src/lookup/tests.rs` proves
  `text::scan`, over a root holding `a.rs` and `left.rs` each with `alpha` and, on Unix, a symlink
  `ln` to a directory outside the root whose `f.rs` holds `alpha`, answers `a.rs`'s line alone and
  does not fail for a listing of `a.rs` and `gone.rs`, which no file holds, and, on Unix, of `a.rs`
  and `ln/f.rs`. `a_graph_that_cannot_answer_still_returns_text_and_prose` becomes
  `a_half_that_cannot_answer_states_why`, whose rows carry the graph's reason, the tree source and
  the text section's expected line, and whose row over a `MemSource` with no worktree set expects
  `not answered: a memory source has no worktree` beside a prose section that answers. Today
  `ci.yml` and `keep.txt` answer nothing and `scan` takes no listing. In
  `tests/graph_read_git_calls.rs`, `one_open_runs_exactly_the_diff_and_the_untracked_listing` gives
  its expectation per row, its lookup row and a new `mcp lookup` row expect `ls-files --cached` and
  a second `ls-files --others` beside the open's commands, its MCP loop reads each call's `result`,
  as a lookup answers no structured content, and the module doc, that test's doc and its assert
  message say so. The golden of `a_reply_within_every_bound_is_laid_out_whole` carries the new scope
  line. The `scans` helper and `a_term_keeps_at_most_the_total_lines_across_its_files` list through
  `DirTreeSource::text_files`, so `an_ignored_file_is_not_scanned` keeps its meaning, and the test
  callers of `TreeLookup::new` in `crates/rigger-grounder/src/lookup/tests.rs` and
  `crates/rigger-dash/src/mcpserver.rs` pass a `DirTreeSource` over their root. `rigger-grounder`
  takes `rigger-store`'s `doubles` feature as a dev-dependency, and the feature's comment in
  `crates/rigger-store/Cargo.toml` and `doubles.rs`'s module doc name the tests of crates that
  implement or hold a tree source. `text.rs`'s module doc names the tree source's listing, and
  `docs/architecture-addendum-the-code-store.md`'s `TreeSource` listing and `GitTreeSource` row name
  `text_files` and `ls-files --cached`. This criterion OWNS `tree_source` with its callers and
  `DISCOVERY_CALLS` entry, `TreeLookup::new`'s source, the listing error's path, `scan`'s listing
  parameter and component check, the scope line, `RIGGER_GRAPH`'s `text` clause, and each test, row,
  dependency, doc and caller it names (the lookup module's `text` bullet, the `TreeLookup` docs and
  the `Grep::search` comment among them); the counts, the skip line and the table's count and
  skip-line columns are A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED's, NOT this one's.
- [ ] A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED: a row joining A LOOKUP SCANS THE FILES
  ITS TREE SOURCE LISTS's `text::scan` listing table, whose root gains `b.bin` holding `alpha` then
  a NUL byte, `u16.txt` holding `alpha` as UTF-16LE text after its byte-order mark and a directory
  `d`, proves a listing of `a.rs`, `b.bin`, `d`, `gone.rs` and `u16.txt` answers `alpha`'s line in
  `a.rs` and in `u16.txt` and none in `b.bin`, with 1 binary and 1 unreadable, and a text section
  whose line after the scope line is `not searched whole: 1 binary (the search stopped at a NUL
  byte), 1 unreadable`, while the table's other rows print no skip line. Today no count and no skip
  line exist. This criterion OWNS the binary count from the searcher's report and the sink that
  records it, the unreadable count, both counts on `scan`'s answer, the skip line in `text_section`,
  the table's count and skip-line columns and that row; `BinaryDetection::quit` and the
  byte-order-mark sniffing stay.

## Notes

**Corners.** A file added and then deleted before the commit is listed by the index and dropped by
`regular()`. A file removed or replaced between the listing and `scan`'s check is passed over, or
counted unreadable when it is a directory or a FIFO by then, and a path that is a FIFO when checked
is not opened. Each lookup call lists again, so a revert reads the tree as it then stands.
`a_spawn_server_answers_from_its_own_worktree` and
`a_graph_that_cannot_be_opened_still_answers_text_and_prose` hold, as `site.tree()` is the spawn's
worktree and the pick reads `site.repository()`, not the graph. An empty listing answers each term's
`no line of your tree holds` line, as an empty walk does today.

**Costs accepted.** Each lookup call runs `ls-files --cached` and an untracked listing beside the
open's own untracked listing, and the untracked listing lists each file of an untracked directory
git does not ignore, dot-named or not, before `in_scope` drops it. Reusing the open's listing would
hold its answer across the lookup. A path replaced between `scan`'s check and its read is read as it
then stands: a FIFO there holds the read until a writer opens it and a symlink there is followed, as
closing that window takes a no-follow, non-blocking open per OS. On a case-insensitive filesystem an
index holding two paths that differ only in case names one file twice, and `scan` reads it under
each name. The symbols lane's `project_code_store` keeps its own git-or-directory match through
`CodeStore::in_repository` and `in_directory`; folding it into `tree_source` changes `CodeStore`'s
constructors, which are OUT.

**Accepted as read.** A FIFO or a socket at a listed path takes the directory row's branch. The
untracked listing's constant is reached by the existing `changed_against_worktree` tests. The
deduplication of an unmerged path is read, as no row holds a merge in progress. No row holds a NUL
past the first 64 KiB, the searcher's own rule that SKIPS keeps; the `u16.txt` row rules out reading
raw bytes for a NUL. The light-lane `open_head` is the pick moved, which
`every_layout_git_finds_a_checkout_in_is_read_from_its_files` reaches in the light lane unchanged.
`tests/read_budgets.rs`'s `text_matches` reads the truncation line, which this spec keeps.

## Landing order

1. A GIT CHECKOUT LISTS WHAT ITS INDEX HOLDS AND WHAT IT DOES NOT IGNORE, A DIRECTORY WITH NO GIT
   LISTS WHAT ITS WALK VISITS and A LOOKUP SCANS THE FILES ITS TREE SOURCE LISTS land as one unit,
   so nothing they add is uncalled and the read-time check arrives with the first git scan.
2. A LISTED FILE THE SCAN CANNOT SEARCH WHOLE IS COUNTED after it: its row joins the table A LOOKUP
   SCANS THE FILES ITS TREE SOURCE LISTS lands, which needs `scan`'s listing parameter.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
