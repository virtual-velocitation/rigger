# 203: An agent at work hears what its peers decide

## Goal

An agent at work hears what has been decided about its work, while it works, without asking. A
ruling addressed to its piece or its run reaches it. So does a decision about a file it is changing,
and it learns when one it heard no longer holds. Today a decision is on record the moment it is made
and nobody is told: an agent hears it only if it looks.

It serves "A shared mind" (`docs/vision.md`): an agent works from what its peers know now, not what
they knew when it started, and a person's ruling binds every agent after it, those already at work
included. It serves "One record": what an agent was told, and when, can be read. It serves "A goal
becomes finished work": nobody carries a ruling to an agent by hand.

This runs after specs 201 and 202; it uses spec 201's way to raise a question. Spec 204, which runs after this one, has agents meet through the same channel. Nothing here seats
anyone or holds a conversation.

## What exists today

| How one agent's words reach another | What it does | Is it what this needs? |
|---|---|---|
| Peers lookup (`crates/rigger-dash/src/mcpserver.rs:509`, `src/cli/observe.rs:645`) | Reads peers' decisions, lessons and findings when an agent or a person asks | No. The hearer must ask |
| Emit (`crates/rigger-dash/src/mcpserver.rs:376`, `src/cli/graph.rs:897`) | Puts a decision, lesson or finding on record at once | Half. It is the speaking side; nobody is told |
| Progress (`crates/rigger-dash/src/mcpserver.rs:451`, `src/cli/observe.rs:174`) | One line of what an agent just did, kept apart from the run's log (`crates/rigger-store-sqlite/src/progress_store.rs:202`) | No. Not on the record, and no agent is given it |
| The driver's message (`crates/rigger-driver/src/driver/claude_code.rs:1734`) | The one message a session is sent, its first | No. Once, before the work |
| Result (`src/cli/run.rs:2336`, `crates/rigger-domain/src/agent.rs:371`) | What an agent hands back when it ends | No. After the work |

- The handbook says a peer's decision reaches an agent in the middle of its work without polling
  (`docs/handbook/tools-and-context.md:99`). The code does not do it, and agents are told to check for
  themselves between actions (`crates/rigger-domain/src/instructions/communication.md:4`). The gap is
  in the code, not in the handbook.
- The interface every host sits behind starts an agent and waits for its end
  (`crates/rigger-domain/src/agent.rs:371`). It has no way to say something to an agent at work.
- One sentence does reach a session at work today: a hook the host runs refuses a tool call with
  words (`src/cli/guard.rs:275`, `:601`). Nobody has tried whether words can arrive when nothing is
  refused.
- Not verified: where rigger masks its own credentials today; whether a writer can yet say which kind
  a decision is (`docs/design/console-intent.md`, "Two kinds of decision"). If none can, marking a
  decision as about the project is part of this work.

## Constraints

- A **ruling** is only what is recorded as the owner's or the orchestrator's. Anything else is a
  **peer's choice**. A **part** is any file, whether or not rigger can read into it. An agent's
  **peers** are the agents of its run.
- A ruling binds a piece when it is addressed to that piece or to the whole run. Whoever records it
  decides that by addressing it.
- An **action** is one tool call, or what the first piece's finding names as that host's nearest. A
  host with nothing that runs before an action is a host that cannot tell. An agent's **next start**
  is the next attempt on the same piece, or the same session continued.
- rigger masks its own credentials and nothing else. They are the ones spec 199 names, on one list
  held in one place. Any other secret an agent records is kept and told as written.
- A name on a record is what was claimed, not proof. This stops mistakes, not someone set on passing
  as another, and the handbook says so.
- Where a criterion says an agent is told something, that is what is checked, not that it acts on it.
- rigger stays agnostic to which host runs the agents. What telling an agent at work needs from a host
  sits behind the host interface, and a host that cannot give it is still a host rigger runs.
- What an agent was told is listed as spec 199 lists what it was given. No second list is made.
- An agent that answers what it hears uses spec 201's way to raise a question. No second way is made.
  Whether its piece waits while that question is open is spec 202's rule and no other.
- The event log's vocabulary stays closed: no event type is added, and each new fact rides an existing
  type as a status or a meta key (`.rigger/gates/content.sh:27`).
- Nothing assumes a language, a workflow or an operating system. No command, flag or config key is
  added unless a criterion cannot be met without one, and then the hand-back names it.

## Done when

Each piece lands on the ones before it. The lines under a piece are what a tester checks.

- [ ] What each host can be told in the middle of an agent's work is known and written down, and
  rigger tells an agent at work through the host interface.
  - For each host rigger drives, whether an agent on it can be told something in the middle of its
    work when nothing of its own was refused has been tried.
  - What was found, and what counts as one action on that host, is written where the host interface is documented (`docs/architecture.md`,
    "The agent driver").
  - Every piece below is built on that answer, given through the host interface.
