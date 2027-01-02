# Architecture addendum: Native Claude Code integration

> Rigger runs its agents on Claude Code, under the operator's Claude Code login. This
> addendum specifies the integration: rigger owns the run as a supervised process, launches
> every agent as a headless Claude Code session it can see into, holds the run through any
> outage and resumes it without a person, and meets the operator's interactive session
> through a plugin. Every seam is a documented Claude Code surface. The body describes the
> target state; the present state appears only in Problem and Delivery.

---

## 1. Problem (measured)

The run is hosted inside a chat session's workflow script. The script sees an agent as a
promise that resolves to text or to null, so rigger infers what it needs to know.

| Rigger needs to know | What it has today | Observed cost |
|---|---|---|
| why an agent died | `null` from the script API; a generic non-zero exit in `crates/rigger-agent-host/src/driver/cli.rs:88`; no Rust path maps 401, 429 or 529 | a login expiry stopped a run; status read "working, nothing needs a human" for 17 h |
| whether an agent is alive | a marker file the agent is asked to touch | the first step after the outage read the marker 61,963 s stale, recorded a liveness fault and halted; manual re-drive |
| where an agent works | a sentence in its prompt; its tool cwd is the operator checkout | 20+ edits landed in the operator checkout; the next landing was refused |
| which session is the agent's | a search of harness files for the spawn id | no transcript or token totals in the log |
| what an agent concluded | prose parsed for a verdict line (`crates/rigger-conductor/src/conductor.rs:10513`); self-reported results by shell-out | an empty-stdin report overwrote a real result; one spawn recorded two |
| when the run needs a person | polling by the operator session | about 60 unanswerable polls in one night |
| how long a step may run | a 10-minute tool cap on the agent that relays `rigger step` | every longer gate or integration step is detached by hand |

Spawn errors bypass the failure taxonomy (`crates/rigger-domain/src/failure.rs` classifies gate output only), so
an API outage charges a unit's remediation attempts. `RunStarted` is the only run-level
event; no held state exists. A chat message typed during a run reaches the relay agent and
halts the driver. Three drivers exist and none is whole: the CLI driver blocks on
`output()` and parses stdout afterwards, the workflow script is the primary path, a Node
shim is a fallback.

A probe of `claude -p --output-format stream-json` with an invalid credential shows what
the documented surface already offers: within one second the stream carries
`{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":618,
"error_status":401,"error":"authentication_failed"}`, repeated with doubling delays for
over two minutes while the session stays alive.

### Non-goals

- No API key. The credential is the operator's Claude Code login (or that subscription's
  long-lived token); rigger reads auth state and never stores or sets a credential.
- No second agent runtime. Agents stay Claude Code sessions with its tools, permissions,
  hooks, MCP and skills; rigger does not reimplement the agent loop on the Messages API.
- No dependence on undocumented internals: no harness file layouts, no prompt-text joins.

---

## 2. Invariants

1. **Rigger owns the run.** One supervisor process per run, outside any chat session.
   Closing, compacting or logging out of a session never stops a run; chat never reaches
   an agent.
2. **Know, never infer.** Each fact about an agent comes from a typed surface: process
   cwd, a session id rigger minted, the message stream, Claude Code's error category, hook
   input, structured output.
3. **An outage is a state, not a failure.** An API-side failure never charges a unit and
   never reads as a hung agent.
4. **The log is the state.** Holds, releases, launches and failure classes are records; a
   fresh process derives the whole situation from them.
5. **Liveness counts supervised, unheld seconds.**
6. **One host.** Every persona launches through the same path.

---

## 3. Topology

