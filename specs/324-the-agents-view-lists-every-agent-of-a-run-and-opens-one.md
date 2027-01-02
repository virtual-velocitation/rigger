# 324 - The Agents view lists every agent of a run and opens one

## Goal

The Agents view shows only the agents at work now, in a table. A person cannot see which agents
ran on a piece, how each ended, what one was asked, what it found or answered, or what it cost
in tokens. The command palette already offers every agent of the run and leads to a table that
may not hold it.

This spec answers row G29: the list by piece, finished agents among them, and one agent's page
with its prompt, findings, result and tokens. It also mends, at its root, who counts as at work:
an agent stopped for silence and launched again under the same id is at work, and today no reader
counts it. It builds the Agents view of the approved drawing
(`docs/design/mission-control-mock.html`, its Planned side) as far as the record holds it.

## What exists today

- `agents.html` draws one table of the agents at work: piece, role, last reported doing, when,
  sign of life (`crates/rigger-servers/src/console/agents.html:13`, `:37`). It asks
  `/api/console/agents` again while shown (`:63`) and says the slider does not move it (`:9`).
- `AgentsView::of` answers that route from `progress::consolidate`, which takes every request
  with no result (`crates/rigger-servers/src/dash.rs:1534`, `:4722`;
  `crates/rigger-domain/src/progress.rs:706`). It is the clone's current run only and takes no
  parameter.
- The palette lists every recorded spawn of the run and opens `#/agents/<unit>/<role#n>`
  (`crates/rigger-console/src/console/mod.rs:550`, `crates/rigger-servers/src/console.html:1749`).
  `agents.html` ignores that selection.
- A request is recorded whole: `prompt`, `system_prompt`, `unit`, `title`, `max_wall_clock`
  (`crates/rigger-domain/src/spawn.rs:765`, `:771`, `:816`). A launch that continues a session
  is sent other words, which no record holds; `SpawnLaunched.resumed_from` says it continued one
  (`crates/rigger-domain/src/progress.rs:186`, `:387`).
- A result holds `output` or `error`, and from the headless host `meta.usage` with four counts
  and `meta.turns` (`spawn.rs:938`, `crates/rigger-agent-host/src/driver/claude_code.rs:2361`).
  Nothing reads the counts. A session that stays silent past its `max_wall_clock` is stopped and
  answered by a liveness fault, which is not an end (`claude_code.rs:1646`, `spawn.rs:1282`). In a
  run that is not held the host's error is then recorded over the fault
  (`crates/rigger-conductor/src/held.rs:293`), and its launch closes as `ENDED_STOPPED`
  (`progress.rs:308`). A held run keeps the fault, and a later driver launches the same id again
  with no new request.
- A finding or a decision an agent records carries that agent's spawn id in its `spawn` stamp
  (`spawn.rs:306`). Some are recorded with no stamp.
- Spec 174 decided this view over session transcripts that were never recorded, and was never
  built. `docs/design/console-intent.md:145` and `:581` rule out showing a session on the page.
  Spec 323 gives `requests_at_work` and the Briefing's figures line, with no token figure.
- Who is at work is read from results: `consolidate` takes `step_result`'s wave, which counts a
  liveness fault as an answer (`progress.rs:712`, `spawn.rs:1321`). So an agent launched again
  after a silence stop is listed by no view, and `rigger status`, the dash and `rigger watch` read
  no sign of life for it (`src/cli/observe.rs:384`, `src/cli/dashboard.rs:1219`,
  `src/cli/mod.rs:4491`). The host writes a launch record before a session starts and closes it
  when the session ends (`claude_code.rs:406`, `:1654`); an open launch of a dead process is
  closed at the next start of `rigger run` (`src/cli/run.rs:1196`). The page is sent no launch
  record, and the core holds no progress record (`crates/rigger-console-wasm/src/lib.rs:157`).

## Constraints

