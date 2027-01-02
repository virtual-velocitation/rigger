# 326 - The Plan draws the pieces, their needs and their gates

## Goal

A person who opens the console's Plan tab reads one line: "Plan renders in spec 96." Which pieces
the run has, what each waits for, how long the chain still to land is and which checks each piece
passed can be read nowhere as a whole. In one live run of 421 events that is 14 pieces with 17 needs
between them, 10 deep.

The record holds all of it, but the page is not sent all of it: of the 130 gate verdicts that run
sent, none names its piece, and the gates a run's workflow declares are not sent at all. For the
same reason the Theater says of every run that its workflow was not recorded, while the record holds
it.

This spec answers rows G10, G12 and G20. The Plan gains a graph of the pieces with their needs,
their state and the longest chain still to land, and a table of every declared gate for each piece.
Every view that reads the run in a workflow reads it in the one the run recorded. The approved
drawing (`docs/design/mission-control-mock.html`, its Planned side) says what a person sees;
`docs/design/console-intent.md` decides where the two differ.

## What exists today

Line numbers are of main at `f13dc5167`.

- The view is one placeholder line (`crates/rigger-servers/src/console/plan.html`), pinned by a test
  (`tests/console_shell_periphery.rs:220`). The core answers `view("plan")` with "not yet available"
  (`crates/rigger-console-wasm/src/lib.rs:515`, its test at `:1333`).
- `op_of_the_run` (`lib.rs:563`) cuts the records to the slider's position and tells no run, not
  started and started apart. It hands `theater` and `next` the stages the page passes, which
  `runNow` takes from the latest answer of `/api/console/workflow`, today's file
  (`crates/rigger-servers/src/console.html:811`).
- `units_of` with `Place::Piece` tells the pieces from the planning and the closing stage
  (`crates/rigger-console/src/console/next.rs:123`). Whether a piece waits or is ready is written
  inside `Walk::entry_of` (`next.rs:323`).
- `piece` answers a piece's state and attempt (`crates/rigger-console/src/console/theater.rs:85`).
  `Blocker::kind_tag` is the state's short form.
- `is_a_reviews_reject`, called by `came`, tells a review's reject (`brief.rs:344`, `:284`). The
  core does not compile `brief`. The rule also reads the `META_CONTRADICTION` stamp, which the page
  is not sent.
- `RunState.needs` holds the needs of the latest `DagRecorded`. `in_order_of_needs` and
  `first_cycle` walk such a graph (`crates/rigger-domain/src/cycle.rs`). Nothing computes a longest
  chain. A cycle can be on record: only the workflow is refused for one, not a planner's proposals.
- A run's start and each later pin of its definition carry the workflow as metadata, read back by
  `workflows_of` and `stages_of`. `console_event_wire` leaves it out
  (`crates/rigger-servers/src/dash.rs:4140`) and sends `replay_key` for the gates at the run's end
  alone (`:4184`). `declared` makes the page's stages and leaves their gates out (`:1753`).
- No view of the page draws an SVG.

## Design

**One view.** `view("plan")` in `op_view` answers everything the tab shows, by one function of
`crates/rigger-console/src/console/` beside `theater`, `next` and `figures`, over the current run's
records up to the slider's position. The page draws the answer and works out nothing: which pieces,
states, columns, rows, chain and cells are all the core's. The graph stands on top, the table under
it at full width.

**The pieces** are those `units_of` places at `Place::Piece`, and no second rule. The planning, the
closing stage and any other single stage have no box and no row, the check-in among them.

**The box** shows the piece's id, and under it, in this order, each part only where there is one:

| Part | Text | From |
|---|---|---|
| state | the state's short tag | the function that answers `Piece`, which answers the tag with it: `Blocker::kind_tag`, else the unit's status word, else `not started` |
| before its start | `ready to build`, or `waits for <ids>` | the entry `next` answers for that piece, `Entry::ReadyToBuild` or `Entry::Waits`, read and not worked out again |
| rejects | `1 reject`, `<n> rejects` | `is_a_reviews_reject`, lifted with the walk that feeds it so that `came` and the core call one function |
| commit | the first 7 characters | `UnitIntegrated::branch_commit` of its last landing, for a piece that stands landed |

- The state is the Theater's, from the one function, so the two tabs never differ at one moment. A
  piece being rebuilt after a failure reads as the Theater and `rigger status` say it does.
- The tag stands beside the piece in the Plan's own answer. It is no serialized part of `Piece`, so
  the Theater's and the Briefing's answers stay as they are.
