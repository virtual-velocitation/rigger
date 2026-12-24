# 199: The facts of a run are on record

## Goal

Today a person who asks how a run ended, why its driver stopped, which workflow it followed, what an
agent knew when it worked, or who released a hold has to guess from traces. Afterwards they can read
each of these at the terminal, for any run that is not archived, and where a fact was never recorded
the answer says so in words. This serves the pillar "One record": the record itself says what
happened, so no reader works out its own version. A name in it is what was claimed when the act was
made: good for understanding a run, not for proving who did it. Anyone using the owner's account can
read all of it, agents included. Nothing is drawn here; later pieces of the console show these facts.
Every term means what it means in `docs/design/console-intent.md`.

## What exists today

- A run's start is recorded with its id, criteria, spec path and starting commit
  (`crates/rigger-domain/src/run.rs:92`). Its end is not: each reader works out "done" from the pieces
  (`crates/rigger-domain/src/ledger.rs:996`), and the driver only prints it (`src/cli/run.rs:1549`).
  A closing check that failed is recorded (`crates/rigger-domain/src/ledger.rs:686`).
- A plan the critique refuses until rigger gives up is recorded as its critique step giving up, not as
  the run ending. Where the spec was the cause, the spec's defect and the reason are recorded with it
  (`crates/rigger-conductor/src/conductor/planning.rs:504`); otherwise the reason is only in a lesson
  (`:310`, `:319`).
- An earlier run counts as over only because a later run started
  (`crates/rigger-domain/src/run.rs:253`). Nothing records that one run replaces another.
- A driver leaves a sign of life every 30 seconds (`crates/rigger-domain/src/progress.rs:582`,
  `src/cli/run.rs:836`) and no record that it stopped; a fault of its own leaves a hold with the
  fault's words (`crates/rigger-domain/src/run.rs:60`). The next start marks agent launches left open
  as interrupted (`src/cli/run.rs:1081`) and does not say the driver had stopped. No command stops a
  driver; interrupting one records no name and no reason
  (`crates/rigger-process/src/interrupt.rs:1`).
- Of what a run was started with, only a fingerprint is recorded (`crates/rigger-domain/src/run.rs:109`),
  and a new one when the run takes up a change (`:434`). It covers the workflow, each agent's
  instructions, the project's shared instructions and its own copies of rigger's helper scripts
  (`crates/rigger-config-files/src/config_store.rs:171`), so a reader can tell that something changed,
  not what. rigger's built-in instructions (`crates/rigger-domain/src/instructions.rs:49`) are not in
  it, and the run's start does not say which version of rigger ran it.
- The instructions each agent was started with, rigger's built-in ones in force included, are recorded
  whole with that start (`crates/rigger-domain/src/agent.rs:337`). An agent the run never started
  leaves none.
- The text each agent was started with is recorded whole (`crates/rigger-domain/src/spawn.rs:593`).
  Which memory records were in it is not listed. An agent that writes the change is given a pointer
  to the memory in place of its decisions, lessons and findings; planners and reviewers are given
  lists cut to a budget (`crates/rigger-conductor/src/conductor/prompt_context.rs:440`, `:453`).
  A retry's text also carries the last rejection (`crates/rigger-conductor/src/conductor.rs:2445`).
- A lookup in the memory leaves no record, through an agent's tools
  (`crates/rigger-dash/src/mcpserver.rs:499`, `:521`, `:581`) or at the terminal
  (`src/cli/observe.rs:639`, `src/cli/graph.rs:267`, `:836`).
- `docs/handbook/tools-and-context.md:99` describes the intended design: other agents' decisions reach
  an agent while it works. It is not implemented: the driver sends a session one message, its first
  (`crates/rigger-driver/src/driver/claude_code.rs:1734`), and those decisions are read only when an
  agent or a person asks (`crates/rigger-dash/src/mcpserver.rs:509`, `src/cli/observe.rs:645`).
- A search of the code's text is recorded only when the agent writes a line about it
  (`crates/rigger-domain/src/progress.rs:92`). Nothing records which records an agent acted on.
- A hold, a release, and a resume, which is also how more attempts are granted, say "operator" for
  anyone at the terminal (`crates/rigger-domain/src/run.rs:50`, `src/cli/hold.rs:37`,
  `src/cli/run.rs:492`). So does closing a piece by hand (`src/cli/hygiene.rs:1160`). Of these only a
  hold takes a reason (`src/cli/hold.rs:15`).
- A decision typed at the terminal takes whatever agent identity the caller passes, else the one its
  session carries, else none (`src/cli/graph.rs:913`, `:923`). Nothing checks it.

## Constraints

- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system.
- No command, flag or config key is added unless a criterion cannot be met without one, and then the
  hand-back names it. Where an act can already be done, its name and reason are given there, not by a
  second way.

## Done when

- [ ] When a driver has done all it can, the record says when the run ended and how: finished, a
  closing check failed, pieces left unfinished, or its plan refused.
  Finished means every piece complete and no closing check failed. A failed check is named, and so
  are the unfinished pieces, those out of attempts among them. A refused plan reads "ended with
  nothing built; its plan was refused", with the reasons, naming the spec's defect where that was the
  cause; if pieces had already landed, the refusal and what landed are both shown.
