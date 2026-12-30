# 225: An agent at work posts and is handed what concerns its piece

## Goal

Orchestrators talk through the record; the agents that do the work do not. An agent of a run
sends no message and is handed none. What one agent learns or decides about a file reaches an
agent of another piece, or of another run, that is working in that file only by way of two
orchestrators, or when that agent next asks. An agent at work posts what it has to say with the
labels it is about, and is handed, while it works, each message and each other piece's decision
about the files its own piece names. What the rest of the project says costs it nothing.

## What exists today

- `rigger say`, its `--read` and the tools that do the same refuse inside a run
  (`src/cli/say.rs:153`), and the tools an agent's session is served leave them out
  (`crates/rigger-dash/src/mcpserver.rs:143`).
- A session's hook gives an agent of a run what the operator recorded for its run's spec since
  its session began (spec 211) and nothing else, and gives an orchestrator's session its clone's
  messages (`src/cli/guard.rs:737`). The run's record shows which session was told what.
- A clone listens to the files its started, unlanded pieces name (spec 223). A message about
  such a file goes to the clone's orchestrator. The agent working in the file is not told.
- Every record already says what it is about: a message its labels, any other record the files
  and specs it names and the run that recorded it (`crates/rigger-driver/src/sidecar.rs:412`).
  An agent reads its peers' decisions at its start and when it asks (`rigger peers`).

## Constraints

- No event type and no command is added.
- An agent's message is a message as spec 223 has it: labelled or not, shown with its labels,
  listed by `rigger peers`, handed to each clone that listened, the clone of the agent's own run
  among them: only its sender is never handed a message. It says who sent it: the run and the
  run's clone, the agent's role, and the piece it works on where it works on one. Nothing
  verifies that.
- An agent at work listens to each file the criteria of its own piece name, as recorded, and to
  nothing else. An agent that works on no piece, a planner among them, listens to nothing. A
  message with no label is handed to no agent.
- An agent listens from the start of its session to its end. It is handed nothing sent before,
  which it finds with `rigger peers`, and nothing it sent itself.
- A decision is about the files it names. One recorded by an agent that does not work on the
  hearer's own piece, in the same run or in any other live run on the record, is handed to an
  agent as a message about those files is. A decision spec 211 gives an agent is not given to it twice.
- What is handed to an agent this way is in full, once, and no later than the result of its
  next tool call, by the way spec 211 built. It is worded as its sender's own words and binds
  nothing: a ruling is what spec 211 delivers.
- On a host that cannot add words to a session at work, an agent takes what it has not been
  handed with `rigger say --read` or the tool that does the same.
- A session with nothing to be handed is not slowed in a way a person would notice.
- The mechanism is the builder's.

## Done when

Each criterion builds on the one before it. All build on specs 222 and 223.

- [ ] Inside a run, `rigger say`, with `--about` or without, and the posting tool of
  `rigger mcp` post the agent's message, which says the run and the clone it came from, the
  role, and the piece where the agent works on one. It reaches each clone that listened, the
  clone of the agent's own run among them. `--ask` and `--answers` are refused there, saying how
  an agent raises a question.
- [ ] An agent at work is handed, in full and once, no later than the result of its next tool
  call, each message sent after its session began that carries a file its piece's criteria name:
  from an orchestrator, from rigger itself, from an agent of its own run or from one of any other
  run on the record, and never its own. The run's record shows which session was handed which message.
  `rigger say --read` and the tool that does the same give an agent those messages, once.
- [ ] An agent at work is handed the same way each decision, recorded after its session began by
  an agent that does not work on its piece, that names a file its own piece's criteria name.

## Out

- An agent choosing what it listens to, and a message addressed to one agent by name.
- An agent's ask or answer: an agent with a question raises it as spec 201 gives.
- Meetings: seats, turns and a text on the table (spec 204).
- Lessons and findings handed to an agent at work.
- A limit on how much an agent says.
- Starting agents on another host.