- `ready to build` and `waits for` are what `next` answers for a piece that has not started, and
  the box has neither where `next` gives that piece neither: while the plan is being made, for one
  a question or a pause holds, for one whose agent is asked for before its start is recorded, and
  in a run that is done or stopped on a defect of its spec. The plan's function reads those entries
  and holds no rule of its own for them, so a later exception of Next's is the box's too. They are
  no second set of states.
- The box is coloured by the tag. The colour is never the only sign. Text that does not fit is
  clamped. The box can be reached by the keyboard, and its accessible name and the words under the
  pointer hold all of it whole: id, state line, what it needs, rejects and commit.

**The needs** are drawn as curves with an arrowhead, from the needed piece to the one that needs it,
under the boxes. A need that names no piece draws nothing.

**The layout.** A box's column is the length of the longest chain of needed pieces before it, and
its row is its place by id within the column. The core answers the two numbers and the page
multiplies them by fixed sizes, in inline SVG made with `createElementNS` and no dependency. The
graph has its natural size and scrolls sideways in its own box, at every width of the page.

**The longest chain still to land** is computed and never recorded. It is the longest chain by needs
of pieces that are still to land, counted in pieces. Of two as long it is the first when they are
compared piece by piece in id order, from the first to land on.

- Still to land is every piece that has not landed but one that is done with its work unmerged
  (`is_done_unmerged`). An escalated piece is still to land.
- Its needs are drawn in the accent colour, the boxes are not. A line over the graph names its
  pieces in order and says how many they are, also where it is one piece and has no need to mark. It
  is called the longest chain still to land, never what holds the run up.
- With no piece still to land nothing is marked, and the line says that every piece has landed, or
  where one ended unmerged, that none is still to land.
- Where pieces still to land need one another in a circle there is no longest chain: nothing is
  marked, and the line says so and names the piece `first_cycle` answers. The boxes are still drawn,
  each once. One in the circle, or waiting on it, has the column its needs walked before it give, as
  `in_order_of_needs` orders them.
- One walk in `crates/rigger-domain/src/cycle.rs`, beside `in_order_of_needs`, gives the columns and
  the chain.

**The workflow in force.** The server marks each record that pins the run's definition, its start
among them, with the stages in force from there, as `declared` makes them, each with its gates in
declared order (`DeclaredStage` gains `gates`). A pin whose workflow was not recorded or cannot be
read is marked as holding none, and then none is on record from that pin on, as `stages_of` reads
it. The metadata's text is not sent.

One function of the core answers the stages in force of the run it reads: those of the latest mark
by then, else the ones the page passes; and which of the two they are. `theater`, `next` and the
plan's function each call it and nothing else chooses stages for them, so no two views disagree.
What this changes for a person:

- The Theater draws the run in its recorded workflow and says nothing of the project's file. Only
  where none is on record does it draw today's file and say so, in today's words.
- After a later pin the run is drawn in the workflow in force at the slider's position, not the one
  it started with: the Briefing already reads the last in force (`stages_of`), and the pieces built
  since stand in its stages. Where the stages in force are a later pin's and differ from those the
  start recorded, a start that recorded none included, the Theater says that the run's workflow
  changed after it started and that the one in force at this moment is drawn. Before that pin, and
  after one that changed no stage, it says nothing of it. The function answers which case it is.
- The rail and the Plan say that the project's workflow could not be read only where none is on
  record either.
- The Plan says over the table that the run's own workflow was not recorded, where it was not.

The page still asks `/api/console/workflow` when it does today, and the Theater, the rail's Next and
the Plan wait for its first answer, a refusal too, as today.

**The table** has a row per piece, by id. Its columns are the gates of the stage the pieces stand
in, in declared order, then by name every other gate that a proposal of a piece names or that a
piece has a run of, as a run is told below. A verdict that is no run makes no column: not a settle
record, whose gate has no name, nor a gate an agent asked for that no stage and no proposal names.
Where no workflow is on record the columns are the latter alone, and today's file gives none.

| Cell | When |
|---|---|
| ✓ passed, ✗ failed | the latest run of that gate for that piece by then, by its place in the log |
| at the run's end | no such run, and the plan defers the gate to the run's end (`DagRecorded`, `deferred`) |
| not run | no such run, and the piece declares the gate, or no workflow is on record |
| not declared | no such run, and a workflow is on record by which neither the piece's stage nor any proposal of it names the gate |

- A run is a verdict that `GateRow::records_a_run` holds of, under the key of the piece's own gate
  (`{unit}/gate:`) or of its gate on the merged tree (`{unit}/postmerge-gate:`). A skip, a settle
  record and a gate an agent asked for with `rigger gate` are none. A flaky pass is a pass.
