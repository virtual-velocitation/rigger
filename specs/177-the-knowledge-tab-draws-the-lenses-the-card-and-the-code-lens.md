# 177 - The Knowledge tab draws the lenses, the card and the Code lens

## Goal

The knowledge-graph inspector is on the old dashboard page (`PAGE_TEMPLATE`,
`crates/rigger-dash/src/dash.html`), and Mission Control's Knowledge tab is a placeholder. The Code
lens's map has an engine in the core (`map_build`, `map_frame`, `map_hit`,
`crates/console-core/src/lib.rs`) and no page that draws it. So a person who reads of a finding on
the console has to leave it to see what the code around it is.

This spec makes exactly these true, and nothing else:

1. The Knowledge tab draws the Files and Concepts lenses by the drawing code of the old page, which
   exists once, with its style.
2. A subject's card shows on the tab, with the run's findings on it, and hands on to the other
   lenses and to the Courtroom.
3. The Code lens draws the core's map from spec 98's map form, with its counts.
4. The map's camera, its selection and the rail work as the drawing has them.
5. A code entity's card opens the directed-call walk the old page has.

OUT: the engine and the map form (spec 98); the run's activity on the map (178); the neighborhood,
rationale, tier, provenance and path tools (182); the old page's end and the export (179); any
change to what `/api/graph` answers; how the old page behaves. The visual contract is the planned
side of `docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 177 relies on | What spec 177 changes in it |
|---|---|---|
| 183 | the map fragment, `window.rigger`, the link's view and selection | the map placeholder and its row of the placeholder test |
| 96 | `console::court::location`, a finding's lens and step; the Courtroom's link to a unit and a round | nothing |
| 196 | the shell's one function that addresses a fetch to the page's project | nothing |
| 98 | the map form, `map_kind`, `legend()`, the label sizes, `DrawDistrict.size`, `RailCandidate`'s two fields | `DrawEntity` gains `label`, the frame `labelled`, `graph_query` one kind |
| 173 | `console::rounds`, the wire's `meta.spawn` | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2, 3 | 1 | the card's rows are among what 1 moves; the map draws under 1's lens bar |
| 4 | 2, 3 | it moves 3's camera and gives 2's card the selection's rows |
| 5 | 2, 4 | the walk opens from 2's card and selects by 4's selection |
| 6 | 1, 2, 3, 4, 5 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `/api/graph` with `lens=files`, `lens=concepts`, `card=` and `view=calls` | `graph_route`, `calls_route`, `crates/rigger-dash/src/dash.rs` | every reply the tab draws, unchanged |
| `kgSvg`, `forceLayout`, `renderCard`, `renderKgCalls`, `layeredLayout`, `esc` | `dash.html` | the drawing the tab shares |
| `renderKgOverview`'s toolbar, panes and panel, `loadCard`, `setTests`, `seedCalls`, `showFrontierChoices` and the listeners | `dash.html` | the old page's own controllers, which stay there |
| `graph_load`, `map_build`, `map_frame`, `map_hit`, the `map_*` kinds of `graph_query` | `crates/console-core/src/lib.rs` | the map, its hit test, its search, its rail and its fits |
| `SelectedCard` | `crates/rigger-console/src/console/map.rs` | the selection's Called by and Calls |

**THE SHARED DRAWING, decided.** `crates/rigger-dash/src/console/graph-lenses.js` holds the
functions of `dash.html` that turn a reply into markup or a layout, and nothing else: `kgSvg` and
`forceLayout` with the hulls and labels they draw, the part of `renderKgOverview` that turns an
overview's reply into what `kgSvg` draws (each cluster's node, radius and label, each edge's width,
the hull of each directory by `kgFilesDirOf`), `kindColor`, the rows `renderCard` writes,
`layeredLayout` and the layers `renderKgCalls` writes, and `esc`. None reads a page's state,
fetches, listens or writes into the document: what one needs beyond its reply it takes as an
argument, and it answers its markup. `kgSvg` answers beside it what it sets in the page today, the
laid positions with their radii and labels (`kgLabelState`) and the drawn extent (`kgDrawn`); each
page keeps the two, and the pure functions over them, `kgVisibleLabels`, `kgOpeningView` and the
arithmetic of a zoom about a point, are in the shared file, so the old page fits, thins its labels
and resizes as it does and the tab does by the same code. Where a function of the old page mixes the
two it is cut at that line, its toolbar, its containers and its re-reads staying where they are.
Each page inlines the file in a function of its own that hands out one object, `GraphLenses`, so no
name of it meets a page's; `rigger dash --export`, which writes the old page until spec 179, inlines
it too. The style rules of every class those functions write move with them into `graph-lenses.css`,
over variables that each page sets from its own tokens, the console in both its themes. So the
drawing exists once, and each page keeps its own controllers. The old page's markup does not change.
The functions escape every string through `esc`, as now; what this spec adds beside them inserts
text.

**THE TAB, decided.** It draws the drawing's bar, the three lenses, the search box and `Fit whole
map`, its `describes` label and its tests toggle, whose choice every read of the tab carries, and on
Concepts alone the grain box: the Concepts fold reads the grain that `resolution=` names
(`Lens::grain`) and the Files fold reads none. It holds one value, what is open: the lens, the
grain, the selection and the walk. One function reads what that value names and draws it, the answer
to its latest read alone, so a card that arrives redraws nothing else and a lens left while its read
is in flight never draws. A wheel and a drag zoom and pan those two lenses' drawing, as on the old
page. The value outlives a tab click, and the link carries it, `#/map/<lens>[/<selection>]` with
`grain`, `walk` and `dir` after `?`, each value percent-encoded; a link with none opens the Code
lens, or Files until criterion 3 lands. The tab keeps nothing of a run, so a run that begins changes
its Memory row alone.

