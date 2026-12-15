# 161 - a term holding `::` locates what its qualifier keeps

## Goal

`rigger graph --show`, `--around` and `--lookup`, and the `rigger_graph` tool's `show`, `around`
and `lookup`, locate a term through `ContextGraph::locate`, whose rule is `named_by`
(`crates/rigger-domain/src/composed.rs`): the term as a leaf, else its path leaf kept when the id
ends in `::<term>`, else its first segment read as a file. A `::` term whose qualifier the id spells
another way misses all three. An implementation's generics and a trait implementation's header
stay in the id, so `show ReadGraph::new` answers not-found beside
`src/cli/mod.rs::ReadGraph<'r>::new`, and so do `Server::graph_answer` and `Composed::locate`
(Notes). Lookup then falls back to its name index and labels every definition of the leaf `exact`.
A trait the tree declares is not among these: the second step answers `Tr::m` with its declaration.

The resolver already reads a qualifier for calls: `Resolver::kept` keeps the candidates whose
parent is a definition the qualifier names or an implementation of it, else a trait such an
implementation implements, and the call `ReadGraph::new(..)` in `cmd_graph` lands on
`ReadGraph<'r>::new` by it. This spec locates a `::` term that the first three steps name nothing
for, among every definition shown or hidden, by that rule, over the near half every surface reads.

This spec changes exactly these: a fourth step of `named_by`; `Resolver::qualified_ids`; a
`qualified_ids` method on `CodeHalf` and on `ContextGraph`, answered by `Near` and `Composed`; the
type `QualifiedIds`; the signatures of `named_by`, `shown_candidates` and the free `locate`, with
`named_by` and `in_file` made `pub(crate)`; the docs of `ContextGraph::locate`, `Located`,
`named_by`, `hidden_named`, the free `locate`, `Resolver::kept`, `cmd_graph_show` and the
`locate_default` module and its test; and the tests that pin those.

