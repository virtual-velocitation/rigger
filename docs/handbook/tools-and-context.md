# Tools and context: what agents can reach, and how

An agent's power is exactly the union of three surfaces: the **harness tools** its allowlist grants, the **`rigger` CLI** it drives through `Bash`, and the **context** the memory layer feeds it. This document covers granting each one.

## 1. The `tools:` allowlist

Every agent file declares the tools it may call:

```yaml
tools: [Read, Edit, Write, Grep, Glob, Bash]
```

This is a *capability boundary*, not a suggestion - the driver only exposes the listed tools, so an agent physically cannot exceed its grant. Design allowlists by role:

| Role | Grant | Withhold and why |
|---|---|---|
| Reviewer / adversary / adjudicator | `Read, Grep, Glob, Bash` | `Edit`/`Write` - a reviewer that can modify code can "fix" its way past a finding instead of reporting it. Read-only reviewers keep the review adversarial. |
| Planner | `Read, Grep, Glob, Bash` | Write access - plans are emitted as events (`UnitProposed`, `DecisionMade`), not files. |
| Implementer | `Read, Edit, Write, Grep, Glob, Bash` + `isolation: worktree` | The `Agent` tool (`recurse: false`) - workers must not spawn workers. Capability constraint beats prompt instruction: an agent that *cannot* recurse never burns your quota recursing. |
| Scribe | `Read, Edit, Write, Grep, Glob, Bash` | Nothing extra - but its prompt confines edits to docs. |

Note that `Bash` is the widest grant on the list: it transitively includes every CLI on the box, including `rigger` itself and your whole toolchain. If a role should not run arbitrary commands, do not grant `Bash` - there is no half-grant.

### External tools (MCP)

Under the Claude Code driver, agents can also reach any MCP server configured in the session (searchable and loaded on demand), so wiring a new external tool to the fleet is: configure the MCP server once, then name the capability in the prompts of the agents that should use it. Two caveats: interactively-authenticated MCP servers may be absent in headless runs, and a tool an agent is not *told about* is a tool it will rarely reach for - the allowlist grants, the prompt directs.

## 2. The `rigger` CLI: the fleet's shared verbs

Any agent with `Bash` can drive the shared memory and grounding through the `rigger` binary. Run these from the repo root - the shared store lives in `.rigger/` at the project root, and per-project segregation keeps every project's data separate no matter which backend holds it.

### Grounding (read the code the smart way)

```
rigger ground "<query>"            # structural search over the codebase
rigger graph --around <path>       # the context-graph slice governing a file:
                                   # decisions, lessons, peers' touches
```

`ground` is the entry point for "where does X live / what couples to Y" questions - use it *before* grep-spelunking. It scopes discovery; exhaustiveness claims ("all call sites") still require an exact grep, and dependency claims require the compiler. The grounder is selected in the workflow (`symbols` structural by default; `grep` substring opt-out; `nop`), and selecting a grounder that is not built in degrades loudly, never silently.

### Memory (write and read the shared log)

```
rigger emit <Type> '<json-object>'      # append an event to the shared log
rigger peers                            # what other agents decided, live
rigger stats                            # this clone's own run in numbers; --all for every run
```

The event vocabulary agents use directly:

| Type | Emitted when | Example |
|---|---|---|
| `DecisionMade` | You chose an approach, an interpretation, a tradeoff | `rigger emit DecisionMade '{"id":"nonexistent-stream-empty","summary":"read_stream on a never-appended stream returns Ok(empty), normalized across backends"}'` |
| `LessonLearned` | You hit a wall others will hit | the fix class, the trigger, how to avoid it |
| `FileTouched` | You modified a file (drivers largely automate this) | powers blast-radius partitioning and peer awareness |

The conductor emits the orchestration events (`UnitProposed`, `UnitIntegrated`, gate results); agents read their effects through `peers` and `graph` rather than parsing the log raw.

