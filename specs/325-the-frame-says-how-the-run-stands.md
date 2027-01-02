# 325 - The frame says how the run stands, beside every view

## Goal

A person on any view of the console cannot see how big the run is, whether any of its agents is
reported without a sign of life, when it last moved, what it has spent, or whether the page and the record are still being
read. Those facts are on other views or nowhere, and the two dots at the right end of the tab row
are fixed grey marks that nothing drives.

This spec answers rows G8 and G9. The rail gains a Run card: spec, base, agents asked for, agents at
work, decisions, findings and the latest decision. The tab row's right end gains a strip of signals:
heartbeats, frontier, churn, dash, store and the tokens spent. The approved drawing
(`docs/design/mission-control-mock.html`, its Planned side) says what a person sees;
`docs/design/console-intent.md` decides where the two differ.

## What exists today

Line numbers are of main at `dfa54d552`.

- The rail holds Needs you now, Stopped or waiting, and Next
  (`crates/rigger-servers/src/console.html:259-268`). The strip is two `sig stale` marks, `dash` and
  `store` (`:246-249`), which no script touches.
- The core answers `next` for the run at the slider's position, telling no run, not started and
  started apart (`crates/rigger-console-wasm/src/lib.rs:505-575`). It has no view of the run's figures.
- The Briefing prints agents asked for, agents at work and tokens from
  `Metrics::spawns_requested`, `requests_at_work` and `Metrics.tokens`. That no agent is at work in
  a done run is written inside `brief` (`crates/rigger-console/src/console/brief.rs:196-199`).
- `current_run_base` reads the base from the start record's `META_BASE` stamp
  (`crates/rigger-domain/src/run.rs:388`). The page's event wire leaves that stamp out
  (`console_event_wire`, `crates/rigger-servers/src/dash.rs:4159`). The snapshot's `base` falls back
  to the server's own (`dash.rs:4324`).
- `is_a_decision` tells a decision from the messages, receipts and accounts recorded as the same
  event type (`brief.rs:381`). The core does not compile it. Of 22 `DecisionMade` records
  measured in one live run, 10 were decisions and the newest record was an account.
- The record types that are signs a run moved are a private list in
  `crates/rigger-domain/src/matters.rs:41`, a module the core does not compile. The stream sends
  spec 322's matters to the page (`dash.rs:6491`).
- `blocker::awaits_finding_audit` is the rule of the rail's reject-recurrence entry
  (`crates/rigger-domain/src/blocker.rs:53`).
- `GET /liveness` answers whether the store can be read, with the reason where it cannot
  (`dash.rs:4666`). The page never asks it. The stream sends a `heartbeat` frame every 15 s
  (`dash.rs:6505`), which the page ignores, and drops a failed read of the store in silence
  (`dash.rs:6449`), so an open stream does not say that the store is read.

## Design

**The Run card** is the rail's last section, under the heading Run. Its rows, in this order:

| Row | What it says |
|---|---|
| spec | the spec's number where its file name begins with one, else its short form by `ledger::spec_stem`; its whole path under the pointer |
| base | the base on the run's start record |
| agents asked for | `Metrics::spawns_requested` |
| agents at work | how many `requests_at_work` answers, none in a done run |
| decisions | how many decisions the run took, whoever made them |
| findings | how many `ReviewFinding` records the run holds |
| Latest decision `<id>` · `<clock time>` | the newest of those decisions; no line where there is none |

- "agents asked for" and "agents at work" are the Briefing's words for the same two figures. The
  drawing says "admitted spawns" and "agents working"; the departure is deliberate.
- A base that was not recorded reads "not recorded", never the server's own base. A spec not
  recorded reads as the header says it.

**The strip**, in this order:

| Chip | Text | Colour |
|---|---|---|
| heartbeats | `heartbeats <N> of <M>` | red exactly while a "No sign of life" matter stands, else grey while the run is held, else green |
| frontier | `frontier <age> ago` | amber exactly while a "Nothing moving" matter stands, else grey on a done run, else green |
| churn | `churn <N> awaiting audit` | amber at one or more, else green |
| dash | `dash` | green while the page is being updated, amber once it has stopped |
| store | `store` | green while the record is read, red with the reason while a read of it is known to have failed |
| pill | `budget <tokens> tok` | none |

- M is the agents at work, the card's own count at the present. N is those of them that no "No sign
  of life" matter names: the core's view answers which agents are at work, and the page leaves out
  those the matter names. `0 of 0` is not a fault.
