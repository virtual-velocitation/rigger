# 212: The console lists the project's runs

## Goal

A person can see only the current run, and the console's page is seven tabs that each hold one
placeholder sentence. The owner opens the console and reads what happened: every run of the
project, what each set out to do, when, and how much of it landed.

It serves "What happened?" in `docs/design/console-intent.md`: "I can open any run of the project,
not only the latest, from a list". This is the list alone.

## What exists today

- The console page (`crates/rigger-dash/src/console.html:147`) has its tabs, status line, time
  slider, command palette and theme. Every tab's body is a sentence naming a spec.
- What the page asks the server for covers the current run only (`src/cli/dashboard.rs:583`).
- A run's start is on the log with the spec it started from and its criteria
  (`crates/rigger-domain/src/run.rs:101`). Starts and landings stay on the log when a run's other
  records are moved to the archive; the list of its planned pieces may not.
- Many older starts name no spec.

## Constraints

- Everything shown is read from the record. Where the record does not hold a thing, the page says
  "not recorded" and never guesses.
- What the page already asks for is not made slower: the list is asked for by itself and reads no
  more of the log than it shows.
- It is drawn in the idiom the page already has. Exact words are the builder's.
- Times are in the reader's own zone. Text from the record is shown as text.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

- [ ] The Briefing tab of the console lists the open project's runs, latest first. Each row says
  what the run set out to do (the spec it started from, or "not recorded"), when it started, and
  how many pieces landed of how many were planned, or that the plan is not recorded.
- [ ] A project with no runs reads "no runs yet" in the place of the list, and a store that cannot
  be read says so there with its reason.

## Out

- Opening a run from the list, and the latest run's own account.
- How a run ended or stands, beyond the count.
- The old dashboard page and the other six tabs.