Every record a run appends, its agents' included, says whose it is: the run, the clone that started it (its full path and host) and the orchestrator. rigger stamps these itself and refuses an emit whose `meta` names one. An orchestrator names itself by setting `RIGGER_ORCHESTRATOR` where it starts `rigger run`; with none set, its name is the clone's directory name. A resumed run keeps the name it was started under. A record a person makes at a terminal (`rigger emit`, `hold`, `release`, `resume-unit`, `result`, or a unit `rigger reset --runs` closes) names the run live in that clone, or the clone alone when none is; a `release` names the run whose hold it ends. Its orchestrator is the one that terminal names, whoever started the run.

Any number of runs may be live on one record, one to a clone. A run's driver and its agents read and act on their own run alone, so an agent's result is never taken for that of another run's agent of the same name, and `rigger status`, `rigger hold`, `rigger release`, `rigger watch` and the dashboard on the newest run their clone started. `rigger status` also names each run another clone has live, with its orchestrator, its spec, whether its driver is alive and the files its pieces at work name. What runs share is the project's knowledge: their decisions, lessons, findings and questions, and what is owed. `rigger peers` lists a finding of another live run as LIVE, as it does this run's, and `rigger owed` lists every obligation and open question on the record, while `rigger status` names the questions about its own run's spec alone. An answer given in one clone to a question that holds a piece of another clone's run is taken by that run's driver; where it is given it starts nothing, and says which run and clone the piece is of. A run recorded before records said whose they are is every clone's until a run that says so starts.

`rigger say "<text>"`, run at a terminal, tells the orchestrators of the project's other clones something. The text is one argument, so quote it; the command prints the id of the message, which is a decision on the record like any other: `rigger peers` lists it and `rigger graph --show <id>` prints it whole, while `rigger prime` leaves it out. It is sent to every clone that has recorded on the project by then, and not to your own. A clone that records first after it is not sent it, and one whose records are all from before records said whose they are is not known until it records again. Nothing reads whom its words name. Nobody is told who heard it.

`rigger say --about <label> "<text>"` says what the message is about, `--about` given once for each label, and sends it only to the clones that listen to one of them as it is sent, once to each however many meet. A label is `<kind>:<value>`, of six kinds: `to:` an orchestrator's name, `run:` a run's id, `spec:` the number a spec's file name starts with (its name without the extension where it has none), `file:` a path from the project's root, `topic:` a path whose parts narrow it (`topic:release/notes`), and `tag:` a word. Any other label is refused, and nothing is sent. With nothing asked of it a clone listens to the name its orchestrator last recorded under at a terminal or started a run under, to its live run, to that run's spec and to each file the criteria of that run's started, unlanded pieces name, never to a file such a piece only might touch. Those files are known where the project's grounder is `symbols`, the default, and the tree holds them; with `grep` or `nop` a clone listens to a file only by choosing it. A clone also listens to each label it chose with `rigger listen`. A message no clone listens to is recorded all the same, and one that begins to listen later is given nothing older: `rigger peers` lists it in every clone. Its labels are shown wherever it is, ahead of its words. `rigger peers <label>...`, or the `rigger_peers` tool with labels among its `files`, lists what meets one of them, whatever the clone listens to: the messages about it, a topic's being those under it too, and, for a `file:`, `spec:` or `run:` label, the decisions, lessons and findings on that file, governing or about that spec's file in a `specs` directory, or recorded by that run. The messages come first, so a reply that leaves records out for its size leaves out the others before them. A file given bare is its `file:` label, and an argument that opens with one of the six kinds and is no label is refused.

