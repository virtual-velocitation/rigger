# 97 - The Fleet

## Goal

The dash is one server for the machine, and a page opens any project its registry keeps (spec 196).
How those projects stand is still seen only by opening each: the console's Fleet tab is a
placeholder. And no log says that a run's work reached its base. The one function that finds it,
`item_landed` (`src/cli/mod.rs`), answers `rigger reset --runs`, which deletes the item's branch,
and the sweep of dead unit branches as `rigger run` starts, and neither records it.

This spec makes exactly these true, and nothing else:

1. The run's log records that its work is on its base, the first time rigger finds it there.
2. The Fleet view shows every listed project as one card, totals above them and today's runs as a
   timeline.

OUT: the registry, the list of projects and opening one (spec 196); what needs a person across the
projects (192); finding a landing when no one runs `rigger status`, `rigger reset --runs` or `rigger
run`; `RunState::release_ready`, which keeps answering after the work is merged and could read this
record; a project on another machine; stopping a run. The visual contract is the planned side of
`docs/design/mission-control-mock.html`, which spec 95's launch commits.

## Design

**BASE AND ORDER, decided here.** The base read is `main` at
e0b2095239daaf8870758bf54faed40540b0b686. The console specs land in this order: 99, 180, 181, 183,
95, 184, 173, 186, 187, 185, 174, 193, 197, 175, 176, 96, 194, 188, 189, 196, 97, 192, 195, 172, 98,
177, 178, 182, 179.

**RELIES ON.**

| Spec | What spec 97 relies on | What spec 97 changes in it |
|---|---|---|
| 183 | the fleet fragment, `STATE` | the fleet placeholder and its row of the placeholder test |
| 168 | `run_branch_at(repo, events)` over the root each read is made at | nothing |
| 173 | the `liveness` object, `console::spawns_admitted` | nothing |
| 180 | the turn provider, `TurnTally::views`, `SpawnUsage::figure` | nothing |
| 197 | `console::frontier`, `console::working_now`, `deferred_owed` | nothing |
| 175, 193 | the dock's release-ready entry; `window.rigger.clock`, `words` and its `{age}` | `words` joins two more parts |
| 176 | `view("health")`'s signals, `console::per_unit`, an attached instance's read answering its error | nothing |
| 188 | the DAG's words and colours, the instruments, `project_mean` | nothing |
| 196 | the listed projects with their names, how an entry is read, a page's address for one, the page's `now_ms` | nothing |

Specs 106, 108, 109, 110, 111, 114, 117 and 125 are not landed; this spec relies on none of them.

| Criterion | Needs | Why |
|---|---|---|
| 1 | none | |
| 2 | 1 | a card reads 1's record |
| 3 | 2 | it draws 2's answer |
| 4 | 1, 2, 3 | |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `item_landed`, whose two callers are `reap_item`, under `reap_items`, of `rigger reset --runs`, and `reap_dead_run_branch`, under `reclaim_orphans_at_start`, of `rigger run` | `src/cli/mod.rs`, `src/cli/hygiene.rs`, `src/cli/run.rs` | the one judgement that a done run's work is on its recorded base |
| `append_at_head` | `crates/rigger-store-sqlite/src/run_store.rs` | the compare-and-append every conditional writer of the run stream goes through |
| `check_point`, `status_read_by_a_person`, `inside_a_run`; `main_worktree_or_refuse` over the command's site | `src/cli/relaunch.rs`, `src/cli/mod.rs` | the one form of `rigger status` that acts already, relaunching a dead driver, and where it does |
| the paths `reap_project_items` compares | `src/cli/hygiene.rs` | whether the store's root is its repository's main checkout |
| `EPISODIC_TYPES`, `PERCEPTION_TYPES` | `crates/rigger-domain/src/retention.rs`, `run/read.rs` | what a reset moves away; a type in neither stays |
| `EventStore::read_stream_typed`, `TypeSelection::Except(&PERCEPTION_TYPES)` | `crates/rigger-domain/src/eventstore.rs`, `run/read.rs` | the read of a project's runs since a boundary |

**THE LANDING RECORD, decided.** `item_landed` answers, beside the tip, the run it judged and the
base commit it matched. `ItemLanded {run, item, tip, base, commit, committed_at}` records that on
the run stream, under that run's `META_RUN_ID`, `committed_at` the committer time of `commit`. One
function appends it, `record_landing` in `run_store.rs`, under the replay key `<run>/item-landed`,
through `append_at_head`: it writes none when a record of that key stands, and an append another
writer got in front of reads again and writes none either. So whichever of these three finds the
landing first writes it:
- `rigger reset --runs`, in `reap_item`, before it touches the tree or the branch, for each item,
  none when its read of the whole stream holds the run's record. It records only a run that folds to
  done over the log merged with the episodes a reset has moved (`with_archived_episodes`) too, since
  the log alone, its `DagRecorded` moved, can read an unfinished run as done; with that archive
  unreadable it records none, and the item goes or stays by `item_landed` as now. An append that
  fails keeps the item, with its error in the item's line. An item kept because a process holds its
  tree is recorded all the same.
