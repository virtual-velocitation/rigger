# 137 - a table captures an enclosing node at any depth

## Goal

A tags query has no ancestor operator, so a table that stages a name only inside an enclosing
node spells one pattern per nesting depth, and a name nested past the last one is cut with no
word:

- Python: three type arms (`crates/rigger-grounder/src/grounder/symbols/registry.rs:695-703`)
  stage a capitalised identifier "within three levels" (`:631-632`) of a `type` node. In
  `typing.Optional[typing.List[Box]]` the grammar puts `List` four levels down, since a
  `generic_type` needs an identifier head, and a later attribute arm stages it as a `field`
  mention, not a `type`.
- Predicates: the query cursor applies the text predicates (`#eq?`, `#match?`, `#any-of?`,
  their negations). tree-sitter 0.25.10 files every other operator under
  `Query::general_predicates`, `Query::property_settings` (`#set!`) or
  `Query::property_predicates` (`#is?`, `#is-not?`), and `CompiledTags::compile`
  (`crates/rigger-grounder/src/grounder/symbols/extract.rs:429-467`) reads none of them.
  - The defect fixed here: such an operator compiles as a silent no-op, so a misspelt `#mtach?`
    is not caught.
  - A fact that stays: the upstream JavaScript tags query (`registry.rs:528`, `:867`) carries
    five `#strip!` and five `#select-adjacent!`, the upstream Go one (`:887`) two `#strip!` and
    two `#set-adjacent!`; all three are accepted by name and not evaluated.

This spec adds `(#within? @cap "K")`: a match stands only when some ancestor of the captured
node is of kind `K`. The Python table then states an annotation name at any depth in one
pattern, and every operator a table writes is evaluated, accepted by name, or refused.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Tags compile (`CompiledTags::compile`) | `extract.rs:429-467` | Reads each pattern's three predicate lists, parses `#within?` into `CompiledTags::within_walks` and refuses what no walk can mean, under the `symbols: tags config:` prefix it already uses. |
| Match loop (`CompiledTags::tags_in`) | `extract.rs:554`; next match `:579`, capture loop `:586`, file doc `:606`, dedup `:644-658` | Drops a match whose walk fails right after `matches.next()`. |
| Compile once per process (`LanguageEntry::tags`); `a_grammars_tags_query_compiles_once_per_process` (rs, js, jsx, ts, tsx) and `every_registered_language_resolves_and_extracts_a_definition` (rs, cs, js, ts, go, py) compile every entry between them | `registry.rs:765`, `:1466`, `:1568` | Unchanged. The two tests hold each entry's query to the new checks. |
| Generation macro (`python_tags_generation!`) | `crates/rigger-grounder/src/grounder/symbols/model.rs:296-300` | The adoption bumps it; `GRAMMAR_TAGS_VERSION` (`:338`) and the code store's extractor fingerprint move with it. |
| Goldens (`an_extraction_change_ships_with_a_grammar_tags_version_bump`, `a_change_to_the_facts_ships_with_a_generation_bump`, `GOLDEN_SOURCES`) | `registry.rs:1977` (Python row `:1998`), `crates/rigger-grounder/src/facts.rs:2160` (Python row `:2180`), `registry.rs:1677` | The adoption re-pins both Python rows and adds golden lines. `PINNED_FACTS` does not move. |
| Facts table (`python_stages_its_row`) | `crates/rigger-grounder/tests/facts_python.rs:41` | Gains the driving row. |

**THE PREDICATE, decided here.**

- Form: `(#within? @cap "K")`, exactly two arguments: a capture of the pattern and a node kind.
  A match stands when some ancestor of the captured node, the node itself excluded, is of kind
  `K`, and is dropped otherwise. Several `#within?` on one pattern must all stand.
- `within_of` parses one into `WithinWalk { capture, kind }`. `CompiledTags::within_walks` holds
  each pattern's walks by pattern index; a pattern with none never walks. `walk_stands` keeps a
  match when every walk of its pattern stands.