`rigger say --ask "<text>"` asks the others something your own work waits on. It is sent as any message is, with `--about` or without, and it is also owed: `rigger owed` lists it in every clone, whatever that clone listens to, with who asked, its words and the command that answers it, past the workflow's age bound as overdue like any obligation. `rigger say --answers <id> "<text>"`, run in any other clone, answers the ask of that id, which the ask's own line and `rigger owed` show: the ask is then owed in no clone, and the answer is sent as any message is and to the clone that asked whatever its labels. Run in the clone that asked, the same command withdraws the ask. An answer to an ask already closed is sent all the same and reopens nothing; an id that is no ask's, a plain message's or another obligation's say, is refused, and nothing is sent or closed.

`rigger say --owner`, run in a session you type in, passes on what you typed there to every other clone that has recorded, whatever it listens to, as the owner's word: your words whole and unchanged as the session's host recorded them, never the seat's account of them, with the clone you typed them in and when. With no time it is the newest line you typed, whatever it says; `rigger say --owner <time>` is the line you typed at that time, `HH:MM` or `HH:MM:SS` on that machine's clock, so where you typed a direction and then asked the seat to pass it on, the seat names the direction by its time. The command prints which line it posted and when you typed it. A line you typed while the seat was at work counts as any other, and what a notification, a tool, an agent or the session's own model wrote does not. It is refused, and nothing is recorded, where it is given anything but a time (words, `--about`, `--ask`, `--answers`), inside a run, where no line you typed fits, where two do (each is named with its day, its second and its first words), where the line holds no words, and where it was passed on already (the first message is named). The host must record who began each turn, as Claude Code does in the log it keeps of a session under its config directory (`CLAUDE_CONFIG_DIR`, or `~/.claude`); on any other the flag is refused, saying so. This keeps a seat from passing on its own account of what you said. It does not stop someone set on forging the host's record: rigger believes that log, and whoever can write it, or hand the command another, can put words in it.

rigger itself sends one message, from `rigger itself`: that a piece of one live run and a piece of another clone's both name the same files in their criteria. It names the two runs, their orchestrators, the two pieces and the files, and its labels are the two runs and each of those files, so both clones are given it and so is any other that listens to one of them. It is sent as soon as both pieces have started, whether or not either has landed in its own run, and once for that pair of pieces however often their files are recorded again. Files a piece only might touch do not count, and with a grounder other than `symbols`, where no piece's files are known, none is sent. It stops, holds and reorders nothing: what the two of you do about it is yours to settle, with `rigger say`.

`rigger listen <label>`, run at a terminal, has the clone it is run in listen to that label from then on, and `rigger listen --stop <label>` ends that. The choice is on the record, so it holds in every later session until it is ended. A clone that listens to a topic is also given what is about any topic under it: `topic:release` covers `topic:release/notes`, and not the other way round. `--stop` ends a choice made by that very label and says what still covers it, another choice or the clone's work; for any other label it is refused, saying what covers that label or that nothing does. `rigger listen` alone prints what the clone chose, what its work has it listen to (its live run's files as `none known` while it knows of none a piece at work names), and every label a message or a listening has named, an ended one too, with the orchestrators that chose that label, but for those whose clone is deleted. A label only a run's work gives a clone is shown in that clone alone. Nothing is made ahead or removed: the first message or listening that names a label makes it. `rigger peers` and `rigger prime` leave the choices out. An agent of a run can choose nothing, and an emit that carries `listening` is refused.

Each of those clones is given it once, whichever of its sessions asks first. A session under a host that runs the hooks `rigger setup` installs is given it by `rigger hook tell` at its next tool call; any other asks with the `rigger_messages` tool, or with `rigger say --read`, or `rigger say --read --json` for whole messages as a list, which prints what the clone was not given yet and marks it given. A message no session was open for goes to the next. It is told on one line, with its id, who sent it, from which clone and when, and its labels, and says that it comes from a peer, or from rigger itself, and is no instruction of yours or of rigger's; past 480 bytes the line is cut, and its id reads the whole. A running `rigger watch` prints the same line within five seconds of its being recorded, whether or not a session was given it, and marks nothing; one that starts prints those no session was given yet. An agent of a run can send no message and is given none, and an emit that carries `message` is refused.

