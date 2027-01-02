# Rigger: Reference Architecture & Blueprint

> **Status:** Reference architecture. **[AS-BUILT] (implemented in Rust).**
> **Subject:** `Rigger`, a standalone, general-purpose, multi-agent development-loop
> harness, published as a public Rust crate (`cargo install --git https://github.com/virtual-velocitation/rigger`).
> **Scope:** the complete blueprint to reproduce the harness from scratch: the
> orchestration core, the declarative config model (agent files + workflow YAML), the
> event-sourced knowledge-graph memory layer, the read-only observability dashboard, and
> the pluggable seams (event store, agent driver, grounder).
>
> **This is Rigger's canonical architecture doc.** It is the front door and the top of
> the documentation tree: it orients a newcomer to the system that exists today and links
> to the deep-dive addenda. Every claim here is grounded in the current source under
> `src/` and the commands the binary actually exposes. The proposed records in the ADR
> section stay PROPOSALS until ratified; they are not yet written into `docs/adr/`.
>
> **This document is self-contained.** It explains, in its own words, the problem each
> design solves; a reader needs no other repository, product, or history to follow it.
>
> **Addenda (the deep dives; this document orients and links):**
> - [Pit of Success](architecture-addendum-pit-of-success.md) - makes rigger's existing
>   guarantees reachable, visible, validated, and self-documenting; records the
>   load-bearing decisions (base default, cross-run graph, gate authority) that must not
>   be naively "fixed".
> - [Context Management](architecture-addendum-context-management.md) - keeps the context
>   graph correct and bounded as it grows: disposition-expiry, safe dedup, sleep-phase
>   consolidation, and one unified event-sourced knowledge graph (code + design intent +
>   decisions) surfaced in the dash; records the invariants (event-log-is-truth, project-
>   and run-scoping, safe-superset recall) that must not be naively "fixed".
> - [Loop Execution at Scale](architecture-addendum-loop-execution-at-scale.md) - runs a
>   campaign as a dependency-scheduled, self-healing fleet of worktree-isolated runs (fractal
>   isolation: the run is to the campaign what the unit is to the run), keeps the driving
>   binary current with the source it integrates, and right-sizes parallelism to the host.
> - [Concept Graph](architecture-addendum-concept-graph.md) - the project-agnostic concept
>   layer: an event-sourced derivation that groups the code and design-intent nodes into the
>   ideas a project is about, so the graph can be read at the altitude of a concept.
> - [Graph Inspector](architecture-addendum-graph-inspector.md) - the human-facing
>   knowledge-graph inspector: three lenses as an abstraction ladder, subject-by-lens
>   re-projection, directed call queries with conservative resolution, and the rationale
>   overlay ("why is this here?").
> - [Grounding as a Tool](architecture-addendum-grounding-as-tool.md) - pushes only the small
>   deterministic intent layer into an agent's prompt and serves the large reference bulk on
>   demand through a real graph query tool, removing a measured push-truncation defect.
> - [Mission Control](architecture-addendum-mission-control.md) - the console a person keeps
>   open while rigger runs: eight views folded from the event log at any position in time, the
>   fold and the graph engine running in the page as WebAssembly built from the library's own
>   projection code, a fleet board for every project on the machine, and two guarded actions;
>   it is the page the dashboard serves (section 7), and its Knowledge tab takes the graph
>   inspector's place.
> - [The World Authority](architecture-addendum-world-authority.md) - one resident
>   conductor per project parents every subprocess (ending work by handle, never
>   inference) and runs a world reconciler that converges the filesystem toward a
>   desired state derived from the event log; git is the retention system, disk holds
>   only what is live, and the command line is a client.
> - [Native Claude Code integration](architecture-addendum-claude-code-integration.md) -
>   rigger owns the run as a supervised process, hosts every agent as a headless Claude
>   Code session it reads through the typed message stream, holds the run through an API
>   or credential outage and resumes it by itself, and meets the operator's session
>   through a plugin; every seam is a documented Claude Code surface.
> - [The Owned Store](architecture-addendum-the-owned-store.md) - the storage engine under
>   the hive's memory, written in the tree with no database engine underneath: the log is a
>   sequence of sealed per-run segments, the graph is a memory-mapped queryable file, and a
>   project is mounted only while it has workloads, admitted against a measured machine-wide
>   memory budget.
> - [The Code Store](architecture-addendum-the-code-store.md) - the code-derived half of the
>   graph, held as stamped per-commit snapshots of each file's facts with every cross-file
>   rule resolved at read, and joined at read with the record graph the event log folds.

---

## How to read this

Sections tagged **[AS-BUILT]** describe what the Rigger crate now implements: what a
section specifies is code you can read under `src/`. The single sentence that frames
the whole design:

> **Rigger is dev-loop *machinery* with the project cut out: every project-specific
> thing (a particular language, build tool, memory system, gate, or codebase) is
> user-supplied *content* (agent files, a workflow YAML, gate commands), and Rigger
> itself ships knowing none of it.**

The reader who wants the 5-minute version: section 1 (what it is) -> section 2 (the
picture) -> section 3 (the declarative model) -> section 5 (the memory layer). The
reader reproducing it: read all of it.

---

## 1. What Rigger is, and what it is not

**Rigger turns a *spec* into *integrated code* by orchestrating a fleet of AI agents,
and it remembers every decision they make in a self-reinforcing knowledge graph so the
next agent is never blind to what the last one decided.** It is the *producing* loop
(spec -> code); an adversarial *review* loop is a stage inside it.

**It is:**
- A **single Rust binary** (cargo-installable) + a **public Rust crate** (`cargo install --git ...` / a library dependency).
- **Language-/project-agnostic.** It knows nothing about your build tool, test runner,
  tracker, or domain. You bring those as config.
- **Declarative.** The agents are **definition files**; the flow is a **workflow YAML**
  shaped like a GitHub Actions DAG. Reconfiguring the loop is an *edit*, never a recompile.
- **Memory-first.** An embedded **event store** (the append-only truth) projects a
  **bi-temporal knowledge graph** (the queryable map) that scopes each agent's context to
  *exactly* its blast-radius and makes concurrent agents aware of each other's decisions.

**It is NOT:**
- Tied to any one editor or agent runtime. The default agent driver hosts the `claude`
  CLI as a headless subprocess session; running *inside* an editor's workflow tool (over an MCP
  server) is an *optional* driver, not a requirement.
- Tied to a database server. The default event store is embedded SQLite (zero-dependency,
  single file). A shared server backend is compiled into every build behind the same trait
  and selected **by configuration**, never a recompile (section 5.1.1).
- Opinionated about your gates. A gate is "a command that must exit 0". `cargo test`,
  `go test`, `pytest`, `npm test`, a custom lint: all just YAML.

### The machinery / content split (why "no current config exists")

```
        what any dev loop contains                 where it lives in Rigger
   +---------------------------------+     +------------------------------+
   | MACHINERY  (general)            |     | MACHINERY  ->  the Rigger crate|
   |  conductor . ledger . DAG .     | ==> |  (Rust: conductor, eventstore, |
   |  gates . autonomy . fan-out .   |     |   contextgraph, drivers, ...)  |
   |  review . knowledge graph       |     +------------------------------+
   +---------------------------------+     +------------------------------+
   | CONTENT   (project-specific)    | ==> | CONTENT  ->  YOUR repo's config|
   |  project gates . project        |     |  agents/*.md . .rigger/*.yml . |
   |  memory . code corpus . review  |     |  gate commands . grounding src |
   |  lenses . the spec              |     |  (this repo is one EXAMPLE)    |
   +---------------------------------+     +------------------------------+
```

The split is the whole design: the loop's mechanics are generic and live in the
crate; everything the loop must know about a particular project arrives as that
project's configuration. Nothing in the crate names a language, a build tool, or
a codebase - which is why a fresh checkout of Rigger contains no working config,
only the machinery and a worked example.

---

## 2. Architecture at a glance  **[AS-BUILT]**

```mermaid
flowchart TB
  subgraph CFG["CONFIG (your repo - the only thing you write)"]
    AG[".rigger/agents/*.md<br/>(id . model . tools . prompt)"]
    WF[".rigger/workflow.yml<br/>(DAG: stages . needs . gates . autonomy . store . dash)"]
  end

  subgraph CORE["RIGGER CORE (Rust - the published crate)"]
    direction TB
    LOADER["config loader<br/>(parse agents + workflow -> runtime DAG)"]
    COND["conductor<br/>(execute the DAG . sole state writer)"]
    LEDGER["ledger / projector<br/>(durable run state)"]
    GATES["gate engine<br/>(run . evidence . pause)"]
    SAFE["safety<br/>(remediate . escalate)"]
    LOADER --> COND
    COND --- LEDGER & GATES & SAFE
  end

  subgraph SEAMS["PLUGGABLE SEAMS (traits, chosen by config)"]
    direction LR
    ES["EventStore<br/>sqlite (default) | kurrentdb (server)<br/>selected by store resolution"]
    DR["AgentDriver<br/>claude_code (headless claude sessions, default) | workflow (MCP)"]
    GR["Grounder<br/>symbols (default) | grep | nop (explicit opt-out)"]
  end

  subgraph MEM["MEMORY + OBSERVABILITY"]
    LOG[("event log<br/>append-only, bi-temporal")]
    CG[("knowledge graph<br/>projection: code + design + decisions")]
    DASH["dashboard<br/>fixed-address machine singleton"]
    LOG -->|project| CG
    CG --> DASH
  end

  CFG --> LOADER
  COND <-->|spawn agents| DR
  COND -->|append events| ES
  ES --- LOG
  LOG -->|subscribe all| COND
  CG -->|scoped subgraph + pull tools| COND
  GR -->|top-k refs| COND
```

**Three hard seams, one philosophy:** *the core depends on traits; the impls are
chosen by config:*

| Seam | Trait | Default impl | Optional impl | Chosen by |
|---|---|---|---|---|
| **EventStore** | `append` / `read_stream` / `read_all` / `subscribe_all` | `sqlite` (embedded, 1 file) | `kurrentdb` (server backend) | **store resolution** (section 5.1.1): a flag, an env var, a secret file, or the committed `store:` selection - never a recompile |
| **AgentDriver** | `spawn(agent, prompt, opts, emit) -> result` | `claude_code` (headless `claude` sessions) | `cli` (the blocking subprocess host `rigger canary` probes with) | the composition root |
| **Grounder** | `ground(query, k) -> Vec<Ref>` | `symbols` (structural; the unset default, compiled into the binary) | `grep` (self-contained substring search) and `nop` (the explicit, named-only opt-outs) | config |

---

## 3. The declarative model: the heart of "reconfigure by editing, not coding"  **[AS-BUILT]**

Two file kinds, both in the *consuming* repo. Rigger reads them; it ships neither.

### 3.1 Agent definition files: `.rigger/agents/<id>.md`

Markdown-with-YAML-frontmatter, so an agent definition drops in verbatim.

```markdown
---
id: implementer
model: sonnet
effort: high                 # passed to the host as --effort; absent leaves its default
tools: [Read, Edit, Write, Grep, Glob, Bash]
isolation: worktree          # run in an isolated git worktree
recurse: false               # no Agent tool => cannot fan out (runaway-proof)
---
You implement ONE fully-specified finding inside your worktree. Write the failing
test first, confirm RED, implement minimally, confirm GREEN, run the checks your
change needs, commit. The workflow's gates run the full battery on the commit.
```

The agent file is a **pure capability + persona declaration**, with no flow logic. The flow
references it by `id`.

In a git repository a run reads its definition (these agent files, the workflow of section 3.2
and the operator instructions in `.rigger/instructions/`) from its item's tree, the checkout of
its item branch under the scratch root, and pins what it read as it starts. An edit reaches a
run once committed onto the item there, and a live run takes it when relaunched with
`--rebase-definition`; `rigger instructions` prints the main checkout's layer. The main
checkout's workflow still gives every start the event store, the scratch root
(`defaults.workdir`, and a start refuses an item whose own differs), the seats whose meeting on
the spec's text a new run waits for, the code store's extractors, and the stages whose uncommitted
unit trees the start's sweeps keep beside those of the item's stages. A start refuses, making no item, while the
main checkout holds an uncommitted edit, one git's status lists, of a definition file (the
workflow, an agent, an instruction or a helper copy) that the commit its item starts from lacks,
naming the file and that commit. A start refuses too while its item's copy of the spec, the one
in the commit the item is at or is about to be cut from, is another text than the main checkout's,
naming the item, the spec and what makes the two the same, and leaves what a dead driver recorded;
a start that adopts a run already going, as every relaunch does, says the difference in one line
and goes on. Two texts that differ only in how their lines end are one.

### 3.2 The workflow YAML: `.rigger/workflow.yml`

GitHub-Actions-shaped: a DAG of **stages**, each with `needs:` edges, each binding an
**agent**, optional **gates**, and an **autonomy** level. *This* is the loop: the
stage sequence an orchestrator would normally hardcode
(`ground -> plan -> red -> green -> verify -> review -> integrate`) is data anyone can
rewrite. Two top-level keys configure the machinery around the loop: `store:` selects the
event-store backend (section 5.1.1) and `dash:` opts the always-on dashboard in or out
(section 7).

```yaml
# .rigger/workflow.yml - a GitHub-Actions-style DAG for the producing loop
store:                                      # the committed event-store selection (section 5.1.1)
  backend: sqlite                           # sqlite (default) | kurrentdb (shared server)
  # url: kurrentdb://db.internal:2113       # optional NON-SECRET host/port for the server backend;
                                            # credentials never ride this committed file
dash: on                                    # on (default) | off (suppress the always-on dash)

defaults:
  autonomy: manual                          # manual | auto_notify | silent
  grounder: symbols                         # symbols (default) | grep | nop (explicit opt-out)

  # The review panel, declared ONCE and applied to every implementer
  # unit. Each unit reviews ITSELF with this panel inside its own lifecycle (section 4.1).
  review:
    meeting: true                           # they talk with the unit's builder; absent, they run as steps
    lenses: [reviewer.architecture, reviewer.technical]   # the expert lenses
    adversary: devils-advocate              # holds the change to a higher bar than the lenses
    adjudicator: chief-judge                # neutral judge: decides what the meeting cannot settle

gates:                                      # reusable gate library (commands)
  build:   { run: "cargo build",                    kind: core }
  test:    { run: "cargo test",                     kind: core }
  lint:    { run: "cargo clippy -- -D warnings",    kind: elevated }
  custom:  { run: "./scripts/my-invariant.sh",      kind: elevated }

stages:
  plan:
    agent: planner
    produces: dag                           # decomposes the spec into a unit DAG
    coverage: required                      # block if a spec criterion has no unit

  # Each unit runs its WHOLE lifecycle here: implement (red -> green in a worktree) ->
  # the unit's gates -> review OF THIS UNIT -> integrate. A reject or a gate
  # failure feeds back into this same unit's remediation loop; it integrates only on
  # approve + green gates (on_pass: merge).
  implement:
    needs: [plan]
    agent: implementer
    strategy: fan-out                       # one agent per ready unit, in worktrees
    partition: by-blast-radius              # overlapping radii never run at once
    gates: [build, test, lint, custom]      # red -> green enforced; the full final set
    on_pass: merge                          # land + advance the code store + record, per unit
```