- A walk is one descent from the root `tags_in` already takes. At each node: the captured node
  drops the walk; a node of kind `K` (compared by `Node::kind`) stands it; any other gives way
  to its child holding the captured node (`Node::child_with_descendant`, which can return the
  captured node itself), and `None` drops. So the root is tested, the captured node never is,
  and a captured root drops. No `Node::parent` (which descends from the root on each call), no
  cursor and no field read. In a re-parsed token tree the walk sees only that tree's ancestors;
  a table that needs an enclosing node of the file's own tree does not use `#within?` in a
  re-parsed language.

**THE COMPILE CHECKS, decided here.** `KNOWN_PREDICATES` is `within?`, `strip!`,
`select-adjacent!` and `set-adjacent!`; its doc says in one sentence that the last three are
accepted and not evaluated. A text predicate never reaches the check, since tree-sitter files it
apart. `compile` refuses, under the `symbols: tags config:` prefix so the error reaches every
caller the way today's capture refusal does:

- an operator outside `KNOWN_PREDICATES`, and any `#set!`, `#is?` or `#is-not?`: "the predicate
  #X is not one a tags query takes: #within?, #strip!, #select-adjacent!, #set-adjacent! or a
  text predicate";
- a malformed `#within?`: "#within? takes a capture and a kind: ..." naming a first argument
  that is not a capture, no kind, or a third argument. Each "no kind" shape, a second argument
  missing and a capture in its place, is its own refusal row;
- a kind that is not a named kind: it counts as named only when
  `Language::id_for_node_kind(kind, true)` is non-zero and `Language::node_kind_for_id(id)` is
  `Some(kind)`, so every prefix of `ERROR`, the empty string included, is refused and `"ERROR"`
  itself compiles: "#within? names `k`, which is no named kind of the grammar";
- a supertype kind (`Language::node_kind_is_supertype`), which no node shows: "#within? names
  the supertype `k`, which no node is";
- a capture its pattern does not quantify `One` (`Query::capture_quantifiers`): "#within? walks
  from @name, which its pattern does not capture once".

A kind the grammar only ever produces as a leaf passes the checks and drops every match; this is
accepted, since the binding exposes no terminal test, and a table names only kinds that hold
children.

**ABSENT CAPTURE, decided here.** The `One` check means a walk's capture is present in every
match of its pattern. A text predicate, by contrast, holds vacuously when its capture is absent.
A table that needs a walk from an optional capture splits the pattern into its two shapes.

**THE DROP, decided here.** Right after `matches.next()` (`extract.rs:579`), `tags_in` runs
`walk_stands` and, on a drop, goes to the next match before the capture loop (`:586`). So a
dropped match makes no tag, sets no file doc (`:606`) and never enters the dedup (`:644-658`),
where, as the earlier pattern, it would have replaced a later pattern's tag on the same name.

**THE PYTHON TABLE, decided here.** The three type arms become one, in place in `PYTHON_TAGS`
(`registry.rs:640`):

```
((identifier) @name @reference.type (#match? @name <capitalised>) (#within? @name "type"))
```

- Kind change: a capitalised name four or more levels inside a `type` becomes a `type` mention
  where a later arm gave it `field` or `constant`, or none staged it. Shallower ones are
  unchanged, one in no `type` drops to the later arms, and an earlier call pattern still tags.
  A capitalised field qualified by a capitalised object inside an annotation (`Config.MIN` in
  `Annotated[int, Field(gt=Config.MIN)]`) becomes an unqualified type mention at depth four or
  more, as it already does within three levels today; this loss is accepted.
- Driving row: `def fit(k: typing.Optional[typing.List[Box]]):\n    pass\n`, with `type`
  mentions of `Optional`, `List` and `Box`; red under the three arms, where `List` is a `field`
  mention. `cases` grows from 20 to 21 rows.
- The doc at `:631-632` says "at any depth". Golden lines, one level past the old arms:
  `def nest(k: typing.Optional[typing.List[Box]]):` and `    return k`.

**WALK COST, decided here.** Every capitalised identifier starts one walk: to the outermost
`type`, or its whole path outside any. `Node::child_with_descendant` steps through each level's
children from the first, so a walk costs the sum of its path's sibling indices, quadratic in a
wide node's width: a module or list literal of 5,000 elements each holding a capitalised name
costs about 12.5M child steps. No gate times extraction (`tests/read_budgets.rs` times reads over
a graph `build_graph` builds untimed, `:316`). The single `#within?` pattern ships
unconditionally, and this cost is accepted.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green. No new event
  type: the walks live in memory in `CompiledTags`. OS-agnostic: the walk is a pure tree read.