- `rigger run`, in `reap_dead_run_branch`, where the item of a dead run's branch reads landed, none
  when its history holds the run's record. That history is the log merged with the moved episodes
  already, and with the archive unreadable the sweep judges nothing, so its condition is the
  reset's. An append that fails is named in the branch's line and stops neither the sweep nor the
  run: the item stands, for the next look.
- `rigger status` as a person reads it, neither `--line` nor `--json`, for the current run alone,
  once it has printed. It looks outside a run's own spawns and gates, and only when both hold: it is
  invoked from the main checkout, by the relaunch's own test, and the store's root is that checkout.
  It deletes nothing and prints nothing new, and a look or an append that fails is silent, the next
  status looking again.

The cost to status is one `item_landed`, so one `on_the_base`, over a done run with no record yet;
it asks git nothing while the run is not done and nothing once the record stands. The record is
knowledge, in neither list, so no reset moves it.

`ledger::item_landed_at(events, run)` answers the record of a run, by its `run` and never by where
it stands, since a later run of another spec may have begun before a reset finds it. Nothing on a
page asks git. A run whose landing none of the three has looked for reads as not yet known landed,
and its card keeps `release-ready`; a landing reverted later keeps its record. The day is that of
the base commit the look found the work on, at or after the commit that brought it. The base is the
ref as the project last fetched it.

**THE FLEET'S READ, decided.** `GET /api/console/fleet?midnight=<unix ms>` answers `{now_ms,
midnight, projects}`. `midnight` is the browser's last local midnight; one that is absent, is no
number, is later than `now_ms` or is more than 26 hours before it answers 400. The dash takes one
more provider, implemented at the composition root, that reads one listed project as spec 196 reads
its entry: its events from the earliest of the run open at `midnight`, the first started since and
the latest, or the whole log with no `RunStarted`; its liveness object, its progress and its turns;
its run branch and base; and its `project_mean`.

Each project of the answer holds its card's fields (A CARD) and `runs`, one per run live at any time
since `midnight`: its start, its end, whether it is live, its word and its count of spawns (THE
TIMELINE's rules). The dash folds both natively; the page's view places and labels them.

The route is served on a thread of its own, as the stream is, and each project's read on one more,
with 5 s to answer: past it the card is that of a store that cannot be read, `did not answer in 5
s`. One read of a project is out at a time. A request that finds one out waits for it up to its own
5 s and uses its answer when their `midnight` is one, else reads after it.

**A CARD, decided.** The dash folds each project through the functions its own console calls, each
over the events of the one run it speaks of, so a card's numbers are that console's. One event
stands for a run that is not live, its last move: the latest of the records `console::frontier`
reads its age from. A record a person adds later is none, so it moves no figure of a run at rest.

| On the card | Read from |
|---|---|
| project, its directory for two of one name, spec, short run id | spec 196's name and root; `RunStarted`, a part it lacks left out |
| units landed of total, the bar's segments | `console::per_unit` (spec 176); the segments by spec 188's words and colours, in its order done, review, build, escalated, none |
| agents | `console::working_now` for a run that is moving, and for a held one whose project is live, its sessions finishing; else zero, the one figure that departs from the project's console, since nobody is there to work |
| ETA and its mean | spec 188's instrument and the mean it names, or its sentence; `-` for a run neither moving nor held |
| tokens today | the sum, over the spawns whose `SpawnResult` is recorded since local midnight, of each spawn's one figure in its own run: `SpawnUsage::figure` with the turns the current run has, and an earlier run's result alone |
| admitted spawns, `last event <age> ago` | `console::spawns_admitted` over the run; the age of its latest event, or, when it is not live, of its last move, an `{age}` part |
| the signals | spec 176's three; `store` ok, its read having answered; `dash` the page's own stream |
| the sparkline | the run's `SpawnRequested` per ten minutes, from its start to `now_ms` or its bar's end |

Its state is one word, the first that holds: `merged <relative day>` when the log holds the run's
`ItemLanded`, the day of its `committed_at` in the browser's zone; `release-ready` when the dock at
the head holds that entry and `deferred_owed` answers no gate; `escalated` when a unit is; `held`
while the run is; `live` while it is moving; else `silent since <when>`, the `{when}` of its last
move, a run that ended on a failed gate or a spec defect among them. A run is moving while
`console::frontier` answers `open` and not `idle`, so an hour-long gate, a deferred gate and a
planner at work under a live driver are moving. A project with no run reads `no run recorded`. A
project whose store cannot be read is a card with its name, its directory, `unreachable since
<when>`, the time of its heartbeat, and the read's error, no figure and no signal but `store`, bad.

**THE TIMELINE, decided.** It holds one bar per run live at any time today, a lane per project that
has one, from the earliest start it draws, or an hour before `now_ms` when that is earlier, to
`now_ms`, with a tick per local hour and the now line; with no bar it reads `no run today`.
- A bar starts at its `RunStarted`, or, for a run started before local midnight, at local midnight,
  drawn open: no left edge.
- A live bar ends at `now_ms`, drawn open: no right edge, meeting the now line. It is the latest
  run's while that run is moving, or is held and its project is live.
- Any other bar ends at the run's last move. A run ended before local midnight draws no bar.
- The label is the end and the count: the card's word for the latest run, none for a live bar; for a
  run a later `RunStarted` follows, `done` when it is, else `superseded`; then `<N> spawns admitted`
  (`1 spawn admitted` at one).
- An earlier run with no `SpawnRequested` in the log has neither word from its fold, and no count:
  `rigger reset --runs` moves a run's requests in one commit with its `DagRecorded` and its
  `DeferredGateFailed`, without which an unfinished run folds to done. Its label is `done` when its
  `ItemLanded` stands, else its end alone, `ended <when>`. No archive is read, and a run that never
  requested a spawn reads the same.

A bar's end and its card's `silent since` and `last event` are so one time.

**THE FLEET PAGE, decided.** `view("fleet", {summaries})` answers the strip (projects, live runs,
which are the moving ones, agents working, tokens today), the cards and the bars, from the route's
answer; a project with no figure counts in the first alone. The fragment draws them in the drawing's
markup. The page fetches when the tab opens and every 15 s while it is shown, whatever its own
store's state, drops an answer that is not its latest request's, and keeps the latest outside
`STATE.run`. The Fleet reads each project's head wherever the page's cursor stands. A card's `Open
console` loads that project's page at `#/theater`. While the tab is shown the dock holds the
drawing's section `Fleet`, `Select a project card to open its console.`, in place of a run's.

