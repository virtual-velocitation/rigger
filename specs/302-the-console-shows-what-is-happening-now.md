# 302: The console shows what is happening now

Spec 324 replaces this spec's table of agents at work with a list of every agent of the run.

## Goal

Three of the console's views hold one placeholder sentence, and the page never says whether
anything needs the owner. The owner opens the console while a run is going and reads what it is
doing, who is at work, which projects are live on the machine, and whether anything needs them.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: "First
I see 'nothing needs you', or what does" and "I can see a live run drawn as the workflow the
project declared, with each piece of work in its place".

## What exists today

- The Theater, Fleet and Agents views are one file each with one sentence
  (`crates/rigger-dash/src/console/theater.html`, `fleet.html`, `agents.html`).
- What a view may use of the rest of the page is one list in the frame
  (`crates/rigger-dash/src/console.html:424`).
- The page's core already works out what needs a person at the position shown (`dock`,
  `crates/rigger-console/src/console/mod.rs:107`) and answers it with each fold and by name
  (`crates/console-core/src/lib.rs:373`). The page draws none of it. `rigger status` prints the
  same list under "needs you".
- The core has no reading of a run as its workflow: asked for the theater it answers "not yet
  available" (`op_view`, `crates/console-core/src/lib.rs:365`).
- No run records the workflow it started with: its start holds a hash of it. The project's
  workflow as it stands is read from its file (`load_project_workflow`,
  `crates/rigger-config-files/src/config_store.rs:285`): stages, each naming the stages it needs
  first, one of them fanning out into the run's pieces (`Stage`,
  `crates/rigger-domain/src/config.rs:1020`). The page is given none of it.
- What the page is given of a run holds its events, its agents' progress lines and their signs of
  life (`ConsoleSnapshotView`, `crates/rigger-dash/src/dash.rs:1360`).
- `rigger status` says what each agent is doing from one fold (`consolidate`,
  `crates/rigger-domain/src/progress.rs:702`), and the old page's data carries its answer
  (`StateView`, `dash.rs:1005`).
- The server lists the projects with a live rigger on this machine (`/api/instances`,
  `dash.rs:3665`), each with its name, its folder, its store and when it was last heard from
  (`Instance`, `crates/rigger-store-sqlite/src/registry.rs:106`). Nothing lists every project
  rigger was set up in.

## Constraints

- Everything shown is read from the record or from what rigger already works out. Where the
  record never held a thing, the page says "not recorded" and never guesses.
- A state is said in the words `rigger status` uses for it.
- Each view asks for its own data and uses only what the frame's list gives it. One that fails
  says so in its own place while the rest works.
- What the page already asks for is not made slower.
- It is drawn in the idiom the page already has. Exact words are the builder's.
- Times are in the reader's own zone. Text from the record is shown as text.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The four are built side by side: each is drawn in a file of its own (the Theater's, the frame's,
the Fleet's and the Agents'), and none needs another's result.

- [ ] The Theater draws the open project's current run in the workflow the project declares
  today: its stages in the order their needs give, a piece named for a stage that runs once in
  that stage, and every other piece in the stage that fans out, each with its state and its
  attempt, a planned piece that has not started among them. It says that the run's own workflow
  was not recorded and that the project's is drawn as it stands today. It follows the position
  the slider shows. With no run it says so, and where the project's workflow cannot be read it
  says so with the reason and lists the pieces with their states.
- [ ] On every view the page says "nothing needs you", or lists what needs a person now: the same
  things `rigger status` lists under "needs you", each with its piece and its words. It shows
  what needs a person now even while the slider is stepped back.
- [ ] The Fleet lists the projects with a live rigger on this machine: each with its name, its
  folder, the store it is read from and when it was last heard from, the open project marked.
  It says that a project not heard from in the last fifteen minutes is not listed.
- [ ] The Agents view lists the agents at work now in the open project's current run: each with
  its piece, its role, what it last reported doing and when, and its sign of life, as
  `rigger status` says them. With none at work it says so. It shows the present whatever the
  slider shows, and says so.

## Out

- Acting from the page: answering, releasing a hold, granting attempts, holding a run.
- Who has a matter, the allowed times, "not now", and the count from before this was recorded.
- Where the page lands when opened, and opening another project from the Fleet.
- What a run cost, when it will finish, and the goals that are waiting.
- A run with no sign of life, and finished work not found on the main line.
- Recording the workflow a run started with, and the steps a piece goes through inside a stage.
- The Courtroom, the Knowledge and the Plan views, and the old dashboard page.