**The YAML -> runtime mapping** (loader, section 4.1): each `stage` becomes a node in the
run DAG; `needs` are the edges; `strategy: fan-out` + `partition` triggers the partitioner +
the AgentDriver per unit; `gates` are looked up in the `gates:` library and run via the
gate engine; `autonomy`, declared on a stage or in `defaults` and never on a gate, says whether
the stage's units pause for a person (section 4.3). A stage with `produces: dag`
runs an agent whose output *extends* the run DAG (the living-DAG / `spawnUnit` mechanic).
`defaults.review` is the panel every implementer unit reviews itself with; a
stage's own `review:` block overrides it.

**Review is PER UNIT, not a downstream stage.** Review and integration
happen *inside each implementer unit's lifecycle* (section 4.1) - there is no separate
`review` or `integrate` stage. Once a unit's own gates are green, it reviews ITSELF
through the effective `review` panel (the stage's override, else `defaults.review`): in a
meeting where the panel says `meeting: true`, as `rigger setup` writes it, else as a sequence of
steps run in order.

**A review that is a meeting.** The seats are the agent of every lens and adversary step, each
once, and the unit's builder; the adjudicator is the decider. It goes in exchanges. Every reviewer
is started at once in a session that stays open (section 6) and speaks: first whether the code
delivers the criterion, then what is wrong in it. When none is at work and any reviewer's last word
is a remark, the builder is given every remark in one message, in the session that built the unit,
and answers each by changing the code or by saying why it stands. A change is committed, a file it
leaves with no answer (section 4.1) is asked of the builder alone, and then the unit's gates run on it
before anyone else is asked, a red one going back to the builder there, uncharged. Every reviewer is then given the others' words, the answer and the change, and owes a
turn. The unit is approved, with no adjudicator called, when every reviewer's last word, said with
everything on record before it, is that it has nothing to add. A point a reviewer holds for the decider,
a reviewer with no asks left that has not settled, or a claim that waits for a verdict calls the
adjudicator once the room is quiet, given the conversation, to rule on what is open alone. Its
reject is charged as any other, and the next attempt's review is a new meeting. A seat is asked at
most eight times in an attempt, and a builder whose asks run out on a red gate, or on a file it has not
answered for, fails the attempt on that gate or that file. No finding is recorded and no note is left. Who is asked next is one rule, which a spec's
meeting is read by too (`crates/rigger-domain/src/review.rs`), over the turns on the run's
record, so nothing a meeting needs to go on lives only in a process. `rigger validate` refuses a
meeting with no reviewer, with no adjudicator, with `later_rounds: finders` or on a stage no
agent builds.

**A review of steps.** The map form declares the canonical sequence of the three kinds:

1. **Lenses** (`review.lenses: [...]`) - the expert reviewers (architecture,
   technical/sdet, ...) review *this unit's diff* in parallel and emit their findings to
   the log.
2. **Adversary** (`review.adversary: <id>`) - a single agent that runs AFTER the lenses
   and reviews *the lenses' output* and the diff, trying to **prove the lenses wrong**: it
   holds them to a HIGHER bar, surfaces the substantive issues all the lenses missed, and
   refutes lens overreach. It reviews the reviews - it is **not** a parallel lens, and it
   does **not** render the final verdict.
3. **Adjudicator** (`review.adjudicator: <id>`) - the **neutral final judge**. It weighs
   the expert lenses against the adversary and decides who wins: **approve**, or **reject
   with specific actionable feedback**. **Its verdict GATES the unit's integration**: an
   explicit reject blocks the merge no matter what the static gates say, and feeds the
   unit back into its own remediation loop.

The list form, `review.steps`, declares any sequence of those kinds: a kind may repeat, and
an adjudicator step comes at most once and last.

So per unit, over the canonical sequence, the conductor runs: **implement -> the unit's gates -> lenses (parallel) ->
adversary (if present) -> adjudicator (if present, verdict gates) -> integrate**. Where the panel is no
meeting, every step is optional and they compose; an empty panel runs no per-unit review. Every unit,
baseline or planner-proposed, takes its fan-out template's `review` block when the template
declares one, else `defaults.review`; the template's `max_retries`, `autonomy` and
`speculation_width` reach every unit the same way; a check-in, which no template shapes, is always built
by one writer.

**Risk-tiered review depth (opt-in).** A `review` block may carry an optional `tiers:`
depth policy to right-size the panel to each unit's *observable* risk - the grounded
blast-radius size against a `threshold`, whether any blast-radius file matches a
`high_risk_paths` glob, and whether the unit's gates *flapped* (needed remediation).
Any high-risk signal runs the full panel; only a small, low-path, first-pass-green unit
runs a reduced `light` roster. Risk signals **fail safe**: when risk cannot be measured
(an empty blast radius, or one of new files alone, none of which the run branch holds),
the unit routes to the **full** panel, never `light`.
The **adjudicator and the full gate suite stay mandatory on every tier**. Each panel reads its own
`meeting`, so a light panel that leaves it out runs its steps. With no `tiers:`
block every unit runs the full panel, so existing workflows are unchanged.

**Later rounds (opt-in).** A unit a review of steps rejected is reviewed again once its fix lands. A panel's
`later_rounds:` key sets who that later round re-runs: `all` (the default) re-runs every
member; `finders` re-runs the members whose findings, recorded in any earlier round of the
unit, the rejecting verdict upheld, plus the adjudicator, each under its own step's role
token. It **fails safe** to every member: when the verdict upheld no finding a member
recorded, when the rejecting round ran under another review tier, when the fix reaches a
file none of the verdict's required items names, or when the log cannot be read.

### 3.3 Gates are config, not code

A gate is `{ run: <command>, kind: core|elevated|deferred }`. Rigger runs it, captures a
**compact summary** (verdict + a few failing lines, capped), never the raw log, and records
that as the gate's verdict. A `core` gate runs inline with its stage, a `deferred` one at the
run's end, and `elevated` is accepted and acts as `core` does. `cargo test` / a project lexical
check / `pytest` are all just entries in a project's `gates:` map. Rigger ships **zero** gates.

---

## 4. The execution model: the conductor  **[AS-BUILT]**

### 4.1 The pipeline, now *declared*

A fixed pipeline bakes one team's process into the tool. Rigger's `conductor::run`
(`crates/rigger-conductor/src/conductor.rs`) instead executes whatever DAG the workflow YAML declares: it
topo-sorts the stages, runs the ready set wave by wave (independent stages concurrently),
defers the coverage gate past a `produces` planner stage, and projects the final `RunState`. The canonical pipeline above is simply the
*default* workflow shipped as an example.

**Review and integration are per UNIT, inside each unit's lifecycle.** Every implementer
unit runs its OWN complete lifecycle in `run_single_stage`: ground -> implement (red ->
green TDD in a worktree) -> the unit's gates -> the review OF THIS UNIT'S DIFF, a meeting or a
sequence of steps (section 3.2) -> integrate. A reject or a gate failure feeds back
into that same unit's remediation loop and escalates after the retry bound; it does NOT
integrate. A re-attempt continues each persona's session rather than starting a cold one: every
spawn's Claude Code session id is recorded in the run log on a `spawn-session` mark, and the
next attempt's implementer and sdet-author, and after a review round sent the unit back its
lenses, adversary and adjudicator, resume the session their role last ran as on the unit in
the same worktree (`claude -p --resume`),
sent only what changed - the prior-failure block, or the round's delta and REQUIRED list - and
the questions already asked about the run's spec, with the answers that stand. A role with no recorded session, or whose
session transcript is gone, starts fresh on the full prompt, which holds the operator's decisions on that spec too.

**A piece leaves an account as part of its work.** Before it hands its work over, a piece's writer
records what its change does to the system and why, in words a person who does not read code can
follow, with what was asked and not done: a `DecisionMade` whose `account` is `of: "piece"` and names
the piece, under the writer's own stamp, which no other session may record
(`run::accounts::refuse_emit`, behind the emit guard). A hand-back whose own session recorded none is
refused saying so and its writer run again, uncharged, as one without its hand-over line is; the
test author, the planner, a stage that only reviews and a conflict's resolver are asked for none, and
the check-in stage for the run's instead. Every reviewer reads the newest account ahead of the review packet, in every round,
and a stage that only reviews reads those of the pieces that landed; a speculation lane is reviewed on
its own, and the winning lane's is the piece's. An approve of an unchanged tree is reused only when the
account, its answers about files included, says what the approved one said. `run::accounts` is the one read of them, and `rigger status`
prints what each piece changed, marking one that has not landed; a run started before accounts were
recorded reads "not recorded" for good, since its `RunStarted` does not say it records them.

**The check-in proves the merged tree first.** Once the run's last piece is in, the check-in stage runs
its gates on the merged tree before any agent of it starts (`RunCtx::run_first_gates`), and `rigger
status` shows it checking until they are over. An outage among them reruns them, charged to no attempt,
up to the failure taxonomy's infra limit, where the step halts. One writer starts next, whatever
`speculation_width` says, handed the name and the output of each gate that was red beside the run's
notes and the ask for the closing account. An attempt after a failed one starts with its
writer, and a driver started again runs the first gates again only while no writer was asked for.

**What the check-in's gates proved stands while its tree does.** Where the writer hands back the tree
the gates last judged, no test author starts, and a gate green on that commit under the same driver is
not run again: its verdict stands for the review and the landing. A gate that was red there runs again,
and while it is red the attempt fails before its review. Where the writer changed a file, the check-in
goes on as any piece does: its test author, every gate, whatever files a gate names, its review, the
landing. It ends on gates green on the run branch's tip: where it has nothing to land and that tip is no
longer the commit its gates judged, they run on the tip as they do on a landed merge, in a tree of their
own and without a gate that declares `post_merge: false` (`RunCtx::end_on_the_tip`), and a red there
sends the check-in back to its writer, who works from that tip.

**A run leaves a closing account, and the record says who checked it.** The check-in stage, whose
prompt gives it what the run set out to do and every piece with its account, records it: a
`DecisionMade` whose `account` is `of: "run"`, names the run and says what was `planned`, `delivered`
and `changed`, what was dropped included. Only that run's check-in may record it, it owes one even
where it had nothing to change, and a hand-back without one is refused as a piece's is. The stage's own
review reads it with the change and the run it is of, and its adjudicator's verdict on that hand-back
is who checked or refused it: no second record says so. This project's check-in, and the one
`rigger setup` writes, declares a review of one, the adjudicator alone, told that no other reviewer
went before it; a check-in that declares none is reviewed by `defaults.review`, a meeting included. A refusal of the
account holds in every round: every item of a check-in's reject holds it back, outside the delta a
later round reviewed and marked no correctness defect too, and none goes to the operator.
Where the run replaced the owner's words on a file or a part, the prompt and the review are also given that,
beside the piece that wrote it (`RunCtx::run_plan`), and the closing account says that the run revised his
words, one the check-in's own fixes wrote over included; its review judges whether it does, and nothing is
refused for want of it.
`run::accounts::closing` is the one read of it,
and `rigger status` prints it with who checked it, who refused it, or that nobody did. Where the
workflow declares no check-in, the reviewed account of a run's one piece serves; any other run that
ended without one reads "no closing account was written", and one from before accounts "not recorded".

**A landing is on record.** Each poll of `rigger watch` looks for every done run not yet found, whichever
clone's, on the base that run recorded (`Landings::record_found`), and the first time the whole of its
work is there records it: a `DecisionMade` whose `landed` names the run, the base and the base's commit
then, stamped as that run's and as rigger's own, whose recorded time is when it was found. A run's work is
what its pieces landed, never its item branch's tip, and it is there only where git's history or git's own
merge shows all of it (`landed_since`). Of two clones that find it at once one records it
(`run_store::record_landing`), and work once found stays found. The landing also names, for each piece
whose work stands on the run's branch (`landed_pieces`), in the order they landed, the commit of the base
that brought it (`places`), which is where the piece stands on the main line: the squash of the run or of
the piece, the merge commit, or, for a fast-forward, the first commit of the base's own line that holds the
piece. Where a later piece rewrote its lines before the base had them, it is the commit that brought the
later one. A piece git shows no such commit of is not named, as in a landing recorded by hand or by an
older rigger, and git is to be asked of it. Where git cannot show a run's work, as after a fix
made on the pull request alone, an orchestrator records the same `landed` by hand; a run's agents may not
(`run::landing::refuse_emit`). One recorded by hand speaks for the run's whole item as its branch stood
then: `rigger reset --runs`, and a run's start before it deletes an earlier run's branch, count that item
landed (`item_landed`), unless a commit came onto it since (`gained_since`), when git is asked as it is of
an item with no such record. That item has landed where the base's history holds its tip, or where a commit
of the base made after the tip is the item, git's merge of the item into that commit's parent giving that
very commit, and the base as it stands holds nothing the item took back (`item_on_base`), whatever the base
did to its lines since. Any other item is kept, and the line says which of these failed or that git cannot
tell. `run::landing::of` is the one read of a landing, for the terminal and the console
alike, and `rigger status`, which only reads, tells it: found, with when and by whom where by hand; "not
found on the main line" or "cannot tell yet", each with when this clone's base was last brought up to date;
or that there was nothing to land. A base that names an item is never looked on, and a run from before
accounts were recorded reads "not recorded" for good.

**One read tells what a file is for.** An account, a piece's or a run's closing one, may carry `files`: of
each file its change left changed, the path and one answer. That is what the file is for (`account`), that
the account it has still `holds`, which part of that one holds `no_longer` and why, what its writer knows of
a file that has none (`only`), that it is left without one (`not_recorded`), or that nobody writes it
(`generated`). The emit guard refuses a list it cannot read, and records with each answer which account of
the file existed for its writer (`over`), on each of the three emit surfaces: the one the last piece of the
writer's own run to land there left, else the one that stands on the main line, each by the path the file had
there, which is followed through what the writer and each piece that landed in its tree renamed
(`worktree::InTree`), and with it the owner's correction that account was written over, if any; or the
correction that stood in place of either (below); or that it could not be
told, as where git does not show what was renamed and no account is found by the path the file has now. So no reader works that out from times, and an emit that carries no
answers reads no other run's records for it.

`run::part_accounts` is that read, and the `--show` of a path and the `show` of `rigger_graph` print it
alike, for a path the graph holds no node of too. A piece speaks by the last hand-back taken of it, with what
its builder told again in its meeting. What stands is the latest on the main line, by the commit that
brought the piece, as the landing on record names it or else git shows it (`worktree::InRepo`), whenever
rigger found it there, a piece that landed having changed nothing being where the one that landed before it
in its run is, or else where the run began; two pieces one commit brought stand in the order they landed in
their run, or, of two runs, as one's own commit holds the other's. Where that leaves two with no order, both are given and neither
stands. What a writer knew of a file that had none (`only`) never stands over a whole account, in whatever
order the two landed, and is shown beside it where it did not come before. An account whose piece is not on the main line is shown as pending, a run's own piece taken back
there among them. The one that stands is shown with who wrote it, in which run and when; who reviewed or
refused it, an adjudicator, or the reviewers of a meeting that settled, or why nobody did; that it was
written without sight of the one it replaced, where `over` names another; and who confirmed or disputed it
since, each only where its `over` names that very account and its own piece is on the main line. It reads
records `rigger reset --runs` keeps, so its answers outlast them.

**So with a group of the code, a concept and the system.** An account may also carry `parts`: what each
part whose purpose the work changed is for, `of` a `group`, a `concept` or the `system`, the first two named
by one `member`, the id of a file, a definition or a document in it, since the graph numbers them anew as the
code moves. The emit guard opens the graph for such an emit alone, and groups the writer's tree anew
(`run::part_accounts::parts::Tree`) where that differs from the commit whose groups and concepts the graph
holds, so a part is what the piece's own work made of it, and a file it added may be the member. It refuses an
entry whose member is in no such part, or that names a file several concepts cite, and two of one part; and it
records with each the part's `members` and which account of it, or correction by the owner, existed for its
writer. Where the graph cannot be read the emit is taken and says so. Nothing is kept in the graph. A piece that writes none is not refused:
its reviewers, who are given what it wrote and what is on record of the system and of the groups and concepts
the files it changed are in, or were before it deleted them, are told to look for one that is owed. Git says
which files those are (`Worktree::changed_by`), answered for or not. A writer is given the same, of the files
it is grounded on, at its launch (`RunCtx::parts_block`, `RunCtx::parts_on_record`). Both are given the
accounts of the parts the graph holds, each by the id `--show` reads it by, and of those their own tree has
instead, which a piece that landed before in the run may have made or grown.

`run::part_accounts::parts` reads them by the rules of a file's. An account is of the part that shares four
fifths both ways with what it was written for: of its recorded members that still exist, and of that part's
own members. A member is recorded by the name its file had in the tree the piece left, so it is followed by
what was renamed since that tree and never by a rename that tree already had: by each commit the main line
gained since (`MainLine::touched`), the one that brought the run read as the commits the run made after the
piece, so that a squash, a merge and a fast-forward of one history count alike. Where the graph has the file by
none of those names, every rename since the run began is tried, and then what was renamed between that tree
and the main line (`MainLine::moved`). An account says how many members it was written for, how many are there
still and how many others are, and how many of the part's files changed on the main line since it landed. A
part no account fits reads "not recorded" and lists the earlier accounts that had a member in it, or that name
one and whose members could not be read, each by an address. `--show` and the `show` of `rigger_graph` read a
part by its id, the system by `.` and an earlier account by its address, and name of a file the group it is in
and the concepts that cite it. Only these, a launch, a review, an emit that carries `parts` and the owner's
correction of a part read what the whole log tells of parts.

An account follows its file along the main line: a file that line renamed, by a run or by hand, is read
under every name it had there, in the time it had it (`MainLine::names`), and one that line deleted is
still read at its path, which says that the file is gone. The account that stands also says how many changes
reached the file since it landed (`part_accounts::count`): how many with an answer, how many with none and
how many of which neither can be told. A change is one other run, however many of its commits reached the
file, or one commit of no run on record. A commit is a run's where it is on the own line of a piece of it,
back to where the run's branch stood before that piece landed, or where it is the commit that brought one
that changed the file; so the work of a piece handed back and merged by hand is nobody's. A run's change has
an answer where one of its pieces said, of the very account that stands, that it holds or which part of it
does not. Else it cannot be told where one of them answered while it could not be told for which account, or
answered and has no place on the main line that can be told. The commits of no run that may be such a piece's
are one change with its run: none that the run was made on or merged in, and none where the piece left the
file as it was.
Where the account's own place cannot be told, or this clone's main line lacks that commit, the count says so
and the account is given all the same.

**The owner corrects any of these.** `rigger correct <part> "<words>"` records, in his words, what a file, a
group, a concept or the system is for, and `rigger correct <part> --accept` that he accepts the account beside
them. The first is a `DecisionMade` whose `account` is `of: "correction"`, with one entry in `files` or in `parts`
saying `account`. The command records with it the account that stood on the main line (`over`), the `members` of a
group or a concept, the `base` a run started there would record (`recorded_run_base`) and the `commit` that was
at. The second is a decision whose `supersedes` names the correction that stands, as that of a second correction
does. What either holds is made in one place (`parts::owner_says`), and each prints what `--show` then says. Both
are his alone: the command is refused in a run, and the emit guard refuses a correction an agent records and an
agent's decision that names one in `supersedes`. Only a record made at a terminal, with no agent in its stamps, is
read as a correction or as the end of one.

Which correction stands has one home, beside the order of accounts (`part_accounts::which_stands`): the last of
that part on the log, unless a later decision of the owner's ended it by name or an account written over it is on
the main line. So one he replaced never comes back, and no commit, no end or reset of a run and no landing of an
account written without sight of it ends one. A file's is followed forward along the main line
from the commit it was recorded at (`names_since`), and a group's or a concept's is of the part it shares four
fifths of its members with, by the rule above; where git cannot tell, it is of the path, or the members, as
recorded. To a writer each file is the one its run left the main line with: the name that line has for a file now is
taken back to the one it had at that commit (`MainLine::met`, `Writer::then`), so a writer whose tree has the file by
its old name is given the correction of that file, and not that of another the line has by that name since. A path the main line renamed its file away from stands for that file by the name it has now
(`called_now`), unless another file has come there that has not landed (`is_anothers`): the checkout asked from,
a linked worktree or the main one, holds files at both paths, or it holds none at the old one and he has corrected
that other file. What a read by the path gives, the name a correction by it is recorded under and the correction
an acceptance by it ends are so of the same one file, and the other keeps its own. The first rename that line gets
to a path he corrected brings the very file he meant, which his checkout had there before.
A read gives a correction as what the part is for, the owner's and "not reviewed" since he wrote it, and beside
it the account that would stand without it, which is the one he corrected or was written without sight of his
words. Those that ended are listed with the accounts replaced, each with how it ended, and one that fits no part
with the earlier accounts. A correction answers for no piece and no run, so what reads a hand-back or a closing
account never meets it. With none on record a read asks git nothing more.

**A writer answers for the owner's words, and may replace them.** While a correction stands it is what exists of
its part for a writer, in place of the account beneath it, unless the writer's own run landed an account written
over it (`part_accounts::Accounts::exists`): a later piece of a run goes on from what an earlier one made of his
words, and one that answers after he corrected the part again answers for the new ones. The writer is given them
as `--show` words them, with the correction's id, at its launch, where it starts from the file or a file in the
part, and wherever it is told of a file it left with no answer, and its entry about the part, in `files` or in `parts`, names that id as `correction`. The emit guard holds
the two together in one place for files and parts alike (`part_accounts::refuse_unseen`): an entry that names no
correction, or another, where one exists, and one that names a correction where none does, as one that ended since
the writer was shown it, is refused with what does exist for the writer, and nothing of that emit is recorded.
Where what exists cannot be told at all, as with a graph that cannot be read, an entry is taken whichever it names.
The guard records the correction with an entry it takes (`over`), as it does an account, and to a correction as to
an account `holds` and `no_longer` fit, and `only` and `not_recorded` do not.

A host that answers an emit within the session charges no attempt for such a refusal: the writer puts its account
right and goes on. Where the records are read once the session has ended, the session ends on it, and the attempt is
charged only for what its writer could have known. The guard says of each entry it refuses what exists and whether
the id it names was ever a correction of that part (`part_accounts::Refusal`), and the conductor judges by that and by
what the session was started with, its prompt or its resumed task, alone (`conductor::answers::is_news`): what it read
besides is never guessed. An id that was never a correction of that part is the writer's own mistake and is charged, as
the guard's other refusals are, and so is a refusal all of which the session was started knowing, one it was run
again for included. Any other is charged to no attempt: the writer is run again as after a hand-back that left a file
with no answer, on the tree it left, told each such refusal of its attempt, which the marks of the reruns hold, so a
driver started since tells them too, and the next writer is told them where the one before it died. As the session
that ended so is not known, the rerun is a new one, or goes on with the one an earlier attempt ran as. These reruns
count up to the failure taxonomy's infra limit as any other, and a speculation lane is not run again and loses.

An account recorded so was written over the correction, and one written over that account is too, which the guard
records with it (`Existed::correction`), so no read has to go from the one to the other. As a correction is of one
file, what was recorded over it is of that file whatever it was called then (`Run::said`), as where two pieces of a
run each renamed it and a squash gave the main line the last name alone: a correction so ends the same however its
run lands. The first of these on the main line ends the correction, which is then listed with what was
replaced, and until then it stands, but for the writers of the run that landed one; one of a run that never lands
ends nothing. That it still holds, or in part no longer does, is shown with it as with an account, and ends nothing
either. The reviewers of the piece are given his words beneath each answer about a file, and each account of a
part, that was recorded over them, whatever became of them since (`RunCtx::answers_block`,
`RunCtx::parts_block`).

What a run made of his words is told for its closing account (`part_accounts::revised`): of each correction, the
account that now exists for the run, where a piece of it landed that over the correction or over an account of
the run that was. His words and its own are given with it, and a file under the path it has now. An account that
only says that what he said still holds, or in part no longer does, replaced nothing and is not told of, nor is any
once he has corrected the part again or accepted the account beside his words, nor one of a file the run deleted.

**A writer owes an answer for each file its work changed.** The writer of a piece, of each lane and of the
check-in owes one, with its account, for every file its branch leaves changed from where it began, whichever
session or attempt changed it, a renamed one under its new path (`Worktree::left_changed`): a check-in so
answers for its own fixes and for no file of the pieces. A test, a test module beside the code it tests, a
file the work deleted and one whose account reads `generated` need none, and a writer with no tree of its own
is asked for none. Its task asks for them, and gives it what is on record of each file it is grounded on that
has an account, any dispute included. `RunCtx::silent_files` is the one judgement of which files are
unanswered: by the newest account of that very session, an answer that does not fit what existed for its
writer counting as none (`Changed::is_silent`). A hand-back that leaves one is refused as one with no account
is: its writer goes on in its session, uncharged, told each such file with what is on record of it, and where
an earlier attempt answered for it, that a rejected attempt's answers do not count. A speculation lane that
leaves one loses, and the others go on; where no lane wins, the escalation names the files each left so. A
hand-back once taken is judged again by no later drive of the run. Each turn the builder takes in a meeting
is judged the same way, before any gate runs on what it left (`UnitMeeting::take_in`), by the newest account
of its session, which that turn may have told again, whole. A file it leaves with no answer is asked of it
alone, again after every turn that does not answer, with what is on record of it; one that has no ask left
fails the attempt (cause `unanswered`), its failure and the next attempt's prompt naming the files, and one of
a speculation lane loses it. A turn whose gates were started is judged by no later drive either. Every
reviewer, of a panel or a meeting, and its decider read each answer with the account, and beneath one that
says an account still holds or holds no longer, that account, and beneath any given over the owner's correction,
his words; a meeting's reviewers are given both again once
the builder has told its account again.

```mermaid
flowchart LR
  S["spec"] --> RDY{"loop-ready?<br/>(enumerable<br/>Done-when criteria)"}
  RDY -->|no| BLK1["block: ask for criteria"]
  RDY -->|yes| G["ground each unit (JIT)<br/>grounder top-k + graph subgraph + pull tools"]
  G --> P["run the DAG stage-by-stage<br/>(needs = edges)"]
  P --> COV{"coverage gate<br/>every criterion has a unit?"}
  COV -->|gap| BLK2["block: plan missed a requirement"]
  COV -->|ok| PAR["admit ready units as slots free<br/>(radius disjoint from every unit in flight)"]
  PAR --> FAN["fan-out: AgentDriver per unit"]
  subgraph UNIT["each unit's lifecycle (run_single_stage)"]
    IMPL["implement<br/>(red -> green)"] --> GATES["the unit's gates"]
    GATES -->|green| REV["review of THIS unit<br/>(a meeting with its builder,<br/>or its steps in order)"]
    GATES -->|red| REMED
    REV -->|approve| INT["integrate<br/>commit . land . emit events . advance code store"]
    REV -->|reject| REMED["remediate<br/>(resume each session with the feedback;<br/>escalate after N)"]
    REMED --> IMPL
  end
  FAN --> IMPL
  INT --> CONV{"converged?<br/>all criteria covered +<br/>all units integrated +<br/>all gates green"}
  CONV -->|no| G
  CONV -->|yes| DONE["done (machine-verified)"]
```

**"done" is a machine-verifiable predicate:** every spec criterion covered + every unit
the run's recorded DAG owes integrated + every gate green. Never "looks done."

### 4.2 Durable state: the ledger *is* a projection of the event log

A mutable state file invites two failure modes: concurrent writers race and corrupt it,
and a crash loses everything since the last write. Rigger avoids both with a
one-mutation-authority discipline (only the conductor writes run state) and by making the
ledger a **projection of the event log** (section 5): the run's state (units, lifecycle,
attempts, the integrating commit, evidence) is *derived* by folding the run events, so a
crashed/compacted run resumes by replaying. `conductor::run` folds the existing `run`
stream up front and skips units already integrated. The Conductor is the sole writer of
*projections*; agents only ever *append events*.