A click on a file or a concept selects it: its node is marked, its card opens, and there is no
drill. A concept's id names its grain, so selecting one reads the lens at that grain. A graph is the
tree's as it stands: the lenses, the card and the map read the graph as it is now at any scrub
position, and the tab says so below the head. A frame or a scrub re-reads the Memory row alone.

**THE CARD, decided.** On each lens the card is the server's for `/api/graph?card=<id>`, with
`lens=concepts&resolution=<grain>` for a concept (`CardResponse`: file and line, degree, community,
concepts, top entities, top evidence, `proven_by` and `proof_evidence`), drawn by the shared rows
less the old MEMORY counts, whose place the Memory row takes and whose chips open a view spec 182
brings. Until that spec a chip with no lens to open is text. Criterion 1 lands the selection with
its `card=` read, the reply held and not drawn, and criterion 2 draws that reply. Below them the
Memory row is a core fold, `view("findings", {position, file})`: the `ReviewFinding`s of the run at
the position one of whose entries is about the card's file, by spec 96's `location`, the file being
the entity's own or the file card's id, and a concept's card having no such row. Each has its id,
its lens, or its step for one no lens recorded, its unit and its round by `console::rounds`; one id
twice in a round is the later record. A chip opens the Courtroom at that unit and round; a finding
whose record names no spawn is in no round, so its chip reads its id and opens nothing. The File and
Concepts chips switch to that lens with the subject selected. With nothing selected the card's place
holds the lens's own label, and while a card is awaited `reading the graph`:
- Code: `Wander the map` over the mock's text, "Districts are named by purpose; the entities you can
  see are always labelled. Scroll to zoom in and more appear, drag to pan, double-click a district
  to enter it, click an entity to light its callers and callees. Every chip on the right flies you
  somewhere worth looking.", and four kind swatches in the tokens of `legend()`'s kinds row;
- Files: `Files lens` over "Files as subjects; an edge means the two files' entities call each
  other. No entity nodes here - they are chips on the card.";
- Concepts: `Concepts lens` over "Concepts sized by evidence weight; edges join concepts sharing
  evidence, labelled with the count. Entities and files stay in the card."

**THE CODE LENS DRAWING, decided.** The Code lens is spec 84's map: the core lays out, ranks, labels
and hits, and the page draws `map_frame`'s list on a canvas and decides nothing. It loads spec 98's
map form through `graph_load` when the lens is shown, at the fit the first time and at the camera it
had after that. It draws the district pills at their `size` with their captions, no hull, whose
`radius` serves the hit test; the labelled entities with their dots, each label where the core
placed it, `DrawEntity` gaining `label`, the offset `place_label` chose; the edges with the selected
end's relation; and `legend()`. It resolves the theme tokens from the page's computed style at each
draw, and a change of theme draws again. Under the canvas: `<n> entities · <m> districts · <k>
labelled at this zoom · <t> tests hidden` and ` · scroll to zoom · drag to pan · double-click a
district`, with ` · selected <name>` before the tests while one is. n is the map's entities, which
the search box counts too, k those the frame labels inside the viewport, which it answers as
`labelled`, and t is the map form's `tests_hidden`, its part left out at zero.

