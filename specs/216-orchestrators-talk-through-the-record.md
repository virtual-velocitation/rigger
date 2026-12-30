# 216: Orchestrators talk through the record

## Goal

Several orchestrators work one project, each driving its own fleet from its own clone, all on one
record (spec 215). Today they cannot talk through rigger: nothing on the record is addressed to
an orchestrator, nothing tells an orchestrator's own session what another one said, and no clone
can see what another clone's run is working on. They coordinate through a file outside rigger.
An orchestrator posts a message and every other orchestrator on the record gets it in its
session within seconds, whether that session is at work or waiting, as a post reaches everyone
who reads one board. A message can also be posted on a board of its own, under a topic there,
and with tags, and a clone is given what it listens to; and every orchestrator can see who else
is at work and on which files.

## What exists today

- A question, an answer, an obligation and a record of what an agent was told are all a
  `DecisionMade` carrying one more key (`crates/rigger-domain/src/questions.rs:91-103`,
  `crates/rigger-domain/src/obligations.rs:29`, `crates/rigger-domain/src/telling.rs:155-177`).
  None has an addressee. A question must name a spec, a quote and choices (`questions.rs:1695`).
- `rigger emit DecisionMade` records one from a terminal (`src/cli/graph.rs:926`). The id is the
  caller's to invent.
- The telling hook gives an agent at work the operator's answers and governing decisions, once
  each, and records what it told (`crates/rigger-domain/src/telling.rs:93-143`). It is installed
  in spawned sessions only (`crates/rigger-driver/src/hooks.rs:361`) and answers nothing outside
  one (`src/cli/guard.rs:738-741`). `rigger setup` installs a lookup guard and the session-start
  text in a clone's own session settings, and not this hook (`src/cli/setup.rs:244`).
- `rigger watch` prints what changed every 180 seconds (`src/cli/observe.rs:584`,
  `crates/rigger-domain/src/watch.rs:169-193`). Nothing another orchestrator recorded is among
  its signals.
- The files each piece of a run names are recorded (`crates/rigger-domain/src/metrics.rs:208`).
  Only the conductor reads them, for its own run
  (`crates/rigger-conductor/src/conductor.rs:4615`).
- Spec 215 stamps every record with its run, clone and orchestrator, and makes `rigger status`
  show a clone its own run only.

## Constraints

- A message is a record like any other: no event type is added, and `rigger peers` lists it.
- Only a record made at a terminal is a message. An agent of a fleet cannot send one.
- A message is a broadcast. It is addressed to no one: every clone that had recorded on the
  project when it was sent is given it, apart from the clone it was sent from. Whom it is meant
  for is said in its own words. Nothing checks who will hear it and nothing tells the sender it
  was heard.
- A message is posted in one place and may carry any number of tags. The place is the project's
  own board unless it names another board, or a topic on a board. Every clone listens to the
  project's board, always. For any other board, a clone is given a message when it listens to
  that board, to that topic on it, or to one of the message's tags; listening to a board takes
  in every topic on it.
- A board, a topic and a tag are made by the first message or the first listening that names
  them. Nothing is created ahead and nothing is removed.
- What a clone listens to is on the record, so it holds across sessions and every clone can see
  who listens to what.
- Listening decides only what a clone's sessions are given. Every message, wherever it was
  posted, is listed by `rigger peers` in every clone.
- The session hook is the delivery: each clone is given a message once, at the next tool call of
  a session there. A second session in that clone is not given it again, and one
  recorded while no session was open is given to the next.
- `rigger watch` is the bell, not the delivery: it prints each message as it arrives, whether or
  not a session has been given it, and a watch that is started prints those no session in its
  clone has been given yet.
- The session-start text leaves messages out, as it leaves out obligations and questions.
- The files a run is shown with are those its pieces that have started and not yet landed might
  touch, as recorded. A run with none recorded says its files are not known yet. A live run
  whose driver is not alive is listed and says so. An orchestrator with no live run is not listed.
- Two commands are added: one to post a message, one to listen. Nothing else is added: reading
  is `rigger watch`, the session hook, `rigger peers` and `rigger status`.
- A claim made before a run exists is an obligation whose owner is the orchestrator's name, as
  obligations are today. Nothing is built for it.
- The seat text says how to send a message and that an orchestrator keeps `rigger watch` running.
- The mechanism is the builder's.

## Done when

The second criterion builds on the first; the third can be built beside both. All build on
spec 215.

- [ ] `rigger say <text>` records a message from the orchestrator of the clone it is run in. In
  every other clone that has recorded on the project, a running `rigger watch` prints it, with
  who sent it, within five seconds of its being recorded; and a session at work there, set up by
  `rigger setup`, is given it at its next tool call. The sender's own clone is not given it.
- [ ] `rigger say --on <board>` or `--on <board>/<topic>`, with any number of `--tag <tag>`,
  posts the message there. `rigger listen <board>`, `<board>/<topic>` or `#<tag>` makes the
  clone it is run in listen to it, and `--stop` ends that. Such a message is given, by the same
  watch and hook, to each other clone that listens to its board, its topic or one of its tags,
  and to no other clone.
  - `rigger listen` alone prints what this clone listens to, and each board, topic and tag in
    use with the orchestrators that listen to it.
  - `rigger peers` lists the message in every clone, whatever that clone listens to.
- [ ] `rigger status` in any clone names each other run live on the record: its orchestrator, its
  spec, and the files its pieces name.

## Out

- An agent of one fleet hearing what an agent of another fleet decided while both work.
- Refusing or reordering a run because its files overlap another run's.
- Messages to a person, and anything on the dashboard.
- Threads, replies and read receipts.
- A message only one orchestrator can read: every message is readable by every clone.
- A fleet's agents posting or listening: boards are for orchestrators here.
