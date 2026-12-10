# 152 - around walks from what show locates

## Goal

`rigger graph --around <term>` and the `rigger_graph` tool's `around` take their term as a raw
seed. A bare name is no node id, so `around shell_command` and `around run_regenerate_command`
answer nothing, while `show` of the same names finds one definition each. The CLI turns an alias
into its canonical id before it walks (`ContextGraph::resolve` in `print_around`) and the tool
does not, so the two surfaces walk different seeds for one term. A term that answers nothing gets
a note on the CLI and a bare `{"nodes":[],"edges":[]}` from the tool, never show's not-found
answer, its nearest names or its hidden-tests count.

This spec changes exactly these: how `print_around` (`src/cli/graph.rs`) and the around half of
`Server::graph_answer` (`crates/rigger-dash/src/mcpserver.rs`) pick the seed; what the two answer
when the term locates several definitions or the walk holds no node; the empty-subgraph note in
`print_around_subgraph`; the docs that name around's seed or answer (`Located`,
`Around::tests_hidden`, `print_around`, `print_around_subgraph`, `graph_answer`, `tool_graph`,
`cmd_graph_show`'s NONE line, and the around sentence of
`docs/architecture-addendum-concept-graph.md`); and the tests and sweep rows that pin those lines.

OUT: cutting or paging the candidates and the hidden-tests call (the candidates spec); a term's
qualifier (the qualifier spec); directories; show's own resolution, which takes no alias step; the
`RIGGER_GRAPH` and `RIGGER_GRAPH_DEPTH` tool texts and `rigger graph`'s usage text; the doc of
`contextgraph::around`.

## Design

**THE SEED, decided here.** `contextgraph::locate_seed(graph: &dyn ContextGraph, term: &str) ->
Result<(String, Located), Error>`, in `crates/rigger-domain/src/contextgraph.rs` beside `around`,
returns the term through `ContextGraph::resolve` (its canonical id when an alias names it, else
the term as typed) and what `ContextGraph::locate` finds for that. `print_around` and the around
half of `graph_answer` each call it once, in place of the CLI's own `resolve` and its second
`locate` (which read only `unresolved`) and the tool's raw seed. It adds no tier: `locate` is
show's rule (an exact id, else `named_by`'s leaf, path and file-half steps), with no prefix or
fuzzy step, so a misspelt term never walks another node. A failing `resolve` or `locate` fails
the call as it does today. The `Located` doc's clause that an `--around` seed is never a bare name
looked up by its leaf is rewritten to say around seeds through `locate_seed`. The alias test
inserts its own `aliases` row, as `graph_around_fails_on_an_unreadable_alias` does, and
`common::cli::governed_project` stays unchanged: a row in the fixture would collide with that
test's insert on `aliases.alias`, the table's primary key.

**THE LABEL, decided here.** Each surface reads its label after `locate_seed`, after the walk when
one runs and after `show_tests_hidden` when around answers as show does, and before `nearest`,
which show also reads after its label. Its withheld count so covers what `locate_seed`'s site
reads withheld beside what the walk withheld. The CLI's label already counts today's second
`locate`; the tool's now counts the same reads, and the count is a union of ids, so a node both
reads withhold counts once.

**THE WALK, decided here.** ONE walks `contextgraph::around` from `site.id`. NONE walks from the
resolved term as typed, so a path no node holds still reaches its members (spec 117's rule). MANY
does not walk. The CLI's header is `subgraph around {around:?} (depth {depth}):` with `around`
bound to the id walked: an exact id prints its header as today, a bare name's header names the
definition walked, and an alias's header names its canonical id, a deliberate change from today's
header, which prints the alias as typed. The queried node's unresolved line reads
`site.unresolved` on ONE and none on a walked NONE, as today's second `locate` answers there. A
walk holding a node answers on the tool with today's object (`label`, `tests_hidden`, `nodes`,
`edges`) plus `"status": "one"` and `"seed": <the id walked>`, on ONE and on a walked NONE.

