---
name: rigger-handle-an-escalation
description: Act on a unit the loop handed back - `rigger status` (or the dashboard) names it `escalated (awaiting a human)` after it exhausted its remediation attempts, or `handed back for question <ids> (left: <ids>)` while a question holds it. Read this before touching the unit's branch or relaunching the run.
---

# rigger-handle-an-escalation

## Procedure

A unit that reads `handed back for question <ids> (left: <ids>)` did not give up: a claim that a question holds it stands, so once what was under way on it finished nothing more was started on it and nothing of it landed. Its work is kept on its durable branch, a tree git refused to commit on its kept ref (`rigger/kept/<unit-id>`) instead, and the claim charged it no attempt. Each lane of a unit built in parallel keeps its work the same way, every lane after the first under `<unit-id>-spec<n>`. It waits on those questions, the `left` list naming each with no answer yet (`rigger owed` shows them), and what needs it waits with it while every other unit goes on. `rigger resume-unit` refuses it, naming the questions left, and grants nothing. What follows is for a unit that gave up at its bound.

An escalated unit gave up at its remediation bound - its stage's or fan-out template's own `max_retries`, else `defaults.max_retries` (3 when neither is set), the bound its `reject-recurrence #n/max` blocker line showed. The loop will not retry it on its own; it is waiting on a human decision. Read the recorded lesson for the CONCRETE final failure - via `rigger peers` scoped to the unit's files, or the dashboard - rather than guessing: the escalation lesson carries the actual failing gate or review reason, not a placeholder, and that reason is the bounded remedy you are about to apply.

Apply EXACTLY that remedy on the unit's durable branch (`rigger/u/<unit-id>`, the branch rigger itself created and kept for this unit's committed work across every attempt) - nothing more, nothing less. When the last attempt left work outside a commit - work git refused a step on, or a plan its planner did not commit - the tree that attempt left is kept as one commit on the unit's kept ref (`rigger/kept/<unit-id>`), the escalation lesson naming the commit and the ref, and the tree itself is removed. A unit whose speculation lanes all lost keeps each lane git refused the same way, lane 0 on `rigger/kept/<unit-id>` and lane n on `rigger/kept/<unit-id>-spec<n>`, the lesson naming each; a lane whose HEAD had left its branch keeps that branch's commits too, as the keep's second parent. That commit carries the tree exactly as the attempt left it, refused content and conflict markers included, and it is never on the unit's branch: read it (`git show rigger/kept/<unit-id>`, or a worktree of your own on it) and bring onto the unit's branch only what the remedy keeps, as a commit git's own checks accept (`git checkout rigger/kept/<unit-id> -- <path>` in a tree on `rigger/u/<unit-id>`, then commit). Free the branch from that tree before the relaunch (`git -C <tree> switch --detach`, or remove the tree), since a run that finds the unit's branch checked out outside rigger's work root holds and names the tree. The kept refs go when the unit integrates. A run of another spec that plans a unit of the same name first sets it aside to `rigger/orphaned/<unit-id>-<sha>`, where the commit stays, and while a worktree has it checked out rigger never moves or deletes it, a later keep standing under `rigger/orphaned/` instead. Then relaunch the run fresh - `rigger run <spec> --base <ref> --fresh` - against the same, otherwise-unchanged spec: the conductor mints a new run boundary, and the loop picks the escalated unit back up with a clean remediation budget. Stop the old driver first if it still runs, so the run you relaunch is the only one driving: A hold (`rigger hold --reason <text>`) stops a run and Ctrl-C stops its driver: a held run launches nothing, a driver that ends while the hold stands is relaunched by `rigger release` alone, and an interrupted driver is never relaunched. Ending a driver's process any other way is a death, and the next `rigger status` (not `--line` or `--json`) or session start (`rigger prime`) brings it back by adoption, as `rigger release` and `rigger resume-unit` do, each invoked from the main checkout, and as the next login does for a run started with `--relaunch-at-login`; no other command relaunches it.

## Anti-move

Never hand-merge the unit's durable branch onto the run branch yourself - that bypasses review and integration and forks the merged code away from what the event log says happened. And never re-implement more than the remedy names: scope creep here is work the next review has no record of and did not ask for. If the remedy genuinely needs more than a bounded fix, that is a reason to amend the spec (see planning-a-spec), not to freelance on the branch.

## See also

rigger-resume-a-run for the DIFFERENT case of a merely-interrupted run, where `--fresh` is the wrong move.


## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