- The engine's production code names no node kind and no language; kinds reach it from a table.
- The adoption bumps Python's generation and re-pins its two golden rows in one commit. The
  engine criteria move neither: no table uses `#within?` before the adoption, and none holds a
  refused operator (the registry writes only `#match?`, `#not-match?`, `#eq?`; upstream: Notes).
- Interim dead code: until A DROPPED MATCH LEAVES NO TRACE lands, `CompiledTags::within_walks`,
  `WithinWalk`'s fields and `walk_stands` have no production reader under the clippy gate's
  `-D warnings`; each carries `#[allow(dead_code)]` until that criterion removes every one.
- Line numbers are read at 8143f3f70; a unit finds code by its name.

## Done when

- [ ] THE WALK PREDICATE PARSES AND THE COMPILE CHECKS REFUSE WHAT NO WALK CAN MEAN: a
  table-driven test proves `CompiledTags::compile` keeps each `#within?` as a `WithinWalk` of its
  capture and kind in `CompiledTags::within_walks` (rows: one, two on one pattern, none). A
  second table proves `compile` refuses with its named error a misspelt `#mtach?`, `#set!`,
  `#is?`, `#is-not?`, a first argument that is not a capture, a missing second argument, a
  capture as the second argument, three arguments, a kind the grammar lacks, a prefix of `ERROR`
  (`"ERR"`), the empty string, a supertype kind and a capture inside an optional group, and
  compiles `#strip!`, `#select-adjacent!`, `#set-adjacent!` and a well-formed `#within?`. The two
  registry compile tests (EXISTING MECHANISMS) stay green, so every entry passes the checks.
  This criterion OWNS `WithinWalk`, `within_of`, `CompiledTags::within_walks`, the predicate
  reads in `compile`, every refusal with its message, and `KNOWN_PREDICATES` with its doc
  sentence. The walk is criterion A WALK STANDS ONLY INSIDE ITS KIND's, NOT this one's.
- [ ] A WALK STANDS ONLY INSIDE ITS KIND: a table-driven test, its queries compiled through the
  extract tests' `compiled` helper (`extract.rs:3815`), proves `walk_stands` keeps a match when,
  for each walk of its pattern, some ancestor of the captured node is of the walk's kind, and
  drops any other. Kept rows: the kind as the parent; the kind two hundred levels up (the source
  built by a loop); a nearer and a farther ancestor both of the kind. Dropped rows: no ancestor
  of the kind; a captured node of the kind with none above it; two `#within?` on one pattern
  with one failing. This criterion OWNS `walk_stands` with its one descent from the root.
  Parsing is criterion THE WALK PREDICATE PARSES AND THE COMPILE CHECKS REFUSE WHAT NO WALK CAN
  MEAN's, and the call in `tags_in` criterion A DROPPED MATCH LEAVES NO TRACE's, NOT this one's.
- [ ] A DROPPED MATCH LEAVES NO TRACE: a table-driven test proves `CompiledTags::tags_in` skips a
  match whose walk drops before its captures are read. Rows: a dropped earlier pattern and a
  kept later pattern naming one name node, which stages the later pattern's tag; a dropped match
  holding a doc capture and no tagged capture, which leaves the file doc unset; a kept match,
  which makes its tag as before. This criterion OWNS the walk call in `tags_in` before the
  capture loop and the removal of the interim dead-code allowances (Global constraints). The
  walk itself is criterion A WALK STANDS ONLY INSIDE ITS KIND's, NOT this one's.
