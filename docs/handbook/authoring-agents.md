# Authoring agents

An agent is one Markdown file in `.rigger/agents/<id>.md`: YAML frontmatter that declares its capabilities, and a body that is its system prompt. Adding an agent to the fleet is writing that file - no code, no registration step. `rigger validate` checks the result; any workflow stage can then reference the agent by its `id`.

## The file format

```markdown
---
id: implementer
model: opus
tools: [Read, Edit, Write, Grep, Glob, Bash, Agent]
isolation: worktree
recurse: true
---
You implement ONE fully-specified unit inside your worktree. Write the failing
test first, confirm RED, implement minimally, confirm GREEN, run the checks your
change needs, commit. The workflow's gates run the full battery on the commit.
```

### Frontmatter fields

| Field | Values | Meaning |
|---|---|---|
| `id` | string | The name stages and review panels use to reference this agent. Convention: lowercase, hyphenated, role-shaped (`planner`, `architecture-reviewer`). |
| `model` | a model the host offers, as the host names it (`opus`, say) | The model this agent runs at by default. A unit's spawn runs at the models the planner or the adjudicator chose for it, with this one tried after them; every other spawn, and a unit's agent no choice names a model for, runs at this one, except where a `rigger canary --model` pin replaces it. Where `model_ladder` is declared, its rung for the attempt runs in this one's place. Omitted, the host's default model runs. See "Model tiering" below. |
| `model_ladder` | list of models (or omit) | The models this agent runs at across a unit's attempts: the first on attempt 0, the next on each later attempt, the last once the list is spent. The attempt an answer gives a waiting unit is a later one too, though nothing failed, and its number can pass over one model of the list. Declared, it takes `model`'s place. |
| `fallback_model` | models joined by commas (or omit) | The models the host falls back to, in order, when the one a spawn runs at is unavailable, passed as `--fallback-model`. A unit's spawn whose choice states models carries the list built from that choice instead, and the canary passes none. |
| `effort` | an effort the host accepts (`high`, say), or omit | The effort this agent runs at by default, passed to the host as `--effort` when a spawn launches. A unit's spawn runs at the effort the planner or the adjudicator chose for it, where one was chosen. Omitted, no flag is passed and the host's default effort applies. Rigger checks nothing about the value: a number or a boolean is passed as its printed text, and a list or a mapping reads as omitted. |
| `tools` | list of tool names | The capability allowlist. The agent physically cannot call anything not listed - this is enforcement, not advice. See [tools-and-context.md](tools-and-context.md). |
| `isolation` | `worktree` (or omit) | `worktree` gives the agent its own git worktree on its own branch; it cannot see or corrupt another agent's files. Mandatory for anything that writes code in a fan-out. |
| `recurse` | `true` \| `false` | Whether the agent keeps the `Agent` tool and may dispatch subagents. `false` strips every spawn tool from the grant, whatever `tools` lists. Rigger's own personas are `recurse: true` so they can fan mechanical work out to the `lookup` and `verify` helpers (see "Fanning out" below); the built-in working discipline bounds that fan-out. |
| `advisor` | `false` \| `true` (or omit) | Whether the agent's session may consult the advisor, a stronger model the agent CLI's own settings can give every session as a tool. Omitted or `true` inherits that setting, so nothing changes until you declare otherwise. `false` launches the session with the advisor removed. Declare it on every role whose job is to judge someone else's work (review lenses, the adversary, the adjudicator, a critic): a judge gains little from consulting a stronger model mid-review, and the consultation is a large share of its session time. Leave it off the roles that plan and build. |

The body below the frontmatter is the agent's entire system prompt. Everything the agent knows about its job comes from three places: this prompt, the per-task assignment the conductor sends it, and the context slice it retrieves through grounding.

## Model tiering: the planner and the adjudicator choose, the persona is the default

A persona's `model:` and `effort:` are its default. The agent that reads a task chooses what each unit spawn runs at:

- **The planner** states, in each unit it proposes, the models and effort each of the unit's agents runs at, with one sentence why: a `run_at` on the `UnitProposed`, keyed by agent id (the unit's own agents, its review panel and its test author). An entry replaces that agent's earlier entry whole, and an agent a later proposal leaves out keeps its entry.
- **The adjudicator** of a unit's attempt may choose again when it rejects the attempt: its verdict line may carry a `run_at` of the same shape, keyed by the agent ids it is shown, which decides what the unit's later spawns run at and wins over the planner's entry for each agent it names. A speculation lane's adjudicator is not asked, and the `run_at` of an infra-fault reject, or of a later-round reject that converges to an approve, is not taken. When nobody says anything (a red gate, a crash, a reject with no `run_at`), the next attempt runs at the last choice.

Both choose from two sources, and neither binds:

- **The guidance file**, `.rigger/instructions/choosing-a-model.md`, the operator file of advice on which model and effort suit which work (see "Injecting instructions" below). Your project owns its advice; this chapter does not repeat it.
- **The host's list**: the models the session host offers, each with its effort levels, which `rigger run` asks the host for as it starts and states to the planner and to each adjudicator it asks to choose. A host that does not answer is stated as unknown, and the run goes on.

Rigger checks no choice against either: each model and effort reaches the host as written.

A unit spawn launches on its first chosen model and passes the later ones as `--fallback-model`, so the host tries each in order when the one before it is unavailable. The host keeps a fixed number of fallback places, which the guidance file states. Where the persona states a model, rigger keeps one of them for it, so that model is tried after the chosen ones; a chosen model past the places is not passed. When every model on the list is unavailable, the run holds, and its fix line asks you to fix the agent's configured model, restart `rigger run` with `--rebase-definition`, then run `rigger release`: in a git repository a run reads its agent files from its item's tree, so the fix is made there and reaches the run once committed onto the item. Each headless spawn's parked request and launch record name the model, fallback list and effort it was given and who chose them (the chooser with its reason, `persona` or `host default`), and a launch that falls to a fallback model writes one progress line, however often it falls.

The persona's `model:`, `effort:`, `model_ladder` and `fallback_model` run every spawn no planner chooses for: the plan-stage planner, a re-plan, the plan critique, a standalone review loop's tiers and `rigger critique`. The canary runs its tiers' personas the same way but passes no fallback models, and a `rigger canary --model` pin replaces a tier's model. They also run a unit's agent no choice names, and fill what a choice leaves out: a choice of effort alone keeps the persona's model, and a choice of models alone keeps its effort. Where neither states a value, the host's default applies. The `lookup` and `verify` helpers declare their own models in their files (see "Fanning out" below).

In a persona's `model:`, prefer the host's alias (`opus`, say) to a pinned model ID: the alias resolves to the host's current model of its tier at spawn time, so the default upgrades when the host does.

## Fanning out: the lookup and verify helpers

