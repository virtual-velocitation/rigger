# The code store

The graph answers two kinds of question. Some are about the code: what a name resolves to, who
calls a function, which tests prove it, which community it belongs to. Others are about what the
project has decided and learned: decisions, review findings, lessons, verdicts and run state.
The first kind can be derived from the tree. The second cannot.

This addendum describes how rigger holds the first kind. The design has four parts:

- **The code store.** It holds code-derived facts. Each snapshot is stamped with the commit it
  describes and replaced file by file. It has no log.
- **The resolver.** One rule table that resolves every name at read time.
- **The composed view.** It joins the code store with the record graph, which the event log still
  folds.
- **The interface.** Every reader, and the worktree overlay, reads through it.

It is written as the target state.

---

## 0. Summary

```
 BEFORE                                          AFTER
 ======                                          =====

 tree (live bytes, any moment)                   tree at commit C (git objects, never live bytes)
   |                                               |
   | extract per file                              | advance(C): extract changed files only
   v                                               v
 event log  <-- generation entry per file        .rigger/store/code/<seq>.snap
   |            (history git already holds)        stamp = (HEAD ref, C, tree id, fingerprint)
   | fold                                          facts per file, names as written, no edges
   v                                               |
 graph.db: code + records in one SQL store         | open + honesty check (stamp tree vs worktree)
   - names resolved across files AT FOLD:          v
     staged refs, tier upgrades, proofs            CodeView ---- resolver (one rule table) ----+
     table, test-module closure                                                                |
   - records no commit; shifts at each merge                                                   v
   - 83.5% of edge rows dead                      event log (records only) -> record graph -> Composed
   |                                                                                           |
   v                                                                                           v
 readers (no way to know which tree)              readers: every answer names its commit and
                                                  says which of the caller's files differ
```

The code store answers from a named commit. It holds each file's facts as written. Every cross-file
rule runs at read, so a file changing never rewrites another file's facts, and the order things
happen in can never change an answer. The event log keeps only what cannot be re-derived from
the tree.

---

## 1. The problem, measured

The figures below are measured on this repository at one commit:

- the operator graph and the read-only event log, through `python3 -I` with read-only SQLite;
- a fresh clone, using the installed `rigger` binary.

**1.1 Every code fact goes through the fold.**

- A cold `rigger graph build` folded 142,593 events in 5 min 23.5 s. About 96% of that time
  (~2.2 ms per event) was the fold.
- Parsing the whole tree directly took 11.44 s on one core: 459 `.rs` files at ~25 ms each.

The fold costs about 28 times as much as the extraction it consumes.

**1.2 The graph records no commit.**

- Editing a file without re-indexing appends 0 events. Every answer about that file is then
  stale, and nothing says so.
- A later build appended 3,807 events in 3.58 s.
- Reverting the edit appended 4,238 events in 5.51 s.

The graph is a function of when ingests happened, not of a commit. At every merge it shifts under
any reader, and a spawned agent working in its own worktree is answered from the operator
checkout's state. Each lookup hit re-extracts its file to compare generations, which is a
per-hit check for a property the store could carry once.

**1.3 Cross-file resolution happens at write time.** Four rules resolve a name against other
files while folding:

- tagged references;
- call tiers;
- proofs;
- test-module exclusion.

Because of this the fold has to:

- **stage** references whose target file has not folded yet (7,596 rows in a fresh build);
- **upgrade** tiers when a definition arrives after its reference;
- keep a 99,623-row proof table;
- recompute an out-of-line test-module closure.

The result is a pure function of the final log only because every rule has a matching
reconciliation pass. That is the bug class: each new rule needs its own convergence argument.

**1.4 History git already holds is kept twice.**

The operator graph is 338.7 MB plus a 342.6 MB write-ahead log. Of its 289,777 edge rows, 47,777
are live (83.5% dead). It also holds:

- 46,854 retired-node rows;
- 4,167 detached-attachment rows.

Community membership is in the worst state: 4,110 of 4,281 recorded memberships are detached,
because the members they name were retired, and only 171 are live.

A fresh build at the same commit is 56.8 MB, with 13,671 nodes and 39,147 edges. On top of that,
the symbols index (`.rigger/symbols/index.json`, 31.5 MB) holds the same per-file facts a second
time.

**1.5 Derived rows in the log.** Of 80,806 events, 7,399 (9.2% of rows, ~1.05 MB of payload)
are derived:

| Event type | Rows | Payload |
|---|---|---|
| GenerationIngested | 2,781 | 0.44 MB |
| CommunityAssigned | 4,281 | 0.57 MB |
| ConceptRealized | 290 | |
| ConceptDerived | 47 | |

About 73% of the generation entries are superseded: 841 identities are covered and 761
generations are held. The cost is not mostly bytes. It is the machinery that folds these rows,
supersedes them and replays them.

**1.6 What replacing it costs (measured):**

| Operation | Cost |
|---|---|
| Whole-tree parse | 11.44 s on one core (~25 ms per file) |
| Communities pass | 1.99 s (410 communities over 7,256 nodes) |
| Concepts pass | 0.28 s (102 concepts over 816 nodes) |
| `git diff` of a worktree against a commit; the untracked list; `ls-tree` of a commit | under 10 ms each, on 769 tracked files |

A model of query-time resolution over the extracted facts (interpreted Python, used to size the
design; it is not a merge figure):

| Scope | Mentions | Time |
|---|---|---|
| Building the name indexes | | 11 ms |
| Product view | 34,301 | 21 ms |
| With tests | 164,734 | 92 ms |

How the product-view calls resolve:

| Outcome | Calls |
|---|---|
| Same-file | 4,315 |
| Unique project candidate | 3,373 |
| Frontier (several candidates) | 3,886 |
| No candidate | 13,033 |

788 mentions have a frontier of 10 or more; the largest frontier is 25.

**1.7 Test code dominates the facts.** Test code is:

- 65% of definitions (11,867 of 18,202);
- 79% of references;
- 323 of the 459 `.rs` files.

Any design that holds test code fully has to keep product views the size they are today.

---

## 2. Invariants

1. **Stamped.** The code store describes exactly one tree, named by its stamp. Every answer carries
   that stamp.
2. **Never stale.** An answer either matches the tree it claims to describe or says it does not.
   - An answer describes the caller's worktree: the files it differs in from the stamp are read
     from it (the overlay, section 13), and the label names the stamp and how many files came
     from the worktree.
   - When the worktree cannot be compared, every code hit is withheld and counted.
3. **Pure.** A snapshot is a pure function of (tree, fingerprint), and the fingerprint names
   everything that computes it: the extractors and the grouping algorithm. Advancing from A to B
   gives the same bytes as advancing from empty to B.
4. **Local facts.** A file's facts depend only on that file's path and bytes, a declared extractor
   being trusted, as a grammar is, to answer the same request the same way. Nothing is resolved
   across files at write time.
5. **One resolver.** Every cross-file rule exists once, in `rigger-domain`, and runs at read.
6. **Records stay.** Facts that cannot be re-derived from the tree (decisions, findings, lessons,
   verdicts, run state, aliases) stay in the event log and in the record graph folded from it.
7. **Nothing omitted.** All production code and all test code is held. Test code is marked and
   filtered by the view, never dropped at extraction.
8. **Atomic publish.** A reader sees one whole snapshot, old or new, never a mix.
9. **No external systems.**
   - Git is the version control the project already uses. A directory that discovery finds no
     repository enclosing reads its tree from the directory; git refusing inside a repository is
     an error, never a directory store.
   - Every OS facility sits behind an interface with an implementation for each OS.

---

## 3. Topology

```
                         +-------------------------- writers --------------------------+
                         |                                                              |
  conductor (after a     |   rigger graph build /       rigger setup                   |
  landed merge)          |   any reader whose stamp     (from empty)                   |
          \              |   is behind HEAD               /                            |
           \             +------------\-------------------/-----------------------------+
            \                          \                 /
             +------------------> code::open_current(root) --- LOCK held while advancing
                                         |
             TreeSource (Git | Dir) <----+----> Extract (per-language extractors)
             ls-tree,                     |       Group (communities, concepts)
             cat-file --batch             v
                               .rigger/store/code/
                                 CURRENT-<fp> -> "000042.snap"  (one per fingerprint)
                                 000042.snap   (immutable, crc-checked)
                                 LOCK
                                 memo/<fp>-<path hash>-<content id>.facts
                                               (the overlay's facts memo, section 13)
                                         |
                                         | read whole, verify crc
                                         v
   caller worktree --- TreeSource::changed_against_worktree ---> honesty label / overlay
                                         |
                                         v
                                 CodeView (stamp, files, defs_named, mentions_named, groupings)
                                         |
                                 resolver + ViewFilter (tests: exclude | include | only)
                                         |
                                         v
   event log --fold--> record graph --> Composed : ContextGraph <-- dash, CLI, MCP, lookup,
   (records only)      (graph.db,                                   conductor grounding
                        records only)
```

---

## 4. Data model

### 4.1 A file's facts

A file's facts come from its path and bytes alone. Each file is in one *half*:

- code, from the per-language symbol extractors and the extractors the project's workflow
  declares;
- design, from the design-document extractor;
- workflow, from the workflow-definition extractor.

```
FileFacts
  path        "crates/x/src/a.rs"          (repo-relative, '/'-separated)
  blob        git blob id, or FNV content hash when there is no git
  lang        "rust" | "python" | ...      (the extractor registry's name, or the declared
                                            extractor's for the file's extension)
  half        Code | Design | Workflow
  scope       Product | Test               (path rule, see section 8)
  partial     true when the parse held an error or the declared extractor said so, so defs
              and mentions cover only as far as the extraction reached
  doc         the doc span of the file's own doc comment (//! in Rust), or none
  defs        [Def]                        (in the extractor's order)
  mentions    [Mention]                    (in the extractor's order)
  modules     [ModuleDecl]
  doc_*       [DocConcept], [DocLink]      (design half; names and targets as written. A code
                                            file also holds the rationale concepts and links
                                            found in its source)
  workflow    [WfNode], [WfRelation]       (workflow half; names as written)

Def
  local       "Outer::inner"               (path within the file; parent chain joined by ::)
  leaf        "inner"
  kind        "fn" | "struct" | "field" | ...
  line, end_line
  parent      index of the enclosing Def, or none
  test        true when the language marks it test-only (a #[test] fn, a #[cfg(test)] module, ...)
  doc         the doc span of its doc comment, or none

Mention
  enclosing   index of the enclosing Def, or the file
  name        the name as written: "Q::bar" under a path qualifier, "Q.bar" under a member
              access, "bar" with none
  leaf        the final identifier of name ("bar"), its qualifier left out; equal to name with
              no qualifier, and never holding ::, ., < or > from a bundled grammar
  kind        Call | Tagged(<ref kind>)    (Call is the untagged reference)
  line
  test        true when inside a test-only def

ModuleDecl
  name        "foo"
  def         the index in this file's defs of the module definition that declares it
  test        true for a test-only module
  as_root     ["crates/x/src/foo.rs", "crates/x/src/foo/mod.rs"]   (the module's file when this
                                                                   file is a crate root or a
                                                                   mod.rs, in the order tried)
  as_child    ["crates/x/src/a/foo.rs", "crates/x/src/a/foo/mod.rs"]   (when it is any other
                                                                   file, in the order tried)
  path_attr   true when the declaration carries an explicit path attribute (#[path = ".."])
```