- [ ] THE PYTHON TABLE STAGES AN ANNOTATION NAME AT ANY DEPTH: `python_stages_its_row` proves
  `PYTHON_TAGS` stages a capitalised name at any depth inside a type node as a type mention:
  its new driving row holds type mentions of Optional, List and Box, and every existing row
  keeps its whole mentions list. `GOLDEN_SOURCES` gains the golden lines,
  `python_tags_generation!` becomes `python-tags-v3`, and the Python rows of the two golden
  tests (EXISTING MECHANISMS, Goldens) are re-pinned. This criterion OWNS THE PYTHON TABLE's
  walk pattern, the removal of the three type arms, their doc, the new facts row and the
  generation. The engine is the first three criteria's, NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: a pattern with no `#within?` never walks, so a table with none extracts as today;
  in a file with no `type` node every match of the Python pattern drops.
- **Repeated**: compile runs once per process, and a second extraction of a file reaches the
  same verdicts. Two `#within?` naming one kind from one capture stand or drop together; from
  two captures, each walk decides alone, and THE PREDICATE's "all must stand" rule applies.
- **Reverted**: reverting the adoption reverts its generation and pins in one commit, so the
  fingerprint moves back and a store written under the reverted set is re-extracted.
- **DROPPED**: a dropped match leaves no trace (THE DROP); the three Python type arms go; a
  refused operator or a malformed `#within?` fails the compile, never dropped with no word.
- **Concurrent**: `CompiledTags` is only read once compiled, and a walk keeps no state.
- **Crash-resume**: the walk is a pure function of the tree; nothing is persisted.
- **Cold start**: `GRAMMAR_TAGS_VERSION` is part of the code store's extractor fingerprint
  (`FactsExtractor`'s `fingerprint`), so a store from before the adoption is re-extracted.
- **Existing data**: every tags query is a compiled-in table (`LanguageEntry::tags_query`, a
  `&'static str` only `LanguageEntry::tags` compiles), so no project's query meets the refusals.

**Bounded shapes that stay.** Python's call, base, attribute and constant patterns keep theirs.

**The C# spines keep their bound.** `CSHARP_SPINE_BOUND` stays 16: a walk through listed kinds
would stop staging chains that today's any-kind spines stage and no facts row pins those, and a
chain past 16 links has no observed case.

**OUT of scope: evaluating `#strip!`, `#select-adjacent!` and `#set-adjacent!`.** The adjacency
pair would close `adv-s117c29-go-doc-ignores-adjacency`, `adv-s117c30-doc-span-ignores-adjacency`
and the first part of `sc-13c4b0ebcdd992c7-2-6` (the upstream `(comment)* @doc .` capture takes
a whole comment run); its second part, `//` markers kept in Go and JavaScript doc text, is
`FactsExtractor::doc_text`'s (`crates/rigger-grounder/src/facts.rs:321-331`). Either is a
separate spec, superseding the decision `s117-c10-capture-as-is`.

**Verified by running at 8143f3f70:**

- tree-sitter-python 0.23.6 parses `def fit(k: typing.Optional[typing.List[Box]]):` with `List`
  under attribute, subscript, subscript, type, typed_parameter, parameters,
  function_definition, module, and `Box` under subscript, subscript, type and the same chain.
  `x: Dict[str, List[Box]] = 1` reads as `generic_type` nodes, each name under its own `type`.
- The upstream tags queries the registry composes carry, as non-text operators, exactly
  JavaScript's five `#strip!` and five `#select-adjacent!` and Go's two `#strip!` and two
  `#set-adjacent!`: none in TypeScript's, and no `#set!`, `#is?` or `#is-not?`. Walk cost is
  untimed and accepted (WALK COST).

## Landing order

Strictly in order, none beside another: each criterion needs what the one before adds.

1. THE WALK PREDICATE PARSES AND THE COMPILE CHECKS REFUSE WHAT NO WALK CAN MEAN.
2. A WALK STANDS ONLY INSIDE ITS KIND: `walk_stands` reads `WithinWalk`.
3. A DROPPED MATCH LEAVES NO TRACE: it calls `walk_stands`, and a walk's capture is in every
   match only under the `One` check (ABSENT CAPTURE).
4. THE PYTHON TABLE STAGES AN ANNOTATION NAME AT ANY DEPTH: before the drop its pattern would
   tag every capitalised identifier as a type; `type` is a named, non-supertype kind.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here; the moved
   `GRAMMAR_TAGS_VERSION` makes the next graph build re-extract the code store.
