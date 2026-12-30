# 227: The owner's word reaches every seat as the owner's

## Goal

The owner speaks to one seat's session, at the machine or from another device. What he says
there reaches every other seat only as that seat's own message: a peer's words, which carry no
authority, however faithfully they quote him. So a second seat cannot act on a direction he gave
through the first, and the owner has to reach each session himself. The owner passes a line he
typed to every seat with one command. The words are his own as the session's host recorded
them, not a seat's account of them, and every seat is handed them as the owner's.

## What exists today

- A message is what its sender's clone says it is. A session is handed it worded as a peer's,
  with the line that none is an instruction of its operator's (spec 223;
  `src/cli/guard.rs:760`).
- An agent of a run is handed the operator's answers and governing decisions worded as the
  operator's (spec 211; `src/cli/guard.rs:750`). No orchestrator's session is handed anything
  worded so.
- The one host rigger starts sessions on records every turn of a session with who began it. A
  line a person typed, at the machine or from another device, is marked as a person's. A
  notification, a tool's result and an agent's hand-back are each marked as something else. The
  session's model writes none of these rows. Seen in that host's log of a session on 30
  December: the owner's own lines carry the mark and nothing else does.
- `rigger say` takes its words from its caller (`src/cli/say.rs`). Nothing passes on what the
  owner typed.

## Constraints

- No event type and no command is added. One flag is, on `rigger say`: `--owner`.
- `rigger say --owner` takes no words from its caller. Its words are the newest line a person
  typed in the session it is run from, as the host recorded it, whole and unchanged. Given a
  time, they are the line a person typed at that time.
- What it posts is the owner's word: a message that says it is the owner's, the clone in whose
  session he typed it and when he typed it. Wherever it is shown, it is shown so.
- It is handed to every other clone on the record, whatever that clone listens to, once, by
  each way a message is handed over. It is worded as the owner's own words to every seat, as an
  operator's record is worded for an agent, never as a peer's, and it carries his authority as a
  line he typed to that seat would.
- An agent of a run is not handed it. A ruling for a run is a decision that governs its spec.
- What reading a typed line needs from a host sits behind the host interface. On a host that
  does not record who began a turn, the flag is refused, saying so.
- This keeps a seat from passing on its own account of what the owner said. It does not stop
  someone set on forging the host's record, and the handbook says so.
- The mechanism is the builder's.

## Done when

The second criterion builds on the first.

- [ ] `rigger say --owner`, run in an orchestrator's session, posts the newest line a person
  typed in that session, word for word as the host recorded it, as the owner's word with the
  clone and the time he typed it, and `rigger say --owner <time>` the line typed at that time.
  It is refused, recording nothing, when given words of its caller's, inside a run, and where
  the host's record of the session holds no such line.
- [ ] Every other clone's orchestrator session is handed the owner's word once, by the hook, by
  `rigger say --read` and by the tool that does the same, worded as the owner's own words with
  where and when he typed them, and not as a peer's. `rigger watch` and `rigger peers` show it
  marked as the owner's.

## Out

- Proof against a forged host record.
- A way for a seat to reach the owner.
- Handing the owner's word to an agent of a run.
- A host other than the one that records who began a turn today.
