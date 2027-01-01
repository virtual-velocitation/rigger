# Spec 323: the Briefing says where a run stands on one page, and the rail says what is next

## Goal

A person who was away wants one page that says where a run stands: what landed, what was
rejected and why, what was decided, what happens next, and how to hand the work over. Spec 189
described that page and none of it was built. The Briefing today holds two lists and, for an
opened run, its heading, account, story and feed (specs 212, 213, 301). It says nowhere why a
review rejected or what comes next, and it says "no closing account was written" of every run,
written or not. This spec builds the brief as the planned side of the approved console drawing
shows it, and the rail's Next list from the same function (rows G36 and G7 of the plan).

## What exists today

- The Briefing is the eighth view, under the digit `7` (`crates/rigger-dash/src/console.html:233`).
  With no run in the address it draws the owed list and the runs list; with `#/brief/<run id>` it
  draws `#openHeading`, `#openAccount`, `#openStory` and `#openFeed`
  (`crates/rigger-dash/src/console/brief.html:43-62`).
- An opened run is answered by four routes (`crates/rigger-dash/src/dash.rs:132-135`), each an
  arm `about_run(&target, run_provider, <view>::of)` (`:5753-5764`). `run_provider` hands back
  an `OpenedRun`: every record of that run, a `DecisionMade` included. A saved run carries the
  same answers (`dash.rs:4102`).
- `drawAccount` prints "no closing account was written" without reading one (`brief.html:389`).
  `accounts::closing` and `accounts::pieces` answer a run's closing account and each piece's
  account from its records alone (`crates/rigger-domain/src/run/accounts.rs:442`, `:362`).
  `ACCOUNT_TYPES` (`run/opened/account.rs:23`) leaves `DecisionMade` out, so the page does not
  ask again when an account is recorded.
- `blocker::from_state` answers where each unfinished piece that has started is, from a
  `RunState` and the open questions alone, with no clock (`crates/rigger-domain/src/blocker.rs:261`,
  `:198`). `console::fold` puts `blocker::lines` in `ConsoleState.blockers`
  (`crates/rigger-console/src/console/mod.rs:253`, `:325`), the wasm core sends it to the page
  (`crates/console-core/src/lib.rs:240`), and `keepNeeds` ignores it (`console.html:600`). No
  function says what comes next for a piece not started, a piece that waits on another, the
  stage that runs at the end, or the gates of the run's end (`RunState::gates_to_pass`,
  `ledger.rs:1268`; `RunState.needs`, `:301`).
- A failed attempt is a `UnitFailed` with `cause`, `attempt`, `gate_evidence`, `review_reason`
  and `required`. `RunState` keeps a piece's latest failure only. A review's reject carries in
  `required` what the builder must change, each item's `finding` in the judge's own words.
- The rail holds one block, "Needs you now" (`console.html:247`). Spec 175 decided the rail's
  Next list line by line, over a theater of lanes and cards that is not on main, and spec 189
  has the brief print the same lines. Neither was built.
- `theater` folds a run's pieces into its declared stages, stages in the order of their needs
  and pieces by id, each piece with its state in words and its attempt from 1
  (`crates/rigger-console/src/console/theater.rs:53`, `:62-75`, `:83-101`). The page calls it
  through the wasm core at the slider's moment with the stages of `/api/console/workflow`
  (`crates/console-core/src/lib.rs:445`, `theater.html:52`). It reads no spawn and no need.
- `progress::consolidate` takes as at work every request with no result
  (`crates/rigger-domain/src/progress.rs:706`). Spec 322 says which of those are not at work.
- `metrics::project` counts a run's spawn requests (`crates/rigger-domain/src/metrics.rs:734`),
  `RunState::unit_tally` its pieces landed of planned (`ledger.rs:1241`), and
  `contextgraph::superseded` reads what a decision replaces (`contextgraph.rs:737`).
- Spec 322 gives the page a `matters` frame for the clone's current run; its "ready to merge"
  matter carries the hand-over commands and the caution.

## Constraints

- The brief of a run is answered from that run's records alone: no clock, no git, no liveness
  marker, no second read of the log. The hand-over is the one exception: the page draws it,
  for the clone's current run only, from what the dash answers of that run already, the
  `release_ready` of `/api/state` and the `matters` frame.
- No figure has a second source. Each is the value the function named in the Notes gives, the
  one another view or `rigger status` already prints.
- One function answers what is next, called for the rail and for the brief. One function
  answers which requests of a run are at work, the rule of spec 322, called by what is next,
  by the brief and by spec 322's `matters`.
- The brief adds no cache and no held read on account of the log's length (spec 243 mends the
  reads below it).
- A test holds what is shown by its facts: which pieces, which figures, in which order. No test
  asserts a sentence (`.rigger/instructions/tests-prove-behaviour.md`). A test's log holds its
  records in the order the conductor writes them: the start, the plan, then the pieces.
