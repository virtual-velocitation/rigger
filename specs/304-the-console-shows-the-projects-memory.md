# 304: The console shows the project's memory

## Goal

The project's memory is its decisions, lessons and findings. Today a person reads it one line at
a time from `rigger peers`, and the console shows only how many of them concern a part. The owner
opens the Knowledge view and reads the memory: what is in force, what was replaced and by what,
and what has been recorded about a part of the code.

It serves "Why is it the way it is, and what has the project learned?" in
`docs/design/console-intent.md`: "First I see the rulings in force, newest first", "I can read
all of the project's memory in one place and narrow it by part of the code, by run and by kind",
and "A decision that a later one replaced is shown as replaced wherever it appears and leads to
its latest replacement".

## What exists today

- A decision, a lesson and a finding are three kinds of record in the log
  (`TYPE_DECISION_MADE`, `TYPE_LESSON_LEARNED`, `TYPE_REVIEW_FINDING`,
  `crates/rigger-domain/src/contextgraph.rs:753`). Each carries an id and a summary. A decision
  names what it governs and the id it supersedes; a lesson and a finding name what they are
  about and a file; a finding also names its reviewer and its unit (`DecisionMade`,
  `LessonLearned`, `ReviewFinding`, `crates/rigger-graph-sqlite/src/contextgraph/mod.rs:27`).
- The record's time, its run and who recorded it are not in its body. They are on the event:
  its time, and the stamps `run_id`, `clone`, `spawn` and `actor` (`META_RUN_ID`,
  `crates/rigger-domain/src/run.rs:91`). A record names its run, or its clone and no run, or
  neither, as the records from before the stamps do (`said_run`,
  `crates/rigger-domain/src/run/live.rs:24`).
- `rigger peers` lists every such record of the project, or those of the files it is given
  (`cmd_peers`, `src/cli/observe.rs:680`), through one read the server shares (`peers_json`,
  `crates/rigger-dash/src/mcpserver.rs:973`). It leaves out an obligation, a question about a
  spec, an answer to one, a claim on one, and the entry saying what a session was told
  (`is_listed`, `crates/rigger-driver/src/sidecar.rs:339`). Each line is the kind, the id, LIVE
  or HISTORICAL with its reason, the reviewer of a finding, and the summary cut at 480 bytes
  (`peer_line`, `mcpserver.rs:1041`). The whole reply is cut at 40,000 bytes and then counts
  what it left out. Given a file, it keeps a record only when a place the record names is that
  path to the letter (`files_named`, `sidecar.rs:398`): a record that names only a definition
  inside the file is not listed for the file.
- A record is HISTORICAL when a later decision supersedes its id ("superseded by" the earliest
  such decision), when a later record carries its id ("restated later"), or, a finding only,
  when it is an earlier run's ("recorded before this run"); LIVE otherwise (`label`,
  `sidecar.rs:277`). Nothing reads the steps from a replaced decision to its latest replacement.
- Only a decision can name no place: a lesson or a finding that names none is refused when it
  is recorded (`refuse_a_record_naming_no_location`, `contextgraph/mod.rs:244`).
- These records stay in the log when their run is archived (`CARRY_OVER_TYPES`,
  `crates/rigger-domain/src/run/read.rs:36`). `rigger reset --runs` takes the decisions and
  findings of ended runs out of the graph and keeps every lesson (`superseded_graph_nodes`,
  `run.rs:595`), so the graph alone does not hold the whole memory.
- The console's Knowledge view draws the code as groups
  (`crates/rigger-dash/src/console/map.html`) and opens a part at `#/map/<the part's id>`
  (`console/part.html`). A part's page says how many
  decisions and findings name the part and how many name its file (`Records`,
  `crates/rigger-domain/src/contextgraph/part.rs:100`), read from the graph; it counts no
  lesson and shows no record. An address whose id the graph holds no part for says it names no
  part; a place only records name, such as a file since removed, is one.
- A view is told when a record of the types it names is recorded (`onRecorded`,
  `crates/rigger-dash/src/console.html:549`).
- No decision says whether it is about the system or a working note of its run. Nothing records
  which records an agent was given before it started, which it looked up, or which it says it
  acted on. `console-intent.md` lists both among what rigger must start recording.

