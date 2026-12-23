# 98 - The map form and the map engine match the approved drawing

## Goal

The Code lens has an engine (`console::map`, `crates/rigger-console/src/console/map.rs`) that no
route feeds and that cannot draw the approved map. `/api/graph?lens=code` replies one node per
community, with no entity in it. The engine draws impl blocks, modules, fields and constants beside
functions; a struct and an enum are one kind to it (`Kind::Type`,
`crates/rigger-grounder/src/grounder/symbols/model.rs`); this workspace's districts read as crate
names; and three labels show per community at the fit where the drawing shows six.

This spec makes exactly these true, and nothing else:

1. The graph records the form a type is declared in, where the language's grammar names it.
2. One table says which entities the map draws and as what, and one reply carries what the map
   draws.
3. Districts are named by the purpose of the module inside a crate.
4. Labels and district pills are as many and as large as the drawing's.
5. The kind colours, the legend and the rail's candidates are the drawing's.

The mock is the one spec 95's launch commits. OUT: the page (spec 177); the overlay (178); a grain
to choose on the Code lens, which the drawing has none of; a fifth kind; any change to the replies
`/api/graph` gives now. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

This spec relies on no console spec: it changes the grounder, the engine and one route, all at the
base, and spec 177 draws what it answers. Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not
landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | the table reads the attr 1 writes |
| 3 | 2 | the engine admits by 2's table and draws 2's kind |
| 4 | 3 | its claims are of the districts and entities 3 puts on this repository's map |
| 5 | 3, 4 | the colours are of the kind 3 puts on an entity, and the labels' sizes are placed among 4's pills |
| 6 | 1, 2, 3, 4, 5 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| the tags queries, `kind_of`, `Def`, each registry entry's generation | `crates/rigger-grounder/src/grounder/symbols/registry.rs`, `extract.rs`, `model.rs` | what the grammar captures of a definition |
| `code_facts` and `FACTS_GENERATION`; `entity_attrs`, `definition_precedence` and `SETTLED_GENERATION` | `crates/rigger-grounder/src/facts.rs`; `crates/rigger-domain/src/code_graph.rs`, `resolve.rs` | the fact and the node a definition becomes, and the generation each has |
| `VERSION` (6), `Snapshot::decode` | `crates/rigger-store/src/code/snapshot.rs` | the code snapshot's DEFS row and the refusal of an older one |
| `graph_route`, `GraphRead`, `dash_read_whole_graph` | `crates/rigger-dash/src/dash.rs`, `src/cli/dashboard.rs` | the route and the whole-graph read the reply filters |
| `query::graph_load`, `Buckets::new`, `Lens::Code` | `crates/rigger-domain/src/contextgraph/query.rs` | the form a `Graph` is read back from, and the community edges at the default grain |
| `build`, `degree_map`, `frame`, `module_of`, `CURATED_PURPOSES`, `budget`, `pill_half_extent`, `KIND_COLOURS`, `legend`, `RailCandidate` | `console/map.rs` | the engine |

**THE SYNTAX ATTR, decided.** The Rust query tags a struct, an enum, a union, a type alias and an
associated type all `@definition.class`, and `kind_of` lowers struct, class, enum, type and
interface alike to `type`. The query now tags a struct and a union `@definition.struct`, an enum
`@definition.enum`, and a type alias and an associated type `@definition.type`. Three more queries
say too little and change with it: the Go entry puts a pattern before the upstream one that tags a
`type_spec` over a `struct_type` `@definition.struct` and one over an `interface_type`
`@definition.interface`; the TypeScript and TSX entries tag an enum `@definition.enum`; and the C#
entry a struct, an enum and a delegate `@definition.struct`, `@definition.enum` and
`@definition.type`. `kind_of` is unchanged, so each is still `type`.

`Def` gains `syntax`, the suffix of its capture, the vocabulary `kind_of` reads already: optional,
absent for a definition read off the tree with no capture, and off the wire when absent. The DEFS
row encodes it, the fact `code_facts` writes carries it, and `entity_attrs` puts it on the node
beside `kind`, of the one definition `definition_precedence` keeps when two share an id. Every
language's records gain the field, so every generation that names a record goes up by one: each
registry entry's, `FACTS_GENERATION`, `SETTLED_GENERATION` and `VERSION`.

