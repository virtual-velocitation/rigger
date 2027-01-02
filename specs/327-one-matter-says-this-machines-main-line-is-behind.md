# 327 - One matter says this machine's main line is behind

## Goal

On 2027-01-02 a run finished in a clone whose own `main` was behind the remote's. `rigger status` and
the console said that nothing needed a person, and neither said that the finished work could not be
told merged or not. `git fetch origin main` changed nothing, since the run's base was the clone's own
`main`. "Ready to merge" appeared only after `git pull --ff-only origin main`. With several clones
landing all day, a clone's `main` is nearly always behind.

The approved design (`docs/design/console-intent.md`, lines 288-290 and 434-438) decides the case.
Such a run reads "cannot tell yet, last updated" and when, and is no matter of its own. If nobody
brings the main line up to date, that is one matter for the whole project, the owner's after the long
time. Spec 322 left that matter out. This spec builds it.

## What exists today

Line numbers are of main at `f03c53c95`.

- `matters::of` answers one run's matters (`crates/rigger-domain/src/matters.rs:204`).
  `ready_to_merge` (`:349`) withholds a run handed over by a pull request until its base was brought
  up to date at or after the run finished (`is_told`, `:357`). Nothing says that it does.
- `landing_line` (`src/cli/observe.rs:696`) says "cannot tell yet" only for `Shown::CannotTell`. Of a
  run whose base is older than its finish it says "not found on the main line".
- `last_brought_up_to_date` (`crates/rigger-worktree/src/worktree.rs:1662`) answers when a clone's
  base was last brought up to date, from git's own records.
- `rigger watch` finds every done run whose landing is not on record: `read_awaited`
  (`crates/rigger-domain/src/run/landing.rs:433`), then `is_done` over the log and its archive, in
  `Landings::record_found` (`src/cli/merged.rs:221`).
- The stream sends the current run's matters (`serve_console_stream`,
  `crates/rigger-servers/src/dash.rs:6513`), every 5 s at most and on change. A page that is sent a
  kind it does not know drops the whole frame (`matterItem`, `keepMatters`,
  `crates/rigger-servers/src/console.html:670`, `:763`).

## Design

**When a run can be told.** A run finished when its last piece landed or its last gate at the end
passed, whichever is later: the `since` of its ready-to-merge matter. It can be told when it is not
handed over by a pull request, or when its base was brought up to date in this clone at or after
that moment. This is spec 322's rule, its comparison with the finish unchanged, moved into one
function that every reader calls. No run is ready to merge until it can be told.

**When a base was brought up to date.** One reading of the time changes. Today
`last_brought_up_to_date` counts a fetch only where it found the very commit the base is at, so a
base with a commit of its own that the remote lacks is never told, though its command succeeds. A
fetch counts where it found a commit the base holds (`in_history`): such a base has all the remote
had. A base that is behind what was fetched, or that has a commit of its own while the remote has a
new one too, keeps the time of its own last move, as today. `ready_to_merge`, the landing line and
the matter all take the time from that one function, so all three agree.

**Which runs are counted.** Each run that this clone started (`is_from`), that is done, that has no
landing on record, whose base names a branch this clone holds, and that cannot be told. Of those, one
whose work git shows on its base, or that left nothing to land, is not counted. The current run
counts as any other does, and a finished run goes on counting once a later one starts.

- `Shown::NotThere` and `Shown::CannotTell` both count, while the base is older than the finish. With
  a base brought up to date since, neither does: updating it again tells nothing more.
- With no remote the base is this machine's only main line, so every run can be told and there is no
  matter.
- Three answers of git are kept apart. Where git kept no record of the base being brought up to
  date, the run counts and its time is not known. Where the base names no branch this clone holds,
  which is asked apart from the time, the run is not counted. Where the read of the base itself
  fails, nothing is counted and the reason is said, as below. A run whose work git cannot judge
  still counts, as `Shown::CannotTell`.

**The matter.** There is at most one in a clone, whatever its runs' bases.

| Part | Value |
|---|---|
| what it is about | each base that is behind, by name: its name, when it was last brought up to date, or that git kept no record of it, and how many finished runs wait on it |
| `since` | when the earliest of the counted runs finished |
| who has it | the orchestrator, from the start: a third value of `Who`, which `rigger status`, `--json` and the dock each say in their own form |
| the owner's | from `since` plus the long allowed time |
| commands | for each base, what brings it up to date |
| ends | when no run is counted: each base was brought up to date, or the landings are on record |

