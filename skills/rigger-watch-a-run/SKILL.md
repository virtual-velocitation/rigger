---
name: rigger-watch-a-run
description: Monitor a run you just launched, or one that has driven unattended a while, for the five signals a run can be failing on even while every other view still looks healthy. Read this before walking away from a launched run.
---

# rigger-watch-a-run

## Procedure

On EVERY look, check all FIVE signals below, not just the one you already suspect - a run can read healthy on any single signal while another one is quietly failing, which is why liveness reads healthy in a stalled run (signal 5 exists for exactly that case):

1. **escalated blockers** - a unit `rigger status` (or the dashboard) marks `escalated (awaiting a human)`, or `handed back for question <ids> (left: <ids>)`. Respond with `rigger-handle-an-escalation`.
2. **heartbeat staleness** VS LIVE AGENT PROCESSES - an in-flight agent's last heartbeat is stale but its worker process is actually gone, not merely slow (the driver quit, crashed, or the machine slept). Respond with `rigger-resume-a-run`.
3. **dash liveness** - the dashboard URL does not answer, `rigger watch` reports it not serving or answering that something is wrong, or a browser just spins. Respond with `rigger-restore-the-dash`.
4. **reject-recurrence trend** - a unit keeps failing the SAME finding rather than converging (reject-recurrence at or past the diagnose threshold). Respond with `rigger-diagnose-churn`.
5. **frontier progress** - is the run actually consuming what it spawns? A spawn id surviving consecutive looks, an hours-old last run event under "working" agents, or a repeating wave is a STALL even though every signal above reads clean - this is why progress is its own signal, not a restatement of liveness. Respond: hold the run with rigger hold --reason <text>, then stop the driver and diagnose before another round spends. A hold (`rigger hold --reason <text>`) stops a run and Ctrl-C stops its driver: a held run launches nothing, a driver that ends while the hold stands is relaunched by `rigger release` alone, or, where the run holds itself for its questions, by an answer that leaves a unit no open question too, and an interrupted driver is never relaunched. Ending a driver's process any other way is a death, and the next `rigger status` (not `--line` or `--json`) or session start (`rigger prime`) brings it back by adoption, as `rigger release`, `rigger resume-unit` and such an answer do, each invoked from the main checkout, and as the next login does for a run started with `--relaunch-at-login`; no other command relaunches it.

FIRST instruction, every time: on launch, ARM `rigger watch` under the harness's background monitor - it polls store and status on its own (default every 180s, `--interval <s>` to change it) and folds these same five signals, plus a sixth store-integrity check of its own, into one printed line per anomaly. It also prints a line for every open hold no probe will end, driver or no driver, naming who resolves it (you, the orchestrator, first; a person once your fix has not held) and its response. It also prints an `obligation overdue` line for every open obligation older than the age bound `.rigger/workflow.yml` declares in `defaults.obligation_age_bound`, and its response: do what it owes, then emit a `DecisionMade` whose `supersedes` names it, or answer an ask by the command its `closes` gives. And it prints an `open question` line for every question open about the run's spec, whatever run asked it, again when it is restated, claimed on, handed to the owner or an "I don't know" is said to it, and its response: read what each choice leads to, then emit a `DecisionMade` whose `answer` gives its id as `question` and a choice or your own words as `says`; where it is yours to answer and only the owner can settle it, give `for_the_owner` and why in place of `says`, which hands it to him; where its line says it is the owner's, ask him; it holds a piece only where its line says so. And it prints each message the orchestrator of another clone sends this one with `rigger say`, within seconds of its being sent, whatever the interval; arm it with `--notices`, so that it prints a notice of each in place of the words, which your next tool call is given anyway. The manual look above is the FALLBACK for when nothing is armed, exercised at least once per remediation cycle even while `rigger watch` is running.

## Anti-move

Do not make polling `git log` or `ps` by hand the PRIMARY view - a shell only shows what a shell can see, and misses the signals the store and status already resolve for you (escalation, reject-recurrence, frontier progress). And do not hand-intervene in a run that is merely SLOW, not stuck: a long-running unit with fresh heartbeats and advancing store events is working, not stalled, and hand-driving it only races the loop (see rigger-resume-a-run's own anti-move).

## See also

rigger-handle-an-escalation, rigger-resume-a-run, rigger-restore-the-dash, and rigger-diagnose-churn - the four response skills this protocol routes to by name; never invent a response beyond them.


## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