- A cell whose run was of an earlier attempt than the one the piece is at names that attempt, so the
  red gate that sent a piece back stays in sight while it is rebuilt.
- A cell whose run was on the merged tree says "on the merged tree".

**Which moment.** Everything is as it stood at the slider's position, from the records up to there:
the latest plan, the landings, the verdicts and the latest pin by then. Nothing live is read.

| At that moment | The view says |
|---|---|
| no run, or the run had not started | the words the Theater has for it |
| the run has no piece | that no plan is recorded yet, or, where one is, that it holds no piece; no graph, no chain and no table |
| a planning unit has not landed | that the plan is still being made, over what is drawn of it |
| pieces started and no plan is on record | that the plan was not recorded, over the boxes of those pieces, which have no needs |
| the run cannot be read | why |
| no workflow is on record and today's cannot be read | why, and that no closing stage is told apart from the pieces |

## Constraints

- No fixed name of a gate, a stage or a language. No threshold or limit of this spec's own.
- Nothing to show, not recorded and could not be read each say so in words, never a blank cell or an
  empty graph.
- One home per rule: a rule named above is moved or called, never copied. The Briefing and the
  rail's Next answer what they do today, but for the stages Next reads.
- Every string of the record is drawn as text (`textContent`).
- A saved copy does not run this view or the Theater, as today.
- At 1600, 1280 and 1024 px wide and at a phone's width, in both themes, the page itself does not
  scroll sideways and no text is scaled down.
- A test holds which pieces, numbers, cells and marks. A rule is held by a test of the function that
  owns it, and the page test holds what the page draws of an answer and not the rule again.
- No new event type and no new dependency. Hyphens, not em dashes. Every gate green.

## Done when

Landing order: 1 and 4 first, side by side. 2 and 3 need 1. 5 needs 1 and 4. 6 needs 5. 2, 3 and 5
need none of each other. 7 is last. A test of one criterion holds what that criterion owns, and not
that nothing else stands in the view.

- [ ] **1. The Plan draws the run's pieces with an arrow from each piece to those that need it.** At
  the slider's position each piece of `units_of` is one box that names it, in the column and row
  Design gives, or the view says in words why there is none. This criterion OWNS the view's name in
  `op_view`, its function beside `next`, the boxes, arrows and words of state of the run in
  `crates/rigger-servers/src/console/plan.html`, and the columns beside `in_order_of_needs`; it
  removes the placeholder line with its test. What else a box says is criterion 2's, the chain 3's.
  - A table test in `crates/rigger-domain/src/cycle.rs` holds the columns for no piece, one, a line,
    a piece that needs two of unequal depth, a need that names no piece, and a circle with one
    behind it.
  - A test at the core's seam, as `next` has its own, holds the pieces and the needs between them
    for a run with planning and a check-in, at a moment before a second plan replaced and dropped
    some and after it, and each row of Design's table of moments.
  - A page test holds the boxes and arrows drawn from an answer, that they follow the slider, an id
    that holds markup drawn as text, and the words of each of those moments.
- [ ] **2. Each box says how its piece stands.** It shows the state, whether it is ready or waits,
  its rejects and its commit, as Design's table of the box gives them (`kind_tag`, `Entry`,
  `is_a_reviews_reject`, `branch_commit`). This criterion OWNS the tag beside the piece in the
  Plan's answer, the reading of `next`'s entries, the lifted reject rule, the `META_CONTRADICTION`
  stamp on the page's event wire, which that rule reads, and the box's text, colour and accessible
  name.
  - A test at the core's seam holds the parts for a piece rebuilt after a review's reject, one
    failed on a gate, one escalated, one landed, one landed from an earlier run and one whose
    landing was taken back; and that every state is the one `theater` answers for the same records.
  - A test at the same seam holds, for every piece that has not started, that the box's words are
    the entry `next` answers for that piece over the same records, and that it has neither phrase
    where `next` gives neither: over a piece that waits, one that is ready, the plan still being
    made, a question holding the piece, an agent asked for before the piece's start is recorded,
    and a run stopped on a defect of its spec. The tests of `next` and `brief` stay as they are,
    the Briefing's whole answer among them.
  - A test of `console_event_wire` holds the stamp on a record that has it. A page test holds the
    text, the colour's class and the accessible name of a box with every part and of one with none.