```rust
// crates/rigger-domain/src/ledger.rs - RunState is projected from the event log by folding the run
// events; the conductor is the only writer. `ledger::project(events)` rebuilds it.
pub struct RunState {
    pub units: BTreeMap<String, Unit>,
    pub spec_defect: bool,        // a coverage gap was flagged
}
pub struct Unit {
    pub id: String,
    pub spec_criterion: String,   // every unit maps to a criterion (anti-fragmentation)
    pub depends_on: Vec<String>,  // the units this one needs (BLOCKS edges)
    pub status: Status,           // Pending | Grounding | Red | Green | Verified |
                                  // Reviewed | Integrated | Failed | Escalated
    pub worktree: String,
    pub branch: String,
    pub evidence: BTreeMap<String, String>, // red / green / verify / review summaries
    pub attempts: u32,
    pub commit: String,           // the integrating commit, once it lands
}
```

**Resume-continuity: the per-unit branch is the durable checkpoint.** A unit's worktree
branch is **deterministic**, derived purely from its id: `rigger/u/<unit-id>`
(`unit_branch`). The same unit reuses the same branch on every run, and a git branch ref
survives process death and worktree removal - making the branch, not the transient
temp-dir worktree, the checkpoint. On resume, `RunCtx::resume_phase` reads the unit's last
recorded `Status` from the folded log AND whether its branch carries committed work, and
continues mid-stream:

