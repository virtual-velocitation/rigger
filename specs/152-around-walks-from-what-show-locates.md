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
`Server::graph_answer` (`crates/rigger-dash/src/mcpserver.rs`) pick the seed; what the two print
when the term locates several definitions or nothing; the empty-subgraph note in
`print_around_subgraph`; and the tests and sweep rows that pin those lines.

OUT: cutting or paging the candidates and the hidden-tests call (the candidates spec); a term's
qualifier (the qualifier spec); directories; show's own resolution, which takes no alias step; the
`RIGGER_GRAPH` and `RIGGER_GRAPH_DEPTH` tool texts and `rigger graph`'s usage text.

## Design

**THE SEED, decided here.** `contextgraph::locate_seed(graph: &dyn ContextGraph, term: &str) ->
Result<(String, Located), Error>`, in `crates/rigger-domain/src/contextgraph.rs` beside `around`,
returns the term through `ContextGraph::resolve` (its canonical id when an alias names it, else
the term as typed) and what `ContextGraph::locate` finds for that. `print_around` and the around
half of `graph_answer` each call it once, in place of the CLI's own `resolve` and its second
`locate` (which read only `unresolved`) and the tool's raw seed. It adds no tier: `locate` is
show's rule (an exact id, else `named_by`'s leaf, path and file-half steps), with no prefix or
fuzzy step, so a misspelt term never walks another node. A failing `resolve` or `locate` fails
the call as it does today.

**ONE, decided here.** When `locate` answers one site, the walk is `contextgraph::around` from
`site.id`. The CLI's header is `subgraph around {around:?} (depth {depth}):` with `around` bound
to `site.id`, so an exact id prints its header as today and a bare name's header names the
definition walked; the queried node's unresolved line reads `site.unresolved`. The tool's reply
is today's object (`label`, `tests_hidden`, `nodes`, `edges`) plus `"status": "one"` and
`"seed": <the id walked from>`.

**MANY, decided here.** When `locate` answers several definitions, neither surface walks. The
CLI prints the label, the hidden-tests line from `contextgraph::show_tests_hidden(graph, seed,
&located)`, then `print_candidates(verb, term, &cands)`: `{verb} {term:?}: {n} candidates - the
name is ambiguous, re-run --{verb} on one id:` and one `  {id}   ({file})` line per candidate,
`term` being the term as typed. `print_show` calls it with `show`, so show's bytes are unchanged.
The tool answers `many_answer(label, &cands, tests_hidden)`, show's object (`label`, `status`
`many`, `candidates` of `id` and `file`, `tests_hidden`), which show's half of `graph_answer` also
returns; around's adds `"nodes": []` and `"edges": []`.

