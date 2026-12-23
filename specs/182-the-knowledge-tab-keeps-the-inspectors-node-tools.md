# 182 - The Knowledge tab keeps the inspector's node tools

## Goal

Spec 179 deletes the old dashboard page (`PAGE_TEMPLATE`, `crates/rigger-dash/src/dash.html`). Specs
177 and 178 carry its lenses, its card and its call walk to the Knowledge tab, and nothing carries
the rest of its inspector: what surrounds any node, a decision or a finding included, which edges
produced it, how two nodes are joined, why a node is as it is, and what a unit of the run knows.
Deleting the page would lose each.

This spec gives those tools to the tab by the drawing code and the `/api/graph` replies the old page
has. It makes exactly these true, and nothing else:

1. A subject's card opens its neighborhood, with its tier filter, its provenance and its memory
   rail.
2. A second node in that view shows the path to it.
3. A toggle shows the rationale of what the open view draws.
4. The Code lens's rail lists the run's units, each opening what it knows.

OUT: any change to a reply or to the graph; the old page's Code lens grain box and its subject
re-projection, which spec 179 drops; the lenses, the card and the walk (177); the run's activity
(178). The visual contract is the planned side of `docs/design/mission-control-mock.html`, which
spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
430e3be3468b4ed8a07481762f7f04662fd806c9. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 175, 176, 96, 194, 188, 189, 97, 192, 172, 98, 177, 178, 182,
179.

**RELIES ON.**

| Spec | What spec 182 relies on | What spec 182 changes in it |
|---|---|---|
| 177 | the tab, its open value, stage, card, rail and link; `graph-lenses.js` and its stylesheet; the walk | the open value gains the view, its far end; the card a last row and live chips; the rail a last section |
| 178 | the lens bar's toggle | the bar gains a second toggle after it |
| 188 | the Plan view's units, each with its word | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2, 3, 4 | 1 | each works on, or opens, the view 1 draws |
| 5 | 1, 2, 3, 4 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| the seed arm of `/api/graph`: `neighborhood_of`, `Neighborhood` with `explain`, `memory` and `path` | `graph_route`, `crates/rigger-dash/src/dash.rs`; `crates/rigger-domain/src/contextgraph/query.rs` | the neighborhood, its provenance, its memory and a path |
| `unit_content_seeds`, `unit_seeds` | `dash.rs` | a unit's id answered by the decisions and findings its spawns made and their files, no node holding the id |
| the explain arm: `rationale_batch`, `node_rationale` | `dash.rs`, `query.rs` | the decisions, findings and lessons of many nodes in one read |
| `Card.decisions` | `query.rs` | the card's count |
| `renderGraph`, `renderMemoryRail`, `tierClass`, `KG_TIERS`, `rationaleBadge`, `overlayNotes` | `dash.html` | the drawing the tab shares |
| `seedGraph`, `pathTo`, `setOverlay`, `loadRationale` and its handlers | `dash.html` | the old page's own controllers, which stay there |

**THE SHARE, decided.** As spec 177 cuts it, a function of the old page that turns a reply into
markup moves to `graph-lenses.js`, and what holds a page's state or listens stays: the rows, edges
and provenance `renderGraph` writes, the lists of `renderMemoryRail`, `tierClass` and `KG_TIERS`,
`rationaleBadge` and `overlayNotes`, each moved by the criterion whose tool draws through it, with
the style rules of its classes into `graph-lenses.css`. A moved function reads no page state:
whether the old page's overlay is on (`kgOverlay`) is asked where that page calls the row's writer,
which hands the row its leaves or nothing. A test that names a moved function or constant reads it
from `GraphLenses`, by the criterion that moves it. The old page draws what it drew, by its own
controllers; the tab's are below, and spec 179 deletes the old page with its own.

**THE NEIGHBORHOOD VIEW, decided.** It takes the stage in place of the lens drawing, as the call
walk does: the stage holds the lens, the walk or this view, and opening one closes another. It is
part of the tab's open value (spec 177), so its read is the latest or draws nothing, a frame and a
scrub leave it as drawn, and the link carries its seed in `near`. It reads
`/api/graph?seed=<id>&depth=2` with the tests toggle's choice and draws:
- the head: `← overview`, `neighborhood of <seed> (depth 2)`, and for an id holding `::` the links
  that open spec 177's walk;
