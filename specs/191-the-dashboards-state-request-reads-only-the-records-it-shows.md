# 191: The dashboard's state request reads only the records it shows

## Goal

The dashboard's state request is slow: about 0.7 to 2.3 s for each poll on this project during a
run, which keeps the dashboard process busy and makes `rigger watch` report it as not answering in
time. It answers quickly.

## What exists today

- Each state request builds a graph around the run's own records by walking two hops from them
  through the whole context graph (`dash_read_graph`, `src/cli/dashboard.rs:606`,
  `g.subgraph(&seeds, 2)`). The walk takes in the code entities of every file those records name.
- What the page draws from that graph is the run's decisions, its findings and the edges between
  them that say one replaces another (`build_graph_view`, `crates/rigger-dash/src/dash.rs:1530`).
  The code entities are read and then left out.
- Measured on 2026-12-28 with the binary built from `1b9687735`: three requests took 0.74, 0.88 and
  2.28 s for 199 KB.

## Constraints

- What the state request answers does not change.
- No event type is added (`.rigger/gates/content.sh:27`).
- The mechanism is the builder's.

## Done when

- [ ] A state request reads the records the page shows and no code entity.
  - On a graph that holds code entities for the files a run's records name, the state request
    answers what it answers today.
  - The entities one state request reads do not grow with the number of code entities in those
    files. A test counts them.

## Out

- The graph tab's own request, which draws code.
- The speed of any other route.
