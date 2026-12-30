# 222: An ask stays open until it is answered, and two runs in one file are told

## Goal

Orchestrators that share a record talk through its messages (spec 216), and still do two things by
hand. One asks another something its own work waits on, such as whether it may merge or which of
them lands first, and must itself keep track of whether an answer came. And each learns that
another run changed the same file only at its landing, by merging on trial. An ask is a message
that stays listed as open, in every clone, until another orchestrator answers it. And rigger
itself tells the orchestrators when started pieces of two live runs name the same file.

## What exists today

- Spec 216 adds `rigger say <text>`: a message every other clone on the record is given, by its
  `rigger watch` and by its session hook. It also makes `rigger status` name each other live run
  with the files its pieces name.
- Spec 223 puts labels on a message and hands it to the clones that listen to one of them. A
  clone listens to its live run and to the files its started pieces' criteria name.
- An obligation is a `DecisionMade` carrying `owed` with an owner, a reason and what closes it.
  `rigger owed` lists it until a decision whose `supersedes` names it
  (`crates/rigger-domain/src/obligations.rs:29`, `:70`). Its id is the caller's to invent, and
  closing it takes a second record written by hand.
- Two sets of files are recorded for a piece when its radius is computed: the files its own
  criteria name, and the wider set it might touch (`crates/rigger-domain/src/metrics.rs:129-140`).
  The conductor compares the wider sets of its own run's pieces, where an empty set meets every
  other (`radii_conflict`, `metrics.rs:198`), and on this repository every pair of wider sets
  overlaps (`.rigger/workflow.yml:248-250`).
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
  closed is given as a message like any other and reopens nothing. One whose id is no ask's is
  refused, saying so, and closes nothing.
- An answer is handed to the asker's clone whatever labels it carries.
- Two pieces meet when a file is among the files both pieces' own criteria name. The wider sets
  are not compared, and a piece whose criteria name no file meets none.
- A notice that two runs meet in a file is a message rigger makes. It names both runs, their
  orchestrators, the two pieces and the files they share. Its labels are the two runs and each
  shared file, so spec 223 hands it to the two clones and to any clone that chose to listen.
- A notice is made as soon as two pieces that meet, of two live runs on the record, have both
  started, whether or not either is yet integrated in its own run. One notice is made for a
  pair of pieces, however often their files are recorded again.
- A notice stops, holds and reorders nothing.
- The mechanism is the builder's.

## Done when

The two pieces can be built side by side. Both build on spec 223.

- [ ] `rigger say --ask <text>` posts a message that `rigger owed` lists as open in every clone,
  with who asked. `rigger say --answers <id> <text>` from another clone posts the answer and the
  ask is no longer listed in any clone; from the asker's own clone it withdraws the ask.
- [ ] When started pieces of two live runs on the record have criteria that name the same file,
  both runs' clones are given one message from rigger naming the two runs, the two pieces and
  the shared files. Pieces that share only files of their wider sets, or name none, get none.

## Out

- Refusing, holding or reordering a run because its files meet another run's.
- An ask only one orchestrator may answer, and a time by which an ask must be answered.
- A fleet's agents asking or answering.
- Telling an orchestrator that another run's work landed: spec 218 records the landing.