- the tier filter: one checkbox per tier of `KG_TIERS` (`extracted`, `inferred`, `ambiguous`), all
  checked when the view opens from a card, a chip or a link and kept by a re-seed and a path;
  unchecking one hides that tier's edges without a re-read, a node's degree staying what it was;
- `Nodes`, a row each with its label, its kind and `god-node · deg N` past five edges in view; and
  `Edges (tier-tagged)`, each with its relation and tier, or `none (all tiers hidden or no edges)`;
- `Provenance of <seed> (explain)`: per edge that made the node, a line `<from> <rel> <to> <tier>
  event #<source>`, or `no recorded provenance`; no section when the reply has none, as a unit's has
  not;
- under the head alone, for a reply with no node, `no knowledge-graph neighborhood for this node`,
  with ` - tests are hidden` while they are; for a graph that cannot be read its reason; and for a
  read that failed `the knowledge graph is unavailable`, a re-read that fails keeping what is drawn.

The tab makes each row focusable after the shared code writes it. A click or `Enter` on a row
re-seeds the view with no path, a decision, finding, lesson, document or criterion row like any
other, the focus going to the seed's row, and the card follows, the server's `card` answering any
node; at a concept's grain other than the default, whose id the seed read does not know, the chip
that opens the view is not drawn. An id no node holds leaves the lens's idle label in the card's
place. `← overview` returns to the lens with the seed selected when that lens draws it, else with
nothing selected. A lens click, a search hit, a rail chip and `Fit whole map` close the view and
then act, with no re-projection of the seed.

While the view is open the memory rail sits under the card: `decisions (N)`, `findings (N)` and
`concepts (N)`, each `none` when empty, and hidden when all three are. It is what the seed's files
know, whoever recorded it, not what surrounds the seed.

The view opens from the card. Every card in the tab but a concept's at a grain other than the
default gains a `Neighborhood` row after its last row: a `neighborhood (depth 2)` chip, and on a
code entity's card `N decision` or `N decisions` when `Card.decisions` is not zero, each opening the
view of that card's id. The old card's MEMORY chips did both, and spec 177's card leaves them out
for this row. A chip spec 177 draws as text for want of a lens, a document's or a decision's, opens
the view of it.

**THE QUERY PATH, decided.** Shift-click on a row, or `Shift+Enter` on the one that has the focus,
reads the view again with `from=<seed>&to=<row>`, and the reply's `path` is the fewest-hop chain
over every live edge. The head adds ` · path <a> → <b> (N hops)`, `hop` for one, the rows and edges
on it are marked, and the head names the nodes of the chain the view does not hold. On the seed's
own row it takes the path away. A second one replaces the path. A pair no chain joins, or an end the
graph does not hold, reads ` · no path to <b>`; a view seeded by a unit offers none. The link
carries the far end in `to`, and the tests toggle reads the open view again with both ends.

**THE RATIONALE OVERLAY, decided.** The bar gains a toggle after spec 178's, on every lens, that
reads `rationale overlay: off` or `rationale overlay: on`. The bar, because it switches every view
the tab draws, as 178's does. On, it reads the open view's nodes through
`/api/graph?explain=<id>,...`, in as many requests as keep each address under 8 KiB, half of the
server's limit on a request head, and draws once when all have answered: each node's governing
decisions, its findings and its lessons, which the memory rail does not list. With one that failed
the bar reads `rationale overlay: on - not read`. A row whose node has a leaf carries `why · N`,
which opens to each leaf as `<kind> · <preview>` over its full text, and stays open across a redraw.
Under spec 177's walk it draws that code's `rationale (why)` notes. It draws nothing on a lens
drawing. A click or a key inside a badge is the badge's own disclosure and never re-seeds. Off, it
clears the badges and reads nothing.

**THE RUN'S UNITS, decided.** On the Code lens the rail ends with `Units in this run`: a chip per
unit of the Plan view at the scrubber's position, its id, noted with the word that view gives its
state. A rail section, because a unit is not a map entity and the rail holds the chips that take a
person somewhere. A chip opens the view seeded by the unit's id, which the route answers by the
content the unit's spawns recorded in the run as it stands at the head, whatever the position. No
node holds that id, so the card's place holds the idle label, no provenance section is drawn, the
rows are the unit's own decisions and findings and their files, and the memory rail lists what else
governs those files. With no unit the section is not drawn. A run that begins closes a view seeded
by a unit and keeps any other. The old run tree's other levels, a spec, a stage, a role, an attempt,
seeded names no node holds and drew nothing; they get no chip.