A session of any host does all of this by a command that prints JSON, or by a tool of the `rigger mcp` server (section 4) that answers the same. Any of them is refused, with why, where the command is, and records nothing then:

| Command | Tool | Answer |
|---|---|---|
| `rigger say --json [--ask \| --answers <id>] [--about <label>]... "<text>"` | `rigger_say` with `text` and, for its labels, the list `about`; `ask` true to ask, or `answers`, the id of an ask, to answer it | `id`, the message's |
| `rigger say --json --owner [<time>]` | `rigger_say` with `owner` alone: true for the newest line, or the time in a string | `id`, the message's; `typed`, when the line was typed, in UTC; and `text`, its words whole |
| `rigger listen --json` | `rigger_listen` | `chosen` and `given`, the labels the clone chose and those its work gives it; `files_known`, whether any file of its live run's pieces at work is known, `null` with no run live; and `labels`, each label in use with the orchestrators that chose it |
| `rigger listen --json <label>` | `rigger_listen` with `label` | `chosen`, the label, and `new`, false where the clone had chosen it already |
| `rigger listen --json --stop <label>` | `rigger_listen` with `label` and `stop` true | `ended`, the label, and `covered_by`, each listening that still covers it as `chosen` or `given by its work` |
| `rigger say --read` | `rigger_messages` | the messages in the hook's own words, each given once whichever of the hook, the command and the tool gives it first |

`rigger_say` and `rigger_listen` refuse an argument they do not know, and read one that is `null` as left out, so a label given under another name never turns a message for a few clones into one for all. Where the clone's record moved onto a server while a session was open, each tool says so and where to; once the clone names that server, the same session works there.

The discipline that makes this layer worth having: **emit at decision time, not at report time.** A decision recorded live is visible to a concurrently running peer *before* it collides with you; a decision batched into a final report reaches the log after every agent who needed it already guessed. The prompts enforce this ("record each planning decision so the implementers inherit your reasoning") - keep that language in any agent you author.

Supersession, not deletion: the graph is bi-temporal, so overruling a decision emits a superseding event and the old belief is marked invalid-as-of, never erased. Agents therefore never need to "clean up" the log - append the correction and the projection handles the rest.

A record's id belongs to the unit and role that recorded it, because the graph keeps one record per id. An agent's emit whose id names another author's current record is refused, naming that record's position and author: pick a fresh id, and to overrule that record, emit a `DecisionMade` that names it in `supersedes`. The same unit and role re-emitting its own id is how it corrects a record; the later one wins. Every record is a JSON object: an emit of any other JSON, an array say, is refused.

Only the operator writes the ledger of what is owed. An agent's emit that is a decision carrying `owed`, reuses an open obligation's id, or is a decision naming one in `supersedes` is refused before the id check, naming the key it met; the agent records what it found as a decision or finding of its own under a fresh id.

A doubt about a spec is raised as a question, the same way by every agent of a run and by you at the terminal, whether or not a run is live: a `DecisionMade` carrying `question`. A run started from a spec shows each of its agents that call in the task it starts them with, the spec's path filled in; a run started with no spec shows none.

```
rigger emit DecisionMade '{"id": "q-hold", "summary": "Does an open question stop the piece?",
  "question": {"spec": "specs/x.md", "quote": "holds no work",
    "choices": [{"choice": "wait", "leads_to": "the piece stops until an answer"},
                {"choice": "go on", "leads_to": "the piece lands on its own reading"}],
    "recommends": "go on"}}'
```