- Green claims only that no agent at work is reported without a sign of life, and the chip's words
  say that, never that each agent was seen: while a driver is there, rigger itself stops an agent
  that is quiet past its bound. While the run is held, as the rail's Next says it, no such matter
  is looked for, so the chip is grey with no number and says that the run is held. A matter that
  stands comes first: the chip is red under a hold too.
- The frontier's age is the time since the newest record that `matters` takes for a sign that the
  run moved. It is written as the drawing writes it (`5m`, `1h 05m`). Nothing moves a done run, so on
  one the chip is grey with no count and says that the run is done.
- The churn count is the pieces `awaits_finding_audit` holds of.
- The pill takes the three forms of spec 324's run figure: the sum; "at least" the sum, with how
  many of the agents that ended reported it; and "no tokens recorded". It has no state. The
  words that explain it, under the pointer and to assistive technology, say that no cap is set, so
  that "budget" never reads as a limit that exists: `defaults.budget` is refused at any value.
- Grey means not known, or not told for the moment shown, and the chip says which in words.

**One home for each figure.** The card and the strip print what the functions above answer. The
figures are functions of `crates/rigger-console`, beside `next`, over the current run's records
alone (`RunRead::current`); the wasm crate names the view and resolves nothing. A rule that sits
inside one caller today moves to one home:

- The done run's rule goes into `requests_at_work`, so every caller has it. The Briefing prints what
  it does today, and the Agents view shows a request left open in a done run as without a result,
  not as working, so the card and that view agree.
- The list of signs goes where `matters` and the core both read it.

The page's script computes no figure but an age from a time it was given, and which of the agents
at work a matter names.

**Which moment.** The card, churn, the pill and the frontier's age are read at the slider's
position, as the rail's Next is. The newest record the page holds is the present, whether followed
live or stepped to, as it is for Next.

- At an earlier position the frontier shows the age at that position's record and is grey, never
  amber, and heartbeats is grey and says that it is not recorded for a past moment.
- dash and store tell the present at every position.
- With no run recorded, or at a moment before the run started, the card says so in place of its rows
  and the chips of the run are grey with no number and say so. A figure that cannot be told says why.
- After a run starts while the page is open, every figure is the new run's alone.

**Whether the page is being updated.** Before the stream first opens nothing is known: dash and
store are grey. If the opening fails, dash is amber and says that the page could not be read and is
not being updated, the rail says what it says today, and the page stays so until it is loaded
again, as today. Once a stream has opened, one condition says that the page has stopped updating,
and the rail's existing line and dash both go by it: the stream is not open, or its frames have
ceased. Frames have ceased once none has come by the time a second `heartbeat` frame is due, by the
server's own period, which the server tells the page. It ends when the stream opens or a frame
comes again.

**Whether the record can be read.** The page learns it from three reads:

- the server's own `/liveness`, which the page asks at each `heartbeat` frame and once when its
  opening fails;
- the stream's read of the run, whose outcome every stream tells the page at its first read,
  whichever it is, and at each change after, with the reason where it failed, where today a
  failure is dropped in silence;
- the page's opening read, where it is refused because the record could not be read.

store is red with the reason while any of them last said that it failed, whether or not the page is
being updated. Otherwise it is grey while the page is not being updated (before the stream first
opens, after an opening that failed, and while it has stopped), grey with the reason where the ask
itself failed, and green in every other case.

While the page has stopped, heartbeats is grey, and the card and the other chips keep what they
had. While store is red, heartbeats is grey and the frontier keeps what it had.

**Words.** A dot's colour is never the only thing that says a state. Each chip says its state in
words, and what its own word means, under the pointer and to assistive technology.

## Constraints

- No threshold, limit, budget or cap of this spec's own. Every state turns on a rule or a period
  rigger already has.
- The chip and the rail never disagree: a colour that turns on a matter goes by the matters the rail
  draws, not by a second reading.
- Not recorded, not read yet and could not be read each say so in words, never a zero, a blank or a
  guess.
- A saved copy shows neither the rail nor the strip, as today, and asks the server nothing.
- At 1600, 1280 and 1024 px wide, in both themes, nothing in the header, the tab row, the strip or
  the rail overlaps or is cut off, and the strip moves the palette button (`palbtn`) to no other
  row. At 1100 px and below the rail stays above the view, as today, and the card is reached by
  scrolling in it.
- A test holds which rows and chips, which figures and which state. No test asserts a sentence.
- No new event type. Hyphens, not em dashes. Every gate green.

## Done when

Landing order: 1 and 3 first, side by side. 2 needs 1. 4, 5, 6 and 7 need 1 and 3. Of 2, 4, 5, 6 and
7 none needs another, so they may run side by side. 8 is last. A test of one
criterion holds the rows or chips that criterion owns, not that no other stands.