**THE KIND TABLE, decided.** `console::map::map_kind(node)` is the one table of what the map draws:

| `kind` | `syntax` | Drawn as |
|---|---|---|
| `function`, `method`, `constructor`, `declaration` | any | `fn` |
| `type` | `struct`, `class` | `struct` |
| `type` | `enum` | `enum` |
| `trait` | any | `trait` |
| `type` | `interface` | `trait` |
| any other, or `type` with any other `syntax` or none | | not drawn |

**THE MAP FORM, decided.** `/api/graph?lens=code&form=map` replies `{graph, tests_hidden,
empty_state?}`, `graph` in the form `graph_load` parses: the part of the whole-graph read's graph
the map draws, which is
- the code entities `map_kind` names that have a community at the default grain, with their attrs;
- the live `IN_COMMUNITY` edges leaving them at the default grain, which `Buckets::new` reads under
  `Lens::Code`, and the community nodes those end at;
- the live `CALLS` and `REFERENCES` edges between two of them;
- the live `ABOUT` edges from a finding to one of them, with the finding nodes those leave, which
  `argued_about_in_review` reads. A finding that cites a file alone is about no entity, so it is in
  neither the form nor that list.

`tests_hidden` is the read's own. The server filters through `map_kind` itself, `rigger-dash`
depending on `rigger-console` already, so the table exists once. The form is read where the
`lens=code` overview would be answered and at the default grain, whatever `resolution=` says; beside
`card=`, `seed=`, `cluster=` or `explain=`, and with any other value, it is ignored. With no graph,
and with one that holds no community, `graph` is empty and `empty_state` holds the sentence
`lens=code` has for it; so one shape answers every case. Every answer carries the read's two header
lines, `X-Rigger-Graph-Label` and `X-Rigger-Graph-Error`, and takes `tests=`, as each `/api/graph`
answer does.

**THE ADMISSION AND THE DISTRICTS, decided.** `build` admits a node only when `map_kind` names it,
and `MapEntity.kind` is what `map_kind` answers, `fn`, `struct`, `enum` or `trait`, which each type
copied from it carries (`DrawEntity`, `RailCandidate`, `SearchHit`, `SelectedCard`). `module_of`
reads the module inside a crate: `crates/<c>/src/<m>.rs` and `crates/<c>/src/<m>/...` give `<m>`; a
crate's `lib.rs` or `main.rs`, and any other file of a crate outside `src/` and `tests/`, the
crate's directory name less a leading `rigger-`; and a file under a `tests/` directory
`tests::<stem>`, which is judged first. A stem is the name up to its first `.`. Other files keep the
rule they have, and the answer still never holds `.` or `/`.

`CURATED_PURPOSES` becomes the drawing's table, a row a set of module prefixes, the first that
matches winning; a prefix matches a module that is it or goes on with `_`:

| Module | Purpose |
|---|---|
| `tests::<x>` | `tests: <x>` |
| `dash` | `dashboard rendering` |
| `contextgraph` | `knowledge graph` |
| `grounder` | `grounding` |
| `eventstore` | `event store` |
| `driver` | `driver & replay` |
| `worktree` | `worktree lifecycle` |
| `reap` | `reaping authority` |
| `liveness`, `spawn` | `liveness & heartbeats` |
| `ledger` | `event fold & status` |
| `conductor`, `run`, `parallel`, `progress` | `orchestration` |
| `budget`, `gate`, `failure` | `gates & budget` |
| `community`, `concepts`, `distiller`, `blast_radius_eval` | `derivation passes` |
| `spec`, `docs`, `playbooks`, `hooks` | `specs & docs` |
| `registry`, `watch`, `sidecar`, `blocker`, `safety`, `mcpserver`, `metrics`, `canary`, `ingest` | `operations` |

A module no row matches keeps its own name, `cli` and `console` of this workspace among them;
another project's module that matches a row takes its purpose. No test code has a community today,
so the first row names a district only once some has. Every admitted entity's id begins with its
file (`KIND_CODE_ENTITY`), so a community always has a module, and the `(unresolved)` fallback goes.