It names the spec's path, quotes the words it is about, gives at least one choice with what each leads to, and recommends one of them, spelled as its `choice` is. One that lacks any of these is refused, and the refusal names the first part it lacks; the quoted words are recorded as given and compared with no copy of the spec. A question decides nothing, so one that also carries `governs`, `supersedes`, `owed` or `answer` is refused, and `rigger peers` and `rigger prime` do not list it among the decisions. `rigger graph --show <id>` prints it whole with who asked, when, and on which piece where there was one: an agent's reads its role and unit, and one from the terminal reads the name its optional top-level `by` gives, or "no name given". An agent restates its own open question under its id, and you may restate anyone's: the new words replace the old, and the question still reads as asked by whoever first asked it, and when, with nothing naming who restated it. An agent's question may not take the id of one raised before its run, and no question, yours or an agent's, may take the id of a decision, lesson or finding. That does not cover the other way round: a decision, lesson or finding recorded later under the id of a question or of an answer leaves the question as it was, and a show of the id prints both, so give each record an id of its own.

The orchestrator or a person answers a question at the terminal, whether or not a run is live: a `DecisionMade` carrying `answer`, which names the question by its id.

```
rigger emit DecisionMade '{"id": "a-hold", "by": "sam",
  "answer": {"question": "q-hold", "says": "go on"}}'
```

`says` is one of the question's choices or your own words, and either settles that question and no other. The latest answer stands: answer again, under a new id, to replace an earlier one. To record an "I don't know", give `"unknown": true` in place of `says`; those words given as `says` read the same. It settles nothing, so an open question stays open, and a settled one keeps the answer that stands. An answer that gives no `by` reads "no name given". Whoever answers counts alike, and a name is what was claimed, not proof.

An answer an agent of a run records is refused, whatever name it gives. So is one with no id of its own, one that gives both `says` and `unknown` or neither, one whose id any other record holds when it is written (two written at once under one id both land, and the later stands), one that names no question on the log, and one that also carries `claim`, `governs`, `supersedes` or `owed`. Like a question, an answer is not listed among the decisions. `rigger graph --show <id>`, for the question's id or an answer's, prints the question with every answer after it in order: who, when, the words, whether a later answer replaced it, and each "I don't know". Once an answer stands, no one may restate its question, since the answer was given to those words: raise the doubt under a new id.

A question can claim to hold a piece: a `claim` beside `question` when it is raised, or, on an open question already asked, a `DecisionMade` of its own id whose `claim` names that question. An agent's claim is on the piece it is working on, whatever piece it names; yours at the terminal is on the one you name in `piece`. The plan is no piece: an agent that plans, or that judges the plan, is working on none, so its claim holds none, and once the units start a builder or a reviewer of the one the question bears on can claim on that same question, as you can by naming it.

```
rigger emit DecisionMade '{"id": "c-hold",
  "claim": {"question": "q-hold", "piece": "u-lookup",
    "ground": "harm", "harm": "every stored row is dropped"}}'
```

A claim holds its piece by one of three grounds, and shows it. The words it quotes are taken as given.

- `"ground": "contradiction"`: `texts`, a list of both texts, each with its `quote` and where it stands in `at`; or `forces`, the words that force the change to leave something broken or false.
- `"ground": "harm"`: harm that cannot be undone, named in `harm`.
- `"ground": "unclear"`: words that read more than one way, in `quote`, with at least two `readings` that differ. Only the piece's builders, the agents that write its code and tests, claim it, never the agent that resolves a merge conflict and never the orchestrator.

