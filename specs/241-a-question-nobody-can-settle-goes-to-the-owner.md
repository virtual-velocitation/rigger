# 241: A question nobody can settle goes to the owner

## Goal

The orchestrator hands a question it cannot settle to the owner, on record and with its reason. A
question the orchestrator raises itself is the owner's from the start. Wherever a question shows, it
says when it is the owner's. His answer settles it as his word, no answer of another's takes its place,
and it reaches the agents as any answer does.

Today a question says who asked and never who has to answer. Everyone who answers counts alike, and a
line of the owner's passed on with `rigger say --owner` cannot answer a question.

It serves `docs/design/console-intent.md`, "A question about the goal" under "What rigger must start
recording", and "4. What is happening now, and does it need me?". It is the third slice spec 201 left
out, without the allowed times.

## What exists today

- A question is a `DecisionMade` carrying `question`, raised by an agent or at a terminal, and can claim
  to hold a piece (specs 201 and 202, `crates/rigger-domain/src/questions.rs`). One fold reads them
  (`asked`, `:300`) and one line tells each wherever it shows (`line`, `:1035`).
- An answer is a `DecisionMade` carrying `answer`, recorded by `rigger emit` at a terminal: the
  question's id with exactly one of `says` and `unknown` (`parse_answer`, `:1754`). No agent of a run
  records one (`refuse_an_answer`, `:1557`). Its `by` is free text, and no name is the owner's. The latest
  that says something stands (`Asked::standing`, `:276`).
- An answer already reaches whoever works on the spec: an agent at work by its next tool call
  (`crates/rigger-domain/src/telling.rs:226`), each one started later in its first message
  (`crates/rigger-conductor/src/asked.rs:66`), a piece that waited as one more attempt, and a run that is
  not going by being brought back (`src/cli/graph.rs:992`, `bring_back`, `src/cli/relaunch.rs:664`).
- `rigger say --owner` records the line the owner typed in a session, as the session's host kept it, for
  every other clone, and when he typed it (`pass_on`, `src/cli/say.rs:175`; `Passed`,
  `crates/rigger-domain/src/messages.rs:96`; spec 227). It refuses `--answers` beside it, and a line
  passed on already.
- `rigger peers` lists a word of his, and no record that answers a question (`is_listed`,
  `crates/rigger-domain/src/telling.rs:171`).
- `rigger status` and the console list what needs a person by one rule (`dock`,
  `crates/rigger-console/src/console/mod.rs:135`). It lists each open question about the run's spec,
  but for one a listed piece waits on, which the piece's own line names by its id alone, and none about
  another spec.
- The Conference room tells an answer that says nothing as one not known, and hears none of the
  owner's word (`crates/rigger-domain/src/review.rs:1563`, `:2095`; `console/room.html:380`).

## Constraints

**Whose a question is.** An open question is the owner's or the orchestrator's. It is the owner's from
when it is handed to him or, where it was raised at a terminal, from when it was raised: rigger records
that with the question, by a mark of its own that no emit gives. One raised with no mark, as every one
before this was, is the orchestrator's until it is handed over, and is listed as today. The owner's "I
don't know" gives a question back to the orchestrator, who settles it or hands it over again. Nobody
else's moves it, and neither does stating the question again. A settled question is nobody's. The one fold
reads this from the record.

**Handing over** is a third form of `answer`, beside `says` and `unknown`: `for_the_owner`, whose text is
why the orchestrator cannot settle it. Exactly one of the three is given, and a blank reason is refused
as a blank `says` is. It settles nothing and ends no wait, and an agent of a run is refused it, as any
answer. Where an answer stands it is refused, naming that answer. Any clone at the record hands over any
question.

**The owner's answer** is given in either of two ways, and is his word alike:
- `rigger say --owner [<time>] --answers <question>`: the line he typed, whole, both as his word to every
  other clone and as the answer, in one record. rigger reads nothing into it but an "I don't know". It is
  refused, recording nothing, where the id is no question's, where he typed the line before the question
  was raised, which the refusal says, and wherever `--owner` is refused today, but for this: a line passed
  on before is taken for each question it has not answered yet. `rigger_say` takes `answers` beside `owner`
  the same way. Whoever passes it on is told what `rigger emit` tells of an answer, and it brings a run
  back as that does.
- `rigger emit` with an `answer` whose `by` reads "owner" or "the owner", in any case of letters. It is
  an answer and no message: it reaches whoever waits as any answer does, and reads as his wherever the
  question shows.

An answer under any other name, or none, is the orchestrator's. It settles a question that is the owner's
while no answer of his stands, so the orchestrator may take one back.

**His answer stands over any other.** Among his, the one he typed last stands; one given by `rigger emit`
was typed when it was recorded. By the same order an "I don't know" of his gives a question back only where
he typed it since the question last became his, so an older one passed on late changes nothing. With no
answer of his, the latest recorded stands, as today. While his stands, another's answer to that question is
refused, naming his. One that lands all the same, recorded at the same moment, is shown and does not stand,
whichever came first.

**In `rigger peers`** a record that is both his word and an answer is listed as his word is: that it is his
word wins.

**What needs a person** lists an open question that is the owner's as its own entry, whatever spec it is
about and whether or not a listed piece waits on it. The entry says what follows if he does nothing: the
pieces of this clone's run that wait on the question, or that none of that run does. The rest of that
list, the hold a run takes for its questions, and which questions `rigger watch` prints stay as they are.

