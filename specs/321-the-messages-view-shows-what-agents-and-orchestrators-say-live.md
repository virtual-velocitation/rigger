# Spec 321: the Messages view shows what agents and orchestrators say to each other, live

## Goal

The record holds every message an orchestrator, an agent of a run or rigger itself has sent, and
every line of the owner's an orchestrator passed on (specs 216, 222, 223, 225, 227). The console
shows none of them except the few an orchestrator sent about a spec while its meeting was in
progress (spec 236). An owner following a run cannot read what its agents and the seats tell each
other. This spec adds the Messages view: every message on the record, and every question asked
with its answers, in order, as it is said (row G49 of the plan).

## What exists today

- A message is a `DecisionMade` in the group `GROUP` of the project's stream
  (`crates/rigger-domain/src/messages.rs:52`). `messages::message` (`:466`) reads one from an
  event as a `Message` (`:354`): id, text, labels, `Act` (`:80`: tells, asks, answers an ask,
  rigger's own that two pieces meet, passes on a line of the owner's), orchestrator, agent, clone,
  time. `messages::view` (`:638`) gives one as JSON.
- Every message on the record, in the order sent, is `messages` of
  `crates/rigger-store-sqlite/src/message_store.rs:154`, a private function that reads the whole
  group by `read_group` (`crates/rigger-domain/src/eventstore.rs:953`), which takes the place to
  read after.
- The Conference room is the nearest view. Its read is `dash_read_room`
  (`src/cli/dashboard.rs:792`), which keeps what it has read in `HeldMeetings` and reads only what
  was recorded since. Its route is `ROOM_ROUTE` (`crates/rigger-dash/src/dash.rs:147`, served at
  `:5543`). Its page is `crates/rigger-dash/src/console/room.html`, one of `CONSOLE_VIEWS`
  (`dash.rs:157`), which asks again every three seconds by `asker`, keeps a reader at the last
  message there and tells one further up that there is more.
- A view is named in three places: the tab bar of `crates/rigger-dash/src/console.html` (`:225`),
  `VIEWS` (`crates/rigger-console/src/console/mod.rs:514`), which the palette reads, and
  `CONSOLE_VIEWS`. The digits `0` to `6` open the seven views (`console.html:1836`).
- Which messages stand in a meeting is decided in `crates/rigger-domain/src/review.rs` (`:1248`,
  `:1672`): an orchestrator's own, labelled with the spec or answering one that stands there, sent
  while the meeting was in progress. It is judged for each spec, so one message can stand in two
  meetings. `Meetings` (`review.rs:1767`) holds each meeting's entries with their ids and places.
- An agent of a run can tell by a message and can neither ask nor answer by one
  (`src/cli/say.rs:161`): it raises a question, a `DecisionMade` that is no message, and is
  answered by another. `questions::asked` (`crates/rigger-domain/src/questions.rs:301`) reads
  every question with its answers, an orchestrator's raised at a terminal among them. Until an
  answer stands a question may be stated again under its id: `asked` gives one question, at its
  first place, with its newest words and every place it was stated (`Asked.stated`). The answer
  that stands is the latest that says something (`Asked::standing`); an "I don't know" settles
  nothing. The Conference room shows a question about a spec asked before its meeting began
  (`is_heard`, `review.rs:1501`), and names the orchestrator whose terminal recorded an answer
  that names nobody (`recorder_of`, `review.rs:1240`).
- An ask is open while `obligations::open` (`crates/rigger-domain/src/obligations.rs:69`) holds it,
  which is what `rigger owed` lists. The first record that supersedes it closes it: an answer, its
  asker's own withdrawal, or a decision recorded by `rigger emit` that is no message. A later
  answer changes nothing (spec 222).
- A message is recorded once: its id is its event's own, and `refuse_emit` (`messages.rs:688`)
  refuses any other record that carries one. No reset and no archive moves one off the log.
- `docs/design/console-intent.md` describes the Conference room (`:326`) and no Messages view, and
  the mock-up has neither. What it requires of every part of the page (`:519`, `:523` to `:548`)
  holds here: an address for each record, how current the page is, empty, unknown and broken told
  apart, any width, times in the reader's zone.

