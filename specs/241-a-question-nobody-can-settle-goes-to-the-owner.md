# 241: A question nobody can settle goes to the owner

## Goal

The orchestrator hands a question it cannot settle to the owner, on record and with its reason. A
question the orchestrator raises itself is the owner's from the start. Wherever a question shows, it
says when it is the owner's. What he types in answer settles it as his own word, no answer of another's
takes its place, and it reaches the agents as any answer does.

Today a question says who asked and never who has to answer. An answer carries a name anyone could have
given, and the one record that holds the owner's own words cannot answer a question.

It serves `docs/design/console-intent.md`, "A question about the goal" under "What rigger must start
recording", and "4. What is happening now, and does it need me?". It is the third slice spec 201 left
out, without the allowed times.

## What exists today

- A question is a `DecisionMade` carrying `question`, raised by an agent or at a terminal, and can claim
  to hold a piece (specs 201 and 202, `crates/rigger-domain/src/questions.rs`). One fold reads them
  (`asked`, `:300`) and one line tells each wherever it shows (`line`, `:1035`).
- An answer is a `DecisionMade` carrying `answer`, recorded by `rigger emit` at a terminal: the
  question's id with exactly one of `says` and `unknown` (`parse_answer`, `:1754`). No agent of a run
  records one (`refuse_an_answer`, `:1557`). Its `by` is a claimed name. The latest that says something
  stands (`Asked::standing`, `:276`).
- An answer already reaches whoever works on the spec: an agent at work by its next tool call
  (`crates/rigger-domain/src/telling.rs:226`), each one started later in its first message
  (`crates/rigger-conductor/src/asked.rs:66`), a piece that waited as one more attempt, and a run that is
  not going by being brought back (`src/cli/graph.rs:992`, `bring_back`, `src/cli/relaunch.rs:664`).
- `rigger say --owner` records the line the owner typed in a session, as the session's host kept it, for
  every other clone (`pass_on`, `src/cli/say.rs:175`; spec 227). `rigger emit` refuses a record that
  carries `message` (`crates/rigger-domain/src/messages.rs:688`), so no emit makes one. It refuses
  `--answers` beside it, and a line passed on already.
- `rigger status` and the console list what needs a person by one rule (`dock`,
  `crates/rigger-console/src/console/mod.rs:135`). It lists each open question about the run's spec,
  but for one a listed piece waits on, which the piece's own line names by its id alone, and none about
  another spec.
- The Conference room tells an answer that says nothing as one not known, and hears none of the
  owner's word (`crates/rigger-domain/src/review.rs:1563`, `:2095`; `console/room.html:380`).

## Constraints

**Whose a question is.** An open question is the owner's or the orchestrator's. It is the owner's from
when it is handed to him or, where no agent of a run raised it, from when it was raised. His "I don't
know" gives it back to the orchestrator, who settles it or hands it over again. Nobody else's "I don't
know" moves it, and neither does stating it again. A settled question is nobody's. This is read from the
record by the one fold, questions from before this included.

**Handing over** is a third form of `answer`, beside `says` and `unknown`: `for_the_owner`, whose text is
why the orchestrator cannot settle it. Exactly one of the three is given, and a blank reason is refused
as a blank `says` is. It settles nothing and ends no wait, and an agent of a run is refused it, as any
answer. Where an answer stands it is refused, naming that answer. Any clone at the record hands over any
question.

**The owner's answer** is `rigger say --owner [<time>] --answers <question>`: the line he typed, whole,
both as his word to every other clone and as the answer, in one record. Spelled as an "I don't know" it
is one. rigger reads nothing else into it. It is refused, recording nothing, where the id is no
question's, and wherever `--owner` is refused today, but for this: a line passed on before is taken for
each question it has not answered yet. `rigger_say` takes `answers` beside `owner` the same way. Whoever
passes it on is told what `rigger emit` tells of an answer, and it brings a run back as that does.

**Only that record is his word.** An answer given by `rigger emit` is the answer of whoever its `by`
names, "the owner" spelled there included, since rigger cannot tell who typed it. It still settles an
owner's question on which he has said nothing that settles it: the orchestrator may take a question
back, and a host may keep no record of who typed.

**His answer stands over any other.** Among the owner's the latest recorded stands; with none of his, the
latest, as today. While his stands, another's answer to that question is refused, naming his. One that
lands all the same, recorded at the same moment, is shown and does not stand, whichever came first.

**What needs a person** lists an open question that is the owner's as its own entry, whatever spec it is
about and whether or not a listed piece waits on it. The rest of that list, the hold a run takes for its
questions, and which questions `rigger watch` prints stay as they are.

