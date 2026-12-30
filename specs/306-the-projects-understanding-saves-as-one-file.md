# 306: The project's understanding saves as one file

## Goal

Someone taking over a project has nothing to read but a running dashboard on the owner's
machine. The owner saves the project's understanding as one file and hands it on: it opens in a
browser with no server and no network and shows what the project is, what it has learned, what
it has run and what it owes.

It serves "Can I keep it, hand it on, and come back to it?" in `docs/design/console-intent.md`:
"I can save the project's understanding the same way: the account of the system, the map, the
accounts of its parts and the project's memory", "the list of runs with their short accounts
and doubts, what is owed", "as one file to hand to someone taking over".

## What exists today

- A run saves as one file (spec 305). The dashboard makes it: the console's page with its core,
  its fonts and the answers of that run's routes inside it (`saved_copy`,
  `crates/rigger-dash/src/dash.rs:3695`), served at `/api/console/run/file` (`dash.rs:4929`).
- In a saved copy the page answers what it asks from what the file holds, and says of the rest
  that it "is not in this copy" (`heldAnswer`, `crates/rigger-dash/src/console.html:1163`). A
  copy holds answers about its one run and nothing else.
- Every view of a copy says "A saved copy of a run of" its project, when it was saved, what it
  holds and that nobody checked it (`sayCopy`, `console.html:1663`). The palette offers "Save
  the open run" (`console.html:1558`).
- The project's understanding is on the page as answers of the dashboard: the list of runs
  (`/api/console/runs`, `dash.rs:4977`), what is owed (`/api/console/owed`, `dash.rs:4980`), the
  system's account (`/api/console/system`, `dash.rs:4982`), the memory (`/api/console/memory`,
  `dash.rs:5002`), a record (`/api/console/memory/record`, `dash.rs:5005`) and the map
  (`/api/console/groups`, `dash.rs:5016`).
- The dashboard narrows the memory by kind, run and part of the code as the address asks
  (`MemoryAsked::of`, `dash.rs:5003`).
- A record is a part's when a place it names is the part or inside it: the part's id followed
  by `::` or `/`, or by `.` after a definition (`is_within`,
  `crates/rigger-domain/src/contextgraph/query.rs:216`). The graph also writes a section of a
  document and a rationale line as a file's id followed by `#` (`docs/d.md#why`,
  `src/a.rs#L2`), which that rule does not take: a record that names only such a place is not
  among its file's records.
- Nothing records the goals waiting, a meeting, the work in flight that is not merged, or what
  the owner put off, refused or never answered.

## Constraints

- The file holds what the dashboard answers on the day of saving, exactly as answered, and
  nothing else. The words of a record are in it as the page shows them, with nothing masked.
- The file is whole in itself: opened from a folder, it asks no server and no network for
  anything.
- A saved copy cannot act: nothing in it writes, asks a server, or reads as happening now.
- It is made and drawn the way a run's copy is: one kind of saved copy, not a second page.
  Exact words are the builder's, but for the sentences this spec quotes.
- A run's saved copy stays as it is.
- What the page already asks for is not made slower, and saving does not stop the dashboard
  answering while the file is made.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The first is built first: it makes the file and says how large it is. The second is the asking,
and it hands over what the first makes. The third changes one rule and needs neither.

- [ ] The project's understanding is made into one file, and the making says how large the
  file is. Opened from a folder with no server and no network, the file shows what the page
  showed on the day of saving: the system's account, the map as the Knowledge view first draws
  it (its first reading, tests left out, no group opened), the memory with its records in force
  and its historical ones, the page of every record the memory lists, the list of runs as the
  page lists them, and what is owed. Every view says it is "A saved
  copy of the understanding of" its project, named by the name of its folder alone, and when it
  was saved. Ages are fixed at the time of saving, and the file says what kinds of content it
  holds and that nobody checked it for secrets. What needs the dashboard says so in a sentence:
  narrowing the memory, another reading of the map, its tests, opening a group of it, its words
  box, and every command that would act. An address
  inside the file opens there, as on the page. One that names what the file does not hold (a
  run, a part of the code) names it and says "not in this copy".
- [ ] The palette offers to save the project's understanding, with or without a run open.
  Asking tells the owner, before any file is handed over, how large the file is and what kinds
  of content it holds, naming the list of runs and what is owed among them, "nobody has checked
  this for secrets", "the words of every record are saved as recorded, with nothing masked",
  and that those words can hold paths on this machine. The owner accepts or cancels. Accepting
  gives the one file the first criterion makes, named for the project and the day; cancelling
  gives nothing.
- [ ] A record that names only a section of a document (`docs/d.md#why`) or a rationale line
  (`src/a.rs#L2`) is among the records of that file: on the file's page, and in the memory's
  list narrowed to the file's path or to a folder above it. The `#` counts after a file alone:
  a name that only begins as the file's does is another part.

## Out

- The accounts of the parts: a file holding the page of every part of the code is too large to
  hand on. A part's address in the copy says "not in this copy".
- The runs themselves, a run's short account among them: each saves as its own file (spec 305).
- A run's doubts, and whether a run in the list had ended: nothing records them, and the list
  stands as the dashboard answers it.
- The map's other readings, its tests and the parts of a group: each is another answer of the
  dashboard, and together they are too large to hand on.
- The goals waiting, the meetings held on them, the work in flight that is not merged, and what
  the owner put off, refused or never answered: nothing records them.
- What the owner last asked for and what came of it, beyond the list of runs.
- The owner's name in a saved copy: nothing records who the owner is.
- Checking a file for secrets, and masking anything in the words of a record.
- The old page and its export.