- The view is the present of the clone's current run, whatever the slider shows, and says so.
- One function says which requests of a run are open, and every reader of who is at work takes its
  answer: `rigger status`, the dash, `rigger watch`, the Agents view, the rail's Next, the
  Briefing and spec 322's matters. No reader holds a copy of the rule. What the conductor and the
  driver decide by does not change.
- One function says what state a request is in. The list and the page both show its answer.
- One function gives a spawn's token figure. Every token sum the console shows is a sum of it.
- The page shows what is on the record and nothing of a session. Where the record holds
  nothing, the page says that nothing was recorded, never a zero and never a blank.
- Every word of a record reaches the page as text: a prompt or an output is never read as
  markup.
- A test holds what is shown by its facts: which agents, in which order, in which state, which
  figures. No test asserts a sentence (`.rigger/instructions/tests-prove-behaviour.md`).
- Hyphens, not em dashes. Every gate green.

## Done when

Landing order: 1 to 7. Every criterion needs specs 322 and 323 on main.

- [ ] An agent launched again after a silence stop is listed as at work (`open_requests`,
  `consolidate`). This criterion OWNS the function `open_requests` in
  `crates/rigger-domain/src/progress.rs`, its use by `consolidate`, and its use by each reader of
  marker ages in `src/cli/observe.rs`, `src/cli/dashboard.rs` and `src/cli/mod.rs`. What spec
  322's matters, the Briefing and the rail count is the next two criteria's.
  - `open_requests` takes a run's records and its launch records and answers every request with no
    result, and every request launched again, as the Notes define it.
  - `consolidate` answers of that set what it answers of its own today, and drops nothing it
    answers today. Each reader of marker ages reads them for that set.
  - `step_result`, `ended_by` and `unended_spawns` do not change.
  - A test at the seam of `open_requests` holds which requests it answers for: a run held and then
    released, with the fault, the launch closed as stopped, the release and a new open launch,
    which is open; the same run before the new launch, which is not; a fault whose own launch was
    never closed, which is not; a launch recorded in the same second as the fault, which is not; a
    fault and then a good result, which is not; a request with no result and no launch record,
    which is open. A test at the seam of `consolidate` holds the launched-again agent's last
    report and its sign of life, and a test of `rigger status` holds its line and its age.
- [ ] Spec 322's matters and the Briefing count an agent launched again (`requests_at_work`,
  `matters`, `brief`). This criterion OWNS the launch records `requests_at_work` takes, and the
  passing of them by `matters` in `crates/rigger-agent-host`, by its callers, and by the brief's route
  in `crates/rigger-servers/src/dash.rs`. The rail is the next criterion's.
  - `requests_at_work` answers what `open_requests` answers, less the three kinds spec 322 names,
    and answers none in a run stopped on a spec defect.
  - `brief` also takes its run's launch records. Its route reads them for the clone's current run
    and passes none for any other run or for a saved copy, so spec 323's "that run's records
    alone" changes by that much.
  - A test at the seam of `requests_at_work` holds the run of criterion 1's test, a replaced
    request that `open_requests` answers and this does not, and a run stopped on a spec defect. A
    test at the seam of `matters` holds that nothing moving does not stand while the new launch is
    open and stands once it closes. A test at the brief's seam holds the count of requests at work
    for the same run, and for an opened earlier run, which is given no launch.
- [ ] The rail's Next counts an agent launched again (`next`, `ConsoleSnapshotView`). This
  criterion OWNS the launch records in the console's snapshot and stream in `dash.rs`, their
  listener in `console.html`, and the core's holding of them in `crates/rigger-console-wasm/src/lib.rs`.
  - The page is sent, of each launch record of the current run, its spawn, its number, whether it
    closes a launch, and when it was recorded, and nothing else of it.
  - `next` takes the launch records with what it takes today. At the position of the newest run
    record the page holds, whether live or stepped to, every launch record it holds counts. At an
    earlier position a launch record counts when it was recorded no later than the last run record
    at or before that position.
  - `brief` passes its launch records to `next`, so the Briefing's What happens next holds the
    entry the rail holds.
  - A launch record that arrives alone redraws the rail's Next and asks the current run's brief
    again.
  - A page test holds the rail's Next for the run of criterion 1's test: at the fault, with the
    new launch open, stepped back to the fault, and after a launch record arrives alone, opening
    and then closing; and that no folder of the machine is in what the page was sent. A test at
    the brief's seam holds the launched-again agent's entry in What happens next.