**CONSTRAINTS WALK, decided.**
- empty: a unit that has not started has no content and reads `no knowledge-graph neighborhood for
  this node`; a seed with nothing to list hides the rail.
- repeated: the open seed clicked again keeps one view.
- reverted: the path taken away and the overlay turned off each put the view back as it was.
- DROPPED: a link to an id the graph no longer holds reads the empty sentence.
- concurrent: two tabs each keep their seed, path, tiers and overlay; the answer to a read that a
  later one replaced, or that a closed view asked for, draws nothing.
- crash-resume: a reload restores the seed and the far end from the link, with every tier checked
  and the overlay off.
- cold start: the view opens from a click or a link alone.
- existing data: the replies are the base's, so any graph the old page draws the tab draws. The time
  of a seed, a path and an explain read over this repository's largest file is recorded in criterion
  1's and 2's evidence, beside the old page's, which is the same read.

**DOCUMENT EDITS, decided.** Each criterion adds its tool to section 6.4 of
docs/architecture-addendum-mission-control.md, and criterion 1 this spec's row to the Delivery
table.

## Global constraints

- Hyphens, never em dashes. No new event type; no new crate dependency; no new route.
- Read-only over the repository and the store. The served page references no external URL.
- The served page holds no fold of events.
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE NEIGHBORHOOD VIEW: under node, over a fixture reply, a card's chip opens the
  view with its head, tiers, nodes, edges, provenance and the rail under the card; unchecking a tier
  hides its edges and fetches nothing; a decision's row re-seeds and the card follows; a card of two
  decisions reads `2 decisions`; a reply with no node, one with no provenance, one with nothing to
  remember, one that failed and a graph that cannot be read as stated; `Enter` on a focused row does
  what a click does; a lens picked while the view's read is in flight draws alone; a label holding
  `<img src=x onerror=alert(1)>` is text; and the old page draws that reply to the same markup. This
  criterion OWNS the view, its tiers and provenance, the memory rail, the rows' focus and the card's
  row.
- [ ] a test proves THE QUERY PATH: each gesture on a row reads its two ends and marks the chain,
  the head counting one hop and two; the seed's row, a second row and an unreachable one do as
  stated; the tests toggle keeps the path; every class a mark takes has a rule in the served console
  page; and the link restores the far end. This criterion OWNS the path.
- [ ] a test proves THE RATIONALE OVERLAY: the toggle reads its two texts on each lens; on, over a
  view of 400 nodes each request's address is under the bound and together they name every node
  once, one that fails says so, and the rows with a leaf carry their badge, a lesson among the
  leaves, and the walk its notes; a click in a badge does not re-seed and an open one stays open;
  off, it clears them and fetches nothing. This criterion OWNS the toggle, the badges and the notes.
- [ ] a test proves THE RUN'S UNITS: the rail draws a chip per unit of the Plan view with its word,
  at two positions, and none in a run with none; and a chip reads the unit's id and draws the
  content's rows over the idle label; and a `RunStarted` closes that view. This criterion OWNS the
  section.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| the tests of the seed and explain arms | `tests/dash_kg_graph_route.rs`, `tests/rationale_overlay_data.rs`, `tests/rationale_overlay_seam.rs`, `tests/graph_click_to_seed_repoint.rs`, `tests/graph_seeds_repoint_denoise.rs`, `tests/subject_view_memory_rail_contract.rs` | keep: no reply changes |
| the tests that read or run the old page's inspector | `tests/dash_kg_graph_route.rs`, `tests/subject_view_memory_rail_client.rs`, `tests/metadata_card_handoff_viz.rs`, `tests/explorer_test_marker_viz.rs`, `tests/dash_calls_render_viz.rs`, `tests/explorer_opening_view.rs`, `tests/subject_lens_overlay_client_arms.rs`, `tests/subject_lens_overlay_served_page.rs`, `tests/subject_lens_overlay_serving_seam.rs` | the criterion that moves the function or constant a test names (1 or 3): read it from `GraphLenses`, `KG_TIERS` in the seed fixture among them, and the `kgOverlay` gate asserted on the old page's call; every other assertion unchanged, since no output changes |
| the tests of where the old page's `#kgrail` docks | `crates/rigger-dash/src/dash.rs` | keep: its layout stands until spec 179 |

## Before launch (operator)

1. Specs 178 and 188 are landed.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
