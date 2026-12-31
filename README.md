# Rigger

[![weekly suite](https://github.com/virtual-velocitation/rigger/actions/workflows/rust.yml/badge.svg?event=schedule)](https://github.com/virtual-velocitation/rigger/actions/workflows/rust.yml?query=event%3Aschedule)

Point Rigger at a spec and it produces working, integrated code by running a team of AI agents. What makes it different is memory. Every decision an agent makes is recorded, and the next agent can see it. No agent works blind.

The name is a climbing reference. A rigger is the person who sets up your harness and checks your gear before you leave the ground. That is the job here: set up the agent fleet, hold the rope, keep everyone clipped into the same system.

> Status: Rigger is written in Rust and CI-green. The event store (embedded SQLite behind a KurrentDB-shaped trait, with optimistic concurrency and a contract suite), the bi-temporal context graph (supersession invalidates, never deletes), the config loader (agent files + workflow YAML), the gate / autonomy-ratchet / safety rails, the event-sourced ledger, the conductor, the agent driver (`rigger run`, one headless `claude` process per agent), and the `rigger` binary are implemented and tested. A run lands code: each unit's worktree is committed and merged into the repo on a green gate. Independent stages run concurrently in isolated worktrees; each agent is fed the subgraph of decisions governing the files it touches plus the lessons learned about them; the side-car surfaces peers' decisions; escalations are recorded as lessons that resurface later; `rigger run <spec>` refuses to start unless every acceptance criterion is covered by a stage; a planning stage can extend the DAG at runtime; and gates ratchet their own autonomy. Grounding is structural: the default is the `symbols` grounder (a deterministic tree-sitter symbol index), so a plain `cargo install` ships it and stays light; the vector-embedding grounder was retired as measured dead weight (see below). The full blueprint is [docs/architecture.md](docs/architecture.md).

## The problem

When you fan out a bunch of AI agents across a codebase, they cannot see each other. Each one starts from a clean slate, does its work in isolation, and reports back. That sounds fine until you run it at scale, and then the same three failures show up over and over:

1. They repeat mistakes. One agent learns something the hard way. The next agent, with no knowledge of it, walks straight into the same wall.
2. They re-litigate settled decisions. You decide something, an agent two steps later has no idea it was decided, and quietly undoes it.
3. They work off stale ground. Agent A changes a file while Agent B is still editing around the old version of it. Now you have a conflict, or worse, a silent regression nobody catches.

I ran into all three building a game engine with an agent fleet. The usual fixes do not actually fix it. Dumping more context into every agent just buries the signal. Vector search over the codebase gives you text that looks similar to your query, but "looks similar" is not the same as "is related," and it tells you nothing about what another agent decided thirty seconds ago. What the agents are missing is not more text. It is shared, current, structured memory.

## What Rigger does

Rigger gives the whole fleet one shared memory and treats it as the source of truth.

Every meaningful thing an agent does, whether that is a decision it makes, a file it touches, or a gate it passes or fails, gets written to an append-only event log. You never edit or delete an event. You only add to it. The log is the truth, and everything else is built from it.

From that log, Rigger projects a context graph: a map of decisions, files, lessons, and the relationships between them. The graph is bi-temporal, which just means it tracks not only what is true but when it was true. When a decision gets overruled, the old one is not deleted. It is marked as no longer valid as of a point in time, and the replacement takes over. So you can ask "what do we believe right now" and also "what did we believe yesterday, and when did that change." Stale beliefs never resurface with false confidence, because the graph knows they expired.

When an agent picks up a job, it is not handed the whole codebase or the whole history. It gets the slice of the graph connected to the files it is about to touch: the decisions that govern them, the lessons that apply, and what other agents have already decided about them. All the context it needs, and only the context it needs.

And because the log is shared and live, an agent working right now can watch for decisions other agents are making in parallel. The isolation that stops two agents from corrupting each other's files stays exactly where it is. Decisions travel on a separate channel. That split is the whole idea: agents stay aware of each other without ever touching each other's work.

Put those together and the three failures stop happening by construction. An agent cannot repeat a mistake whose lesson is wired to the file it just opened. It cannot re-litigate a decision the graph hands it as current. It cannot work off a stale base when it can see, live, that a peer just moved the ground under it.

## How it is built

Rigger is a single Rust binary, installable with `cargo install`, and it is built to be configured rather than modified. You do not fork it to use it. You point it at config.

There are two kinds of config, and both live in your repository, not in Rigger:

- Agent definition files. One file per agent, declaring its model, its tools, and its instructions. If you have used agent files in other tools, these will look familiar.
- A workflow file. A YAML file shaped like a GitHub Actions workflow: a set of stages, the dependencies between them, which agent runs each one, which gates must pass, and how much autonomy each gate gets. This file is the loop. The shape of your process lives in YAML, not in Rust, so changing it is an edit, not a pull request against Rigger.

Gates are config too. A gate is just a command that has to exit clean, plus a label for how much it is trusted. `go test`, `cargo test`, `pytest`, a custom script, all of it is your YAML. Rigger ships zero gates of its own, because it has no opinion about your project.

Everything underneath is pluggable through interfaces, each with a sensible default and a pluggable alternative:

- Storage. The event log and the context graph live in embedded SQLite (bundled - one file, no server, nothing to install). The store sits behind a KurrentDB-shaped trait, so a KurrentDB adapter drops in without touching the rest of the system; the local store is modeled on KurrentDB's own shape on purpose, so it is a faithful stand-in.
- Agent driver. Rigger runs each agent as its own headless `claude` command line process, so it works anywhere that tool is installed, with no dependency on a particular editor or runtime. The driver sits behind a trait, so another host drops in without touching the conductor.
- Grounding. The default is the `symbols` grounder: a deterministic, tree-sitter-derived structural index of where each symbol is defined and what references it, compiled into the binary. `grep` (a self-contained substring search, no index, no dependency) and `nop` are the explicit opt-outs, named in the workflow. There is no longer a vector-embedding grounder - it was retired after measurement answered the retention question twice. On a retrieval benchmark its hit-set was identical to the knowledge graph's own structural retrieval: zero marginal recall. In a real A/B workload - the same documentation-rebuild run with and without it - it was invoked zero times by any agent in both runs, while its index freshening taxed every step and its embedding/accelerator dependency tree taxed every build and install. The knowledge graph is the lookup surface; the vector sidecar was dead weight, so it is gone.

The loop's discipline, in one breath: take a spec, break it into a dependency graph of units, refuse to call anything done until every requirement is covered and every gate is green, run independent units in parallel in isolated worktrees, review each one adversarially before it lands, and escalate or retry on failure instead of silently dropping it or spinning forever. Rigger is that machinery and nothing else - everything project-specific arrives as your config.

## Quick start

```
cargo install --git https://github.com/virtual-velocitation/rigger

cd your-project
rigger setup --template <dir>  # scaffold config, hooks and skills
```

`<dir>` is a template root: its `scaffold/` holds the gate template sets `rigger init` and `rigger setup` scaffold from, and a checkout of this repository holds the `rust` set. A project naming no root gets a workflow that declares no gates - write your own under `gates:` as `<id>: { run: "<command>" }`, and list each id in the `implement` and `checkin` stages.

In a git repository, commit what `rigger setup` wrote (`.rigger/`, `.gitignore` and `.mcp.json`), then push it to the base a start resolves (`origin/main` by default) or start with `--base <your branch>`: a run reads its workflow, agents and instructions from its item's tree, which is cut from that base.

Then drive the loop from a terminal:

```
rigger run specs/feature.md --base main   # run the loop on a spec; launch it in the background
rigger status                             # where the run stands
rigger watch                              # follow it live; `rigger dash` serves the dashboard
rigger graph --around path/to/file
```

Need a fleet to start from? [agency-agents](https://github.com/msitarzewski/agency-agents) (MIT) offers 200+ ready-made agent definitions in the same Markdown-with-frontmatter shape - see [the handbook's authoring-agents chapter](docs/handbook/authoring-agents.md) for how to adapt one into `.rigger/agents/`.

`rigger run <spec> --base <ref>` is the one driver. It decomposes the spec into a unit DAG and, per unit, implements -> runs the declared gates -> runs its review panel -> integrates, with bounded remediation. The conductor runs in-process and hosts each agent as its own headless `claude` process, so no interactive session is needed: launch it in the background and follow it with `rigger status`, `rigger watch` and the dashboard. Its agents ground themselves and read and write the shared context graph through their spawn-bound `rigger mcp --spawn` server, so no agent works blind.

`rigger init` does config-only setup; `rigger setup` is init plus the hooks, the skills and the `rigger mcp` server for your own session.

By default this uses the local SQLite store, the `symbols` grounder, and the `claude` CLI agent driver, so there is nothing else to stand up: no model to download and no accelerator runtime to install.

`cargo install` needs no `--locked`: the manifest constrains its dependencies tightly enough that a fresh resolution (which `cargo install` does by default, ignoring `Cargo.lock`) always picks compatible versions. A CI job (`install-nolock`) runs `cargo install --path .` without `--locked` and executes the result on every change, so a future dependency skew is caught in CI rather than surfacing as a broken user install.

## Where this is going

The full design, including the data model, the schemas, the failure-mode handling, and the phased build plan, is in [docs/architecture.md](docs/architecture.md). Read that if you want to understand exactly how it works or you intend to build it. This README is the why. That document is the how.

To *use* Rigger - which SDLC stages to hand to agents, how to author agents and loops, how to wire tools into their hands, and the best practices learned running Rigger on itself - read [the handbook](docs/handbook/README.md).