- [ ] A spawn's tokens have one figure, and the Briefing's figures line shows the run's
  (`tokens_of`, `project`, `brief`). This criterion OWNS the function `tokens_of` in
  `crates/rigger-domain/src/spawn.rs`, the run's sum in `metrics::project`, and the token figure
  of the figures line in `crates/rigger-console/src/console/brief.rs` and
  `crates/rigger-servers/src/console/brief.html`. It lands as one piece, because the figure has no
  reader until that line draws it. The Agents view is the next criteria's.
  - `tokens_of` takes a result and answers the sum of its four usage counts, or nothing where
    the result holds no `usage`.
  - `project` answers, over the latest result of each spawn of the run: the sum of those
    figures, how many results gave one, and how many results there are.
  - The figures line shows the sum. Where some results gave no figure it says the sum is at
    least that, and from how many of the agents that ended. Where none did, it says no tokens were
    recorded.
  - A test at the seam of `project` holds the three figures for a run with two results that
    report usage, one that reports none, one request with no result, and one spawn answered
    twice, whose earlier result is not counted. A test at the brief's seam holds the figure for
    that run, for a run where every result reports, and for a run where none does.
- [ ] The Agents view lists every agent of the run by piece (`AgentsView`, `state_of`). This
  criterion OWNS the module `crates/rigger-console/src/console/agents.rs` with its function
  `state_of`, the answer
  of `/api/console/agents`, and the list in `agents.html`, which takes the place of its table.
  It lands as one piece, because the page draws every row the route answers. One agent's page
  is the next criteria's.
  - `state_of` answers one of five states for a request, as the Notes give them.
  - The route answers every request of the current run: its id, piece, role, state, when it was
    requested and, for one at work, what `consolidate` answers of it today.
  - The list groups agents under their piece. Groups stand in the order of their newest
    request, newest first, and so do the agents in a group; of two requested at one time, the
    later record stands first. A heading names the piece and, where
    its requests carry one, its criterion. A row shows the agent's state, its role, its id, and
    either the state in a word or, for one at work, how long ago it last reported. A row of an
    agent at work also carries what it last reported doing, on one line, cut to fit.
  - A request or a result that cannot be read is answered as the route answers it today.
  - A row is a link to that agent's address. The selected agent's row is marked. With no agent
    in the address, the newest agent at work is selected, else the newest; it is chosen when the
    view opens and stays until a person picks another.
  - With no request in the run the view says no agent was started.
  - A test at the route's seam holds, for a run with two pieces and the plan: each agent's
    state, one of each of the five, and the order; an agent stopped for silence by the fault
    alone, and by the fault with the host's error over it and its launch closed; an agent launched
    again, which is working; a fault whose own launch was never closed, which is silent; a first
    turn its meeting ended, with no fault and its launch closed as stopped, which is failed; a
    fault and then a good result, which is done; and
    a request with no result in a run stopped on a spec defect, which is not working. A page test
    holds the groups, their order,
    the rows and their states, the last report on a working row and on no other, the marked
    row for an address that names an agent and for one that names none, the selection staying when
    a newer agent appears, the empty run, and the list still the present after stepping back.