A claim that shows its ground holds its piece from the moment it is made, and for the run it is made in. It holds none when the agent that made it is working on no piece, when it does not show its ground, when it was made in another run, when its question already had an answer, when it claims unclear words and none of the piece's builders made it, when it names no piece the run has, when the piece has landed, and when the piece went on with the answer to its question. A lens's or an adversary's, in a review that ends in a final verdict, is not yet decided until that verdict, which a rerun of the review after an outage may give; when the attempt fails with no verdict, the claim holds. A claim made while its piece is landing, its approved work being merged into the run's branch, is not yet decided until that landing ends: it holds none when the piece lands, and holds the piece when it does not. One made while an agent resolves a conflict that landing met holds at once. The adjudicator is shown each claim its verdict decides, and lists those it upholds in `claims_upheld` and those it turns down in `claims_turned_down` on its verdict line, by id, apart from the findings and from whether it approves the work. A claim it turns down holds none, and one it upholds or does not mention holds; the question's line says from then on which it was. A reject whose `cause` is `infra-fault` decides no claim, since its review is run again, unless the attempt fails with no other verdict; the review of one of several builds made in parallel is never run again, so there it decides the claims made in it. A claim that holds none is still recorded, and its question stands as any other. Whoever claims is told at once which it is and why, in what `rigger emit` prints and in the `claim` of the `rigger_emit` reply, and the question's own line says it of each claim on it wherever the question shows. A question that holds a piece then says there that any answer sends the piece back to be worked on, once every question that holds it has one, and that dropping the piece means changing the spec and starting a new run. A claim on a question already asked is refused when it has no id of its own or its id is held by any record, when it names no question on the log, and when it also carries `governs`, `supersedes` or `owed`; like an answer, it is not listed among the decisions.

Once every question that holds a piece has an answer that stands, whatever it says, and what was under way on the piece has finished, a run that is going gives the piece one more attempt with no further act, and a later answer does not make it wait again. The agents of that attempt are told each question with its answer, whether review had approved the work, and what was still to repair when the piece began to wait. An "I don't know" leaves it waiting. Until that attempt ends, `rigger status` and the dashboard read the piece as answered and by whom, `answered by <who> (<question>)`.

Whoever answers a question that holds a piece is told at once of that piece, in what `rigger emit` prints: that it is going, or what it still waits for, which is each other question that holds it or may come to, what is under way on it, or, for a piece not yet started, the pieces it needs. Whoever answers while a claim is not yet decided is told that the answer is taken, and what the question says of that claim. Whoever says "I don't know" is told that it settles nothing, and the same of each piece and claim. When no driver is at work on the run, or the run is held, a piece that waits for nothing more is told as going on once the run does.

An answer that leaves a piece with no open question that holds it, or may come to, brings back a run that is not going, with nothing more to do: it releases the hold the run took for its questions and relaunches the run as `rigger release` would, what was cut off finishes, and the piece goes on. `rigger emit` says that it does, or that it starts nothing, why, and whether `rigger release` or `rigger run <spec>` sets the piece going. It starts nothing where a person stopped the run, where the run had ended before the claim was made, where the run stopped on a defect in its spec, whose amended spec starts a new run, where the run is also held for another reason, whose hold stands, and where the start is refused as a release by hand would be, from a linked worktree or without a credential the driver ran on, say. Of a claim made in a run its clone has started another since, whoever answers its question first is told that nothing sets that run's piece going. An answer that leaves each piece another open question starts nothing and names those left. `rigger resume-unit` refuses a piece whose answers have come and that has not gone on, naming what sets it going.

A run with nothing left but pieces that wait holds itself for the orchestrator, with the cause `waiting-for-answers`, a stage its workflow pauses for manual review beside them or not. `rigger status`, `rigger watch` and the line its driver ends with name each open question with the pieces it holds, then each piece handed back for another reason. The hold is no fault: its driver exits 0, no check relaunches the run, and taken again after a release it is still the orchestrator's. An answer that leaves a piece no open question brings the run back, and `rigger release` does by hand, with the pieces answered or resumed since; once nothing but waiting is left again the run holds itself again. A run started once every one of those questions is answered ends the hold itself.

