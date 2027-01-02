# 244: The Knowledge view draws the map

## Goal

A person opens the Knowledge view to see what the code looks like and what the run is doing to it.
They find tables of groups: nothing is drawn and nothing can be explored. This spec builds the
Knowledge view of the approved drawing (`docs/design/mission-control-mock.html`, its Planned side):
a labelled, zoomable map of the code with districts, landmarks and a legend; the Files and Concepts
lenses; the run's activity on both; the call walk; and a node's neighborhood with its tiers, its
provenance, the path to another node and its rationale. It answers rows G31 to G35.

## What exists today

- `crates/rigger-servers/src/console/map.html` draws tables from `/api/console/groups` (`GROUPS_ROUTE`,
  `dash.rs:145`). An open part takes their place (`part.html`, `part-records.html`, spec 303, 304).
- The core holds a map engine no page calls. `console::map::build` lays out entities and districts,
  `frame` answers one frame's draw list at a camera and a selection, and `hit`, `search`,
  `landmarks`, `bridges_between_districts`, `fit_whole_map`, `fit_district`, `fit_entity` and
  `legend` answer the rest (`crates/rigger-console/src/console/map.rs:227`, `:650`, `:836` to
  `:1171`). The page can reach them as `graph_load`, `map_build`, `map_frame`, `map_hit` and
  `graph_query` (`crates/rigger-console-wasm/src/lib.rs:846`). No route answers the graph `graph_load`
  takes: `/api/graph?lens=code` answers communities, with no entity among them.
- The engine falls short of the drawing:
  - Districts overlap: `build` stands them on a grid 900 apart and gives each a radius of
    `44 + 30 * sqrt(population)` (`map.rs:204`, `:323`), so two neighbours of 184 entities touch and
    one of 1,000 covers the next one's centre. One spiral runs through all of a district, so a
    community has no place of its own.
  - `frame` works out where each label goes and drops it, and returns what lies outside the
    viewport (`map.rs:713`). Places go by rank in a community and then by the district's name, so
    the one member of a small community wins over a hub.
  - A flight to an entity takes the zoom of its whole district, which for a large one comes no
    closer (`fit_entity`, `map.rs:1097`).
  - It draws constants, fields and impl blocks as entities, and knows a struct and an enum as one
    kind: the graph records both as `type` (`crates/rigger-domain/src/code_graph.rs:222`).
  - Its degree counts community and finding edges, its districts of this workspace read as crate
    names (`module_of`, `map.rs:91`), and its labels, pills, colours and legend are not the
    drawing's.
- `/api/graph` answers one node's card, its neighborhood with provenance, memory and a path, the
  rationale of many nodes, and the directed calls of a node (`graph_route`, `calls_route`,
  `crates/rigger-servers/src/dash.rs:4784`, `:3163`). The page asks for none of them. Over this
  repository a walk of calls takes 1.8 to 3.5 seconds on the thread every other request waits for.
- `path` scans every edge of the graph again for each node it visits
  (`crates/rigger-domain/src/contextgraph/query.rs:1879`). A neighborhood has no limit: two hops
  from a definition reach every other one in its file.
- The page already holds the run's `BlastRadiusComputed`, `ReviewFinding`, `DecisionMade` and spawn
  records (`CONSOLE_EVENT_TYPES`, `dash.rs:3808`). A review held as a meeting records no finding:
  its remarks are turns (`turn_of`, `crates/rigger-domain/src/spawn.rs:380`).
- The link to the project's memory stands among the tables in `map.html`, and the line about the
  whole system above them (`system.html`).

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

