---
name: rigger-restore-the-dash
description: Get the run dashboard serving again when its URL does not answer, `rigger watch` reports it not serving or says the dash answers that something is wrong, or a browser just spins. Read this before restarting the dash or touching its marker file by hand.
---

# rigger-restore-the-dash

## Procedure

The dash is a SINGLETON per project: at most one `rigger dash` serves a given project's fixed address at a time. A second `rigger dash` against an address a real rigger dash already answers on reports that address and exits 0 rather than binding a second one - so a not-serving dash is never "already running somewhere else", it is genuinely down.

`rigger status`'s dashboard line probes the recorded dash URL's own port and says `not serving` when nothing answers there. `rigger watch --once` verifies the recorded marker by actually probing its port, and prints a `dash liveness` line naming the dead PID when nothing answers there. With no marker recorded, `rigger watch` probes the recorded dash URL's OWN port directly, and its `dash liveness` line names no pid. Once the run is done the only `dash liveness` line `rigger watch` prints is that of a dash that answers that something is wrong, so read `rigger status` then.

When that line says the dash `answers that something is wrong`, the dash is up and restarting it is not the cure: a second `rigger dash` only reports its address. What follows is the dash's own account of why it cannot read its project's record, and `rigger status` prints it too. Put right what it names: `the record cannot be read` gives the reason, and `the record did not answer` is a record that is slow or on a server that cannot be reached, so ask again, and where it stands look at that server. The dash reads its record afresh each time it is asked, so the next `rigger status` shows the cure with no restart. The command that printed the words read this project's record itself, so where nothing is wrong with it, see whose dash that is: the page at its address names its project in the header.

Restart with a plain `rigger dash` (no flags needed for the default address). The singleton bind then does the right thing either way: if the address is genuinely free it binds and serves; if a live rigger dash is already there after all, it reports that address and exits cleanly instead of fighting it.

The HUNG-HOLDER case is the one that actually hangs a client instead of failing cleanly: the marker records a port whose process died, froze, or was suspended without releasing it, so a fresh probe against that port neither serves nor cleanly refuses - it just hangs, and so does anything waiting on it. The marker's own PID, not a fresh diagnosis, is what names the culprit: `rigger watch` reads it and prints that exact PID on its dash-liveness line. RESUME that process if it is merely stopped (a suspended terminal, a paused container), or KILL it if it is dead weight - THAT pid, the one the marker and `rigger watch`'s own line actually name - then restart with `rigger dash`. When NO marker is recorded, `rigger watch`'s line names no pid at all - skip straight to restarting with `rigger dash`; its singleton bind never fights a genuinely-live dash, and a bind failure against a real non-dash holder is then a manual, outside-`rigger` situation, never one to guess a pid for.

## Anti-move

Never hand-edit the dash marker file to "fix" it - it is a breadcrumb rigger reads to name a pid, and a hand-edited value only names the wrong one. And never kill a process by PORT-ADJACENT GUESSWORK ("kill whatever's near the dash port") - resume or kill the EXACT pid the marker and `rigger watch`'s own line name, never a guess, and never one you found some other way when the line names none at all.

## See also

rigger-watch-a-run names dash liveness as one of its five signals, routing here by name; rigger-diagnose-churn for the DIFFERENT case of a unit that keeps failing review, not a dead dashboard.


## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