OUT: member qualifiers (`T.x`); a file-qualified term, which the third step answers when its rest
is a leaf and which stays not-found when its rest holds `::` (`src/cli/mod.rs::ReadGraph::new`);
reading a qualifier of several segments (`m::T::new`) by its last one, since a call's qualifier is
read whole; a module qualifier the tree holds as a file (`query::path_leaf`), whose top-level
definitions have no parent for `kept` to keep; lookup's tiers, so a term whose qualifier keeps
nothing still lists every definition of its leaf as `exact` (a leaf tier is a later spec's);
lookup's test-hit count, which stays by leaf; a trait the extractor stages no implementation
mention for (a standard-library, prelude or standard-imported trait), until the extractor stages
one; binding a call by its receiver; the impl-self retag, its own spec's.

## Design

**EXISTING MECHANISMS JOINED.**

| Mechanism | Home | Taken here |
|---|---|---|
| `named_by`, `in_file` | `composed.rs` | What a show names; its three steps keep their order |
| `Resolver::kept`, `parents`, `candidates` | `resolve.rs` | The qualifier rule over the leaf |
| `Pool::of`, `Pool::admits` | `resolve.rs` | The implementations a candidate is judged under |
| `CodeHalf`, `DownHop` | `composed.rs` | `Near` answers the decision; `Whole` keeps the default |
| `split_path`, `path_leaf`, `is_path_qualified` | `query.rs` | The cut at the last `::` |
| `ContextGraph::locate` | `contextgraph.rs` | The one locate every show, around and lookup reads |
| `show_tests_hidden`, `hidden_named` | `contextgraph.rs`, `composed.rs` | The hidden count |

**THE QUALIFIER STEP, decided here.** `named_by(query, named, qualified)` gains a fourth step,
reached when its first three name nothing: it answers the ids `named(path_leaf(query), None)` reads
that `qualified(query)` holds, sorted. A term an earlier step answers keeps that answer.

**ONE DECISION PER TERM, decided here.** Whether the fourth step answers anything is one fact per
term, read over every definition, shown and hidden together, and never by the filter.
`Near::qualified_ids(term)` answers none unless `is_path_qualified(term)` holds and `named_by(term,
every, none)` names nothing, where `every(leaf, file)` answers the ids of
`Resolver::candidates(leaf)`, product and test, in `file` by `in_file`, and `none` keeps nothing;
it then answers `Resolver::qualified_ids(qualifier, leaf)` with `(Some(qualifier), leaf) =
split_path(term)`. Both reads take that one fact: `shown_candidates` intersects it with the shown
definitions and `hidden_named` with the hidden tests, so the filter splits the fourth step's answer
into shown candidates and a hidden count as it splits the first three's today. The shown
definitions and the hidden tests are each among `candidates` (Notes), so when the first three name
nothing among every definition they name nothing in both reads, and when they name anything the
fact is empty and the fourth step answers nothing under any filter.

Cost: the decision reads `candidates` for the leaves the first three steps read (the term, its path
leaf and its rest), each one `defs_named` pass the resolver caches per leaf, where the shown read's
`leaf_nodes` makes that pass and more. It runs only for a `::` term once a read's own first three
name nothing, a show's second read hits the cache, and `parents` is cached per qualifier and pool,
so it adds no pass beyond what the first three steps read.

**WHAT A QUALIFIER KEEPS, decided here.** `Resolver::qualified_ids(&self, qualifier, leaf) ->
Vec<String>`, beside `Resolver::down_hop`, answers the ids of `candidates(leaf)` that `kept` keeps,
sorted and deduplicated, each judged in the pool its own test-ness names (`Pool::of`): the product
candidates among themselves under `Pool::Product`, the test candidates among every candidate under
`Pool::All`, so a test implementation never moves a product answer, as `parents` holds for edges.
It keeps every kind, and show's `Admitted::Named` applies where the fourth step reads `named`.
`narrowed`'s fallback to the unqualified rule is not taken: a show naming every definition of the
leaf is not a locate. `kept`'s doc names `qualified_ids` as its third reader.

**THE READ PATH, decided here.** `type QualifiedIds<'a> = &'a dyn Fn(&str) -> Vec<String>` sits
beside `DownHop`. `shown_candidates(graph, query, qualified)` and the free `locate(graph, entity,
qualified)` pass it on. `<Composed as ContextGraph>::locate` passes `&|term|
self.code.qualified_ids(term)`, as `calls` passes `down_hop`. `hidden_named(graph, query)` keeps
its signature and passes `&|term| graph.qualified_ids(term)`. `CodeHalf::qualified_ids(&self, term)
-> Vec<String>` defaults to none, its doc saying in one sentence that a whole half answers none
because no production `locate` reads one; `impl CodeHalf for Near` holds the decision, reading
`self.state().graph.resolver()` as its `referrers` does; `Whole` and `Arc<Whole>` keep the default.
`ContextGraph::qualified_ids` has that shape and default; `Composed` answers
`self.code.qualified_ids(term)`. `show_tests_hidden`, its callers, `Located` and every double stay.

**CONSIDERED AND NOT USED.**

- A decision per read: under `Tests::Include` a test id spelling the term drops the product answer
  the default filter shows, and a trait-declared term reaches test implementations under
  `Tests::Only` and in the default hidden count where the shown read answers the declaration.
- The `located` gate, the hidden read deciding over the ids the show located: a decision per filter.
- The decision over each read's own `named`: a second pass, where `candidates` is the cached read.
- `Whole` answering the decision: no production `locate` reads a `Whole`, which holds no view and
  drops its resolver (Notes), so an answer there charges every production open for a test's read.
- The fourth step joining the second's answer: the declaration is the definition `Tr::m` names.
- A `Neighbors` method, or `kept` made `pub(crate)` behind a `CodeGraph` method: `named_by` reads
  names through a closure, and `qualified_ids` beside `down_hop` keeps the split in its one home.
- A qualifier rule in the lookup: lookup reads `located` first, so one rule answers all three verbs.
- `down_hop`'s pools: under the default filter they keep no hidden test, so the count misses one.
  One pool of every candidate: a test implementation moves a product answer.

**Corners, decided here.**

- Several candidates: two product types named `R` in two files, each `impl<'x> R<'x>` defining
  `new`, answer `R::new` with both, so show and around list them and lookup labels them `exact`.
- Shown tests: under `Tests::Include` the fourth step answers the product and test candidates the
  qualifier keeps, sorted. Under `Tests::Only` it answers the test ones.
- A trait the tree declares: `Tr::m`, `CodeView::stamp` and `ContextGraph::locate` end their
  declarations' ids, so the second step names each among every definition and the fourth step
  answers nothing: each keeps its HEAD answer and hidden count under every filter, a test
  implementation of the trait included.
- A term a test id spells, the accepted cost: `tests/t.rs::S::new` ends in `::S::new`, so the fourth
  step answers nothing for `S::new` under any filter. The default filter shows nothing and counts
  one hidden test, `include` and `only` show the test, and the product `s.rs::S<'s>::new` is reached
  by its spelled id, `S<'s>::new`, not by `S::new`.
- No candidate: a qualifier keeping none (`Composed::decode`, a module or file name, a
  standard-library trait) answers `None`, so show and around answer not-found with nearest names
  and lookup falls to its name index. A term whose kept candidates are all hidden tests answers
  `None` under the default filter, its hidden count naming them.
- A whole half (`halves`' whole half, `ViewedRecords`, `RecordsOnly`) answers every term as at HEAD.
- Empty input: an empty term, qualifier (`::new`) or leaf (`R::`) keeps nothing, so `None` as today.
- An exact id: the free `locate` answers it before any step, and a typed id the first three do not
  name (`src/cli/mod.rs::ReadGraph<'r>::new`) has a qualifier holding a file, which keeps nothing,
  so its hidden count stays.
- A bare flat node whose id is the term yields to the fourth step's shown definitions as it yields
  to the first three's, by `locate`'s deferral; the decision reads definitions only.
- Concurrent edit and DROPPED: each call reads the one graph its surface composed and persists
  nothing, so an edit, or a definition or implementation dropped from the tree, lands at the next.
  Existing data: no store, event, record, config or schema change, and no rebuild.
- An uncomparable tree and the light lane hold no code node, so the fourth step answers nothing.

**WHAT STAYS.** The first three steps and their order; `kept`'s split, `parents`, `narrowed`,
`down_hop` and every edge they draw; `Located`, `show_tests_hidden` and its callers, and every
renderer; lookup's tiers, text and prose sections and its test-hit count.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, record field, config key, verb, argument or tool, and no prompt-surface text.
- Language agnostic: the term is cut at `PATH_SEPARATOR` and kept by the resolver's name-only rule.
- A term the first three steps answer is answered as at HEAD on every surface, its hidden count
  included.
- No interim tree holds an uncalled non-test function. Tests are table-driven, a test shape exists
  once, and fixtures are named and shared.

## Done when

- [ ] A QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS: when `named_by`'s first three steps name
  nothing among every definition, shown and hidden, for a term `is_path_qualified` holds, its fourth
  answers the definitions of the leaf that `Resolver::qualified_ids` keeps for the qualifier, in
  each read over that read's own definitions, through `CodeHalf::qualified_ids`, which `Near`
  answers and `Whole` leaves at its default none, and `ContextGraph::qualified_ids`, which the free
  `locate` takes as a `QualifiedIds` closure and `hidden_named` reads. A table test
  `a_qualified_term_locates_what_its_qualifier_keeps` in `crates/rigger-domain/src/near.rs`, over
  `narrowing_fixture`, `Indexed::default()` and `test_support::halves`, each row naming its half,
  proves under `Tests::Exclude` that on the near half `FactsView::stamp` locates
  `src/code_view.rs::CodeView::stamp`; that on both halves `FactsView::new` locates by its suffix
  and `Composed::decode` and `::new` locate nothing; that on the near half `FactsView::stamp` under
  `Tests::Only` locates nothing; and, the declared difference, that on the whole half
  `FactsView::stamp` locates nothing. A table test
  `a_qualified_term_answers_what_its_qualifier_keeps_under_every_filter` in
  `tests/graph_show_periphery.rs`, in the `symbols` lane, over the shared fixture `QUALIFIED` in
  `tests/common/fixtures/qualified_sources.rs` (Notes name its files), proves for each row below
  that the tool's `show` of the term under that `tests` filter answers that `status`, that `site`
  id or those `candidates`, and that `tests_hidden`, and that its `around` at depth 0 answers that
  `status` with that `seed` or those `candidates`:

  | Term | Filter | Answer | `tests_hidden` |
  |---|---|---|---|
  | `R::new` | default | many `q.rs::R<'q>::new`, `r.rs::R<'r>::new` | 1 |
  | `R::new` | `include` | many those two and `tests/t.rs::R<'t>::new` | 0 |
  | `R::new` | `only` | one `tests/t.rs::R<'t>::new` | 0 |
  | `S::new` | default | none | 1 |
  | `S::new` | `include`, `only` | one `tests/t.rs::S::new` | 0 |
  | `S<'s>::new` | default, `include` | one `s.rs::S<'s>::new` | 0 |
  | `S<'s>::new` | `only` | none | 0 |
  | `Tr::m` | default, `include` | one `r.rs::Tr::m` | 0 |
  | `Tr::m` | `only` | none | 0 |

  A table test `a_qualified_lookup_names_what_its_qualifier_keeps` in
  `tests/combined_lookup_periphery.rs`, in the `symbols` lane, over `built` with `QUALIFIED`,
  proves `cli_lookup` and `mcp_lookup` print under `### R::new` the line `exact match: 2 entities`
  and under `### new` the line `exact match: 3 entities`. With the change reverted the `R::new`
  rows and the near half's `FactsView::stamp` row under `Tests::Exclude` fail: those terms locate
  nothing, `R::new` counts `tests_hidden` 0 under every filter, and lookup prints `exact match: 3
  entities` under `### R::new`. The `S::new` and `Tr::m` rows hold before and after and fail when
  each read decides for itself: `S::new` then shows `s.rs::S<'s>::new` by default, and `Tr::m`
  counts `tests_hidden` 1 by default and shows `tests/t.rs::<U as Tr>::m` under `only`. The
  whole-half row fails when `Whole` is made to answer the decision, the trigger to revisit
  CONSIDERED AND NOT USED's fourth entry. The other rows hold before and after. This criterion
  OWNS every change the Goal lists, `QUALIFIED` and the three tables; lookup's tiers and their
  labels, and a `Whole` answer, are NOT this one's (OUT and CONSIDERED AND NOT USED).

## Notes

**What HEAD does.** Every probe below read the graph labelled `0cb824cc4`, the working tree's HEAD,
through the `rigger_graph` tool; `resolve.rs`, `composed.rs`, `near.rs`, `contextgraph.rs` and both
periphery test files are unchanged from `e26d85924` to it.

- `named_by` is read by `shown_candidates`, read only by the free `locate`, whose one production
  caller is `<Composed as ContextGraph>::locate` (tests call the method), and by `hidden_named`,
  read only by `show_tests_hidden`.
- `show` answers `status` `none` for `ReadGraph::new`, `Server::graph_answer` and
  `Composed::locate` under the default filter and under `include`, `tests_hidden` 0, so the first
  three name nothing among every definition and the decision is open; `one` for
  `CodeHalf::down_hop`, whose id spells its qualifier; and `one` with the trait's own item for
  `CodeView::stamp` (a `declaration`, `tests_hidden` 0) and `ContextGraph::locate` (a `method`
  with a default body, `tests_hidden` 1).
- The facts `kept` reaches each by. `show ReadGraph` lists under "implemented by" `impl
  ReadGraph<'r>` (`src/cli/mod.rs:2098`), `impl ReadGraph<'_>` and `impl OpenGraph for
  ReadGraph<'_>`; `around` of the first shows it REFERENCES `src/cli/mod.rs::ReadGraph` and
  CONTAINS `ReadGraph<'r>::new`, the one `new` the three hold. `show
  crates/rigger-dash/src/mcpserver.rs::Server` lists `impl Server<'a>` (`mcpserver.rs:132`), which
  CONTAINS `Server<'a>::graph_answer`, the one definition named `graph_answer`. `show
  crates/rigger-domain/src/composed.rs::Composed` lists four implementations, among them `impl
  ContextGraph for Composed<'_, C>` (`composed.rs:1543`), which CONTAINS `<Composed<'_, C> as
  ContextGraph>::locate`; the free `locate` has no parent, and `ContextGraph::locate`'s parent is a
  trait, which only the traits tier reaches, so the own tier answers.
- The extractor's pins (`rust_tags_impl_headers`, `extract.rs`): an impl stages an `impl` mention of
  its self type by its base name, generics stripped (`impl<T> CodeView for FactsView<T>` stages
  `CodeView` and `FactsView`, `impl a::Draw for b::Local<u8>` stages `Draw` and `Local`); a prelude
  or standard-rooted trait stages none (`impl std::fmt::Display for Shape {}` stages only `Shape`,
  by `std_named`). No pin holds a lifetime parameter; the live `impl ReadGraph<'r>` and `impl
  OpenGraph for ReadGraph<'_>` above stage the self type with one.
- `Resolver::kept` and `parents` (`resolve.rs`) are private, read by `narrowed` and `down_hop`;
  `parents` takes every definition the qualifier names, every implementation enclosing an `impl`
  mention of it that `Pool::admits`, and the traits those headers name. `candidates(leaf)` reads
  every code definition named `leaf`, product and test, keyed `entity_id(file, local)`, cached.
- The shown definitions (`definitions`, over `leaf_nodes`, which reads the code half's
  `defs_named`) and the hidden tests (its `hidden_tests_named`) carry those ids. The record half's
  production writer (`ensure_node`, `sqlite.rs`) writes decision, artifact, lesson and finding
  nodes and no named code entity; a store migrated from an older layout is not checked.
- `Located`'s and `cmd_graph_show`'s docs (`src/cli/graph.rs`) list the forms `locate` resolves,
  the latter linking `Projector::locate`; the `locate_default` module and test docs
  (`contextgraph.rs`) name the sqlite `Projector` as overriding `ContextGraph::locate`, which it
  does not implement. `Composed`, the one production implementor, does, and this spec's docs name
  it. Every double, `Held` and `Defaults` (`lookup/tests.rs`) among them, keeps the default
  `qualified_ids`.
- `is_dev_only` (`crates/rigger-grounder/src/grounder/symbols/paths.rs`) makes every definition
  under a `tests` directory test code, so `QUALIFIED`'s `tests/t.rs` is hidden under the default
  filter. A `tests_hidden` count adds the hidden tests calling the one site (`hidden_provers`), and
  `QUALIFIED` holds no call. The tool's payload carries `tests_hidden` beside `none` and `many`:
  `show CritiqueDriver::new` answers `none` with 1, `show Server` answers `many` with 1.
- The resolver's pins: `several_narrowed_candidates_never_prefer_their_file` keeps candidates in
  several files for one qualifier and a test implementation beside them for a test mention, and
  `a_test_implementation_narrows_test_mentions_alone` passes a test implementation by for a
  product mention. Two definitions named the qualifier in two files are both read by `parents`,
  which takes every definition the name names; no pin holds that shape, and the `R::new` rows do.
- `Whole` (`composed.rs`) holds no view: `Whole::read` builds a `CodeGraph`, keeps its maps and
  drops the resolver. Show, around and lookup on the CLI and the tool read `ReadGraph::answer`
  (`src/cli/mod.rs`), which composes `Composed::near_head`; a `Whole` open serves `subgraph`,
  `calls` and `whole`.
- Lookup prints `{tier} match: {n} entities`, `entity` for one (`lookup/budget.rs`), and reads
  `located` before its name index, which lists every shown definition of the leaf as `exact`.

**Tests.** `QUALIFIED` holds `r.rs`: `struct R<'r>(&'r str);`, `impl<'r> R<'r> { fn new() {} }`,
`pub trait Tr { fn m(&self); }` and `impl Tr for R<'_> { fn m(&self) {} }`; `q.rs`: `struct
R<'q>(&'q str);` and `impl<'q> R<'q> { fn new() {} }`; `s.rs`: `struct S<'s>(&'s str);` and
`impl<'s> S<'s> { fn new() {} }`; and `tests/t.rs`: `use r::Tr;`, `struct R<'t>(&'t str);`,
`impl<'t> R<'t> { fn new() {} }`, `struct S;`, `impl S { fn new() {} }`, `struct U;` and `impl Tr
for U { fn m(&self) {} }`. Each row rests on the facts above: `R::new` on each `impl<'x> R<'x>`
staging `R`, the two product ones under `Pool::Product` and the test one under `Pool::All`; `S::new`
and `S<'s>::new` on the second step's suffix rule over `tests/t.rs::S::new` and `s.rs::S<'s>::new`;
`Tr::m` on the declaration's id ending in `::Tr::m` and on `impl Tr for U` staging `Tr` and `U`,
which a decision per read keeps under `Pool::All`; `new` on the first step. The near rows rest on
`narrowing_fixture` as its pin `a_qualified_call_narrows_its_candidates` reads it
(`FactsView::stamp` lands on `CodeView::stamp`, `FactsView::new` on `FactsView::new`,
`Composed::decode` on nothing); this spec does not edit it. Every existing test holds unchanged, the
`locate_default` test's docs re-worded: `composed_near_answers_every_search_as_composed_whole`,
`near_folds_qualified_callers`, `NAMED_TERMS` and `pinned`, the `resolves` table, the lookup parity
test and pins (bare names), and every sqlite, show, around and periphery test.

**Accepted as read.** The doc edits THE READ PATH and the `locate_default` fact name.

## Landing order

1. A QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS: one unit, `qualified_ids` landing along the
   whole read path with the fourth step that calls it, so no interim holds an uncalled function.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