Landing order: 1 to 13. Criteria 8, 9 and 13 need spec 323 on main. Criterion 9 does not wait for
spec 239: its way to the Conference room stands, and that room lists a piece's meeting once 239 is
on main. Numbers in brackets are the marks of the drawing listed under "The drawing's marks". A test
over this repository's own code reads `src/` and `crates/`, by `real_graph`, on a stage of 1400 by
900.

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
- [ ] The map engine lays the map out and answers the drawing's frame (`build`, `frame`, `map_kind`,
  `legend`). This criterion OWNS `crates/rigger-console/src/console/map.rs` as far as the Code lens:
  which entities it admits, where districts, communities and entities stand, who wins a place,
  degree, pills, labels, marks and the legend. The camera's moves, the selection's card and the
  lists of the Explore card are later criteria's. Delivers what the page draws of [9] to [17], [19].
  - `map_kind` names what is drawn and as what, by the Notes table, and nothing else is admitted.
  - A district is named by the purpose of the module inside a crate, by the Notes table.
  - Districts stand apart: no two hulls overlap and no entity stands inside another district's. In
    a district each community stands as its own cluster, apart from the others, its busiest entity
    at the centre.
  - At the whole map one hull is drawn round each district. Once the camera has entered a district
    each community there has its dashed hull as well.
  - An entity's degree counts its live `CALLS` and `REFERENCES` edges alone.
  - Each drawn entity carries its dot's size, where its label goes and its size, and whether it is
    one of its community's first three, the selection, or a neighbour of it. A label's box and a
    pill follow the size and the face of their text, by the Notes.
  - The selection's label takes its place first, and all else gives way to it, pills included. Pills
    come next, then each district's busiest entity, and then the rest, the busiest of the whole map
    first. A pill carries its size and its caption, and one with no free place is left out at that
    zoom. No pill or label lies on another.
  - An entity whose name finds no place is not drawn, but for the selection's neighbours: one on the
    stage is drawn without its name.
  - What lies outside the viewport is not drawn, the selection included. An edge between the
    selection and a neighbour is answered where one end is on the stage: it runs off the side with
    its relation named on the part in view.
  - How many entities of a community may show follows the drawing's curve in the Notes.
  - Over this repository at the whole map, three pills in four at least are drawn and every district
    has one named entity at least.
  - A frame of this repository's map stays under the 8 ms the addendum gives it, at the whole map
    and at its largest district. The release-only test holds it, outside a piece's gate.
  - A test at the seam of `build` holds two large districts apart, a district of three communities,
    and the same answer twice. A test at the seam of `frame` holds: a hub in a late district winning
    the one free place from the only member of a small community; a label on the dot's other side; a
    pill that gives way to the selection's label; a neighbour with no place for its name, one off
    the stage, and the selection off the stage with a neighbour on it; community hulls before and
    after a district is entered; labels of each size in their boxes; a pill of wide capitals, and
    one narrower than its caption; and `legend`'s six rows.
  - A test over this repository holds that hulls and their entities stand apart, the floor above,
    that no pill or label lies on another, that no district is named by a file or a crate's prefix,
    and, for one community wholly in view at both, more of its entities at a closer camera.
- [ ] The Knowledge view opens on the drawn map (`MapView`, `map_frame`, `understanding_file`). This
  criterion OWNS the route `/api/console/map` in `crates/rigger-servers/src/dash.rs`, the view's bar,
  stage, legend, status line and idle card in `map.html`, the saved copy's map, and the stand-in
  browser's drawing elements in `tests/common/console_page.rs`. It lands as one piece, because the
  route's only reader is the drawing. It also OWNS the place of the line about the whole system
  (`system.html`) and of the link `The project's memory`, which it moves out from among the tables.
  Files and Concepts stay the tables they are until criterion 6. Delivers [1], [9] to [16], [19] to
  [21], [27], [28], [43], [63], [64].
  - `lens=code` answers what the Code lens draws: the entities `map_kind` names that have a
    community, those communities, and the live `CALLS` and `REFERENCES` edges between two of them,
    with how many tests were left out and which state of the code it describes.
  - The view opens on Code at the whole map, whatever its last camera was. A change of the stage's
    size builds the map again at the same camera.
  - The status line, the legend, the Wander card and the sentence in the column read as the Notes
    give them, and the column beside the stage has the order the Notes give.
  - The line about the whole system and the link to the memory stand in the column under the card, on
    every lens, with or without a part selected.
  - The saved copy of the project's understanding holds this answer in place of the groups, draws
    the map from it and can move about it. What needs the dashboard says so, as today.
  - A test at the route's seam holds the answer for a graph with an entity of each row of the kind
    table, one with no community, a dead edge, an empty graph, one that cannot be read and one that
    is withheld. A page test over the served core holds what is drawn: each item of the frame at its
    answered place, the legend, the status line, the idle card, the system line and the memory link
    on each lens, both empty cases, a name that holds markup, and the same map in a saved copy.