- [ ] **3. The longest chain still to land is marked and said in words.** Its arrows have the accent
  colour, and a line over the graph names its pieces and their number, or says why there is none.
  This criterion OWNS the chain beside `in_order_of_needs`, by `first_cycle` where there is a
  circle, which pieces count as still to land (`is_done_unmerged`), the line and the marking. It
  changes no box.
  - A table test in `crates/rigger-domain/src/cycle.rs` holds the chain for none, one piece, a line,
    two as long that part at the last piece, two as long that part at the first, and a circle.
  - A test at the core's seam holds the chain before and after its first piece landed, with an
    escalated piece in it, with one that ended unmerged, with every piece landed and after a landing
    was taken back. A page test holds the marked arrows and the line for a chain of three, for one
    of one piece, for a circle and with every piece landed.
- [ ] **4. The page is sent the workflow in force and the key of every gate verdict.** Each record
  that pins the run's definition carries the stages it put in force with their gates, or that none
  is on record, and every `GateVerdict` with a `replay_key` carries it (`console_event_wire`,
  `declared`, `DeclaredStage`, `WireEvent`). This criterion OWNS what the event wire gains for the
  table and the stages, its restoring in the core, and the `gates` of a stage, which
  `/api/console/workflow` answers too. It changes nothing a view shows; who reads them is criteria 5
  and 6.
  - A test of `console_event_wire` holds the mark on a start, on a later pin with another workflow,
    on a start and a pin with none and on one whose text cannot be read, no mark on any other
    record, and the key of a piece's own verdict, one on the merged tree, a skip and one at the
    run's end.
  - A test in `crates/rigger-console-wasm/src/lib.rs` holds that both reach the event the core
    folds, with a pin that holds none told apart from a record that pins nothing, and that the run
    stays as done or not done as without the keys.
- [ ] **5. Every view reads the run in the workflow it recorded.** The Theater, the rail's Next and
  the Plan take their stages from one function of the core, which answers the recorded ones in force
  at the slider's position, else those the page passes, and the Theater says "The run's own workflow
  was not recorded" only in the second case, and that the workflow changed after the start only
  where a later pin changed it (`theater`, `next`, `sayNext`,
  `crates/rigger-servers/src/console/theater.html`). This criterion OWNS that function, its callers,
  the words of the Theater and the rail that turn on it, and that the Plan says today's file cannot
  be read only in the second case. The Plan's columns and its sentence that the workflow was not
  recorded are criterion 6's.
  - A table test of the function holds a run with no mark; one with a mark, over other stages
    passed; one pinned again, before and after that pin; one whose later pin holds none; and a
    second run started with no mark after one that had one. It holds which case the function
    answers too: a later pin with the start's own stages is no change, and a start that recorded no
    workflow with a later pin that did is one.
  - A test at the core's seam holds, for a run whose recorded workflow names its closing stage
    otherwise than the stages passed, that the three views agree on what is a piece.
  - A page test holds the Theater, the rail and the Plan for a recorded workflow while today's file
    cannot be read, which none of them then mentions, and for none on record, with today's file and
    without; and the Theater's sentence after a pin that changed the stages, and none before it.
  - A test over the built dash and the core it serves (`over_the_served_core`) holds, for a run
    whose recorded workflow differs from the project's file as it stands, that the three views draw
    the recorded one. It is the one test that joins the mark the dash writes to the one the core
    restores: a mark lost on the way reads as not recorded and fails it.
- [ ] **6. The table says, for each piece, how every declared gate last ended.** It has the rows,
  columns and cells Design gives, at the slider's position, and says so where the run's own workflow
  was not recorded (`records_a_run`, `unit_of_gate_key`, `gate_key_attempt`, `recorded_dag`). This
  criterion OWNS the table in the view's answer and under the graph, the reading of the two kinds of
  key in `crates/rigger-domain/src/ledger.rs`, and that sentence on the Plan. It lands as one piece,
  because a column with no cell to fill would show the blank this spec forbids.
  - A test at the core's seam holds the whole list of columns with two proposals that add a gate,
    with no workflow on record, and with a settle record and an asked-for gate that no stage and no
    proposal names, neither of which adds one; and the cells for a pass, a flaky pass, a fail, a
    skip, a settle record, a gate an agent asked for, one run again at the same attempt, one from an
    earlier attempt, one failed on the merged tree after it passed, one deferred, one not run on a
    landed piece and one not declared; and a moment before the last verdict.
  - A test beside `unit_of_gate_key` holds the unit, the attempt and the tree read from each kind of
    gate record's key. A page test holds the heading cells and one cell of each form, tick and cross
    with their words.
  - A test over the built dash and the core it serves holds a piece's own verdict and one on the
    merged tree, each in its cell.