**THE LABEL BUDGET AND THE PILLS, decided.**
- `budget(zoom)` is `max(3, round(zoom^1.6 * 6))` over the engine's zoom, 1.0 at the fit, in place
  of 3 + round(4 zoom); and `frame` reads the full-extent camera, zoom 0, as 1.0. So a community may
  show up to 6 at the fit, 18 at 2.0 and 3 below about 0.72; it shows fewer where a label finds no
  free place, since an entity with no label is not drawn. It never falls as zoom rises and is level
  below that, so its doc says superset, not strictly increasing.
- The drawing writes the purpose in capitals, spaced 1.2 px, 10 px of padding each side, which
  `size` scales no further, `<pop> entities` under it, at a size that grows with the population.
  `DrawDistrict`, which holds the population, gains `size`: `clamp(9 + sqrt(pop) * zoom / 12, 10.5,
  14)`. `pill_half_extent` takes the purpose and that size and reserves the capitals at it, its 6.5
  px per character scaled by the size over 10.5, with the spacing and the padding, or the caption's
  width when that is more; its height is the size and 24 px, the caption within. The grid stays as
  it is, and `frame` places the pills on the screen, in the grid's order.
- A pill stands above its district's centre and clear of it, as in the drawing, where the pill tops
  its cluster: its box ends at the hull's edge or at half the grid's pitch, whichever is nearer, and
  never less than 24 px from the centre. When that box meets a pill already placed it takes the same
  place below the centre, and when both do the pill is not drawn at that zoom, as the drawing leaves
  one out. `DrawDistrict` gains `pill`, the place, null for none; the district keeps its entry, its
  hull and its hit. So no pill lies on another at any zoom, and the largest districts, first in the
  grid's order, are named first; a pill left out comes back as the zoom parts the grid. This
  repository's map has about 70 districts, whose rows at the fit on a canvas of 1400 by 900 stand
  closer than two pills and their clearance, so some are left out there: it must draw the pills of
  three districts in four at least.
- The centre is so free for the entities, whose first stands level with it. `frame` places the first
  entity of each district before any other, in the grid's order, then goes on by rank as now, so at
  the fit on that canvas every district of this repository's map shows one entity at least.
- A camera `fit_district` or `fit_entity` sets on a large district can be under 1.0 and then labels
  fewer, by the same curve. The frame still draws in the 8 ms section 4 of the addendum holds it to.

**THE COLOURS, THE LEGEND AND THE RAIL CANDIDATES, decided.**
- `KIND_COLOURS` holds the four drawn kinds and the theme token of each: `fn` `--review`, `struct`
  `--good`, `enum` `--warn`, `trait` `--accent`. A dot takes it, and so does the label of each
  community's first three by rank. `DrawEntity` gains `landmark`, true for those three, and one
  table gives a dot's radius and its label's size, 5 and 11 px for them, 3.5 and 10 px for the rest,
  7 and 11.5 px for the selection, which `place_label` reserves by and the page draws by.
  `kind_colour` answers a kind of the four alone, `KIND_COLOUR_DEFAULT` going, since no other is
  drawn.
- `legend()` answers the drawing's six rows, each `{id, text, treatment, tokens}`, `tokens` the
  theme tokens its mark is drawn in, the four kinds' for the kinds row, `--warn` for the ring and
  none elsewhere: `DISTRICT`, a purpose-named cluster of entities, pill size growing with its
  population; `entity`, a function, struct, enum or trait, landmark names in their kind's colour;
  `fn struct enum trait`, the dot beside each entity; `──▸ calls`, a typed, directed relation, calls
  or references, whose label appears when an end is selected; `lit`, the selected entity, its
  callers and callees, all else receding; `amber ring`, inside a live unit's blast radius.
- `RailCandidate` gains `degree` and `district`, which the drawing notes on its chips. The degree is
  one number wherever the map shows or ranks by it: `degree_map` counts an entity's live `CALLS` and
  `REFERENCES` edges alone, no longer its community's or a finding's. The server's `card=` counts
  every edge of the graph, so it can be higher. The four lists rank by the rule they have.