**MANY, decided here.** When `locate` answers several definitions, neither surface walks. The
CLI prints the label, the hidden-tests line from `contextgraph::show_tests_hidden(graph, seed,
&located)`, then `print_candidates(verb, term, &cands)`: `{verb} {term:?}: {n} candidates - the
name is ambiguous, re-run --{verb} on one id:` and one `  {id}   ({file})` line per candidate,
`term` being the term as typed. `print_show` calls it with `show`, so show's bytes are unchanged.
The tool answers `many_answer(label, &cands, tests_hidden)`, show's object (`label`, `status`
`many`, `candidates` of `id` and `file`, `tests_hidden`), which show's half of `graph_answer` also
returns; around's adds `"nodes": []` and `"edges": []`. An exact id of a bare flat node that
several definitions answer is MANY on around, as show answers it (`is_bare_flat_node`): spec
117's walk of a held flat id with several definitions ends, and its test is re-pinned to the
candidates.

**AN EMPTY WALK, decided here.** A walk holding no node, on ONE or on NONE, answers show's
not-found. The CLI prints the label, the hidden-tests line from `show_tests_hidden`, then, when
that count is 0, `print_not_found(verb, term, graph)`: `{verb} {term:?}: no such entity in the
graph (has it been built? try \`rigger graph build\`)` and, when `rigger::lookup::nearest`
answers, `  {nearest_line}`. The tool answers `none_answer(graph, term, label, tests_hidden)`,
show's object (`label`, `status` `none`, `tests_hidden`, and `nearest` when `tests_hidden` is 0),
plus `"nodes": []` and `"edges": []`. `show_tests_hidden` reads the resolved seed, while
`print_not_found`, `none_answer` and `nearest` read the term as typed, the split MANY makes. Show
calls both after its logged-site check, which stays show's (`logged_site`, `Sidecar::logged_site`):
around reads no log. Three cases follow from the rule and are decided with it:

- A graph holding no code name: the `symbols` lane's `nearest` answers an empty list, so the
  not-found line is followed by `  the graph holds no near name`, as show's miss on such a graph
  prints; the light lane's `nearest` answers nothing, so the not-found line stands alone.
- A worktree that cannot be compared: every code node is withheld, so `locate` finds nothing, a
  source file's walk holds no node, and around answers not-found under a label keeping its
  withheld count, as show's miss on that tree does.
- A ONE site that a fold removes between `locate_seed` and the walk: the walk is empty and the
  call answers not-found.

**THE NOTE GOES, decided here.** `print_around_subgraph`'s empty-subgraph note and its doc
paragraph go: no call prints an empty subgraph, since MANY walks nothing and every empty walk
answers not-found. `cmd_graph_show`'s NONE line, which calls show's note a mirror of
`--around`'s empty result, is rewritten to say an empty around answers this not-found too. The
addendum's sentence that around degrades to "has `rigger run` been run yet?" is rewritten to say
it answers show's not-found.

**THE DOCS, decided here.** `print_around`'s doc ("the label, then the subgraph"), `graph_answer`'s
("the neighbourhood within `depth` hops", carrying `Around::tests_hidden`) and `tool_graph`'s
(`around` serves `contextgraph::around`) each gain two sentences: around answers show's
candidates when several definitions answer the term, and show's not-found when its walk holds no
node. `Around::tests_hidden`'s doc, which says it is what around counts under its label, is
narrowed to an around that answers a subgraph.

**WHAT STAYS.** The walk itself (`contextgraph::around`, the member rule, the callers walk,
`Around::tests_hidden`); the narrative section, `AROUND_GOVERNANCE_CAP` and its rest line; the
tool's site object and `AROUND_OMITTED`; `depth` parsing; every byte of show on both surfaces.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool or record field. The candidates, not-found
  and nothing-found lines are the only prompt-surface text this spec changes: the first two gain a
  verb, the third goes.
- An around whose term `locate` answers with that same id prints today's CLI bytes. The tool's
  reply to it differs from today's by `status` and `seed`, and by a label counting what
  `locate_seed` withheld.
- Show's CLI bytes and the tool's show replies are unchanged.

## Done when