- [ ] **1. The rail's Run card says which run it is and how big it is.** At the slider's position the
  card shows the rows spec, base, agents asked for, agents at work and findings, as Design gives
  them (`current_run_base`, `spawns_requested`, `requests_at_work`, `console_event_wire`). This
  criterion OWNS the run's figures as a function of `crates/rigger-console` beside `next`, which
  answers which agents are at work and not only how many, with the view's name in
  `crates/rigger-console-wasm/src/lib.rs`; the card in `crates/rigger-servers/src/console.html`; the
  base on the page's event wire; and the done run's rule in `requests_at_work`, which the Agents
  view gains (`AgentsView`, `about_agent`). It lands as one piece, because the view's only reader
  is the card. The decisions are criterion 2's.
  - A test at the core's seam, as `tests/console_next_periphery.rs` has it, holds the figures of one
    run at its start, with agents at work, and done with a request left open; that the Briefing's
    answer for the same records has the same figures; that the Agents view's answer reads that
    request as without a result; and, once a second run has started, the new run's figures alone,
    over an earlier run that has requests and findings of its own.
  - A page test holds the rows and their order, live and after stepping back; a run that starts
    while the page is open, which shows its own base and figures; a start with no base; no run; and
    a moment before the start.
- [ ] **2. The card counts the run's decisions and names the latest.** At the slider's position the
  card shows how many decisions the run took, whoever made them, and the id and clock time of the
  newest, by the rule `is_a_decision` and no second copy of it. This criterion OWNS how that rule's
  answer reaches the core, the decisions row between agents at work and findings, and the line under
  the rows.
  - A test over the page's event feed holds, for a run with a planner's, the operator's and another
    agent's decision, a message, a receipt and an account recorded last: the count, the latest
    decision, both stepped back to before the last decision, a run with no decision, which has
    the count and no line, and, once a second run has started, the new run's decisions alone.
- [ ] **3. The dash and store dots say whether the page is being updated and whether the record can be
  read.** They have the states Design gives them, at every position of the slider (`connectStream`,
  `sayStopped`, `LIVENESS_ROUTE`). This criterion OWNS the one condition that says the page stopped
  updating, the server's period as the page is told it, the page's asking of `/liveness`, the
  stream's telling of its own failed read, and the form every chip shares: dot, text, state in words
  and meaning, with the strip's place in the tab row and how it wraps. It lands as one piece,
  because the store's dot is grey by the condition the dash's dot shows. The other chips are
  criteria 4 to 7's.
  - A page test, through `tests/common/console_page.rs`, holds each dot's state before the first
    answer, both grey; after an opening refused because the record could not be read, dash amber
    and store red with that reason, also where `/liveness` answers healthy; after an opening that
    failed for another cause, store grey; with the stream open and its first read told as good,
    store green before `/liveness` is first asked; with `/liveness` answering that the store cannot
    be read, its reason in the chip's words; with the stream telling that its own read failed while
    `/liveness` answers healthy, store red with that reason and dash green, and green again once it
    reads; with that failure told, the stream dropped, and opened again on a record that reads,
    store green; with the ask of the store refused or lost while the stream is open, which is grey
    with the reason; with frames that cease while the stream stays open, which the rail's line
    says too, and that come again; and after stepping back. It holds that a saved copy asks for
    nothing.
  - A test at the stream's seam, as `tests/dash_console_stream_periphery.rs` has it, holds that the
    page is told the period the server sends its frames by; that a new connection tells the outcome
    of its first read, a good one too; and that a read of the run that fails while the first event
    can still be read is told with its reason, and so is its recovery.
- [ ] **4. The heartbeats chip says whether any agent at work is reported without a sign of life.**
  It reads `<N> of <M>`, N the agents at work that no `NoSignOfLife` matter the page holds names,
  and is red exactly while one stands, else grey with no number while the run is held, else green.
  This criterion OWNS that chip, first in the strip, and nothing of when the matter stands, which is
  `crates/rigger-domain/src/matters.rs`'s.
  - A page test holds the two numbers and the state with two agents at work and no matter; with the
    matter that names both; with one of the two ended before the next matters arrive; with no agent
    at work; with the run held and no matter, grey, and held with the matter, red; at the newest
    record reached by stepping, which has its numbers, and once a record then arrives while the
    slider stays, which is grey; and before any matters arrived, stepped back, with no run, before
    the start, while the page has stopped updating and while store is red, each grey with no number.
