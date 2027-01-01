# Authoring loops

A loop is the machine that turns a spec into integrated code. You author one by writing two artifacts - a **spec** (what "done" means) and a **workflow** (who does the work, checked by what) - and then driving them with `rigger run`. This document opens with what rigger prescribes, then covers all three parts.

## What rigger prescribes

Rigger is language and process agnostic: the binary provides tools to agents and executes the workflow definition, and it prescribes nothing about how work is done except by enforcing that definition.

Prompts are guidance and logic is execution: the built-in instruction layer is best practice a consumer may replace or switch off, never a procedure standing in for a gate and never specific to a language.

Those two sentences are the rule the binary is held to. The rest of this section says what the binary provides, what is yours to decide, and where it still falls short of the rule.

**The tools.** The binary gives agents isolated git worktrees, a shared event log and the context graph projected from it, structural grounding (`rigger_ground`, `rigger_graph`), recording (`rigger_emit`, `rigger_progress`), the record of their peers (`rigger_peers`), a message to the orchestrators (`rigger_say`), what others said and decided about its piece's files (`rigger_messages`) and a scratch directory (`rigger_scratch`). [tools-and-context.md](tools-and-context.md) covers grounding, the graph and progress in their CLI forms.

**What you add.** A consumer may add any number of stages, gates and review steps, and rigger runs them: a stage under `stages:`, a gate under `gates:`, a review step in a panel's `steps:` list.