| Recorded status + branch          | Resume behavior                                         |
| --------------------------------- | ------------------------------------------------------- |
| `reviewed` (approved) + has work  | skip implement AND review; integrate directly           |
| `green` / `verified` on a stage carrying no review, with an integrate attempt logged at its attempt | skip implement AND review; integrate directly (its empty panel's trivial approve records no `reviewed`) |
| `green` / `verified` + has work otherwise | skip the implementer spawn; re-run gates + the review panel on the committed code |
| below `green`, or branch empty/missing | the full lifecycle (implement -> gates -> review -> integrate), unchanged |

A unit's branch is deleted **only after a successful integrate**. An **interrupted** unit
(pause, escalation, error, or crash before integrate) keeps its branch, which is exactly
what the next window reuses.

### 4.3 Autonomy is declared; the ratchet was designed and is not built

Autonomy is declared on a stage or in `defaults`, never on a gate, and a run never changes it. A
stage at `manual` that has gates pauses its units for a person; at `auto_notify` (what an undeclared
autonomy means) or `silent` it runs unattended. The async manual-gate queue lets *independent*
units advance while one waits on a human.

A ratchet was designed and is **not built**: each gate would have moved `manual -> auto_notify ->
silent` on N consecutive clean passes (proposed, never auto-applied) and back to `manual` on a
failure. No gate run promotes or demotes anything. An earlier half of it, since removed, only
recorded `GatePromoted` and `GateDemoted` events; a record that holds them still reads.

### 4.4 Safety rails and recovery

`remediate` (bounded retry with
re-grounding -> escalate after N), `flagSpecDefect` (halt + amend the spec, don't
deviate), `abortTask` (discard un-integrated worktrees, keep integrated). Never silent,
never infinite.

Two recovery behaviors keep a long fleet moving without a human babysitting it:

- **Reviewer re-park.** A review-stage spawn that dies to an *external* fault (a killed
  process, an infrastructure blip) never rendered a verdict, so its work was never judged.
  The conductor DISCARDS that dead spawn and RE-PARKS a FRESH attempt of the same review,
  bounded, rather than charging the reviewed unit a bogus remediation attempt. A genuine
  agent RESULT (approve or reject) is never a fault - only a killed reviewer re-parks.
- **Self-healing worktrees.** A unit's deterministic branch is the checkpoint (section
  4.2), so the transient worktree directory is disposable. If a leftover worktree dir or a
  stale worktree registration is found where a fresh one should be created, the conductor
  reconciles it (removes the orphaned dir, re-creates from the branch) instead of failing -
  a crashed run's debris never wedges the next window.

---

## 5. The memory layer: event source + knowledge graph  **[AS-BUILT: the heart]**

Without a shared, persistent memory, a multi-agent loop fails in two characteristic ways.
Concurrent agents contradict each other, because neither can see what a peer decided
moments ago in the next worktree over. And every agent (and every run) starts amnesiac,
because decisions, review findings, and hard-won lessons evaporate with the session that
produced them. The memory layer removes both failure modes. The model, in one line:
**agents append immutable events to a log; a projector folds the log into a bi-temporal
knowledge graph; agents retrieve their connected subgraph, pull deeper facts on demand,
and read their peers' decisions on each call.**

### 5.1 The event store: the log is the source of truth

The trait exposes the small set of primitives an event-sourced memory needs: per-stream
append under optimistic concurrency, a global order over all streams, per-stream reads,
and catch-up subscriptions that replay then go live. Both backends implement exactly this,
so swapping backends is a configuration change, not an architecture change.

```rust
// crates/rigger-domain/src/eventstore.rs
pub trait EventStore: Send + Sync {
    /// Append events to the end of a stream under an optimistic-concurrency
    /// expectation, reporting what was ACTUALLY written: one slot per event handed in,
    /// in input order, carrying the position the store itself issued. A failed
    /// expectation yields `Error::Conflict { stream, expected, actual }`.
    fn append(&self, stream: &str, expected: ExpectedRevision, events: &[Event])
        -> Result<Appended, Error>;

    /// Read one stream's events from a per-stream revision, in a direction.
    fn read_stream(&self, stream: &str, from: Revision, dir: Direction)
        -> Result<Vec<Event>, Error>;

    /// Read the global log from a position, in a direction, filtered: the projector's input.
    fn read_all(&self, from: Position, dir: Direction, filter: &Filter)
        -> Result<Vec<Event>, Error>;

    /// Open a catch-up subscription over the global log: replay matching events after
    /// `from` (exclusive), then deliver new ones live.
    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error>;

    /// Open a catch-up subscription over one stream from a revision.
    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error>;
}

pub type Position = u64; // global order, store-assigned on append
pub type Revision = i64; // per-stream position, 0-based; an empty stream is NO_STREAM (-1)

pub struct Event {
    pub id: String,            // a fresh UUID per event
    pub stream: String,        // the stream it belongs to (store-stamped on append)
    pub type_: String,         // "DecisionMade", "FileTouched", "GateVerdict", ...
    pub data: Vec<u8>,         // the opaque (usually JSON) payload
    pub meta: BTreeMap<String, String>, // causation / correlation / actor
    pub valid_from: SystemTime,  // bi-temporal valid-time: when the fact became true
    pub recorded_at: SystemTime, // store-stamped ingest time, kept by a copy onto a server
    pub position: Position,    // global order (store-assigned on append)
    pub revision: Revision,    // per-stream order (store-assigned on append)
}

pub enum ExpectedRevision { Any, NoStream, Exact(Revision) }
pub struct Filter { pub stream_prefix: Option<String> }
```

**Two impls, one trait (both [AS-BUILT]):**
- **`sqlite` (default).** One table `events` with `UNIQUE(stream, revision)`; the global
  order is `ORDER BY position`; the per-stream uniqueness constraint gives optimistic
  concurrency. Subscriptions poll `MAX(position)` onto an mpsc channel from a background
  thread; at Rigger's event volume this is trivial. Backed by bundled `rusqlite`; zero
  external service; one file under `.rigger/`.
- **`kurrentdb` (the server backend, compiled into every build).** A thin adapter over an
  event-sourcing server's client, bridging its async gRPC API onto the sync interface through a
  runtime: `append` -> append-to-stream, `read_all` -> the global read, `subscribe_all` ->
  a filtered catch-up subscription. A record's time is the server's own, but for one copied there
  from a local file, which keeps the time it had in its envelope (`append_as_recorded`). It
  connects eagerly and **fails fast on an unreachable server**. It carries **no build-time feature flag** - it is always in the binary and
  chosen by store resolution (section 5.1.1), so a consumer of the default build can point
  at a shared team store without a recompile.

Because the trait is the same for both, the contract suite
(`eventstore::contract::assert_contract`: revision assignment, append ordering,
optimistic-concurrency conflicts that carry `actual`, meta/valid_from round-trip, catch-up
replay-then-live) runs against **both** backends - the SQLite impl in-process, and the
server adapter against a real server via testcontainers in the `kurrentdb` CI job. One
suite, two backends green.

### 5.1.1 The store as configuration: one resolution authority  **[AS-BUILT]**

Which backend a command uses is **pure configuration behind a single resolution
authority** (`main::store_selection` / the pure `store_selection_at`). Every command - and
every spawn's bound tool server - resolves the SAME store with no per-command flag, so
a run's state never fractures across two stores. The authority reads a fixed precedence,
highest first:

1. **An explicit flag** on `run`: `--eventstore sqlite|kurrentdb`, or a bare `--conn <url>`
   which selects the server addressed verbatim by it. `--eventstore sqlite` wins outright.
2. **The `KURRENTDB_CONN` environment variable** - the full connection string, so a bare
   command in a shell or CI configured for the server resolves it with no flag.
3. **The per-machine file `.rigger/store.conn`** - one line: a server's full connection
   string (credentials included), or `sqlite:<whole path>/events.db`, an embedded log on this
   machine that several clones may name. It is `.gitignore`-d (per-developer, never committed),
   its world-readable permission is warned about, and any connection string that surfaces
   in a message is scrubbed through the crate's single redaction authority (`redact_conn`
   / `endpoint_label`), which masks `user:password@` userinfo while keeping the host.
4. **The committed project `store:` selection** (`config::StoreConfig`: the `store.backend`
   field is `sqlite` or `kurrentdb`, with an optional non-secret `store.url` host/port). The
   CHOICE rides the repo so every member resolves the same backend; **credentials never ride
   this committed file** - only the choice and an optional non-secret address do.
5. **The embedded sqlite store as the default** when nothing selects otherwise, so a project
   that configures nothing behaves exactly as it always has.

Selecting the server by any rung without a resolvable connection string is a clear error
that names all three credential channels. A present-but-unreadable secret file or config
surfaces LOUDLY, never a silent fall-through to the sqlite default (a silent wrong-store
fallback is the exact fracture this authority guards against).

**Several clones on one machine may name one local record.** A `store.conn` line
`sqlite:<path>/events.db` moves the event log, and the episode archive beside it, to that
directory; the clone's lock, graph, progress store and driver files stay in its own `.rigger/`.
The path is whole, its directory exists and the file is called `events.db`, or every command
refuses: a line that could name two files, or an unmounted disk, never reads as a project with no
run. The clones share the project's streams through their committed `.rigger/project.id`, so a
clone without one is refused too. A gate's store fence still wins over the file. On either store,
a `rigger run` or `rigger critique` claims its scratch root for its clone, in `clone.lock` there,
before it writes or sweeps anything, and is refused, naming both clones, where another clone that
still stands holds that root.

**A record moves from its local file onto a server whole.** `rigger reset --onto <connection
string>` (`src/cli/onto.rs`) reads the log and the episode archive beside it as one, in position
order, and copies every record but the derived ones onto the server (`record_move::finish`), each
with its type, data, metadata and both its times. It holds the local file's write lock from before
it looks for a driver until the whole record is on the server, and marks the file as moved in the
commit that lets the lock go (`Store::moved_onto`), so the file takes a record the server gets or
none, and a move that stops before that commit leaves a file that still records; while a move
copies, an append to the file waits the store's busy timeout and then fails. Then it starts the
clone's progress store afresh and, last, renames a new `store.conn` naming the server into place. The
mark is a one-row table naming the server without its credentials and a trigger that refuses each
insert, so it holds for every clone that names the file, for a store opened before the move and for an
older binary: a command that would record there is refused before it does anything, saying the record
moved and where, and one that reads the file answers from it and says the same on stderr, `rigger
mcp` and `rigger dash` once, as they start. The mark is the whole file's, while a move copies one
project's streams: where clones of two projects name one file, a move of either stops it for both,
and the other's record is moved by the same command in a clone of its own. The same command run in a
clone still on that file copies nothing and sets it to the server; no other server is taken. The
server must hold nothing of the project, or the start of
that record: a rerun compares what is there record by record and appends the rest, each append pinned
to the revision its stream ends at. It refuses, changing nothing, where the two part, while a driver
is alive on the record, in a project whose record is not yet filed under a `.rigger/project.id`, and
beside an episode archive that is not the log's (spec 315).
No event of the local file or its archive is ever written, changed or removed.

**Projections stay local and rebuildable regardless of backend.** The knowledge graph and
the progress view are folds Rigger maintains locally under `.rigger/` from the resolved
stream, whatever the log backend is - so even a shared server never shares a graph, and any
projection is thrown away and rebuilt from the log at will (event sourcing's superpower).

### 5.1.2 Per-project segregation (one mechanism, every backend)  **[AS-BUILT]**

Event streams and the knowledge graph are **scoped to one project by default**, never
shared. `cargo install` puts the *binary* on a shared PATH, but its *data* is always
project-local, enforced by **one mechanism for every backend**: a **project namespace
applied to stream names**, via a single scoping decorator over the `EventStore` interface
(`eventstore::namespace::Namespaced`). The decorator prefixes every stream with its
`proj-<project>-` namespace and scopes every read/subscribe filter to it, so callers use
plain stream names and never see the namespace. SQLite realizes the filter on the `stream`
column; the server backend realizes it as a server-side global filter, so one server backs
many projects, each seeing only its own events. The namespace **defaults to the project
identity** (the git top-level basename), so the composition root wraps the chosen backend
in `Namespaced` before injecting it, and every `rigger run` is scoped without any caller
action. A hard multi-tenant boundary is just config: a dedicated file, or a dedicated
server instance.

### 5.1.3 The store defends its own order: detecting and repairing a disordered stream  **[AS-BUILT]**

Two orders coexist on every event: **position**, the store's own global append order
(assigned once, never reused, never itself disordered), and **revision**, an event's place
within its own stream (also store-assigned, as `MAX(revision) + 1` at append time). On a
stream that has only ever been appended to, the two always agree - whichever event lands at
a later position also holds a higher revision. The delete of the derived events (`rigger reset
--derived`, which `rigger setup` also runs once its migrated graph is in place) and the episode
move of `rigger reset --runs` (which deletes the ended runs' episodic rows from the log once
the `episodes.db` beside it holds them, sealed in compressed blocks) are the two things that delete rows from a live stream, and
deleting rows opens
**revision holes**: numbers a surviving row no longer occupies. A write that computes its
next revision from something other than the stream's current maximum (a build predating the
`MAX(revision)` cursor, for example) can land in one of those holes - the insert satisfies
`UNIQUE(stream, revision)` outright, because a hole is not a duplicate, yet the row's
revision does not exceed what the stream already held, so the two orders now disagree for
that stream.