**NONE, decided here.** When `locate` answers nothing, the walk runs from the resolved term as
typed, so a path no node holds still reaches its members (spec 117's rule). A walk holding a node
answers as ONE does, its header and `seed` naming the term walked. An empty walk answers show's
not-found: the CLI prints the label, the hidden-tests line from `show_tests_hidden`, then, when
that count is 0, `print_not_found(verb, term, graph)`: `{verb} {term:?}: no such entity in the
graph (has it been built? try \`rigger graph build\`)` and, when `rigger::lookup::nearest` answers,
`  {nearest_line}`. The tool answers `none_answer(graph, term, label, tests_hidden)`, show's
object (`label`, `status` `none`, `tests_hidden`, and `nearest` when `tests_hidden` is 0), plus
`"nodes": []` and `"edges": []`. Show calls both after its logged-site check, which stays show's
(`logged_site`, `Sidecar::logged_site`): around reads no log.

**THE NOTE GOES.** `print_around_subgraph`'s empty-subgraph note and the doc paragraph naming it
go. No call reaches an empty subgraph now: ONE walks from a node, which the walk holds at every
depth, MANY walks nothing and an empty NONE walk answers not-found.

**WHAT STAYS.** The walk itself (`contextgraph::around`, the member rule, the callers walk,
`Around::tests_hidden`); the narrative section, `AROUND_GOVERNANCE_CAP` and its rest line; the
tool's site object and `AROUND_OMITTED`; `depth` parsing; every byte of show on both surfaces.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, argument, tool or record field. The candidates, not-found
  and nothing-found lines are the only prompt-surface text this spec changes: the first two gain a
  verb, the third goes.
- An around whose term `locate` answers with that same id prints today's CLI bytes, and the tool's
  reply differs from today's only by `status` and `seed`.
- Show's CLI bytes and the tool's show replies are unchanged.

## Done when

- [ ] A TERM WITH ONE SITE IS WALKED FROM IT: `print_around` and `graph_answer`'s around half seed
  through `contextgraph::locate_seed` and walk from `site.id`. A test in
  `tests/graph_show_periphery.rs`, in the `symbols` lane only, as
  `graph_show_a_miss_names_what_the_term_is_nearest_to` is, commits `k.rs` holding `struct K {}`
  and `impl K { fn keep(&self) {} }` and proves `rigger graph --around keep --depth 0` prints the
  header naming `k.rs::K::keep` and that node's line alone, and the `rigger_graph` tool's `around`
  of `keep` at depth 0 answers `status` `one`, `seed` `k.rs::K::keep` and that one node. A test
  in `tests/cli.rs` beside `graph_around_fails_on_an_unreadable_alias`, over
  `common::cli::governed_project` whose `aliases` table maps `GOVERNED_ALIAS` to `GOVERNED_FILE`,
  proves the tool's `around` of the alias at depth 1 answers `seed` `src/reader.rs` and the
  `d-reader` node, as the CLI's around of the alias lists it. Today's code fails both: the bare
  name walks nothing and the tool walks the alias raw. This criterion OWNS `locate_seed`, the ONE
  branch on both surfaces with its header binding, its `unresolved` read, the `status` and `seed`
  fields, and those two tests; the MANY and NONE answers are A TERM WITH MANY SITES ANSWERS SHOW'S
  CANDIDATES's and A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND's, NOT this one's.
- [ ] A TERM WITH MANY SITES ANSWERS SHOW'S CANDIDATES: when `locate_seed` answers several
  definitions, neither surface walks and both answer what show answers. A test
  `graph_around_a_term_with_many_sites_answers_its_candidates` in
  `tests/graph_show_periphery.rs`, in the `symbols` lane, commits `k.rs` above and `j.rs` holding
  `fn keep() {}`. It proves `rigger graph --around keep` prints under the label exactly the
  candidates line beginning `around "keep": 2 candidates` and the candidate lines of `j.rs::keep`
  and `k.rs::K::keep`, with no header. It proves the tool's `around` of `keep` answers `status`
  `many` and empty `nodes` and `edges`, and that the wire form of its `candidates` is equal to that
  of the tool's `show` of `keep`. Today's code fails it with an empty walk. This criterion OWNS
  `print_candidates`, `many_answer`, the MANY branch on both surfaces, the candidates row of
  `tests/prompt_surface_sweep.rs` for `src/cli/graph.rs`, and that test; show's bytes are pinned
  by `common::cli::ambiguous_show`'s existing callers, which pass unchanged.
- [ ] A TERM WITH NO SITE ANSWERS SHOW'S NOT-FOUND: an empty NONE walk answers show's not-found on
  both surfaces, and the empty-subgraph note goes. A test
  `graph_around_a_term_with_no_site_answers_not_found` in `tests/graph_show_periphery.rs`, in the
  `symbols` lane, commits `a.rs` holding `fn alpha() {}` and `tests/t.rs` holding `#[test]` and
  `fn only_tested() {}`. It proves `rigger graph --around alpga` prints under the label exactly the
  not-found line beginning `around "alpga": no such entity in the graph` and the nearest line
  naming `a.rs::alpha`, and that `rigger graph --around only_tested` prints the label's
  hidden-tests line and nothing under it. It proves the tool's `around` answers `status` `none`
  with `nearest` for `alpga`, and `tests_hidden` 1 with no `nearest` for `only_tested`, each with
  empty `nodes` and `edges`. In `tests/cli.rs`, `graph_around_a_bare_name_notes_the_seed_form_and_show`
  becomes `graph_around_a_term_nothing_answers_says_so_as_show_does`, expecting the not-found line
  alone; in `tests/graph_show_periphery.rs`,
  `graph_show_and_around_with_no_store_print_the_not_found_note` expects `no such entity` and
  `rigger graph build` from around too; the sweep's nothing-found row goes and its not-found row is
  re-pinned. This criterion OWNS `print_not_found`, `none_answer`, the NONE branch on both
  surfaces, the note's removal with its doc paragraph, those three tests and those two sweep rows;
  `graph_around_a_file_lists_its_members_and_a_member_its_file_with_no_contains` passes unchanged,
  its path row walking as typed through this branch.

## Notes

**Corners.** A term both an alias and a node id walks the alias's canonical id, as the CLI does
today. An exact id of a bare flat node that a definition answers walks from that definition, as
show answers it (`is_bare_flat_node`). A path no node holds locates nothing (`named_by` finds no
definition named by a path) and walks as typed, so the member test's path row holds. A record id
that `rigger reset --runs` pruned answers not-found on around, while show reads it from the log.
An alias whose canonical id cannot be read fails at `resolve`, so
`graph_around_fails_on_an_unreadable_alias` holds. Nothing is persisted, so a revert, a cold
start or a definition dropped from the tree reads alike on around and show: each call's `locate`
reads the graph that call opens, so a dropped definition leaves both candidate lists together.

**Sweep rows.** The not-found and candidates literals keep their lengths (`{verb} {term:?}: ` is
as long as `show {entity:?}: `), so each re-pinned row is the new literal's first characters to
the same length as today's row. The header row keeps `{around:?}`.

**Accepted as read.** The ONE branch's `unresolved` read, since the site `locate` answers carries
what the second `locate` read.

**OUT of scope.** These keep their words: the doc of `contextgraph::around`; `RIGGER_GRAPH`'s
worked example "who calls <name>: pass `around` <name>", which this spec makes true for a name
with one definition; the docs of `graph_answer` and `print_show`.

## Landing order

1. A TERM WITH ONE SITE IS WALKED FROM IT first: it adds `locate_seed` and both surfaces call it.
   Until the next two land, its MANY and NONE arms walk the resolved term as typed, today's walk,
   so every existing pin holds and the empty note still prints.
2. A TERM WITH MANY SITES ANSWERS SHOW'S CANDIDATES and A TERM WITH NO SITE ANSWERS SHOW'S
   NOT-FOUND after it, in no order between them: they change different arms and sweep rows, and
   each adds its renderers with show and around both calling them, so no interim holds an uncalled
   function.

## Before launch (operator)

1. In one commit, add this spec and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here.