A question holds no work by itself, and it shows from the moment it is raised until an answer stands, with each "I don't know" said to it and each claim on it. `rigger owed` lists every open one after the open obligations, with its spec and its age and never as overdue, and `rigger prime` counts them. `rigger watch` prints each one about its run's spec, whichever run asked it, and prints it again when it is restated, claimed on or an "I don't know" is said to it. A run that is ready to merge names them, or says there is none, in `rigger status`, at the end of `rigger run` and on the dashboard; a run started with no spec says nothing of them. A question is about a run's spec when both paths name one file of the project, however each is written; one that gives the path of a copy elsewhere, in a worktree say, is listed by `rigger owed` and `rigger prime` alone. Every agent a run starts on that spec, at a first launch, a re-attempt or a relaunch, is shown each question already asked about it, answered or not, whichever run asked it, and told not to ask one again. Where an answer stands it is given that answer and told to work and judge by it, so an answer reaches every agent started after it, in this run or a later one. An agent already at work on that spec under the headless Claude Code host is told too: before its next tool call it is given each answer recorded since it began, in the same words, and each decision that governs the spec, as it was recorded, once each. It is told only what the operator records, never an "I don't know", and of several answers to one question only the one that stands. Each telling is on the run's log as a decision of that agent, `told-<session>-<position>`, which names the session, the agent and each record given; `rigger graph --show <entry id>` prints what one says. To find the entries, run `rigger graph --lookup <id of your answer or decision>`: it lists those that name it once the run's next record is folded into the graph (any `rigger emit`, or the session's result). It shows ten matches at most and says how many it left out; adding the agent's unit as a second term ranks that agent's entry higher, though not always among the ten, so an entry missing from the list does not mean the agent was not told. An agent started after an answer was recorded has it in its first message, with no such entry. The critic `rigger critique` starts is told the same before each pass; its own questions stay in its critique, and an answer re-opens no critique already exhausted. rigger joins no questions: two about the same words show as two.

Live progress (`rigger progress <id> '<activity>'`) is presentation only and lives outside the log, in `.rigger/progress.db`, on one stream per run, so `rigger status`, the dash and the `rigger_activity` tool read the current run's reports and nothing older. A binary that predates the per-run streams wrote every run's reports to one shared stream. Refreshing the binary to one with per-run progress streams in the middle of a run drops that run's earlier reports from these views (a recorded stop-failure class included); each agent's line fills again with its next report, and nothing in the event log is lost.

## 3. Gates: the tools that judge

A gate is a shell command whose exit code is the verdict, declared once in the workflow's `gates:` library and referenced by name from stages:

```yaml
gates:
  test: { run: "npm test", kind: core }     # or cargo test, pytest, go test ./...
```

Anything scriptable can gate: compilers, linters, test suites, contract suites against a real server, an install smoke into a throwaway prefix, a syntax check on a script artifact - in any language, or several at once. Two rules:

1. **Gates mirror CI exactly** - same commands, same versions. A gate/CI mismatch means the loop green-lights what CI rejects, and agents "fix" the wrong failure.
2. **Know what the gates cannot see.** Every gate suite has a blind spot (a lock file masking fresh-resolve skew, non-compiled artifacts, behavior only a live server exercises). Name the blind spots in the spec and route their verification to the adjudicator as demanded evidence.

## 4. The MCP servers: Rigger's tools inside a session

`rigger` serves its tools over MCP on stdio in two shapes:

| Command | Who connects | Tools |
|---|---|---|
| `rigger mcp --spawn <id>` | one agent `rigger run` spawned | the lookup tools plus `rigger_emit`, `rigger_progress` and `rigger_scratch`, each bound to that spawn |
| `rigger mcp` | your own interactive session (`rigger setup` registers it in `.mcp.json`) | the read-only lookup tools `rigger_graph`, `rigger_ground` and `rigger_peers`, and what orchestrators talk by: `rigger_say`, `rigger_listen` and `rigger_messages` |

The CLI verbs (`rigger emit` / `rigger peers` / `rigger graph`) and the MCP tools hit the same store, so an agent, your session and a script all share one memory.

## 5. Context: what an agent is handed without asking

Granting tools is half the surface; the other half is what the driver feeds the agent up front. Per assignment, an agent receives its agent-file prompt, the path of the spec in a run started from one and the questions already asked about it with the answers that stand, the unit's own share of it (its criterion), and the **context slice**: the subgraph of decisions governing the files it is about to touch, the lessons attached to them, and what peers have already decided. Not the whole codebase, not the whole history - all the context it needs and only the context it needs.

