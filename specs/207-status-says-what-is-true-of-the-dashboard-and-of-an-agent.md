# 207: Status says what is true of the dashboard and of an agent

## Goal

Two lines `rigger status` prints are wrong in ordinary use. After a run ends it still gives the
dashboard's address though nothing answers there, and for the first minutes of every agent's work
it shows a line of raw debug text as what the agent is doing. Both lines say what is true.

## What exists today

- With no dashboard process and nothing listening on the recorded port, `rigger status` prints
  `dashboard: http://127.0.0.1:7420/` and `rigger status --json` reports `"status": "serving"`
  (`src/cli/observe.rs:115`, `:148`). Seen on 2026-12-28 after a run's driver had ended.
- A session's first progress note is written as `mcp servers: {servers:?}`
  (`crates/rigger-driver/src/driver/claude_code.rs:921`), so status shows
  `doing: mcp servers: [Object {"name": String("rigger"), ...}]` until the agent reports something
  itself.

## Constraints

- No event type is added (`.rigger/gates/content.sh:27`).
- The mechanism is the builder's.

## Done when

The two pieces do not need each other.

- [ ] Status gives the dashboard's address only while something answers there.
  - With nothing listening on the recorded address, `rigger status` and `rigger status --json` say
    the dashboard is not serving, as they already do for a dead pid.
  - With a dashboard answering, both print what they print today.
- [ ] An agent that has reported nothing yet reads as starting, not as debug text.
  - Until an agent's first own report, status and the dashboard show that it is starting. No surface
    shows the `mcp servers:` line as what an agent is doing.
  - Which helper servers a session connected to stays readable in the run's record for whoever
    looks for it.

## Out

- Restarting a dashboard that is not serving.
- The wording of an agent's own reports.
