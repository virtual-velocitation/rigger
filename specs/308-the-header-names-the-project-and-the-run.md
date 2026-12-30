# 308: The header names the project and the run

## Goal

The console's header is the first thing a person reads, and today it is wrong on every project
but one and on every run. It says the project is `rigger` whatever folder the dashboard was
started in, and it says "no run recorded" beside a footer that reads `7/7 units . done`. A
person with two clones open cannot tell which one a page shows. The header names the project the
dashboard was started in and the run the page shows.

## What exists today

- The project selector is one fixed option: `<option value="rigger">rigger</option>`
  (`crates/rigger-dash/src/console.html:218`). No script fills it.
- The run beside it is fixed text, "no run recorded; start one with `rigger run <spec>`"
  (`console.html:219`). No script fills it. The same words stand in the footer's cursor and
  status line (`console.html:261`, `console.html:263`), and those two are overwritten once a run
  is read (`console.html:547` to `console.html:549`).
- The page reads the run at load from `/api/console/snapshot` in `readSnapshot`
  (`console.html:1245`). It uses the snapshot's `events`, `asked_before` and `head` and nothing
  else.
- The snapshot already carries the run: `run_id` and `spec` are read from the record
  (`crates/rigger-dash/src/dash.rs:3686`, `dash.rs:3687`) and sent (`dash.rs:3724`,
  `dash.rs:3725`). `run_id` is empty when no run is recorded.
- The dashboard already knows its project by the folder's name alone, for the saved copies of
  specs 305 and 306 (`src/cli/dashboard.rs:308` to `dashboard.rs:313`), and says it in the
  `X-Rigger-Project` header of those two responses (`dash.rs:4182`, read at
  `console.html:1524`).
- A saved copy hides the selector and the run (`console.html:1735`) and says its project in its
  own banner (`console.html:1731`).
- `rigger status` prints a run as `run 45426cd5-5ff`: the first twelve characters of its id.

## Constraints

- The project is named by its folder's name alone, the same name a saved copy of that project
  says it is of. Where the project is on this machine never stands in the header.
- The run's spec is written as the record holds it, a path inside the project such as
  `specs/308-the-header-names-the-project-and-the-run.md`, as the Briefing writes it.
- The selector stays one option. Listing another project, a quiet one among them, and opening
  it are spec 196's.
- The header's run is the run the footer's status line describes. The two never name
  different runs.
- A saved copy is unchanged: it hides the selector and the run, as today.
- Nothing is recorded that is not recorded today.

## Done when

- [ ] On a dashboard started in a project, the header's project selector reads the name of
  that project's folder: `rigger2` for a dashboard started in a folder named `rigger2`, and the
  name a saved copy of the same project says it is of.
- [ ] With a run recorded, the header names it in place of "no run recorded": the run's id as
  `rigger status` prints it, and the spec it was started from. A run whose start records no
  spec is named by its id with "spec not recorded". A run that starts while the page is open is
  named in the header by the time the footer's status line describes it, with no reload.
- [ ] With no run recorded, the header says "no run recorded; start one with
  `rigger run <spec>`", as today. Where the page could not read whether a run is recorded, the
  header does not say that none is: it says the run could not be read.

## Out

- Listing or opening another project, and a project that has gone quiet (spec 196).
- Naming in the header an earlier run opened from the list; the Briefing names it.
- The Fleet view and which projects it lists (spec 302).
- The banner and the views of a saved copy (specs 305 and 306).
- The old page at `/`.