- [ ] The map is explored with the pointer and the keyboard (`map_camera`, `map_hit`,
  `fit_district`, `fit_whole_map`). This criterion OWNS the camera. What a click on an entity
  selects is the next criterion's. Delivers [4], [15], [22] to [24], [26].
  - `map_camera`, one more kind of `graph_query`, answers the camera after a pan by pixels or a zoom
    about a point, which stays under the pointer, within the Notes' bounds.
  - A scroll zooms about the pointer, a drag pans, a double-click enters the nearest district, and
    `Fit whole map` goes back. A double-click comes no closer than its cap in the Notes. On Files and
    Concepts, which have no districts, a double-click is two presses and nothing more, and `Fit whole
    map` stands on their bar too and brings the whole lens back. Arrow keys
    pan and `+` and `-` zoom while the map has the focus, and they do not step the slider or switch
    a view there.
  - Over an entity the pointer shows it can be pressed, with its name, kind, degree and district.
  - A test at the seam of `map_camera` holds a pan, a zoom in and out about a point, both bounds,
    the opening camera, and a double-click on a large district and on one the cap holds back. A page
    test holds each gesture's new drawing, more names after zooming in, and that a drag selects
    nothing.
- [ ] A part opens beside the map, lit on it (`selection_card_and_neighbors`, `fit_entity`,
  `openPart`, `Card`). This criterion OWNS the selection, its address, the flight to an entity, the
  card at the head of the column, and the place of `part.html` and `part-records.html` in it. The
  card's Memory, Directed calls and Neighborhood rows are criteria 9, 10 and 11's. Delivers [17],
  [25], [29] to [33], [35], [63].
  - A click on an entity, Enter on it, a chip that names it, or the address `#/map/<id>` selects it:
    its name is heavier and underlined, its callers and callees on the stage and the edges to all of
    them are lit, each such edge names its relation, and all else recedes.
  - The card holds what the Notes give for it. The part's page stands in the column as it is today,
    and no longer in the place of the map.
  - A click on the map and Enter on a drawn node leave the camera where it is. A chip that names an
    entity flies to it, Called by and Calls among them. A chip that names a file or a concept opens
    its lens with it selected and does not fly. The address opened any other way, by a link, a
    reload or the browser's Back, flies to what it selects.
  - A part is shown in the lens that draws it: a file in Files, a
    concept in Concepts, a definition in Code; any other leaves the lens that is open.
  - `Fly here` brings the camera to the entity at the flight's zoom in the Notes, whatever the size
    of its district. `Clear selection` and Escape take the selection away. A click on nothing leaves
    it on every lens, so a double-click into a district keeps the entity lit and its card open.
  - A part the map does not draw keeps its card and its page, and lights nothing.
  - A test at the seam of `fit_entity` holds the flight to an entity of a large district and of a
    small one. A page test holds, for an entity with callers, callees, a concept and proof, and for
    one with none: the lit map, the card's rows, the part in the column, each chip's address, both
    ways to clear, a click on nothing and a double-click that keep the selection, and a part that is
    not on the map. It holds the camera after a click, after Enter, after a chip and after Back. In
    a saved copy it holds the lit map with Called by and Calls, and that the rest of the part is not
    in the copy.
