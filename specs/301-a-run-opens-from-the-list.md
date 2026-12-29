# 301: A run opens from the list

## Goal

The Briefing lists the project's runs and what is owed, and a row leads nowhere. The owner picks a
run and reads what happened in it: what was asked and what came of it, the story of the run in
words, and what it put on record.

It serves "What happened?" in `docs/design/console-intent.md`: "I can open any run of the project",
"For a run I first read a short account", "Then, as far down as I want, the story in order, in
words" and "I can read a run's feed".

## What exists today

- The Briefing is one file (`crates/rigger-dash/src/console/brief.html`). It draws the list of what
  is owed and the list of runs, each from a request of its own (`brief.html:44`, `brief.html:48`).
- What a view may use of the rest of the page is one list in the frame
  (`crates/rigger-dash/src/console.html:424`): the position, the selection, the notices and the
  call to the core.
- The address keeps the view and what is selected in it (`#/court/<unit>/<round>`), and the frame
  follows it when it changes in an open page (`console.html:929`).
- The list of runs is built from the record with its archive (`runs_of`,
  `crates/rigger-domain/src/run/list.rs:95`; `dash_read_runs`, `src/cli/dashboard.rs:626`) and
  served by itself (`/api/console/runs`, `crates/rigger-dash/src/dash.rs:4142`). A row holds what
  the run set out to do, when it started and its count, and no id of the run
  (`RunRowView`, `dash.rs:1391`).
- One read gives the current run's records, without the code-index entries rigger derives
  (`read_run`, `crates/rigger-domain/src/run/read.rs:72`). None gives an earlier run's by its id.
- `rigger reset --runs` moves an earlier run's checks, holds, releases and plan to the archive
  (`EPISODIC_TYPES`, `crates/rigger-domain/src/retention.rs:107`).
- An agent's progress lines are kept in a store of their own, one stream a run (`stream_of`,
  `crates/rigger-domain/src/progress.rs:43`).
- The record holds a run's start, its plan, each piece starting, landing, failing, being handed to
  a person and being resumed, each check's verdict, each review finding, each hold and release,
  and each decision. It holds no closing account of a run, no plain-words account of a piece, and
  nothing about whether a run's work is on the main line.

## Constraints

- Everything shown is read from the record, and the archive is part of the record. Where the
  record never held a thing, the page says "not recorded" and never guesses. An archive that is
  missing or cannot be read is said so beside each reading of an earlier run, whose checks, holds
  and plan are kept there.
- An open run is in the address by its full id (`#/brief/<run id>`), so a reload or a copied link
  opens the same run. An address that names no run of the project says so in the Briefing.
- Each of the three readings of an open run is asked for by itself, and one that fails says so in
  its own place with the reason while the others show.
- A request for a feed answers a bounded part of it, and the page asks for more as the reader goes
  down. Narrowing applies to the whole run's feed, not only to the part already shown.
- What the page already asks for is not made slower.
- It is drawn in the idiom the page already has. Exact words are the builder's.
- Times are in the reader's own zone. Text from the record is shown as text.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The four are built side by side: each reads the open run from the address, so each is built and
tested from an address alone and none needs another's result. All four are drawn in the Briefing.

- [ ] Each row of the Briefing's list of runs opens that run. With a run open, the Briefing shows
  that run in the place of its two lists, headed by what the run set out to do, when it started
  and its count, with a way back to the lists. A row whose run has no id on record says it
  cannot be opened.
- [ ] An open run shows a short account from the recorded facts: what was asked (the spec it
  started from, or its criteria), the pieces that were planned, and for each piece whether it
  landed and when, or where it stood last. It says "no closing account was written", and that the
  plan is not recorded where it is not.
- [ ] An open run shows its story, in order and in words, each line with its time: the plan; a
  piece starting, landing, failing, being handed to a person and being resumed; a check that
  failed; a review that rejected; a hold, with who and the reason given or "no reason given"; a
  release, with who. Routine progress is not in the story.
- [ ] An open run shows its feed: what the run recorded in the log and its archive, in order, one
  line each with its time, its kind, the piece or that it concerns the run, who recorded it
  (rigger, where no agent or person did) and the record's own words where it has them. Typing in
  the feed's box narrows it to the lines that hold the typed text, the record's words included.

## Out

- The latest run shown first without being picked, and how a run ended or stands in the list.
- A closing account, a piece's own account, and whether a run's work is on the main line: spec 218
  records them, and a later spec shows them through its reads.
- The agents' progress lines and the code-index entries rigger derives. The feed says that these
  are left out.
- Stepping through an open run's time: the three readings show what is on record now.
- A piece's change, checks, reviews and cost, and a meeting.
- The other six tabs and the old dashboard page.