- [ ] When a driver stops for any other reason, the record says when and why, and the run does not
  read as ended.
  It stopped on a hold; on a fault, in the fault's own words; or because someone stopped or
  interrupted it.
- [ ] Someone at the terminal, the orchestrator included, can stop a driver and give a name and a reason,
  and the record shows both with the stop.
- [ ] A driver that is interrupted leaves a stop that reads "interrupted at the terminal, no name given,
  no reason given", never as a silent driver.
- [ ] When someone closes the last piece by hand, the run reads "every piece complete; closed by hand,
  closing checks not run".
  It reads finished only once the closing checks have run and none failed. One that had already
  failed stays named. Where the project declares no closing checks, it reads finished from the act.
- [ ] When a driver goes silent without recording a stop, a reader is told when its last sign of life
  was, and that nothing says the run ended.
  Once a later start finds that driver gone, the record says it had stopped, and that why cannot be
  told.
- [ ] When a driver takes up a run again, the record says when, and every earlier stop and ending of
  that run can still be read, in order.
- [ ] A run reads as replaced, and by which run, only when someone says so, at the later run's start or
  afterwards.
  Starting a later run, even with the same goal, replaces nothing. Anyone at the terminal can take it
  back, whoever said it: the run no longer reads as replaced, and both acts stay on record.
- [ ] For any run, a reader can see its whole workflow and everything its agents were instructed with, as
  it was at the start, even after the project or rigger has changed or removed it.
  That is each agent's instructions, the project's shared instructions, its own copies of rigger's
  helper scripts, and rigger's built-in instructions as that version of rigger carried them.
  A change to any of it during the run is on record, with when and what changed.
- [ ] What an agent was given, looked up, searched for and said it acted on is listed for each start of
  that agent, so a second attempt's entries never show under the first's.
- [ ] For each start of an agent, a reader can list the memory records it was given before it began,
  and open each one.
  A record counts only when its own words were in the text: one merely named, or cut to fit a budget,
  does not. With none, the list reads "none". "The last rejection" has a line of its own, which opens.
- [ ] A reader can list what an agent looked up in the project's memory while working: what it asked,
  and which records it got back, or that nothing was found.
  What a helper it sent looked up is listed as the agent's, marked as the helper's.
- [ ] The terminal lists every search of the project's files an agent typed, alone or inside a longer
  command, without the agent having to declare it.
  Printing a project file and filtering it for a word is a search. A search of file names is listed,
  marked as a search of names. Only reading a file, or filtering the output of a build or a test, is
  not a search. If rigger saw only some,
  the list says so; if it could see none, it says "not recorded", never "none".
- [ ] An agent can say which records it acted on, meaning those that changed a choice it made, or say
  "none", which reads differently from not having said.
  A record it names but never received shows its statement and "nothing shows it received this".
- [ ] Each act on a run or its memory reads as who it was recorded as: rigger itself, which agent on
  which piece, the orchestrator by name, or someone at the terminal.
  The acts are a start, a hold, a release, a resume, granting more attempts to a named piece, stopping
  a driver, saying a run is replaced, taking that back, closing a piece by hand, and a decision. With
  no name given it reads "at the terminal, no name given", never as the owner or the orchestrator.
- [ ] Each hold, release, resume, grant of more attempts, stopping of a driver, replacement and taking
  back shows the reason given, or "no reason given".
- [ ] rigger's own credentials, the agent's token and the store's connection string, are masked
  wherever they occur in what this piece records.
  That includes searches, lookups, the stored workflow and instructions, a fault's own words and reasons.
- [ ] Every fact above can be read at the terminal for an earlier run as well as the latest, and one
  that was not recorded reads "not recorded at that time".
  This is answered fact by fact: a run already going when this arrives has a recorded ending, and that
  answer for the workflow it was started with. It never reads as a zero, a blank or "none".

## Out

- Any page or drawing of these facts.
- Delivering memory records to an agent while it works, and putting on record that each "reached it
  while working": its own piece of work, recorded as owed under the id
  `owed-peer-decisions-reach-a-working-agent`, not this spec.
- Acts done at the page, and the owner as the one who did them: recorded by the piece that builds
  those acts, beside the kinds above.
- The orchestrator taking a matter, what it waits for and by when: the piece on what needs the owner.
- The owner's own words, the goal text and who wrote it, and every plain-words account.
- A run waiting for an answer: the piece that builds questions to the owner.
- How long without a sign of life counts as none, and whether a run is live.
- Whether a run's work is found on the main line.
- Striking text from the record: a later piece. Nothing recorded here is kept where a strike could not
  reach it.
- Finding or masking any secret but rigger's own credentials, and proving who did an act.
- Which kind a decision is, and what is kept once a run is archived.
- Filling in these facts for runs from before this.
- Judging whether a record an agent was given changed what it did.