- The two lists and an opened run's heading, account, story and feed stay as they are, but for
  the closing-account line.
- Hyphens, not em dashes. Every gate green.

## Done when

Landing order: 1, 2, 3, 4. Every criterion needs spec 322 on main.

- [ ] One function says what is next in a run, and the rail shows it (`next`, `requests_at_work`,
  `theater`). This criterion OWNS the module `crates/rigger-console/src/console/next.rs`, the
  function `requests_at_work` in `crates/rigger-domain/src/progress.rs` with its call from
  `matters`,
  the wasm core's call that answers `next`, the one fold `theater`, `next` and `brief` share,
  and the rail's "Next" block in `crates/rigger-dash/src/console.html`. The brief is the next
  criteria's.
  - `requests_at_work` takes a run's records and answers its requests at work: those
    `progress::consolidate` takes, less the three spec 322 names. Where `matters` holds that
    rule, it calls `requests_at_work` and holds it no longer.
  - `next` takes what `theater` takes and answers the run's state, the entries the Notes
    table gives, one at most per unit in the theater's order, then one at most for the run,
    and which entry is the one at hand.
  - One fold serves `theater`, `next` and `brief`, and takes records already cut to one run.
    The theater's and the rail's are cut as today, from the run's last start; a run's brief
    passes every record of its run.
  - The rail shows a "Next" block under "Needs you now": one numbered line per entry in that
    order, the one at hand marked, at the slider's moment, with the stages the theater's view
    is given. The run's state stands above them where one holds, and with no entry the
    block shows what the Notes give for that.
  - A test at the seam of `next` gives a run per row of the Notes table and holds each
    entry's kind, piece and facts, the order over two stages, and the entry at hand: the plan
    being made with the plan's pieces recorded; the judge at work; a builder at work; each of
    the three requests `requests_at_work` leaves out; checks running; a failed piece with no request
    since; a piece that waits on two unlanded pieces; a piece ready to build; a piece approved
    and not merged, and one resumed, rebuilt and then approved, which reads the same; two
    requests at work on one piece; a re-plan after the critique's reject;
    the closing stage before any piece is planned, with one of three landed, and with all
    landed, when it is ready to build and at hand; an escalated piece, a piece held for a
    question, a piece paused for a person's review and a piece over with its work unmerged,
    each with no entry; a piece paused and then let go, with a builder at work and its
    entry; a failed piece that carries the unmerged mark and still goes back; a
    gate failed at the run's end; gates still to pass; a held run, whose state stands with its
    entries; a run stopped on a spec defect, with no entry; a run with no entry and no state. A
    page test holds the rail's lines, their order and the marked one for one such run, and the
    list as it stood after stepping back.
- [ ] The dash answers a run's brief (`brief`, `about_run`). This criterion OWNS the module
  `crates/rigger-console/src/console/brief.rs`, the route `/api/console/run/brief` in
  `crates/rigger-dash/src/dash.rs` and its entry in a saved run's answers. Drawing it is the
  next criterion's.
  - `brief` takes a run's records, the retry bound and its stages, and answers, each as the
    Notes say, with no type of `run::opened` in its signature: the run's name, figures and
    state; each piece's state; the closing account and
    each piece's account; what landed; every failed attempt; the decisions taken; and what is
    next, from `next`.
  - The route follows the four beside it: the run by `?id=`, an id no run has and a record
    that cannot be read answered as those routes answer them, and the archive's state said as
    they say it. The stages are those of the run's own recorded workflow. The route adds what
    one run's records cannot say: that it is no clone's current run.
  - A test at the route's seam holds, for a run with a landed piece, a piece rejected twice in
    review and then landed, a piece rejected and then failed on a gate, whose second line holds
    no review finding, a reject with no required change, a
    decision that a later one of the run replaced, an account per piece and a closing account:
    each part's entries, their order and their facts. It holds a run with no account, with no
    failure and with no decision, each told apart from a part that could not be read; a run
    whose workflow was not recorded; an unfinished run with a request left open that is its
    clone's latest, one
    with a later run in its clone and one whose clone is gone, the last two saying they are
    no clone's current run, with no entry and no request at work, and a done run with a later
    one, which says done and no more; a run whose plan's critique is escalated, whose summary
    says so; a run started twice, whose brief holds the pieces of both
    stretches; a run whose archive may hold more; a held stretch left out of the elapsed time;
    and a landing record written later, which moves neither the headline's moment nor the
    elapsed time.