**Gate template sets.** A gate template set is a starting point, never a prescription. `rigger init` scaffolds the set whose marker file sits at the project root, from the template root `--template <dir>` names (this repository's `scaffold/` holds the `rust` set, on `Cargo.toml`); a set's `files` lists paths relative to the root, each copied to the same path in the project. A project no set matches, or that names no template root, gets a workflow that declares no gates, and a `.rigger/workflow.yml` that already exists is left as it is. Every gate in the file is the consumer's to keep, change or remove.

**Language coverage.** rigger exports no toolchain's variable. The workflow's `build.env` declares every variable a spawn and a gate receive, its values built from the build cache (`{build_cache}`) and the job budget (`{jobs}`); a workflow that declares none exports nothing. The code store extracts Rust, C#, Go, JavaScript, TypeScript and Python with its bundled grammars, and the workflow's `extractors:` names a command per language for any other, or to replace a bundled one; an extractor answers each request line, flushed, before reading the next, with 1-based lines, and exits when its input ends; a changed extractor is announced by changing its declaration, which re-extracts the tree at the store's next advance. A request is one JSON line `{"path", "text"}`; an answer is one JSON line `{"path", "defs", "refs"}` or `{"path", "error"}`, its `path` the request's, a def carrying `kind` (`Function`, `Method`, `Type`, `Trait`, `Impl`, `Module`, `Constant`, `Constructor`, `Macro`, `Declaration`, `Static`, `Variant`, `Field`, `Variable`, `Property` or `Other`), `name`, `line`, `end_line` and `path`, its id path in the file (`T::new`, say), and a ref `name` and `line`, every `name` and `path` non-empty; a def may carry `parent`, its container's path, `is_test`, marking test code, and `doc`, the `[first, last]` lines of its doc comment; a ref may carry `enclosing`, the path of the def it sits in, which feeds its callers, `is_test`, `ref_kind` (`type`, `impl`, `const`, `field`, `variant` or `use`, absent for a call) and `qualifier`, `{"name", "path"}`, the non-empty text the ref is written with before its `name`, the bare leaf, which then holds neither `::` nor `.` and, after a path, does not start with `:`, and whether that text is a path (`T` of `T::new`, `path` true) or a member access (`s` of `s.len`, `path` false); an answer may carry `partial`, marking an extraction that did not cover the whole file, and `doc`, the `[first, last]` lines of the file's own doc comment, each doc span within the file's lines and its last line no earlier than its first.

### The review ceremony

A panel names who reviews a unit, and holds the review in one of two ways: as a meeting, or as a sequence of steps.

**A meeting.** `meeting: true` beside the reviewers makes the panel one, and it is what `rigger setup` writes into a new project:

```yaml
defaults:
  review:
    meeting: true
    lenses: [architecture-reviewer, sdet]
    adversary: adversary
    adjudicator: adjudicator
```

Once the unit's gates are green, every lens and every adversary is started at once, whatever the width of a lens step, each in a session that stays open. Each says first whether the code delivers the criterion, then what is wrong in it. When all have spoken and one has raised a point, the agent that built the unit is given every point in one message, in the session that built it, and answers each, by changing the code with the test that shows it or by saying why the code stands. What it changes is committed and every gate runs on it before any reviewer is asked; a red gate goes back to the builder there, and charges no attempt. Every reviewer is then given the others' words, the answer and the change, and speaks again. The unit is approved when every reviewer's last word is that it has nothing to add, and no adjudicator is called.

A reviewer that still holds its point after the builder's answer may hold it for the adjudicator, who is the meeting's decider. It is called once in an attempt, when nobody in the room has a turn left to take and a point, or a claim about the spec, is still open: it is given the whole conversation and rules on what is open alone. Its approve lands the unit, and its reject ends the attempt as a reject does in a review of steps; the next attempt's review is a new meeting, whose reviewers go on in their sessions. A seat is asked at most eight times in an attempt, and a builder that spends its asks on a red gate fails the attempt on that gate. A meeting records no findings and leaves no notes for the check-in: what is worth saying is mended there. Each turn is on the run's record, so a meeting goes on where it was after a lost session, a dead driver or a hold, and `rigger stats` says how many were held, how many settled, in how many of those the builder changed the code, how many went to the adjudicator and how many turns they took.

`rigger validate` refuses a meeting that names no lens and no adversary, one with no adjudicator, one that sets `later_rounds: finders`, since every reviewer sits in the next one, and one on a stage no agent builds. A `tiers:` light panel reads its own `meeting:`.

**A sequence of steps.** A panel without the key runs as one, and the official vocabulary names the three kinds of step: `lenses`, whose reviewers run in parallel; `adversary`, one reviewer who tests the findings so far; and `adjudicator`, one reviewer whose verdict gates integration. The map form (`lenses:`, `adversary:`, `adjudicator:`) declares the canonical sequence: one step for each key it sets, each key optional, in that order. The list form, `steps:`, declares any sequence of those kinds: a kind may repeat, and an adjudicator step comes at most once and last. This panel runs a second lens step and a second adversary step ahead of its one verdict:

```yaml
defaults:
  review:
    steps:
      - lenses: [a, b]
      - adversary: x
      - lenses: [c]
      - adversary: x
      - adjudicator: z
```

A unit a review of steps rejected is reviewed again after its fix. `later_rounds:` sets which members that later round re-runs: `all`, the default, re-runs every member; `finders` re-runs only the members whose findings, from any earlier round, the rejecting verdict upheld, plus the adjudicator. Under `finders`, every member still runs when the verdict upheld no member's finding, when the rejecting round ran under another review tier, or when the fix touches a file none of the verdict's required items names. A `tiers:` light panel reads its own `later_rounds:`.

A stage may declare a `review:` of its own, in place of `defaults.review`. The check-in of the starter workflow does: it names the adjudicator alone, which reads the whole run and its closing account in the first round, and is told that no other reviewer went before it. Delete that block to have the check-in reviewed by the default panel, in a meeting where that is one. On a later round of a unit reviewed in steps, a required item that is no correctness defect and whose file the fix did not touch goes to the operator instead of holding the unit back; a check-in keeps every item, so a refusal of its closing account holds in every round.

## The spec

A spec is a Markdown file whose load-bearing content is its acceptance criteria: enumerable, machine-checkable "Done when" bullets. Everything else in the spec is context for the agents; the criteria are the contract.

The excerpt below is from a real spec the Rigger repo ran on itself - Rigger is a Rust project, so its criteria name cargo commands. The *shape* is what to copy; substitute your own toolchain throughout.

```markdown
# Spec: close three dogfood-surfaced gaps

## Item 1 - a fresh `cargo install` fails without `--locked`

<context: what is broken, why it matters, what was already tried>

### Done when
- [ ] `cargo install --path . --force` WITHOUT `--locked` resolves and compiles
      cleanly to a working binary ... Verify by ACTUALLY running the install
      into a temp `--root` and executing the resulting binary.

## Global constraints
- Idiomatic Rust; no placeholders.
- Both CI lanes stay green: `cargo fmt --check`; `cargo clippy --all-targets
  -D warnings`; `cargo test`.
```

Rules that make a spec loop-ready:

1. **One criterion, one observable behavior.** A criterion an agent can partially satisfy is two criteria wearing one checkbox. When a second behavior cannot be built or proven alone (its code has its only caller in the first's, or neither can be observed without the other), the two are one criterion and one unit, and the criterion says so in a sentence ("landed as one piece, because ...").
2. **Name the verification, not just the state.** "Verify by actually running the install into a temp `--root`" beats "install works" - it tells the implementer what evidence to produce and the reviewers what evidence to demand.
3. **State the fallback if the ideal is impossible.** "If a clean fresh resolve is genuinely impossible, the fallback is BOTH: document it AND add a CI job that catches the regression." Without this, an agent that hits the wall either stalls or silently ships less.
4. **Flag what the gates cannot see.** If a criterion's proof lies outside the gate set (an artifact in a language your test suite never compiles, an install flow the dependency lock file hides), say so in the spec and instruct the reviewers to demand explicit evidence. The gate suite verifies what it verifies - a green gate on an unverifiable criterion is a false positive factory.
5. **Global constraints ride along.** Style rules, CI invariants, attribution rules - state them once in the spec; every unit inherits them.
6. **A shared blast radius is fine; ambiguous ownership is what hurts.** Two units touching the same file are NOT a defect: where the workflow declares `partition: by-blast-radius` for both, they never run at the same time (the second starts once the first resolves, branching off the integrated tree); otherwise they run side by side unless one `needs` the other. Either way per-unit worktree isolation keeps every reviewer on its own diff, so overlap reviews independently. The spec-05 disaster (three setup-path criteria, 40 rejections, five escalations) was long blamed on "reviewers see siblings' half-landed changes" - but worktree isolation makes that impossible. The real cause was cross-unit OWNERSHIP confusion through the shared context graph (rule 7) and open dispositions (rule 8): a reviewer grounding on a sibling's decisions enforced the sibling's criterion, so the unit could not converge. So split coupled criteria freely - just give each unit clean ownership (rule 7) and no open dispositions (rule 8). Only merge into one unit when the concerns are genuinely inseparable, not merely because they share a file.
7. **Assign every demanded mitigation to exactly one criterion, and say so.** When a review disposition spawns follow-up criteria, name which unit OWNS each mitigation and write the exclusion into the neighbors ("the orphan-id advisory is unit-9's, NOT this unit's") - otherwise a reviewer enforces a sibling's criterion and the implementer cannot converge on its own.
8. **A criterion must not leave a disposition open.** "Removed" and "ignored" are different verdicts on the same files; if the spec has not picked one, the implementer will pick one and a reviewer will pick the other. Decide in the spec; a criterion a reviewer can reasonably re-litigate is a rejection loop waiting to run.

These rules say what a loop-ready spec IS. The [planning field guide](planning-field-guide.md) is the other half - how to PRODUCE one: the failure catalog distilled from this repository's own run history, with a mechanical countermeasure for each recorded class. Read it before writing a spec.

The entry gate is real: `rigger run <spec>` refuses to start unless every acceptance criterion is covered by a stage. A spec with no enumerable criteria does not run - fix the spec.

## The workflow: `.rigger/workflow.yml`

The workflow is a GitHub-Actions-style DAG declaring defaults, a gate library, and stages. The example below is the Rigger repo's own `.rigger/workflow.yml` - Rigger produces itself with it, so the gates are cargo commands and the engineer is a Rust engineer. Nothing about the structure is Rust-specific: your gate library is whatever your CI runs (`npm test`, `pytest`, `go vet ./...`), and your engineer agent is whatever your stack needs.

```yaml
defaults:
  autonomy: auto_notify     # manual | auto_notify | silent
  grounder: symbols         # symbols | grep | nop
  max_retries: 6            # remediation depth before escalation
  review:                   # the review sequence every unit inherits
    lenses: [architecture-reviewer, sdet]
    adversary: adversary
    adjudicator: adjudicator

gates:                      # the verification library, referenced by name
  fmt:    { run: "cargo fmt --check",                         kind: core }
  clippy: { run: "cargo clippy --all-targets -- -D warnings", kind: core }
  build:  { run: "cargo build",                               kind: core }
  test:   { run: "cargo test",                                kind: core }

stages:
  plan:
    agent: planner
    produces: dag           # may extend the unit DAG at runtime (UnitProposed)

  implement:
    needs: [plan]
    agent: rust-engineer
    strategy: fan-out       # one agent per ready unit
    partition: by-blast-radius
    gates: [fmt, clippy, build, test]
    on_pass: merge
    coverage: "each unit is implemented, reviews itself, and integrates green"
```

rigger runs a gate's and an extractor's `run` with `sh -c` on Linux and macOS and with `cmd /D /S /C` on Windows, so a gate written for `sh` needs an `sh` on `PATH` there. A gate may declare `requires:`, the executables its command runs (`requires: [cargo-mutants, cargo-nextest]`). Every validating load (`config_store::load`, and `config_store::load_with_gate_requirements`, which it wraps and `rigger validate` calls) refuses a declared gate whose requirement is not an executable on `PATH`, and `rigger validate` prints one `gate <id>:` line per declared gate naming where each requirement resolved. `config_store::load_workflow`, and `config_store::read_scratch_defaults`, through which `rigger status` and `rigger watch` read their `defaults:`, never validate, so neither checks a requirement.

A gate may declare `post_merge: false` when it judges only the unit's own diff against the run branch (a content check over the added lines, a test-before-code ordering check). After a unit lands, the conductor re-runs the stage's gates on the merged tree; a gate declaring `post_merge: false` is skipped there, with a skip event naming the declaration, because the landed tree no longer differs from the run branch and the run would pass without checking anything. The gate still runs before the merge, in every implement and remediate pass. Leave the key off (it defaults to `true`) for a gate that reads the tree. rigger knows no gate by name, so only the declaration puts a gate in this set.

Upgrading an older workflow: the top-level `name:` key is retired, and `rigger validate` refuses a workflow.yml that still carries it - delete that line. An older scaffold's implement and checkin stages run `rust-engineer` whatever the project's language, and `rigger init` and `rigger setup` now seed that persona only from the Rust gate template set, which a template root (`--template <dir>`) supplies and a root `Cargo.toml` matches: without both, a deleted `.rigger/agents/rust-engineer.md` is not seeded again, so restore it or point both stages at an agent you define. The `build.wrapper` and `build.cache_dir` keys are retired, and `rigger validate` refuses a workflow.yml that still carries either - delete the line and declare under `build.env` the variables your builds need. rigger no longer writes or reads the machine-wide `rigger/build-cache` directory under `$XDG_STATE_HOME` (by default `~/.local/state`) an older binary pointed its compilation-cache wrapper at, so delete that directory to reclaim its disk. The `defaults.budget` key is retired, since every agent session already runs under `max_retries` and the failure taxonomy's per-class retry limits, and `rigger validate` refuses a workflow.yml that still carries it - delete that line. The `defaults.max_unit_added_lines` key is retired too, since unit size follows from one criterion per unit, and `rigger validate` refuses a workflow.yml that still carries it - delete that line. No prompt states a unit size cap, so a planner, adversary or adjudicator persona an older `rigger init` wrote holds a unit-size rule and a cap scope sentence that nothing fills; delete them from your personas. An older scaffold declares `max_parallel_units: 2`; delete that line to run as many units at once as the build budget has slots. An older scaffold's `defaults.review` has no `meeting:` key, so its units are reviewed in steps, as before: add `meeting: true` there, and drop `later_rounds: finders` if it is set, to have them reviewed in meetings.

Some behaviour a project once got unasked is now a `defaults:` key it declares, and an existing workflow.yml without the key behaves as declared, not as before: without `grep_guard: true`, no agent session carries the graph-first lookup hook and `rigger setup` removes rigger's own entry from `.claude/settings.json`, so add the key to keep a bare `grep` bouncing, and a `cat` that names no file and is given no input, which can wait until the tool's time limit, refused before it runs. Without `test_author: sdet-author` (or the id of whichever agent writes your periphery tests), no test author spawns at the build seam, whatever `.rigger/agents` defines, so add the key to keep that spawn; a load refuses an id no agent defines.

Some guidance an agent's prompt once carried now lives in a persona, and rigger never rewrites a persona a project already has, so copy each moved sentence into your own persona to keep it:

- "A round that changed documentation only gets no test." - the sdet-author's rule, in this repository's `.rigger/agents/sdet-author.md` and in the `sdet-author.md` persona `rigger init` scaffolds, under `## A documentation-only round`.
- "Split a criterion whose one unit would be too large into ordered units (each `needs` the one before it), each owning a named part.", "If you discover a NECESSARY sub-unit or an ordering dependency the baseline missed, propose it.", "NEVER propose a unit that maps to no acceptance criterion - that is scope creep.", "Propose each refinement the moment you decide it.", "Do not write code." and "Only omit the id when you truly intend a new sub-unit." - the planner's planning policy, in this repository's `.rigger/agents/planner.md` and in the `planner.md` persona `rigger init` scaffolds.

### The knobs that matter

**`max_retries`** is remediation *depth*, not review rigor. It bounds how many attempts a failed unit gets before escalating to a human. Raise it when a unit's defects are genuine but diminishing across iterations - it buys convergence room under the full-strength review; it never loosens the review bar. Every agent session sits under a bound where it is spent: a charged attempt under `max_retries`, an infrastructure rerun under its failure class's limit, after which the unit is held for the orchestrator, so no unit spins unboundedly.

**`obligation_age_bound`** bounds how old an open obligation may grow - a `DecisionMade` carrying `owed`, a step someone still owes - before it is marked overdue. It is a whole number of seconds: an obligation whose age is greater than it is overdue, and one at it is not. Absent or `0` (the default) is no bound, and nothing is marked overdue. rigger ships no value; set it in `defaults:` of `.rigger/workflow.yml`.

**`allowed_time`** and **`allowed_time_long`** are the short and the long time a matter - work that has stopped or gone quiet, or finished work not merged - may stand before it becomes the owner's. The long one is for finished work waiting to be merged and for a matter rigger itself has, the short one for every other matter. Each is a whole number of seconds. Above `0` it is the project's number; absent or `0` (the default) it is rigger's own, 30 minutes for the short time and one hour for the long one. Set them in `defaults:` of `.rigger/workflow.yml`. They do not move the bounds `rigger watch` uses.

**`autonomy`** says whether units pause for a human. Declare it in `defaults:` or on a stage, which overrides the default, and never on a gate: `manual` pauses the units of a stage that has gates, `auto_notify` and `silent` run them unattended. A run never changes it. Start new workflows at `manual` or `auto_notify`, and edit the workflow when its runs have earned more.

**`partition: by-blast-radius`** keeps overlapping units apart when each of them declares it: a ready unit that declares it starts only while its blast radius shares no file with a unit in flight that also declares it, and one whose radius is empty runs beside none of them; a unit that does not declare it is never held back and never holds another back. A criterion's blast radius is grounded on the CODE it names, never its prose: its code spans (backticked text) and its identifier-shaped bare words (containing `_` or `::`, or camelCase / CamelCase). A span grounds only when it NAMES CODE: an identifier or a `::` path names a symbol (`a::b<T>`, `foo(x)` and `store.open()` name `b`, `foo` and `open`), and a path the tree holds (`ingest.rs`, `.gitignore`) names that file. Everything else grounds nothing: a multi-word span such as a command line (`rigger reset --derived`) is prose about the code, a directory fragment (`src/`) names no file, a path the tree does not hold (`graph.db`, a runtime artifact) names nothing, and language keywords (`fn`, `pub`, `self`, ...) are never terms. The radius is every file that defines a named symbol, calls it or names it in an implementation header - as the symbol index records references, so a call written inside a macro invocation (`assert!`, `format!`, `json!`) is not counted - and every named file; a named symbol the index does not define (a string-literal event name, a name nothing defines yet) adds every file holding it as a whole identifier, never inside a longer word, and never a spec file. A name ending in `_` (`TYPE_`) is a family prefix and matches every member. With the knowledge graph present the radius widens from the named code's own files over structural edges only, and a criterion naming no code stays empty. Name the code a criterion touches in backticks; a criterion that names no code grounds nothing. Each file the planner names in backticks after the criterion's words joins the unit's radius too, whether or not the tree holds it yet; a unit whose radius is still empty runs alone under the partition. The full contract is section 2.4 of `docs/architecture-addendum-context-management.md`. Two units whose radii are disjoint run side by side - even when each criterion names a widely used symbol, whose whole neighborhood is already in its radius. Admission is continuous: when a unit resolves, its slot goes to the next ready unit at once, up to the width: `defaults.max_parallel_units`, or with none declared the build slot count `build.max_concurrent`, unbounded only when that is `0`. The width also bounds how many review lenses of one step run side by side, but not the reviewers of a meeting, who all start at once. Gate commands still queue on the machine-wide build slot (`build.max_concurrent`), so two side-by-side units overlap their agent work while their gate runs take turns. This plus worktree isolation is why parallel implementation is safe. The radius a wave schedules by is the one recorded in the log (`BlastRadiusComputed`), so a resumed driver decides the same way and `rigger stats` reports the share of grounded units whose recorded radii let them pair (the parallelism-retention line). A span naming a widely used word (`Store`, `path`) widens the radius and lowers that share.

### The per-unit lifecycle

Review is per unit, not a downstream stage. Each unit runs its own complete cycle, and a failure anywhere feeds back into *that unit's* remediation, never forward into integration:

```
 ground -> implement (RED -> GREEN, in a worktree) -> gates
   -> review: a meeting of the reviewers and the builder, the adjudicator only for what it cannot settle,
      or each review step in sequence (default: lenses in parallel -> adversary -> adjudicator)
   -> approve + green  =>  integrate (merge to the run branch); a meeting that settles approves
   -> reject or red    =>  remediate (resume each persona's session with the feedback)
                           ... up to max_retries, then escalate to a human
```

A re-attempt continues each persona's own session rather than starting a cold one. Every spawn runs as a Claude Code session whose id is recorded in the run log beside it; on the unit's next attempt the implementer and the sdet-author, and after a review round sent the unit back the reviewers of each review step, resume the session their role last ran as on that unit in the same worktree (`claude -p --resume`), sent only what changed: the implementer its prior-failure block (the failing gate evidence, the review reasoning and the REQUIRED list), the sdet-author what sent the unit back (the review round's delta, the gates the last attempt failed, or both), each review step that round's delta and REQUIRED list with the findings now recorded about the unit's files, the adjudicator also every finding its own round recorded. In a meeting the builder's seat goes on in the session that built the attempt, and the reviewers' seats of the next attempt's meeting in the sessions of the last. The criterion, the grounding slice and the diff they already read stay in the session. Because the id lives in the log, a driver relaunched by adoption resumes the same sessions; a role with no recorded session (a first attempt, a host that runs none), a session that ran in another worktree, a respawn within a round, and a resume whose session transcript is gone all start a fresh session on the full prompt. A reviewer respawned within its round is told, in its fresh prompt, the findings it already recorded that round. A hosted relaunch of an interrupted launch is sent the interruption note and sees those findings in the forked transcript; it is also sent the list only when the interrupted launch carried a resume task. Whichever way an agent is started, in a run started from a spec it is also told the questions already asked about that spec, with the answers that stand, as the log holds them when it launches. A new session is also sent each decision you recorded at a terminal that governs that spec, as you recorded it and in the order you did, so what you direct while a run is live reaches every session started after it; one that goes on is sent none again, and is given each you record while it lasts at its next tool call.

Consequence worth knowing: units run as overlapping pipelines, so an earlier unit's review can complete while a later unit is still building. Progress displays group by per-unit phase labels (`u3:Build`, `u3:Review`) precisely so this does not read as stages running out of order.

Every gate that runs for a unit gets `RIGGER_GATE_SCRATCH`, a directory beside the unit's worktree that the unit's gates share and no other unit's gate sees; a gate creates it when it needs one and touches only the names it created there.

### The check-in mutation sweep: bounds, scope and budget

The `mutation` gate is `cargo mutants` over the whole spec diff, run once by a `checkin` stage that lists it, after every implement unit has integrated: one remediation attempt for its survivors, then the sweep again. Its logic lives in this repository's `.rigger/gates/mutation.sh`, which no gate template set ships. To run it in your project, copy the script, declare the gate with its `requires` - `mutation: { run: "sh .rigger/gates/mutation.sh", kind: core, requires: [cargo-mutants, cargo-nextest] }` - and list it after `test` in the `checkin` stage's `gates` (`checkin: [fmt, build, test, lint, mutation]`). Each `requires` entry is an executable on `PATH`: cargo subcommands that `cargo install` adds live in `$CARGO_HOME/bin`, which must be on `PATH` for `requires` to see them. What it guarantees:

- **Scope.** Mutants come from every package the diff touches (`--workspace` with `--in-diff`), and each mutant runs only the tests of those packages plus the root package's, never the whole workspace's (`--test-package`, never `--test-workspace`). The package of a file is the nearest `Cargo.toml` that declares a `[package]`. A survivor this exposes is closed with a test in the right crate, never by widening the test scope.
- **Memory bound.** The sweep runs in its own transient systemd scope with `MemoryMax` at half of `MemAvailable` when it starts, so a runaway mutant can exhaust only the sweep's own memory - never the step that launched the gate or the operator's session. The scope carries `OOMPolicy=continue`: when the kernel's out-of-memory reaper ends a process inside it, that ends one mutant's build or test, not the whole sweep (systemd's default policy stops the entire scope). With no systemd user manager (a CI container) the sweep runs unbounded and the gate prints an advisory saying so. Separately, every test process runs under a 4 GiB address-space cap (`.cargo/pidns-runner.sh`).
- **Memory shape.** A healthy mutant copy is small: measured on a 32-core machine, a cold 8-job test build of the root package peaks at 1.3 GiB of anonymous memory (the rest of its footprint is page cache for the artifacts it writes, which the kernel reclaims at the bound), and its nextest run peaks at 3.0 GiB at 32 test threads and 1.5 GiB at 10. What reaches the bound is a runaway mutant: every test process in flight runs the same mutated code and can grow to the 4 GiB cap, so the exposure scales with the number of test processes in flight across all copies, not with the number of copies. The gate therefore holds that total at the core count: each copy runs cores / `-j` nextest test threads (passed after `--`, which cargo-mutants hands to the test phase only). `-j` comes from the bound at 5 GiB per job, at least 1 and at most 3: 5 GiB covers one build per copy plus the one core-wide test fan-out all copies share, for any `-j`.
- **Verdict on a reaper-ended mutant.** cargo-mutants exits 0 even when a mutant's phase was ended by a signal, so the gate reads each mutant's log. A test phase ended by a signal counts as a detection, like a timeout: the mutant made its tests grow until the reaper ended them. A build phase ended by a signal, or a compiler under it, means the mutant was never tested: the gate fails with an environment failure naming each such mutant and phase (the full list is `mutants.out/environment.tsv`), and it does not advance its incremental anchor, so the next run examines those mutants again.
- **Budget.** A typical unit diff sweeps in minutes, not hours: the baseline tests only the mutated packages (seconds), each job's first mutant pays one build of the root package in its copy, and each caught mutant stops at its first failing test (nextest). Each mutant's test run is bounded at 600 s, its waits for a turn to start a container included, and a timeout counts as a detection; nextest ends no single test itself, since a limit on one test would count its wait for its turn to start a container. Re-sweeps are incremental: only mutants in code changed since the spec's last swept tree, its earlier survivors, and catches whose catching test changed are examined again. Survivors belong to the run: each sweep records the run's base beside the tree it swept, and a later sweep whose recorded base is its own run's re-runs those survivors by name, wherever the tree sits. Narrowing also needs the tree still in its history: then the sweep covers only the changes since that tree, and a record of the run whose tree its HEAD no longer holds (a rewritten attempt) narrows nothing but still re-runs its survivors, so a rewrite never erases one. Any other record narrows nothing and carries none of its survivors, so the sweep is the whole spec diff against the run's base: an earlier spec's, wherever its tree sits - behind that base, or past it when that spec's escalated check-in is landed by hand during this run - and one with no recorded base. Catches belong to the project: whichever run recorded one, it is examined again when its catching test changed since the spec's own last swept tree, or, with none, since the run's base - so a spec that rewrites the test catching an earlier spec's mutant examines that mutant again. A run base the repository does not hold fails the gate before anything runs.
- **The instrument is the gate's.** A unit that adds an exclusion or examine key to `.cargo/mutants.toml`, or a skip attribute in the code, fails the gate before any sweep runs.

A `.rigger/gates/mutation.sh` an earlier `rigger init` wrote reads `$MUTANTS`, which rigger no longer sets, so it fails once wired: replace it with this repository's current `.rigger/gates/mutation.sh`.

`rigger reset --build-cache` reclaims every class of dead scratch `rigger validate`'s footprint names with that verb - dead per-unit caches, dead spawns' registered scratch, an ended critique's scratch, unowned agent scratch, and the shared gate build cache - and leaves a running critique's scratch and any entry a live process still holds (its working directory or an open file) where it is.

## The driver

`rigger run <spec> --base <ref>` drives every run. The conductor runs in-process and hosts each agent as its own headless `claude` process, so no interactive session is needed. Launch it in the background and follow it with `rigger status`, `rigger watch` and the dashboard (`rigger dash`). A run resumes from its event log. A hold (`rigger hold --reason <text>`) stops a run and Ctrl-C stops its driver: a held run launches nothing, a driver that ends while the hold stands is relaunched by `rigger release` alone, or, where the run holds itself for its questions, by an answer that leaves a unit no open question too, and an interrupted driver is never relaunched. Ending a driver's process any other way is a death, and the next `rigger status` (not `--line` or `--json`) or session start (`rigger prime`) brings it back by adoption, as `rigger release`, `rigger resume-unit` and such an answer do, each invoked from the main checkout, and as the next login does for a run started with `--relaunch-at-login`; no other command relaunches it. A crash, a forced end, a hangup and a reboot are each a death. A run started with `--relaunch-at-login` registers a login entry with the OS's login-start facility (a systemd user unit on Linux, a LaunchAgent on macOS, a script in the Startup folder on Windows) while the run is live, so a reboot mid-run brings it back at the next login without a session; the driver removes the entry as it ends on its own or is refused, and a login that finds no relaunch owed removes it, as a login does for a project on a volume not mounted at that login, whose run comes back by the usual relaunch at the next session start or `rigger status` and registers its entry again. Each launch with the flag and `rigger setup` remove an entry whose program was since uninstalled or moved, one line naming its key and program, and name in one line, leaving it, an entry under rigger's key that is not in the form rigger writes; an entry they cannot read is named in one line with its path and the error and left while the rest are swept, and a directory they cannot list is named the same way and none is swept, failing neither, and a host with no login-start facility leaves `rigger setup` silent. The relaunch adopts the run in the background, as relaunching the same command would, and says so in one line on stderr, its output in `.rigger/driver.out`. A driver that returned is not relaunched, save one that ended with its run held for the orchestrator or a person, which `rigger release` relaunches: one that parked on an operator hold, one left with nothing but units that wait for an answer, which such an answer relaunches too, or one that ended on a fault of the conductor's own, a spawn the API refused included, which holds the run naming the fault and exits non-zero. A driver that dies again within ten minutes of its relaunch is left stopped, and the line names the command that relaunches it by hand. An operator who wants unattended runs to outlive an interactive login may set the long-lived token (`CLAUDE_CODE_OAUTH_TOKEN`, made with `claude setup-token`); rigger never requires it and never stores it. To give it to the spawned agents only, leaving the operator's own sessions on their normal login, set it as `RIGGER_CLAUDE_CODE_OAUTH_TOKEN` in the environment rigger runs in: rigger hands its value to each agent it spawns, and to the login reads, as `CLAUDE_CODE_OAUTH_TOKEN`.

Setup is two commands in any repo: `rigger init` (config-only: writes `.rigger/` with starter agents and workflow) or `rigger setup` (init plus the hooks, the skills and the `rigger mcp` server). `rigger validate` checks the whole configuration - agents referenced by stages exist, gates referenced by name are declared, the DAG is acyclic.

`rigger setup` installs each shipped skill into `.claude/skills/`, and a rerun rewrites a hand-edit there. To keep your own text for a skill, commit it as `.rigger/skills/<name>/SKILL.md`, `<name>` the shipped skill's exact name: setup then installs that file verbatim in the shipped skill's place, with no overlay, while `rigger docs` and the docs drift gate keep the shipped text. Every other entry under `.rigger/skills/` is a stray that installs nothing, and setup lists it on every run.

## Running Rigger on a new project: the checklist

1. `rigger setup --template <dir>` in the repo root, `<dir>` a template root whose `scaffold/` holds your language's gate template set (a checkout of this repository holds the `rust` set).
2. Check the gates in `.rigger/workflow.yml`: `rigger init --template <dir>` takes them from the gate template set in that root matching your language, and declares none when no set matches or no root is named - write your own under `gates:` as `<id>: { run: "<command>" }`, and list each id in the `implement` and `checkin` stages. The gates must be the same checks CI runs, or the loop green-lights what CI rejects.
3. Adapt the starter agents: the implement and checkin stages run the implementer the matching gate template set brings (`rust-engineer` from the Rust set), or the language-neutral `implementer` when no set matches or no root is named - tune it to your language and project - and put your project's defect classes in the reviewer prompts.
4. In a git repository, commit what `rigger setup` wrote (`.rigger/`, `.gitignore` and `.mcp.json`), then push it to the base a start resolves (`origin/main` by default) or start with `--base <your branch>`: a run reads its definition from its item's tree, which is cut from that base. Then write a small spec (one or two criteria) and run it end-to-end at `autonomy: auto_notify`.
5. Read the run: the decisions emitted, what each review said and decided, what integrated. Calibrate prompts and gates against what you see.
6. Scale up: bigger specs, and more autonomy declared where the runs have earned it.

## Remediation, escalation, and what the loop never does

The failure policy is uniform everywhere: **escalate or bounded-retry - never silently drop, never infinitely spin.** A failed gate re-enters remediation with the failure attached. A review reject re-enters remediation with what it requires attached. Exhausted retries escalate to a human with the full evidence trail. A spec defect discovered mid-run is flagged against the spec (the authority gets amended; the agent does not quietly deviate from it).

The loop lands code on a **run branch** (worktree commits merge into it on green). Getting the run branch into `main` is your PR, your review, your merge - the loop does not push to main.