**THE CAMERA, THE SELECTION AND THE RAIL, decided.** Every camera is the core's. A double-click
enters a district by its fit, whatever entity is under it: `map_hit` takes `district: true` and
answers the district whose drawn pill's box holds the point, else the one whose centre is nearest.
`Fit whole map` uses the other fit; a scroll and a drag use one new query of `graph_query`,
`map_camera {camera, viewport, pan | zoom}`: a pan by a pixel delta divided by the scale `frame`
draws at, or a zoom by a factor that keeps the world point under the cursor where it is, the zoom
held between 0.5 and 64, and the opening camera, zoom 0, read as the whole map's centre at 1.0. A
resize builds again. A press that moved the camera is no click. A click on an entity selects it
through `map_hit`. Its label is then the first placed after the pills; when a pill blocks its four
places it stands at the nearest free place straight above or below the pill's box, which
`DrawEntity.label` answers like any other, so `frame` always draws the selection; and the card gains
the `SelectedCard`'s Called by and Calls rows, one chip an entity, noted with its relations, which
select. A click that hits no entity, or Escape while the tab is shown, no palette is open and no
field has the focus, clears the selection.

The search box lists `map_search`'s first twenty hits, kind and degree beside each, and one flies
there. The rail, which only the Code lens draws, has chips that fly the camera to an entity and
select it: it is titled `Landmarks · busiest entities`, six chips noted `deg <N>`; then `Changing
right now`, `Argued about in review`, noted `findings`, over the graph's findings from every run,
and `Bridges between districts`, five each, the others noted with the district. An empty list draws
no heading but the second, which reads `nothing in flight at this moment`, the drawing's empty
sentence, until spec 178 gives it its files. The search box and `Fit whole map` open the Code lens
when another lens or a walk is shown, then act. An entity a chip names that the map does not hold
keeps its card, moves no camera and draws no Called by or Calls row.

