# 224: A reset cleans up its own clone beside another clone's run

## Goal

Two fleets record on one record, and one of them is nearly always mid-run. `rigger reset --runs`
in a clone whose own run has landed then deletes nothing of that clone, because it counts the
other clone's live driver as its own, so landed items and their trees pile up until both fleets
happen to be idle together. Two smaller faults make the same cleanup fail quietly: a reset run
from a shell that does not name the scratch root its run used keeps a landed item it could have
deleted, and a reset given `--derived` on a server record prunes first and refuses after. A reset
cleans up its own clone whenever that clone is idle, wherever the run kept its trees, and a reset
that will refuse changes nothing.

## What exists today

- `rigger reset --runs` counts the live drivers registered for the record, and with one alive it
  judges no item (`live_writer_facts`, `live_driver_registrations`, `src/cli/hygiene.rs:965-1012`).
  The count can already be narrowed to the clone's own root (`DriversOf::ThisClone`,
  `hygiene.rs:971`); deleting landed items does not ask for that.
- What a reset does falls in two groups. Its own clone's: its items and their trees, the units of
  its own run landed by hand, its graph file, its driver's output. The shared record's: moving
  ended runs' mechanics to the archive, and deleting derived events.
- A run keeps its item's tree under the scratch root it was started with. A relaunched driver
  resolves the roots its dead driver resolved; a reset resolves them from its own shell, so with
  no root named there git refuses to delete the item's branch, which the tree still has checked
  out, and the item is reported kept.
- `--derived` runs on the embedded store only. Given with `--runs` on a server record that
  answers, the `--runs` prune runs and only then is `--derived` refused (`cmd_reset`,
  `hygiene.rs:55`), while `tests/reset_derived_compaction.rs` says the refusal comes first.

## Constraints

- What a reset does to its own clone waits only on that clone's own drivers and spawns. What it
  does to the shared record waits on every driver on the record, as today, and says which clone's
  run it waits on.
- A reset finds an item's tree where the item's run kept it, whatever the shell it is run from
  names.
- A reset given a mode it will refuse refuses before any mode changes anything.
- No command and no flag is added.
- The mechanism is the builder's.

## Done when

The three pieces can be built side by side.

- [ ] With a driver of another clone alive on the shared record and none of its own,
  `rigger reset --runs` in a clone deletes that clone's landed items with their trees and closes
  its own run's hand-landed units, moves no run's mechanics, and names the clone whose run the
  shared record waits on.
- [ ] `rigger reset --runs` from a shell that names no scratch root deletes a landed item whose
  tree is under the scratch root its run was started with.
- [ ] `rigger reset --runs --derived` on a server record that answers refuses and prunes
  nothing.

## Out

- Seeing a landing that was settled on the pull request: spec 218 records the landing.
- Shedding ended runs' mechanics from a server record: the spec for sealed blocks of ended runs.