No event type, command, flag or setting is added, and no index of the record changes. Nothing assumes a
host but the interface that reads typed lines. No test asserts what a prompt or a wording says. Hyphens,
not em dashes. Otherwise the mechanism is the builder's.

## Done when

Each lands on the one before it.

- [ ] The orchestrator hands a question to the owner with its reason, and every place a question shows
  says whose it is (`parse_answer`, `Asked`, `refuse_an_answer`, `line`, `EntryOf`, `dock`). This
  criterion OWNS the third form, the rule of whose a question is, its entry in the list of what needs a
  person, and the passages on raising and handing over in `docs/handbook/tools-and-context.md`, the help
  of `rigger emit`, the `using-rigger` skill's source in `crates/rigger-domain/src/docs.rs` and
  `QUESTION_OPEN_RESPONSE`, which are read in review. Proved over the built binary in
  `tests/question_record_periphery.rs`, `tests/console_needs_you_periphery.rs`, whose rows that leave a
  terminal's question about another spec unlisted change, and `tests/console_room_periphery.rs`.
  - An agent's question reads as the orchestrator's until it is handed over, and then as the owner's,
    with since when, by whom and why, in `rigger owed`, `rigger status`, the watch and a show of its id.
    One raised at a terminal reads as his from when it was raised, and still does once stated again.
  - Handed over a second time it gives both reasons and stays his since the first. An "I don't know" by
    `rigger emit` leaves it his.
  - Refused, with nothing recorded: one from an agent of a run, one with a blank reason or beside `says`,
    one on no question, and one on a question an answer stands for.
  - A question that holds a piece and is handed over holds it still. `rigger status` and the page list
    the piece and, as an entry of its own, the question. One that is his about another spec is listed;
    an agent's about another spec that nobody handed over is not.
  - Handed over in mid meeting, the Conference room tells it with its reason, and not as an answer that
    is not known.
- [ ] A line the owner typed answers a question as his word and reaches whoever waits for it (`pass_on`,
  `to_pass_on`, `read_answer`, `tool_say`, `Act`, `may_be_heard`). This criterion OWNS `--answers` beside
  `--owner` in the command and the tool, the reading of that record as an answer, and the passages on
  passing on his answer in the handbook, the help of `rigger say`, the `rigger_say` tool's words and the
  skill's source. Proved over the built binary and the stand-in host in
  `tests/messages_between_clones_periphery.rs`, `tests/telling_periphery.rs`, `tests/cli.rs` and the
  room's tests.
  - The question then reads as settled by the owner, in his words, with when and in which clone he typed
    them. The same words recorded by `rigger emit` under the name "the owner" do not read so.
  - An agent at work on that spec is given it by its next tool call as the owner's answer. A piece that
    waited, the session of the agent that asked long ended, goes on with it. A run that held itself for
    its questions comes back, by the command and by the tool.
  - Every other clone is given it once as the owner's word, naming the question it answers.
  - One line answers two questions, passed on once for each, and a line passed on plainly before answers
    one. The same line for the same question again is refused, as is an id that is no question's.
  - A question nobody handed over is settled the same way.
  - A typed "I don't know" leaves the question open and the orchestrator's, and its piece waiting.
  - Given in the mid meeting of its spec, it is told and listed in the Conference room as an answer. A
    word of his that answers nothing stays out of the room.
- [ ] The owner's answer stands over any other's (`Asked::standing`, `refuse_an_answer`). This criterion
  OWNS which answer stands and the refusal of another's. Proved in `tests/question_record_periphery.rs`
  and by rows of the fold in `questions.rs` for the records that land at one moment.
  - An orchestrator's answer stands until the owner's is recorded, and then reads as replaced. Agents
    started afterwards are given his.
  - Another's answer after his is refused and names his. Found on the record all the same, before or
    after his, it is shown and his stands.
  - A later answer of his replaces his earlier one. A piece that went on with the earlier one does not
    wait again.

## Out

- When a question nobody took up becomes the owner's by time, taking a matter and saying by when, and
  telling the orchestrator's questions apart from his in the list of what needs a person: the spec on
  matters.
- Answering on the page, putting a question off, and the owner saying that an answer recorded as his was
  not: a spec of its own, on acting from the console.
- Questions and disputes about a part of the system or its account, which no record holds yet: a spec of
  its own, after spec 221.
- The look back at what the owner was asked and what he decided: a view of what is then on record.
- A point a seat holds for a spec's author, or a reviewer for a piece's decider. Each has who settles it;
  an author who cannot raises a question at the terminal, which is the owner's from the start.
- Proof against a forged host record, as in spec 227.

## Notes

- Spec 321 draws a message and an answer as rows. A record that is both is one row there, as the Conference
  room tells a record that is a decision and an answer once. Whichever of the two lands second does it.