```
  OPERATOR SEAM (plugin)                THE LOG                    AGENT SEAM (host)
  Claude Code interactive session    events + progress          rigger run (supervisor)
 +------------------------------+   +---------------+   +--------------------------------+
 | skills      /rigger:run ...  |   | RunHeld       |   | conductor loop (in-process)    |
 | MCP tools   status hold      |-->| RunReleased   |<--| hold controller + probes       |
 |             release resume   |   | SpawnLaunched |   | agent host                     |
 | monitor     attention feed   |<--| SpawnResult   |   +---------------+----------------+
 | statusline  one line         |<--| turns, usage  |                   | one child per spawn
 +------------------------------+   +-------+-------+                   v
                                            |             claude -p, stream-json both ways
                                            v             cwd = the spawn's worktree
                                   dash / Mission Control session id minted by rigger
```

The two seams never talk to each other. Both read and write the log; the supervisor
follows it, so an operator's `hold` is an event the supervisor obeys, and the monitor's
feed is a fold of the same events.

---

## 4. The agent host

### 4.1 Launch

One child process per spawn launch. Every parameter carries a fact that is otherwise
inferred.

| Parameter | Value | Replaces |
|---|---|---|
| process cwd | the spawn's worktree | a prompt sentence naming a directory |
| `--session-id` | a UUID rigger mints and records as `SpawnLaunched` | searching harness files |
| `--output-format stream-json --input-format stream-json --verbose` | the typed message stream, both directions | blocking on exit, parsing stdout afterwards |
| `--system-prompt-file` | the persona, written to a file in the spawn's scratch: Linux caps one argument at 131072 bytes, which a full persona can cross | unchanged |
| `--model`, `--fallback-model`, `--effort` | the attempt's model, the fallback models joined by commas and the effort: the persona's own with any choice for the agent laid over them, each omitted when empty; the launch's `SpawnLaunched` records all three and who chose them | a self-reported model |
| `--tools`, `--allowed-tools` | the spawn's tool list; `--allowed-tools` also holds an `Edit` path rule for the spawn's own scratch, and one for where that path leads when it runs through a link | a write in the scratch that waits on a prompt, for an agent without `Write` |
| `--permission-mode` with `--permission-prompts none` | whatever would prompt is denied and reported in the stream | a silent wait on a prompt nobody sees |
| `--mcp-config` with `--strict-mcp-config` | one server, `rigger mcp --spawn <id>` | shell-outs that must carry `--spawn` |
| `--settings` | the per-spawn hooks of 4.4 | nothing |
| `--json-schema` | verdict personas only (4.5) | prose verdict parsing |
| environment | build-cache variables, `CARGO_TARGET_DIR`, the scratch path; the credential is inherited | export instructions in the prompt |

The task and any later operator note travel as user messages on the input stream.

### 4.2 The stream is the record

```
 claude -p  ==stream==>  host reader (one thread per spawn)  ==>  log + progress store
```

| Stream message | The host |
|---|---|
| `system/init` | records the resolved model, tools and MCP status; a `rigger` server whose status is not `connected` stops the session and fails the launch as a fault of class `unknown` |
| any line | touches the spawn's liveness marker - the host proves life, the agent is never asked to |
| `assistant`, `user` | appends transcript turns and running usage |
| `system/api_retry` | records a waiting line (category, attempt, delay) and an `ApiRetry` progress record (spawn, delay, category); hands the category to the hold controller (5) |
| `system/model_fallback` | records the launch's first fall as a progress line (the model it fell from, the one it fell to, the trigger); the last `fallback_model` before the launch's `result` line is the `model_fell` of the `SpawnResult` it records, a stopped launch's liveness fault carrying none, and each one is the model a hold sighted after it names |
| `system/permission_denied` | records a progress line; the denial count is the `result` message's own `permission_denials` list, which also carries hook-blocked calls that emit no event |
| `result` | records `SpawnResult`: output or `structured_output`, usage, cost, turns, session id |
| exit without `result` | ends the launch as `interrupted` or `fault` by the last category seen (5.1), `unknown` when none; on a run held at its end, `interrupted` whatever the class, a FAULT class and `unknown` included |

The raw stream is written beside the spawn's scratch and deleted once its turns are
recorded. No agent self-reports a result, a model or a heartbeat. The host also touches the
marker once at launch, before it writes the spawn's scratch, so a spawn is live from its launch
and not only from its first line.