`window.rigger.words` joins two more parts: `{day: <seconds>}`, `today`, `yesterday` or `<n> days
ago` in the browser's zone; and `{when: <seconds>}`, its time, after its day when that is not today.

**CONSTRAINTS WALK, decided.**
- empty: with no listed project the view reads `no rigger project is registered on this machine`; a
  project with no run has a card and no bar.
- repeated: two fetches of one minute draw one card per project; a second `rigger status` or `rigger
  reset --runs` finds the record and adds none; an item branch made again under the run's name and
  reset again keeps the first record.
- reverted: a unit taken back leaves the landed count.
- DROPPED: a unit a re-plan dropped is in no count; a project that leaves spec 196's list leaves the
  view with its bar; a deleted item leaves its record.
- concurrent: two runs of one project are two bars of one lane; a store that never answers costs its
  own card alone, and no other route waits for the fleet; any two of the three that find one landing
  at once, or one after the other, leave one record, by its key.
- crash-resume: a reset that dies after its record deletes the branch at the next one; a dead
  driver's run is not moving once the frontier is idle, so its bar ends at its last move, and the
  relaunch's first record makes it live again.
- cold start: a page left open past midnight sends the new one with its next fetch.
- existing data: a run whose item an older binary deleted has no record and reads `release-ready`,
  as no later look can find its branch; a run recorded before spec 99 counts each spawn's result.

**DOCUMENT EDITS, decided.** In docs/architecture-addendum-mission-control.md, criterion 3 rewrites
section 6.7's cards and timeline to this design, the fold on the server, the words for a card and
the two-day list, and rewrites the Delivery row spec 183 gave this number; criterion 2 adds the
fleet route to section 5. Criterion 1 adds the record to the event list of docs/architecture.md and
corrects the docs of `item_landed`, `reap_items` and `reap_dead_run_branch`, the usage entry and the
closing words of `rigger reset`, which say it writes no event, and the usage entry of `rigger
status`.

## Global constraints

- Hyphens, never em dashes. One new event type, `ItemLanded`; no new crate dependency; one new
  route.
- The dash is read-only over every repository and store, runs no git process for a landing, and a
  read creates no store and appends no event. The one write is the record, by the three verbs.
- The served page holds no fold, and inserts every string a view or a route answers as text
  (`textContent`).
- No interim tree carries a non-test function no non-test code calls.

## Done when

