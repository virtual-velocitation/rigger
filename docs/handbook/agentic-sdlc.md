# The Agentic SDLC: what agents own, what humans keep

This document maps the software development lifecycle onto Rigger's agent roles. It answers two questions for every stage: *can an agent own this today*, and *if so, which role, checked by what*. The short version: agents own everything whose "done" is machine-verifiable; humans own everything whose "done" is a judgment call about intent.

## The load-bearing principle

**"Done" is a machine-verifiable predicate, never "looks done."** Every stage you hand to an agent must terminate in a check a machine can run: a test that passes, a gate that exits zero, an adjudicator verdict grounded in cited evidence. If you cannot state the check, the stage is not ready to delegate - fix the spec, not the agent.

The corollary is where humans sit: at the points where the check itself is being *decided*. Humans write the acceptance criteria. Humans resolve design forks. Humans receive escalations. Everything between those points is agent territory.

## Stage-by-stage map

```
 SDLC stage            Owner            Rigger role(s)            Verified by
 ─────────────────────────────────────────────────────────────────────────────
 Requirements          HUMAN            (you, writing the spec)   loop-readiness gate
 Design decisions      HUMAN + agent    planner surfaces forks;   human answers;
                                        human decides             decision -> event log
 Planning              AGENT            planner                   coverage gate (every
                                                                  criterion -> a unit)
 Implementation        AGENT            implementer (your         red -> green TDD +
                                        language's engineer)      the project's gates
 Verification          MACHINE          gates (format, lint,      exit codes
                                        build, test)
 Code review           AGENT            lenses, adversary and     the meeting settles, or
                                        builder in a meeting;     the adjudicator's verdict
                                        adjudicator
 Integration           AGENT            the conductor (merge      green gates + approve;
                                        on_pass)                  CI re-verifies
 Documentation         AGENT            scribe                    docs match live code
 Release               HUMAN            (you: PR merge, tags)     CI + your review
 Maintenance /         AGENT + HUMAN    lessons resurface in      LessonLearned events;
 retrospective                          future grounding          escalations to human
```

### Requirements: the spec is yours

Rigger's entry gate (`loop-readiness`) refuses to start a run unless the spec has enumerable acceptance criteria. This is deliberate friction: the single highest-leverage thing a human does in this lifecycle is write "Done when" bullets that a machine or a strict reviewer can check. See [authoring-loops.md](authoring-loops.md#the-spec) for the format.

Do not delegate spec-writing to the loop that will consume the spec. An agent grading its own homework against criteria it wrote is the failure mode this whole architecture exists to prevent.

### Planning: the planner refines a deterministic baseline

The conductor itself creates one baseline unit per acceptance criterion - the deterministic decomposition. The **planner** (an Opus-tier agent) refines that baseline: it splits a criterion into several units, adds a necessary sub-unit, or wires a dependency edge, always by emitting `UnitProposed` events. Two hard rules bind it:

1. **Coverage is provable.** Every unit names the acceptance criterion it covers, the files it touches, and the gate that proves it. The coverage gate blocks the run if any criterion has no unit.
2. **No silent scope.** A need that surfaces mid-plan with no covering criterion is flagged as scope-creep and surfaced - never silently added. Scope is a human decision.

The planner reads code before planning. Most "new" work extends prior art; a plan that reinvents an existing seam is a planning defect.

### Implementation: one unit, one worktree, one writer

The **implementer** owns exactly one fully-specified unit inside an isolated git worktree. Its lifecycle is fixed: write the failing test, confirm RED, implement minimally, confirm GREEN, run the checks its change needs, commit; the workflow's gates run the full battery on the commit. It cannot recurse (spawn sub-agents) and it cannot see or touch another unit's worktree - isolation is what makes fan-out safe.

What it *can* see is the shared memory: before writing code it grounds itself (`rigger ground`, `rigger graph --around <file>`), and while working it reads peers' live decisions (`rigger peers`) and records its own (`rigger emit DecisionMade ...`). File isolation with decision awareness is the core split: agents never touch each other's work, and never work blind to each other's reasoning.

### Verification: gates are the floor, not the review

Gates are named shell commands - your formatter check, your linter at its strictest, your build, your test suite, in whatever toolchain the project uses - declared in the workflow YAML. They run *before* review, every time, and a red gate feeds straight back into the unit's remediation loop, or, on a change made in the unit's review meeting, back to the builder there - a reviewer's time is never spent on code that does not build.