- [ ] Files and Concepts are drawn (`MapView`, `build_groups`). This criterion OWNS both lenses:
  their answer on `/api/console/map`, their layout in the core as `build_groups` beside `build`,
  their bar's controls, their cards, and the removal of the tables, `GROUPS_ROUTE` and
  `crates/rigger-domain/src/contextgraph/groups.rs` with what only they used. It lands as one piece,
  because the two lenses share one answer, one `build_groups` and one removal. Delivers [1], [8],
  [28], [44], [45], [47] to [50].
  - The route answers each group of the lens with its name and how many it holds, and each pair of
    groups with how many links join them, by `clustered_overview`, none cut.
  - `build_groups` answers the model `frame` draws, so the two lenses have the Code lens's labels,
    camera, selection and hit. A node and a line are sized by the Notes.
  - Every node has its dot when the lens opens, none on another, with tests left out or shown. Where
    the dots at the Notes' sizes cannot all stand on the stage, they and the lines shrink together,
    and reach the Notes' sizes as the camera closes in. A name that finds no place waits
    for a closer camera, and the status line says how many are not named.
  - A file is named by the shortest trailing part of its path that no other file's path ends in, or
    by its whole path where every part is shared.
  - The number on a line counts links of any kind between the parts of the two groups, and the words
    say links. It stands where it finds a free place, and always on a line of the selected node.
  - The bar shows which state of the code is described and a button that shows tests; Concepts alone
    has the box that says how fine its groups are.
  - The card of a file holds its entities, its neighbours and its top entities; of a concept its
    evidence weight, its related concepts and its top evidence. Pressing the selected node again
    clears it.
  - A test at the route's seam holds both answers, with tests left out and shown, a second grain of
    Concepts, and two concepts joined by more links than the members they are joined through. A test
    at the seam of `build_groups` holds a node and a line under, at and over each bound, the names
    of `a/lib.rs`, `b/lib.rs` and a top `lib.rs`, the same answer twice, and more nodes than the
    stage holds at full size: at the whole lens a dot for each, none on another, all shrunk by one
    factor, and at a closer camera the Notes' sizes. A test over this repository holds both lenses
    as they open, with tests left out and with tests shown: a dot for every node, none on another,
    no name on another, and the count of those not named. A page test holds both drawings, their
    cards, their words, a count shown by selecting its node, a chip that leads to another lens, and
    a lens left while its answer was awaited, which draws nothing.
- [ ] The map is found by name and by its busiest places (`search`, `landmarks`,
  `bridges_between_districts`). This criterion OWNS the search box and the Explore card with its
  Landmarks and Bridges. Its other lists are criteria 8, 9 and 13's. Delivers [2], [3], [38], [41].
  - From the second letter typed the box lists at most eight hits, a name that begins with the words
    first, each with its kind and degree, or `no entity matches`.
  - The Explore card stands in the column on Code alone: six landmarks with their degree and five
    bridges with how many links cross into another district.
  - Choosing a hit or a chip flies to the entity and selects it, as criterion 5's chips do.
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
- [ ] What review argued about shows on the map (`argued_about_in_review`, `turn_of`). This criterion
  OWNS the core's reading of a run's `ReviewFinding` and `DecisionMade` records by the place they
  name, the domain's rule `is_about_entity` beside `is_within`, the list `Argued about in review`,
  and the Memory row of an entity's and a file's card. Delivers [34], [40], [47].
  - The run's records are read up to the slider's moment.
  - `is_about_entity` says a finding is about an entity when a place it names is within the entity,
    or is the entity's file itself, a line of it or an anchor in it.
  - The list holds the five entities with the most findings, noted `findings`, the busiest first
    where they have as many.
  - The Memory row has a chip for each finding of the run on the card's file, by `is_within`, with
    its id, who raised it and its round, and one for each decision of the run that governs the file,
    with its id. A chip opens the record's own page, as meant by section 6.4 of the addendum: a
    finding is no meeting's, and the Conference room holds meetings.
  - Where a piece of the run was reviewed in a meeting, told by `turn_of` and never by the list being
    empty, the list and the row also say that its pieces were reviewed in meetings, whose remarks
    name no file, and lead to the Conference room. What was found or decided stands beside that.
  - With nothing found and no such meeting, the list says `none yet`. The row says that no findings
    or decisions are pinned there.
  - A test of `is_about_entity` holds a table over two entities in one file: a place that names one
    entity counts for it and not the other; the file, `a.rs:2` and `a.rs#L2` count for both; another
    file for neither. A test at the seam of the reading holds a tie, one id recorded twice, a finding
    from another run, one later than the moment, one with no place, and a decision that governs the
    file.
  - A page test holds four runs: pieces reviewed in meetings; pieces reviewed by findings; a plan
    critique's findings beside pieces reviewed in meetings; and a review by findings with none yet,
    the only one that reads `none yet`. It holds which entities and chips show, and where each chip
    and the way to the meetings lead.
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
    itself, and a file opens in Files. `← overview` goes back with the definition selected and the
    camera where it was.
  - While a walk is made the dashboard answers other requests, and the stage says it is being read.
  - A test at the seam of `walk_layout` holds each direction, a call back, a layer of 30, a name
    with two definitions and a definition with no calls. A test at the socket holds another request
    answered while a walk is under way. A page test holds the row, the drawn walk, each kind of
    press and an address that opens it.
