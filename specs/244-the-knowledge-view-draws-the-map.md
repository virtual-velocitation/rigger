# 244: The Knowledge view draws the map

## Goal

A person opens the Knowledge view to see what the code looks like and what the run is doing to it.
They find tables of groups: nothing is drawn and nothing can be explored. This spec builds the
Knowledge view of the approved drawing (`docs/design/mission-control-mock.html`, its Planned side):
a labelled, zoomable map of the code with districts, landmarks and a legend; the Files and Concepts
lenses; the run's activity on both; the call walk; and a node's neighborhood with its tiers, its
provenance, the path to another node and its rationale. It answers rows G31 to G35.

## What exists today

- `crates/rigger-dash/src/console/map.html` draws tables from `/api/console/groups` (`GROUPS_ROUTE`,
  `dash.rs:145`). An open part takes their place (`part.html`, `part-records.html`, spec 303, 304).
- The core holds a map engine no page calls. `console::map::build` lays out entities and districts,
  `frame` answers one frame's draw list at a camera and a selection, and `hit`, `search`,
  `landmarks`, `bridges_between_districts`, `fit_whole_map`, `fit_district`, `fit_entity` and
  `legend` answer the rest (`crates/rigger-console/src/console/map.rs:227`, `:650`, `:836` to
  `:1171`). The page can reach them as `graph_load`, `map_build`, `map_frame`, `map_hit` and
  `graph_query` (`crates/console-core/src/lib.rs:846`). No route answers the graph `graph_load`
  takes: `/api/graph?lens=code` answers communities, with no entity among them.
- The engine falls short of the drawing:
  - `frame` works out where each label goes and drops it, and returns what lies outside the
    viewport (`map.rs:713`).
  - It draws constants, fields and impl blocks as entities, and knows a struct and an enum as one
    kind: the graph records both as `type` (`crates/rigger-domain/src/code_graph.rs:222`).
  - Its degree counts community and finding edges, its districts of this workspace read as crate
    names (`module_of`, `map.rs:91`), and its labels, pills, colours and legend are not the
    drawing's.
- `/api/graph` answers one node's card, its neighborhood with provenance, memory and a path, the
  rationale of many nodes, and the directed calls of a node (`graph_route`, `calls_route`,
  `crates/rigger-dash/src/dash.rs:4784`, `:3163`). The page asks for none of them. Over this
  repository a walk of calls takes 1.8 to 3.5 seconds on the thread every other request waits for.
- The page already holds the run's `BlastRadiusComputed`, `ReviewFinding` and spawn records
  (`CONSOLE_EVENT_TYPES`, `dash.rs:3808`).

## Constraints

- **The core decides, the page draws.** Every place, label, mark, degree, rank and camera is the
  core's answer. The page holds no layout and no fold, and adds no dependency.
- **Inline SVG, drawn anew for each camera.** Every change of the camera asks `map_frame` and draws
  its answer. A scaled group of the last frame is not an implementation: names keep their size as
  the map zooms, and a closer camera names more entities.
- **The drawing's look is the contract**: its marks, words, order, colours by theme token, and both
  themes. What it has only to compare its own versions is no part of the product.
- **The graph is today's; the run follows the slider.** The lenses, the card and the views over the
  graph show the code as it stands, and the view says so. The overlay, the run's findings and its
  units show the slider's moment.
- **The address says what is open.** `#/map/<id>` selects a part, as today. A first word of
  `~lens`, `~calls`, `~near`, `~path` or `~unit` names a view, as `memory` does, whatever id a part
  has. An id that stands before another word is escaped whole. The tiers, the two overlays and the
  camera are not in the address, and a reload starts them anew.
- **Text is text.** Every name and every word of a record goes in as text, never as markup.
- **A view that cannot be read says why in its own place**, with the rest working: no graph built, a
  graph that could not be read, code withheld, a read that failed. The latest request alone is
  drawn.
