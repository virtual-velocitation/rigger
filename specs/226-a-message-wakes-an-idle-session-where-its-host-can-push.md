# 226: A message wakes an idle session where its host can push

## Goal

A message reaches an orchestrator's session at its next tool call, and an idle session makes
none. To be woken, the session keeps a `rigger watch` running for itself, which prints each
message whole and marks nothing, so the session pays for the words twice, and the watch is one
more thing to start and keep alive. `rigger mcp` is already attached to the session. Where the
session's host lets an attached server push into it, `rigger mcp` wakes the idle session itself,
and the words are handed once, as today. A session that still keeps a watch can ask it for
notices in place of words.

## What exists today

- The hook hands a clone's messages to its orchestrator's session before a tool call and marks
  them given (`src/cli/guard.rs:737`). `rigger say --read` and the `rigger_messages` tool do the
  same for a session that asks (`crates/rigger-dash/src/mcpserver.rs:592`).
- `rigger watch` prints each message whole and marks nothing (`src/cli/say.rs:220`).
- `rigger mcp` answers what it is asked and sends a session nothing unasked. It tells the host
  it offers tools and nothing else (`crates/rigger-dash/src/mcpserver.rs:291`).
- One host offers a push: an attached server that declares the host's channel capability sends
  a notification, and the session takes it as an event from that server. Measured on that host
  (decision `measured-a-host-push-wakes-an-idle-session`): the event reached the session's turn
  0.1 s after the push, in a session never prompted and in one idle after a turn. The host does
  not say whether it took a push, takes none in a headless session, and takes one from a server
  that is no approved plugin only in a session started with a flag naming that server.
- `rigger setup` registers `rigger mcp` and the hook for that host (`src/cli/setup.rs:986`).

## Constraints

- No event type and no command is added. One flag is, on `rigger watch`.
- A notice names a message's id, its sender and its labels, and none of its words. A push and
  the watch's notice are the same notice.
- A notice marks nothing given. The words are handed by the hook, by `rigger say --read` or by
  the tool, once, as today, so a push the host drops loses no message.
- A push is made for each message the hook would hand the session, when it lands, and for no
  other record.
- What a push needs from a host sits behind the host interface. A host that offers none, and a
  session not started to take one, is served as today and nothing fails.
- An agent of a run is pushed nothing.
- An attached `rigger mcp` with nothing to push costs the record no more than a running watch.
- The mechanism is the builder's.

## Done when

The two criteria can be built side by side.

- [ ] In a session of a host that offers a push, started so that it takes one, a message sent
  from another clone while the session is idle wakes it with a notice, with no watch running,
  and its words are handed once at the session's next tool call or read. `rigger setup`'s
  closing words and the seat's brief say how a session is started so that it takes pushes.
- [ ] `rigger watch --notices` prints a notice for each message in place of its words, and
  everything else as `rigger watch` does.

## Out

- Handing the words in the push itself, until a host says whether it took one.
- Listing rigger as an approved channel of any host.
- A push to an agent of a run, whose headless session takes none.
- A push on any host but the one that offers it today.