- [ ] A TERM WITH ONE SITE IS WALKED FROM IT: `print_around` and `graph_answer`'s around half seed
  through `contextgraph::locate_seed`, walk from `site.id`, and bind the header to the id walked.
  A test in `tests/graph_show_periphery.rs`, in the `symbols` lane only, as
  `graph_show_a_miss_names_what_the_term_is_nearest_to` is, commits `k.rs` holding `struct K {}`
  and `impl K { fn keep(&self) {} }` and proves `rigger graph --around keep --depth 0` prints the
  header naming `k.rs::K::keep` and that node's line alone, and the `rigger_graph` tool's `around`
  of `keep` at depth 0 answers `status` `one`, `seed` `k.rs::K::keep` and that one node. A test
  `graph_around_an_alias_walks_its_canonical_id_on_both_surfaces` in `tests/cli.rs`, beside
  `graph_around_fails_on_an_unreadable_alias`, builds `common::cli::governed_project`, which
  writes no alias, and inserts the row (`GOVERNED_ALIAS`, `GOVERNED_FILE`) into its `graph.db`'s
  `aliases` table through `common::cli::rigger_db`, as that failing-read test inserts its own row.
  It proves the tool's `around` of `GOVERNED_ALIAS` at depth 1 answers `seed` `src/reader.rs` with
  a `d-reader` node, and `rigger graph --around src/aka.rs --depth 1` prints the header naming
  `src/reader.rs` and a `d-reader` line. Today's code fails both tests: the bare name walks
  nothing, the tool walks the alias raw, and the CLI's header names the alias. This criterion OWNS
  `locate_seed`, the label's read after it, the header binding on every arm that walks, the ONE
  arm's `unresolved` read, the `status` and `seed` fields of a ONE reply, the `Located` doc
  clause, and those two tests; the MANY answer and the empty-walk answer are A TERM WITH MANY
  SITES ANSWERS SHOW'S CANDIDATES's and A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND's, NOT this
  one's.
- [ ] A TERM WITH MANY SITES ANSWERS SHOW'S CANDIDATES: when `locate_seed` answers several
  definitions, neither surface walks and both answer what show answers. A test
  `graph_around_a_term_with_many_sites_answers_its_candidates` in
  `tests/graph_show_periphery.rs`, in the `symbols` lane, commits `k.rs` above and `j.rs` holding
  `fn keep() {}`. It proves `rigger graph --around keep` prints under the label the candidates
  line beginning `around "keep": 2 candidates` and the candidate lines of `j.rs::keep` and
  `k.rs::K::keep`, and nothing else. It proves the tool's `around` of `keep` answers `status`
  `many` and empty `nodes` and `edges`, and that its `candidates` list the ids and files the
  tool's `show` of `keep` lists. In `tests/graph_show_surface.rs`,
  `graph_around_an_ambiguous_flat_id_prints_its_node_and_no_unresolved_line` becomes
  `graph_around_an_ambiguous_flat_id_answers_its_candidates`: past the label, `run_around` of
  `FLAT_LEAF_ID` at depth 1 prints `around "a.rs::new": 2 candidates - the name is ambiguous,
  re-run --around on one id:` and one `  {id}   ({file})` line per `A_RS_NEWS` entry, and the
  file's AN AMBIGUOUS AROUND face says so. Today's code fails both: an ambiguous bare name walks
  nothing, and the held flat id walks its node. This criterion OWNS `print_candidates`,
  `many_answer`, the MANY branch on both surfaces, the candidates sentence of the three docs THE
  DOCS names, the `Around::tests_hidden` doc, the candidates row of `tests/prompt_surface_sweep.rs`
  for `src/cli/graph.rs`, and those two tests; show's bytes are pinned by
  `common::cli::ambiguous_show`'s existing callers, which pass unchanged.