`rigger validate` **detects** the signature: it walks the log in position order and tracks,
per stream, the highest revision seen so far; any row whose revision does not exceed that
running maximum is out of order. It reports the affected stream, the out-of-order row count,
and the position range they span, as an advisory - report-only, exit status unchanged, never
a repair. Repair stays a **documented operator procedure**, never a command, because
rewriting revisions is exactly the kind of silent, automated correction the rest of this
store refuses to perform on its own.

**The repair: renumber-by-position, in two phases.** Position is the ground truth - assigned
once, never itself disordered - so the fix is to make revision agree with it, for the
affected stream only:

1. **Compute (no writes).** Read every surviving row of the affected stream in position
   order and assign a fresh, dense revision to each: the earliest becomes `0`, the next `1`,
   and so on. Diff the proposal against the current `revision` column and confirm every
   other column (`id`, `data`, `position`, ...) is unchanged - a dry run that touches
   nothing.
2. **Apply (one transaction, store quiescent).** With no held step lock and no in-flight run
   touching the stream, run the computed updates keyed by `position`
   (`UPDATE events SET revision = <new> WHERE position = <p>`) inside a single transaction.
   Keying by position - never by the old, possibly ambiguous revision - means no two updates
   in the batch can collide with each other mid-transaction, and the stream ends up densely
   numbered `0..N-1`, satisfying `UNIQUE(stream, revision)` by construction.

### 5.2 The knowledge graph: a bi-temporal projection of the target project

The graph is a **knowledge graph** - it holds a project's *knowledge*: its **code**
structure, its **design intent**, and the **decisions** that shaped it. It has two halves,
composed per read. The **record half** is `graph.db`, a read model the projector maintains by
folding the global log; it holds only records (decision, finding, lesson and artifact nodes,
`ABOUT` edges, `GOVERNS` edges from decisions, `SUPERSEDES`). The **code half** is the code
store (section 5.5). Event sourcing is the persistence mechanism under the record half, not
the framing.

```rust
// crates/rigger-domain/src/contextgraph.rs
pub struct Node {
    pub id: String,                       // stable id (entity-resolved)
    pub kind: String,                     // "decision" | "artifact" | "concept" | "lesson" | ...
    pub attrs: BTreeMap<String, String>,
}
pub struct Edge {
    pub from: String,
    pub to: String,
    pub rel: EdgeTerm,                    // DECIDED | SUPERSEDES | TOUCHES | GOVERNS | CALLS |
                                          // REFERENCES | IN_COMMUNITY | REALIZES | ABOUT | ...
    pub valid_from: i64,                  // bi-temporal validity interval ...
    pub valid_to: Option<i64>,            // ... None = still valid; Some = invalidated (NOT deleted)
    pub source: Position,                 // the event that asserted this edge (provenance)
    pub tier: EdgeTerm,                   // extracted | inferred | ambiguous
}
// A relation or tier: a constant every code edge naming it shares, or the text a record edge
// was read with; it compares and serializes as its text.
pub struct EdgeTerm(Cow<'static, str>);
pub trait Projection: Send + Sync {
    fn apply(&self, e: &Event) -> Result<(), Error>;
    fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, Error>;
    fn resolve(&self, mention: &str) -> Result<Option<String>, Error>;
}
```

**Three properties carried through the fold:**
1. **Bi-temporal freshness.** Supersession sets `valid_to` on the old edge and appends a
   new one: the graph shows the *current* truth, the log keeps the *history*, and a stale
   fact never surfaces with false confidence. `subgraph` filters to live edges by default.
2. **Entity resolution.** `resolve` collapses aliases (`"the editor"` and `"content-editor"`)
   to one node via the alias table on ingest, so retrieval joins instead of fragmenting; an
   unresolved mention becomes a node marked for later merge, never silently dropped.
3. **Scoped retrieval.** `subgraph(seed, depth)` returns the *connected subgraph* of an
   agent's blast-radius (ALL and ONLY its context), not a chunk dump.

**The graph models the target project, not the harness.** When the tool that builds a
project records its own run into the same log, a naive fold would drag the builder's
machinery - agent personas, work units, gates, agent-touched-file edges - into the graph as
noise on the project the graph is *about*. So that machinery is removed **at the fold**: the
projection stops folding those event arms into nodes and edges, everywhere the graph is read
(dash, grounding, blast-radius). This is a **fold-level scoping** (what the projection
includes), not a capability removal: every excluded fact remains in the event log and in the
**run-tree** view, whose proper job is "what the build is doing". The decision/finding/lesson
*content* stays (only the builder-agent attribution drops), so the rationale overlay (section
5.4) is unaffected. The graph-inspector addendum linked above gives the full treatment.

### 5.3 The groupings: coupling communities and intent concepts  **[AS-BUILT]**

Two higher-altitude views of the code are **groupings computed once per code-store advance**
(section 5.5) and stored in the snapshot beside the facts they group - not request-time
computations, which would cost ~2 s per query, and not recorded events, which would go stale at
every merge. Each is a pure function of the tree at the snapshot's commit, so the same commit
always groups the same way:

- **Coupling communities** (`crates/rigger-domain/src/community.rs`) - community detection over
  the resolved production view's CALLS, REFERENCES and CONTAINS edges, seeded over a deterministic
  edge ordering and numbered by smallest member id, so `community/<res>/<n>` is itself a function
  of the tree. This is "which functions actually work together", a different grouping from the
  directory tree.
- **Intent concepts** (`crates/rigger-domain/src/concepts.rs`) - a grouping over the tree's
  design-intent layer into the ideas a project is *about* ("the grounding pipeline"), labelled
  deterministically. Concepts cluster the tree alone; a decision shows under the concept of the
  document it governs, attached at read by the composed view.

`rigger graph communities` and `rigger graph concepts` are read-only reports over the current
snapshot; nothing else writes a grouping (`crates/rigger-domain/src/groupings.rs` is the one
place it is computed). A grain other than the default is computed on demand at read and not
stored. A test attaches to the community or concept whose products it proves most (ties to the
earliest), as a `tests` edge and a count on that cluster; tests are never members. The
concept-graph addendum linked above covers the concept derivation in depth.

### 5.4 The inspector: three lenses, subject re-projection, call queries, the "why"

The **inspector** is one parameterized read of the knowledge graph (the `/api/graph` route)
with two orthogonal controls plus an overlay. Every capability is a point in that space, not a
separate mode. No page draws it today: the dashboard page that did is gone (section 7), and the
console's Knowledge tab reads the code as groups, its parts and their memory through routes of
its own (the Mission Control addendum, section 6.4).

**Three lenses: an abstraction ladder.** A lens re-clusters the same nodes at a chosen
altitude, ordered abstract to concrete (`dash::Lens`):

```
  CONCEPTS   what the project is about      lens=concepts   (REALIZES membership - section 5.3)
     |
  CODE       how the code is coupled        lens=code       (IN_COMMUNITY membership - section 5.3)
     |
  FILES      where it literally lives        lens=files      (directory / kind - the default fold)
```

Only the **bucket key** changes across the three (directory path -> coupling community ->
concept membership), so one overview-and-drill machinery answers all three. `lens=files` is
byte-identical to a `lens`-absent request; `lens=code` and `lens=concepts` read the offline
derivations and degrade to a documented "not built yet" state when a derivation has not run.

**Subject x lens re-projection.** The lens re-grains **whatever is selected** (nothing, a
concept, a function, or a file), in place, and the two controls compose freely - every
(subject, lens) cell is defined. A wide re-grain **truncates, it does not lie** (it reuses
the render budget and says how many there are in all); a cross-grain projection **resolves, it
does not trust the id** (a bare placeholder node is resolved to its *defining*
file, not the referencing one its id encodes).

**Directed call queries: resolve conservatively, never confidently wrong.** When the
subject is a function, two directed questions run over the `CALLS` layer as a store-side
traversal (`Projection::calls`):

- `view=calls` with `dir=down` - the **execution path** (forward: what it calls,
  transitively).
- `view=calls` with `dir=up` - the **call sites** (reverse: who calls it).
- `view=calls` with `dir=both` - both directions from the seed.

A hop auto-continues only through **unambiguous** edges: a same-file call landed on its one
candidate, or a call landed on a placeholder whose name has exactly one definition. A name that resolves to **multiple** definitions
is not followed automatically - it is answered as a **frontier** naming its N candidates, for
the reader to pick one deliberately (the difference between a real execution path and a
DAG dominated by the wrong same-named definitions). Cycles yield a depth-bounded DAG with
marked back-edges, never an infinite expansion. The view defaults to the resolvable tiers, and
`tier=` opts a subject into the unresolved (external-crate, macro-generated) tier. Each node of
a call query's answer carries its **layer**, because the direction of execution is the point.

**The rationale overlay ("why").** Decisions, findings, and lessons are not a lens - they
are metadata bound to nodes (a decision `ABOUT` a function, a rule that `GOVERNS` a file),
revealed on demand at *any* lens. It is the highest-value view for AI-authored code, where
"why is this here?" is the question a human most needs answered - and it is simply empty,
never an error, on a project with no decisions yet.

The whole inspector is read-only over the store and projection. Its route gets its **own
lazy provider**, opened only when a graph request arrives (an overview, a drill, a lens
flip, a call query), never by a read of the run's state (`/api/state`) - a reader may poll that
one, and reading the whole projection or running a traversal on that cadence would be a
quarter-million-edge read per poll on a large repo. The full design is the graph-inspector addendum linked at the top of
this document.

### 5.5 Code facts and records: the code store and a log of records only  **[AS-BUILT]**

The graph has two halves with two owners, joined at read. The code store addendum linked at the
top of this document gives the full design; this is its shape.