- [ ] a test proves THE LANDING RECORD: over a scratch repository `rigger reset --runs` over a done
  run landed by a squash, by a merge commit and by a fast-forward each appends one `ItemLanded` with
  the run, the item, the tip and the base commit with its committer time, before the branch goes; an
  item whose tree a process holds is kept and recorded, and the next reset adds no second; one not
  landed, one not done, the same one at a second reset after the first moved its episodes, one whose
  archive cannot be read and one whose base names an item record nothing; an append that fails keeps
  the branch; `rigger status` over the same landed run appends the same record, prints what it
  printed before and keeps the branch and the tree; a second status, a reset after it, and a status
  after a reset each add none, and two statuses at once leave one; `--line`, `--json`, a status
  inside a run and one from a linked worktree append none; a status over a run not done, and one
  over a run with its record, start no git process for it; a `rigger run` start over two dead
  branches of that landed run's item appends the one record, under that run and not its own, and a
  reset after it, or before it, adds none; its sweep over an item not landed, over a run the archive
  shows unfinished and over an unreadable archive appends none, and with an append that fails it
  names that and the run starts; a reset's move of episodes keeps the record; and `item_landed_at`
  answers the record of a run that a later run follows, and none for the later one. This criterion
  OWNS `ItemLanded`, `record_landing`, its three callers and `item_landed_at`.
- [ ] a test proves THE FLEET'S READ and A CARD: with two projects, one of them with two runs since
  midnight, one whose store is no database and one whose store never answers, the route answers each
  card's fields as that project's own views answer them, tokens over a spawn id both runs hold, each
  of the words, `merged` with its record and `release-ready` without, the agents of a held run at
  three, each run's start, end, live mark, word and count, an earlier run cut off with units owed
  `superseded`, then with its episodes moved by a reset no word and no count, and `done` once its
  record stands, a decision recorded hours after the last move changing none, and two unreachable
  cards within the limit while another route is served; a second request while a read is out gets
  that read's answer, and one with another midnight its own; and a `midnight` absent, of `x`, in the
  future and three days old answers 400. This criterion OWNS the route, its provider and a card's
  and a run's fields.
- [ ] a test proves THE TIMELINE and THE FLEET PAGE: at a fixed `now_ms` and midnight the view
  answers the strip, the cards and a bar for a live run, a held one, one started before midnight,
  one superseded, one done and followed, a silent one, a release-ready one and two earlier ones with
  no requests left, one with its record, none for a run that ended before midnight, and the sentence
  with no bar; one with no minute of length, and the strip over a project with no figure; and under
  node the fragment draws them, fetches again after 15 s on a page whose own store cannot be read, a
  card opens its project's Theater, one not live too, the day and the `when` parts print in a fixed
  zone, the dock shows its section, and a project named `<img src=x onerror=alert(1)>` is text. This
  criterion OWNS `view("fleet", ..)`, the two parts of `words` and the fleet fragment.
- [ ] both feature lanes and the core lane are green (fmt, clippy with warnings denied, test). This
  criterion OWNS the lanes' green state only.

## Notes

EXISTING TESTS:

| Test | File | Disposition |
|---|---|---|
| `item_landed_answers_the_tip_only_for_a_done_run_on_its_base` | `src/cli/mod.rs` | criterion 1: reads the tip beside the run and the commit; its rows unchanged |
| the tests of `rigger reset --runs` that assert the log unchanged or the verb's words | `src/cli/hygiene.rs`, `tests/` | criterion 1: a landed item adds its one record |
| `the_orphan_sweep_reaps_a_dead_runs_unit_branch_with_its_stranded_tree` | `src/cli/run.rs` | criterion 1: a row whose item is landed gains its run's one record; its lines are unchanged |
| `the_real_spec_argument_persists_on_a_real_run_and_reaches_the_status_pr_head`, `a_relaunched_driver_adopts_its_run_and_drives_it_to_its_end` | `tests/cli.rs` | criterion 1: the two that run a full status over a done run a driver made, so its log may gain the one record; each counts no event after it, so their assertions stand |
| the `release_ready_*` tests, `status_counts_landed_of_owed_and_says_done_only_when_every_owed_unit_landed` | `tests/cli.rs`, `tests/statusline_command_periphery.rs` | keep, no count moves: their done runs are seeded, with no item branch |
| `knowledge_types` | `tests/event_classes_are_one_table.rs` | criterion 1: gains `ItemLanded` |
| `the_served_console_route_names_the_filling_spec_in_every_empty_region_pinned_to_its_own_region` | `tests/console_shell_periphery.rs` | criterion 3 drops the fleet row |
| each `serve_on` and `handle_conn` call in tests | the files spec 180's Notes list | criterion 2: hands a fleet provider that lists no project |

## Before launch (operator)

1. Specs 168, 188 and 196 are landed, and this file replaces
   `specs/97-briefing-fleet-and-attention.md`.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