- [ ] **5. The frontier chip says how long ago the run last moved.** It shows the age of the newest
  sign record at the slider's position and is amber exactly while the page holds a `NothingMoving`
  matter at the present; on a done run it is grey with no count. This criterion OWNS that
  chip, second in the strip, and the one home of the list `SIGNS` that `matters` and the core both read.
  - A test at the core's seam holds the time of the last move for a run whose newest record is a
    sign, for one whose newest records are a hold and a decision, at an earlier position, and for
    a second run started after one that moved later in its own time.
  - A page test holds the age growing with no record, and starting again from a new sign; amber with
    the matter and green once it ends, also at the newest record reached by stepping; grey before
    any matters arrived; the age and no amber stepped back, and once a record arrives while the
    slider stays; grey with no number with no run and before the start; and the age standing still
    while the page has stopped updating and while store is red.
- [ ] **6. The churn chip counts the pieces that await a finding audit.** It shows, at the slider's
  position, how many pieces `awaits_finding_audit` holds of, amber at one or more. This criterion
  OWNS that chip, third in the strip, and its figure among the run's figures.
  - A test at the core's seam holds the count against the reject-recurrence entries of the needs-you
    list at the same position: with none, with two, after one of them is resumed, and for a second
    run started after one that had two. A page test holds the chip's count and state with none and
    with two, after stepping back, and grey with no number with no run and before the start.
- [ ] **7. The pill says the tokens the run has spent.** It reads `budget <tokens> tok` at the slider's
  position, in the three forms Design gives, from `Metrics` `tokens`, its number written by
  `tokensText`, and the words that explain it say that no cap is set. This criterion OWNS the pill,
  last in the strip, and its figure among the run's figures.
  - A test at the core's seam holds the sum, how many results reported one and how many there are,
    equal to the Briefing's for the same records, and the new run's alone once a second run has
    started after one that spent tokens. A page test holds which form stands for a run where every
    ended agent reported, where some did, where none did and where none has ended, the figure after
    stepping back, no figure with no run and before the start, and that the pill carries its
    explanation in each form.
- [ ] **8. The documents say what is built.** The Run card and the health strip in
  `docs/architecture-addendum-mission-control.md` are described as this spec builds them, and
  `specs/175-the-dock-and-its-remedies.md` and `specs/176-the-health-strip-and-the-status-line.md`
  each gain one line saying that this spec builds the Run section, and the strip with its budget
  chip. This criterion OWNS those passages and is wording only: the reviewer reads it, and no test
  does.

## Out

- The status line's round and spawn count (row G38).
- Stepping for views that do not step today (row G39).
- The palette button's wrap at 1024 px with a long run text (row G48); this spec makes it no worse.
- Tokens per piece (row G13), the signals on the project cards (row G24), and money.
- A cap on tokens: this spec builds none, no record of one and no branch for one. Any new threshold.
- The tokens of an agent still at work: a result alone reports them.
- Any change to what the Briefing shows.
- A page whose opening failed trying again by itself: it is loaded again, as today.
- When spec 322's matters stand, what they say and how often they are read.
- The Approved and Planned switch, outlines, change drawer and legends of the drawing.

## Notes

- The page asks the core for Next at each event, launch and move of the slider. The card's
  figures change at the same moments.
- The least change for the decisions is a mark the server works out from `is_a_decision` and sets
  on each such record of the page's event wire. It would be the first mark on that wire that the
  record does not itself carry, and is named so. Compiling the rule into the core brings three
  large modules with it.
- A `DecisionMade` whose body cannot be read is not counted, as the Briefing leaves it out of its
  list.
- The Briefing lists the planner's and the operator's decisions only, so its list may be shorter than the
  card's count. The row says under the pointer that it counts every decision of the run.
- A "No sign of life" matter names every agent at work, so N is 0 while it stands but for an agent
  that started since. Spec 322 raises one under a hold only where a probe ends the hold and no
  driver is there, which is why red comes before the hold's grey.
- A matter's own "since" may be later than the frontier's last move: with no driver there it counts
  the driver's last beat, and the frontier counts records alone.
- The server tells the matters within its own 5 s step, so a chip that turns on one may follow a
  record by that long, as the rail does.
- The store can be asked again at each `heartbeat` frame, which needs no period of its own. The
  stream sends that frame also while the store cannot be read, so dash is green and store red then.
- A store whose read never ends stops the stream's frames too; the page has then stopped updating
  and both dots say so.
- The age is never below zero, where the store's clock is ahead of the page's. The time of the last
  move stands under the pointer, as the date does for the latest decision, in the reader's zone.
- `tokensText` rounds down to whole thousands, so "at least" stays true of what it writes.
- No gate sees layout. The built page is opened in a real browser beside the drawing at the three
  widths and in both themes when the work lands, with a long spec name and each chip at its longest
  text, and what differs is mended in the same pull request.