- [ ] An agent at work is told the rulings, decisions and answers that concern its work, and nothing
  else.
  - It is told, in full, a ruling addressed to its piece.
  - Every agent at work in a run is told, in full, a ruling addressed to the whole run.
  - It is told, in full, a decision that names a part it has changed or was given to change.
  - What a piece has changed is read from the changed files of its work, whatever changed them, a
    helper's changes included, on any host.
  - What it was given to change comes from the plan of its piece, where there is one.
  - What it has only read is what rigger can see of its reading.
  - For a decision that names a part it has only read, it is told in one line that the decision
    exists and how to read it, and not its words.
  - A decision that names a file rigger cannot read into, such as a configuration file, is told by
    the same rules as any other.
  - An answer to a question is told by the same rules as a decision.
  - A lesson or a finding is never told to an agent at work.
  - An agent is told each decision once, and never its own. The one case of twice: a one-line notice
    becomes the full decision the moment the agent goes to change that part.
- [ ] An agent is told at the moment a decision starts to concern it, and told again when one it heard
  no longer holds.
  - When the agent has already touched the part, it is told before its next action after the decision
    is recorded.
  - When it has not, it is told when it first touches the part, before its next action after that.
  - A decision replaced before the agent heard it is never told; the agent is told only the newest.
  - An agent still at work that was told a decision later replaced, taken back or denied is told that
    it no longer holds, with what replaced it, or that nothing did.
- [ ] The right agents are told: peers of the run, every live run for a decision about the project,
  and never a reviewer before its own verdict.
  - A working note of one run is never told to an agent of another run.
  - A decision whose kind is not recorded is treated as a working note of its own run.
  - Whoever records a decision can mark it as about the project.
  - A decision about the project is told, by the same rules, to agents at work in every live run.
  - A reviewer is never told another reviewer's view of the change it is judging before it gives its
    own verdict, even when that view was recorded as a decision.
- [ ] What an agent is told says what it is and what to do with it, and what an agent records is safe
  to tell.
  - What an agent is told says who it was recorded as, that the name is a claim, and that nobody has
    reviewed it.
  - It says what to do with it: a ruling is followed; a peer's choice is weighed and never replaces
    the task.
  - It says which to follow when two things it was told disagree: a ruling over a peer's choice; the
    owner's ruling over the orchestrator's; otherwise the newer, and the agent raises a question.
  - What an agent at work on a piece records reaches others as a peer's choice, whatever it calls
    itself and whatever name it carries.
  - An agent is told that when what it hears undoes its work or contradicts what it was told, it says
    so by raising a question, and that question names what it heard.
  - It is told that while its own question about a ruling is open it keeps working on the rest,
    unless it cannot tell what to build or the harm could not be undone.
  - It is told that when it sets a peer's choice aside, it says so in what it hands back, in one line
    with the reason.
  - An agent told a peer's choice that hands back no such line reads only as told and silent: never
    as having kept to it, never as not having heard.
  - A reviewer is told that such silence is a reason to ask why, and that the builder is sent back
    only if something breaks.
  - Each credential on rigger's own list is masked in a record before it is recorded and before it is told.
  - Every agent is told before it starts that what it records is kept, cannot be withdrawn, and may
    be told to other agents at once.
- [ ] A decision that could not be told in time still reaches whoever acts next, and never reads as
  the builder's fault.
  - On a host that cannot tell an agent in the middle of its work, the agent is told at its next
    start, whether a new attempt or its session continued, and the record says it was told then and
    why.
  - On such a host, whoever acts next on that piece is given the decision and told that the builder
    did not hear it.
  - A decision recorded after an agent's work ended reads for that agent as "not told, the work had
    ended".
  - A ruling addressed to a piece or to its whole run, recorded after that piece's builder ended,
    sends the builder back with the ruling as the reason.
  - That return never reads as a rejection for breaking the ruling.
- [ ] A reader can see what each agent was told, the owner and the orchestrator see what is recorded
  under their name, and a decision taken back reads so everywhere.
  - For each start of an agent, a reader can list what it was told while working: each record, when,
    and whether in full, as one line, or at a later start.
  - That list says that reads rigger could not see may be missing from it.
  - Where rigger cannot know whether an agent touched a part, the record says "not known", never that
    nothing matched.
  - Every ruling recorded under the owner's name or the orchestrator's shows, from the moment it is
    recorded, in the list of what is owed and in the watch of the run, as a question does under spec
    201.
  - A decision taken back reads as taken back wherever it is cited, a finished review that gave it as
    a reason included.

## Out

- Seats, meetings and conversation between agents: spec 204. A remark of a meeting is never a
  decision, and nothing here delivers one.
- Showing any of this on the console page, and striking text from the record: the console's work.
- Proving who recorded something. A name stays a claim.
- Judging whether an agent acted on what it was told.
- Which findings stop a change: spec 130. A piece that waits for an answer: spec 202.