### 4.3 The spawn's MCP server

`rigger mcp --spawn <id>` serves `emit`, `peers`, `ground`, `graph`, `progress` and
`scratch` over stdio. It is bound to one spawn when it starts, so every record it writes
is attributed by construction. It has no result tool: the session's final message is the
result.

### 4.4 Hooks

Per-spawn, through `--settings`, each an exec-form hook: `command` is the rigger binary's path
and `args` the words after it, so Claude Code spawns rigger with that argument vector and no
shell on every OS, and a path, spawn id or branch reaches it as written whatever it holds.
The session hooks the spawn carries beside them, `SessionStart` running `rigger prime` and the
`PreToolUse` lookup guard running `rigger grep-guard`, are exec-form too, with `command` the
`rigger` on `PATH`: the same entries `rigger setup` writes into the checkout's
`.claude/settings.json`, which it rewrites where an older setup left either as one shell-form
command line, so the host, which runs a handler defined in more than one settings file once,
runs each once.

- `PreToolUse` on `Edit|MultiEdit|Write|NotebookEdit` runs `rigger guard-write --root <dir>...`,
  rooted at the spawn's `dir` (the session's cwd when `dir` is empty) and its scratch
  container. A target outside every root is denied with a reason naming the first root.
- `PreToolUse` on every tool runs `rigger hook tell` with a 60-second timeout: it gives the
  session what the operator recorded about the run's spec since it began, each once: an answer to
  a question about it, and a decision that governs it, one recorded before then being in the prompt the
  session began with. With them comes each message sent since it
  began about a file the criteria of the agent's piece name, whoever sent it and from whichever run,
  but for its own, and each decision recorded since about such a file by an agent, of its run or of any
  other, that does not work on its piece. Where a session began is the run log's
  revision its launch was told the questions and those decisions up to, or in a run of no spec that of the newest
  decision then, which the launch's open `SpawnLaunched` records. What was told is itself a `DecisionMade` of the spawn, `told-<session>-<position>`,
  naming the session and each record, appended before the words are handed over; the hook waits on
  no graph, which takes the entry in with the next record of the run that is folded. The words are
  added beside the call (`additionalContext`), and no call is refused to give them. Claude Code shows
  10,000 UTF-16 units of such a text whole (`hooks::ADDED_CONTEXT_CAP`), so that is the page the hook asks
  for: the oldest unread records that fit in it whole, behind a count of those that stay unread, which the
  next calls bring. A record longer than a page waits, with those behind it, for `rigger say --read`, and
  each call says so. Only what was handed over is entered as told. A call with nothing to tell, a subagent's call and
  any error leave the call as it was. `rigger setup` installs the same hook in the checkout's
  `.claude/settings.json`: in the operator's own session, which names no spawn, it gives what the
  orchestrators of the project's other clones and agents of its runs sent it with `rigger say`, the
  owner's word they passed on whole and as his own, and what rigger itself says where its run meets another's in a file, each
  message once to each session, by the id the hook's payload names it by, and enters what it gave on
  the project's record as that session's receipt. It waits at most two seconds for the project's record to open; past that
  the call goes ahead and the messages stay due.
- `StopFailure`, one entry per error category, runs `rigger hook stop-failure --spawn <id>
  --class <category>`: the category that ended a turn is recorded even when the stream's
  last line is lost.