**THE READINGS OF THE MOCK, decided.** A union is drawn as a `struct`, a record type with named
fields as a struct is. A type alias, and an associated type, is not drawn: it names another type and
has no body of its own, so its dot would repeat the type it names. The mock's 4z is read as the
engine's zoom, each about 1 at the fit, which keeps the drawing's label curve and sizes with no
wider world in the engine.

**CONSTRAINTS WALK, decided.**
- empty: an instance with no graph answers the empty state, and one whose graph cannot be read that
  state with the reason in `X-Rigger-Graph-Error`; a community with no admitted entity draws no
  district.
- repeated: two reads of one graph reply equal forms, in one order.
- reverted: a struct made an enum and back reads `struct` again at the next extraction.
- DROPPED: an entity gone from the code is gone from the next form with its edges; a finding no
  longer live is not in it.
- concurrent: two tabs reading the form each get the whole of it, each under its own `tests=`, which
  the read takes as it does for `lens=code`.
- crash-resume: the form is a filter of the whole-graph read, made again for each request.
- cold start: the first request after a restart reads the graph afresh.
- existing data: a code snapshot of the version before holds no `syntax`; `Snapshot::decode` refuses
  it by its version, which its readers take for no snapshot, so it is extracted again and no entity
  is drawn from a record that cannot say its form. A language whose query names no form for a type,
  by a grammar this repository does not write, keeps the word that grammar has.

**DOCUMENT EDITS, decided.** Criterion 1 adds `syntax` to sections 4.1 and 4.5 of
docs/architecture-addendum-the-code-store.md. Criterion 2 puts the map form in place of the
`payload=map` line in section 5 of docs/architecture-addendum-mission-control.md and adds it to
section 6 of docs/architecture-addendum-graph-inspector.md. Criterion 5 rewrites the Delivery row
spec 183 gave this number.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency.
- Read-only over the repository and the event store.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE SYNTAX ATTR: over a Rust fixture the capture of a struct, a union, an enum,
  a type alias and an associated type is the one stated and the kind of each is `type`; the parsed
  struct's and enum's nodes carry their `syntax`; a Go struct and interface, a TypeScript enum and a
  C# struct, enum and delegate each have theirs, and an impl block none; of two definitions with one
  id the node has the kept one's; a snapshot round-trips it, and one of the version before is
  refused. This criterion OWNS `syntax` from the queries to the node, with the generations.
- [ ] a test proves THE KIND TABLE and THE MAP FORM: `map_kind` answers its table row by row; and
  over a fixture graph with an entity of each row, a cross edge of each relation, a dead edge, an
  entity with no community, a finding about an entity and one about a file alone, the route's
  `graph` loads through `graph_load` and holds those entities, communities, edges and findings and
  no other, with `tests_hidden` and the header lines those of the `lens=code` reply, a graph that
  cannot be read, one with no community and a `resolution=2` among them. This criterion OWNS
  `map_kind` and the form.
- [ ] a test proves THE ADMISSION AND THE DISTRICTS: `module_of` and `district_purpose` answer a
  table of paths, a row of the purposes' table each, with a crate's `lib.rs`, a `build.rs`, a test
  file, a module that only begins with a prefix's letters and one no row matches; an entity of each
  row has `map_kind`'s kind, and its search hit, card and rail chip too; and over a graph of this
  repository's `src/` and `crates/` at their own paths the built map admits nothing `map_kind`
  leaves out and names no district `(unresolved)` or one that begins `rigger-`. This criterion OWNS
  `build`'s admission, `module_of` and `CURATED_PURPOSES`.
- [ ] a test proves THE LABEL BUDGET AND THE PILLS: `budget` answers 3, 6 and 18 at 0.5, 1.0 and 2.0
  and never falls between; a frame at zoom 0 labels what one at 1.0 does; and a district's `size`
  and reserved box grow with its population and its zoom to their bounds, a short name's box holding
  its caption; a map of one district of 12 entities labels its six at the fit, two districts side by
  side with long names have one pill above and one below, and three pills with no room for the third
  draw two; and on a canvas of 1400 by 900 at the fit this repository's map draws the pills of three
  districts in four at least, none on another and none on a label, and at zoom 2.0 centred on each
  district left out that district's own, and one labelled entity at least in each district, the
  counts of districts, pills and labels recorded in the evidence. This criterion OWNS `budget`, the
  full-extent zoom, the pills and the order `frame` places labels in.