- **The code half: the code store.** `.rigger/store/code/<seq>.snap` holds each file's facts as
  written, for ONE named commit, stamped with the HEAD ref, the commit, its tree id and the
  extractor's fingerprint. `advance` moves it to a commit: it lists the target tree, copies the
  facts of every file whose blob is unchanged, extracts only the others in parallel from git
  objects (never the worktree's bytes), computes the groupings (section 5.3), and writes the new
  snapshot and its fingerprint's `CURRENT` pointer atomically under one lock, reaping the old
  snapshot and keeping only the two most recently advanced fingerprints - git holds every
  earlier tree. `rigger setup`, `rigger graph build` and the conductor after a landed
  merge advance it. Nothing is resolved at advance: every cross-file rule runs at read, so a file
  changing never rewrites another file's facts and the order of advances never changes an answer.
- **The record half: the event log and `graph.db`.** The log holds only what cannot be
  re-derived from the tree: decisions, findings, lessons and the run's own events. It refuses
  every derived type at append (`retention::DERIVED_TYPES`: the four extraction types
  `CodeEntityExtracted`, `EdgeInferred`, `DocConceptExtracted` and `DocLinkExtracted`, and
  `GenerationIngested`, `CommunityAssigned`, `ConceptDerived` and `ConceptRealized`). `graph.db`
  folds the record events alone and skips a derived type by its type, so a log written before the
  code store refolds to the graph its records alone fold to.
- **Reads compose the two.** `Composed` joins the record graph and the code view, and an honesty
  check runs once per view: it compares the snapshot's tree with the caller's worktree, takes the
  facts of every file that differs from the worktree's bytes over the snapshot's (the overlay;
  the groupings stay the snapshot's), withholds every code node when the worktree cannot be
  compared, and labels every answer with what it describes and what it withheld. The CLI prints
  the label, the MCP tools return it, the dash shows it.
- **Test views.** Test code is held in the snapshot and filtered by one `tests` option on every
  reader (CLI `--tests`, MCP `tests`, dash `tests=`): `exclude` (the default), `include`, `only`.
  A read that hides tests reports how many it hid.
- **An older store's derived events** are per-file batches keyed `<prefix>/<file>@<hash>#<i>`
  (`gc` code, `gd` design, `gw` workflow), which `crates/rigger-domain/src/ingest.rs` reads; the
  log records none any more.

**Moving an older store to this shape** is fold rule 7. `rigger setup` advances the code store,
then refolds `graph.db` from the record events alone into a shadow beside it and compares the
two: every live decision, finding and lesson node with its attributes, every live and retired
record edge, every record assertion and every alias must survive, and no record may name a
`community/` or `concept/` id. Otherwise setup refuses, keeps the old file and prints what is
missing; when the comparison holds it swaps the shadow in. Fold rule 8 folds the receipt of what an
orchestrator's reader was given (spec 245) to nothing, so a file of an older rule owes the same refold
once; the decision such a file holds of a receipt, which a clone of an older rigger folded from the record it
shares, is left out of the refold and is not counted as missing. Once the migrated graph stands, setup
deletes every derived event of the project's run stream in one transaction under the rebuild
lock, then reclaims the file's free space. While a driver is at work on the store it deletes
nothing, says so, and leaves the delete to `rigger reset --derived`, which runs the same
transaction: it refuses while another holds the rebuild lock, while a rebuild is unfinished,
while `graph.db` owes its rebuild and while a writer or any run on the record is live, a run of
another clone and one whose driver died included (`--force-live` overrides only the last), and a
rerun after a crash deletes what is left. A delete leaves revision holes in the stream and never reuses a
position (section 5.1.3).

### 5.6 The loop, concretely: emit, project, retrieve

```mermaid
flowchart LR
  subgraph A["AGENT (one of N, isolated worktree)"]
    R["1. RETRIEVE<br/>subgraph(my files, depth) + grounder top-k + pull tools"]
    W["2. WORK"]
    E["3. EMIT events<br/>DecisionMade . FileTouched . GateVerdict"]
    R --> W --> E
  end
  E ==>|append| LOG[("event log<br/>global order, bi-temporal")]
  LOG ==>|projector folds| CG[("knowledge graph")]
  CG ==>|FEED: scoped subgraph + on-demand pull| R
  LOG -. "rigger peers(my files)<br/>one read per call: see a peer's recorded decision" .-> W
```

**Live awareness, concretely.** Each `rigger peers` call, and each MCP `rigger_peers` call,
is one read of the run's peer records (`sidecar::Sidecar::read`): the current run's events
from its boundary and every run's carried-over decisions, lessons and findings. The read leaves
out every obligation opened at a terminal, a decision carrying `owed`, but an orchestrator's ask, a message too
(below). One an agent of a run opened is its decision like any other (`telling::is_listed`): while it is open the
newest record by which an agent states it is in force and its line says that it is owed, whatever the operator
restates (`obligations::Ledger::agents_open`, `RankedPeer::owed`), and once closed it reads as any record a later one
replaced. Who may write which obligation is the emit guard's to say, in one place for every emit surface
(`obligations::refuse_emit`): the operator any, an agent one of its own run, piece and role. The read leaves out every question about a spec too, a decision carrying `question`,
whose recommendation is no ruling, and every answer to one, a decision carrying `answer`, but a line of the
owner's passed on as his, which is listed as any word of his, and
every claim that one holds a piece, a decision carrying `claim`, which read with their question. A by-id show of each still resolves it, from the graph while the graph
holds it (`Sidecar::stated_question` adds the question's words to its node) and from the log after
(`Sidecar::logged_site`), any of the three as the question whole: who asked, when and on
which piece, whether it is the owner's to answer or the orchestrator's while it is open, each answer to it with who gave it, when, and whether another replaced it,
each handing over to the owner with who made it, when and why, and
each claim on it with who made it, when, its ground, and the piece it holds, that it holds none and
why, or what decides it, and what the final verdict of its review said of it once one was given. A call that names files or labels is scoped to the records that meet one of them: a message by its labels
(`labels::Label::meets`), any other record by its files (a decision's `governs`, a finding's or
lesson's `about`, the file a correction of the owner's is of or those its group or concept had a member in as he
made it), the spec files among them and the run that recorded it; a call that names none is scoped to every record. A run is
asked for by its id or the start of it, which `Sidecar::resolved` alone makes the whole one, for the command and
the tool: it is looked for among the runs the read's records are of, and only where none fits among those a
message's label names. Where several fit, or none, the call is refused, and a run found that no record meets is
said to have nothing to list. The messages that meet one lead, and the
reply keeps the best-ranked of those records under one size budget (`mcpserver::peers_json`)
and counts the ones it leaves out. A concurrent agent's decision about
a shared file reaches the agent **at its next peers call**, or at its next tool call where the file is
one its own piece names (below), without touching the agent's
files: isolation guards the *files* (worktree), the event log is the *separate shared
decision channel*. The two are orthogonal - the insight that makes live awareness safe.

What the owner says a part of the project is for is listed as a ruling (`Sidecar::read_beside_live_runs`): LIVE
while it stands, for every run, and HISTORICAL once it does not, with the decision of his that ended it or the piece and the run
whose account replaced it. What ended it is `part_accounts::endings`, by the rule `rigger graph --show` reads. Git is asked only where an
account was written over a correction, and the log is read for it only where the list holds one. Where git is
not asked, two corrections of one path of which neither names the other are of one file only where both were made at
the same commit: another file may have that path by now, and the owner's words on the first then still stand. An agent launched with the decisions that govern its files,
a planner or a reviewer, is given his words beside them, of those files, of the system and of the groups and
concepts those files are in now (`parts::corrected_for`), a resumed reviewer too. It is given those that exist for its
own run, so once an account over a correction landed in that run its later reviewers are not given the correction, while the lists still hold
it LIVE and another run's planner is given it. A writer is given the same with what it must answer for.

What the operator records about the run's spec needs no asking. Before each tool call of a session
the headless Claude Code host runs, `rigger hook tell` gives it each answer and governing decision
recorded since it began, once (`telling::due`), and records on the log which session was told which
(`telling::entry`). The same entry holds, apart from what was told, each answer a look left out (one
about another spec, or replaced), so no later call of that session reads the questions for it. `rigger
peers` and `rigger prime` leave that entry out: it rules nothing. The
governing decisions that stood as a session was launched are in the prompt it began with
(`telling::at_launch`), so each reaches a session once, from one or the other.

What others say about its piece's files comes the same way. The agent told is a `telling::Hearer`: its
session at work, its run and what it listens to, which `run::live::heard_by` reads off its run's records as
the files the criteria of its own piece name, and nothing for an agent on no piece. `telling::due` adds each
message sent since the session began with a label that meets one of those files (`labels::Label::meets`),
whoever sent it and from whichever run, and leaves out what the session, or one it continues, sent itself.
It adds too each decision recorded since then that governs one of those files, by an agent that does not work
on the hearer's own piece (`Hearer::heeds`): a decision is what `rigger peers` lists as one
(`telling::is_listed`, the one rule both read), a piece is one of its run, and a decision of another run is
given whatever has become of that run since: no run's liveness is read before a tool call.
What the operator or rigger itself records is no agent's, so none is given twice.
`telling::words` gives messages and decisions last, whole and in the order recorded, but for rigger's own notice
that two runs meet, which is one line, under a lead-in of their
own (`TELLING_MESSAGES`) that says they bind the agent to nothing. `rigger say --read` and the `rigger_messages` tool in the agent's session take
what is due through the same `run_store::tell`, so whichever of the three gives a record, the others do not. An
agent of a run started from no spec is told of no ruling and given the rest all the same: `AskedDriver`
marks where its session began too.

What the orchestrators of a project's clones say to each other goes the same way. `rigger say`
appends a `DecisionMade` in the group `messages`, naming every clone that had recorded by then
(`messages::sent`), and `messages::Message::is_for` alone decides which clones it is given to. One
sent with labels (`labels::Label`, `--about`) also names the clones that listened to one of them as
it landed, and is given to those alone. What a clone listens to is read at the send
(`run::read::listening_by`): the name its orchestrator last recorded under, its live run, that
run's spec and the files its started, unlanded pieces name, in their criteria or by the planner that
proposed them, as `BlastRadiusComputed` records them under the `symbols` grounder, and each label it chose
with `rigger listen`. A choice and its end are each a `DecisionMade` in the group `listening`
(`listening::choice`), folded by `listening::chosen`, which `rigger peers` and `rigger prime` leave
out. `labels::Listens` keeps what a clone chose apart from what its work gives it. `Label::meets` is
the one rule of what meets what, and the labels open the record's summary, so whatever lists it
shows them. An ask (`--ask`) is a message that also carries `owed`, so `obligations::open` lists it, in
every clone, until a decision supersedes it, and an answer (`--answers`) is a message whose
`supersedes` names the ask (`messages::Act`); it also goes to the clone that asked, whatever its
labels, and one whose id is no ask's is refused before anything is recorded.

An agent of a run sends one the same way, by `rigger say` or by the `rigger_say` tool of the server its
spawn is bound to. `messages::Agent` is that sender: its run and spawn, which the record carries as any
record of an agent's does, and the piece it works on, which `run::live::piece_of` reads off its run's
records, none for a planner or a review of the plan. The summary opens with the role, the run and the piece
ahead of the clone. `Message::is_for` gives it to its own run's clone as to any other it was sent to: every
one that had recorded, or with labels each that listened. `say::whose_session` alone decides who sends from a
session and who is given what is said there, and refuses one that is a gate's, or that was handed a clone and
no run, as that of a seat in a spec's meeting is. An
agent's `--ask`, `--answers` and `--owner` are refused, since an agent raises a question.

The owner's word is a message too (`--owner`), one that passes on a line he typed in a session of its
sender's clone (`messages::Act::Passes`). Its words come from the host and never from the caller: the
interface `messages::TypedLines` answers the lines a person typed in the session, each with its host's id
for it, its words and when it was typed, and `messages::chosen` picks the newest, or the one a time of day
names. Its one implementation, `rigger_agent_host::claude_typed`, reads the log Claude Code keeps of the
session, in which a line a person typed has an `origin` of the kind `human`. A command finds its session by
the id the host put in its environment. The server of `rigger mcp` outlives a session its host leaves, by
`/clear` say, with the old id still in its environment, so it reads which session its host is in now from
the file that host keeps of itself, at each call. The record keeps the line's id and when it was typed, its
summary opens with the mark of the owner's word (`MESSAGE_OWNERS`), and it goes to every clone that has
recorded. `message_store::say` sends none for a line a message on the record passes on already, asked as it
lands, as it asks which files two runs that meet were told of. With `--answers` the same record also carries `answer`, his
line whole, so `questions::asked` reads it as it reads any answer, his (`questions::Answer`'s `his`) by when
he typed it; that line is then sent once for each question, and never for an id that is no question's or for
a question raised after he typed it. The console takes that record once: the Conference room tells it as an
answer of his and shows no other word of his, and the Messages view has one row for it. An answer recorded by `rigger emit` is his by its `by` alone, and is no
message. Whichever way an answer lands, `relaunch::take_answer` says which piece goes on and brings the run
back. `messages::words`, what a session is told however it
is handed its messages, gives the owner's words first, whole, under a lead-in of their own
(`OWNERS_WORDS`) that says they are his and carry his authority, and the rest under `MESSAGES`, which
says none of them is his word, so a peer that spells the mark in a message of its own is not taken for
him. `messages::line`, which a watch not asked for notices prints, keeps the mark and cuts his words as it cuts any, and a message's labels to the whole ones within the same length
and how many more there are; it puts a
sender's name and its clone's path on the one line too, so neither can lay out a part that reads as his.

rigger itself sends one kind of message, a record marked its own: that started pieces of one live run
and of another clone's name the same files, landed or not. `run::live::meetings` is the fold that
finds each run so met, with every file a piece of each names, over the files the pieces name
(`metrics::named_files`) and never the wider set
`BlastRadiusComputed` also holds, and `message_store::tell_of_meetings` sends one message for each such
run, labelled with both runs and each file it tells of and given to the clone whose driver sent it too. A
file that a glob under `list_files` in the sending driver's workflow matches is no shared file: the message
names the others, and where the two share no other none is sent. A driver looks
when it takes the run up and after each start and each radius of a piece it records. Each file is told of
once for two runs, whichever pieces name it: the message names the two runs in its key, and
`messages::Saying::left_of` takes from it each file that a message of those two is labelled with already, one
from a rigger that sent a message for each pair of pieces included, and says how many those are. What is told is
read from the record alone, and `message_store::say` asks it as the message lands and sends none that is left
with no file, so two drivers that look at once tell of no file twice and miss none. A file told of and no longer
shared is not told of again. The look decides nothing, and no piece is
stopped, held or reordered by it. One that fails is logged and made again as a piece or an attempt of
the run next starts, or as the run is next taken up; where none does, only the other run's driver can
still find what the two share.

The same hook in an orchestrator's own session, or, under a host that runs no hook,
`rigger say --read` or the `rigger_messages` tool of `rigger mcp`, takes what its reader was not given
yet (`message_store::take`). How much of it one call hands over is one rule for that reader and for an agent at
work (`messages::hand_over`): all of it, or, where the caller names the length of a page, the oldest that fit in
it whole, behind how many stay unread. The length is the host's own and lives with its code in the agent-host
crate; the hook alone passes one, and a host with none is given everything at once. What is not handed over is
entered nowhere, so it stays unread, an answer to a question included. And `rigger watch` prints each as it arrives, or with `--notices` its
`messages::notice`, which names its id, labels and sender and holds none of its words. Where the host of an
orchestrator's session takes a push, `rigger mcp` sends the same notice into the session, which wakes it
while it is idle. What that needs of a host is the interface `messages::HostPush`: what the server declares to
a client by the name it gives itself, and the notification. Its one implementation is
`rigger_agent_host::claude_push`. The server declares the push as it is initialized and has it begun once the
client says it is ready; the look is the watch's own (`say::Bell`), less each message its session was given by
then, and it marks nothing given, since no host says whether it took one. A client of any other name is
answered as it always was, and a server bound to a spawn or inside a run pushes nothing. `rigger_say` and
`rigger_listen` are the tools of the other two acts; the server asks all three of `messages::Talk`,
whose one implementation runs the commands' own code. The server bound to a spawn has `rigger_say` and
`rigger_messages` of the three: it sends as that spawn, and gives what that agent is still to be told.

What an orchestrator's reader was given is on the project's record, as an agent's is (spec 245). The
reader is the session, by the id its host names it by: the hook's payload holds it, and a command and the
server ask `rigger_agent_host::claude_typed::TypedInSession`. Where the host names none, as at a bare
terminal, the reader is the clone. A receipt (`telling::receipt`) is the entry an agent's telling is, a
`DecisionMade` with `told`, marked rigger's own, which no emitted record can be, and stamped with its
clone. It names the reader, each message handed over and, for each clone the reader has looked from,
where it started there and how far it is. Each reader's receipts are a group of their own on the log
(`telling::receipts_group`), so a look reads the reader's newest receipt and then the group `messages`
past the place that names (`EventStore::read_group`), never the log; where that message no longer stands
at its position, as on a record moved onto a server, it is found in the group by its id. A look with
nothing unread appends nothing. A session's first look from a clone starts where that clone's furthest
reader stands, which the newest entry of the clone's own group names (`telling::readers_group`), and
enters a receipt of no message that says so; a hand-over that passes that reader enters the new one in the
same append. So two sessions open at once are each given every message, a session that starts later is
given what the ones before it left unread, and a terminal, which starts each look at the clone's furthest
reader, prints nothing a session was given. A session that looks from two clones passes over, in the one,
what it was given in the other; the watch and the push leave out what a look would, by the one rule
(`message_store::Heard`). A receipt lists among no decisions (`telling::is_listed`), folds to no node of the
graph, so its lookup ranks none, and does not make its clone one that has recorded (`messages::note`). Where the record names no furthest reader of a
clone, its first look starts after the newest message its own `progress.db` marks as given, as a rigger
from before the receipts left it (`message_store::marked_given`); nothing writes those marks any more, and
`rigger reset --onto`, which begins that file afresh, first enters that start on the server
(`message_store::start_behind_marks`).

The dash answers every message on the record, and among them every question and each answer to one, a page
at a time (`GET /api/console/messages`), from
what it holds between one asking and the next (`message_store::HeldMessages`): each asking reads what
was recorded since the last, and where a local log no longer holds the last event read at its place
(`Store::holds_event`), another record or an earlier copy was put there, and it is read from its start.
`messages::Conversation` picks the page and says what closed each ask, from
`obligations::Ledger`, the fold `obligations::open` answers from, and how each question reads, from
`questions::asked` over what was recorded by the moment shown; and `review::Meetings::standing_at` says
where a message or a question stands in the specs' meetings. Of a page after a place it also answers each
earlier row that reads otherwise now than it did there.

### 5.7 Grounding: structural, and pulled rather than pushed

Grounding seeds each agent with exactly the code and memory it needs, on two axes:

- **Structural (the default).** The pluggable `Grounder` trait (`ground(query, k) -> Vec<Ref>`)
  is served by the `symbols` grounder: a deterministic,
  tree-sitter-derived code view (the code store, section 5.5) answering "where is this defined, what references it, what
  does changing this file reach". It is the UNSET default - an unset `defaults.grounder`
  resolves to it and it is compiled into the binary - and it serves both a precise/ranked contract for grounding and a safe contract
  (stated in `docs/architecture-addendum-context-management.md` section 2.4) for the conductor's
  co-scheduling and review-tier routing, where under-inclusion is a correctness bug. `grep` (a self-contained literal search, no
  index, no dependency) and `nop` are the explicit, named-only opt-outs, reachable ONLY when a
  workflow writes the name. Selecting a grounder NEVER silently degrades to grep: an unknown
  or retired name raises a LOUD error, never a quiet fallback.
- **Relational.** The knowledge graph itself, for the multi-hop questions ("what decisions
  govern these files, who else touches these nodes") that a flat text search structurally
  cannot answer - the lookup surface every agent reads through the same projection and
  traversal the human dash reads.

**Grounding is pulled, not pushed.** Only the small, deterministic **intent layer** is
pushed into an agent's prompt; the large reference bulk is served **on demand** through a
real query tool over the same projection and traversal the human dash reads. Pushing the
whole bulk truncated it by recency (a measured 85% loss); a pull is bounded by the *query* (a
file's peers also by the prompt sections' per-section budget, newest first, with the left-out
count stated), so the agent asks for a node's neighbors, a call path, or a file's peers exactly when its work
reaches the point of needing them. The tools are read-only over the projection, which is
rebuildable from the log and namespaced per project, so a pull never crosses a project
boundary. The grounding-as-tool addendum linked at the top of this document records the
measurement and the push/pull split.

---

## 6. The agent driver: pluggable spawning  **[AS-BUILT]**

```rust
// crates/rigger-conductor/src/conductor.rs
pub trait AgentDriver: Send + Sync {
    /// Spawn one agent to completion. A driver may hand an event the agent emits during its
    /// run through `emit`; the headless driver leaves it unused, because their
    /// agents record through the `rigger` MCP server while the spawn runs.
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error>;

    /// Hold one session open and converse with it: the host asks `room` what the session is
    /// given next, a turn at a time. The default holds one turn through `spawn`.
    fn converse(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        room: &dyn Room,
    ) -> Result<AgentResult, Error> { /* one `spawn` */ }
}
pub struct SpawnOpts {
    pub dir: String,               // the spawn's unit tree (an isolated worktree), or "" for none
    pub checkout: String,          // the run's checkout: where a spawn with no unit tree works
    pub isolation: bool,           // whether this spawn runs in an isolated worktree
    pub parallel: bool,            // whether it is one of several concurrent in a fan-out stage
    pub blast_radius: Vec<String>, // the grounded seed files this spawn is scoped to
}
```

The conductor fills `blast_radius` from the same grounding it seeds the prompt with and
carries it onto the parked spawn request (`SpawnRequest.blast_radius`).

- **`claude_code` (default, self-contained).** `rigger run` builds
  `driver::claude_code::Driver` at its composition root. It hosts each agent as a headless `claude` session over the stream-json protocol and
  records the spawn's result itself. Worktree isolation is Rigger's own (`worktree::Worktree`):
  `git worktree add` before, harvest the branch + remove after. **No editor-runtime
  assumption: works for any `cargo install` user with the `claude` CLI on PATH.** Fan-out is a
  bounded pool of scoped OS threads over disjoint units. A session cannot call the in-process
  `emit`: it records through its spawn-bound `rigger mcp --spawn <id>` server, whose tools each
  launch pre-approves, so this driver leaves `emit` unused. `driver::cli::Driver`, the blocking
  subprocess host, which reads what a session recorded off its output once that has ended, stays as the host
  `rigger canary` probes with.
- **A session kept open (`converse`).** A spec's meeting (`rigger critique`) holds each seat's
  session open until the meeting ends, so a seat answers the others where it stands, and answers for a
  text the author changes in the meeting too; the critic alone reads a changed text in a new session,
  cold. A changed text is taken with the author's next decision, and only where the file was saved
  before that decision was made. The host asks
  the meeting's `Room` what the session is given: while the session is idle, the next message,
  which begins a turn recorded under that turn's own spawn id, or that the meeting is over; while
  a turn is under way, only whether the meeting is over, which stops the session at once and leaves
  that turn with no result. The headless host writes each message on the session's one input, counts
  the session's silence from the message last given, and closes its launch once, when the session
  ends. A host that keeps no session open inherits the default, one `spawn` a turn, and the meeting
  starts a new session, handed the record, for every turn. A seat whose session is lost in mid turn is
  started again so; lost twice with no turn between, it ends the call with that error. Each turn lost is on
  the critique's stream as a failed result with the reason the call prints, and so is the turn of every other
  session that had failed by itself before such an error ended the call, one that has printed its error
  result and not exited among them, which the host gives two seconds and then ends; a turn the call itself
  ended has no result. The meeting that reviews a unit (section 3.2) is held by the same loop
  (`crates/rigger-conductor/src/room.rs`), and
  there a second loss running is an outage of the attempt, uncharged, whose rerun goes on with the same
  meeting from the record. A call holds one
  lock file a spec, `critique-<hash of the spec's path>.lock` in the clone's `.rigger/`, for its life:
  a second call on that spec there is refused, a call that died holds nobody, and while any such lock
  is held `rigger reset` leaves every critique's scratch, since an idle seat's session still uses its own.
- **Two decorators stand between the conductor and that host.** `HeldDriver`
  (`crates/rigger-conductor/src/held.rs`) launches nothing while the run is held and relaunches a
  session a hold ended; a turn given to a session already open launches nothing, so whoever holds a
  piece's meeting waits the hold out there too, before it asks a seat (`AgentDriver::await_release`).
  Inside it `AskedDriver` (`crates/rigger-conductor/src/asked.rs`) reads the
  questions already asked about the run's spec at each launch it lets through and tells the agent
  of them, with the answer that stands for each to work and judge by, so what an agent is told is
  as old as its launch and never as old as its prompt. From the same read it puts each decision made at
  a terminal that governs the spec into the full prompt alone, as recorded and in order, so a new
  session is sent them, the one started where a session to continue is gone included, and a continued
  session none. `rigger critique` hands each seat of a
  spec's meeting the same questions and answers, in the same rows, among what else is on the
  meeting's record (`review::MeetingRecord`, `crates/rigger-domain/src/review.rs`).

**Runaway-proof by construction:** the implementer agent def declares `recurse: false` (no
Agent/spawn capability), and a unit runs only while its blast radius is disjoint from every unit in flight, so parallel
worktrees cannot conflict and an agent cannot fan out.

---

## 7. The dashboard: a fixed-address machine singleton  **[AS-BUILT]**

An observer wants ONE place to watch every run on their machine. If each observation point
bound its own address, that view would scatter across an unpredictable set of addresses and
force the observer to hunt for the right one. So `rigger dash` (`crates/rigger-servers/src/dash.rs`) binds a
**machine-level singleton at a fixed, stable address**: `http://127.0.0.1:7420/`
(`dash::DEFAULT_PORT`) - a second `rigger dash` recognizes the running singleton and exits
without binding a second one, never searching upward. Whether a dash is there and well is asked at
an address of its own, `GET /liveness`: it answers `healthy` where the dash can read its project's
record, and otherwise 503 with what is wrong in words. A second `rigger dash`, `rigger status` and
`rigger watch` all ask it through one probe (`dash::dash_answer_on`), which knows a dash by the
`X-Rigger-Dash` header on its answer, healthy or not, and the last two print those words. The
console page asks it too, at each heartbeat of its stream, for the strip's `store` dot.

The run driver does NOT bind the fixed singleton: `rigger run` (`start_run_dashboard` ->
`spawn_run_dashboard`) spawns its OWN per-run dashboard (`rigger dash --port-from 7420`) that
binds the first free port UPWARD from `DEFAULT_PORT` itself (`dash::bind_first_free_from`)
and prints the URL it bound on stdout; the run records only that reported address, so two
concurrent `rigger run` invocations bind 7420 and 7421 and never record one address - each
run gets a private view for its own lifetime, reaped when that run ends. The fixed singleton above is the shared observation
point an operator starts with `rigger dash`; the port-searching per-run dash is `rigger run`'s
private view, not the machine singleton.

- **An instance registry** (`crates/rigger-persistence/src/registry.rs`) makes discovery a lookup, not a protocol.
  Every `rigger` invocation that starts or advances a run registers its instance - the
  project identity, the project root, a **credential-free** store identity, and a heartbeat
  it refreshes while it works - as pure discovery metadata under the machine's state
  directory. It is NEVER a source of truth and NEVER holds a credential; its loss is
  harmless, because live instances repopulate it as they heartbeat. A dead instance's entry
  ages out and is eventually deleted - but pruning is reserved to the dashboard's own
  self-reap watcher tick alone; every other reader (an `/api/instances` poll, an attach
  resolve, `reset --derived`'s live-writer check) filters stale entries out of its view
  without ever deleting them, so none of those readers can prune a foreign project's entry
  out from under it before the watcher itself has observed that project's root.
- **Attach-to-stores, run-agnostic reads.** The dash discovers every live instance from the
  registry and attaches to each one's store read-only (`?instance=<id>`), re-resolving a
  shared server through the same store-resolution authority every command uses (the registry
  carries only the credential-free endpoint, never the secret). Its reads are **run-agnostic**:
  it reads whatever runs a store holds, past and present, so a single dash presents every
  project's history without being tied to one run. The page at the address reads no such
  selector: it shows the dash's own project and names it in its header.
- **Always-on, with an opt-out.** `rigger run` **starts its per-run dash** on every run, so
  an observer never has to remember to start one. A headless or CI run opts out with the
  documented `dash: off` workflow key (or its `false`/`no` synonyms), resolved through the
  single `Workflow::dash_enabled` authority, or with the `RIGGER_NO_DASH` environment
  variable (`dash_opted_out`) - either suppresses the start entirely, so the run proceeds
  with no dash and no port bind. The per-run dash lives exactly as long as its run: the run
  holds the dash's stdin pipe open and the dash (`--exit-on-stdin-close`) exits once it
  closes, however the run ends. The `rigger dash` singleton self-reaps only once TWO independent
  signals both go quiet: the instance registry holds no live entry for any registered
  project (an entry whose heartbeat has aged past the idle window is pruned before this
  check runs), AND no in-flight agent's own liveness marker is still fresh. That
  agent-liveness check is NOT scoped to the launching project alone: it is checked under
  that project's own scratch root, and under the scratch root of every OTHER project this
  singleton has ever seen registered on the machine, so a live agent on any of them keeps
  the singleton serving even once that agent's own project has aged out of the registry (a
  lapsed heartbeat cadence, or the run that registered it already having ended). This closes
  the gap a registry-only trigger leaves open: a working agent whose heartbeat cadence falls
  behind the idle window would otherwise watch its dashboard vanish out from under it
  mid-work.

The page the dashboard serves, at `/`, `/index.html` and `/console` alike, is the console (the
Mission Control addendum). It took the place of an older page, and shows none of these that the
older page showed: the pending and ready frontier, a halt, uncovered criteria, review outcomes, the
gate heatmap, the tree of units and the drawn map of the graph. Its Briefing hands the clone's
current run over: the commands and the caution of the "ready to merge" matter, else the release-ready
lines as `rigger status` prints them, with the commands that land the run (a push and a pull request,
or a switch and a merge where the repository has no remote). `rigger status` also prints the current
blockers and what needs a person. The routes the older page read (`/api/state`, `/api/events`,
`/api/graph` and `/api/instances`) still answer.

The dashboard reads the SAME projection the agent tools read (section 5.7).

---

## 8. Worked example: a decision superseded, seen by the next agent

A representative episode, and the edges below are the ones the sqlite projector actually
folds. A unit "genericize the modifier pipeline" runs; here is the **event log** it appends
and the **graph** that results.

```jsonc
// stream "run", appended over the unit's life (Position grows globally; meta.actor is
// the acting agent, valid_from is the bi-temporal valid-time).
{ "type":"UnitStarted",   "data":{"id":"mod","unit":"mod","criterion":"core names no domain concept","agent":"impl-mod"} }
{ "type":"DecisionMade",  "meta":{"actor":"impl-mod"},
  "data":{"id":"mod-collapse","summary":"move whole modifier into the domain layer","governs":["core-schema/src/modifier.rs"]},
  "valid_from":"...T10:00Z" }
// ... owner rejects; the split decision supersedes the collapse ...
{ "type":"DecisionMade",  "meta":{"actor":"impl-mod"},
  "data":{"id":"mod-split","summary":"generic FoldRule pipeline in core, domain taxonomy on top",
  "governs":["core-schema/src/modifier.rs"],"supersedes":"mod-collapse"}, "valid_from":"...T11:30Z" }
{ "type":"FileTouched",   "data":{"path":"core-schema/src/modifier.rs","by":"impl-mod"} }
{ "type":"GateVerdict",   "data":{"gate":"boundary-check","pass":true,"artifact":"core-schema/src/modifier.rs"} }
{ "type":"UnitIntegrated","data":{"id":"mod","unit":"mod","commit":"f848b97"} }
```

The projector folds these into the graph:

```
(decision mod-split)    --SUPERSEDES--> (decision mod-collapse)
(decision mod-collapse) --GOVERNS(valid_to=11:30)--> (artifact modifier.rs)   <- invalidated, not deleted
(decision mod-split)    --GOVERNS--> (artifact modifier.rs)
(artifact modifier.rs)  --GATED_BY--> (gate boundary-check)
```

**The payoff, concretely:** the *next* agent that touches `modifier.rs` calls
`subgraph(&["modifier.rs"], 2)` and is handed `mod-split` (current), **not** `mod-collapse`
(invalidated), plus the `boundary-check` gate that governs the file. It cannot re-litigate
the collapse, re-invent a gate-dodge, or work a stale base: three failure classes closed
structurally.

---

## 9. Edge cases & failure modes

| Failure | Handling |
|---|---|
| Spec has no enumerable Done-when criteria | `loop-ready` gate blocks; ask the human to add them (never guess "done") |
| A discovered unit has no `spec_criterion` | `spawnUnit` refuses + emits a `scope_creep` event (anti-fragmentation) |
| A conceptual criterion covered only by a mechanical gate | `coverage` proxy-gap guard => NOT covered; demands a real (LLM-judge) verifier |
| Two concurrent units edit the same file | Where the workflow declares `partition: by-blast-radius` for both, wave admission starts one only while its blast radius shares no file with the other in flight; either way they never share a worktree |
| Agent crashes / hits usage limit mid-spawn | headless host: a session that ends without a result is never a `remediate` charge. The host records no `SpawnResult` for it; on `rigger run` the held-run decorator (`HeldDriver`) records the error as the spawn's result, so a restarted run answers that spawn from the log instead of launching it again. A HOLD- or WAIT-class category holds the run: the launch ends `interrupted` and resumes uncharged once the hold ends. Any other failed launch reruns the stage uncharged as infra, up to the failure taxonomy's infra limit, where the step halts, with two exceptions: an unmarked error of a launched conflict-resolver spawn spends a conflict round, bounded by `CONFLICT_RESOLVE_BOUND`, and a crashed speculation candidate is never rerun: it loses its lane, and the remaining candidates race on |
| A piece's writer hands back no account of it, or a check-in none of its run | The hand-back is refused naming what is missing and the writer's session goes on, told to record it, charged nothing, up to the failure taxonomy's infra limit, where the step halts; a speculation candidate loses its lane. A session launched before its prompt asked for an account is not refused |
| A writer's account is refused for not naming what exists of a file or a part, on a host that reads records once the session has ended | Charged nothing where what the session was started with did not tell it so, and its writer is run again on the tree it left, told each such refusal of its attempt, up to the failure taxonomy's infra limit, where the step halts; charged as a reject where it did, or where the id it names was never a correction of that part; a speculation candidate loses its lane |
| The builder leaves a file it changed in its unit's meeting with no answer about it | It alone is asked for it, before any gate runs or any reviewer is asked, charged nothing; where its asks run out the attempt fails naming the file (cause `unanswered`), or its speculation candidate loses its lane |
| A reviewer spawn is killed externally (no verdict) | Reviewer re-park (section 4.4): discard the dead spawn, re-park a fresh attempt, bounded - never a bogus remediation charge on the reviewed unit |
| A session is lost in the meeting that reviews a unit | The seat is started again when it is next asked, continuing its recorded session where the host can; lost twice with no turn between, it is an outage of the attempt, uncharged, whose rerun asks no turn on record again |
| A leftover / stale worktree dir blocks a fresh one | Self-healing worktree (section 4.4): reconcile from the deterministic branch, never wedge the next window |
| Stale base (a peer landed while I ran) | Integrate does `pull --rebase` + re-runs gates; the graph's `TOUCHES` edges flag the overlap pre-merge |
| Event store append conflict (optimistic concurrency) | `ExpectedRevision` mismatch -> `Error::Conflict { stream, expected, actual }`; re-read, re-project, retry the append |
| Projector falls behind / crashes | The graph is a *pure projection*: its record half is rebuilt by refolding the log from position 0 (idempotent), and the code store by one advance from HEAD |
| Superseded decision still in the graph | Bi-temporal `valid_to` set on supersession; `subgraph` filters live edges by default |
| Store selected but no connection string | The store resolver errors and names all three credential channels (`--conn`, `KURRENTDB_CONN`, `.rigger/store.conn`) |
| `store.conn` names a local record by a relative path, in a directory that is not there, or by another file name | Every command refuses, naming the line and what is wrong with it; no store is made |
| A move of the record onto a server stops partway | The clone still records on its local file, or, once the whole record is there, is refused saying it moved; `rigger reset --onto` run again finishes it, copying what the server lacks and no record twice |
| Two clones would work under one scratch root | The second `rigger run` or `rigger critique` refuses, naming both clones, before it writes anything |
| A second `rigger critique` starts on a spec whose meeting is open in that clone | It refuses, naming the lock, and starts no session; the first goes on |
| An unreadable secret file or config | Surfaces LOUDLY; never a silent fall-through to the sqlite default that would fracture the run's store |
| Server backend unreachable | Fail fast at startup with a clear (redacted) error; the `sqlite` default never has this failure mode |
| Gate command itself errors (not just fails) | Gate engine wraps the run; a throwing command -> `{pass:false, evidence:"gate errored: ..."}`; never crashes the loop |

---

## 10. Repo layout & `cargo install` usage  **[AS-BUILT]**

A Cargo workspace whose crates sit in Clean Architecture rings, innermost first; a crate
depends only on crates in its own ring or an inner one, pinned by `deny.toml`.

- Ring 1, entities and interfaces: `rigger-domain` holds the entities, the use-case rules and the
  interfaces, and knows no file, process, network, clock, store or agent host.
- Ring 2, application: `rigger-conductor` is the conductor use case that walks the stage DAG,
  runs each stage's agent and gates and emits the event stream.
- Ring 3, adapters: `rigger-persistence` (the event stores), `rigger-graph` (the
  context-graph projector), `rigger-os` (process spawn, the reaper, the build budget and the
  files of a spawn),
  `rigger-worktree` (per-unit worktrees and landing), `rigger-gates` (the gate
  runner), `rigger-agent-host` (the agent hosts), `rigger-grounder` (the grounders and the extraction
  of a source file to facts) and `rigger-config` (the operator's `.rigger/` tree) implement the interfaces.
- Ring 4, delivery: `rigger-console` (the console fold shared by `rigger status` and the
  console page), `rigger-servers` (the HTTP dashboard and the MCP server) and `rigger-console-wasm` (the
  console's WebAssembly ABI) present the run.
- Ring 5, composition root: the root `rigger` crate is the binary (`src/main.rs` and its
  `src/cli/` handlers) that wires every adapter, plus a library facade the integration tests
  import.

The structural grounder with its parser and the server event-store backend have **no** feature
flag: both are always in the binary. The two cargo features, `store` (the default) and `core`,
split off the pure subset the console page runs in the browser, the one build without them.

```
github.com/virtual-velocitation/rigger
|-- Cargo.toml                   crate "rigger"; features: store (default), core
|-- src/
|   |-- lib.rs                   the library: re-exports every module
|   |-- main.rs                  the CLI binary + the store-resolution authority
|   |-- conductor.rs             the DAG executor + run loop; the AgentDriver interface
|   |-- eventstore/
|   |   |-- mod.rs               the EventStore trait + Event/Position/Revision/Filter + redaction
|   |   |-- sqlite.rs            default adapter (embedded, bundled rusqlite)
|   |   |-- kurrentdb.rs         server adapter (compiled in; chosen by store resolution)
|   |   |-- namespace.rs         per-project segregation decorator (Namespaced)
|   |   |-- contract.rs          the shared contract suite (assert_contract)
|   |-- contextgraph/            the Projection trait + bi-temporal sqlite projector + calls traversal
|   |-- community.rs concepts.rs the groupings computed at each code-store advance
|   |-- ingest.rs                the project walk and its per-file content key
|   |-- dash.rs registry.rs      the fixed-address dashboard singleton + the instance registry
|   |-- driver/                  claude_code.rs (headless sessions) + cli.rs (canary)
|   |-- grounder/                symbols (structural; the default) + grep + nop (opt-out)
|   |-- gate.rs safety.rs ledger.rs config.rs spec.rs worktree.rs sidecar.rs mcpserver.rs
|-- examples/demo/               a worked example: a fictional project's .rigger config
|-- .github/workflows/rust.yml   CI: lint, test, lanes, kurrentdb, cross-os-check jobs
```

```bash
cargo install --git https://github.com/virtual-velocitation/rigger

cd my-project
rigger init                         # scaffold .rigger/workflow.yml + .rigger/agents/
rigger run specs/feature.md         # run the producing loop on a spec
rigger dash                         # the fixed-address observability dashboard (127.0.0.1:7420)
rigger graph build                  # advance the code store to the checkout's commit
rigger graph communities            # report the code store's coupling communities (read-only)
rigger graph concepts               # report the code store's intent concepts (read-only)
rigger graph --around modifier.rs   # inspect the knowledge graph (subgraph query)
rigger ground <query> [k]           # the configured grounder's top-k references
rigger validate                     # load + validate the workflow + agents
```

The server event-store backend is compiled into every build and chosen by **store
resolution** (section 5.1.1: a flag, the `KURRENTDB_CONN` environment variable, the
`.rigger/store.conn` file, or the committed `store:` selection), never a recompile.
Library use (embed the harness)
imports the same modules from the `rigger` crate directly. Storage and the graph live under
`./.rigger/` (per project, like `.git/`) unless the clone names a record elsewhere, scoped to the project identity so one backend can
hold many projects without their data mixing.

---

## 11. The module map  **[AS-BUILT]**

Where each responsibility lives, and the design move that keeps it project-agnostic:

| crate module | responsibility | the design move |
|---|---|---|
| `conductor` | executes the workflow DAG: planning, waves, the per-unit lifecycle, remediation, recovery | the pipeline is declared in YAML, never hardcoded |
| `ledger` | per-unit run state | a pure fold over the event log - never a second source of truth |
| `gate` | the verification library + the pause a stage's declared autonomy asks for | a gate is any command that must exit 0; rigor is config |
| `safety` | bounded retry, escalation | every bound is config, never a constant |
| `grounder` | seeds each agent with exactly the code it needs | pluggable: `symbols` (structural; the default), `grep`, `nop` (explicit opt-outs) |
| `eventstore` | the append-only log + the two backends + redaction | one trait; the backend is chosen by store resolution, not a recompile |
| `contextgraph` + `community` + `concepts` | the knowledge graph: code + design + decisions, its derivations, and the directed-call traversal | a rebuildable bi-temporal projection of the log; derivations are event-sourced |
| `ingest` | the one parallel, incremental, project-scoped source fold | one walk-and-key authority the run and `graph build` share |
| `dash` + `registry` | the fixed-address dashboard singleton + machine-global discovery | a singleton over a credential-free registry, not a per-run dash-to-dash protocol |
| `driver/` | spawns and awaits agents | a pluggable seam: `claude_code` (headless sessions) |
| `examples/demo/` | a complete worked config | the proof that the crate itself ships knowing no project |

---

## 12. Records to ratify during execution

> These are **Rigger's** future records (created in this repo at ratification), embedded
> here as proposals; they are not yet ratified and live nowhere else.

### Proposed `rigger/docs/adr/0001-rigger-architecture.md`

```markdown
# ADR-0001: Rigger, a config-driven, event-sourced multi-agent dev-loop harness

- Status: Proposed
- Context: We need a standalone, publishable harness that turns a spec into integrated
  code via a fleet of AI agents while owning none of any consumer's project specifics.
- Decision: Rigger is governed by:
  - R1 CONFIG-OVER-CODE: agents are definition files; the flow is a workflow YAML (a DAG);
    gates are commands. Reconfiguring the loop never recompiles the binary.
  - R2 EVENT-SOURCED MEMORY: an append-only event log is the single source of truth; all
    run state and the knowledge graph are projections folded from it (rebuildable, resumable).
  - R3 BI-TEMPORAL KNOWLEDGE GRAPH: decisions are first-class nodes with validity intervals;
    superseded facts are invalidated, never deleted; retrieval returns a connected subgraph,
    not a chunk dump.
  - R4 PLUGGABLE SEAMS: EventStore (sqlite default | kurrentdb server), AgentDriver
    (claude_code default | workflow), Grounder (symbols default | grep | nop) are traits chosen by
    configuration; the core depends only on the traits.
  - R5 ORTHOGONAL ISOLATION: worktree isolation guards FILES; the event stream is the shared
    DECISION channel; live cross-agent awareness never crosses the file boundary.
  - R6 MACHINE-VERIFIABLE DONE: every spec criterion covered + every unit integrated + every
    gate green; failures escalate or bounded-retry, never silently drop, never infinite-spin.
  - R7 SELF-CONTAINED PUBLISH: `cargo install`-able; no runtime dependency on an editor or a
    database server in the default configuration. The server event-store backend is compiled
    into every build and selected purely by store resolution (a flag, an environment variable,
    a per-machine secret file, or the committed `store:` choice); the structural grounder is
    compiled in too.
  - R8 CLEAN ARCHITECTURE + DI: interfaces (EventStore/Projection/AgentDriver/Grounder/gate::Runner)
    are traits; the adapters depend inward; use cases depend only on interfaces; a single
    composition root (`src/main.rs` and its `src/cli/` command modules) constructs the concrete adapters and injects them. No
    globals, no module-level singletons, no type building its own dependencies.
  - R9 PROJECT-SCOPED DATA, ONE MECHANISM: event streams and the knowledge graph are segregated
    per project by a single scoping decorator over the EventStore interface, a project namespace
    applied to stream names, identical for every backend. The shared `cargo install` binary
    never implies shared data; the graph is always a local, per-project projection.
  - R10 ONE STORE-RESOLUTION AUTHORITY: exactly one place decides which backend a command uses,
    over a fixed precedence (flag, environment, per-machine secret file, committed `store:`
    choice, sqlite default); credentials never ride the committed file and are redacted through
    a single authority wherever they might surface.
- Consequences: a hardcoded flow, a project-specific concept baked into the core, a mutable
  (non-event-sourced) source of truth, a deleted-not-invalidated fact, a default that requires a
  server/editor, a build-time feature flag for the server backend, a second store-resolution or
  segregation mechanism, or a use case that depends on a concrete adapter instead of an interface are
  defects.
```

### Proposed Rigger glossary rows (`rigger/docs/glossary.md`, status `pending ADR-0001`)

| Term | Meaning |
|---|---|
| **Workflow** | the YAML DAG that declares the loop's stages, deps, gates, autonomy, store, dash |
| **Agent def** | a markdown+frontmatter file declaring one agent's model/tools/prompt |
| **Gate** | a command + kind; the unit of verification |
| **Event** | an immutable, bi-temporal fact appended to the log (the source of truth) |
| **Knowledge graph** | the projected, bi-temporal read model of a project's code, design intent, and decisions |
| **Lens** | one of three altitudes the inspector reads the graph at (`concepts`, `code`, `files`) |
| **Store resolution** | the single authority that selects the event-store backend from config |
| **Driver** | the pluggable agent-spawning backend (`claude_code` \| `workflow`) |
| **Side-car** | one read of a run's peer records, which `rigger peers` and MCP `rigger_peers` scope to the caller's files and labels |

---

## 13. Delivery status

The harness described here is **built**: the crate, the two event-store backends behind one
store-resolution authority, the bi-temporal knowledge graph with its offline derivations and
the three-lens inspector, the conductor and its rails and recovery behaviors, both agent
drivers, the parallel incremental ingest, the fixed-address dashboard singleton, and the demo
example all exist under `src/` and `examples/`. The ADR-0001 + glossary records remain
governance PROPOSALS until ratified; the architecture itself is as-built. The addenda linked
at the top of this document are the deep dives for the subsystems that grew the most since the
original blueprint: the pit-of-success guarantees, context management, loop execution at scale,
the concept graph, the graph inspector, and grounding as a tool.

---

*End of reference architecture.*