**THE CALL WALK, decided.** The old page offers the walk in the head of a node's neighborhood; the
tab offers it on the card of a code entity, an id holding `::`. After the Calls row the card draws a
`Directed calls` row of three chips, `execution path →`, `← call sites` and `flow (both)`. Each
reads `/api/graph?view=calls&seed=<id>&dir=<down|up|both>&depth=6` and draws the walk in the stage
in place of the map, by the shared layers, as the old page draws it: the direction and its switcher;
layers from left to right, each cut at 24 nodes with `+K more held back`; a node of several
definitions noted `(N candidates)`, which lists `this name has N definitions - choose one to
continue the walk:`; an up walk's `referenced but not called`; and `no calls for this node in this
direction` for a walk that holds its seed alone. A node the map holds selects its entity in the Code
lens. One it does not hold, a test or a kind `map_kind` leaves out, starts the walk again from
itself in the same direction, and so does a chosen candidate; a file, as a `referenced but not
called` row can be, opens the Files lens with it selected. `← overview` goes back to the Code lens
with the seed selected.

**CONSTRAINTS WALK, decided.**
- empty: with no graph built, or no community in it, the tab shows the reply's own empty sentence;
  with one that cannot be read the reason, from the reply's `X-Rigger-Graph-Error`, in the place of
  its `describes` label; a file with no finding draws no Memory row.
- repeated: two clicks on one entity keep one selection.
- reverted: a selection cleared puts the lens's own label back.
- DROPPED: a card for an id the graph no longer holds answers `{"card": null}`, which clears the
  selection and, on the Code lens, loads the map again; a link to one opens the lens alone.
- concurrent: two tabs each keep what they have open; a graph rebuilt while a lens is open is read
  the next time a lens is shown.
- crash-resume: a reload restores what the link carries, and starts the camera at the fit; a read
  that fails draws `the knowledge graph is unavailable`, and showing the lens again reads again.
- cold start: the tab reads nothing until it is shown; it then draws `reading the graph` until its
  first answer, and builds the map once its canvas has a size.
- existing data: a graph of a tree extracted before spec 98 has no `syntax` until its snapshot is
  made again, which that spec's version bump makes happen at the next read of the code.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 2 rewrites
section 6.4's hint and its sentence on the card, criterion 5 adds the walk to it, and criterion 1
adds this spec's row to the Delivery table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; no new route.
- Read-only over the repository and the store. The served page references no external URL.
- The served page holds no fold of events and no layout of the map.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE SHARED DRAWING and THE TAB: both pages and the old page's export inline one
  `graph-lenses.js` and one `graph-lenses.css`, the old page draws each fixture reply to the markup
  it drew, and every class the functions write has a rule in the served console page; `kgSvg`
  answers the positions and the extent the old page read, whose opening fit and thinned labels are
  as they were; under node, over fixture replies, the tab draws the bar, one lens bar and no drill,
  the Files and Concepts lenses with their label and toggle, the grain box on Concepts and none on
  Files, the mark of a selected node after its `card=` reply arrives, and the reason for a graph
  that cannot be read; a Files read answered after Code was picked draws nothing; and the link
  restores the lens, the grain and a selection holding `/` and `%`. This criterion OWNS the two
  files, the tab's bar, its open value, its link and the two lenses.
- [ ] a test proves THE CARD: `view("findings", ..)` answers a file's findings with their lenses,
  units and rounds, one that cites a line, one that cites an entity, an adversary's and one with no
  spawn among them, and none of another file's; under node a card draws its fields with one memory
  row and its chips open the lens or the Courtroom they name, a concept at grain 2 has its card,
  each lens with no selection shows its label, and a card field and a finding holding `<img src=x
  onerror=alert(1)>` are text. This criterion OWNS that view, the card on the tab and the idle
  labels.
- [ ] a test proves THE CODE LENS DRAWING: over this repository's own graph through the map form,
  the page draws each item of `map_frame`'s list, each label at its answered offset and none on
  another's box, the legend's six rows and the status line, with a selection, without tests hidden
  and with none selected, in both themes. This criterion OWNS the canvas, `DrawEntity.label`,
  `labelled` and the status line.
- [ ] a test proves THE CAMERA, THE SELECTION AND THE RAIL: `map_camera` answers a table of pans and
  zooms, from zoom 0 and at each bound, the point under the cursor staying; under node each of the
  five gestures sends its query, a double-click on a small district's pill, outside its hull, and
  one on a dot each entering that district, a drag selects nothing, a click selects and gives the
  card its two rows with the entity drawn though another label stood in its place and though a pill
  covers its four places, Escape clears and in the palette does not, a search hit, each rail chip
  and a card's entity chip fly to their entity, and the four lists hold their count and notes. This
  criterion OWNS `map_camera`, the camera, the selection, the search and the rail.
- [ ] a test proves THE CALL WALK: under node each chip reads its address and draws its walk; a
  layer of 30 nodes draws 24 and `+6 more held back`; a candidate and a node the map lacks each
  start the walk again; a node it holds selects its entity and a file opens the Files lens; a walk
  of its seed alone reads its sentence; the tests toggle reads the walk again; and the link restores
  the walk. This criterion OWNS the walk on the tab and its row on the card.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests that run the old page's script through `dash::live_page`, `run_node_harness` or `run_page_harness`, and those of its export | `tests/`, `crates/rigger-dash/src/dash.rs` | criterion 1: keep, the old page's one script holding `graph-lenses.js`; one that names a shared function reads it from `GraphLenses` |
| the tests that read the old page's lens and card markup | `crates/rigger-dash/src/dash.rs` | criterion 1: keep, for the same reason |
| `the_served_page_ships_the_directed_call_layered_render` and its harness test | `tests/dash_calls_render_viz.rs` | criterion 5: keep |
| `the_route_clamps_depth_and_defaults_the_tier_floor_in_the_provider_arguments` and the route's other tests | `tests/dash_calls_route_periphery.rs` | keep: the route is unchanged |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 1 drops the map row |

## Before launch (operator)

1. Specs 96, 98 and 196 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