Autonomy is declared on a stage or in `defaults`, never on a gate, and a run never changes it: a stage at `manual` pauses its units for a human, and one at `auto_notify` or `silent` runs unattended. No pass or failure changes it; you do, by editing the workflow.

### Code review: a meeting or a sequence of steps, adversarial by construction

Review is **per unit**, not a downstream stage. A workflow names its reviewers by three kinds - lenses, an adversary and an adjudicator - and holds the review in one of two ways. [The review ceremony](authoring-loops.md#the-review-ceremony) shows how each is declared.

**A meeting** (`meeting: true`, which `rigger setup` writes into a new project). Once the unit's gates are green, its lenses and its adversary start together, each in a session that stays open, and say first whether the code delivers the criterion, then what is wrong in it. The agent that built the unit answers every point, by changing the code or by saying why it stands; a change is committed and gated at once, and a red gate goes back to the builder there. Every reviewer is then given the others' words, the answer and the change, and speaks again. The unit is approved when none of them has anything to add. The adjudicator is called once, for what the room could not settle, and rules on that alone. So a flaw is mended while both sides hold it, with no new attempt.

**A sequence of steps.** The default sequence is the three steps below, one of each kind in that order, and a consumer may extend it.

- **The lenses.** Two or more expert reviewers (architecture, technical/SDET) read the unit's diff in parallel. Each has a lane and stays in it.
- **The adversary.** Reviews *the lenses' findings and the diff*, and tries to prove the lenses wrong: it surfaces the substantive issues they all missed, refutes overreach on narrow factual grounds only, and proves its claims by running them - one named test, a reversion probe - rather than trusting anyone's report, while the gate evidence in its prompt already proves what the gates ran on that tree. Its success is catching real problems, not converging.
- **The adjudicator.** The neutral final judge. Weighs the lenses against the adversary, blocks only on the review rule's three classes - wrong code, an unmet Done-when criterion, a missing test for a behaviour a Done-when criterion names - with every other finding a note that never fails the unit, and renders the approve/reject verdict that gates integration.

The economics: every finding is a win for the adversary and a failure for everyone upstream of it - the implementer should have left it nothing to find. That framing pushes quality left; the target state is a strict adversary that consistently *loses* because first-pass work is airtight.

### Integration: merge on green, remediate on red

Only an approved review - the adjudicator's approve, or a meeting that settled - with green gates integrates a unit (`on_pass: merge`). A reject or a gate failure re-enters that same unit's remediation loop - the implementer resumes its own session with the feedback, and each reviewer resumes its session with the round's delta - bounded by `max_retries` (default 3). Exhausting the bound **escalates to a human**; it never silently drops the unit and never silently merges it.

### Documentation: the scribe owns accuracy

Code lenses do not review docs. A dedicated **scribe** agent cross-checks documentation claims against the live code after a change lands and fixes staleness in place. Feed it the code delta, not the whole tree.

### Maintenance: lessons are memory, escalations are training data

When a unit escalates, when a reviewer catches a defect class, when an agent hits a wall - that is recorded as a `LessonLearned` event, and the fix of a defect found is recorded as owed. Lessons attach to the files and decisions they concern, so future grounding *resurfaces them exactly when the next agent is about to touch the same ground*. This is how the fleet stops repeating mistakes: not by a bigger prompt, but by structural memory.

## Where humans stay in the loop, permanently

1. **Acceptance criteria.** You define done.
2. **Design forks.** When two architectures are genuinely valid, an agent surfaces the fork with a recommendation; it does not pick for you.
3. **Escalations.** A unit that exhausts `max_retries`, a spec defect flag - all land on your desk with the evidence attached.
4. **Scope.** Discovered work gets flagged, not silently added. What becomes a unit is your call.
5. **Release.** The loop lands commits on a run branch; merging that branch to main - and anything else outward-facing - goes through your PR review.

## Adoption order: what to hand over first

If you are introducing agents into an existing SDLC, delegate in this order - it tracks how verifiable each stage's "done" is:

1. **Verification** (day one) - gates are just your existing CI commands, run earlier and per-unit.
2. **Implementation of well-specified units** - the strongest gate coverage, the tightest isolation, TDD-enforced. This is where the leverage is.
3. **Code review** - start with the panel *advisory* (autonomy `manual`, you read what the reviewers said and decided), ratchet to gating once you trust its calibration against a few weeks of your own reviews.
4. **Planning** - once your specs are consistently loop-ready, the planner's coverage gate makes decomposition safe to delegate.
5. **Documentation** - the scribe, fed deltas.

Do not start by delegating design or requirements. Those are where a wrong call is cheapest to make and most expensive to discover.
