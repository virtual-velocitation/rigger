---
name: planning-a-spec
description: Use when writing, splitting, or amending a spec for a rigger loop run - before launching `rigger run` on new work, when a plan-critique gate rejects a decomposition, when a run churns in review and the spec is suspect, or when turning bug reports or design discussions into Done-when criteria.
---

# Planning a spec

## Overview

A loop run's outcome is mostly decided at spec time. This skill is the whole authoring procedure.
For the reasons behind it, read the
[failure catalog](https://github.com/virtual-velocitation/rigger/blob/main/docs/handbook/planning-field-guide.md)
and the
[shape rules](https://github.com/virtual-velocitation/rigger/blob/main/docs/handbook/authoring-loops.md).
Follow the recipe in order - each step exists because skipping it has a recorded escalation attached.

## The recipe

**1. Ground the Goal in evidence.** State the problem with measured numbers and real anchors
(`path/to/file:line`, event counts, durations) - look them up via `rigger graph --show/--around` and
`rigger peers`, not memory. A goal an implementer can re-verify is a goal an adjudicator can
hold the line on.

**2. Close every disposition.** Scan the draft for "or", "either", "could", "worth
considering". Each becomes a decision recorded in Design ("BACKEND SCOPE, decided here so no
unit has to: ...") or an explicit Notes deferral OUT of scope. A disposition left open is a
rejection loop: implementer picks one reading, reviewer picks the other.

**3. Run the constraints walk.** For every Global constraint x every criterion (and every
mechanism Design prescribes), walk the corner-case list: empty, repeated, REVERT/rollback,
DROPPED (a fact present in an earlier generation and absent in a later one), concurrent actors,
crash-resume, cold start (fresh process, empty memory), existing data (a store or tree that
predates the mechanism). Write what must happen into the spec. If a prescribed mechanism fails
a corner under a constraint, the spec is self-contradictory - fix it now; the panel will
otherwise find it around attempt 5.

**4. Place state explicitly.** Any criterion about dedup, persistence, recovery, budgets, or
caches names WHERE the authoritative state lives (the log, a file, a flock) and names the
inadequate stand-in ("an in-memory seen-set is NOT an implementation of this guard") so the
easy-but-wrong implementation is rejected by the text, not by attempt 4's adversary.

**5. Write criteria to the criterion contract.** Each checkbox is:
- ONE observable behavior, self-contained in one-to-two sentences, copyable verbatim as a
  unit's whole contract (each unit is given its criterion's exact text);
- named verification ("a test proves X ... pinned at the Y seam"), not just a state. A criterion
  that changes only config or wording names no test: it is made and read by the reviewer;
- ownership INSIDE the checkbox ("This criterion OWNS the selection surface") with exclusions
  on every neighbor that could claim the concern ("the advisory is criterion 3's, NOT this
  one's");
- the code it touches named in backticks (`run_wave`, `src/ingest`). The unit's
  blast radius grounds only on those spans and identifier-shaped words, never on prose, so
  under `partition: by-blast-radius` a unit that names no code runs alone, graph or no graph.
  A span naming a defined symbol grounds on its definition and references, an undefined name
  on the files holding it as a whole word, and a file path on that file; a multi-word span
  (`rigger validate`) grounds nothing, so name the symbol a command runs through rather than
  the command line. A name ending in `_` (`TYPE_`) matches its whole family; when that family
  is wide, name the constants the unit touches instead. A file the planner names in backticks
  after the criterion's words joins the unit's radius, whether or not the tree holds it yet.
Type shapes, tables, long detail: a non-criteria Notes section. Two behaviors joined by "and"
that can each be built and observed alone: two checkboxes. When the second cannot be built or
proven alone (its code has its only caller in the first's, or neither can be observed without the
other), the two are one criterion and one unit, and the criterion says so in a sentence ("landed
as one piece, because ..."). A criterion written this way is not a bundling defect. A Landing
order orders criteria and never bundles two into one unit: a plan critique reads a unit carrying
two criteria as a bundled criterion and blocks it.

**6. Carry the project's own Global constraints.** State them once in the spec; every unit
inherits them: no new event type unless the spec's whole point is one; fallback stated for any
criterion that might be impossible; anything the gates cannot see flagged for the adjudicator to
demand evidence on.

**7. Preflight, the meeting, then launch.** Walk `spec-preflight` Steps 1 and 2, record the request
the spec answers in the requester's own words (the `spec-meeting` skill says how), hold the spec's
meeting with `rigger critique <spec>` (the `spec-meeting` skill) until its text is settled or you
close it, then finish `spec-preflight`: under a workflow with a critic `rigger run` begins a new run
on no other text.
`rigger validate` is mandatory (it catches
model-alias drift - run `rigger canary --if-model-changed` on a warning); `rigger reset --runs`
before a large run; anchor `--base` on the ref the work must land on. Launch with `rigger run <spec> --base <ref>`
only.

## Amending mid-run

Design and Global constraints only - criteria checkboxes are the run's identity (editing one
orphans the live run). Commit the amendment on the run's branch when no step is mid-flight and make
it in the main checkout alike: `rigger run <spec>` refuses to start while the two texts differ. Then
`rigger emit DecisionMade` naming the spec file so in-flight reviewers see the change through the
graph immediately. Still escalates? Restart fresh: durable branches carry the work.

## Quick reference: churn signature -> planning defect

| Signature in the run | Catalog class | Fix at spec time |
|---|---|---|
| Plan-critique rejects twins with identical criteria | F1 ownership | OWNS inside checkbox + neighbor exclusions |
| Plan-critique names one criterion, two mitigations | F2 bundling | Split the checkbox, or make it say why the two land as one piece (step 5) |
| Panel rejects every mechanism variant; `cause: spec-ambiguity` | F3 contradiction | Constraints walk (esp. revert) |
| Implementer and reviewer disagree on a reading | F4 disposition | Decide it in Design |
| Guard/dedup rejected as process-local | F5 state placement | Name where state lives + the banned stand-in |
| A unit builds part of its criterion, or is judged by another part | F6 copyability | One-sentence criteria, detail to Notes |
| First run after a while churns everywhere | F7 environment | validate preflight + canary on drift |
| High attempt counts, findings about worktrees/caches/quota | F8 infra noise | Audit findings; fix infra separately |
| A ratified unit rejected again each round for a new prose claim | F9 claim surface | Bound the claim surface in the criterion; delete an unowed claim rather than qualify it |
| Plan-critique rejects two criteria that each need the other's change | F10 landing-order circularity | Landing-order simulation (spec-preflight step 1) |
| Identity claim rejected with `cause: spec-ambiguity` once a fact is dropped | F11 undecided removal | DROPPED corner + named comparison surface (spec-preflight step 2) |

## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