- **Reach by keyboard.** Every node of a drawing, chip and row that acts can be focused and acts on
  Enter, and a drawn node has its name and kind as its accessible name.
- **Each piece leaves the view whole.** A control shows once what it opens is built. Each piece
  brings section 6.4 of `docs/architecture-addendum-mission-control.md` up to what it built.
- No new event type, command, flag or config key. Hyphens, not em dashes. Every gate green.

## Done when

Landing order: 1 to 13. Criteria 8 and 13 need spec 323 on main. Numbers in brackets are the marks
of the drawing listed under "The drawing's marks".

- [ ] The graph records the form a type is declared in (`entity_attrs`, `Def`, `kind_of`). This
  criterion OWNS the attr `syntax` from the tags queries in
  `crates/rigger-grounder/src/grounder/symbols/registry.rs` to the node, with every generation that
  names a changed record (`VERSION`, `FACTS_GENERATION`, `SETTLED_GENERATION`, each registry
  entry's). What the map makes of it is the next criterion's. Delivers the kinds of [12] and [19].
  - `syntax` is the word of the definition's capture: a Rust struct and union `struct`, an enum
    `enum`, a type alias and an associated type `type`, and for each other language the word its own
    grammar gives, told apart the same way where the grammar does. `kind` does not change.
  - A snapshot from before holds no `syntax` and is extracted again, never read as if it did.
  - A test over the extraction holds the `syntax` and the unchanged `kind` of each form in Rust, Go,
    TypeScript and C#, one definition with none, the survivor's of two that share an id, a struct
    made an enum and back, and the refusal of an older snapshot.
- [ ] The map engine answers the drawing's frame (`frame`, `build`, `map_kind`, `legend`). This
  criterion OWNS `crates/rigger-console/src/console/map.rs` as far as one frame of the Code lens:
  which entities it admits, districts, degree, pills, labels, marks and the legend. The camera's
  moves, the selection's card and the lists of the Explore card are later criteria's. Delivers what
  the page draws of [9] to [17], [19].
  - `map_kind` names what is drawn and as what, by the Notes table, and nothing else is admitted.
  - A district is named by the purpose of the module inside a crate, by the Notes table.
  - An entity's degree counts its live `CALLS` and `REFERENCES` edges alone.
  - Each drawn entity carries where its label goes, its dot's and label's sizes, and whether it is
    one of its community's first three, the selection, or a neighbour of it. None is drawn without
    its label, but the selection, which is always drawn and labelled.
  - A district carries its hull, and its pill's place and size with its caption. No pill lies on
    another or on a label; one with no free place is left out at that zoom.
  - How many entities of a community may show follows the drawing's curve in the Notes.
  - What lies outside the viewport is neither placed nor answered.
  - A frame of this repository's map stays under the 8 ms the addendum gives it, at the whole map
    and at a district.
  - A test at the seam of `frame` holds each of these over a small graph, `legend`'s six rows, and a
    name that only fits on the dot's other side. A test over this repository's own code holds that
    every drawn entity is labelled, no label or pill lies on another, no district is named by a file
    or a crate's prefix, and what a viewport leaves out.
- [ ] The Knowledge view opens on the drawn map (`MapView`, `map_frame`, `understanding_file`). This
  criterion OWNS the route `/api/console/map` in `crates/rigger-dash/src/dash.rs`, the view's bar,
  stage, legend, status line and idle card in `map.html`, the saved copy's map, and the stand-in
  browser's drawing elements in `tests/common/console_page.rs`. It lands as one piece, because the
  route's only reader is the drawing. Files and Concepts stay the tables they are until criterion 6.
  Delivers [1], [9] to [16], [19] to [21], [27], [28], [43], [63], [64].
  - `lens=code` answers what the Code lens draws: the entities `map_kind` names that have a
    community, those communities, and the live `CALLS` and `REFERENCES` edges between two of them,
    with how many tests were left out and which state of the code it describes.
  - The view opens on Code at the whole map, whatever its last camera was. A change of the stage's
    size builds the map again at the same camera.
  - The status line, the legend, the Wander card and the sentence under the column read as the Notes
    give them.
  - The saved copy of the project's understanding holds this answer in place of the groups, draws
    the map from it and can move about it. What needs the dashboard says so, as today.
  - A test at the route's seam holds the answer for a graph with an entity of each row of the kind
    table, one with no community, a dead edge, an empty graph, one that cannot be read and one that
    is withheld. A page test over the served core holds what is drawn: each item of the frame at its
    answered place, the legend, the status line, the idle card, both empty cases, a name that holds
    markup, and the same map in a saved copy.
- [ ] The map is explored with the pointer and the keyboard (`map_camera`, `map_hit`,
  `fit_district`, `fit_whole_map`). This criterion OWNS the camera. What a click on an entity
  selects is the next criterion's. Delivers [4], [15], [22] to [24], [26].
  - `map_camera`, one more kind of `graph_query`, answers the camera after a pan by pixels or a zoom
    about a point, which stays under the pointer, within the Notes' bounds.
  - A scroll zooms about the pointer, a drag pans, a double-click enters the nearest district, and
    `Fit whole map` goes back. Arrow keys pan and `+` and `-` zoom while the map has the focus, and
    they do not step the slider or switch a view there.
  - Over an entity the pointer shows it can be pressed, with its name, kind, degree and district.
  - A test at the seam of `map_camera` holds a pan, a zoom in and out about a point, both bounds and
    the opening camera. A page test holds each gesture's new drawing, more names after zooming in,
    and that a drag selects nothing.
- [ ] A part opens beside the map, lit on it (`selection_card_and_neighbors`, `openPart`, `Card`).
  This criterion OWNS the selection, its address, the card at the head of the column, and the place
  of `part.html` and `part-records.html` under it. The card's Memory, Directed calls and
  Neighborhood rows are criteria 9, 10 and 11's. Delivers [17], [25], [29] to [33], [35], [63].
  - A click on an entity, Enter on it, or the address `#/map/<id>` selects it: its name is heavier
    and underlined, its callers and callees and the edges to them are lit, each such edge names its
    relation, and all else recedes.
  - The card holds what the Notes give for it. The part's page stands under the card as it is today,
    and no longer in the place of the map.
  - Each chip selects what it names. A part is shown in the lens that draws it: a file in Files, a
    concept in Concepts, a definition in Code; any other leaves the lens that is open.
  - `Fly here` brings the camera to the entity. `Clear selection`, Escape and a click on nothing
    take the selection away. Opening an address flies to what it selects.
  - A part the map does not draw keeps its card and its page, and lights nothing.
  - A page test holds, for an entity with callers, callees, a concept and proof, and for one with
    none: the lit map, the card's rows, the part under it, each chip's address, both ways to clear,
    and a part that is not on the map. In a saved copy it holds the lit map with Called by and
    Calls, and that the rest of the part is not in the copy.
- [ ] Files and Concepts are drawn (`MapView`, `build_groups`). This criterion OWNS both lenses:
  their answer on `/api/console/map`, their layout in the core as `build_groups` beside `build`,
  their bar's controls, their cards, and the removal of the tables, `GROUPS_ROUTE` and
  `crates/rigger-domain/src/contextgraph/groups.rs` with what only they used. Delivers [1], [8],
  [28], [44], [45], [47] to [50].
  - The route answers each group of the lens with its name and how many it holds, and each pair of
    groups with how many links join them, by `clustered_overview`, none cut.
  - `build_groups` answers the model `frame` draws, so the two lenses have the Code lens's labels,
    camera, selection and hit. A node grows with what its group holds and a line with its count. A
    line's count stands where it finds a free place, and always on a line of the selected node.
  - The bar shows which state of the code is described and a button that shows tests; Concepts alone
    has the box that says how fine its groups are.
  - The card of a file holds its entities, its neighbours and its top entities; of a concept its
    evidence weight, its related concepts and its top evidence. Pressing the selected node again
    clears it.
  - A test at the route's seam holds both answers, with tests left out and shown, and a second grain
    of Concepts. A test at the seam of `build_groups` holds the sizes, the lines, the same answer
    twice, and every name of this repository's Files lens placed clear of the others. A page test
    holds both drawings, their cards, a count shown by selecting its node, a chip that leads to
    another lens, and a lens left while its answer was awaited, which draws nothing.
- [ ] The map is found by name and by its busiest places (`search`, `landmarks`,
  `bridges_between_districts`). This criterion OWNS the search box and the Explore card with its
  Landmarks and Bridges. Its other lists are criteria 8, 9 and 13's. Delivers [2], [3], [38], [41].
  - From the second letter typed the box lists at most eight hits, a name that begins with the words
    first, each with its kind and degree, or `no entity matches`.
  - The Explore card stands under the card, on Code alone: six landmarks with their degree and five
    bridges with how many links cross into another district.
  - Choosing a hit or a chip flies to the entity and selects it.
  - A test at the seam of each list holds its order and its number. A page test holds the hits, none
    found, the two lists, and a choice by pointer and by key.
- [ ] The run's work shows on the map (`activity`, `named_files`, `changing_right_now`). This
  criterion OWNS the function `activity` beside the map in `crates/rigger-console/src/console/`, the
  ring and the pulse on Code and Files, their toggle and hint, and `Changing right now`. Delivers
  [5], [6], [18], [39], [46].
  - `activity` takes a run's records and answers each unit in flight with the files it was put to
    work on and whether it is building, as the Notes say.
  - An entity whose file is among them has the amber ring, and a file of Files too. Both pulse while
    a unit that names the file is building, and stand still where the reader asked for less motion.
  - The toggle is on when the view opens, holds across lenses, and lights nothing on Concepts.
    Turning it off leaves the camera where it was. The hint names the units in flight, and how many
    of their files the map does not hold.
  - `Changing right now` lists the five busiest such entities with their district, toggle on or off,
    or says nothing is in flight.
  - It all follows the slider, and a record that changes it redraws it with no read of the graph.
  - A test at the seam of `activity` holds: a unit building, its test author at work, one under its
    gates, one in review, one rejected and not yet called back, one approved and not landed, one
    landed, one handed back, one a later plan replaced, one that recorded no files, one whose files
    were recorded twice, the plan and a review stage, which are none, and two units on one file. A
    page test holds the rings and the pulse on both lenses, the toggle, each form of the hint, the
    list, and a moment stepped back to.
- [ ] What review argued about shows on the map (`argued_about_in_review`). This criterion OWNS the
  core's reading of a run's `ReviewFinding` records by the place they name, the list `Argued about
  in review`, and the Memory row of an entity's and a file's card. Delivers [34], [40], [47].
  - The findings of the run up to the slider's moment are read from its records, and a finding is
    about an entity when a place it names is the entity or its file, by `is_within`.
  - The list holds the five entities with the most findings, noted `findings`, or says there are
    none yet.
  - The Memory row has a chip for each finding of the run on the card's file, with its id, who
    raised it and its round. It opens the record's own page.
  - A test at the seam of the reading holds a finding that names a file, a file and a line, an
    entity, and no place; one id recorded twice; one from another run; and one later than the
    moment. A page test holds the list, the row, and the address a chip leads to.
- [ ] A definition's calls are walked in the stage (`calls_route`, `walk_layout`). This criterion
  OWNS the walk's view at `#/map/~calls/<down, up or both>/<id>`, its layout `walk_layout` in
  `crates/rigger-console/src/console/`, the card's Directed calls row, and the answering of
  `view=calls` on a thread of its own by `answer_apart`. Delivers [36], [51].
  - The row stands on the card of a definition with three chips: `execution path →`, `← call sites`
    and `flow (both)`. Each opens the walk in the stage in place of the map.
  - The walk reads from left to right in layers, callers left and callees right of the definition,
    with its arrows, a call back to an earlier layer drawn as a return, and the three directions to
    switch between. A layer shows 24 nodes and says how many more it holds back.
  - A name with several definitions says how many and lists them to go on from. Files that refer to
    the definition and never call it are listed as that.
  - Pressing a node the map draws selects it there; any other definition starts the walk from
    itself, and a file opens in Files. `← overview` goes back with the definition selected.
  - While a walk is made the dashboard answers other requests, and the stage says it is being read.
  - A test at the seam of `walk_layout` holds each direction, a call back, a layer of 30, a name
    with two definitions and a definition with no calls. A test at the socket holds another request
    answered while a walk is under way. A page test holds the row, the drawn walk, each kind of
    press and an address that opens it.
- [ ] A node's neighborhood opens in the stage (`graph_json`, `Neighborhood`). This criterion OWNS
  the view at `#/map/~near/<id>`, its tiers, its provenance, its memory list and the card's
  Neighborhood row. The path, the rationale and the run's units are the next three's. Delivers [37],
  [52] to [59], [62], [63].
  - The card's row opens it, with a second chip that counts the decisions on a definition that has
    any. The view holds, in order: `← overview` and what it is the neighborhood of, to depth 2; on a
    definition the three directions of its calls; a box for each tier, all checked; Nodes beside Edges; and where each edge of the node came from.
  - A node shows its name and kind, and `god-node` with its degree past five edges in view. An edge
    shows its ends, its relation and its tier. Unchecking a tier hides its edges with no read, and
    with none left the list says so. Provenance is a line for each edge of the node with its tier
    and its event, or says none is recorded.
  - Pressing a row opens that node's neighborhood, a decision, a finding or a document like any
    other. The card and the part beside it follow, and a part no lens draws has a card with its name
    and kind.
  - Under the card stand the decisions, findings and concepts of the node, each counted, `none`
    where a list is empty, and nothing where all three are.
  - `← overview`, a lens, a search hit and a chip that flies close it. A node with nothing around it
    says so.
  - A page test holds all of it for a definition with each tier, a decision and a finding around it,
    for a decision, and for a node with nothing; and a label that holds markup.
- [ ] A neighborhood shows the way to another node and why a node is as it is (`path`,
  `rationale_batch`). This criterion OWNS both marks on the view criterion 11 built: the path, at
  `#/map/~path/<from>/<to>`, and the rationale overlay with its toggle on the bar. They land as one
  piece, because both mark the same rows from one more answer about them. Delivers [7], [60], [61].
  - Shift and a press on a row, or Shift and Enter, draws the shortest chain from the node to it:
    the head names both ends and the hops, and the rows and edges on it are marked. Nodes of the
    chain that are not in view are named. On the node's own row it takes the path away; another row
    takes its place; where no chain joins the two the head says so.
  - The toggle stands after the run's on every lens and is off when the view opens. On, a row whose
    node has decisions, findings or lessons shows `why` with their number, and opens to each one's
    kind and start, and that to its whole words. What is open stays open when the view is drawn
    again, and pressing it does not open another neighborhood.
  - In a walk of calls, on, each node that has any shows the same.
  - A page test holds a path of one hop and of two, one through a node out of view, none, one
    replaced and one taken away; and the toggle on and off, a row of each kind of leaf, one left
    open through a second drawing, and no request while it is off.
- [ ] Each unit of the run leads to what it knows (`unit_content_seeds`, `theater`). This criterion
  OWNS the list `Units in this run`, last on the Explore card, and the view at `#/map/~unit/<id>`.
  Delivers [42].
  - The list has a chip for each unit planned by the slider's moment, with its state in the words
    the Theater uses, and is not drawn where there is none.
  - A chip opens the neighborhood of what the unit's agents recorded: its decisions and findings and
    the files they name. It has no card, no part and no provenance, and its memory list is that of
    those files. A unit with nothing recorded says so.
  - A page test holds the list at two moments, a unit with two findings, one with nothing, and the
    address.

## The drawing's marks

Each mark of the drawing's Knowledge view and the criterion that delivers it.

| # | Mark | Criterion |
|---|---|---|
| 1 | The lens switch: Code, Files, Concepts, the open one pressed; switching clears the selection | 3, 6 |
| 2 | The search box on Code, with how many entities it searches | 7 |
| 3 | Its hits, with kind and degree, and `no entity matches` | 7 |
| 4 | `Fit whole map`, on Code | 4 |
| 5 | The `Run activity overlay` toggle, on every lens | 8 |
| 6 | The hint at the end of the bar: what is in flight, or nothing | 8 |
| 7 | The `rationale overlay: off` or `on` toggle, on every lens | 12 |
| 8 | Files and Concepts: what the graph describes and `Show tests`; Concepts: the resolution box | 6 |
| 9 | A dashed, filled hull round each cluster | 2, 3 |
| 10 | District pills in spaced capitals, sized by population, above their cluster | 2, 3 |
| 11 | `<n> entities` under each pill | 2, 3 |
| 12 | An entity's dot, sized by rank, with the small dot of its kind: fn, struct, enum, trait | 1, 2, 3 |
| 13 | A label on every drawn entity, dodging the others | 2, 3 |
| 14 | A community's first three larger, their names in their kind's colour | 2, 3 |
| 15 | More entities the closer the camera | 2, 3, 4 |
| 16 | Edges between drawn entities, with arrowheads close up | 2, 3 |
| 17 | The selection underlined and heavier, callers and callees lit, their edges named, the rest receding | 2, 5 |
| 18 | The amber ring on entities of a unit's blast radius | 8 |
| 19 | The legend's six rows | 1, 2, 3 |
| 20 | The status line | 3 |
| 21 | The map opening at its whole extent | 3 |
| 22 | Scroll zooms about the pointer | 4 |
| 23 | Drag pans, and is no click | 4 |
| 24 | Double-click enters a district | 4 |
| 25 | A click selects an entity | 5 |
| 26 | The pointer's shape and the words shown over an entity | 4 |
| 27 | A resized stage draws again | 3 |
| 28 | The card with nothing selected: `Wander the map`, `Files lens`, `Concepts lens` | 3, 6 |
| 29 | The entity card's head: kind dot, name, kind, file and line, degree, district | 5 |
| 30 | Called by and Calls, each with its relation, or that there are none | 5 |
| 31 | The File chip, which opens Files | 5 |
| 32 | Proof: how many tests prove it, or that none reaches it | 5 |
| 33 | Concepts chips with their weight, which open Concepts | 5 |
| 34 | Memory chips: the run's findings, with who and which round | 9 |
| 35 | `Fly here` and `Clear selection` | 5 |
| 36 | Directed calls: its three chips | 10 |
| 37 | The Neighborhood row, with the number of decisions | 11 |
| 38 | Explore: Landmarks, six, with degree | 7 |
| 39 | Explore: Changing right now, five | 8 |
| 40 | Explore: Argued about in review, five | 9 |
| 41 | Explore: Bridges between districts, five, with how many cross | 7 |
| 42 | Explore: Units in this run, with their state | 13 |
| 43 | The sentence under the column | 3 |
| 44 | Files: a node per file, sized by its entities, under its short name | 6 |
| 45 | Files: lines as wide as their count, with `<n> shared` | 6 |
| 46 | Files: the ring on a unit's files and the pulse while it is building | 8 |
| 47 | The file card: entities, neighbours, top entities, Memory; pressing again clears | 6, 9 |
| 48 | Concepts: a node per concept, sized by evidence, under its name | 6 |
| 49 | Concepts: lines with `<n> shared evidence` | 6 |
| 50 | The concept card: evidence weight, related concepts, top evidence | 6 |
| 51 | The walk of calls in the stage | 10 |
| 52 | The neighborhood in the stage: `← overview` and its head | 11 |
| 53 | Nodes, with kind and `god-node · deg N` | 11 |
| 54 | The tier filter: extracted, inferred, ambiguous | 11 |
| 55 | Edges, tier-tagged, and the words where none is left | 11 |
| 56 | Provenance, a line an edge with its event | 11 |
| 57 | The words for a node with nothing around it | 11 |
| 58 | A row opens its own neighborhood, and the card follows | 11 |
| 59 | Decisions, findings and concepts of the node, under the card | 11 |
| 60 | The path to a second node, by Shift and a press | 12 |
| 61 | `why` with its number on a row, opening to the whole words | 12 |
| 62 | The three directions of calls in the head of a definition's neighborhood | 11 |
| 63 | The lens, the selection, the neighborhood and the path's far end in the address | 3, 5, 6, 11, 12 |
| 64 | Both themes | 3 |

### Mock-review apparatus, not product

The drawing also carries what shows how its own versions differ. None of it is built: the red
outlines and numbered markers round changed elements, the bar titled `Mission Control Changes` with
its Approved and Planned switch, its `Outlines on` and `Changes` buttons and its `v` key, the drawer
that lists every change with its legend, its badges and its reasons, the flash and the messages
about a change, and the address's `mode`, `outl` and `drawer`. Words on a control that say it is not
drawn in the mock go too.

## Notes

**What the map draws** (`map_kind`):

| `kind` | `syntax` | Drawn as |
|---|---|---|
| `function`, `method`, `constructor`, `declaration` | any | `fn` |
| `type` | `struct`, `class` | `struct` |
| `type` | `enum` | `enum` |
| `trait`, or `type` with `interface` | any | `trait` |
| any other | any | not drawn |

**District names.** `module_of` reads the module inside a crate: `crates/<c>/src/<m>.rs` and below
`<m>/` give `<m>`; a crate's `lib.rs`, `main.rs` and files outside `src/` and `tests/` the crate's
name less a leading `rigger-`; a file under `tests/` `tests::<stem>`. The first row that matches the
module, or the module up to a `_`, names the district; no match keeps the module's own name. A name
never holds a `/` or a `.`.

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

**The drawing's figures**, each read at the engine's zoom, which is 1 at the whole map where the
drawing's is about a quarter:

| What | Value |
|---|---|
| entities a community may show | `max(3, round(zoom^1.6 * 6))`, the whole map read as 1 |
| zoom bounds | 0.4 to 24 |
| a dot's radius, a label's size | 7 and 11.5 px for the selection, 5 and 11 for a community's first three, 3.5 and 10 for the rest |
| a pill's letters | `9 + sqrt(population) * zoom / 12` px, no less than 10.5 and no more than 14, spaced 1.2 px |
| a district entered by double-click | its hull's radius takes 0.42 of the stage's height |
| colours | `fn` `--review`, `struct` `--good`, `enum` `--warn`, `trait` `--accent`; ring and lit edges `--accent` |

**Words.**

- Status line: `<n> entities · <m> districts · <k> labelled at this zoom`, then ` · selected <name>`
  while one is, ` · <t> tests hidden` unless that is zero, and ` · scroll to zoom · drag to pan ·
  double-click a district`.
- Legend, a mark and its words: `DISTRICT`, a purpose-named cluster of entities, pill size grows
  with its population; `entity`, a function, struct, enum or trait, landmark names take their kind's
  colour; `fn struct enum trait`, the dot beside every entity; `──▸ calls`, a typed, directed
  relation, the label appears when an end is selected; `lit`, the selected entity, its callers and
  callees, everything else recedes; `amber ring`, inside a live unit's blast radius.
- The card with nothing selected has the drawing's title and text for its lens, and on Code the four
  kinds with their colours.
- Under the column, on Code, how a large map stays readable: zoom decides how many entities show,
  each one shown is named, and tests are proof on a card and not on the map. On Files and Concepts:
  one kind of subject a lens, and everything else on the card.

**An entity's card.**

| Row | What it holds | Source |
|---|---|---|
| head | kind dot, name, kind; file and line, degree, district | `SelectedCard`; `/api/graph?card=` |
| Called by, Calls | the six busiest of each, with the relation, or `no callers`, `calls nothing` | `SelectedCard` |
| File | the file, which opens in Files | `Card.file` |
| Proof | `proven by <n> tests`, or `no test reaches this entity` | `Card.proven_by` |
| Concepts | each concept with its weight, how many it holds | `Card.concepts`, which gains the weight |
| Memory | the run's findings on the file | criterion 9's reading |
| Directed calls, Neighborhood | the chips that open each view | `Card.decisions` for the count |

- The card is the short answer; the part's page under it is the whole one, with the code's own
  comment, every use and every record of it. Its way back to the groups goes, since `Clear
  selection` is that.
- `frame` marks up to 20 neighbours on each side of the selection, as today; the card names six.
- A concept at another grain than the default has its card read at that grain, and no Neighborhood
  row, since the seed is read at the default alone.

**A unit in flight** has started, and has not landed, been handed back to a person, been left done
with its work unmerged or been replaced by a later plan. The plan, a critique and a stage that only
reviews are none. Its files are `named_files` of its latest `BlastRadiusComputed`: the ones its
criterion and its planner name, not the larger set the schedule keeps units apart by, which would
light most of the map. So a ring says where a unit was put to work, not what it will change. It is
building while `requests_at_work` holds a request of its builder or its test author. The states are
those of spec 323's shared fold.

- A walk of calls takes depth 6 and the confidence floor the route has. Its tests follow the view's
  `Show tests`.
- The names of the rationale are asked for by `explain=` in requests no longer than the server takes
  a request line, and drawn once all have answered.
- The sentence on the view that the slider does not move it says that of the code alone.

**What this replaces.** Specs 98, 177, 178 and 182, which designed this view over a page that is
gone and were never built, and the tables of spec 303's first criterion, whose readings by file and
by concept become the two lenses and whose groups by code become districts. Its rule that a part
stands in the place of the groups goes too. One line in each says so at landing.

**Tests that change.**

| Test | Criterion |
|---|---|
| the goldens and pinned generations of the extraction | 1 |
| `frame_always_carries_every_districts_pill_at_every_zoom`, the tests of `budget`, `pill_half_extent`, `module_of`, `kind_colour`, `legend` and the degree in `map.rs`; the three `tests/console_map_*_wire_shape_periphery.rs` and `tests/console_map_kind_colour_periphery.rs`; the fixtures that draw a kind no longer drawn | 2 |
| the saved copy's map in `tests/console_saved_understanding_periphery.rs` | 3, 6 |
| the place and way back of a part in `tests/console_part_periphery.rs` | 5 |
| `tests/console_groups_periphery.rs`, which goes with the tables; what it holds of an unread graph, withheld code and tests left out is held by the new route's test | 6 |

## Out

- What was argued in a review held as a meeting (spec 234): its remarks are turns that name no file.
  Until that spec says what they are about, the list holds findings alone (row G33 keeps it).
- Which file an agent is editing this minute: no record says it.
- Stepping the other run views through the slider (row G39).
- The map of another project (row G28).
- Removing `/api/state`, `/api/events` and what nothing reads of `/api/graph` (row G47). This view
  reads `card=`, `seed=` with `from=` and `to=`, `explain=` and `view=calls` of `/api/graph`, which
  stay.
- A written purpose of a part, and the share of the code nobody has described (row G41).
- An unmerged earlier run's work marked on the map (row G40).