A doc span is the 1-based, inclusive first and last line of a doc comment; the comment's text is
never stored, but read from the reader's worktree when a node's doc is asked for (section 6.3).
A tags query's reference is named by its bare leaf, qualified by a path (`::`) or a member access
(`.`) when one is written: by the qualifier a `@qualifier.path` or
`@qualifier.member` capture gives, else by the one its `@name` writes before the leaf. A `@name`
written as a chain of identifiers splits at its last separator, its type arguments left out of
the split and any comment inside it left out of the split and its qualifier both (`Ns.IShape`
and `Ns./*x*/IShape` are the leaf `IShape` qualified by the member `Ns`, `List<IShape>` the leaf
`List`), and one that is no such chain names no mention. A Rust call's `@name` is its leaf
already, so its qualifier is read off the tree around it instead: the segment before the leaf when
that begins uppercase, generics and turbofish stripped (`Memo::<K>::new` and `a::Memo::<K>::new`
give `Memo`), the trait of a qualified-self path (`<T as Tr>::f` gives `Tr`), and for `Self::f` the
enclosing impl's self type, generics stripped, or inside a trait body the trait; a call whose
receiver is exactly `self` is a member access qualified by that same type or trait. A lowercase
segment, a `crate`, `self` or `super` path, any other receiver (`self.a.f()`), an enclosing generic
parameter and a self type naming no single type write none.
A Rust field use is a `field` reference qualified by the same rule: a named field read or assigned
without a call (`opts.root = x`), a member access only when its receiver is exactly `self`
(`self.root` inside `impl Store` is `Store.root`, `self.inner.depth` is a bare `depth`), and the
named field a struct literal or pattern writes (`T { f }`, `T { f: v }`, `let T { f, .. }`),
qualified by the struct's name as a call is by its path (`a::Wrap::<u8> { inner: v }` gives
`Wrap`, `Self { f }` the impl's self type). A method call's name (`x.f()`) stays a call, and a
tuple index (`x.0`, `T { 0: v }`) or a field of a struct whose qualifier is excluded
(`Range { start, end }` under `use std::ops::Range`) stages none.
A Rust function passed by name is a call at its site, named and qualified as a call is, a
turbofish after it or not: the leaf of a path read outside a call when it begins lowercase
(`.map(Store::open)` is `open` qualified by `Store`), and a bare identifier passed as a call's
argument (`.map(entity_block)`) when it begins lowercase, names no standard-library item or
enclosing generic parameter, and no binding in scope binds it (a parameter, a `let`, `if let` or
`while let`, a match arm's pattern, a `for` pattern or a closure parameter); in a re-parsed token
tree the scope is the invocation's. A function passed by name is staged in Rust alone.
A Rust variant use is a `variant` reference qualified by the same rule: the leaf of a path that
is no call's head, in an expression or a pattern, passed by name or in a token tree, when the leaf
begins uppercase and holds a lowercase letter and the path writes a qualifier
(`InstallOutcome::AlreadyCurrent` and `Located::Many(c) =>` are `AlreadyCurrent` and `Many`
qualified by their enum, beside the `type` reference of the enum the path already stages;
`a::Kind::Many` gives `Kind`, `Self::One` the impl's self type), and the name of a struct literal
or pattern written `E::V` the same way (`Kind::RejectRecurrence { n } =>` is `RejectRecurrence`
qualified by `Kind`, in place of the `type` reference of `Kind`, its field `n` qualified by
`RejectRecurrence`). A call's head (`Hop::Frontier(cs)`) stays a call, a leaf holding no
lowercase letter (`Mode::RO`) stays a const read, a lowercase qualifier (`models::Unit`) writes no
variant, a path in type position (`-> Self::Target`) is a type reference alone, and a qualifier
naming the standard library (`Ordering::Less` under `use std::cmp::Ordering`) stages none, while
a leaf sharing a standard-library or enclosing generic parameter's name stages its variant all the
same (`Located::None`, `Shape::Box { w } =>`).
A Rust const read is a `const` reference of a name spelled `^[A-Z][A-Z0-9_]*$`, a bare identifier
or the leaf of a whole path (`Self::MAX`, `Mode::RO`; a primitive's, `u8::MAX`, stages none), read
in an expression or matched in a refutable pattern: a match arm's pattern but its guard, an
`if let`'s, a `while let`'s or a let-else's, through any patterns nesting it (`REF_KIND_TYPE =>`,
`Some(ONE)`, `0..=TOP`). The name an irrefutable pattern binds (a parameter, a plain `let`, a `for`,
a closure parameter), a tuple struct pattern's head, a `ref` or `mut` binding and the name a
`name @` binds stage none. A const read is also a format string's inline capture, read when the
format-string argument is one string literal, raw or not (`"{X}".to_owned()` is none), the
macro's arguments split where a call's are (`f::<A, B>()` is one argument, `a < b` another): the
first argument of `format!`, `print!`, `println!`, `eprint!`, `eprintln!`, `panic!`,
`format_args!`, `unreachable!`, `todo!` and `unimplemented!`, the second of `write!`, `writeln!`,
`assert!` and `debug_assert!`, the third of `assert_eq!`, `assert_ne!`, `debug_assert_eq!` and
`debug_assert_ne!`. A placeholder's argument and a width or precision `NAME$` count (`{TEMP}`,
`{:COL_W$}`, the `W` of `{:0W$}`), each at its own line; a `{{` or `}}`
escape, a name not so spelled (`{temp}`) and a name a named argument binds stage none, and neither
does that argument's own name (`TEMP` of `format!("{TEMP}", TEMP = 1)`). A name the exclusions hold
(a standard-library import, an enclosing const generic parameter) stages none in either position.
A Rust impl header is an `impl` reference of its self type, and of its trait for `impl Tr for T`,
each by its base name with path, generics, a reference and a pointer stripped
(`impl<T> CodeView for FactsView<T>` gives `CodeView` and `FactsView`, `impl Draw for &Local`
gives `Draw` and `Local`), enclosed by the impl definition itself even inside a function; a
name the exclusions hold (a prelude name such as `Default` or `Box`, a standard-library path, a
generic self type) stages none, a tuple, slice, array, `dyn` or function self type names no
single type and stages none while the types inside it stage as type references, and the header
makes no call.
A module's two lists depend only on the declaring file, so they
are computed at extraction, an enclosing inline module's components and an explicit path attribute
placed by the same two rules; for a file named `mod.rs`, `lib.rs` or `main.rs` the two are equal.
Which list applies, and the first path in it that is a file in the tree, are cross-file
questions, so they are answered at read (section 6).

### 4.2 How a name-reference is stored

A mention stores the name as written, its kind, its line and the def that encloses it. It
stores no target, no tier and no placeholder. The resolver works those out at read time.

Each call is its own mention, since a proof's evidence lists the line of every call. Tagged
references that share an enclosing def, name, leaf, tag and test mark are one mention, at the
first of their lines: a function that reads one constant three times holds one `const` mention.

When a file is added or removed, no other file's facts change, even if that file holds the only
definition a thousand mentions resolve to.

### 4.3 Entity ids

| Thing | Id |
|---|---|
| A definition | `<path>::<local>`, the scheme the graph uses today, so record edges that name an entity keep pointing at it |
| Two definitions with the same id in one file | settled by `definition_precedence(kind, line)` |
| A file | the id scheme it has today |
| A design document | the id scheme it has today |
| A workflow node | the id scheme it has today |
| A call placeholder `<file>::%<leaf>`, or `<file>::%<Q>::<leaf>` / `<file>::%<Q>.<leaf>` for a qualified call whose qualifier keeps several candidates | made by the resolver for a mention that resolves to no single definition; never stored |

### 4.4 The stamp

```
Tip                                  (what a TreeSource names: the tree to describe)
  head        the ref the operator checkout has checked out ("main", say), for display
  commit      the commit id the snapshot describes (none for a Dir source)
  tree        the root tree id (Dir source: FNV over sorted (path, content hash))

Stamp                                (a Tip plus what only advance knows)
  tip         the Tip the snapshot describes
  fingerprint the extractor's fingerprint folded with the grouper's generation and the
              settled generation: changes when any extractor's output, the groupings or the
              rows settled at advance can change (the symbol extractors' tag version, which
              joins each bundled language's tags generation, the facts generation, the digest
              of the extractors the project's workflow declares, when it declares any, the
              grouping generation and the settled generation; golden tests pin each language's
              tags generation beside digests of its fixtures' symbols and facts, and the other
              generations beside digests of the other facts, the groupings and the settled rows
              over fixtures, so a change that moves one of those digests fails until a version
              pinned beside it is bumped and the digest re-pinned)
  seq         the snapshot's sequence number
```

A source returns a `Tip`. Only `advance` builds a `Stamp`, from a `Tip`, the folded
fingerprint and the sequence number it assigns, so no stamp ever holds a placeholder.

### 4.5 Snapshot layout

A snapshot is one immutable file. All integers are little-endian with fixed widths. A string is
a (u32 offset, u32 length) pair into one pool, and each distinct string is stored once.

```
 +-------------------------------------------------------------------------------+
 | header   magic "RGCS"  | u16 format version | u16 section count               |
 |          u64 fingerprint (extractor, grouper and settled rows)                |
 |          stamp: head (str), commit (str), tree (str), u64 seq                 |
 |          u32 crc32 of the header                                              |
 +-------------------------------------------------------------------------------+
 | section table: [u16 kind | u64 offset | u64 length | u32 crc32] x count       |
 +-------------------------------------------------------------------------------+
 | STRINGS    the pool                                                           |
 | FILES      path, blob, lang, half, scope, flags (partial, test file), doc     |
 |            span, then [start, end) into each of                               |
 |            DEFS, MENTIONS, MODULES, DOC, WORKFLOW        (rows sorted by path) |
 | DEFS       local, leaf, kind, line, end_line, parent, flags, doc span         |
 |                                                              (one run a file) |
 | MENTIONS   enclosing, name, leaf, kind, line, flags            (one run a file) |
 | MODULES    name, flags (test, path attribute), as_root, as_child              |
 | DOC        concepts and links as written                                      |
 | WORKFLOW   nodes and relations as written                                     |
 | IDX_LEAF   leaf -> [def row]       (sorted by leaf; binary search)            |
 | IDX_NAME   leaf -> [mention row]   (sorted by leaf; binary search)            |
 | GROUPINGS  communities at the default grain, their labels; concepts, their    |
 |            labels and REALIZES members      (computed over the production view)|
 | PROOFS     target, caller or none, file, line    (proof order: by target;     |
 |            binary search)                                                     |
 | IDX_PROOF_FILE  [proof row]                 (by file, then proof order)       |
 | ROW_NODES  the code half resolved whole under the default filter, its         |
 |            groupings joined on: id, kind, [start, end) into ROW_ATTRS         |
 |                                               (sorted by id; binary search)   |
 | ROW_ATTRS  key, value                         (one run a node, in key order)  |
 | ROW_EDGES  from, to, rel, tier, valid_from, source                            |
 |                                    (sorted by from, to, rel; binary search)   |
 | IDX_ROW_IN    id -> [edge row]   (the edges into it, in edge order)           |
 | IDX_ROW_FILE  file -> [node row] (its members, in id order)                   |
 | IDX_ROW_LEAF  leaf -> [node row] (the nodes the leaf binds, in id order)      |
 +-------------------------------------------------------------------------------+
```

- A reader parses the file from a byte slice it owns. Reading the whole file into memory is
  the access path. A memory mapping is a different owner of the same slice, so the format needs
  no change for one.
- A doc span is two u32 lines; lines count from 1, so 0, 0 is no doc comment.
- The ROW_* sections are the code half `Indexed::resolved` answers: the view resolved whole
  under the default filter, the filter a read takes unless it asks for tests, with its groupings
  joined on. A neighbourhood read under that filter takes a node, its edges either way, a
  file's members and a leaf's nodes from them by binary search, and resolves nothing (section
  6.3); the state request takes only a node's edges to the ids it names (section 6.4). A read under another filter, and a worktree overlay that differs from its snapshot,
  resolve near the ids asked.
- **Size.** Measured on this repository's tree when the code half was settled: 22,802
  definitions, 254,630 mentions, and a settled half of 19,394 nodes and 73,020 edges.

  | Section | Measured |
  |---|---|
  | mentions | 8.7 MB |
  | settled code half (ROW_*, IDX_ROW_*) | 5.6 MB |
  | string pool | 3.9 MB |
  | indexes (IDX_LEAF, IDX_NAME, IDX_PROOF_FILE) | 1.7 MB |
  | definitions | 1.0 MB |
  | proofs | 0.8 MB |
  | files, modules, design and workflow facts, groupings | 0.3 MB |
  | **total** | **22.0 MB** |

  Today the graph is 338.7 MB plus its write-ahead log, and the symbols index is 31.5 MB.

---

## 5. The write path

### 5.1 advance

```
advance(store, source: TreeSource, extract: Extract, group: Group, target: Tip) -> Stamp

  fp <- fingerprint(extract, group)
  take LOCK (exclusive: a writer blocks; a reader tries once and, if the lock is held, answers
       from CURRENT-<fp> with the label "advance in flight")
  S <- snapshot named by CURRENT-<fp>; or EMPTY if there is none, its crc fails, or its
       fingerprint differs from fp; a store file that exists but cannot be read is an error
  if S.stamp.tip.tree == target.tree:      reap; release LOCK; return S.stamp      (no-op)
  entries <- source.list(target.tree)                       [(path, blob)] of each in-scope file
  keep    <- S.files whose (path, blob) is in entries       (facts copied, never re-extracted)
  fresh   <- extract every other entry, in parallel         (std::thread::scope, one chunk per
                                                            available core; bytes from
                                                            source.read_blobs, never the worktree)
  view    <- FactsView(keep + fresh)                         (in memory; indexes built)
  G       <- group.group(&view)                              (section 5.4)
  bytes   <- encode(view, G), then decoded back, every crc and reference checked: a snapshot
             that fails to read is an error, and nothing is published or reaped
  write   <seq+1>.snap.tmp ; fsync ; rename to <seq+1>.snap ; sync_dir
  write   CURRENT-<fp>.tmp ; fsync ; rename to CURRENT-<fp>  ; sync_dir
  reap    keep the two CURRENT-* naming the highest seqs; remove every other CURRENT-*, then
          every *.snap neither names, and every *.tmp (a failed delete is left for the next
          advance); then reap the facts memo to the entries of the fingerprints of the two
          kept CURRENT-*, within its cap across them (section 13)
  release LOCK
```

```
   S (stamp tree T1)                     target (tree T2)
   +------+------+------+------+         git ls-tree T2, compared with S
   | a.rs | b.rs | c.rs | d.md |  ---->  M b.rs   D c.rs   A e.rs
   +------+------+------+------+
       |      x      x      |             cat-file --batch b.rs@T2, e.rs@T2
       | copy            copy |                     |
       v                      v                     v  extract in parallel
   +------+------+------+------+------+
   | a.rs | b.rs'| d.md | e.rs |      |  -> indexes -> groupings -> <seq+1>.snap -> CURRENT-<fp>
   +------+------+------+------+------+
```

What is *not* done, and why:

- **No resolution.** The resolver runs at read, so `b.rs` changing never touches `a.rs`'s rows.
  This is what removes staging, tier upgrades and the proof table.
- **No worktree bytes.** The shared store only ever describes a commit, so uncommitted edits in
  the operator checkout cannot leak into what a spawn reads. The overlay shows uncommitted edits
  to the one caller who has them. The extractors the root's working workflow declares are
  configuration, not content: they choose the fingerprint and the command a declared file is
  read by, and that command reads the commit's bytes for the shared store and a caller's
  uncommitted bytes only for that caller's overlay.
- **No history.** A fingerprint's previous snapshot is reaped once its pointer names the new one.
  Git holds every earlier tree, and advancing to any commit rebuilds its snapshot.
- **No more than two fingerprints.** Two binaries sharing one store (an MCP server still on the
  previous build beside the newly installed CLI, a lane's dev build beside the installed one)
  each keep their own pointer and snapshot, so neither re-extracts after the other advances. The
  reaper keeps the two most recently advanced fingerprints and removes every older one's pointer
  and snapshot. Recency is the order the pointers were written in, which is the order of the
  sequence numbers they name, since every pointer is written under LOCK with the next number.
- **No unbounded memo.** The overlay's facts memo (section 13) is reaped with the snapshots, to
  the entries of the fingerprints whose pointers the store keeps, so two binaries sharing a store
  keep each other's entries and a fingerprint's entries go with its snapshot. Across those, it
  keeps the entries read within three days, the most recently read first up to 64 MiB, and an
  overlay open that extracts a file reaps it too.

### 5.2 What advances the stamp

Only `advance` writes a snapshot, and it is reached through one function:

```
code::open_current(root) -> CodeView
  tip <- source.head()                                   (operator checkout's HEAD commit)
  S   <- snapshot named by CURRENT-<fp>
  if S is absent, unreadable, of another fingerprint, or S.stamp.tip.commit != tip.commit:
      advance(..., target = tip)           (on a lock or write failure: answer from S, labelled)
  return the view of CURRENT-<fp>
```

| Caller | When | Effect |
|---|---|---|
| conductor | right after it lands a merge on the run's item, in the item's tree | opens the store; the landing does not move the operator checkout's HEAD, so this advances only to a HEAD that moved meanwhile (5.3) |
| `rigger graph build` | on request | advances to HEAD; replaces today's fold-based build |
| `rigger setup` | on install | advances from empty to HEAD |
| any reader | when HEAD moved without the conductor (a hand commit, a pull) | advances before it answers |

`root` is always the project root that owns `.rigger/`: the main checkout git records for the
repository, which every worktree of it shares, so a caller inside a unit worktree resolves `root`
to the operator checkout. Git records a main checkout where, asked from the physical path of the
repository's common directory (`git rev-parse --git-common-dir`), `git config --type=bool --get
core.bare` does not answer `true` and either `git config --get core.worktree` answers (the main
checkout is the directory it names, taken from the common directory) or the common directory is
named `.git` (the main checkout is its parent). Anywhere else git records none, and
`git worktree list --porcelain` names the common directory itself as the main worktree or marks
it `bare`; there each worktree is its own root. Reads, setup, graph build and status work in such
a worktree, and `rigger run` refuses there before it anchors anything, saying git records no main
checkout and naming the clone to run from: a run's item tree and its unit worktrees are linked
worktrees of the checkout it starts in, which would each be their own root and hold a store of
their own. Read per layout:

| Layout | Main checkout git records | `root` |
|---|---|---|
| a clone | its top | its top |
| a clone with every ref packed | its top | its top |
| a clone whose remote path names worktrees | its top | its top |
| a linked worktree naming its administrative directory relatively | the clone's top | the clone's top |
| a sparse checkout | its top | its top |
| a checkout whose git directory lies apart | none | its top |
| a linked worktree of a checkout whose git directory lies apart | none | its own top |
| a submodule | its top, which `core.worktree` names | its top |
| a linked worktree of a submodule | the submodule's top | the submodule's top |
| a checkout whose `.git` is a symlink | none | its top |
| a linked worktree of a checkout whose `.git` is a symlink | none | its own top |
| a linked worktree under per-worktree configuration | the main checkout's top | the main checkout's top |
| a bare repository's linked worktree | none | its own top |
| a linked worktree of a checkout configured bare | none | its own top |
| a checkout whose configuration includes a file | its top | its top |
| a checkout whose configuration includes a file that sets `core.bare` | none | its top |
| a linked worktree of it | none | its own top |
| a clone read under a ceiling above it | its top | its top |
| a clone whose configuration names no format version | its top | its top |
| a clone of format 0 naming an extension git ignores there | its top | its top |
| a checkout whose `.git` directory names a common directory | the top that common directory is the `.git` of | that top |

Every command that writes the store (`run`, `critique`, `graph build`, `canary`,
`playbooks --rebuild`, `setup`) resolves it from `root` too; `run` and `critique` refuse anywhere
but `root` before they open it. Run at `root`, it writes `root`'s `.rigger/`, created when absent:
the one place a store is made. Run from a subdirectory or a linked worktree, it writes the
`.rigger/` at `root` that `rigger init` or `rigger setup` made there, and where `root` holds none
it refuses, naming `root` and `rigger setup` as what makes one. No command leaves a store file in
the `.rigger/` of the directory it runs in. `rigger init` and `rigger setup` still scaffold the
directory they run in, so a project below the repository root keeps its own instruction layer;
its store is `root`'s.

Every command that reads the run store (`stats`, `replay`, `dash`, `mcp`, `graph`, the store
advisories of `validate`) reads `root`'s `.rigger/` from a subdirectory or a linked worktree,
answering as it answers at `root`. Below a `root` that holds no `.rigger/` it refuses in the
writers' one sentence; a command that answers without a store (`prime`, `status --line`,
`validate`) reads that as no store yet.

Configuration is found by the same rule. `run`, `critique`, `canary` and the grep guard read the
definition of the project governing the caller under `root`: the nearest directory holding a
workflow definition, from the caller's position mapped under `root` up to `root`. `validate` and
`docs` judge and render the project governing the caller in its own worktree, where an edit to it
is made before it lands, and `ground` and the MCP server's ground tool take that project's
grounder to ground the caller's worktree with. The docs pre-commit block asks git for `root`, the
directory the run's build caches lie under: the main worktree `git worktree list` names, or the
caller's own top where that entry is bare or names the common directory itself. Telling the common
directory needs git 2.31 or newer (`rev-parse --path-format`); an older git roots that layout at
the common directory, where no unit or shared build cache lies, so the block finds a build only in
the environment's or the worktree's own target, or on PATH. Every command finds its store, its
configuration and `root` through the one resolver, which alone reads the directory the command
runs in; the suite fails on any other read of it, and on any store, configuration or root path
spelled relative to it, outside the resolver.

`source.head()` reads `root`'s HEAD, never the caller's. A reader in a unit worktree therefore
never advances the shared store to its own branch. Its own commit reaches it only through the
overlay (13), which reads the files its branch differs in from its worktree.

All four go through the same function. Writers wait for the lock. A reader takes it only if it
is free. When another process holds it (an advance is in flight), or the store is read-only, the
reader answers from the current snapshot with a label. That way a reader never blocks on, or
fails because of, a writer.

### 5.3 The merge, and how its readers see it

```
 unit worktree (branch u/42)     the item's tree (HEAD = rigger/item/<stem>)     operator checkout
        |                                    |                                  (HEAD = its own
        | gates pass                         |                                   branch, unmoved)
        +------- conductor merges u/42 ----->| new commit C' on the item                |
                                             |                                          |
                                 code::open_current(root) ------ tip = source.head() ---+
                                             |
                    the operator checkout's HEAD did not move: nothing to advance
                    (a HEAD the operator moved meanwhile is advanced to here)
                                             |
       a later spawn or lookup opens the overlay of the tree it runs in (section 13):
       the item's tree, or a unit worktree cut from the item, against the stamp's tree
                                             |
       every file C' changed differs there, is read for that caller,
       and answers over the shared snapshot, labelled with the tree it came from
```

A run lands its merges on its spec's item, in the item's own tree, and never moves the operator
checkout's HEAD. The shared store describes that HEAD, so a landing advances nothing; what the
run landed reaches the run's own readers through the overlay, whose listing of the differing
files comes from git's comparison of the tree with the stamp, not from the unit's report, so a
file the unit touched but did not name is still read. The shared store takes the work up when
it reaches the operator checkout's HEAD, by a merge or a pull, and the next reader advances it.

### 5.4 Groupings at advance

Community detection takes ~2 s, too slow to run per query. It is a pure function of the tree,
so it runs once per advance and is stored in the snapshot:

- **Communities.** The existing algorithm runs over the resolved *production* view: CALLS,
  REFERENCES and CONTAINS edges, excluding AMBIGUOUS edges and module-declaration CONTAINS, as
  today. Numbering is deterministic: communities are ordered by their smallest member id, so
  `community/<res>/<n>` is itself a pure function of the tree. Labels come from the existing
  labelling rule.
- **Concepts.** The existing derivation runs over the tree's intent layer: SPECIFIES,
  CONSTRAINS, GOVERNS, explains and references edges with a design-doc, arch-decision,
  handbook-rule or rationale endpoint. Edges between tree documents are inputs. Edges from
  decisions are not.

  This is a departure, so it is spelled out:

  | | |
  |---|---|
  | **Before** | 122 of the 3,662 intent edges (3.3%) came from decisions (decision GOVERNS design-doc: 95; decision GOVERNS handbook-rule: 27), so a new decision could reshape the clusters. |
  | **After** | Concepts cluster the tree alone. A decision is shown under the concept of the document it governs, attached at read by the composed view. |
  | **Why** | Groupings stored in a stamped snapshot must be a pure function of the tree. A grouping that read records would go stale at every recorded decision, and would need a record-driven recompute with its own lock and its own staleness. |
  | **Cost** | A concept that existed only because a decision bridged two documents splits into the documents' own concepts. Its decisions then show under each of them. |

- **Generation.** The grouping algorithm carries a generation (`Group::generation`), folded into
  the stamp's fingerprint, so a snapshot grouped by another algorithm is never trusted and is
  computed anew. A golden test pins it beside a digest of the groupings over a fixture, so an
  unbumped change fails.
- **Settled rows.** What a read would otherwise compute over the whole tree is settled once
  per advance beside the groupings, by the resolver itself (section 6.2), so a read takes rows:
  - **test-ness per file:** each FILES row's test flag, its Test scope or the test-module
    closure. Without it every reader read the facts of each file declaring a module and grew
    the closure before it resolved anything.
  - **proofs:** every test call that proves a product definition (`PROOFS`: target, calling test
    entity or none (section 8.1), file, line), in proof order, so the proofs of one definition are a binary search,
    and indexed by file, so the calls one test entity makes are the rows of its file. A whole
    read reads them instead of walking every test mention; a neighbourhood reads a
    definition's proofs and a test's attachment from them instead of resolving each mention of
    the leaf.
  - **definition leaves:** the keys of `IDX_LEAF`, which a lookup's name index reads.
  - **the code half:** the view resolved whole under the default filter with its groupings
    joined on (`Indexed::resolved`, the ROW_* sections of section 4.5), so a default read takes
    a node and its edges rather than resolving the mentions near it.

  Their generation (`SETTLED_GENERATION`) is folded into the fingerprint like the grouping
  generation, and a golden test pins it beside a digest of the rows, the code half included,
  over three fixtures. A view that holds no settled rows (an in-memory view) has the resolver
  compute them, and the two are tested to answer alike.
- A grain other than the default is computed at read, on each open that asks for it, and is
  not stored: the reports and the dash's views go through the one rule (`groupings::computed_at`),
  so a dash view at grain 2 shows the groupings `--resolution 2` reports, joined on beside the
  stored ones, and states the grain it shows.
- `rigger graph communities` and `rigger graph concepts` become read-only reports over the
  current snapshot. Nothing writes groupings anywhere else.

Grouping before and after:

| | Before | After |
|---|---|---|
| How a grouping is held | CommunityAssigned and Concept* events, folded | a snapshot section |
| When it is computed | on a verb run | at every advance |
| When a member is retired | the membership is detached (4,110 of 4,281 today) | the grouping is recomputed |
| Cost | | ~2.3 s per merge |

### 5.5 Write cost

| Step | One changed file | From empty (769 files) |
|---|---|---|
| ls-tree + cat-file | < 10 ms | ~ 50 ms (ls-tree + one batch) |
| extract | ~ 25 ms | 11.4 s / cores ~ 1.5-3 s |
| build indexes | ~ 15 ms | ~ 15 ms |
| groupings | ~ 2.3 s | ~ 2.3 s |
| the code half (section 4.5) | ~ 220 ms | ~ 220 ms |
| write + fsync + swap | ~ 20 ms | ~ 20 ms |
| **budget (Done-when)** | **<= 3 s** | **<= 8 s** (today: 5 min 23.5 s) |

A grammar's tags query is compiled once per process, at its first extraction, never per file
(`LanguageEntry::tags`). Each file is parsed once, and in Rust each macro invocation's token tree
is parsed again in place, at the file's byte positions (spec 117, MACRO TOKEN TREES): the tags
query runs over each tree the structural reads use, and the impl blocks, Rust's tagged
references and the test regions start from the nodes one walk of each tree gathers
(`StructuralNodes`). Every reference's caller is
found in one sweep over the references in position order, each definition entering at its
range's start and leaving at its end (`enclosing_defs`), never a scan of every definition per
reference.

---

## 6. The read path

### 6.1 Opening a view and the honesty check

```
open(caller worktree W, filter)
  repo  <- discover(the caller's directory)                       (once per open: git's files,
                                                                   else one rev-parse)
  view  <- code::open_current(root)                               (read CURRENT-<fp>, read snap,
                                                                   verify crc: ~ 10 ms)
  diff  <- source.changed_against_worktree(view.stamp.tip.tree, W)  (git diff --raw + the
                                                                   untracked list: < 20 ms over a
                                                                   refreshed index)
  diff empty      -> answers describe W exactly; label "describes <commit>"
  diff non-empty  -> the overlay (section 13): each differing file's facts are read from W's
                     bytes over the stamp's, so answers describe W; label "describes W
                     (<commit> + N files); groupings describe <commit>"; N counts only files in
                     scope (`in_scope`, 7.1), so rigger's own state never differs
  diff fails (the stamp commit is not in W's object store, or W's index cannot be copied), or
  a differing file cannot be read
                  -> label "describes <commit>; W cannot be compared; K withheld"; it fails
                     closed: every node of the code half, and every edge with such an
                     endpoint, is withheld, and K counts the withheld hits; the
                     record half still answers
```

When W cannot be compared, a code-half node is withheld when its facts came from a file, by one
rule: a design or workflow node's document (its `doc`; `stage:implement` is in
`.rigger/workflow.yml`), any other code-half node the file its id names, and a community or
concept the files its attributes summarise (its members', which give its label and hash, and its
attached tests', which give its test count). Only code-half nodes are withheld: a record is never
stale, so a record naming a file is answered. An edge end is in the file its id names, as any
other code-half node is, so an end whose id names no file (a doc link to `glossary`) is in none
and is never withheld; the edges joining it to a withheld node are withheld with that node.

K is the number of hits of this answer that were withheld, counted in the read that answered and
in one unit, nodes: the nodes it would have answered or reported hidden (`--around`, `--show`,
`--lookup`, the MCP graph tool, the dash), and for `rigger ground` the entities its withheld hits
name, keyed as its ranked page keys its rows, so a definition and its calls count once.

A walk (`--around`, `--show`, the dash's seeded neighbourhood and its card's one hop) counts the
withheld nodes it reaches and never steps from one; a withheld seed still reaches its members by
the member rule, which reads no edge. The dash's whole read keeps the part it withheld (the
withheld nodes and the edges dropped for a withheld end) beside the graph it answers, so each view
counts its own answer: a walk as above, a fold (a cluster drill, a subject's re-projection, the
rationale batch) the withheld nodes it would have held had nothing been withheld, and the
overview, a fold of the whole read, the read's own count. The directed-call view and the run
snapshot each read their own answer and count it as they read.

W is the caller's worktree: the git top-level of the cwd, else, outside any repository, the cwd;
a git failure inside a repository is an error. Every reader names it by that one rule (graph,
ground, lookup, MCP, dash), so a read from a subdirectory counts the whole worktree's differing
files and its label names the top-level.

A read asks where the repository lies once per open. The reader's site discovers it once, from
git's files, else in one `rev-parse` where the files cannot answer. Discovery never follows an
`include` or `includeIf` section itself: a repository whose configuration holds one is asked of
git, in that `rev-parse` and in one `git config --list` from the common directory for the main
checkout git records. Every rule that names a root, a tree, a store or an identity from that
site reads the one answer: the store walk, the store selection, the identity, W, `root` and the
tree source. No open reads a discovery made before its own call. A reader built and opened in
one step (`rigger graph --around`, `--show`, `--lookup` and `ground`, and the dashboard's
reader, built per request) serves its first open from the discovery its build made, which found
its store, so a lookup gains no git spawn. A reader held from its build to a later first open
(the MCP session's graph reader and grounder, built when the session starts, and a run's, built
when the run starts) asks anew for that open, and every reader asks anew for each later open.
The head, the diff and the listing are read per open.

The check never writes W's index. Every git the source starts itself passes
`--no-optional-locks` (discovery's `rev-parse`, where it is asked, reads no index), and
since git still rewrites an index whose entries only a stat change has dirtied, the diff reads a
private copy of W's index instead: the index in W's own git dir (a linked worktree's included),
copied into a directory of its own in the OS temp directory with the index's mtime kept, so git
judges a racily clean entry as it would over the index itself. The directory goes when the read
ends; one a hard stop leaves is the OS temp cleaner's. A W with no index reads as git reads it:
every tracked file deleted. Until W's own git refreshes its index, each check re-hashes every
file the index cannot vouch for by stat: one whose stat alone changed, or one racily clean, as a
fresh clone's files are. A worktree rigger checks out for a unit is refreshed where it is
created: git judges racy cleanness to the second, and a checkout writes its files and its index
in the same second, so the create waits for the clock to pass that second (at most a second,
once per worktree) and then refreshes the index through git, and no read of it re-hashes a file.
The operator's own checkout is refreshed by their own git, which rewrites the index on any
status or commit; rigger never writes it.

A head with no commit (an unborn branch, which git answers by its quiet no that `HEAD` names no
object) reads as the empty tree, so every file in W differs until W commits. A head git fails to
read any other way, a commit it cannot read included, is an error, never the empty tree. Without git, the directory source counts a file in W it cannot read as
differing, since its content is unknown; its facts hold no such file. With git, the check
follows git's own view of W, as every git tool does: a file marked assume-unchanged or
skip-worktree reads as unchanged whatever W holds.

This check replaces the per-hit generation comparison. It runs once per view, not once per hit,
and the label travels with every answer:

- the CLI prints it;
- the MCP tools return it as a field;
- the dash sends it beside every graph reply (`X-Rigger-Graph-Label`, from the same open as the
  body) and shows it in the explorer's header; a graph it cannot read (none built, a store that
  cannot be opened, an instance not registered) is a stated error (`X-Rigger-Graph-Error`) shown
  there and in place of any view's empty caption, never an empty graph;
  the polled run snapshot (`/api/state`, and the static export built from it) carries the same
  label or reason as `graph.label` and shows it over the decision history.

The symbols grounder carries the label too (`Grounder::ground_labelled`, one open of the store
for the rows and the label; the CLI prints it on stderr, beside the rows). It reads the same
overlaid view and the same withholding rule (`Compared`, shared with the composed view). A store
that cannot be opened is read as a worktree that cannot be compared: every file is withheld, the
blast radius falls back to the text search, and the label names the failure; an unopenable store
never answers as an empty "no hit".

Freshness has this one mechanism, the label; no hit carries its own. A reader that cannot tell
whether a code hit is stale does not serve it, and the combined lookup's text half still answers
for the code, unless git cannot list the tree's files, when the text section states why it did
not answer.

`rigger graph --show` has no drift heal and no stale note: it bounds a shown body at the node's
own line. A differing file's nodes are read from W (the overlay), and every code-half node is
withheld when W cannot be compared, so a code node it shows is one W holds exactly, and the log
holds no code record a heal could have been reached through.

### 6.2 The resolver

One rule table in `rigger-domain/src/resolve.rs`. It moves today's rules unchanged; only the
time they run changes. These kinds are never call targets:

- **non-target kinds:** `field`, `property`, `declaration` (`NON_TARGET_KINDS`).

Candidates are definitions whose leaf equals the mention's leaf, found through `IDX_LEAF`. Where
the table says "candidates" it means call-target candidates: every kind except the non-target
kinds.

Which definitions a mention may resolve to depends on whether the mention is test code (section
8.1):

- **A product mention** resolves against product candidates only, under every filter. Test
  definitions sit in the same index, but they never change a product tier, a product frontier or
  a placeholder's INFERRED/AMBIGUOUS choice. Product answers are therefore the same whether or
  not tests are held.
- **A test mention** produces a proof under every filter. Under `include` and `only` it also
  produces the edges of the call and reference rules, resolved against all candidates, product
  and test. That gives test-to-test and test-to-product CALLS and REFERENCES edges, all marked
  `test`. A test call the call rule sends to a placeholder lands on the definition its proof
  credits, so a test call's edge and the proof it adds name one definition, or the proof none. The
  proof rule narrows a qualified call as the qualified-mention rule does, so a test call that rule
  gives no edge, or sends to the placeholder of several, proves no definition (spec 117, RESOLVER
  AT READ). Under `exclude` it produces no edge.

A call in file F yields two edges to the one target the call rule below resolves: CALLS from its
enclosing definition, or from F when the call sits outside every definition (a module-level
call), and REFERENCES from F. A call the qualified-mention rule gives no edge yields neither.

| Rule | Input | Resolution | Output (today's shapes) |
|---|---|---|---|
| qualified mention | Mention `Call` or `Tagged(k)` in file F written `Q::leaf` or `Q.leaf` | the candidates the call or tagged-reference rule below reads whose parent is a definition whose leaf is `Q` or an `impl`-kind definition enclosing an `impl` mention of `Q` (a product one for a product mention), else, when none is, those whose parent is a trait an `impl` mention such an implementation encloses names: exactly one, in any file | EXTRACTED edge to that definition |
| | | several | a call: INFERRED edge to the placeholder keyed by the qualified name as written, `F::%Q::leaf` or `F::%Q.leaf`, never one of the several in its own file, and no proof; a tagged reference: no edge |
| | | none, under a member qualifier `Q.leaf` | the call or tagged-reference rule below |
| | | none, under a path qualifier `Q::leaf` where `Q` is the leaf of a product `type` or `trait` definition in F's language | the call or tagged-reference rule below |
| | | none, under any other path qualifier | no edge and no placeholder; not counted as unresolved (spec 117, RESOLVER AT READ) |
| call / untagged reference | Mention `Call` in file F | exactly one same-file candidate | EXTRACTED edge to that definition |
| | | otherwise, a test mention the proof rule credits to a definition | INFERRED edge to that definition |
| | | otherwise | edge to the placeholder `F::%<leaf>`: INFERRED if any candidate exists anywhere, AMBIGUOUS if none |
| down-hop | a placeholder: the candidates of its leaf, the text after the last `::` or `.` of the name it is keyed by, and for a qualified name those the qualified-mention rule keeps | one candidate | a hop to it |
| | | several candidates | a frontier |
| up-hop (callers of D) | definition D | direct resolutions to D, plus placeholder edges whose leaf is D's leaf, one keyed by a qualified name only when its down-hop holds D | callers |
| tagged reference | Mention `Tagged(k)` | definitions of the leaf whose kind `reference_candidate_kinds(k)` names, a non-target kind included (a `field` reference's are a field, a property, a constant, a static or a variant): for any `k` but `field`, exactly one same-file | EXTRACTED |
| | | else exactly one in the project | INFERRED |
| | | else | no edge |
| | | for `k` = `field`, the same-file step skipped and a constant, static or variant left to the qualified-mention rule: exactly one `field` or `property` definition in the project, in F or not | INFERRED |
| | | else | no edge |
| module | ModuleDecl in F | F is a child when the first declaration reaching it carries no path attribute, the walk starting at the files no declaration's list names and going down a depth at a time, each depth in path order, the first declaring file in path order the walk has not visited when a depth runs out starting the next as a root: the first path that is a file in the view of its `as_child` list when F is a child, else of its `as_root` list | CONTAINS edge to that file, marked `test` when the declaration, F or that file is test code |
| proof | Mention `Call` that is test code: its `test` mark, a Test-scope file, or a file in the out-of-line test-module closure | written `Q::leaf` or `Q.leaf`, the qualified-mention rule over every candidate, product and test: exactly one kept, that definition when it is product, none when it is test; none for several kept, or for a call that rule gives no edge; otherwise exactly one same-file candidate: that definition when it is product, none when it is test; else exactly one same-file product candidate; else exactly one product candidate in the project | +1 to that definition's `proven_by`, and `file:line` added to its `proof_evidence` |
| duplicate id | two definitions with one id | `definition_precedence(kind, line)` | one node |
| kind precedence | several kinds for one id | `CODE_KIND_PRECEDENCE` | one kind |
| test-ness | an entity | section 8.1 | `test` attribute; drives the filter |
| design link | DocLink as written | the existing design-target rule, moved | SPECIFIES / CONSTRAINS / GOVERNS / explains / references, marked `test` when an end is test code: an id in a test file or a test entity (section 8.1) |
| workflow relation | WfRelation as written | the existing workflow rule, moved | RUNS / NEEDS / REVIEWS |

Which facts live where:

| Fact | Before | After |
|---|---|---|
| a tier | stored at fold, upgraded when a later definition folds | a function of the view: no upgrade pass, no staging |
| a placeholder | a stored node | made per answer, the same id each time |
| proofs | a 99,623-row table | resolved from test call mentions at advance and stored as `PROOFS` rows (section 5.4) |
| the community unique-leaf rule | its own copy in `community.rs` (`Coupling::from_graph`) | the resolver's call rule; the copy is removed |

The `CodeGraph` adapter (`rigger-domain/src/code_graph.rs`) applies the table to a `CodeView` and
returns `Node`s and `Edge`s in exactly the shapes readers get today, placeholders and attributes
included. Code edges are always live: `valid_from = 0`, `valid_to = None`, `source = 0`. A code
edge has no log position, and readers only ever skip closed edges. The history of code is git's.

### 6.3 Resolving a neighbourhood

```
--around D (depth 1)

  out-edges of D   = resolve(D's mentions)            contiguous rows of D's file, filtered by
                                                      enclosing def = D (or its descendants)
                   + CONTAINS children of D           defs whose parent = D
  in-edges of D    = for m in IDX_NAME[D.leaf]: resolve(m) lands on D or on a placeholder of
                     D.leaf whose frontier holds D
  proofs of D      = PROOFS rows whose target is D                (binary search)
  community of D   = GROUPINGS lookup
  tests of a cluster = the callers of the PROOFS rows of its members, each kept when its
                     plurality cluster is this one: the targets a test entity proves are the
                     PROOFS rows of its file (IDX_PROOF_FILE) it calls from
```

A neighbourhood's test files are each FILES row's test flag, so opening one reads no
declaration and grows no closure (section 5.4). Its design links and workflow relations are read
as written from every file holding them, and whether one is test code (section 6.2) is settled
only for those touching a node it resolves, so a link to a node the neighbourhood never reaches
reads no definition.

A node's doc (`ContextGraph::doc`) is read by a neighbourhood alone. Its file's facts give the
span: the file's own for a file node, else the one of the production definition the node records
by name, kind and line, the widest of those when several share them (`Recorded::widest`, the
definition whose end `definition_end` gives). The span's lines are read from the reader's worktree
(`SourceLines`) and their text is the one the extractor the store was opened with gives
(`Extract::doc_text`), which the head carries. A whole-graph read, a graph that withholds its code
facts, a span past the file's end and a file the read cannot open give no doc.

The work is proportional to the number of mentions of one leaf. The largest frontier measured is
25 candidates.

Under the default filter a neighbourhood over a snapshot resolves none of this: the snapshot
settles the code half whole (section 4.5), and a node, its edges either way, a file's members and
a leaf's nodes are binary searches in it, and a node's hidden provers are its PROOFS rows. A read
that shows tests, and the overlay of a worktree that differs from its snapshot, resolve as above.

A lookup term resolves the same way. The distinct leaves the definitions carry are its name
index; each name a tier reaches (exact, prefix, fuzzy, or the nearest names of a miss) reads
only the definitions of that leaf, and a name is a match only when one of those is shown. The
lookup never resolves the whole graph, and the hits it withholds are only those of the names it
reached.

### 6.4 Read cost

`tests/read_budgets.rs` holds each budget: run with `RIGGER_READ_BUDGETS=1`, it clones HEAD,
builds the release binary, builds the graph, starts the dash on an ephemeral port and takes the
median of five runs after one warm-up. The gates do not run it. The measured column is that
median on this repository's tree when the code half was settled (section 4.5).

| Query | Work | Budget (through the binary) | Measured |
|---|---|---|---|
| open + honesty check | read ~22 MB, crc, two git calls (three where discovery asks git, four where the configuration includes a file) | inside the budgets below | |
| `--around <entity>`, `--show <entity>` | binary searches in the settled code half; a `--show` miss builds the name index and searches it | < 50 ms | 20 to 35 ms |
| `--lookup <term>` | the name index, each entity reached with its callees and referrers, in a checkout the two git listings the text scan reads (`ls-files --cached` and the untracked `ls-files --others`), the text and prose scans | < 250 ms | 94 to 173 ms |
| whole default view (dash `/api/graph`) | the product view resolved whole, its proofs read from PROOFS | < 150 ms | 52 ms |
| whole view with tests (`tests=include`) | every mention resolved whole | < 300 ms | 168 ms |
| whole view at a non-default grain (`lens=code&resolution=2`) | the default view plus groupings on demand | < 300 ms | 62 ms |

A neighbourhood read under the default filter, on a worktree that matches its snapshot, takes the
settled code half and resolves nothing near its ids; a whole read, a read under another filter,
and the overlay of a worktree that differs from its snapshot resolve what the query needs. No
cache is kept beside the snapshot.

The one exception is the overlay's facts memo (section 13), which keeps the facts extracted from a
worktree file by the file's content. It cannot be stale, because its key is the content: an
entry answers only for the bytes it was extracted from. It is bounded at 64 MiB of entries, none
unread for more than three days, and reaped with the store (section 5.1).

The dash's state request (`/api/state`) reads the decisions and findings two hops around a run's
own from the record side (`Composed::records_around`): the records and their edges, then, of the
code half, only the edges between the ids the records name and the run's seeds. So what it reads
does not grow with the code entities of the files the run names. Over a worktree that differs from
its snapshot it takes the code half the dash holds resolved whole in the process (`WholeMemo`),
which the first request after an edit resolves.

The budgets assume the stamp is current and the worktree matches its snapshot. If HEAD moved
without the conductor, the first reader afterwards pays one advance first (<= 3 s for a small
change, section 5.5). A worktree that differs from its snapshot has no settled code half to read:
its overlay resolves near the ids asked, and `--around` with one file changed took 137 to 146 ms
when the code half was settled, as it did before.

---

## 7. Interfaces

### 7.1 The code-side interfaces (`rigger-domain/src/code_view.rs`)

```rust
pub trait CodeView: Send + Sync {
    fn stamp(&self) -> &Stamp;
    fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_>;   // path, half, scope
    fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>>;
    fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_>;
    fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_>;
    fn groupings(&self) -> &Groupings;
}

pub trait TreeSource {
    fn head(&self) -> Result<Tip, String>;                         // HEAD commit + tree
    fn list(&self, tree: &str) -> Result<Vec<Entry>, String>;      // path, blob
    fn changed_against_worktree(&self, tree: &str, worktree: &Path)
        -> Result<WorktreeDiff, String>;                           // modified, deleted, untracked
    fn read_worktree(&self, worktree: &Path, paths: &[&str],
        sink: &mut dyn FnMut(&str, &[u8])) -> Result<(), String>;  // a commit of W's bytes
    fn read_blobs(&self, blobs: &[String], sink: &mut dyn FnMut(&str, &[u8])) -> Result<(), String>;
    fn text_files(&self, worktree: &Path) -> Result<Vec<String>, String>; // the files a text scan
                                                                   // reads, path-sorted, each once
}

pub trait Extract: Send + Sync {
    fn fingerprint(&self) -> u64;
    fn extract(&self, entry: &Entry, bytes: &[u8]) -> FileFacts;   // path and blob set from the entry
    fn doc_text(&self, lang: &str, raw: &str) -> String;           // a doc span's text, never stored
                                                                   // (by default the lines trimmed)
}
pub trait Group {
    fn generation(&self) -> u64;                                   // folded into the fingerprint
    fn group(&self, view: &dyn CodeView) -> Groupings;
}
pub trait SourceLines: Send + Sync {
    fn lines(&self, path: &str, span: (u32, u32)) -> Option<String>;   // a doc span's lines, none
                                                                   // past the file's end or unread
}

pub enum Tests { Exclude, Include, Only }
pub struct ViewFilter { pub tests: Tests }                         // default: Exclude
```

| Interface | Implementations |
|---|---|
| `CodeView` | `Snapshot` (rigger-store); `FactsView` (in memory: used by advance, the overlay and tests); `Overlay` (section 13) |
| `TreeSource` | `GitTreeSource` (rigger-worktree-git, every git it starts itself with `--no-optional-locks`: `ls-tree`, `diff --raw` over a copy of the worktree's index (6.1), whose modes class each path as a regular file or not, so a symlink or submodule, which a tree's listing never holds, is no difference; `ls-files --others --exclude-standard -- :/`, the whole worktree's untracked files from any directory of it; `ls-files --cached -- :/` beside that untracked listing for `text_files`, which keeps every path the index holds and an untracked one only when `in_scope` keeps it, each a regular file in the worktree; `cat-file --batch` through the existing `BlobBatch`; a worktree file's bytes read as a regular file, never through a symlink); `DirTreeSource` (rigger-store: walks the directory with the one scoped walk, `rigger_store::walk::walk_scoped`, which the grounder walks with too, and hashes each file with FNV, for a project with no git, so `rigger graph build` outside a repository keeps working; it holds the last head's listing only, so a long-lived reader holds one listing) |
| `Extract` | `FactsExtractor` (rigger-grounder `facts.rs`, over the existing symbol, design and workflow extractors; its `doc_text` strips a Rust doc span's lines to their comment text, gives a C# span the text of its `///` lines with their XML tags removed, gives a Python span its docstring's body, its parts joined, dedented, and gives any other language the lines trimmed); `ProjectExtractor` (beside it, the one the store's openers compose: `FactsExtractor` under the extractors the project's workflow declares, its fingerprint `FactsExtractor`'s with none and carrying the declaration's digest with any, its `doc_text` `FactsExtractor`'s; each declared extractor's command runs as one session, started at the project's root on the first file it reads and closed when a file's answer fails, the next file starting a new one, or when the `ProjectExtractor` is dropped) |
| `Group` | `ProductionGroupings` (rigger-domain, over the existing community and concept algorithms) |
| `SourceLines` | `WorktreeLines` (rigger-store `code/worktree_lines.rs`: each file read through std at its path under the reader's worktree, its bytes read as UTF-8 with each invalid sequence as U+FFFD) |

The store crate depends only on `rigger-domain`, std and the `ignore` gitignore engine.
Extraction and grouping are passed into it, so it holds no language knowledge. A file's scope
(Product or Test by path) is set by `Extract`, next to the per-language rules it comes from.

Which files a tree's facts cover is one rule, `rigger_domain::code_view::in_scope`: a path with
no hidden component, or one of `ALWAYS_IN_SCOPE` (the workflow file `.rigger/workflow.yml`).
Advance reads every source's listing through it, and the one scoped walk that `DirTreeSource`
and the grounder walk with applies it as it walks, entering a hidden directory only on the way
to an `ALWAYS_IN_SCOPE` path. Which files are the project's beyond that rule each source answers
by its own mechanism: `GitTreeSource` lists what git tracks, and the walk, with no index to read,
honours the committed `.gitignore`, which can leave out the workflow file as it can any other. A
name that is not UTF-8 is outside the scope, since the facts hold paths as text.

### 7.2 Splitting `Projection`

`Projection` today mixes four things:

- folding records;
- folding code generations;
- reporting generations;
- answering queries.

It splits by role:

```
                 Projection (today)
   apply, apply_batch, rebuild_owed,              subgraph, calls, resolve,
   apply_generation, current_generation,          locate, nodes_of_kind, whole
   held_identities
        |                                                   |
        v                                                   v
   RecordFold                                          ContextGraph
   apply, apply_batch, rebuild_owed                    subgraph, calls, resolve, locate,
   (graph.db, records only)                            nodes_of_kind, whole, stamp_label
        |                                                   ^
        |                                                   |
   apply_generation, current_generation,           Composed { records: &dyn Neighbors,
   held_identities: REMOVED (the stamp and                    code: CodeGraph<&dyn CodeView>,
   advance replace them)                                      filter: ViewFilter }
```

`Composed` implements `ContextGraph` with:

- **One traversal.** Breadth-first search over a `Neighbors` interface (`node(id)`, `out(id)`,
  `incoming(id)`), which both halves implement. The search is written once. The same interface
  answers the lookups a reader starts from: a file's members, the nodes a leaf binds, the nodes
  of a kind, a file's unresolved references, the recorded aliases and the whole half.
- **One identity.** The same id in both halves is one node. The tree half's kind wins, and the
  record half's attributes are merged in. A record endpoint that is in neither half (an ABOUT
  edge to a file the tree no longer holds) is a bare `artifact` node, as it is today.
- **Aliases at read.** Recorded aliases (AliasDefined) are applied when an id is resolved.
- **Groupings joined at read.** IN_COMMUNITY and REALIZES come from the snapshot's GROUPINGS. A
  decision attaches to the concept of the document it governs.
- **The label.** `stamp_label()` returns the honesty label from section 6.1.
- **Opened per read.** A reader holds an `OpenGraph`, whose `open(filter)` composes the record
  graph with the code view of the head as it stands then, so a reader that lives across merges
  (the conductor's grounding, the MCP server, the dash) follows the store as the operator
  checkout's HEAD moves. A reader whose tree is the item's or a unit's (the conductor's
  grounding, a spawn's MCP server) reads what the run landed on its item through that tree's
  overlay (5.3); a reader at the operator checkout (the dash, the operator's own session) reads
  it once it reaches that checkout's HEAD.
  `open(filter)` is `open_on(head(), filter)`: a read that also grounds (the conductor's blast
  radius) opens the head once and hands that `Head` to both the grounder and `open_on`, so the
  seed, the stamp and the radius's graph tier all come from one tree. `head()` compares the head
  with the reader's own worktree, `head_in(W)` with another worktree of the project (a unit's),
  and the `Head` names the worktree it describes.
  `open_unowed(fold, read, filter)` refuses with REBUILD_OWED first when the record fold owes
  its rebuild.

### 7.3 How today's readers move

| Reader | Today | Target |
|---|---|---|
| conductor grounding, reviewer and author context (13 `dyn Projection` sites) | `subgraph`, `calls`, `locate` on graph.db | the same calls on `&dyn ContextGraph`, opened per read through `Deps.context` (an `OpenGraph`); `Deps.graph` is the `RecordFold` |
| conductor ingest after merge | `ingest_files_into_graph`, `ingest_project_into_graph`, `apply_generation`, `current_generation` (24 sites) | `code::open_current(root)` |
| `rigger graph --around / --show / --lookup` (`src/cli/graph.rs`) | `dyn Projection` (5 sites), generation reads (9 sites) | `&dyn ContextGraph`; the label printed first |
| `rigger graph build / communities / concepts` | fold, then write groupings as events | `open_current`; read-only reports |
| MCP `rigger_graph`, `rigger_ground` (`mcpserver.rs`, 7 sites) | `dyn Projection` | `&dyn ContextGraph` + a `tests` argument + the label field |
| combined lookup (`lookup/graph.rs`, `names.rs`, `prose.rs`, `text.rs`) | `Result<&dyn Projection, String>` and the per-hit freshness check | `Result<&dyn ContextGraph, String>`; freshness removed; withheld hits counted |
| dash `/api/graph`, explorer, lenses (`dash.rs`) | `whole()` on graph.db | `whole()` on `Composed` with `tests=exclude\|include\|only`; the label of the same open in the header, a graph it cannot read a stated error |
| symbols grounding (`SymbolGrounder`, registry, `staleness`) | `.rigger/symbols/index.json` | `CodeView::defs_named` / `file` |
| console map (`console/map.rs`) | CommunityAssigned folded | GROUPINGS through `ContextGraph` |
| record fold (`sqlite.rs`) | `impl Projection` | `impl RecordFold + Neighbors` (records only) |

Readers that call query methods keep their call shapes, so the move is mostly a change of type.
Readers of generations disappear.

---

## 8. Test code

### 8.1 How it is held

Test code is extracted fully: every definition and mention, in both test files and test-only
items in product files. An entity counts as a test entity when any of these holds:

1. its definition carries the language's test mark (`Def.test`); or
2. its file's scope is Test by the path rule:
   - directories named `tests`, `benches`, `examples` or `__tests__`;
   - Go `_test.go`;
   - Python `test_*.py` and `*_test.py`;
   - JS/TS `.test.` and `.spec.`;
   - C# directories ending in `Test` or `Tests`.

   The rule stays, unchanged, with the per-language extractor registry. It is applied once, at
   extraction, and stored as `FileFacts.scope`; or
3. its file is in the out-of-line test-module closure: files reached only through test-only
   module declarations. This is computed per view open from the MODULES section, over the same
   walk that places each declaring file and the same `module_target` function the module rule
   uses, so the two cannot disagree.

A fixture is a test entity like any other: a definition these rules mark test is held, proved
through and filtered the same way, with no fixture kind of its own.

A test call names the test entity that makes it: its enclosing definition when that id is a test
entity, else its file when the call sits at file level of a test file. Test code inside a product
entity (a `#[cfg(test)]` twin of a product definition, which shares the product's id) names
none. It is test code all the same: the filter hides its edges and its calls prove what they
reach. But no test entity holds it alone, so it is attached to no grouping and counted as no
hidden test.

### 8.2 How it is filtered

```
                         Tests::Exclude (default)       Include               Only
 communities, concepts   product members only (always); product members;      test entities, grouped
                         each community shows           tests shown as a      by the community they
                         "N tests" (its plurality-      "tests" group per     prove
                         attached test count)           community
 lenses                  product; "N tests hidden"      product + tests       tests
 concept evidence        product; "N tests hidden"      both                  tests
 lookups (CLI, MCP)      product hits; test hits as     all hits, marked      test hits
                         a separate count
 explorer code view      product; "Show tests" toggle   product + tests;      tests, each
                                                        each test marked      marked
 proofs (proven_by,      always computed from test      same                  same
 proof_evidence)         mentions
```

- **Groupings never cluster test code.** Test code is 65% of definitions and 79% of references,
  and it would swamp every community. When tests are included, a test entity is shown attached
  to the community that holds the plurality of the product entities it proves. It is drawn as
  that community's "tests" group, with its count, and never as a member.
- **The proof count per product entity stays,** with the same attributes as today. Proofs read
  test mentions whatever the filter is, so excluding tests never zeroes a proof count.
- **An answer counts the test hits it hides,** each once, on a line under its label naming the
  filter that shows them:
  - a show counts the hidden tests its query names and those proving the node it locates;
  - a neighbourhood counts the hidden tests proving a node it shows and, for a definition its
    callers walk steps from, the callers of the test calls that land on a placeholder bound to
    its leaf, one keyed by a qualified name only when its down-hop holds that definition. A walk
    never steps from a hidden test, so a test reaching a shown node only through another hidden
    test is not counted.
- **The filter is a parameter of the view:**
  - the dash takes `tests=exclude|include|only` on `/api/graph`, and the explorer's "Show tests"
    toggle sets it; each reply that draws nodes names the drawn ones that are test code
    (`test_nodes`, from their `test` attribute), and the explorer marks each apart from product
    code: a neighborhood's, a drill's and a call walk's nodes and its referenced-not-called list,
    a re-projection's unresolved and shared members, and a card's subject, file and member chips;
  - the MCP tools and the CLI take `tests` / `--tests`.

---

## 9. Records and composition

The record graph is graph.db, folded from the event log. It holds only records:

- **Nodes:** decision, finding, lesson, artifact.
- **Edges:**
  - ABOUT (finding or lesson to an artifact, file, design-doc or handbook-rule);
  - GOVERNS whose source is a decision;
  - SUPERSEDES.

Live today: ABOUT 3,536, GOVERNS from decisions 1,846 and SUPERSEDES 85. No live record edge
names a community or concept id (measured: 0).

**Record targets are stored as written.** The record fold resolves a target through the
recorded aliases only, and never consults a code, file or document node. It creates the target
as a bare `artifact` node when no node with that id exists yet. Many record edges land on ids
that the tree also holds. Measured live:

| Relation | Target kind | Edges |
|---|---|---|
| ABOUT | file | 1,413 |
| GOVERNS | file | 960 |
| ABOUT / GOVERNS | design-doc | 209 |
| ABOUT / GOVERNS | handbook-rule | 57 |
| GOVERNS | code-entity | 10 |

In the records-only graph.db those targets are `artifact` nodes. In the composed view the same
id is one node with the tree's kind, so readers see exactly what they see today.

The fifteen graph.db tables are disposed of as follows:

| Table | Measured today | Disposition |
|---|---|---|
| nodes | 19,369 live | record kinds only |
| edges | 289,777 rows, 47,777 live | record relations only |
| node_assertions | per-file identities + record rows | record rows only (decision 16,001; finding 9,264; artifact 939; lesson 321); community and concept rows go |
| edge_assertions | 10,632, every row a per-file identity | removed |
| refs | 7,596 staged (fresh build) | removed: resolution is at read |
| proofs | 99,623 (fresh build) | removed: proofs are counted at read |
| proofs_owed | 0 | removed |
| generations | one row per ingested identity | removed: the stamp replaces it |
| retired_nodes | 46,854 (artifact 46,153; code-entity 559; rationale 141; gate 1) | record nodes only |
| detached_attachments | 4,167, all naming nodes no longer held | removed: groupings are recomputed per stamp |
| relabel_owed | 0 | removed: labels are computed at advance |
| aliases | 0 | stays (records) |
| applied | 80,228 | stays: the fold's applied set |
| caught_up | the fold cursor | stays |
| passed_over | 642 resolved-to-nothing (a generation entry whose re-extraction found nothing) + ~150 payload-rejected (on DecisionMade, LessonLearned, ReviewFinding) | payload-rejected rows stay; resolved-to-nothing rows go with the ledger |

The views `live_node_assertions` and `live_edge_assertions` follow their tables. The transient
rebuild tables (`rebuild_cursor`, `rebuild_run_closure`) stay with the record fold.

```
 event log ----fold----> graph.db (records)         .rigger/store/code/<seq>.snap
                           decision, finding,          files, defs, mentions,
                           lesson, artifact            modules, doc, workflow,
                           ABOUT, GOVERNS, SUPERSEDES  groupings
                                    \                        /
                                     \                      /  resolver + filter
                                      v                    v
                                 Composed: one id = one node; tree kind wins;
                                 record attrs merged; aliases applied;
                                 missing record endpoint -> bare artifact
```

---

## 10. What leaves the event log

These types join the refused derived list. The log's appender rejects them, as it already
rejects the four extraction types (CodeEntityExtracted, EdgeInferred, DocConceptExtracted,
DocLinkExtracted):

| Type | Rows today | Replaced by |
|---|---|---|
| GenerationIngested | 2,781 | the stamp |
| CommunityAssigned | 4,281 | GROUPINGS |
| ConceptDerived | 47 | GROUPINGS |
| ConceptRealized | 290 | GROUPINGS |

This machinery goes with them:

- the generation ledger reader (`LoggedGenerations`);
- the ledger's batch helpers (`entry_of_batch`, `batch_is_current`);
- the index-lag advisory: `rigger validate` prints the stamp line and the count of files the
  operator checkout differs by instead;
- the `excluded` flag on ledger entries;
- the ledger causes in `passed_over`;
- the symbols index with its staleness advisory and the `rigger reindex` verb.

What stays:

- every record type (DecisionMade, ReviewFinding, LessonLearned, AliasDefined and the rest);
- the episodic types (FileTouched, BlastRadiusComputed);
- run state.

---

## 11. Migration

Migration runs inside `rigger setup` (and the next owed rebuild), once per project. Every step
is idempotent.

```
 step 1  advance code store from EMPTY to HEAD            .rigger/store/code/ appears
            |
 step 2  PROJECTION_VERSION 6 -> 7: the existing owed-rebuild path refolds graph.db
         from record events only (derived types skipped by type) into graph.db.next
            |
 step 3  compare: every live decision, finding and lesson node (with its attributes),
         every live and retired record edge (from, to, rel, valid_from, valid_to, tier),
         every record assertion and every alias of the old graph.db is in graph.db.next
         (endpoints compared by id: a record target the tree half held is now a bare
         artifact, which is expected)                       missing -> refuse, keep old file,
            |                                                          print what is missing
 step 4  check: no record names a community/ or concept/ id   any -> refuse, print them
            |                                                 (measured today: 0)
 step 5  swap graph.db.next -> graph.db (existing rebuild swap)
            |
 step 6  rigger reset --derived: one transaction deletes every derived row from the
         event log (GenerationIngested, CommunityAssigned, ConceptDerived, ConceptRealized,
         and any remaining extraction rows), then reclaims space
```

- **No loss.** Steps 3 and 4 prove that every non-derivable fact survives before anything is
  deleted.
- **Scope.** Step 4 runs on every refold to rule 7, whatever rule the old file records; step 3
  runs from the older rules that fold records as rule 7 does (5 and 6, since rule 5 last changed
  the record fold), because a file an older rule folded holds record facts the records no longer
  fold to, and a rebuild at rule 7 refolds the log it is handed, a removed or other log included.
- **Rebuild lock.** Step 6 reuses the existing verb, its rebuild lock and its refusal while a
  live writer holds the log. Its rewrite-to-ledger-entry step is removed, because nothing derived
  is kept.
- **Order.** Step 6 runs only after step 5 succeeds. `rigger setup` runs it itself, under the
  rebuild lock it already holds, once the swap has succeeded; while the run is live it deletes
  nothing, says so, and leaves the rows for `rigger reset --derived`.

---

## 12. Crash safety

| Crash point | State left | Recovery |
|---|---|---|
| during extraction or before the snapshot rename | the pointer names the old snapshot; a `*.tmp` orphan | readers see the old stamp; the next advance reaps the orphan and redoes the work |
| after the snapshot rename, before the pointer rename | the pointer names the old snapshot; a complete unreferenced `<seq+1>.snap` | the same; the reaper removes the unreferenced snapshot |
| after the pointer rename, before or during the reap | the pointer names the new snapshot; old files remain, or an older fingerprint's snapshot whose pointer is already gone | the next advance reaps them |
| a torn or corrupt snapshot | a crc check fails on open | treated as absent: `open_current` advances from empty (<= 8 s) |
| an older OS loses the directory entry of a rename | the pointer names the old snapshot | the old stamp is a true statement about an older commit; the next open sees HEAD ahead and advances |
| a reader races the reaper | the snapshot named by a just-read pointer is gone | the reader re-reads the pointer and retries, at most 3 times |
| while writing a facts memo entry | a `memo/*.tmp` orphan | readers miss the entry and extract the file; the reaper removes a temp older than a minute |
| a torn or corrupt facts memo entry | it fails to decode, or holds other bytes' facts | treated as absent and removed; the file is extracted again |
| a reader races the memo reaper | the entry the reader was about to read is gone | the reader extracts the file again; a read never re-creates a reaped entry |
| two advancers | the second waits on LOCK | it re-reads its pointer under the lock: no-op if it is already at the target, otherwise it advances from the new stamp |
| a crash during migration | steps 1-5 write only new files until the swap; step 6 is one transaction | a rerun resumes at the first step that is not yet done |

---

## 13. The worktree overlay

The overlay lets a caller whose worktree differs from the stamp see its own tree. It is a
decorator over `CodeView`, and it reads through one more method of an existing interface:
`TreeSource::changed_against_worktree`.

```
Overlay { base: Box<dyn CodeView>, changed: FactsView, hidden: set of paths }

  open_head(root, W):                                  (rigger-store/src/code/overlay.rs)
    view    <- code::open_current(root)
    diff    <- source.changed_against_worktree(view.stamp.tip.tree, W)
    masked  <- diff.modified + diff.deleted                     (in scope, 7.1)
    changed <- extract(W/<p>) for p in diff.modified + diff.untracked   (in scope; the bytes
               read once through TreeSource::read_worktree, extracted in parallel)
    hidden  <- masked + the untracked: every differing file reads from `changed`
    a file that cannot be read -> W cannot be compared (6.1)
  files, defs_named(leaf), mentions_named(leaf)
                       = base's rows outside hidden, merged in path order with changed's
  file(p), modules(p)  = changed's if p is hidden (None when deleted), else base's
  def_leaves           = base's and changed's, less a leaf only a masked file defined
  stamp                = base.stamp (the label names W and the N files read from it)
  groupings            = base.groupings (the label says they describe the stamp)
  settled              = re-settled over the merged view on first read (below)
```

The facts extracted from a worktree file are kept in a memo (`Memo::process`) by the store's
fingerprint, the file's path and its content id, so a reader that re-reads a file for the same
bytes does not extract it again. It is the one cache between opens, and it cannot be stale,
because its key is the content. It has two tiers:

- **In the process,** at most 256 files' facts (`Memo::BOUND`), evicting the least recently read
  beyond that; at tens of kilobytes of facts a file it stays within a few megabytes.
- **On disk,** under the code store at `memo/<fp>-<path hash>-<content id>.facts`, so a one-shot
  read (a CLI call) extracts each content once across processes. An entry is a one-file snapshot
  whose stamp holds the store's fingerprint and the content's identity (content id, crc32 and
  length); the content itself is not kept. It is written through the store's atomic publish
  unsynced (`write_atomic_as`, `Durability::Unsynced`: temp and rename, with no fsync of the
  temp or the directory) once it reads back as the facts it holds, its directory made before it
  is encoded so a store that cannot be written costs no encode. The entry is not durable, and
  need not be: every read validates it, so an entry a crash loses or leaves short is a miss that
  extraction answers, while a sync per entry is a wait the reader pays for every file it
  extracts. A read takes an entry only when it decodes whole with that stamp and holds that one
  path's facts; any other entry reads as absent and is removed. Two processes writing one entry
  write the same bytes, and the rename keeps one whole. A disk error is never an answer's error:
  the file is extracted as without a memo.

The memo on disk is bounded and reaped (`Store::reap_memo`, `MemoCap::STATED`):

- **Bound:** 64 MiB of entries across every kept fingerprint, none unread for more than three
  days. The bytes are allocated bytes at a 4 KiB block: an entry counts its length rounded up to
  4 KiB, the allocation unit of the common file systems and so what it takes on disk, and many
  small entries cannot hold more of the disk than the cap.
  `rigger validate`'s footprint keeps its own measure, the files' lengths.
- **Recency:** an entry's modification time, which a read sets (`File::set_modified`, section 15).
  The least recently read go first once the bytes pass the cap.
- **Fingerprint:** the entries of every fingerprint the store keeps a pointer for (at most two,
  section 5.1) stay, and every other fingerprint's go. Two binaries sharing a store then read
  their own entries on alternate reads and extract nothing again, which is the thrash the
  store's two kept pointers exist to stop; a third fingerprint's advance drops the least recent
  fingerprint's entries with its snapshot. A binary only ever reads entries of its own
  fingerprint.
- **Temps:** a temp older than a minute is a crashed writer's, and goes.
- **When:** with the store's reaper on every advance, under LOCK, and after every overlay open
  that extracts a file, whether or not its entry was written, since a write that fails part way
  can still leave bytes behind.
- **Hygiene:** `rigger reset --derived` removes the memo once its delete has run, so a
  `--derived` refused on its backend or on a live run removes nothing, and `rigger validate`
  reports its size as the footprint's `code facts memo` category. A clear a reader's write
  leaves partial is no error, since the delete has already run: the line names the bytes left,
  which the reaper bounds, and never says the memo was removed. Setup's `.rigger/store` ignore
  line covers it.

A reader that races the reaper fails closed: an entry gone before its read is a miss, and the
file is extracted again. A read marks an entry without creating it, so it never re-creates an
entry the reaper removed.

The resolver runs over the merged view, so tiers, proofs and test-ness describe W exactly.
A reader takes a view's test files and proof calls as the store settled them at advance
(`Settled`), not by resolving the whole view, so the overlay re-settles them
(`resolve::resettle`) on its first read of them. A changed file can move the rows of a file
that did not change: a module declaration (`#[cfg(test)] mod x;`) flips the test-ness of the
files it reaches; a definition gained, lost or flipped moves the targets of every call to its
leaf, which proves or unproves a test's call to it; and a definition or an `impl` mention named
`Q`, gained or lost, moves what the qualifier `Q` keeps, as does a trait gained, lost or
flipped that an implementation of `Q` names, which moves the proof of a test's call written
`Q::leaf` or `Q.leaf`. Re-settling resolves both the base and the merged view, takes the merged
view's test files, and redoes the proof calls of each file that differs or flipped, of each
file whose test code calls a leaf whose targets, product or test, moved, and of each file whose
test code makes a call whose qualifier is the leaf of a definition or of an `impl` mention in
either version of a file that differs or flipped, or a name an implementation's header holds
beside such a definition's leaf. Every other proof call is the base's, since only a file that
differs or flipped holds a definition or an `impl` mention that moved.
Groupings still describe the stamp: a new entity shows no community until the next advance, and
the label says so.

Every reader opens the head through this one open, so one store open and one diff serve each
answer: `--around`, `--show` and `--lookup`, `rigger ground`, the MCP graph and ground tools, the
dash's views and its polled state, and the conductor's blast radius. The conductor opens a unit's
head in the unit's own worktree (`OpenGraph::head_in`), and the grounder reads the worktree the
head names, so the unit's seed, stamp and radius describe the tree its implementer works in: a
file an earlier attempt added there grounds the next attempt.

Its cost is extraction for each changed file (in parallel) plus the git diff (< 20 ms over a
refreshed index, 6.1). The label in 6.1 reads "describes W (<commit> + N files); groupings
describe <commit>", and withholding remains only for a W that cannot be compared.

---

## 14. Fit with the owned store

The owned-store design (the owned-store addendum and specs 109-111) replaces SQLite with
rigger's own segment log (109), a resolved graph held in memory and loaded from a base snapshot
(110), and an owner lock for structural work (111).

**Reused from the code store:**

- **Format.** `rigger-store/src/format.rs` is written once and used by the code snapshot, the
  segment log and the record base snapshot. It holds:
  - the magic plus version header;
  - the crc32 check;
  - the section table;
  - the atomic publish (temp, fsync, rename, `sync_dir`; unsynced for a file every read
    validates);
  - the lock (`with_write_lock`, on std `File::lock`).

  109 and 110 add their modules (`segments`, `graph`) to the same crate.
- **Publish convention.** The pointer convention (a small file naming an immutable snapshot,
  replaced by an atomic rename) is the one a MANIFEST uses. The owned
  store keeps its manifest beside `store/code/` and follows the same convention.

**Changes to the owned-store work:**

- **109:**
  - the kind-1 ledger record goes;
  - the footer's per-file latest-generation map goes;
  - the manifest's ledger segment goes;
  - the latest-generation read goes;
  - the record kinds that remain are event (0) and progress (2).
- **110:**
  - the base snapshot holds the record graph only;
  - the rebuild source is the record journal alone;
  - the pending-proof table and code nodes and edges leave the resident graph;
  - its size goals shrink to the record graph (19,369 live nodes today, of which 12,426 are
    code entities that move out).
- **111:**
  - `advance` is a locked write that any process may make (the conductor, the CLI, a reader whose
    stamp is behind HEAD). It is not owner-only structural work, and it takes the code store's
    own LOCK, not the OWNER lock;
  - the owner may keep the current snapshot open and count its bytes.
- **Addendum:**
  - section 4's perception row moves to the code store;
  - invariant 3 reads "rebuildable from the journal and the tree", with no ledger;
  - section 5.7's ledger fold goes;
  - section 5.8's verify-on-mount rebuilds records from the journal and advances code from
    empty;
  - acceptance 10.1 compares the record graph plus a code snapshot advanced from empty.

**Made moot:** the generation ledger in all its forms. That covers perception as a ledger entry,
the memo that proves its own currency, the ledger's answer to the index-lag advisory, and the
conversion of the derived backlog into ledger entries.

**Landing order:**

1. the code store PR;
2. the overlay PR;
3. 109, amended;
4. 110, amended;
5. 111, amended.

The code store lands first for three reasons:

- it removes the ledger kind and the per-file generation map from 109, and the code half from
  110's graph;
- it ships the `format` module that 109 and 110 then extend rather than invent;
- it is reachable with SQLite still in place, because the record fold is untouched apart from
  dropping derived types.

---

## 15. Cross-platform and agnosticism

| OS facility | Interface | Unix | Windows | macOS |
|---|---|---|---|---|
| exclusive lock | `with_write_lock` (std `File::lock` / `File::try_lock`) | `flock` | `LockFileEx` | `flock` |
| atomic replace | `rename` (std) | `rename(2)` | `MoveFileExW` replace-existing (std) | `rename(2)` |
| make a rename durable | `sync_dir(dir)`; a filesystem that cannot sync a directory (InvalidInput, Unsupported) leaves the rename standing and is not an error, as in SQLite | open the directory + `fsync` | no-op: a directory handle cannot be flushed portably; a lost rename leaves the pointer at the old, still-true stamp (section 12) | open the directory + `fsync` |
| delete a file another process has open | reaper | unlink | std opens with share-delete, so the delete succeeds; a mapped file's delete fails and is retried at the next advance | unlink |
| mark a memo entry read | `File::set_modified` (std), on a handle opened to write without creating | `futimens` | `SetFileTime` | `futimens` |
| read the tree | `TreeSource` | git or the directory | git or the directory | git or the directory |

Snapshots are immutable files named by sequence number, never replaced in place. On every OS,
a reader holding one open (or mapped) never blocks a writer.

- **Language-agnostic.** Extraction goes through the per-language extractor registry. The
  resolver reads kinds and names only (`reference_candidate_kinds`, `NON_TARGET_KINDS`,
  `CODE_KIND_PRECEDENCE`), which the registry already defines per language. The store crate
  holds no language knowledge.
- **Process-agnostic.** The store knows nothing of runs, units or gates. It describes a commit,
  and whoever moves HEAD calls `open_current`.
- **No external systems.** Git is read through the existing worktree crate, and no new
  dependency is added. Discovery (`rigger_worktree_git::discover::discover`) alone decides that
  no repository encloses a directory, which then uses `DirTreeSource`; git refusing inside a
  repository is an error wherever a repository is resolved, never a directory store.

---

## 16. Acceptance

**Behaviour:**

- `advance_is_path_independent`: advancing A->B gives the same bytes as advancing empty->B.
- `advance_reextracts_only_changed_blobs`, using a counting `Extract` double.
- `advance_reads_git_objects_never_worktree_bytes`, using a worktree whose bytes differ from HEAD.
- `a_reader_in_a_unit_worktree_advances_from_the_operator_checkout_head`, using a unit worktree
  on a branch one commit ahead: the stamp stays on the operator checkout's HEAD, and the reader's
  label counts the differing file.
- `a_fingerprint_change_advances_from_empty`.
- `a_change_to_the_facts_ships_with_a_generation_bump`: each bundled language's tags generation
  is pinned to a digest of the facts read over that language's golden fixtures, and the facts
  generation to a digest of the facts read over the design, rationale and workflow fixtures.
- `a_corrupt_snapshot_is_treated_as_absent`.
- `a_reader_never_sees_a_partial_snapshot`, and
  `a_crash_between_renames_leaves_the_old_stamp_current`, both using a fault-injecting publish.
- `two_advancers_converge_on_one_snapshot`.
- `code_view_answers_the_golden_of_the_retired_fold`: a fixture tree with a row for every
  resolver rule, checked against a golden captured from today's fold.
- `a_file_change_never_rewrites_another_files_facts`.
- `product_tiers_ignore_test_candidates`: a `#[cfg(test)]` helper sharing a product leaf
  changes no product tier, frontier or placeholder choice.
- `migration_keeps_a_decision_governing_a_tree_file`.
- `the_honesty_label_says_the_answer_describes_the_worktree`,
  `an_overlaid_view_answers_every_hit_and_withholds_none`, and
  `an_uncomparable_worktree_withholds_exactly_the_nodes_whose_facts_came_from_a_file`.
- `proof_counts_survive_the_tests_exclude_filter`.
- `groupings_never_cluster_test_entities`.
- `tests_include_attaches_each_test_to_its_plurality_community`.
- `migration_refuses_when_a_record_would_be_lost`, and
  `migration_refuses_when_a_record_names_a_grouping`.
- `derived_types_are_refused_by_the_log`: GenerationIngested and the three grouping types.
- `overlay_merges_changed_files_and_describes_the_worktree`, `overlay_masks_deleted_files`,
  `overlay_adds_untracked_files`, `overlay_memoises_by_content_hash`,
  `resolution_over_the_overlay_describes_the_worktree` and
  `groupings_under_the_overlay_are_labelled_with_the_stamp`.
- The facts memo on disk: `a_one_shot_read_extracts_each_content_once_and_answers_the_worktree`
  (a file edited back and forth, each answer compared with a fresh extraction),
  `a_damaged_entry_reads_as_absent_and_is_replaced`, `an_unwritable_memo_leaves_the_answer_alone`,
  `an_unwritable_memo_fails_before_it_encodes`, `writers_of_one_entry_leave_it_whole`,
  `a_reap_keeps_the_recently_read_entries_of_the_kept_fingerprints_within_the_cap`,
  `a_read_entry_outlives_one_read_before_it`,
  `an_advance_reaps_the_memo_to_the_fingerprints_the_store_keeps`,
  `two_fingerprints_alternating_reads_extract_once_each`,
  `an_open_that_extracts_reaps_the_memo`, `a_reaper_racing_reads_fails_closed_to_extraction`,
  `reset_derived_clears_the_code_facts_memo_only_once_the_delete_may_run`,
  `a_writer_racing_the_memo_clear_leaves_a_line_naming_what_is_left`,
  `validate_reports_footprint_by_category_and_flags_a_dead_share_breach` and
  `init_project_ignores_the_code_facts_memo_by_the_code_store_line`.
- `a_units_blast_radius_describes_the_units_own_worktree`: a file the unit's first attempt added
  to its worktree is in the second attempt's recorded seed, read from that worktree.
- `a_grammars_tags_query_compiles_once_per_process`: every lookup of a grammar and query pair
  returns the one compilation; `a_capture_the_tags_reading_does_not_read_fails_to_compile`;
  `one_sweep_attributes_every_reference_as_the_rule_attributes_it_alone`.
- `the_overlaid_worktree_answers_what_a_commit_of_its_content_answers`: the overlay of a worktree
  answers what the store advanced to a commit of the worktree's content answers, over the
  resolver's tree with a changed file that flips another file's test-ness and proofs, under each
  tests filter, whole and around every node, groupings excepted.

**Cost (wall clock through the installed binary on this repository; Done-when also asserts
operation counts through a counting view double):**

| Operation | Budget |
|---|---|
| `--around` | <= 50 ms |
| whole default view | <= 150 ms |
| advance after one changed file | <= 3 s |
| advance from empty | <= 8 s |

**One-time equivalence (run once on this repository before the fold is deleted):** the composed
view at a commit is compared with a fresh fold-based build at the same commit. Differences are
listed by class. Only these classes are expected:

- dead rows the fold kept;
- groupings recomputed and numbered deterministically;
- concepts no longer clustering decision edges;
- test entities present under `tests=include`.
