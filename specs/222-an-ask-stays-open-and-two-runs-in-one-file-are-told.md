# 222: An ask stays open until it is answered, and two runs in one file are told

## Goal

Orchestrators that share a record talk through its messages (spec 216), and still do two things by
hand. One asks another something its own work waits on, such as whether it may merge or which of
them lands first, and must itself keep track of whether an answer came. And each learns that
another run changed the same file only at its landing, by merging on trial. An ask is a message
that stays listed as open, in every clone, until another orchestrator answers it. And rigger
itself tells the orchestrators when a piece starts on a file that a piece of another live run
has named.

## What exists today

- Spec 216 adds `rigger say <text>`: a message every other clone on the record is given, by its
  `rigger watch` and by its session hook. It also makes `rigger status` name each other live run
  with the files its pieces name.
- An obligation is a `DecisionMade` carrying `owed` with an owner, a reason and what closes it.
  `rigger owed` lists it until a decision whose `supersedes` names it
  (`crates/rigger-domain/src/obligations.rs:29`, `:70`). Its id is the caller's to invent, and
  closing it takes a second record written by hand.
- The files a piece names are recorded when its radius is computed
  (`crates/rigger-domain/src/metrics.rs:140`, `:211`). One rule says whether two pieces' files
  meet (`radii_conflict`, `metrics.rs:198`). Only the conductor asks it, of the pieces of its own
  run (`crates/rigger-conductor/src/conductor.rs:11763`).
- A record rigger itself makes, with no agent and no person behind it, says so
  (`crates/rigger-domain/src/run/stamp.rs`, `META_RIGGERS_OWN`).

## Constraints

- No event type and no command is added. An ask and an answer are messages, sent with two flags
  of `rigger say`.
- An ask is also an obligation: `rigger owed` lists it in every clone, with who asked and its
  words, until it is answered. rigger gives the ask its id and prints it, and the watch and the
  hook show that id with the message.
- An answer names the ask it answers and closes it. Any orchestrator but the asker may answer,
  and the asker may withdraw its own ask the same way. An answer to an ask that is already
  closed is given as a message like any other and reopens nothing.
- A notice that two runs meet in a file is a message rigger makes. It names both runs, their
  orchestrators, the two pieces and the files they share, and each of the two clones is given
  it. The files meet by the one rule that exists.
- A notice is made when a piece's files are recorded and a piece of another live run on the
  record, started and not yet landed, names one of them. One notice is made for a pair of
  pieces, however often their files are recorded again.
- A notice stops, holds and reorders nothing.
- The mechanism is the builder's.

## Done when

The two pieces can be built side by side. Both build on spec 216.

- [ ] `rigger say --ask <text>` posts a message that `rigger owed` lists as open in every clone,
  with who asked. `rigger say --answers <id> <text>` from another clone posts the answer and the
  ask is no longer listed in any clone; from the asker's own clone it withdraws the ask.
- [ ] When a piece of one live run has its files recorded and a started, unlanded piece of
  another live run on the record names one of them, both runs' clones are given one message from
  rigger naming the two runs, the two pieces and the shared files.

## Out

- Refusing, holding or reordering a run because its files meet another run's.
- An ask for one orchestrator alone, and a time by which an ask must be answered.
- A fleet's agents asking or answering.
- Telling an orchestrator that another run's work landed: spec 218 records the landing.
