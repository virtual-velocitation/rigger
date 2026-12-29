# 213: The console lists what is owed

## Goal

What is still owed across the project's runs can be read only at a terminal, with `rigger owed`.
The owner opens the console and reads each thing someone recorded as owed, by whom, why, and what
closes it.

It serves "What happened?" in `docs/design/console-intent.md`: "One place lists what is still owed
across all runs: each thing someone recorded as owed, by whom and why, until a later record closes
it."

## What exists today

- One fold gives the open obligations, oldest first, each with its owner, its reason, what closes
  it and its age (`open`, `crates/rigger-domain/src/obligations.rs:68`). `rigger owed` prints them,
  with the age past which one is overdue.
- The console page (`crates/rigger-dash/src/console.html`) shows none of it, and what the page
  asks the server for covers the current run only (`src/cli/dashboard.rs:583`).

## Constraints

- The page and `rigger owed` say the same things about the same obligations: one fold, no second
  reckoning.
- What the page already asks for is not made slower: the list is asked for by itself.
- It is drawn in the idiom the page already has. Exact words are the builder's.
- Times are in the reader's own zone. Text from the record is shown as text.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

- [ ] The Briefing tab of the console lists each open obligation, oldest first: what is owed, by
  whom, why, what closes it, how long it has been open, and whether it is overdue.
- [ ] With nothing owed the place of the list reads "nothing owed", and a store that cannot be
  read says so there with its reason.

## Out

- Closing an obligation from the page.
- Open questions about a spec, which `rigger owed` also prints.
- The old dashboard page and the other six tabs.