- The time runs from the earliest finish, not from the last update. A base last updated on Tuesday
  troubles nobody until a run finishes on Friday.
- A base brought up to date after some runs finished and before others leaves the later ones
  counted, from the earliest of those.
- Both times are sent as times, never inside a sentence.
- The design gives the orchestrator this job outright, so no record of taking the matter is needed
  for it to have it.
- Nothing is recorded, so a matter that ended can come back. A fetch that found nothing new leaves
  its time in `FETCH_HEAD` alone, and a later fetch of another branch in that tree writes over it.
  The run then counts again from its own finish, and the matter may be the owner's at once. Running
  the command again ends it.

**The command.** It touches no file a person is changing, and no `git switch` is offered.

| The base | The command |
|---|---|
| a remote's branch, `origin/main` | `git fetch origin main` |
| a branch of the clone's own that follows a remote's and is checked out nowhere | `git fetch origin main:main` |
| the same, checked out in the main checkout or a linked tree | `git -C <path> pull --ff-only origin main`, with the path of the tree that has it checked out, in both cases |
| a branch that follows no remote's | none; the matter's caution says so, and that giving the branch a remote's branch to follow gives the matter its command |

The remote and the branch are those git names, never a fixed `origin` or `main`, and the time and
the command take them from one reading, lifted out of `last_brought_up_to_date`. The pull names its
tree, so it acts on the base wherever it is pasted. It leaves edited files as they are, and git
refuses it whole where it would write one of them. rigger runs none of these itself.

**Where it is read.** In `rigger status` and in the dock beside every view, after the current run's
matters, whatever that run is and however it stands. It is the clone's: another clone's run is that
clone's to tell, in its own status and its own dash. Like every matter it is of now wherever the
slider is, and a saved copy has none.

**What it costs.** Nothing is recorded: the log, git and the clock answer each time. The base's time
is asked once for each base, and git is asked of a run only where that time leaves it untold. The dash
holds what it read, for all its streams, as it does for the current run since spec 242: the runs
still awaited and the done records read so far, going on from the last record it read, and the
archive until the archive changes. Only a read that succeeded is held. One that failed is made again
at the next look, whether or not anything was recorded since.

**When it cannot be looked for.** Where the log, its archive or git cannot be read, `rigger status`
and the dock say why instead of saying that nothing needs a person. The run's own matters are still
listed. `--json` says it on stderr.

## Constraints

- One function decides whether a run can be told, and one answers the matter. Neither reads a clock,
  a file or git itself.
- `matters::of`, `rigger status --line` and what `rigger watch` records answer as today.
- No new event type, allowed time, limit or dependency. `docs/design/console-intent.md` is not edited.
- No test asserts a sentence. What a unit test holds is not tested again through the command or page.
- Hyphens, never em dashes. Every gate green.

## Done when

Landing order: 1, 2, 3, 4.

- [ ] **1. A finished run that cannot be told reads "cannot tell yet".** `rigger status` says so of
  the clone's current run, with when its base was last brought up to date, wherever `ready_to_merge`
  withholds its matter for that reason, and both ask one function (`landing_line`, `ready_to_merge`).
  This criterion OWNS that function in `crates/rigger-domain/src/matters.rs`, the landing line, and
  which fetch `last_brought_up_to_date` counts (`in_history`); the matter for the whole project is
  criterion 2's, NOT this one's. The table test of `ready_to_merge` stays as it is and holds the
  rule. The table of `last_brought_up_to_date` gains a base with a commit of its own: fetched while
  the remote has nothing new, its time is the fetch's; fetched while the remote has a new commit too,
  it is the base's own last move. The test in `tests/console_status_periphery.rs` of a run handed
  over by a pull request finds the line of `Shown::CannotTell` before the fetch and that of
  `Shown::NotThere` after it.
