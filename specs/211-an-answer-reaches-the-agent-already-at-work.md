# 211: An answer reaches the agent already at work

## Goal

An answer or a ruling the operator records during a run reaches an agent only at its next start.
An agent already at work builds on without it: on 2026-12-27 a builder built the opposite of an
answer recorded while its session ran, and the piece cost one more attempt. An agent at work is
given the operator's answer while it works, without asking.

## What exists today

- A recorded decision is on the log at once and nobody is told. An agent reads it only when it
  asks its peers (`crates/rigger-domain/src/instructions/communication.md:4`) or when its next
  session's first message carries it.
- The handbook already says a decision reaches an agent in the middle of its work without polling
  (`docs/handbook/tools-and-context.md:99`). The code does not do it.
- rigger runs a hook before each tool call of a session it starts, and that hook answers only
  allow or deny (`hook_output`, `src/cli/guard.rs:26`). The host rigger drives today lets such a
  hook allow the call and add words the agent reads with the call's result.
- A record with no spawn stamp is the operator's (`seat`,
  `crates/rigger-graph-sqlite/src/contextgraph/mod.rs:224`).

## Constraints

- Only the operator's records are told this way, and only two kinds that exist today: an answer
  to a question about the run's spec, and a decision that governs the run's spec. What an agent of
  the run records reaches its peers as today.
- What the host must offer sits behind the host interface. On a host that cannot add words to a
  session at work, nothing changes.
- No event type, command, flag or config key is added.
- A session with nothing to be told is not slowed in a way a person would notice.
- The mechanism is the builder's.

## Done when

- [ ] An agent at work in a run is given, in full and once, each answer or governing decision the
  operator records for that run's spec after the agent's session began. It has the words no later
  than the result of its next tool call.
- [ ] The run's record shows which agent's session was given which decision, so a person can see
  that an answer arrived.

## Out

- Telling an agent what its peers decide, what was replaced, or anything from another run: the
  rest of spec 203.
- Whether a piece waits for an answer: spec 202.