## Constraints

- Everything shown is read from the log or from what rigger already works out. The memory is the
  records `rigger peers` lists, and whether one is in force is what `rigger peers` says of it,
  with its reason, never a second rule. Where the record never held a thing, the page says "not
  recorded" and never guesses.
- A record names a place when the place is among what it governs or is about, or is its file. A
  place is inside a part when the part is its file or a folder above it. A part's records are
  those that name the part, a place inside it, or the file the part is defined in.
- A record that names its run shows that run. One that names its clone and no run says "recorded
  outside a run". One that names neither says "run not recorded".
- It builds no recording and changes no record. The memory is read, never corrected, from the
  page.
- Each of the three asks for its own data and uses only what the frame's list gives it. One that
  fails says so in its own place while the rest works.
- What the page already asks for is not made slower. A list is bounded, and one cut short says how
  many of how many and lets the owner ask for more until all are shown. A summary cut short in a
  list is whole on the record's own page.
- It is drawn in the idiom the page already has. Exact words are the builder's, but for the
  sentences this spec quotes.
- Text from a record is shown as text.
- The three show the memory as it is today. While the slider is stepped back they still show
  today, and say so.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The three are built side by side: each is drawn in a file of its own (the memory's list, a
record's page, and the records on a part's page), and none needs another's result. The memory's
list answers every address under `#/map/memory` but those under `#/map/memory/record/`, which are
the record page's. Those addresses are the memory's, whatever id a part has.

- [ ] The Knowledge view leads to the project's memory at `#/map/memory`. It lists the records in
  force, newest first: each with its kind (decision, lesson or finding), its id, its summary,
  when it was recorded, and its run. The historical records are one step further: shown when the
  owner asks, each marked with the reason `rigger peers` gives. The owner narrows the list by
  kind, by run (a run, "recorded outside a run" or "run not recorded"), and by part of the code:
  a path keeps the records that name it or a place inside it, and "about no particular part"
  keeps those that name no place. The narrowing, and whether the historical records are shown,
  are held in the address, so a link or a reload shows the same list. The list says how many
  records fit of how many it would show unnarrowed. With no record at all it says "nothing
  learned yet; this fills as work is done"; with records of which none is in force it says so
  and how many are historical. A record made while the list is shown appears without a reload.
- [ ] A record opens at `#/map/memory/record/<the record's id>`, with a way back, whether or not
  the graph holds it: its kind, its whole summary, when it was recorded, its run, and who
  recorded it: the reviewer a finding names, and the agent or the person the record's stamps
  name, or "who recorded it: not recorded". Each place it names leads to that part's page where
  the code holds the part, and is shown as text marked "not in the code today" where it does
  not. Where several records carry the id, the page shows each, newest first, the earlier ones
  marked "restated later". A record a later decision replaced says so and shows the steps from
  it to its latest replacement, each step the earliest decision that supersedes the one before
  it and leading to that record; a decision that replaced another leads back to it. A finding
  of an earlier run is marked with the reason `rigger peers` gives. The page says "which agents
  were given this: not recorded" and, for a decision, "whether this is about the system or a
  note of its run: not recorded". An address whose id no record carries says so.
- [ ] A part's page lists the part's records, in place of the two counts it shows today: each
  with its kind, its summary, when it was recorded and its run, leading to the record's page.
  Those that name the part itself come first, marked so, then the rest; each group is newest
  first, and a historical record is marked with its reason. The list says how many records it
  holds. With none it says "no record names this part".

## Out

- Correcting the memory from the page: replacing a decision, withdrawing a lesson, marking a
  finding wrong, and reversing any of those.
- Striking text from the record.
- What an agent was given, what it looked up and what it says it acted on, and which agents
  received a record: nothing records it yet.
- Telling a decision about the system from a working note of a run, and moving a record between
  the two: nothing records it yet.
- A finding marked as refuted by review or as fixed, in words of its own: the page shows the
  label `rigger peers` gives.
- An obligation, a question about a spec, an answer to one, a claim on one, and what a session
  was told: `rigger peers` lists none of them, and neither does this page.
- The memory as it was at an earlier moment.
- The Courtroom and the Plan views, and the old dashboard page.