- `Stop`, for a spawn whose tree the conductor commits once its session ends (an implementer
  that is not a producer, a speculation candidate, the test author, the conflict resolver),
  runs `rigger hook stop --spawn <id> --dir <dir> --branch <branch>` with a 60-second timeout.
  It asks, read-only and through the conductor's own checks, whether that commit and the next
  merge into the tree would be refused: HEAD off the unit's branch, conflict-marker text the
  commit would carry, or a merge, cherry-pick, revert or rebase left unfinished. When one
  would, it blocks the stop (`{"decision": "block", "reason": ...}`) with the refusal and
  `git status` in git's words, so the session that left the tree so fixes it before it ends.
  A producer's implementer, whose tree the conductor lands only the commits of, runs
  `rigger hook stop --spawn <id> --dir <dir> --own-commits <output>` instead, `<output>` the
  specs location the project declares (`specs/` when it declares none): it is held while its
  tree holds work in the stage's output outside a commit, which would otherwise never land. It
  asks the plan landing's own scope check, so it holds only on work that landing would carry;
  work outside the output never lands whatever the session does, so it holds nothing up alone.
  Beside held work, the reason names that other work too: it never lands, a commit touching
  it would be refused as out of scope, so it stays out of the commit and may be taken out of
  the tree. It holds a launch at most three times, counted from its own progress lines; past
  that, and on any error, it allows the stop and records why, and the conductor's own handling
  meets the tree: a checkpoint's refusal fails the unit's attempt, and a producer's work in its
  output outside a commit fails the stage's attempt, whose retry finds that work in the same
  tree. Reviewers get no `Stop` hook: the conductor takes nothing from their tree.

### 4.5 Verdicts are data

Lenses, the adversary, the adjudicator and the plan critic launch with a JSON schema
(`verdict`, `cause`, `findings[]`). The conductor reads `structured_output`; the prose is
for people.

### 4.6 Stop

A host-initiated stop (wall clock, operator) closes the session's input stream, waits a
grace period, then ends the session's process tree through the handle the driver holds
(`crates/rigger-os/src/child_tree.rs`): the child it spawned and the containment it
created for that child. Never a pid read from elsewhere, a group or a shell-out.

An ordinary end, once the session's main has exited, ends the same tree through the same
handle, so on Linux and Windows nothing a session starts outlives it. The end first waits, for
at most its bound, while a process in the tree is one of rigger's own writers for the spawn: its
`StopFailure` hook or the MCP server bound to it, each known by the arguments the OS reports it
running with, each one whole, as the arguments its command is built with, so a writer still
writing the spawn's record finishes before the end. No other process is waited for. A watched tree (macOS, or
a launch whose containment degraded to a watch) signals nothing once its main has exited: what
the main left running is reported, never signalled. Each end, a stop's too, names in a progress
line every process besides the main that it was sent to, each running just before its signal;
who starts a daemon other sessions share, and when, is the handbook's rule
(`docs/handbook/using-rigger.md`).

---

## 5. The hold

### 5.1 Classes and dispositions

The classes are Claude Code's own error categories; rigger adds four causes it observes
itself.

