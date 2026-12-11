---
name: rigger-reset-store
description: Store hygiene for rigger's own state - growing .rigger/ disk usage, the bloat advisory from `rigger validate`, or replay running slow. Read this before running `rigger reset` or touching any store file by hand.
---

# rigger-reset-store

rigger keeps four files under `.rigger/`, and only two of them hold anything durable:

- `events.db` - the event log. This IS the truth: every decision, finding, lesson and run milestone rigger has ever recorded, in the order it happened, and each run's mechanics (spawn requests, gate verdicts, progress) until `rigger reset --runs` moves an earlier run's to the episode archive. Nothing else derives it; it derives everything else.
- `episodes.db` - the episode archive: the mechanics of the runs before the current one, which `rigger reset --runs` moved there out of `events.db`. Nothing in rigger deletes it: once you no longer want those runs' mechanics, delete it whole, `episodes.db` with its `episodes.db-wal` and `episodes.db-shm`. It is valid only beside the log that wrote it: whoever deletes `events.db` deletes it too, and whoever restores `events.db` from a backup first moves `episodes.db`, `episodes.db-wal` and `episodes.db-shm` aside.
- `graph.db` - the context graph. A REBUILDABLE projection of the event log and the tree: rigger-build-graph regenerates it from `events.db` and the project's files, so losing it loses time, never truth.
- `progress.db` - live progress telemetry: each agent's reports and the supervisor's beats. Never replayed into a run's state; it is a side channel `rigger status` and the dashboard read to show what an agent is doing right now, `rigger status` reads to say whether a held run resumes by itself, and a live session's host reads to class a failed session and time its silence.

## Procedure

`rigger reset` with no flags is the MENU, not an error: it exits 0 and prints one line per prunable accumulation, each with a measured count and the flag that acts on it. It is read-only - safe to run any time just to look.

- `rigger reset --runs` prunes dead-run rows and superseded edges out of `graph.db`. It works over ANY event-store backend (the graph is always a local file); rerun it any time, especially before a large run. When no driver is alive (no `rigger run` holds the lock, no in-flight spawn's liveness marker is younger than its wall-clock bound, no driver registration for the store has a heartbeat inside the idle window) and every spawn of the run has ended on a real result, it also closes the current run's units whose branch work is already landed on `rigger-run`: a unit landed by hand gets the `UnitIntegrated` only the conductor mints, so `rigger status` stops reporting the finished run as working. With no driver alive, on the embedded sqlite store, it also moves the event log's episodic rows of every run before the current one (spawn requests, gate verdicts, progress and the rest of a run's mechanics) from `events.db` to `.rigger/episodes.db` and reclaims the space they held; a server-backed log keeps its episodes, and with a run live the reset moves none and says why. Besides that move it only appends; a live run is left untouched, so stop its driver first: A hold (`rigger hold --reason <text>`) stops a run and Ctrl-C stops its driver: a held run launches nothing, a driver that ends while the hold stands is relaunched by `rigger release` alone, and an interrupted driver is never relaunched. Ending a driver's process any other way is a death, and the next `rigger status` (not `--line` or `--json`) or session start (`rigger prime`) brings it back by adoption, as `rigger release` and `rigger resume-unit` do, each invoked from the main checkout, and as the next login does for a run started with `--relaunch-at-login`; no other command relaunches it. A spawn answered only by its liveness fault has not ended - the run halts on it and a relaunched driver re-parks it - so a dead run with a hung spawn stays open and the reset names it: record its real result with `rigger result <id>`, then rerun `rigger reset --runs`. Every `rigger run` registers as the run's driver, so a hand-landed unit closes once the last run's stamp is older than the idle window; a courier's (`emit`, `result`, `progress`) discovery refresh never counts as a driver, so your own courier just before the reset never holds it back. It also removes the output a relaunched driver left (`.rigger/driver.out`) once no driver holds the step lock. It prints and removes what a session's keeper left running (`.rigger/keeper.out`).
- `rigger reset --derived` deletes every derived event of `events.db` in one transaction and vacuums so the file shrinks on disk; `rigger setup` runs the same delete once the graph it rebuilds is in place. Every other event - every decision, finding, lesson, gate verdict, the whole run history - survives byte-for-byte. The delete runs on the embedded sqlite backend only, and it refuses (unless overridden with `--force-live`) while a run is live against the store. Once the delete has run it removes the code store's facts memo (a cache reads refill); a refused `--derived` removes nothing.
- `rigger reset --build-cache` reclaims the rebuildable scratch beside the stores: every dead class `rigger validate`'s footprint names with this verb (dead per-unit caches, dead spawns' registered scratch, an ended critique's scratch, unowned agent scratch) and the shared gate build cache; a critique whose critic is still running keeps its scratch. It checks each entry for a live holder first - a process whose working directory or open file is inside - and leaves a held entry where it is. It needs no event-store backend.
- The flags compose: `rigger reset --runs --derived` sheds both store accumulations in one pass.

## Anti-move

Never touch `events.db`, `graph.db`, or `progress.db` with raw SQL, `rm`, or any tool outside `rigger reset`. The event log is append-only truth: a hand-edit or a hand-deleted row can desync the graph from the log in ways `rigger reset --derived`'s own delete is specifically built to avoid. A store file that is genuinely corrupt is an incident to fix at its root, never a reason to reach for a database client.

## See also

rigger-build-graph if `graph.db` needs regenerating rather than pruning.


## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