- [ ] A node's neighborhood opens in the stage (`graph_json`, `Neighborhood`, `neighborhood_rows`).
  This criterion OWNS the view at `#/map/~near/<id>`, the order of the route's answer, the cutting of
  its lists in the core, its tiers, its provenance, its memory list and the card's Neighborhood row.
  The path, the rationale and the run's units are the next three's. Delivers [37], [52] to [59],
  [62], [63].
  - The card's row opens it, with a second chip that counts the decisions on a definition that has
    any. The view holds, in order: `← overview` and what it is the neighborhood of, to depth 2; on a
    definition the three directions of its calls; a box for each tier, all checked; Nodes beside
    Edges; and where each edge of the node came from.
  - The route answers the neighborhood whole, its nodes and edges the nearest to the node first and
    the busiest first of those as near.
  - `neighborhood_rows`, one more kind of `graph_query`, takes that answer and the checked tiers, and
    answers the first 24 rows of each list, of Provenance too, with how many it holds back.
    Unchecking a tier brings held-back edges of the others forward with no read, and with none left
    the list says so.
  - A node shows its name and kind, and `god-node` with its degree past five edges, counted over the
    whole neighborhood. An edge shows its ends, its relation and its tier. Provenance is a line for
    each edge of the node with its tier and its event, or says none is recorded.
  - Pressing a row opens that node's neighborhood, a decision, a finding or a document like any
    other. The card and the part beside it follow, and a part no lens draws has a card with its name
    and kind.
  - Under the card stand the decisions, findings and concepts of the node, each counted, `none`
    where a list is empty, and nothing where all three are.
  - `← overview`, a lens, a search hit and a chip that flies close it, and after `← overview` the
    camera is where it was. A node with nothing around it says so.
  - A test at the route's seam holds the order. A test at the seam of `neighborhood_rows` holds lists
    of 23, 24 and 25, a `god-node` whose edges are held back, and a node whose first rows are all one
    tier with that tier unchecked. A page test holds the whole view for a definition with each tier,
    a decision and a finding around it, for a decision, and for a node with nothing; and a label that
    holds markup.
- [ ] A neighborhood shows the way to another node and why a node is as it is (`path`,
  `rationale_batch`). This criterion OWNS both marks on the view criterion 11 built: the path, at
  `#/map/~path/<from>/<to>`, with the search `path` finds it by, and the rationale overlay with its
  toggle on the bar. They land as one piece, because both mark the same rows from one more answer
  about them. Delivers [7], [60], [61].
  - Shift and a press on a row, or Shift and Enter, draws the shortest chain from the node to it:
    the head names both ends and the hops, and the rows and edges on it are marked. Nodes of the
    chain that no row shows are named. On the node's own row it takes the path away; another row
    takes its place; where no chain joins the two the head says so.
  - `path` lists the edges of each node once and walks those lists, in the order the graph holds the
    edges, which decides between chains as short. It answers the chain it answers today.
  - The toggle stands after the run's on every lens and is off when the view opens. On, a row whose
    node has decisions, findings or lessons shows `why` with their number, and opens to each one's
    kind and start, and that to its whole words. What is open stays open when the view is drawn
    again, and pressing it does not open another neighborhood.
  - In a walk of calls, on, each node that has any shows the same.
  - A test at the seam of `path` holds, by count and not by the clock, that for two nodes no chain
    joins no edge is visited more than twice, and which of two chains as short is answered. A page
    test holds a path of one hop and of two, one through a node out of view, none, one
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
| 4 | `Fit whole map`, on Code, and on Files and Concepts since they move here | 4 |
| 5 | The `Run activity overlay` toggle, on every lens | 8 |
| 6 | The hint at the end of the bar: what is in flight, or nothing | 8 |
| 7 | The `rationale overlay: off` or `on` toggle, on every lens | 12 |
| 8 | Files and Concepts: what the graph describes and `Show tests`; Concepts: the resolution box | 6 |
| 9 | A dashed, filled hull round each district, and round each community of one the camera has entered | 2, 3 |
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
| 34 | Memory chips: the run's findings, with who and which round, and the decisions that govern the file | 9 |
| 35 | `Fly here` and `Clear selection` | 5 |
| 36 | Directed calls: its three chips | 10 |
| 37 | The Neighborhood row, with the number of decisions | 11 |
| 38 | Explore: Landmarks, six, with degree | 7 |
| 39 | Explore: Changing right now, five | 8 |
| 40 | Explore: Argued about in review, five | 9 |
| 41 | Explore: Bridges between districts, five, with how many cross | 7 |
| 42 | Explore: Units in this run, with their state | 13 |
| 43 | The sentence in the column | 3 |
| 44 | Files: a node per file, sized by its entities, under its short name | 6 |
| 45 | Files: lines as wide as their count, with `<n> links`; the words are changed, as below | 6 |
| 46 | Files: the ring on a unit's files and the pulse while it is building | 8 |
| 47 | The file card: entities, neighbours, top entities, Memory; pressing again clears | 6, 9 |
| 48 | Concepts: a node per concept, sized by evidence, under its name | 6 |
| 49 | Concepts: lines with `<n> links`; the words are changed, as below | 6 |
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