| Category | Disposition | Released when |
|---|---|---|
| `authentication_failed`, `oauth_org_not_allowed`, `cloud_credential_error` | HOLD on first sight | `claude auth status` reports logged in, then a canary turn succeeds |
| `billing_error`, `account_on_hold`, `verification_required` | HOLD on first sight | a canary turn succeeds |
| `model_not_found` | HOLD on first sight, naming the model, for the orchestrator, the agent's configured model being its to fix; for a person when it holds again after a release, or lands on a hold that needs a person | a canary turn on that model succeeds |
| `rate_limit`, `overloaded`, `server_error` | WAIT while Claude Code retries; HOLD when a session dies of it | a canary turn succeeds; a known reset time is honored |
| `invalid_request` | REJECTED on first sight: the API refused the request as the conductor built it, the conductor's fault, so the run holds `conductor-fault` as a conductor fault does, its detail naming the spawn and its unit, then its prompt's size, and the spawn parks with nothing recorded and no attempt charged | `rigger release` |
| `max_output_tokens`, `unknown` | FAULT: the error takes its spawn site's existing error path unchanged, so at the implementer it reruns uncharged under the infra limit and a spawn past that limit halts the run naming its class, which holds `conductor-fault` | - |
| three consecutive FAULTs across the run, a REJECTED close counting toward none | HOLD `api-unstable` | a canary turn succeeds |
| a conductor fault: any error but a park that ends the run's drive, a halt, a REJECTED spawn and a step git refused over a unit's work included | HOLD `conductor-fault` for the orchestrator, the session that launched the run and watches it, the fault its detail; for a person when the same fault holds again after a release, or lands on a hold that needs a person | `rigger release`, by the orchestrator once it fixed the cause, else by a person |
| a unit's checkpoint commit or the merge of the run branch into its worktree refused after its session ended | the attempt that step ended charged to the unit (`UnitFailed`, cause `git-refused`, the refusal its evidence) and its worktree kept; HOLD `conductor-fault` for the orchestrator, the fault naming the unit's attempt and the action saying the release retries the unit; each attempt's refusal is its own fault, so the unit's retry bound, not a recurrence, decides when the unit escalates; a unit a question holds waits for it with no HOLD for the refusal, its work kept aside | `rigger release`, which launches the unit's next attempt, the refusal in its prompt |
| nothing is left that the run can do and an open question holds a unit, a unit paused for manual review beside it included | HOLD `waiting-for-answers` for the orchestrator, naming each open question with the units it holds and each unit handed back for another reason; no fault, so held again after a release it is the orchestrator's still; a hold only a release ends keeps its own cause, and none is added | an answer that leaves a unit no open question, which relaunches the run as a release does; `rigger release`; the run itself, once it is going and either sets an answered unit going or finds none of those questions open |
| host suspended, supervisor absent | an implicit hold interval (5.3) | the supervisor is alive |
| operator | `rigger hold --reason <text>` | `rigger release` |

### 5.2 State machine

```
             first hold-class category | session death by a wait-class | 3 FAULTs | rigger hold
                                              | a conductor fault, a REJECTED spawn included
                                              | nothing left but units that wait for an answer
  RUNNING ----------------------------------------------------------------------------> HELD
     ^                RunHeld {cause, detail, action, needs_person, by, model}           |
     |                                                                                   |
     +-- RunReleased {by: host | probe | operator | conductor, held_for_s} <-- probe ----+

  HELD:  no launch is requested
         live sessions are left alone: each finishes, or ends by itself
         a launch that ends with an API-side category is `interrupted`: no result, no charge
         gates and merges already running continue - they need no API

  a conductor-fault or model_not_found hold, by whom it is held:
    fault F, the run released no hold of F         -> for the orchestrator  (needs_person false)
    rigger release, then F again                   -> for a person         (needs_person true)
    releases of F and then of G, then F again      -> for a person
    F on an open hold that needs a person          -> for a person
    the same fault: the same cause and the same first line of the detail, byte for byte;
                    for model_not_found, the same cause
```

`RunHeld` and `RunReleased` are run-stream events; held is the fold "a `RunHeld` with no
later `RunReleased`". `SpawnLaunched` (4.1), `SupervisorBeat` and
`ApiRetry {spawn, delay_ms, category}` are progress-store records.

### 5.3 Liveness counts supervised, unheld seconds

The supervisor writes a beat every 30 s. A spawn's silent time is the wall time since its
last stream line, minus every overlap with a hold interval, an announced retry delay, or a
gap between beats longer than 90 s (suspend, crash, reboot).

```
  wall      17:57 ---- 18:00 ============================== 11:12 ---- 11:15
  state     running    HELD authentication_failed           released
  counted   |-- 3 m --|               0                     |-- 3 m --|     6 m silent, not 17 h
```

### 5.4 Release and resume

Probe ladder, under the run's own credential and settings: `claude auth status --json`
(`loggedIn`), then a one-turn headless canary on the cheapest configured model. Backoff
starts at 60 s and doubles to 15 min. On release every `interrupted` launch continues its
own session - `claude -p --resume <session-id>` in the same cwd, with one user message
stating the cause and duration of the hold, then the questions already asked about the run's
spec and the answers that stand - so the agent keeps its context. A session
that cannot resume gets a fresh launch of the same spawn on its full prompt, which holds the
operator's decisions on that spec too. Neither charges an attempt.