- [ ] The dash answers one agent's page (`AgentPage`, `about_agent`). This criterion OWNS the
  function `about_agent` in `crates/rigger-console/src/console/agents.rs`, the route
  `/api/console/agent` in `crates/rigger-servers/src/dash.rs` and its place among the routes the
  dash counts as polled. Drawing it is the next criterion's.
  - The route takes the agent's id as `?id=`, of the current run. An id no request of the run
    has is answered 404, saying that no request of the run has that id.
  - The answer holds, each as the Notes say: the request, its state, its launches, what it last
    reported while at work, the findings and the decisions it recorded, its result, its token
    figure and its turns.
  - A test at the route's seam holds each part for: an agent done, with two findings, one
    decision, an output and usage; an agent at work, with no result and its last report; an
    agent that failed; an agent stopped for silence; an agent whose launch continued a session;
    a finding with no stamp, which is on no agent's page; a telling, an account, a question and a
    message that carry the agent's stamp, none of them listed as a decision; a later turn whose
    decision carries the stamp of the agent its session was launched as; an id with `/` and `#` in
    it; and an
    id the run does not have.
- [ ] The Agents view opens one agent (`openAgent`). This criterion OWNS the page pane in
  `agents.html` and the harness's answer for the new route in `tests/common/console_page.rs`.
  - Beside the list, the pane shows the selected agent, top to bottom: a header; what it was
    asked; while at work, what it last reported; its findings and decisions; its result.
  - The header holds the id, the role, the state with how long it ran or how long ago it last
    reported, and the token figure where one is recorded.
  - What it was asked holds when it was requested, the piece's criterion where the request
    carries one, the task whole and open, and the instructions whole and closed. Where a launch
    continued a session, it says that what was sent then is not on record.
  - A finding shows when it was recorded, its id, its file as written and its words. A decision
    shows when, its id and its words. They stand in record order, before the result.
  - The result shows the output whole, or the error, then the token figure and the turns. An
    agent stopped for silence shows why the host stopped it. An agent at work shows no result.
  - The pane is asked when an agent is selected, with each answer of the list while that agent is
    at work, and once more when the list shows its state changed. Asking again leaves open what a
    person opened. A read of the pane that is refused or lost says why it could not be read and
    keeps the list, and the next good answer takes its place. An id the run does not have shows
    that no such agent is in this run, and the list
    stays.
  - A page test holds, for the agents of criterion 6's test: each block's entries and order; a
    prompt that holds markup, shown as text; the blocks an agent at work leaves out; nothing
    recorded said in place of an empty output and of a result with no usage; the unknown id;
    the pane asked again while its agent is at work; the result, the state and the tokens shown
    when it ends, and no ask after that; the instructions still open after a second answer; and a
    refused and a lost read.

## Notes

The five states, the first that fits:

| State | The request | Decided by |
|---|---|---|
| working | is at work | `requests_at_work` |
| silent | was stopped for silence: its latest result is a liveness fault, or an error recorded over a liveness fault of that id whose latest launch closed as `ENDED_STOPPED` | `SpawnResult::is_liveness_fault`; the launch's `ended` |
| failed | its latest result is any other error | `SpawnResult::is_error` |
| done | has any other result | `spawn::result_of` |
| no result | none of these | |

A request `requests_at_work` leaves out reads by the rows below.

A request is launched again when its latest result is a liveness fault and its latest launch is
open and was recorded after that fault, by the two records' times, a tie in whole seconds not
being after. A host that writes no launch record launches nothing again: its request is open while
it has no result, as today.

What the page holds, and the one source of each:

| Part | What it holds | Source |
|---|---|---|
| request | id, piece, role, criterion, task, instructions, when requested | `SpawnRequest`: `id`, `unit`, `spawn_role`, `title`, `prompt`, `system_prompt`; its record's time |
| state | one of the five | `state_of` |
| how long it ran | the request's time to its latest result's | the two records' times |
| launches | whether any continued a session | `progress::launch_records_of`, `resumed_from` |
| last report | what it last reported doing, when, its sign of life outside holds | `AgentsView::of`, as today |
| findings | per `ReviewFinding` stamped with this id: time, id, `file`, `summary` | the record and its `spawn` stamp |
| decisions | per decision stamped with this id, a decision being what spec 323's Notes count as one: time, id, `summary` | the function the brief tells a decision by; the `spawn` stamp |
| result | `output` or `error`; for a liveness fault, its reason | the latest `SpawnResult` of the id |
| tokens, turns | the figure; `meta.turns` | `tokens_of`; the result |