- [ ] **2. `rigger status` lists one matter for a main line that is behind.** It stands, as Design's
  tables say, beside the current run's matters in the readable form and in `--json`, or the status
  says why it could not be looked for (`Kind`, `About`, `status_over`, `record_found`,
  `read_awaited`). It lands as one piece, because the rule, the reading and the command have no
  caller but the status. This criterion OWNS all three, the third value of `Who` with its words in
  `Matter::lines`, the one reading of a base's remote and branch, and the matter's words; the stream
  and the page are criterion 3's, NOT this one's.
  - A table test in `crates/rigger-domain/src/matters.rs` holds the matter for no run, one, two on
    one base finished on either side of its update, two bases, a base with no time known, work found
    on its base, nothing to land, `CannotTell` on either side of the update, and no remote; that the
    orchestrator has it until its moment, and that it is the owner's exactly from it.
  - A test in `src/cli/merged.rs` runs the command of each row of Design's table, over a base named
    `trunk` that follows `upstream/main`, from a linked tree on another branch that has no commit of
    its own and has an edited file. It finds the base at the remote's commit, and that tree's branch
    and files as they were. For a checked-out base, the base's own tree also has an edited file that
    the incoming commits do not touch, and it still holds the edit afterwards. For the base that follows no remote's branch it finds no command, gives
    the branch one to follow, and runs the command the matter then has.
  - A test in `tests/console_status_periphery.rs` holds the count over a finished run, a later run
    that is going, a finished run of another clone, one whose landing is on record and one whose
    base's branch is gone; that the command ends the matter; and, each saying why, an archive that
    cannot be read and git failing on the base's own read.
- [ ] **3. The console's dock shows that matter beside every view.** The `matters` frame carries it
  after the current run's own, or why it could not be looked for, and the page draws it with its
  times through `whenText` and its commands as text to copy (`dash_matters`, `serve_console_stream`,
  `matterItem`, `aboutMatter`, `keepNeeds`). This criterion OWNS the frame, the reading the dash
  holds and the page's words; what the matter says is criterion 2's, NOT this one's. The test in
  `tests/console_needs_you_periphery.rs` of a pull request finds the stream saying what `--json` says
  before and after the fetch. The test there of what is drawn gains the new kind, as the
  orchestrator's and as the owner's, with a base whose time is not known, and a frame that says why
  it could not be looked for; it stays drawn as the current run changes. A test over the dash itself
  finds a run that finishes while a page is open counted, and over an archive that cannot be read the
  stream saying why, then the matter once the archive can be read, with nothing recorded between.
- [ ] **4. The documents say it.** `docs/architecture-addendum-mission-control.md` (the `matters`
  frame and the dock), `docs/architecture.md` (what status tells of a landing),
  `docs/handbook/tools-and-context.md` (whose job the update is, and the command) and
  `docs/handbook/authoring-loops.md` (what `allowed_time_long` covers) describe what is built, and the
  line under Out in `specs/322-a-run-that-stopped-or-finished-is-a-matter-with-who-has-it.md` names
  this spec. This criterion OWNS those passages and is wording only: the reviewer reads it, and no
  test does.

## Out

- rigger bringing the main line up to date itself.
- A record of an orchestrator taking, renewing or handing over a matter. None exists, as spec 322
  says; this matter is the orchestrator's by the design, with no record.
- A run git still cannot tell of once its base was brought up to date. It reads "cannot tell yet",
  and its landing is recorded by hand.
- A run whose base names no branch this clone holds.
- A main line that is behind while no finished run waits on it.
- The hand-over that `rigger status` and the Briefing print of a finished run, which spec 322 keeps.
- The matters of a project attached from another project's dash.

## Notes

- `read_awaited` already leaves out a run from before landings were recorded, one whose base is an
  item and one whose landing is on record. The part of `record_found` that finds done runs is
  lifted and called by both, for this clone's runs here and for every clone's there.
- After 2 and before 3 the stream lacks the matter `--json` has. Criterion 2 compares the two without
  it in the stream's test of a pull request, and criterion 3 takes that exception out.
- Criterion 2 adds the matter in `status_over` and not in `matters_of`, which the dash calls too: a
  page that does not know the kind would drop the frame.
- `registered_worktree_for` answers where a branch is checked out and is compiled for tests alone.
  It is opened, and a list git cannot give becomes an error.
- A fetch into a checked-out branch is refused by git in any tree, which is why that row pulls. A base
  that has a commit of its own while the remote has a new one too is refused by each command, and git
  says so. One that is only ahead of the remote is up to date: the pull says so and the matter ends.
- A fetch that finds nothing new also ends the matter: it is then known that nothing new is there.
  Design says how that proof can be lost and the matter come back.
- One matter that names several bases, and not one for each, since one clone often has runs on both
  `main` and `origin/main`.