No event type, command, flag or setting is added, and no index of the record changes. Nothing assumes a
host but the interface that reads typed lines. No test asserts what a prompt or a wording says. Hyphens,
not em dashes. Otherwise the mechanism is the builder's.

## Done when

Each lands on the one before it.

- [ ] The orchestrator hands a question to the owner with its reason, and every place a question shows
  says whose it is (`parse_answer`, `Asked`, `refuse_an_answer`, `line`, `EntryOf`, `dock`). This
  criterion OWNS the third form, the rule of whose a question is, its entry in the list of what needs a
  person, its mark on the record, and the passages on raising and handing over in
  `docs/handbook/tools-and-context.md`, the help of `rigger emit`, the `using-rigger` skill's source in
  `crates/rigger-domain/src/docs.rs` and `QUESTION_OPEN_RESPONSE`, which are read in review. Proved over the built binary in
  `tests/question_record_periphery.rs`, `tests/console_needs_you_periphery.rs` and
  `tests/console_room_periphery.rs`.
  - An agent's question reads as the orchestrator's until it is handed over, and then as the owner's,
    with since when, by whom and why, in `rigger owed`, `rigger status`, the watch and a show of its id.
    One raised at a terminal reads as his from when it was raised, and still does once stated again.
  - One raised at a terminal before this, its record with no mark, reads as the orchestrator's and is listed
    as today: one about the run's spec is, one about another spec is not. Handed over, it is the owner's.
  - Handed over a second time, he having said nothing between, it gives both reasons and stays his since the
    first. An "I don't know" under another name, or none, leaves it his.
  - Refused, with nothing recorded: one from an agent of a run, one with a blank reason or beside `says`,
    one on no question, and one on a question an answer stands for.
  - A question that holds a piece and is handed over holds it still. `rigger status` and the page list
    the piece and, as an entry of its own, the question. One that is his about another spec is listed;
    an agent's about another spec that nobody handed over is not.
  - The entry of a question that holds a piece names that piece as waiting, and the entry of one that holds
    none says that none waits.
  - The Conference room says on a question whose it is: on one raised at a terminal in mid meeting, that it
    is the owner's. One handed over there is told with the reason, and not as an answer that is not known.
- [ ] The owner answers a question as himself, and his answer reaches whoever waits for it (`pass_on`,
  `to_pass_on`, `read_answer`, `tool_say`, `cmd_emit`, `Act`, `may_be_heard`, `is_listed`). This criterion
  OWNS `--answers` beside `--owner` in the command and the tool, the rule of which answers are his, and the
  passages on his answer in the handbook, the help of `rigger say`, the `rigger_say` tool's words and the
  skill's source. Proved over the built binary and the stand-in host in
  `tests/messages_between_clones_periphery.rs`, `tests/telling_periphery.rs`, `tests/cli.rs` and the
  room's tests.
  - Answered by a line passed on, the question reads as settled by the owner, in his words, with when and in
    which clone he typed them. Answered by `rigger emit` with `by` reading "owner" or "The owner" it reads
    as settled by him too, and under another name or none it does not.
  - An agent at work on that spec is given it by its next tool call as the owner's answer. A piece that
    waited, the session of the agent that asked long ended, goes on with it. A run that held itself for
    its questions comes back, by the command and by the tool.
  - Passed on, every other clone is given it once as the owner's word, naming the question it answers,
    and `rigger peers` lists it as it lists a word of his that answers nothing. Given by `rigger emit`, no
    clone is given a message.
  - One line typed since two questions were raised answers both, passed on once for each, and so does one
    passed on plainly before. Refused, with nothing recorded: the same line for the same question again, an
    id that is no question's, and a line typed before the question was raised, the newest one included.
  - A question nobody handed over is settled the same way.
  - His "I don't know", given in either way, leaves the question open and the orchestrator's, and its piece
    waiting. Handed over again, it is his since that second handing over and is listed again.
  - Given in the mid meeting of its spec, it is told and listed in the Conference room as an answer. A
    word of his that answers nothing stays out of the room.
- [ ] The owner's answer stands over any other's (`Asked::standing`, `refuse_an_answer`). This criterion
  OWNS which answer stands and the refusal of another's. Proved in `tests/question_record_periphery.rs`
  and by rows of the fold in `questions.rs` for the records that land at one moment.
  - An orchestrator's answer stands until the owner's is recorded, and then reads as replaced. Agents
    started afterwards are given his.
  - Another's answer after his is refused and names his. Found on the record all the same, before or
    after his, it is shown and his stands.
  - Of two lines of his the one typed last stands, in whichever order they are passed on, and an answer by
    `rigger emit` counts from when it was recorded. An "I don't know" typed before a second handing over and
    passed on after it leaves the question his. A piece that went on with his
    earlier answer does not wait again.

## Out

- A question that work waits on and nobody took up becoming the owner's when its allowed time is up, and
  only what is his breaking "nothing needs you": a spec of its own, after this one and the spec on matters,
  recorded as owed.
- Answering on the page, putting a question off, and the owner saying that an answer recorded as his was
  not: a spec of its own, on acting from the console.
- Questions and disputes about a part of the system or its account, which no record holds yet: a spec of
  its own, after spec 221.
- The look back at what the owner was asked and what he decided: a view of what is then on record.
- A point a seat holds for a spec's author, or a reviewer for a piece's decider. Each has who settles it;
  an author who cannot raises a question at the terminal, which is the owner's from the start.

## Notes

- Spec 321 draws a message and an answer as rows. A record that is both is one row there, as the Conference
  room tells a record that is a decision and an answer once. Whichever of the two lands second does it.