## Constraints

- Everything shown is read from the record by the product's own readers (`messages::message`,
  `messages::view`). The page decides nothing about a message: who sent it, whether an ask is
  open, answered or withdrawn, and whether it stands in a meeting all come in the answer.
- An asking reads only what was recorded since the last one (`Kept`,
  `crates/rigger-domain/src/eventstore.rs:1455`). No asking reads the whole record again.
- The rules that give an ask its state and a message its meetings live in `rigger-domain`, beside
  `messages` and `Meetings`, and no adapter holds a second one. `dash_read_messages` and
  `dash_read_room` read one `HeldMeetings`, the messages before the meetings.
- A message's words are shown whole, as text.
- No test asserts a sentence of the page. A test finds a row by its message's id and compares what
  it shows with the record's own values.
- No message is sent, answered or changed from the page.
- Hyphens, not em dashes.

## Done when

Each piece lands on the one before it. The tests read a record made by the built `rigger say` in
two clones on one record, and by `messages::sent` where a corner needs a shape the command line
cannot make alone (an agent's, rigger's own, the owner's word) or more messages than a test should
start processes for. They ask the built dash and drive the served page
(`tests/common/console_page.rs`).

- [ ] The dash answers the project's messages a page at a time (`messages`, `dash_read_messages`,
  `MESSAGES_ROUTE`). This criterion OWNS the read in `message_store.rs`, the two rules Constraints
  places in `rigger-domain`, a provider `dash_read_messages` beside `dash_read_room`, and the route
  `/api/console/messages` in `dash.rs`; the page is the next criterion's, and questions the last's.
  - With no parameter it answers the newest `MESSAGES_PAGE` messages, 200, oldest first, each as
    `messages::view` gives it with its place on the log, and beside them how many messages the
    record holds and how many are older than the first answered.
  - `before=<place>` answers the page next older than that place. `after=<place>` answers the
    messages recorded after it, oldest first, at most a page, and how many more there are; beside
    them it answers each row at or before that place that a record after it changed (an ask that
    was closed), as it now reads, also where no message was recorded. `id=<id>` answers the page that ends with that
    message and how many are newer, and says so where no message has that id. `at=<place>` beside any of them counts and answers only what was recorded at or before that
    place. A place that is no number is answered 400.
  - An ask is open while `obligations::open` holds it, so the answer and the built `rigger owed`
    agree. A closed one names the first record that closed it and says which it was: an answer, its
    asker's own withdrawal, or a decision that is no message, named by its id. An answer after the
    first changes nothing, and each answer names its ask.
  - A message names each spec in whose meeting it stands, two where it stands in two. One rigger
    itself sent, an agent's, and the owner's word each say so, the last with who passed it on and
    when he typed it.
  - Asked twice with nothing recorded between, the second asking reads no event from the store.
    With no log it answers none, and no file is made. What it held of another store is let go.
- [ ] The Messages view draws them (`CONSOLE_VIEWS`, `VIEWS`, `palette_commands`). This criterion
  OWNS `crates/rigger-dash/src/console/messages.html`, its tab after the Conference room, its row
  of `VIEWS`, the digits `0` to `7`, and the passages of `docs/design/console-intent.md` and
  `docs/architecture-addendum-mission-control.md` that describe it, which are read in review. It
  is drawn once when opened; staying current is the next criterion's.
  - Each message is one row, in record order, the newest last: who sent it, its labels, when, and
    its words whole. An orchestrator's, an agent's (its role, its piece and its run), rigger's own
    and the owner's word are told apart without reading the words.
  - An ask leads to its answer and an answer to its ask. An open ask says it has no answer, and a
    withdrawn one that it was withdrawn.
  - An ask a decision closed says so and names the decision.
  - A message that stands in a meeting leads to its place in the Conference room, and one that
    stands in two to each.
  - Consecutive messages of rigger's own are one row that says how many they are and opens to all
    of them.
  - Each message has an address, which names it by its id and opens the view with the reader on
    that message. An address whose message the record does not hold says so and names the id.
  - When the record holds more than the view shows, the view says how many of how many it shows,
    how many are older and how many newer, and each side is reached from there a page at a time.
  - With no log and with no message the view says so. The palette and the digit `4` open it, and
    every list of the views a test keeps holds eight.
