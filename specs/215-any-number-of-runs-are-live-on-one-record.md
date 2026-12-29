# 215: Any number of runs are live on one record

## Goal

One orchestrator drives one run, and rigger assumes that run is the only one alive on the
project's record. The owner is adding more orchestrators, each driving its own fleet from its own
clone of the repository, all on one record, so that every decision, question and obligation is
shared. Today a second live run on a record is read by the first run's driver as its own. Any
number of runs are live on one record, and none reads or disturbs another.

## What exists today

- "The current run" is every record after the last `RunStarted` (`current_run`,
  `crates/rigger-domain/src/run.rs:268`), read through two reads
  (`crates/rigger-domain/src/run/read.rs:90`, `:172`). About 150 places use it.
- A run's id is stamped on some of what it appends
  (`crates/rigger-conductor/src/conductor/events.rs:86`). An agent's result, a hold, a release, a
  finding and a proposed piece carry none, and a result is matched to its agent by a spawn id
  that repeats across runs (`crates/rigger-domain/src/spawn.rs:1160`).
- Several places split the record into runs by position: `crates/rigger-domain/src/run.rs:287`
  and `:409`, the sweep that sets a unit branch aside as another run's
  (`crates/rigger-conductor/src/conductor.rs:10898`), the stats, the list of runs and
  `rigger reset --runs`.
- Each clone has its own local record. Only the server store can be shared
  (`.rigger/store.conn`, `src/cli/mod.rs:801`). A record with no agent stamp is "the operator",
  whichever orchestrator wrote it.
- One driver per clone is already enforced, by the step lock.

## Constraints

- One clone drives at most one run at a time, as today. A clone's own run is the newest run
  started from that clone.
- A run is live from its start until it is done or its clone starts another run. A run whose
  driver has died is still live: its clone can resume it.
- A record from before this work carries no stamp and is read as it is read today.
- What is shared stays shared: a decision, a lesson, a finding, a question, an answer and an
  obligation recorded in one run are readable from every clone, as the project's.
- Nothing here is specific to the local store. The same binary is safe on the server store across
  machines.
- An orchestrator's name comes from the environment (`RIGGER_ORCHESTRATOR`), else from the clone's
  directory name.
- No event type, command or flag is added. One setting is allowed: what the last criterion needs
  to name a local record.
- The mechanism is the builder's.

## Done when

The first piece lands first. The second and third each build on it and not on each other. The
fourth changes only how a record is named, and lands last.

- [ ] Everything a run appends says which run it belongs to, which clone started that run and
  which orchestrator's it is: an agent's result, a hold, a release, a finding and a proposed piece
  included. A record made at a terminal says which orchestrator made it.
- [ ] With two runs live on one record, each clone's driver, its agents with their hooks and
  tools, `rigger status`, `rigger hold` and `rigger release` see and act on that clone's own run
  only.
  - An agent's result is never taken for another run's agent of the same name.
  - A second run of a spec that another live run is building is refused, naming that run.
- [ ] With two runs live on one record, what is worked out for a run is worked out from the
  records that run appended, not from their place in the record: the list of runs, `rigger stats`,
  the sweep that sets a unit branch aside as another run's, and `rigger reset --runs`, which from
  any clone moves nothing that belongs to a live run.
- [ ] Several clones on one machine can name one local record, and its archive stays beside it.
  - Two clones that would share one scratch root are refused, naming both.

## Out

- Messages addressed between orchestrators, what each run has claimed, and telling an
  orchestrator's own session: spec 216.
- Choosing a run on the dashboard.
- Moving an existing local record onto a server.