The drawing's words on 45 and 49 are `shared` and `shared evidence`. A member is counted in one
concept, so two concepts hold no evidence in common, and the number joins two groups by their links.
The words say that.

### Mock-review apparatus, not product

The drawing also carries what shows how its own versions differ. None of it is built: the red
outlines and numbered markers round changed elements, the bar titled `Mission Control Changes` with
its Approved and Planned switch, its `Outlines on` and `Changes` buttons and its `v` key, the drawer
that lists every change with its legend, its badges and its reasons, the flash and the messages
about a change, and the address's `mode`, `outl` and `drawer`. Words on a control that say it is not
drawn in the mock go too.

## Before it merges

The seat that lands this spec does both on the merged tree, before the pull request merges:

- It runs the release-only test of the 8 ms.
- It opens the built Knowledge view from that tree's own binary in a real browser, on this
  repository, in both themes, beside the drawing, and reads the time a frame takes there. A
  difference is mended in the pull request or shown to the owner. No test sees layout, fonts or
  colour, so this look is part of done.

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
drawing's is a quarter:

| What | Value |
|---|---|
| entities a community may show | `max(3, round(zoom^1.6 * 6))`, the whole map read as 1 |
| zoom bounds | 0.4 to 24 |
| a flight to an entity | zoom 9.6 |
| arrowheads on every edge | from zoom 5.6; on a lit edge always |
| a district entered by double-click | its hull's radius takes 0.42 of the stage's height, no closer than zoom 12.8 |
| a dot's radius, a label's size | 7 and 11.5 px for the selection, 5 and 11 for a community's first three, 3.5 and 10 for the rest |
| a pill's letters | `9 + sqrt(population) * zoom / 12` px, no less than 10.5 and no more than 14, spaced 1.2 px |
| the box of an entity's or a file's name | `0.6 * size` px a letter, the face being of one width |
| a letter of the second face, in a pill or a concept's name | `0.7 * size` px for a small letter but `m` and `w`; `1.13 * size` px for `M`, `W`, `m`, `w`, `@`, `%` and any character outside ASCII; `0.87 * size` px for any other |
| a pill | its letters at weight 600 and their 1.2 px each, with 10 px on each side; `size + 10` px high; the place it takes is as wide as the wider of it and its caption, and `size + 24` px high |
| a concept's name | the second face, 11.5 px |
| a node of Files or Concepts that holds `n` | radius `min(40, 10 + sqrt(n))` px, times the lens's factor |
| a line of Files or Concepts that counts `n` | `min(10, 0.5 + sqrt(n) / 2)` px, times the lens's factor |
| colours | `fn` `--review`, `struct` `--good`, `enum` `--warn`, `trait` `--accent`; ring and lit edges `--accent` |

- The lens's factor is one for all its nodes at a camera: the largest, no more than 1, at which no two
  of their dots touch. Panning does not change it, and it is 1 before the closest zoom is reached.