- [ ] A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND: a walk holding no node answers show's
  not-found on both surfaces, a walked NONE reply carries `status` and `seed`, and the
  empty-subgraph note goes. A test `graph_around_a_term_with_no_site_answers_not_found` in
  `tests/graph_show_periphery.rs`, in the `symbols` lane, commits `a.rs` holding `fn alpha() {}`
  and `tests/t.rs` holding `#[test]` and `fn only_tested() {}`. It proves `rigger graph --around
  alpga` prints under the label the not-found line beginning `around "alpga": no such entity in
  the graph` and the nearest line naming `a.rs::alpha`, and nothing else, and that `rigger graph
  --around only_tested` prints the label's hidden-tests line and nothing under it. It proves the
  tool's `around` answers `status` `none` with `nearest` for `alpga`, and `tests_hidden` 1 with no
  `nearest` for `only_tested`, each with empty `nodes` and `edges`.
  `graph_around_a_file_lists_its_members_and_a_member_its_file_with_no_contains` keeps its CLI
  rows and gains a tool row: the `rigger_graph` tool's `around` of `file_half(FILELESS_MEMBER)`
  at depth 1 answers `status` `one`, `seed` `c.rs` and a `FILELESS_MEMBER` node. Re-pinned: in
  `tests/cli.rs`, `graph_around_a_bare_name_notes_the_seed_form_and_show` becomes
  `graph_around_a_term_nothing_answers_says_so_as_show_does`, expecting past the label the line
  `around "new": no such entity in the graph (has it been built? try \`rigger graph build\`)`,
  followed by `  the graph holds no near name` when `cfg!(feature = "symbols")` holds and by
  nothing in the light lane; in `tests/graph_show_periphery.rs`,
  `graph_show_and_around_with_no_store_print_the_not_found_note` expects `no such entity` and
  `rigger graph build` from around too; in `tests/graph_honesty_label_cli.rs`, the around row of
  `an_uncomparable_worktree_withholds_every_code_hit` says `around "src/lib.rs": no such entity`
  and keeps its withheld count 2; the sweep's nothing-found row goes and its not-found row is
  re-pinned. Today's code fails the new test and the tool row: it prints the empty note and
  answers a bare `nodes` list. This criterion OWNS `print_not_found`, `none_answer`, the
  empty-walk answer on both surfaces, the `status` and `seed` fields of a walked NONE reply, the
  note's removal with its doc paragraph, the not-found sentence of the three docs THE DOCS names,
  `cmd_graph_show`'s NONE line, the addendum sentence, those three tests, the uncomparable test's
  around row, the member test's tool row, and those two sweep rows.

## Notes

**Corners.** A term both an alias and a node id walks the alias's canonical id, as the CLI does
today. An exact id of a bare flat node that one definition answers walks from that definition, as
show answers it. A deferred bare flat node that no definition answers, such as `member_graph`'s
placeholder and bare parent, is ONE at its own id and walks as today. A path no node holds
locates nothing (`named_by` finds no definition named by a path) and walks as typed, so the
member test's path row holds. A record id that `rigger reset --runs` pruned answers not-found on
around, while show reads it from the log. An alias whose canonical id cannot be read fails the
graph's open, since the `aliases` table is read whole when the graph is composed, on both
surfaces as today, so `graph_around_fails_on_an_unreadable_alias` holds. An edge whose tier
cannot be read fails `locate_seed`'s site read with the column error today's walk raises, so
`graph_around_fails_on_an_unreadable_subgraph` holds. Nothing is persisted, so a revert, a cold
start or a definition dropped from the tree reads alike on around and show: each call's `locate`
reads the graph that call opens.

**Hidden-tests counts.** On ONE, around's count is `Around::tests_hidden`, the hidden tests its
neighbourhood withholds, while show counts what the term names through `hidden_named`. A bare
name that also names a hidden test proving no shown node is counted by show and not by around.
This is accepted: around answers a neighbourhood, and its count is what that neighbourhood
leaves out.

**Sweep rows.** The not-found and candidates literals keep their lengths (`{verb} {term:?}: ` is
as long as `show {entity:?}: `), so each re-pinned row is the new literal's first characters to
the same length as today's row. The header row keeps `{around:?}`.

**Accepted as read.** The ONE branch's `unresolved` read, since the site `locate` answers carries
what the second `locate` read. The label's read after `locate_seed`, which the withheld-count
tests that pass unchanged pin for the CLI and the tool. The empty ONE walk, which needs a fold
between two reads of one call to reach. The doc edits THE SEED, THE NOTE GOES and THE DOCS name.

**OUT of scope.** `RIGGER_GRAPH`'s worked example "who calls <name>: pass `around` <name>" keeps
its words, which this spec makes true for a name with one definition.

## Landing order

1. A TERM WITH ONE SITE IS WALKED FROM IT first: it adds `locate_seed` and both surfaces call it.
   Until the next two land, its MANY and NONE arms walk the resolved term as typed, today's walk
   under a header naming that term; the tool returns today's reply on those arms, with no
   `status` and no `seed`; and an empty walk prints today's note. Every existing pin holds.
2. A TERM WITH MANY SITES ANSWERS SHOW'S CANDIDATES next: MANY stops walking, so no later tree
   reaches an empty walk through an ambiguous term.
3. A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND last: it removes the note only once MANY no longer
   walks. Each of the two adds its renderers with show and around both calling them, so no
   interim holds an uncalled function.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