Two helper subagents live in `.claude/agents/`, where Claude Code discovers subagents; `rigger init` installs them in every project, and an existing copy is kept. The headless host also hands both to every spawn it launches (see [How a headless spawn is configured](tools-and-context.md#how-a-headless-spawn-is-configured)), so a unit worktree needs no copy:

- `lookup` (`haiku`) answers ONE question about ONE knowledge-graph node through the rigger graph tools. A persona dispatches one instance per graph node, in parallel, and never one per file: the graph is the lookup surface, and a per-file fan-out goes around it. A literal `Grep` is its last resort and is reported as a `GAP:` line so the graph gap gets fixed.
- `verify` (`sonnet`) runs a build, the gate battery, a test run or a reproduction and reports the exact result. A persona runs one at a time, because builds compete for the machine's CPU, memory and disk; the machine-wide build slots belong to gate commands alone. A reviewer never sends it the gate battery: its prompt carries the gate evidence for the tree it judges.

A persona needs `Agent` in `tools` and `recurse: true` to dispatch them. How to use them - which work fans out, how many run at once, what stays in the persona's own turn - is the built-in working discipline (below), so a persona file never restates it.

## Prompt-writing practice

The prompts that work share a shape. Study `.rigger/agents/adversary.md` for the strongest worked example.

**State the role and its lane - including what is out of lane.** "You review the reviews - you are NOT a parallel lens, and you do NOT render the final verdict" prevents the two most common review-panel failures (duplicated lens work, verdicts from the wrong tier).

**Define success in terms that resist gaming.** The adversary's prompt says success is *catching real problems, not converging*. A reviewer told to "approve when it looks good" converges early; a reviewer told its wins are the issues everyone else missed keeps digging.

**Demand evidence, not opinion.** "Cite file:line for every finding. Verify behavioral claims by running them, not by reading." Findings without citations get refuted by the adversary; make the evidence rule explicit in the lenses and the panel converges faster.

**Enumerate the specific defect classes to hunt.** Generic "find bugs" produces generic findings. The adversary's prompt names its quarry: concurrency races, lock-upgrade deadlocks, optimistic-concurrency edges, absent-value-sentinel inversions, the live-emit boundary, resource leaks. Every defect class your project has actually been bitten by belongs in a reviewer prompt - that is how a lesson becomes prevention.

**Wire the memory verbs in.** Any agent that decides something must be told to record it: "Record each planning decision with the rigger_emit tool (type DecisionMade) so the implementers inherit your reasoning." An unrecorded decision does not exist to the rest of the fleet.

**Leave an author's last line to rigger.** Every task rigger gives an author (the implementer, a speculation lane, the test author) ends with the hand-over contract: once its work is done, the session prints `RIGGER-HANDOVER` alone on its last line, after anything else it prints. A session that ends without that line is treated as stopped mid-work: rigger continues that session, uncharged, to finish and print the line, and past the infra limit it halts naming the hand-over. Each such rerun's `infra-retry` mark records the session's last line and its permission denials, which tell a refused tool call from a forgotten line. An author persona therefore asks for no final line of its own.

**Forbid the known cheats by name.** Prompts should expressly forbid: deferring scope ("follow-up", TODO comments), weakening or skipping a test to go green, suppressing warnings instead of fixing them, and any masking of a quality problem so a reviewer cannot find it. An agent that cannot finish must surface the hole, never hide it. If the work moves files, require the agent to confirm the deletion is actually in the commit (`git show --stat HEAD`) - orphaned sources pass every compile gate while failing every file-scanning one.

## Reviewer agents specifically

A review panel needs *diverse lenses*, not redundant ones. Give each lens one lane (architecture adherence; correctness and test rigor; domain-specific invariants) and keep panel prompts scoped to defects, not taste: a finding must be a contradiction, a factual error, a spec deviation, or a demonstrable bug - "I would have named this differently" is not a finding. Which findings block is the built-in review rule's call, never a persona's: wrong code, an unmet Done-when criterion and a missing test for a behaviour a Done-when criterion names block, and every other finding is a note that never fails the unit. Where the workflow has a check-in stage - a stage that needs the fan-out implement template - that stage fixes the run's notes once, before its gates; without one, the notes stay in the run's log for the operator.

The adversary must stay strict to stay useful. Calibrate it in one direction only: it may refute a lens finding as overreach solely when the finding is out of lane, describes an unreachable state, or is factually wrong on cited evidence. "Minor" or "inconvenient" never qualify. A softened adversary is worse than none - it launders defects as reviewed.

## Injecting instructions

Some rules apply to every agent regardless of its role: how code is shaped, how it is tested, what counts as done. Copying them into each persona drifts the moment one copy is edited, and an imported agent arrives without them. Rigger therefore composes every spawned agent's system prompt in layers:

```text
persona  +  built-in instructions (communication among them)  +  operator instructions
```

**The built-in layer** ships inside the binary and reaches every agent Rigger spawns, including an agent with an empty body, unless an operator file replaces or switches an entry off. It has three entries, injected in this order:

1. `engineering-principles` - the engineering law every change is held to: Clean Architecture, SOLID, DRY, KISS, YAGNI, TDD, and BDD where a behavior is operator-facing. Source: `crates/rigger-domain/src/instructions/engineering-principles.md`.
2. `working-discipline` - how every agent works: one pass by excellence; reading whole the spec a task names, the criterion being the part of it the unit builds - the test is what is true once the change lands, not the words of the criterion, a promise no criterion carries, not built but with nothing worse than before, is a question to record rather than the unit's failure, a cited document of purpose is read at the part cited, an unnamed mechanism is the builder's to choose by the engineering principles, and a doubt about what a person should observe, where the readings would give different results, is recorded as a question and claimed to hold the piece, which waits for the answer; a turn's end being the session's end - a headless spawn's process exits with its turn and nothing re-invokes it, so every job it starts (a command, one the host moved to the background on its timeout, a watch) is waited on inside the turn and its result read before the report, and a denied or blocked command is an error that names its alternative rather than the end of the turn; the hand-over an author's tree meets before it reports, each outcome with the check that proves it and no check owing a record (the checks its change needs run in its worktree, each to completion inside the turn; generated files committed with their inputs; tests table-driven - the cases of one behaviour over different values rows of one table run by one body, never copies of a test function that differ only in their values - and each table, fixture, helper, builder or oracle the author adds existing once, looked up where the project's test helpers live and moved to the shared home when a second test home needs it, duplication the author did not write named in its hand-over as the tree's debt and never lifted, checked by each added shape having been looked up where the project's test helpers live and each behaviour reading as one table; every sentence about the changed behaviour true at head, checked by reading the changed files' module docs and the docs of the changed items and of their callers, read from the graph at depth 1, against head, a renamed or retired name's old spelling counted to zero; nothing added that nothing reads; the red test's body untouched by the green commit; every fact the production delta states with one home; a whole-tree audit a rejection's pattern item requires fixing every site and recorded as each search with its hit count and each site fixed, never every hit listed; a probe that edits the tree run to completion and restored before the turn ends, never as a background job); no pedantry, a point dropped before it is raised when it is pedantic; the review method and its rule (never re-running a gate the evidence shows green, one targeted reproduction in a scratch worktree, and a finding blocking only as wrong code, an unmet Done-when criterion or a missing test for a behaviour a Done-when criterion names, every other finding - docs wording, naming, a fact with two homes, test shape, comment density, a record - a note that never fails the unit, fixed once before its gates by the workflow's check-in stage where it has one and otherwise left in the run's log for the operator); and fanning mechanical work out to the `lookup` and `verify` helpers. Source: `crates/rigger-domain/src/instructions/working-discipline.md`.
3. `communication` - how every agent communicates through the shared event log: record each decision and each review finding the moment it is made, check peers between actions, and supersede a peer's decision explicitly rather than contradict it silently. Source: `crates/rigger-domain/src/instructions/communication.md`.

Only an operator file named as an entry replaces or switches it off (see the operator layer below). Because the entries in force reach every spawn, a persona file carries only role-specific text: its role, its lane, its defect classes, its output contract and the project's anchors for a built-in rule (the hand-over's gate commands and test homes, say). A rule that applies to every role belongs in the instruction layer, never copied into each persona, where the copies drift the moment one is edited.

**The operator layer** is every `*.md` file in `.rigger/instructions/`, appended in filename order after the built-ins, each under a `## <file stem>` heading, except a file whose stem equals a built-in entry's name byte for byte (`communication.md`, say): with a body that is not blank it replaces that built-in's body in the built-in's own place, and with an empty or whitespace-only body it switches that built-in off, so neither the built-in nor the file is injected; either way the file is not appended. A near name (`Communication.md`, or a stem with a trailing space) replaces nothing and appends. Use a numeric prefix (`10-house.md`, `20-team.md`) to control the order. `rigger init` scaffolds the directory with a `README.md` that explains it; the README itself is never injected. `rigger init` and `rigger setup` also write `choosing-a-model.md`, an operator file of advice on choosing an agent's model and effort, where it is absent; an existing one is kept, and your project may rewrite it. In a git repository a run's agents are held to the layer its item's tree holds (see "The definition pin." below), and the reporters below read the main checkout's: the nearest directory holding `.rigger/workflow.yml` at or above your position, so a project set up below the repository root reports its own layer, and a worktree reports the main checkout's. Put project-wide house rules here instead of into personas, and keep each persona about its role.

**Reading the composed layers.** `rigger instructions` prints the main checkout's layer, which is what a run's agents are held to once its item commits the same files: the three built-in entries first, each labelled with its state - `(built-in)` with its shipped body, `(replaced by .rigger/instructions/<name>.md)` with that file's body, or `(switched off by .rigger/instructions/<name>.md)` with no body - then each operator file that shadows no built-in by name, or `(none)` when no such file remains. `rigger validate` prints a warning for each built-in an operator file replaces or switches off, and still succeeds. `rigger prime` gives every session a one-line summary of the layers in force, after the count of what is owed outside a run: the built-ins in force, a replaced one marked `(replaced)` and a switched-off one left out, then the count of the operator files that shadow no built-in, or no count when there is none.

**The seat.** The seat is the job of the operator's own session, the one you open in the project, as distinct from the agents a run spawns. It resolves like the instructions, from its own directory, `.rigger/seat/`: the built-in list holds one entry, `seat`; a `seat.md` with a body that is not blank replaces it, and a blank one switches it off; every other `*.md` file but `README.md` is appended after it in filename order under a `## <file stem>` heading, and a file that is not `*.md` is ignored. A file named for an instruction built-in (`communication.md`, say) is one more seat file there, and a `seat.md` under `.rigger/instructions/` is one more instruction file, so neither directory shadows the other's entries. The directory is read under the same project as the instructions, the main checkout's, from a subdirectory or a worktree alike. `rigger prime` prints the seat outside a run only, after the instructions-in-force line: a `# Rigger seat in force:` line naming `seat`, `seat (replaced)` or `none` and the count of the other seat files, then each section in force; a `.rigger/seat` directory or a seat file it cannot read prints one `# Rigger seat unreadable:` line naming the error, and prime goes on. Inside a run, in a spawn or beside a gate, prime neither reads nor prints it. The seat reaches no spawned agent, and it sits outside the definition pin: editing a seat file while a run is live changes nothing the run is held to.

**The definition pin.** Operator instruction files are part of a run's definition, alongside `workflow.yml` and the agent files. In a git repository a run reads its definition from its item's tree, the checkout of its item branch under the scratch root, and pins what it read as it starts: an edit reaches the run once committed onto the item there, and an edit in the main checkout changes no run's definition until it is committed onto that run's item: a start refuses, making no item, while the main checkout holds an uncommitted edit, one git's status lists, of a definition file that the commit its item starts from lacks, and its refusal names the file, that commit and what ends it. A few parts of the main checkout's `workflow.yml` still act on every start, as the working file holds them: its `store:` block; its `defaults.workdir`, which resolves the scratch root, and a start refuses an item whose own differs; the critic the start holds a new run to, with its ceiling; the code store's extractors; and its stages, whose uncommitted unit trees the start's sweeps keep beside those of the item's stages. An edit committed onto the item while its run is live changes the definition hash, and the next launch halts as a definition drift; a live run takes the edit when it is relaunched with `--rebase-definition`. A definition change the run lands itself, a unit whose change edits an agent file for one, re-pins the run to what it landed, so only an edit from outside the run halts. `rigger instructions` prints the main checkout's layer.

## Starting from an existing collection

You do not have to write a fleet from scratch. [agency-agents](https://github.com/msitarzewski/agency-agents) (MIT) is a collection of 200+ specialized agent definitions - engineering, testing, security, design, and a dozen other divisions - in the same Markdown-with-YAML-frontmatter shape Rigger reads. To adopt one:

1. Copy the `.md` file into `.rigger/agents/` and rename its identity field to Rigger's `id:` (lowercase, hyphenated, role-shaped).
2. Decide the frontmatter fields deliberately for YOUR loop: set the default `model` and `effort` by the judgment the role needs, which the planner and the adjudicator may replace for a unit's spawns (see "Model tiering" above), narrow `tools` to the minimum the role requires (reviewers get read-only), add `isolation: worktree` to anything that writes code in a fan-out, and grant `Agent` with `recurse: true` so the agent can dispatch the helpers.
3. Keep the body's role and workflow; strip platform-specific instructions that assume a particular editor or chat UI, and any rule the built-in layer already carries.
4. `rigger validate` confirms the fleet loads; a workflow stage can then reference the agent by `id`.

Treat imported prompts as first drafts: the checklist below applies to them the same as to agents you write yourself.

## Checklist for a new agent

1. Write `.rigger/agents/<id>.md` with its frontmatter fields decided deliberately (default model and effort? tools? isolation? recursion?).
2. Prompt: role + lane + out-of-lane, success definition, evidence rule, defect classes, memory verbs, output contract, forbidden cheats.
3. `rigger validate` - catches schema errors and dangling references.
4. Reference the `id` from a workflow stage or review panel ([authoring-loops.md](authoring-loops.md)).
5. First runs at autonomy `manual` or `auto_notify`: read what it actually does before you let it act silently.
6. When it fails in a new way, encode the lesson - into its prompt if it is agent-specific, into a gate if it is machine-checkable, into a reviewer's hunt-list if it is a defect class.