- The letter widths are upper bounds for ASCII over the weights 400 and 600 of the face the console
  serves, so no name is wider than the place kept for it.
- A district is entered while its hull is on the stage and the camera is as close as a double-click
  on it brings it, or closer.
- This repository's largest file holds 699 parts, a radius of 36 px; its largest concept 129, of 21;
  its heaviest line 253 links, 8.5 px wide. The bounds are met at 900 parts and 361 links.

**The column**, top to bottom: the card; in a neighborhood the node's decisions, findings and
concepts; the line about the whole system with the link to the memory; on Code the Explore card; the
sentence; and the selected part's page with its records, the longest, last.

**Words.**

- Status line: `<n> entities · <m> districts · <k> labelled at this zoom`, then ` · selected <name>`
  while one is, ` · <t> tests hidden` unless that is zero, and ` · scroll to zoom · drag to pan ·
  double-click a district`. On Files and Concepts: how many files or concepts, how many of them are
  not named at this zoom unless that is none, the same tests, and ` · scroll to zoom · drag to pan`.
- Legend, a mark and its words: `DISTRICT`, a purpose-named cluster of entities, pill size grows
  with its population; `entity`, a function, struct, enum or trait, landmark names take their kind's
  colour; `fn struct enum trait`, the dot beside every entity; `──▸ calls`, a typed, directed
  relation, the label appears when an end is selected; `lit`, the selected entity, its callers and
  callees, everything else recedes; `amber ring`, inside a live unit's blast radius.
- The card with nothing selected has the drawing's title and text for its lens, and on Code the four
  kinds with their colours. On Files and Concepts its text says that a line joins two groups whose
  parts are linked, with how many links.
- The sentence in the column, on Code, how a large map stays readable: zoom decides how many
  entities show, each one shown is named, and tests are proof on a card and not on the map. On Files
  and Concepts: one kind of subject a lens, and everything else on the card.

**An entity's card.**

| Row | What it holds | Source |
|---|---|---|
| head | kind dot, name, kind; file and line, degree, district | `SelectedCard`; `/api/graph?card=` |
| Called by, Calls | the six busiest of each, with the relation, or `no callers`, `calls nothing` | `SelectedCard` |
| File | the file, which opens in Files | `Card.file` |
| Proof | `proven by <n> tests`, or `no test reaches this entity` | `Card.proven_by` |
| Concepts | each concept with its weight, how many it holds | `Card.concepts`, which gains the weight |
| Memory | the run's findings on the file and decisions that govern it, and its meetings | criterion 9's reading |
| Directed calls, Neighborhood | the chips that open each view | `Card.decisions` for the count |

- The card is the short answer; the part's page in the column is the whole one, with the code's own
  comment, every use and every record of it. Its way back to the groups goes, since `Clear
  selection` is that.
- `frame` marks up to 20 neighbours on each side of the selection, as today; the card names six.
- A decision of the run is what spec 323's Notes count as one.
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
| `tests/code_lens_map_real_store_periphery.rs`: `real_graph` reads `crates/` beside `src/`; every pill at the whole map becomes the floor; more entities in all at a closer camera becomes more of one community; an entity outside the four kinds is no longer asked for; the release-only 8 ms test times the whole map and the largest district and takes the middle of several frames | 2 |
| the saved copy's map in `tests/console_saved_understanding_periphery.rs` | 3, 6 |
| the place and way back of a part in `tests/console_part_periphery.rs` | 5 |
| the tests that hold the order of a neighborhood's answer | 11 |
| `tests/console_groups_periphery.rs`, which goes with the tables; what it holds of an unread graph, withheld code and tests left out is held by the new route's test | 6 |

## Out

- The place a meeting's remark is about: no record names it, and none is read out of its words, since
  a remark also names files its author only read.
- Which file an agent is editing this minute: no record says it.
- Stepping the other run views through the slider (row G39).
- The map of another project (row G28).
- Removing `/api/state`, `/api/events` and what nothing reads of `/api/graph` (row G47). This view
  reads `card=`, `seed=` with `from=` and `to=`, `explain=` and `view=calls` of `/api/graph`, which
  stay.
- A written purpose of a part, and the share of the code nobody has described (row G41).
- An unmerged earlier run's work marked on the map (row G40).