- The drawing's stale dot is the silent state. The product times a silent session by the
  request's own `max_wall_clock`, and a session past it is stopped and answered by a liveness
  fault. An agent at work shows its sign-of-life age as today and has no second threshold;
  where no driver is there, spec 322's matter says there is no sign of life.
- The drawing's row has no line for what an agent is doing. It is kept from today's table,
  from the function the page and `rigger status` print it by, so that nothing read at a glance
  today is lost. Ruled.
- An agent is named by its role and its id, as the request records them. The id is shown
  whole, since a meeting's turns and a retry share a role and an attempt.
- A piece is the request's `unit`: the plan, its critique and the closing stage have groups
  like any other. A spec meeting's seats are not in a run's records and are not listed.
- A request recorded again under one id is one agent: its latest request and its latest result
  are shown.
- The token figure is the result's own: a kept-open session records one result per turn, each
  under its own id with its own counts. A count written as zero is a zero; only a result with
  no `usage` has no figure.
- A finding's `file` may be written with a line after a colon. It is shown as written. No
  line is made up.

- `open_requests` adds to today's set and takes nothing from it: `consolidate` still answers a
  replaced request, as spec 322 leaves it, and `rigger status` still lists it. Only
  `requests_at_work` leaves out the three kinds.
- A launch left open by a process that died reads as at work until the next start of `rigger run`
  closes it, as a request with no result does today. Spec 322's matter says there is no sign of
  life.
- The run's records and the launch records are in two stores that number their records apart, so
  they are set in order by recorded time. Where the run's record is on a server, the two times
  come from two clocks.
- With `requests_at_work` answering none in a run stopped on a spec defect, spec 322's
  no-sign-of-life matter does not stand in such a run; its own matter says the run is stopped.
- A later turn of a kept-open session records under the id its session was launched as. A record
  shows on the page of the id it carries. For a turn with no launch of its own (`spawn::turn_of`,
  `launch_records_of`), an empty findings, decisions or last-report block says that its session's
  records are on the agent the session was launched as, not that none were recorded. Such a turn
  stopped for silence reads failed, with the host's stop message, and the first turn keeps its own
  result.
- A host that writes no launch record has no launch to read: a fault reads silent and an error
  failed.
- The address is `#/agents/<unit>/<role#n>`, as the palette writes it. The page sends the id
  to the route percent-encoded.
- `about_agent` and `state_of` are in the console crate beside the brief, so both tell a decision
  by one function. They take the run's records and its progress records. The route adds the ages,
  which need the clock and the driver's hold intervals, as `AgentsView::of` does today.
- This spec replaces spec 174, and the table of spec 302, whose list of agents at work becomes
  the rows in the working state. One line in each says so at landing.

## Out

- An agent's session: its turns, tool calls, terminal blocks and a Follow live control
  (`console-intent.md:581`). Ruled.
- Progress lines as entries of the page, and a link to the piece's diff (row G30). The page
  shows the last report only.
- What an agent was given before it started and what it looked up (row G29b).
- A display name for a persona. Ruled.
- Stepping the list through the run with the slider (row G39).
- Money. `cost_usd` is the session's running total, so a sum over a session's turns counts it
  more than once (rows G11 and G13).
- The token figures of the rail and the header (rows G8 and G9), which sum `tokens_of`.
- The Agents view of an opened earlier run, and in a saved copy. It is the current run's.
- A Theater card that opens an agent: main's theater draws pieces (row G29c).
- Saying where a record was cut, masked or struck (`console-intent.md:361`, row G29d).
- An agent's questions, claims, messages and accounts, which other views hold.
- A finding or a decision recorded with no `spawn` stamp: it is on no agent's page, and the
  Briefing and the piece's own views hold it.
- Addresses for an agent beyond the one the palette writes (row G46).