- [ ] a test proves THE COLOURS, THE LEGEND AND THE RAIL CANDIDATES: the four kinds' tokens, the six
  rows as written, `landmark` on three entities of a community of five, each label's box at its own
  size, each candidate's degree and district, and one degree of an entity, a finding and a community
  edge uncounted, on its rail chip, its search hit and its selection. This criterion OWNS
  `degree_map`, `KIND_COLOURS`, `legend()`, `DrawEntity.landmark` and `RailCandidate`.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `an_extraction_change_ships_with_a_grammar_tags_version_bump`, `a_change_to_the_facts_ships_with_a_generation_bump`, the pinned pair of `SETTLED_GENERATION` | `crates/rigger-grounder/src/grounder/symbols/registry.rs`, `facts.rs`, `crates/rigger-domain/src/resolve.rs` | criterion 1: both goldens and the pair re-pinned at the new generations |
| `code_view_answers_the_golden_of_the_retired_fold` | `crates/rigger-grounder/tests/code_view_golden.rs` | criterion 1: `syntax` is a stated departure from the golden |
| the Rust extraction fixtures that pin a type's capture | the grounder's extraction tests | criterion 1: the new suffixes, the kind unchanged |
| `module_of_a_leaf_src_file_is_its_stem_never_the_file_name`, `district_purpose_uses_the_curated_table_when_present`, `build_groups_communities_into_districts_by_curated_purpose`, `build_folds_two_communities_sharing_a_curated_purpose_into_one_district` | `crates/rigger-console/src/console/map.rs` | criterion 3: the new table and the module inside the crate |
| the tests whose fixture draws a kind `map_kind` leaves out | the same | criterion 3: each gives its node a drawn kind |
| `real_graph()` and the tests over it | `tests/code_lens_map_real_store_periphery.rs` | criterion 3: the graph of `src/` and `crates/`; criterion 5: the kinds are the four |
| `draw_list_json_carries_exactly_its_documented_field_names` | `tests/console_map_frame_wire_shape_periphery.rs` | criterion 4 adds `size` and `pill`, criterion 5 `landmark` and the rail's two |
| `budget_is_strictly_increasing_in_zoom`, `budget_scales_the_step_by_zoom_rather_than_offsetting_it`, `frame_zooming_in_strictly_increases_the_labelled_entity_count`, `pill_half_extent_scales_with_the_purposes_own_character_count` | the same | criterion 4: never falling, a superset; the claim only between zooms the curve tells apart; the size |
| the tests of `frame` that read a pill at its district's centre or the order labels are placed in | the same | criterion 4: the pill's place, and the first entity of each district first |
| `frame_selected_card_reports_the_honest_degree_but_caps_the_neighbor_rows`, `search_hit_carries_kind_and_degree_beside_the_name` | the same | criterion 5: re-pinned at 30 and 2, the community edge uncounted |
| `kind_colour_of_each_named_kind_is_distinct_and_stable`, `kind_colour_of_a_kind_outside_the_four_is_the_neutral_default`, `legend_has_exactly_the_documented_rows_in_design_order`, `legend_kind_rows_carry_the_same_colour_kind_colour_answers`, `legend_edge_row_names_the_real_relation_types_frame_actually_draws`, `landmarks_ranks_by_whole_map_degree_descending` | the same | criterion 5: the four kinds, the six rows, the candidate's two fields |

Not measured at the base: the form's size over this repository, which criterion 2's evidence
records.

## Before launch (operator)

1. Commit this spec on `main` in place of `specs/98-the-knowledge-tab-absorbs-the-inspector.md`,
   with `tests/spec_lint.rs` re-pinned.

After landing, each project's code is extracted once more, at its next read of the code, since the
snapshot's version and the generations went up.
