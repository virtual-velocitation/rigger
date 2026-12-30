# 307: The old dashboard page goes

## Goal

The dashboard serves two pages. The old one answers at `/`, the address rigger prints, so it is
the one a person lands on. The console that specs 213, 300 to 306 and 308 built answers at
`/console`, an address nothing prints. The old page goes: the dashboard's address opens the
console, and the old page and its one-file export are removed. With the page at `/` changing,
the dashboard also gets an address of its own that says whether it is healthy, so nothing has
to read a page to find that out.

The old page shows some things the console does not show yet: the release-ready line with its
pull request command, the pending and ready frontier, a halt, uncovered criteria, review
outcomes, the gate heatmap, the tree of units and the drawn map. After this spec the dashboard
shows none of those until a later spec builds each into the console. `rigger status` goes on
printing the release-ready line with its commands, the current blockers and what needs a
person.

## What exists today

- `/` and `/index.html` answer the old page (`crates/rigger-dash/src/dash.rs:4407`), made by
  `live_page` (`dash.rs:3758`) from `dash.html` (`PAGE_TEMPLATE`, `dash.rs:98`), a file of 2,945
  lines.
- The console is answered at `/console`, made by `console_page` (`dash.rs:3766`). Its fonts and
  its core are asked for by whole paths under `/console/` (`console.html:62`, `dash.rs:4416`),
  so the page does not depend on the address it was opened at.
- `rigger status` prints the address a run recorded, `http://127.0.0.1:{port}/`
  (`src/cli/run.rs:2359`, `src/cli/observe.rs:122`).
- `rigger status` and `rigger watch` find a serving dashboard by asking for `/` and reading only
  the `X-Rigger-Dash` header of the answer (`DASH_HEADER`, `dash.rs:307`; `probe_dash_head`,
  `dash.rs:337`; `dash_answer_on`, `dash.rs:450`). They never read the page, and they wait at
  most 750 ms for the answer (`DASH_PROBE_WINDOW_MS`, `dash.rs:445`). A second `rigger dash` on a
  port finds the first one there the same way. Nothing tells them whether the dashboard can read
  its record.
- `rigger dash --export <path>` writes the old page as one file with the run's state inside it
  (`src/cli/dashboard.rs:41`, `dashboard.rs:402`; `render_export`, `dash.rs:3968`). The usage
  text names it (`src/main.rs:285`).
- Tests of what rigger records read a run's state out of that exported file: `exported_state`
  (`tests/common/cli.rs:1927`) runs the export and reads the state, and four test files use it;
  five use its arguments, `DASH_SNAPSHOT_ARGS`.
- Fourteen test files, and unit tests in `dash.rs`, run the old page's own script or assert on
  its markup through `dash::live_page` (`tests/common/served.rs:909` is the harness).
- The old page reads `/api/state` (`dash.rs:4445`, `state_json`, `dash.rs:3651`), `/api/events`,
  `/api/graph` and `/api/instances`. The console reads `/api/instances` and none of the other
  three. Tests read them too: `/api/graph` is asked for in 41 test files and `/api/state` in 12.
- The old page shows another project when its address names one, `/?instance=<id>`
  (`dash.html:634`). The console reads no project from its address; opening another project in
  it is spec 196's. Its header names the project it shows (spec 308).
- A run and the project's understanding each save as one file from the console's palette
  (specs 305 and 306).

## Constraints

- No test of what rigger records or decides is deleted or weakened. A test that reads a run's
  state through the exported page reads the same state another way and asserts what it
  asserted before.
- A test that runs the old page's own script or asserts on its markup goes with the page. What
  it proved no longer exists.
- `/api/state`, `/api/events`, `/api/graph` and `/api/instances` answer as they do today, and
  their tests stay.
- Every answer of the dashboard carries the `X-Rigger-Dash` header as today.
- A second `rigger dash` on a port still finds the first one there, healthy or not.
- The saved copies of specs 305 and 306 are unchanged.
- Nothing is recorded that is not recorded today, and nothing recorded today stops being
  recorded.
- What a person uses today says what is true after this spec: the usage text, the text
  `rigger setup` prints, the README, the handbook, the skills, and the architecture documents
  where they describe the dashboard as it is. Landed specs and plans are history and are not
  rewritten.

## Done when

- [ ] The address `rigger status` prints for a serving dashboard opens the console: `/` and
  `/index.html` answer the page `/console` answers. An address that names another project,
  `/?instance=<id>`, opens the console too, which shows the dashboard's own project and names
  it in its header.
- [ ] The old page is gone. No address of the dashboard answers it, and `dash.html` is in
  neither the repository nor the binary.
- [ ] `rigger dash --export <path>` is refused: it writes no file, ends with a failing status,
  and says on its error output that the old page is gone and that a run and the project's
  understanding each save as one file from the console's palette.
- [ ] `/api/state`, `/api/events`, `/api/graph` and `/api/instances` answer what they answered
  before for the same record.
- [ ] `GET /liveness` answers the word `healthy` with status 200 when the dashboard can read
  its record, and otherwise status 503 with what is wrong in words. It answers inside the 750 ms
  the probe waits: where the record has not answered in that time, it says so. `rigger status`
  and `rigger watch` find a serving dashboard by asking for `/liveness`, and where it answers
  that something is wrong they print its words. A dashboard from before this spec, which has no
  `/liveness` and carries the `X-Rigger-Dash` header on its answer, is reported as serving, as
  today.

## Out

- Showing in the console what only the old page showed: the release-ready line, the frontier,
  a halt, uncovered criteria, review outcomes, the gate heatmap, the tree of units and the drawn
  map. Later specs build them (the Courtroom is spec 96, the Plan spec 188).
- Opening another project in the console, and a link that opens the project it names
  (spec 196).
- Removing `/api/state`, `/api/events` or `/api/graph`. Tests and outside readers ask for them.
- A command that saves a run or the understanding without a browser.