During long work two things keep an agent current. What the operator records about the run's spec, an answer or a governing decision, reaches it before its next tool call, under the headless Claude Code host. What a concurrent agent decides it learns when it asks: `rigger_peers` reads the log at each call, so a peer's decision is there from the moment it is emitted.

### How a headless spawn is configured

A headless Claude Code session reads its hooks, MCP servers and subagents from its working directory, and a unit worktree is a fresh checkout: `.claude/settings.json` is machine-local, and a project's `.gitignore` usually ignores `.claude`. So the headless host hands the whole configuration to each spawn on its command line, as inline JSON, and writes nothing into the worktree (whatever lands in a worktree is committed with the unit's work):

| Flag | Carries | Built from |
|---|---|---|
| `--settings` | The spawn's own settings and hooks (the write guard, `rigger hook tell` before every tool call, and the stop hooks), with the SessionStart hook (`rigger prime`), the PreToolUse lookup guard (`rigger grep-guard` on `Grep\|Bash`) and the status line (`rigger status --line`) merged in | For what is merged in, the same installers and commands `rigger setup` writes into `.claude/settings.json`; the spawn's own hooks are the headless host's alone, but `rigger hook tell`, which `rigger setup` installs there too: it gives your own session what other orchestrators say |
| `--mcp-config` + `--strict-mcp-config` | Exactly one MCP server, `rigger`, bound to this spawn (`rigger mcp --spawn <id>`), and no other | The same installer `rigger setup` writes `.mcp.json` with |
| `--agents` | The `lookup` and `verify` fan-out helpers, with the rigger tools they declare pre-approved in `--allowed-tools` | The operator's copy of each, `.claude/agents/lookup.md` and `verify.md` in the checkout the command runs from, or for `rigger run` in the tree of the item it drives, where one exists, else the text `rigger init` and `rigger setup` scaffold there |

Every value has one home, shared with `rigger setup`: the binary for the settings and the server, and for the helpers the checkout the command runs from, which `rigger init` and `rigger setup` scaffold only where no copy exists, or for `rigger run` the tree of the item it drives. So the settings and the server an operator's session carries and those a spawn carries cannot drift, and the worktree needs nothing. A `rigger run` drives its spec's item in a tree of its own and reads the helper copies there, so the copies its spawns carry are the ones the item commits: a copy takes effect for a run once it is committed on the base the item is cut from, or on the item, and an uncommitted copy in the operator's checkout reaches no run: a `rigger run` start refuses while that checkout holds one that git's status lists and whose text the commit its item starts from lacks, unless git does not track the copy and it holds the scaffolded text. The helper copies are read once per command and folded into the definition a run pins, so a change to the ones its item's tree holds halts the next `rigger run` start until `--rebase-definition` accepts it, unless the run landed that change itself; a `rigger run` already driving keeps the copies it started with. A copy that cannot be read, does not parse, or names the helper the other file defines fails the command, and `rigger validate`, naming its file. A spawn is only a working spawn when its `rigger` server connects: the host reads the server's status from the session's `system/init` message, and any status but `connected` stops the session before its task runs and fails the spawn as a launch fault of class `unknown` whose message names the status. The usual cause is a `rigger mcp --spawn <id>` that could not start, for example in a checkout with no `.rigger/` store. The operator's own interactive session still reads `.claude/settings.json`; `rigger validate` warns when that file lacks the hooks, and `rigger setup` installs them.

What this means for you as an author: you rarely need to stuff context into prompts. Put durable knowledge in events (lessons, decisions), keep prompts about *role and method*, and let grounding deliver the knowledge at the moment it is relevant. A prompt that hardcodes facts about the codebase goes stale; a graph that stores them gets superseded properly.