- [ ] The Briefing draws the brief (`drawAccount`). This criterion OWNS the brief's blocks in
  `crates/rigger-dash/src/console/brief.html` and the passage of
  `docs/architecture-addendum-mission-control.md` that says what the tab draws, which is read
  in review. The hand-over block is the next criterion's.
  - On an opened run the brief stands above the account, in this order: headline, figures
    line, summary, Landed, Rejects and why, Decisions taken, What happens next, and the footer.
    A part with nothing to show is left out, but What happens next always stands, with the
    run's state where one holds, as the Notes give it.
  - On `#/brief` the brief of the clone's current run stands above the two lists, and where
    the clone has no run the page says so there. A saved copy of the project's understanding
    shows no brief there and says nothing in its place.
  - The summary is one clause per piece from its state, then how many requests are at work.
    Under it stand the closing account, or that none was written, and each piece's account in
    its own words. `drawAccount` no longer says of itself that no closing account was written.
  - A reject line names the piece, the attempt and the reason; a decision line names its id,
    who recorded it and its words whole, and a replaced one says which decision replaced it.
  - The brief is asked again when any record of its run arrives. A part the dash cannot answer
    says so in its place and the rest of the page goes on. Where the archive may hold more of
    the run, the page says so and shows no piece, spawn count or elapsed time as fact.
  - A page test holds, for the run of criterion 2's test, each block's entries and order, the
    blocks left out of a run with nothing to show in them, what the last block says of a done
    run and of a held one, the current run's brief on `#/brief`, and a brief asked again after
    an account is recorded.
- [ ] The brief says how to hand the work over (`release_ready`, `matters`). This criterion
  OWNS the "Release" block in `brief.html` and the lines of `ReleaseReady::lines` beside
  `release_ready` in the answer of `/api/state`. For the clone's current run the block stands
  after What happens next and shows one stage, each from its own source. Where the `matters`
  frame of spec 322 holds a "ready to merge" matter, it shows that matter's commands and its
  caution. Else, where `/api/state` answers a `release_ready`, it shows the lines
  `rigger status` prints of it, drawn as they are; the page asks for them when it asks the
  current run's brief. Where either stands, the headline says the run is ready to hand over.
  With neither, on any other run and in a saved copy, no such block stands. A page test holds
  the block's lines for an answer with a `release_ready` and no matter, the matter's commands
  in their place for a frame with the matter, and the block's absence with neither, for
  another run and for a saved copy.

## Notes

What each mark of the brief is, and the one source of each:

| Mark | What it holds | Source |
|---|---|---|
| headline | the spec's name and the moment of the run's newest record, in the reader's zone | `spec_stem`; the newest record's time |
| figures line | short run id; elapsed time; spawns admitted; pieces landed of planned | `ledger::short_run_id`; start to newest record less held time; `metrics::project`; the pieces below |
| summary clause | per piece, its state and its attempt | the theater's `Piece` |
| requests at work | how many | `requests_at_work` |
| accounts | the closing account with who checked it, each piece's account with what it left undone | `accounts::closing`, `accounts::pieces` |
| Landed | per landed piece: its id, its criterion, its commit, when it landed, how many rejects came before | `UnitIntegrated`; the piece's `UnitFailed` records of cause `reject` |
| Rejects and why | per `UnitFailed` of the run, in record order: piece, attempt, cause, and the reason | chosen by the cause: for `reject`, each `required` item's `finding`, and with none `review_reason`; for a git refusal, `refusal`; for a gate, its name; else the cause alone |
| Decisions taken | per decision of the run, in record order: id, who recorded it, its words whole, what replaced it | `DecisionMade`; `recorder_of`; `supersedes` walked over the run's own decisions |
| What happens next | the run's state where one holds, and the entries | `next` |
| footer | that the page is made from the run's records | fixed words |

The entries `next` answers. A unit is a piece or a stage's own unit. A unit that is escalated,
held for a question, paused for a person's review (in `RunState.manual_review` with no
`SpawnRequested` after its latest `ManualReview`, as spec 175 has it) or over with its work
unmerged (`accounts::is_done_unmerged`, made public) has no entry. Of every other unit
that has not landed, in the theater's order, the first row that fits:

| The unit | Kind | Facts |
|---|---|---|
| has a request at work whose step is the judge's (`spawn::review_step_of`) | the judge rules | unit, attempt |
| has any other request at work | at work | the latest request's role, unit, attempt |
| its checks are running (`Kind::Checking`) | none | |
| failed, or was resumed, with no request since its latest `UnitFailed` | goes back to build | unit, the attempt to come |
| is the closing stage's, not started, while a piece has not landed | runs once every piece lands | landed of planned, or that no piece is planned yet |
| is not started and needs a unit that has not landed, a stage's among them | waits | unit, the unlanded units it needs |
| is approved and not merged: its status is `Reviewed`, whatever `blocker` calls it, a resumed unit and one that went on with an answer among them | merge is next | unit, attempt |
| is not started, or is being built with no request yet | ready to build | unit |
| anything else | none | |

