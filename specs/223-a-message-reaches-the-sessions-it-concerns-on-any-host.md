# 223: A message reaches the sessions it concerns, on any host

## Goal

Spec 216 gives every message to every clone on a record. That suits two orchestrators and fails
twenty: each message costs every session some of its context, so what a session pays grows with
everyone else's talk, most of it about work it has no part in. And only a session of one host is
handed anything unasked, by that host's hook. A message says what it is about; a session is
handed the messages about what it works on or chose to follow; every message stays readable by
any session that asks; and a session of any host takes part through the same commands and tools.

## What exists today

- Spec 216 adds `rigger say <text>`: a message with no addressee, handed to every other clone by
  its `rigger watch` and by its session hook, and listed by `rigger peers`. Its
  `rigger say --read`, with a `--json` form, prints what this clone has not been handed and marks
  it handed; the hook calls the same read.
- Records already say what they are about in two ways. A decision names the specs it governs.
  A peer record names files, and `rigger peers` ranks records by how many of the caller's files
  they name (`crates/rigger-driver/src/sidecar.rs:411`, `:693`), through one core for the command
  and the tool (`crates/rigger-dash/src/mcpserver.rs:973`).
- Each piece of a run has two sets of files recorded: the files its own criteria name, and the
  wider set it might touch (`crates/rigger-domain/src/metrics.rs:129-140`).
- A session reaches rigger in two ways that do not depend on its host: the `rigger` commands,
  and the tools `rigger mcp` serves. The hook that hands a session something unasked is
  installed for one host (`crates/rigger-driver/src/hooks.rs:361`, `src/cli/setup.rs:244`), and
  rigger starts sessions on one host (`crates/rigger-driver/src/claude_auth.rs:58`).

## Constraints

- No event type is added. A label is `<kind>:<value>` on the message's record, of six kinds:
  `topic`, a path whose parts narrow it (`topic:release/notes`); `tag`; `file`; `spec`, a spec's
  number; `run`; and `to`, an orchestrator's name.
- A message with no label is for the whole project and is handed to every clone, as spec 216
  builds it.
- A clone listens, with nothing asked of it, to `to:` the name its orchestrator carries now, to
  its live run, to that run's spec, and to each file the criteria of that run's started, unlanded
  pieces name. The wider set a piece might touch is not listened to.
- A clone also listens to each label it chose with `rigger listen`, until it ends that with
  `--stop`. What a clone chose is on the record, so it holds across sessions.
- A message is handed to a clone when one of its labels is one the clone listened to when the
  message was sent. A topic also meets every listening to a topic it lies under. A message with
  several such labels is handed over once. A clone that begins to listen later is handed nothing
  older; it finds it with `rigger peers`.
- `--stop` ends a listening the clone chose by that very label, and says which other listening
  still covers the label, if one does. For any other label it is refused, saying which of the
  clone's listenings covers it, or that none does.
- A label is made by the first message or listening that names it. Nothing is created ahead and
  nothing is removed.
- Wherever a message is shown, its labels are shown with it.
- Listening decides only what is handed over unasked. `rigger peers` lists messages in every
  clone, whatever that clone listens to, under the size budget it has today; given labels it
  lists the messages that meet any of them.
- Every act has a command with a `--json` form and the same act as a tool of `rigger mcp`: to
  post, to listen, and to take what this clone has not yet been handed, which is the read of
  spec 216.
- A message handed to a session says who sent it and is worded as that sender's own words;
  one rigger made is worded as rigger's. None is worded as the owner's.
- Who sent a message is what the sender's clone says. Nothing verifies it.
- One command is added, `rigger listen`.
- The mechanism is the builder's.

## Done when

The first criterion builds on spec 216. The second and the third each build on the first. The
fourth builds on the first and the second.

- [ ] `rigger say --about <label>`, given any number of times, posts the message with those
  labels. It is handed, by the watch and the hook of spec 216, to each other clone that
  listened to one of them when it was sent, and to no other clone, and is shown with its labels.
- [ ] `rigger listen <label>` makes the clone it is run in listen to that label, and
  `rigger listen --stop <label>` ends it. `rigger listen` alone prints what this clone listens
  to, what it chose apart from what its work gave it, and every label a message or a listening
  has named with the orchestrators that chose to listen to it. A label only a run's work gave a
  clone is listed for that clone alone.
- [ ] `rigger peers` given labels lists, in any clone, the messages that meet any of them,
  whatever that clone listens to.
- [ ] `rigger say` and `rigger listen` each have a `--json` form, and `rigger mcp` serves three
  tools that do what posting, listening and `rigger say --read` do, so a session whose host has
  no hook is given exactly what the hook would have given it, once.

## Out

- Verifying who sent a message, and keeping any message from any clone.
- A fleet's agents posting, and what each of them listens to: the next spec, on this one.
- Starting sessions on another host. This makes the space reachable from any host and starts
  none.
- Renaming or removing a label.