- [ ] **7. The documents say what is built.** In `docs/architecture-addendum-mission-control.md` the
  Plan (6.5) and the delivery table describe the graph and the gates table as built and name what is
  not; the Theater (6.1), Next (6.8) and the workflow route say in which workflow a run is drawn.
  This criterion OWNS those passages and the doc comments of `op_view` and `DeclaredStage`, and is
  wording only: the reviewer reads it, and no test does.

## Out

- The instruments and the sentence on when the run will finish (row G11), and tokens per piece (row
  G13).
- A gate shown as running, and the round and the time on a gate (row G22): no record says a gate
  began.
- How often each check ran and failed (row G44).
- For a run from before its workflow was recorded, steps rebuilt from the run's own records: the
  fallback stays today's file.
- A short title for a piece, and the drawing's note "verify-only capstone": nothing records either.
  The box says the id.
- A row for the check-in's gates, and the outcome of the gates at the run's end, which the rail's
  Next tells.
- A longest chain by time: a piece that has not started has none on record.
- Refusing a plan whose needs go round in a circle.
- Any change to what the Briefing shows, or to when the page asks for today's workflow.
- The Approved and Planned switch, outlines and the change drawer of the drawing.

## Notes

- This spec replaces the DAG and GATES TABLE sections of `specs/188-the-plan-view.md` and its table
  of words, and builds those parts of that view. Its instruments and token series stay with rows G11
  and G13. Its text stays as written.
- A departure from the request's words, deliberate: row G20 and the intent say "the workflow the
  run was started with", and after a later pin this spec draws the one in force and says that it
  changed. One rule then reads the run in the Briefing, the Theater, the rail and the Plan.
- Departures from the drawing, each deliberate: the id where it has a title; the Theater's words
  where it has an older set of eight; no box before a plan exists; a heading in plain words, without
  "DAG" or "copper"; the table under the graph, until the instruments fill the right column; words
  beside each tick and cross.
- The box's colours, by tag, with the soft form as its fill:

  | Tag | Colour |
  |---|---|
  | `integrated` | `--good` |
  | `reviewing`, `approved-not-integrated`, `reject-recurrence` | `--review` |
  | `building`, `checking`, `resumed`, `answered` | `--accent` |
  | `escalated` | `--crit` |
  | `waiting` | `--warn` |
  | any other, `not started` among them | the neutral line and surface |

- The drawing's sizes serve: a box of 230 by 64, a column every 330 and a row every 120. The live
  run above is then about 3,200 px wide and three boxes high. An arrow that skips a column runs
  between two rows, behind no box. The graph's and the table's scrolling boxes can be reached by the
  keyboard.
- The tie, on that run: seven pieces are left on its longest chain and two such chains share the
  first six. They end in `c12-path-why` and `c13-units`, so the first is marked. Ids compare as
  text, so `c10` comes before `c2`.
- The chain is found in the same walk as the columns: a piece's chain is the best among the needs
  walked before it, and the piece. Columns are walked over every piece, the chain over those still
  to land, where a need that has landed counts for nothing.
- A gate's key numbers attempts from 0 and `Piece` from 1. `gate_key_attempt` reads no attempt from
  a key on the merged tree, whose tail has the same form. A rerun (`~retry`) or a check made again
  (`~reverify`) is a later run of the same attempt.
- `unit_of_gate_key`, `gate_key_attempt` and the name of the proposal's event type
  (`TYPE_UNIT_PROPOSED`) are not compiled into the core today, and `GateRow` is private to its
  crate. Each is opened, not copied. A verdict at the run's end is never that of a piece named
  `deferred` (`is_verdict_at_the_end`).
- `stages_of` over the one pinning record, then `declared`, is the whole of the mark. It is the
  second mark on the wire that the record does not itself carry in that form, after `decision`.
- `Next` and `Piece` are also parts of the Briefing's answer, which must not change: whether the
  stages were on record stands beside `Next` in the view's answer, and the tag beside the piece in
  the Plan's.
- A piece landed from an earlier run has no gate run in this one. Its cells read "not run", and the
  words that explain "not run" say that it means by this run's record.
- The Briefing already reads the run's recorded workflow, by `stages_of`, and with none on record
  tells no closing stage apart. That stays.
- The stand-in for a browser in `tests/common/console_page.rs` has no `createElementNS` yet. Tests
  that open `#/plan` as a view that does nothing read it again once it draws. The core's size limit
  in `dash.rs` is watched as the core grows.
- `view_of_an_unbuilt_view_model_answers_with_an_error_reply` names `plan`; criterion 1 has it name
  `health`.
- No gate sees layout. The built page is opened in a real browser beside the drawing at the widths
  above and in both themes when the work lands, with the live run's fourteen pieces, an id of 40
  characters and a failed gate, and what differs is mended in the same pull request.