Then one entry for the run, the first that holds: a gate failed at the run's end
(`RunState::deferred_gate_failed`), with the gates' names from their records; else gates still
to pass once every piece landed (`RunState::gates_to_pass`), with their names. The entry at
hand is the first of the two kinds with a request at work, else the first that neither waits
nor runs once every piece lands, else none. A request at work under a stage that has landed,
as a re-plan is the planner's, gives that stage its entry, and while it stands the plan's
critique has no entry of going back.

- This table is spec 175's NEXT, decided, in the terms main has. 175's theater of lanes and
  cards is not on main, so its running step is a request at work, its round is the attempt, and
  its lines for a run ready to release and for a manual review are left out: the first is
  spec 322's matter, the second has a row of its own.
- A piece is one the theater places in the stage that fans out. The plan, its critique and
  the closing stage are stages: they have entries in `next` and no clause, Landed line or
  count. "Landed of planned" counts pieces, as the drawing does, and the figures line says
  pieces; the heading of an opened run counts every unit, the stages among them, and stays.
- While a unit of `RunState.planning` has not landed, the summary says where that unit stands,
  in the theater's words for it, escalated or held among them, and names no piece, no piece
  has an entry, the figures line gives no landed of planned, and
  the closing stage's entry says no piece is planned yet. The plan's and the critique's own
  entries come from the table like any other's.
- The closing stage is the declared stage that needs the stage that fans out. Stages come to
  `next` and `brief` as they come to `theater`: for the rail, from the page; for a run's
  brief, from the run's recorded workflow, its latest. A run whose workflow was not recorded
  takes as pieces, in id order, every unit not in `RunState.planning`, has no closing stage,
  and says so.
- An attempt is numbered as the theater numbers it, from 1. A reject line prints its record's
  `attempt` plus 1, and a record from before that field its `attempts`.
- The brief folds every record of its run, as the account does, a run started more than once
  included. It reads a claim on a question asked before the run with `questions::asked_before`,
  as the story does. So the rail and the brief hold the same entries, but for a question
  answered outside the run before its piece went on, and for a run started twice, whose rail
  goes by its last start.
- The headline's moment and the elapsed time go by the run's newest record other than
  rigger's landing record, which may be written days later. Elapsed time is the run's start to
  that record, less the time under its holds: each released hold by the `held_for_s` its
  `RunReleased` records, an open hold up to that record.
- Requests at work are counted by the record. A run whose driver died still counts them; spec
  322's matter says there is no sign of life.
- The run's state, which `next` answers beside its entries: done; held, and by whom; stopped
  on a spec defect. The brief's route adds, for a run that is not done and not its clone's
  latest (`OpenedRun.latest`), that it is no clone's current run, so nothing moves it: a later
  run took its place or its clone is gone. A done run says done and no more. A state is said
  whenever it holds, by the rail and by the brief. A held run's entries follow it. A run
  stopped on a spec defect, or no clone's current run, shows no entry and counts no request
  at work. With no entry and no state, the block shows where each unlanded
  unit is, as `blocker::lines` gives it.
- A decision here is a `DecisionMade` of the run that no other reader claims: not an account
  (`is_an_account`), a message, a question, an answer or a claim, an obligation, a telling, a
  listening or a landing record. A decision a later run replaced reads as standing: that
  run's records are not in the opened run.
- The words are the product's own: a piece's tries are "attempt", as the theater says, where
  the drawing says "round"; an agent is named by its role, as the Agents view names it.
- "Spawns admitted" is every spawn request `metrics::project` counts for the run.
- The rail's Next is of the clone's current run at the slider's moment; the brief's is of the
  run it describes at its newest record.

## Out

- The token figure of the figures line. No reader sums tokens today; rows G8 and G9 add it to
  this line when they land. Ruled.
- The moment on the slider: the brief of an opened run is of its newest record (row G39).
- Which of the intent's two kinds a decision is (a ruling about the system, or a run's working
  note). The drawing's Decisions taken marks no kind, and no record says one; it needs the
  writer to say it (row G36b).
- Roughly when a run will finish. The drawing shows it on Plan and Fleet, not here.
- The hand-over of a run that is not the clone's current one. Ruled.
- The rail's Run block and its latest decision (row G8).
- A title for a piece beyond its criterion, a title for a stage's outcome, and a spec's number
  apart from its file's name.
- A persona's display name. An agent is named by its role.
- A link from a reject line to the piece's meeting (spec 239 leaves it out too).
- Buttons that act, and anything a saved copy could run.
- What specs 212, 213 and 301 built, but for the closing-account line.
- Specs 175's and 189's own helpers. This spec replaces 175's Next and 189's two criteria; one
  line in each says so at landing.