- [ ] The view is live and steps back with the slider (`asker`). This criterion OWNS how
  `messages.html` asks again and what it does with the answer.
  - With the view showing the newest message on the record, one recorded by another process
    appears with no reload. A reader at that last message is kept there, and one further up is not
    moved and is told that there is more.
  - A view opened at an older message's address, which does not show the newest, appends nothing
    and leaves the reader on that message. Its count of newer messages follows the record, and
    once the reader has reached the newest it is live as above.
  - An ask on the page changes its row when another process answers it, withdraws it, or closes it
    by `rigger emit` with no message; the row then agrees with the built `rigger owed`.
  - A message is recorded, then a read fails: the list is kept and says why and since when, and the
    next read that succeeds clears that and shows the message.
  - Stepped back to a moment between two messages, the view holds the first and not the second, and
    shows as open an ask answered later. A message landing then changes nothing shown.
- [ ] Every question asked, and each answer to it, stand in the list (`questions::asked`).
  This criterion OWNS reading questions into what `dash_read_messages` holds and their rows in
  `messages.html`; it changes no rule of the three before it.
  - Every question on the record, an agent's and one raised at a terminal, is one row, at the
    place it was first asked, with the words and choices it was last stated in by the moment
    shown. Each answer given to it is a row at its own place. They stand among the messages, read
    by `questions::asked` through the same kept read. A page counts them as it counts messages,
    and `before`, `after`, `id` and `at` treat them alike.
  - A question's row says who asked: an agent by its role, its piece and its run, which the
    `questions` reader takes from the question's own record, and any other by the name the record
    gives. An answer's row says who gave it. Where a question's or an answer's record names nobody,
    the row names the orchestrator whose terminal recorded it, as the Conference room does
    (`recorder_of`).
  - A question leads to its answers and an answer to its question. A question's row names the
    answer that stands (`Asked::standing`); with none, an "I don't know" among them or not, it
    says it is open.
  - A question that stands in a spec's meeting leads to the place of its newest statement in the
    Conference room.
  - `after=<place>` also answers a question at or before that place that was stated again, whose
    standing answer changed, or whose meeting began after it, as it now reads; a live page
    changes that row.

## Notes

- The request. The owner, 31 Dec 05:14, of the Conference room as first proposed: "Human messages
  shouldn't be part of this. I also think the orchestrator messages should only be included if
  they're to or about a meeting in progress. The agent to orchestrator communications should be
  detailed elsewhere." Row G49 is that elsewhere: "Messages: what agents and orchestrators say to
  each other outside a meeting, in order, live."
- Three points the design does not decide were ruled by the Max seat on 1 Jan, and the owner may
  overrule each when he sees the page: the owner's word is shown, marked as his; a message that
  also stands in a meeting is shown, with its link; what rigger itself says is shown, folded.
- `dash_read_messages` keeps each message it has read, as `dash_read_room` keeps meetings, and
  answers pages from what it holds. A record of some hundred thousand messages would make that
  too much to keep, and the page would then be read from the store by place.
- A saved copy holds no messages, so the view is not among those a copy starts.

## Out

- Filters, search, and the messages of one run alone.
- Sending, answering or withdrawing from the page.
- An agent's claim that its question holds its piece, and its ground. Reading one needs the
  run's other records, and where the piece is drawn it already says that it waits on the question
  (`Waiting::line`).
- Who was given a message, and who has read it: those marks are kept by each clone for itself.
- The clones a message was sent to, by name. The record holds them (`Message.to`); a row shows the
  message's labels, as the terminal does, and the request asks for no more.
- Links from a message to the piece, the agent or the spec it names.
- A meeting's turns, and any change to the Conference room or to the run feed.
- Messages in a saved copy.