### 5.5 What a person sees

- `rigger status`, first line: `HELD 17h02m - authentication_failed - log in to Claude
  Code (/login); the run resumes by itself`.
- needs-you ranks `held` first when the hold needs a person (credential, billing,
  account, operator, a conductor fault or a missing model that held again after a
  release); the
  statusline health word is `held`; the dash health strip shows it.
- `rigger watch` prints a line for every open hold no probe ends: `hold for the
  orchestrator`, a conductor fault or a missing model the launching session fixes at its
  root and releases, or a run left waiting for answers, which an answer brings back,
  or `hold for a person`.
- Attention gains two crossings, `held` and `released`; the plugin monitor delivers each
  to the operator's session within seconds.
- `rigger validate` reports the auth method and never warns of a login: the long-lived
  token is supported, never required, and never nagged about.
  `RIGGER_CLAUDE_CODE_OAUTH_TOKEN` in rigger's environment becomes `CLAUDE_CODE_OAUTH_TOKEN` on
  every `claude` launch only, leaving the operator's own sessions on their login.

---

## 6. The operator seam

`rigger setup` installs one plugin, `rigger`, from a marketplace directory it materializes
from the binary (`claude plugin marketplace add`, `claude plugin install --scope project`).

| Component | Content | Purpose |
|---|---|---|
| skills | the shipped skills, plus `run` | `/rigger:run <spec>` starts a detached supervisor and returns |
| MCP server | `rigger mcp`: `status`, `hold`, `release`, `resume_unit`, `peers`, `ground`, `graph` | the session steers through typed tools |
| monitor | `rigger attention --follow` | one stdout line per attention crossing - held, released, escalated, stalled, completed - delivered to the session as a notification; replaces polling |
| hooks | `SessionStart` runs `rigger prime`; `PreToolUse` runs the lookup guard | unchanged behavior, one install unit |
| bin | `rigger` | the bare command in the session's shell tool |

The status line stays a settings entry (`rigger status --line`); a plugin cannot carry one.

`rigger run --detach` starts the supervisor in its own session under a per-project
single-instance lock, logging under the scratch root; `rigger run --attach` follows it. A
step runs in-process for as long as it needs.

---

## 7. Worked example - the login expires during a review round

```
 18:00:00  adversary session: api_retry 401 authentication_failed, attempt 1
 18:00:01  RunHeld {cause: authentication_failed, action: "log in to Claude Code", by: host}
           status: HELD; monitor line reaches the operator session; no launch is requested
 18:03     the adversary session exhausts its retries and exits: launch ended `interrupted`
 18:00 ->  probe every 60 s, doubling to 15 min: auth status says logged out
 11:12     the operator logs in
 11:13     probe: logged in; canary turn succeeds; RunReleased {by: probe, held_for_s: 61980}
 11:13     the adversary launch resumes its session with "held 17h13m for authentication_failed"
 11:31     result recorded; the adjudicator launches
```

Zero liveness faults, zero attempts charged, zero commands typed beyond the login.

---

## 8. Delivery

| Spec | Scope |
|---|---|
| 104 | the agent host: launch, stream, spawn MCP server, write guard, typed failure class, stop |
| 105 | the hold: dispositions, `RunHeld`/`RunReleased`, supervised-unheld liveness, probes, resume by session, status and attention |
| 106 | the operator plugin, the detached supervisor, structured verdicts; the workflow script and the Node shim retire |

Spec 99's driver transcript source is the host's stream. The write-guard item planned for
spec 103 moves to 104.

## 9. Acceptance (measured)

- A credential expiry mid-run: 0 liveness faults, 0 attempts charged, status reads HELD
  within 5 s, work continues within 2 min of the login with no other command.
- 0 writes outside a spawn's worktree; a denied write names the right root.
- Every `SpawnResult` carries session id, usage and turns; 0 self-reported results.
- A step of any duration runs without a hand-detach.
- The operator's session learns of a hold within 5 s, without polling.
