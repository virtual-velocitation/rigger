//! THE SOURCE SWEEP (spec 121, criterion 18): every production string literal of 40 or more
//! characters with a space in a prompt-bearing file is registry text or an allow-listed operator
//! message or tool output, and every such literal of a crate's `prompt_surface` module is carried
//! by a registry group.
//!
//! The sweep reads every `.rs` file under `crates/` and `src/` the shared production-boundary
//! reader keeps, each through its cut, and sweeps the prompt-bearing ones. A file is
//! prompt-bearing by its tokens when a line of that production text whose first non-blank
//! characters are not `//` spells `SpawnOpts`, `SpawnHost` or `prompt_surface`, so a new file
//! touching the spawn surface or the registry is swept with no edit here. A file split from a file
//! that is prompt-bearing by its tokens is prompt-bearing too: a child module file
//! `<dir>/<stem>/<name>.rs` is when `<dir>/<stem>.rs` is prompt-bearing by its tokens, so text
//! moved into it keeps its sweep; a child spelled `<dir>/<stem>/<name>/mod.rs` is not, and a crate
//! root's or a `mod.rs`'s own files never take that path form. A literal (escaped, raw or byte,
//! line continuations joined) qualifies by shape alone, and it is registered when the text of a
//! group `rigger::prompt_surface::all_groups()` returns contains it. Every other qualifying literal
//! outside a `prompt_surface` module is in [`ALLOW_LIST`], one prefix entry per literal; a
//! qualifying module literal no group carries fails whatever the list holds.
//!
//! The suite also holds THE CHECK OF THE COMMITTED DOCUMENTS (spec 233): each document `rigger
//! docs` renders is committed as the binary built from this tree renders it. It is here because
//! the test gate runs this suite for every change to production code, templates included, and to
//! a document.

use crate::common::cli::{rendered_outputs, run_rigger_ok, temp_project};
use crate::common::fixtures::{production_files, read_text};
use crate::common::repo::{repo_root, rs_files_under};
use crate::source_audit::{is_comment_line, tokenize, RawKind};
use std::collections::BTreeMap;

/// Who reads an allow-listed literal, and so why it is no prompt text.
#[derive(Clone, Copy, Debug)]
enum Category {
    /// An error, a status line, a help text, a log line the operator reads, or a command line
    /// the host runs.
    OperatorMessage,
    /// A tool result or error, or the summary of a recorded decision or lesson, that an agent
    /// reads back as data, never as instruction.
    ToolOutput,
}

use Category::{OperatorMessage, ToolOutput};

/// One file's allow-listed literals of one category: `(file, category, prefixes)`, a prefix of
/// each literal, listed once per literal.
type Allowed = (&'static str, Category, &'static [&'static str]);

/// The qualifying literals of the prompt-bearing files that no registry group carries, keyed by
/// file: each is text no agent reads as instruction.
const ALLOW_LIST: &[Allowed] = &[
    (
        "crates/rigger-conductor/src/canary_store.rs",
        OperatorMessage,
        &[
            "canary item {:?}: expected_verdict must be \"{VERDICT_APPROVE",
            "canary: the review panel names no adjudicator - the canary m",
            "canary: panel {role} references unknown agent {agent_id:?}",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor.rs",
        OperatorMessage,
        &[
            "settled: a completed gate battery acted on {} verdict row(s)",
            "recovered a halted spawn's tree as commit {}",
            "{trees} kept as {}, off the unit's branch",
            "all {width} speculation candidates crashed or lost to infras",
            "rigger: kept the worktree at {} (branch {}): {}",
            "{DEGENERATE_MARKER}stage {stage:?} {tier} {agent:?} returned",
            "Recover by re-driving the reviewer and recording a SUBSTANTI",
            "{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?}: the revie",
            "Its spawn was {id:?}: recover by recording the reviewer's ve",
            "a critique gate is detected only when a producer exists",
            "rigger: the gate request channel failed: {e}",
            "commit it onto {branch} as it is in the main checkout, ",
            "amend the spec and relaunch: plan-critique found a spec defe",
            "{reason}; to continue, amend the spec or the workflow until ",
            "a running stage always reports before the wave ends",
            "stage {name:?} failed in its wave: {msg}",
            "rigger: could not look for the live runs whose pieces name a",
            "{role} {agent_id:?} would run in the main repo checkout (emp",
            "{role} {agent_id:?} would run directly in the main repo chec",
            "stage {:?} references unknown {role} {agent_id:?}",
            "spawn {}: session {} to resume is gone; it ran as a fresh se",
            "a plan-stage commit touched paths outside {output}: {}",
            "the plan amendment conflicts with a concurrent {output} chan",
            "rigger: branch-gc: removing branch {branch:?} - {}",
            "rigger: branch-gc: kept branch {branch:?} - {evidence}",
            "rigger: branch-gc: removed {name:?} - HEAD's history holds i",
            "rigger: branch-gc: held refs not read: {}",
            "integrate {}: the run branch moved under every one of {passe",
            "integrate conflict unresolved after {CONFLICT_RESOLVE_BOUND}",
            "rigger: the run branch keeps {commit}, unit {unit:?}'s merge",
            "plan-stage commit landing intent for {unit}: {} commit(s) qu",
            "plan-stage commit landing confirmed for {unit}: {}/{} intend",
            "rigger: regenerate conflicting artifacts for {unit}",
            "the code store was not advanced to the landed merge ({e}); t",
            "landing {unit:?} was refused: local content at {} would be o",
            "conductor invariant violated: fan-out unit '{name}' has an e",
            "conductor invariant violated: fan-out unit '{name}' (an unma",
            "{}: the session ended without handing over ({}); its last li",
            "rigger: the run landed a definition change; re-pinned run {}",
            "rigger run: the run stopped, and its hold could not be recor",
            "refusing to move the run branch: the checkout at {repo} hold",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor.rs",
        ToolOutput,
        &[
            "flaky: gate {:?} failed then passed on rerun {}/{}; first fa",
            "gate: no gate {gate_id:?} is declared in the workflow; the d",
            "gate: {dir} has uncommitted changes; commit them, then run `",
            "{WORKTREE_CHANGED}, so its result addresses no commit; chang",
            "the gate's changed paths could not be read ({e}), so its res",
            "on tracked changes that are unreadable ({e})",
            "the gate began {why}, so its result addresses no commit and ",
            "unit {:?} escalated: all {width} speculation candidates fail",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/attempts.rs",
        ToolOutput,
        &[
            "unit {:?} escalated after {attempts} attempts; {why}",
            "unit {:?} attempt {} was refused: {refusal}",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/faults.rs",
        OperatorMessage,
        &[
            "{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?} returned N",
            "{PLAN_LANDING_MARKER}unit {unit:?}: landing its plan-stage c",
            "{INFRA_MARKER}infra: unit {unit:?} failed on infrastructure ",
            "{INFRA_MARKER}infra: unit {unit:?}'s author session ended wi",
            "It ended so {misses} {times}. Each infra-retry mark records ",
            "an append of this run's keyed events on {STREAM:?} recorded ",
            "{lost} of the {handed} it was handed were not recorded",
            "{LAND_REFUSED_MARKER}unit {unit:?}: landing refused for loca",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/build_env.rs",
        OperatorMessage,
        &["rigger: the scratch root of {repo} keys on that spelling, as"],
    ),
    (
        "crates/rigger-conductor/src/conductor/gates.rs",
        OperatorMessage,
        &["deferred gate {gid:?} failed at the phase boundary: {}"],
    ),
    (
        "crates/rigger-conductor/src/conductor/gates.rs",
        ToolOutput,
        &[
            "re-run: unverified recorded pass at log position {}",
            " (it gated commit {}, and the gate runs on {commit} now)",
            "gate: {} is not the worktree of a unit this run is driving;",
            "skipped: gate {gid:?} inputs {:?} do not intersect the unit'",
            "skipped: gate {gid:?} declares post_merge: false, so it judg",
            "{why_rerun}cache-hit: gate {gid:?} was proven green at log p",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/planning.rs",
        OperatorMessage,
        &[
            "plan-critique re-plan references unknown planner {:?}",
            "the adjudicator did not approve the decomposition",
            "plan-critique {gate:?} stopped the run: its {} reject at att",
            "same-id refine resolves to a criterion its unit does not ser",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/planning.rs",
        ToolOutput,
        &[
            "plan-critique {gate_name:?} escalated after {attempts} attem",
            "unmatched-proposal: proposed unit {} maps to no baseline cri",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/review.rs",
        OperatorMessage,
        &[
            "stage {stage:?} {tier} {agent:?}: the reviewer exited with n",
            "{} (guard_review_round_tree also failed to restore residue:",
            "approve reused from {key}: tree unchanged since {sha}",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/review.rs",
        ToolOutput,
        &[
            "For the operator: review of unit {unit:?} at attempt {attemp",
            "a review round left unit {unit:?}'s worktree as residue afte",
            "review stage {:?} escalated after {attempts} attempts; {why}",
        ],
    ),
    (
        "crates/rigger-conductor/src/conductor/speculation.rs",
        OperatorMessage,
        &[
            "wip({}): tree of speculation lane {lane}, which git refused",
            "wip({}): tree of {lane}, which git refused",
            "rigger: left speculation lane {lane} of {} in its worktree a",
            "speculation winner {attempt} implemented by {}",
            "candidate {attempt} rejected by the adjudicator",
        ],
    ),
    (
        "crates/rigger-conductor/src/held.rs",
        OperatorMessage,
        &[
            "the API refused spawn {} of unit {}\na prompt of {} character",
            "{}; spawn {id} has relaunched {RELAUNCH_BOUND} times with no",
        ],
    ),
    (
        "crates/rigger-dash/src/mcpserver.rs",
        OperatorMessage,
        &[
            "tool_emit_bound/tool_progress/tool_scratch are dispatched on",
            "an emit whose fold is not reported is a fold that can be sil",
        ],
    ),
    (
        "crates/rigger-dash/src/mcpserver.rs",
        ToolOutput,
        &[
            "invalid params: tools/call requires params.name",
            "rigger_emit: refusing to emit on behalf of spawn {named:?}:",
            "rigger_emit: arguments must be a JSON object",
            "rigger_progress: activity must be non-empty",
            "rigger_progress: no progress store is wired on this server",
            "rigger_scratch: no scratch root is wired on this server",
            "rigger_scratch: {bound:?} does not name a usable scratch pat",
            "rigger_ground: no grounder is wired on this server",
            "rigger_graph: no lookup is wired on this server",
            "rigger_graph: pass `lookup` <term>..., `show` <entity> or `a",
            "`owner` is true, or a time of day in a string",
            "`owner` stands beside no other argument: its words are the l",
            "rigger_listen: `stop` ends the `label` named beside it, and ",
            "{tool}: no clone's messages are wired on this server",
            "no context graph is wired on this server",
            "rigger_emit: refusing to emit {typ:?}: only agent context ev",
            "rigger_emit: meta may not name {k:?}: rigger stamps whose ea",
            "rigger_emit: meta value for {k:?} must be a string",
            "(+{} ranked below these left out to keep this reply under bu",
            "rigger_emit: valid_from must be unix-nanos (integer) or an R",
            "rigger_emit: invalid RFC3339 valid_from {s:?}",
            "{}\n[rigger: reply truncated - {} of {} bytes left out to sta",
        ],
    ),
    (
        "crates/rigger-domain/src/agent.rs",
        OperatorMessage,
        &[
            "{PARKED_MARKER} spawn {id:?} parked: nothing serves it in-pr",
            "refresh the cloud provider's credentials",
            "fix the agent's configured model (in a git repository, in th",
            "the orchestrator's fix did not hold: a person decides, then ",
            "a person holds this run: they read the fault, decide, then r",
            "read the fault rigger status prints under this hold, fix its",
            "git refused a unit's own work, the refusal in the fault rigg",
        ],
    ),
    (
        "crates/rigger-domain/src/instructions.rs",
        OperatorMessage,
        &["warning: built-in instruction {} is {by}"],
    ),
    (
        "crates/rigger-domain/src/messages.rs",
        ToolOutput,
        &[
            "{given:?} is no time of day, HH:MM or HH:MM:SS",
            "the host's record of this session holds no line a person typ",
            "more than one line a person typed fits {}, and a time two sh",
            "the line a person typed at {} holds no words",
        ],
    ),
    (
        "crates/rigger-domain/src/questions.rs",
        OperatorMessage,
        &["handed back for {noun} {} (left: {left})"],
    ),
    (
        "crates/rigger-domain/src/review.rs",
        OperatorMessage,
        &[
            "The author closes the meeting on this text of the spec.",
            "a spawn request recorded on the critique stream is unreadabl",
        ],
    ),
    (
        "crates/rigger-domain/src/run/landing.rs",
        ToolOutput,
        &["the whole work of run {run} was found on {base}, at its commi"],
    ),
    (
        "crates/rigger-domain/src/telling.rs",
        ToolOutput,
        &["Told session {session} of {spawn}, at work: {}"],
    ),
    (
        "crates/rigger-domain/src/watch.rs",
        OperatorMessage,
        &[
            "docs/architecture.md, section 5.1.3: The store defends its o",
            "no driver holds the step lock, and a record is left in it; `",
            "relaunched driver: ended before its run did; what it said is",
            "a person decides, then runs rigger release",
            "hold the run with rigger hold --reason <text>, then stop the",
            "read the failed logs with gh run view --log-failed and fix a",
            "reject-recurrence #{streak} (cause: {cause})",
            "{count} recorded results without the run advancing",
            "store quiet an hour, no step or run holds the step lock, eve",
            "{rows} row(s) where position order and revision order disagr",
            "dash on port {port}{} {DASH_SAYS_WRONG}: {words}",
            "dash on port {port}{} did not answer within {window_ms}ms - ",
            "dash on port {port}{} could not be probed: {error} - unknown",
            "marker names dead pid {pid} on port {port}",
            "recorded dash.url port {port} does not answer (no matching m",
        ],
    ),
    (
        "crates/rigger-driver/src/driver/claude_code.rs",
        OperatorMessage,
        &[
            "claude_code driver: {:?}: launch carried no stdout pipe",
            "stream (silent after result, stopping the read)",
            "stream (read error after result, ignored): {e}",
            "stream (read error before system/init): {e}",
            "stream: launched as session {}, system/init named session {n",
            "stream: session {} to resume yielded no system/init, falling",
            "claude_code driver: {:?}: the agent stream ended with no res",
            "claude_code driver: {:?}: its room ended the session with a ",
            "claude_code driver: {:?}: its {} MCP server reported status",
            "stream: a process outside the child's tree still holds the {",
            "launch: session containment unavailable ({reason}); the sess",
            "waiting: {category} (attempt {attempt}, retrying in {delay_m",
            "spawn {spawn_id:?} stopped: its agent stream stayed silent f",
            "claude_code driver: {:?}: read agent stream: {e}",
            "claude_code driver: resolve the write root {}: {e}",
            "{} no outcome line followed the session's last stop check be",
            "stream: whether the session's last stop check went unanswere",
        ],
    ),
    (
        "crates/rigger-driver/src/driver/cli.rs",
        OperatorMessage,
        &["cli driver: agent {:?} exited unsuccessfully ({})"],
    ),
    (
        "crates/rigger-driver/src/driver/mod.rs",
        OperatorMessage,
        &[
            "driver: compose the spawn's allowed tools: {e}",
            "driver: write the spawn's system prompt under {}: {e}",
        ],
    ),
    (
        "src/cli/critique.rs",
        OperatorMessage,
        &[
            "critique: expected a spec path: rigger critique <spec> [--ev",
            "{}no request is on record, so its Goal is untested; one is a",
            "{}the wait for its author ended with no word of the author's",
            "closed by its author, while these seats still owed a turn: {",
            "answer them by a decision that governs the spec, recorded on",
            "its text was closed before these seats had spoken on it, so ",
            "or close the meeting on this text: rigger emit DecisionMade ",
            "a close counts only once every seat has had a turn on this t",
            "--eventstore or --conn chose the record read here: give {COM",
            "it is outside the repository {} - move the spec into it",
            "{COMMAND}: refusing to critique {spec}: another call holds i",
            "{COMMAND}: {seat:?}, a seat the workflow names, has no defin",
            "{}the author's decision comes with this text, which every se",
            "{}the spec's file was saved after the author's decision, so ",
            "{}the text the file holds now is not taken, and the meeting ",
            "{head}the file holds this text now, and no seat has spoken o",
            "{head}asking {seat} at attempt {attempt}",
            "{head}{seat}'s session has ended, so a new one is handed the",
            "{head}{seat}'s session had ended before it was asked",
            "{head}no turn of {seat} was recorded - {why}",
            "{head}the room is quiet, and these last words wait for the a",
            "answer by a decision that governs the spec, recorded at a te",
        ],
    ),
    (
        "src/cli/graph.rs",
        OperatorMessage,
        &[
            "graph {verb}: {} over {members} node(s) at resolution {}",
            "graph {verb}: unknown argument {other:?}",
        ],
    ),
    (
        "src/cli/graph.rs",
        ToolOutput,
        &[
            "{verb}: --tests expects exclude, include or only",
            "graph: --lookup <term>..., --around <id> or --show <entity>",
            "subgraph around {around:?} (depth {depth}):",
            "  {} governing decision(s)/finding(s) (newest {shown} shown)",
            "  (+{rest} more decision(s)/finding(s) not shown - {})",
            "the context graph could not be opened: {e}",
            "{verb} {term:?}: no such entity in the graph (has it been bu",
            "{verb} {term:?}: {} candidates - the name is ambiguous, re-r",
            "  (body clamped to {SHOW_MAX_BODY_LINES} lines; {omitted} mo",
            "no production definition {} of kind {kind} at line {line} of",
            "source unavailable at {file}:{start}; the recorded location",
            "source unavailable at {file}:{start}: {why}",
            "source unavailable at {file}:{start}; the recorded location",
            "source unavailable at {file}:{start}; the recorded location",
            "ground: expected a query: rigger ground \"<query>\" [<k>]",
            "ground: <k> must be a non-negative integer, got {s:?}",
            "ground: expected at most a query and k, got {} arguments",
            "no entity matches strongly for {query:?}",
            "emit: --spawn expects a spawn id: rigger emit --spawn <id> <",
            "emit: expected a type: rigger emit [--spawn <id>] <type> '<j",
            "emit: expected a JSON object: rigger emit [--spawn <id>] <ty",
            "emit: expected a type and a single JSON object, got {} argum",
            "emit: <json-object> is not valid JSON: {e}",
            "emit: <json-object> must be a JSON object, got {}",
        ],
    ),
    (
        "src/cli/guard.rs",
        OperatorMessage,
        &[
            "hook: unknown subcommand {other:?}: rigger hook stop-failure",
            "hook: expected a subcommand: rigger hook stop-failure --spaw",
            "hook stop-failure: --spawn expects a value",
            "hook stop-failure: --class expects a value",
            "hook stop-failure: unknown argument {other:?}: rigger hook s",
            "hook stop-failure: --spawn must be non-empty",
            "hook stop-failure: unrecognized --class {class:?}; known cat",
            "stop-failure recorded for {spawn_id} (class {class}, positio",
            "rigger hook stop: {e}; the stop is allowed",
            "rigger hook tell: {e}; the call goes ahead",
            "--spawn and --dir are required, with exactly one of --branch",
            "no work in {output} is left outside a commit",
            "{} with the refusal standing after {bound} holds: {first}",
            "{} {} {asked}{continuing}; an outcome line follows, or the h",
        ],
    ),
    (
        "src/cli/mod.rs",
        OperatorMessage,
        &[
            "{verb}: --eventstore expects sqlite|kurrentdb, got {other:?}",
            "{verb}: unexpected second positional argument {arg:?}",
            "the episode archive {} could not be read: {e}; {ARCHIVE_ASID",
            "move it aside with its -wal and -shm to read the log alone",
            "the episode archive {} could not be checked against this log",
            "the episode archive {} is not this log's: it holds a row thi",
            "run: --adopt names the run to adopt, --fresh begins a new on",
            "run: {AT_LOGIN_FLAG} expects a project root",
            "run: {AT_LOGIN_FLAG} <root> is what a login entry runs, and ",
            "note: {} - until then the context graph answers as it stands",
            "note: graph.db passed over {} event(s) {by_cause}; {PASSED_O",
            "a rebuild under a later fold rule retries them",
            "warning: {} is readable by other users (mode {:o}); it holds",
            "which is not a whole path: name it from the root of its disk",
            "whose directory {} is not there: make it, or mount the disk ",
            "whose file is not {EVENT_LOG}: a record's archive, {}, lies ",
            "{}, which the clones of a project share by its {RIGGER_DIR}/",
            "the project config's store.backend is {other:?}; only \"sqlit",
            "the server event store is selected but no connection string",
            "rigger: instance registry refresh skipped ({e}); discovery i",
            "ambiguous project identity: the event store holds history un",
            "migrated project history to the durable identity: renamed {n",
            "rigger: migrated project identity - renamed {n} stream(s) fr",
            "{command}: refusing to run in {top}: git records no main che",
            "{command}: refusing to run from inside a linked worktree ({l",
            "no rigger store found: neither {} nor any parent directory h",
            "no rigger store found: {}, and no run has written it yet: `r",
            "no rigger store at {}, the one store {} resolves to: run `ri",
            "the working directory cannot be read: {why}",
            "store: warning: bypassing a nearer shadow store at {} in fav",
            "result: note: no spawn request is recorded for {id:?}; recor",
            "result: note: {id:?} already has a recorded result at positi",
            "spawn {id} already ended (result at position {})",
            "result: {refusal}; pass --supersede to replace it",
            "{STEP_BUSY_TOKEN} in this repo (lock {}). Refusing to run co",
            "rigger run: scratch sweep skipped (liveness unreadable): {e}",
            "rigger run: orphan sweep: kept branch {branch} - {why}",
            "git has the item {item} checked out there",
            "run {run} recorded the item {base} as its base, and a base n",
            "the base {base} run {run} recorded does not resolve",
            "it holds commits made after the landing of run {run} was rec",
            "no commit of the base {base} made after its tip is the item",
            "the base {base} holds work the item took back",
            "git cannot tell whether the base {base} holds work the item ",
            "run {run}'s unit lifecycle could not be read: {e}",
            "the run log's unit starts could not be read: {e}",
            "no unit start in the run log records it, so whose it is cann",
            "the run log does not say which run started it",
            "whether its item {item} exists could not be read: {e}",
            "whether its item {item} holds its tip {tip} could not be rea",
            "rigger run: orphan sweep: deleted branch {branch} of {which}",
            ": its item {item} lacks its tip and its last run reads lande",
            ": its item {item} is gone and its last run reads done{restor",
            "its item {item} is this run's and lacks its tip {tip}",
            "the last run of its item {item} could not be read: {e}",
            "its item {item} {lacks}, and {why}; `git branch -D {branch}`",
            "; its tip was {tip}: `git branch <name> {tip}` restores it u",
            "{command}: the shared run branch {RUN_BRANCH:?} still exists",
            "{cmd}: no reachable base for the run branch {run_branch:?}:",
            "{cmd}: the spec names {n} path(s) - e.g. {first:?} - but NON",
            "{cmd}: {n} spec-referenced path(s) are absent from the base",
            "the copy of {path} in {from} at {commit}, which the item {it",
            "the copy of {path} committed on the item {item} at {commit}",
            "commit the text you want onto {item}, whose tree path is {tr",
            "commit the text you want at the main checkout",
            "put the text you want in {from}, or start with `--base` and ",
            "{copy} is not the text this start was given, the main checko",
            "{cmd}: could not read whether the main checkout holds an unc",
            "bring the change onto {item} or undo it at the main checkout",
            "commit the change at the main checkout or undo it there",
            "start from a commit that carries the change or undo it at th",
            "{cmd}: the main checkout's uncommitted definition edit of {p",
            "# Rigger: no runs recorded yet (run `rigger run` to start a",
            "# Rigger: this clone has started no run yet (run `rigger run",
            "{:.1}% of grounded units stay co-schedulable (wave-paralleli",
            "partition not declared: no stage asks for by-blast-radius, s",
            "; {} of {} grounded units name no code the project holds yet",
            "  first-pass yield   {:.1}% ({}/{} units clean on the first",
            "  escalation rate    {:.1}% ({}/{} units escalated to a huma",
            "  review             {} approved / {} rejected",
            "  gates              (no gate runs recorded)",
            "    {gate:<16} {} pass / {} fail / {} total",
            "  spawn timing       (no recorded spawns)",
            "  spawn timing per agent (mean / count / total):",
            "    {role:<20} {} avg / {} spawns / {} total",
            "    ({} unpaired spawn request(s) excluded above - no record",
            "no adjudicator verdict recorded on this run's driver - the u",
            "a verdict WAS recorded, but {} upheld finding(s) carry no at",
            "    (unfed upheld numerator: the folds below - survival, adv",
            "    flip-flop rate     {:.1}% ({}/{} rejects reversed on the",
            "    lens overlap       {:.1}% ({}/{} flagged files hit by 2+",
            "    adversary precision {:.1}% ({}/{} adversary-only finding",
            "    finding survival   (no review findings recorded)",
            "    finding survival per actor (upheld/raised):",
            "    (cause folded for {}/{} review rejects; the other {} car",
            "    tier cost          (no review spawns recorded)",
            "    cost per upheld finding per tier (spawns/upheld):",
            "      {tier:<12} {} spawns / {} upheld ({ratio})",
            "  resolved model by tier (never a configured alias):",
            "  items scored       {} ({} planted, {} defect class(es) cat",
            "  catch rate by tier (planted defects each tier caught):",
            "    {tier:<16} n/a ({} correctly-rejected item(s) with no me",
            "  control items      {}/{} approved ({} false positive(s): k",
            "  adjudicator        {}/{} correct ({:.1}%)",
            "  verdict stability  {}/{} stable ({:.1}%) under finding-ord",
            "  findings raised by tier (volume, informational):",
            "rigger replay: needs a git repo - the candidate config is re",
            "rigger replay: no runs recorded yet for this project (no {db",
            "rigger replay: no run {run_id:?} in this project's stream (u",
            "rigger replay: the candidate re-drive did not complete ({e})",
            "rigger replay: --against needs a git rev",
            "rigger replay: unexpected argument {extra:?}",
            "rigger replay: expected a run id (or `latest`) and `--agains",
            "rigger replay: missing --against <rev> (the candidate config",
            "rigger replay: could not check out --against {rev:?}: {}",
            "rigger replay: candidate config at {rev:?} is invalid: {e}",
            "rigger replay: candidate helpers at {rev:?}: {e}",
            "rigger replay: candidate definition hash at {rev:?}: {e}",
            "replay stats diff (baseline run {run_id} vs candidate config",
            "FAIL\ngate {}: not covered by the replayed trajectory (a gate",
            "watch: --interval expects an integer number of seconds, got",
            "watch: unknown argument {other:?} (usage: rigger watch [--in",
            "warning: residue found under the scratch root (surfaced only",
            "\n  worktree with no live unit: {name} ({})",
            "reclaimed automatically by the next `rigger run`, or remove",
            "reaped by the code store within its cap, or cleared by `rigg",
            "`rigger reset --build-cache` reclaims it now (the next `rigg",
            "`rigger reset --build-cache` reclaims it now (recording `rig",
            "no run or spawn owns this, so nothing reclaims it automatica",
            "warning: {} is {dead_pct}% dead ({} of {} reclaimable) - {hi",
            "--build-cache: reclaimed {} ({} byte(s)) from {} ({} dead en",
            "--build-cache: left {} dead entr{} of {} in place - a live p",
            "{}: specs_location {declared:?} names no directory inside th",
            "# >>> BEGIN rigger docs pre-commit (managed - do not edit) >",
            "# <<< END rigger docs pre-commit (managed) <<<",
            "next: `rigger validate {spec_path}` checks the spec's shape",
        ],
    ),
    (
        "src/cli/observe.rs",
        OperatorMessage,
        &[
            "stats: expected no arguments, --all, or --canary, got {}",
            "# Rigger: no canary run recorded yet (run `rigger canary` to",
            "dashboard: not serving (marker names dead pid {pid}) - run '",
            "dashboard: not serving (recorded url is unreachable) - run '",
            "dashboard: {url}{} did not answer within {}ms - busy, not de",
            "dashboard: {url}{} {DASH_SAYS_WRONG}: {words}",
            "dashboard: {url}{} could not be probed: {error} - unknown, n",
            "no run recorded; start one with `rigger run <spec>`",
            "status: unknown argument {other:?} (only --json or --line)",
            "status: --line and --json are mutually exclusive",
            "      doing: {} ({}) | heartbeat {} | last store event: {} (",
            "  Nothing needs a human right now. Walk away - you will be t",
            "rigger: watch: poll failed, will retry: {e}",
            "{base} was last brought up to date here at {}",
            "when {base} was last brought up to date here is not known",
            "{how} at {}, on {base} at its commit {commit}",
            "on {base} now, and not on record yet: `rigger watch` records it",
            "rigger: watch: landings not looked for: {e}",
        ],
    ),
    (
        "src/cli/observe.rs",
        ToolOutput,
        &[
            "progress: expected a spawn id: rigger progress <id> \"<activi",
            "progress: expected an activity: rigger progress <id> \"<activ",
            "progress: expected an id and a single activity string, got {",
            "progress recorded for {id} (position {pos})",
        ],
    ),
    (
        "src/main.rs",
        OperatorMessage,
        &[
            "rigger - a config-driven, event-sourced multi-agent dev-loop",
            "rigger: the usage text has no entry for {sub:?}",
        ],
    ),
];

/// The texts of the groups the registry holds.
fn group_texts() -> Vec<&'static str> {
    rigger::prompt_surface::all_groups()
        .iter()
        .map(|group| group.text)
        .collect()
}

/// The production text of every `.rs` file under the repository's `crates/` and `src/`.
fn production_tree() -> Vec<(String, String)> {
    let root = repo_root();
    production_files(&root, &rs_files_under(&root, &["crates", "src"]))
}

/// The real tree's qualifying literals are each registered or allow-listed, the allow-list
/// holds no entry beyond them, and every qualifying literal of each crate's `prompt_surface`
/// module is carried by a registry group.
#[test]
fn every_qualifying_literal_of_a_prompt_bearing_file_is_registered_or_allow_listed() {
    assert_eq!(
        sweep(&production_tree(), &group_texts(), ALLOW_LIST),
        Vec::<String>::new()
    );
}

/// Each registry crate's `prompt_surface` module is prompt-bearing by its own token, so the
/// module check sweeps all five.
#[test]
fn the_sweep_reads_every_registry_module() {
    let swept: Vec<String> = production_tree()
        .into_iter()
        .filter(|(file, text)| in_module(file) && prompt_bearing(text))
        .map(|(file, _)| file)
        .collect();
    assert_eq!(
        swept,
        [
            "crates/rigger-conductor/src/prompt_surface.rs",
            "crates/rigger-dash/src/prompt_surface.rs",
            "crates/rigger-domain/src/prompt_surface.rs",
            "crates/rigger-driver/src/prompt_surface.rs",
            "src/prompt_surface.rs",
        ]
    );
}

#[test]
fn a_string_literal_token_decodes_to_its_value() {
    let rows: &[(&str, &str, Option<&str>)] = &[
        ("plain", r#""plain text""#, Some("plain text")),
        ("line feed", r#""a\nb""#, Some("a\nb")),
        ("tab", r#""a\tb""#, Some("a\tb")),
        ("carriage return", r#""a\rb""#, Some("a\rb")),
        ("nul", r#""a\0b""#, Some("a\0b")),
        ("backslash", r#""a\\b""#, Some("a\\b")),
        ("double quote", r#""a\"b""#, Some("a\"b")),
        ("single quote", r#""a\'b""#, Some("a'b")),
        ("hex", r#""a\x41b""#, Some("aAb")),
        ("unicode", r#""a\u{e9}b""#, Some("a\u{e9}b")),
        (
            "unicode with an underscore",
            r#""a\u{0_e9}b""#,
            Some("a\u{e9}b"),
        ),
        ("continuation", "\"one \\\n      two\"", Some("one two")),
        (
            "crlf continuation",
            "\"one \\\r\n\r\n\ttwo\"",
            Some("one two"),
        ),
        ("a trailing backslash", "\"ab\\\"", Some("ab")),
        ("unterminated", "\"ab", None),
        ("raw", r#"r"a\nb""#, Some("a\\nb")),
        ("hashed raw", r##"r#"say "hi""#"##, Some("say \"hi\"")),
        ("byte", r#"b"a\tb""#, Some("a\tb")),
        ("byte raw", r##"br#"a\b"#"##, Some("a\\b")),
        ("char", "'a'", None),
        ("escaped char", r"'\n'", None),
        ("number", "40", None),
    ];
    for (case, token, value) in rows {
        assert_eq!(string_value(token).as_deref(), *value, "{case}");
    }
}

/// A text of exactly `chars` characters holding one space.
fn spaced(chars: usize) -> String {
    format!("a b{}", "x".repeat(chars - 3))
}

#[test]
fn a_literal_qualifies_at_forty_characters_with_a_space() {
    let rows: Vec<(&str, String, Vec<Literal>)> = vec![
        ("39 characters", format!("f(\"{}\");", spaced(39)), vec![]),
        (
            "40 characters",
            format!("f(\"{}\");", spaced(40)),
            vec![(1, spaced(40))],
        ),
        (
            "41 characters",
            format!("f(\"{}\");", spaced(41)),
            vec![(1, spaced(41))],
        ),
        (
            "40 with no space",
            format!("f(\"{}\");", "x".repeat(40)),
            vec![],
        ),
        (
            "counted decoded, an escape one character",
            format!("f(\"{}\\t\");", spaced(38)),
            vec![],
        ),
        (
            "an escape reaching 40 decoded",
            format!("f(\"{}\\t\");", spaced(39)),
            vec![(1, format!("{}\t", spaced(39)))],
        ),
        (
            "counted in characters, 39 of them in 40 bytes",
            format!("f(\"{}\\u{{e9}}\");", spaced(38)),
            vec![],
        ),
        (
            "an identifier is no literal",
            "let r = 1;".to_string(),
            vec![],
        ),
        (
            "a continuation joined",
            "f(\"the first half of it, \\\n     and the second half\");".to_string(),
            vec![(1, "the first half of it, and the second half".to_string())],
        ),
        (
            "a raw literal",
            format!("f(r#\"{}\"#);", spaced(40)),
            vec![(1, spaced(40))],
        ),
        (
            "a raw literal's CRLF line break read as LF",
            format!("f(r\"{}\r\nend\");\r\n", spaced(40)),
            vec![(1, format!("{}\nend", spaced(40)))],
        ),
        (
            "an escaped literal's CRLF line break read as LF",
            format!("f(\"{}\r\nend\");\r\n", spaced(40)),
            vec![(1, format!("{}\nend", spaced(40)))],
        ),
        (
            "a line comment",
            format!("// f(\"{}\");", spaced(40)),
            vec![],
        ),
        (
            "a block comment",
            format!("/* f(\"{}\"); */", spaced(40)),
            vec![],
        ),
        (
            "every literal, on its own line, in order",
            format!(
                "fn f() {{}}\nconst A: &str = \"{}\";\n\nconst B: &str = \"{}\";",
                spaced(40),
                spaced(45)
            ),
            vec![(2, spaced(40)), (4, spaced(45))],
        ),
    ];
    for (case, source, expected) in rows {
        assert_eq!(qualifying_literals(&source), expected, "{case}");
    }
}

#[test]
fn a_file_is_prompt_bearing_by_a_token_on_a_code_line() {
    let rows: &[(&str, bool)] = &[
        ("use crate::spawn::SpawnOpts;", true),
        ("fn host(h: &dyn SpawnHost) {}", true),
        ("use rigger::prompt_surface::all_groups;", true),
        ("let x = 1; // SpawnOpts", true),
        ("// SpawnOpts", false),
        ("    // SpawnHost", false),
        ("/// prompt_surface", false),
        ("//! SpawnOpts", false),
        ("/* SpawnOpts */", true),
        ("// SpawnOpts\nfn f() {}", false),
        ("// note\nuse crate::spawn::SpawnOpts;", true),
        ("fn f() {}", false),
        ("", false),
    ];
    for (text, expected) in rows {
        assert_eq!(prompt_bearing(text), *expected, "{text:?}");
    }
}

/// A registry group's text, as the sweep's synthetic registry.
const GROUP_TEXT: &str = "Answer with one verdict line: APPROVE or REJECT, then the reason.";
/// A qualifying literal [`GROUP_TEXT`] contains.
const CONTAINED: &str = "one verdict line: APPROVE or REJECT, then the reason";
/// A qualifying literal no group carries.
const OPERATOR_LINE: &str = "an operator reads this line and no agent ever does";
/// An allow-list prefix of [`OPERATOR_LINE`].
const PREFIX: &str = "an operator reads this line";
/// A shorter prefix of [`OPERATOR_LINE`], distinct from [`PREFIX`].
const SHORTER: &str = "an operator reads";
/// A slice of [`OPERATOR_LINE`] that is not its prefix.
const INSIDE: &str = "reads this line";
/// A swept file outside every `prompt_surface` module.
const OUTSIDE: &str = "src/cli/a.rs";
/// A second swept file outside every module.
const OTHER: &str = "src/cli/b.rs";
/// A crate's `prompt_surface` module.
const MODULE: &str = "crates/x/src/prompt_surface.rs";
/// A swept file whose name only ends like a module's.
const NAMED_LIKE: &str = "src/cli/my_prompt_surface.rs";

/// `sources`, `(file, text)`, each file path owned as the sweep reads it.
fn owned(sources: Vec<(&str, String)>) -> Vec<(String, String)> {
    sources
        .into_iter()
        .map(|(file, text)| (file.to_string(), text))
        .collect()
}

/// A source whose line 1 is `first`, holding `literals` one per line from line 2.
fn holding(first: &str, literals: &[&str]) -> String {
    literals
        .iter()
        .fold(format!("{first}\n"), |source, literal| {
            format!("{source}const _: &str = \"{literal}\";\n")
        })
}

/// A prompt-bearing source holding `literals` one per line from line 2.
fn bearing(literals: &[&str]) -> String {
    holding("use crate::spawn::SpawnOpts;", literals)
}

/// A source spelling no token, holding `literals` one per line from line 2.
fn plain(literals: &[&str]) -> String {
    holding("fn f() {}", literals)
}

#[test]
fn the_sweep_reports_each_unregistered_literal_and_each_miscounted_entry() {
    let unlisted = |file: &str, line: usize| {
        format!("{file}:{line}: {OPERATOR_LINE:?} is in no registry group and no allow-list entry")
    };
    let entry = |file: &str, category: &str, prefix: &str, listed: usize, prefixed: usize| {
        format!(
            "{file}: {category} entry {prefix:?} is listed {listed} time(s) for {prefixed} literal(s)"
        )
    };
    type Row = (
        &'static str,
        Vec<(&'static str, String)>,
        &'static [Allowed],
        Vec<String>,
    );
    let rows: Vec<Row> = vec![
        (
            "a group's exact text is registered",
            vec![(OUTSIDE, bearing(&[GROUP_TEXT]))],
            &[],
            vec![],
        ),
        (
            "a literal a group's text contains is registered",
            vec![(OUTSIDE, bearing(&[CONTAINED]))],
            &[],
            vec![],
        ),
        (
            "an unregistered literal no entry prefixes",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[],
            vec![unlisted(OUTSIDE, 2)],
        ),
        (
            "an operator-message entry allows its literal",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[(OUTSIDE, OperatorMessage, &[PREFIX])],
            vec![],
        ),
        (
            "a tool-output entry allows its literal",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[(OUTSIDE, ToolOutput, &[PREFIX])],
            vec![],
        ),
        (
            "a file spelling no token and split from no prompt-bearing file is not swept",
            vec![(OUTSIDE, plain(&[OPERATOR_LINE]))],
            &[],
            vec![],
        ),
        (
            "a module literal a group carries",
            vec![(MODULE, bearing(&[GROUP_TEXT, CONTAINED]))],
            &[],
            vec![],
        ),
        (
            "a module literal no group carries",
            vec![(MODULE, bearing(&[OPERATOR_LINE]))],
            &[],
            vec![format!(
                "{MODULE}:2: {OPERATOR_LINE:?} is in no registry group"
            )],
        ),
        (
            "an entry never allows a module literal",
            vec![(MODULE, bearing(&[OPERATOR_LINE]))],
            &[(MODULE, OperatorMessage, &[PREFIX])],
            vec![
                entry(MODULE, "OperatorMessage", PREFIX, 1, 0),
                format!("{MODULE}:2: {OPERATOR_LINE:?} is in no registry group"),
            ],
        ),
        (
            "a second copy of an allowed literal",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE, OPERATOR_LINE]))],
            &[(OUTSIDE, OperatorMessage, &[PREFIX])],
            vec![entry(OUTSIDE, "OperatorMessage", PREFIX, 1, 2)],
        ),
        (
            "one entry per copy",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE, OPERATOR_LINE]))],
            &[(OUTSIDE, OperatorMessage, &[PREFIX, PREFIX])],
            vec![],
        ),
        (
            "one entry per copy across categories",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE, OPERATOR_LINE]))],
            &[
                (OUTSIDE, OperatorMessage, &[PREFIX]),
                (OUTSIDE, ToolOutput, &[PREFIX]),
            ],
            vec![],
        ),
        (
            "an entry listed twice for one literal",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[(OUTSIDE, OperatorMessage, &[PREFIX, PREFIX])],
            vec![entry(OUTSIDE, "OperatorMessage", PREFIX, 2, 1)],
        ),
        (
            "a file only named like a module is outside it",
            vec![(NAMED_LIKE, bearing(&[OPERATOR_LINE]))],
            &[],
            vec![unlisted(NAMED_LIKE, 2)],
        ),
        (
            "a literal two distinct entries prefix",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[(OUTSIDE, ToolOutput, &[PREFIX, SHORTER])],
            vec![
                entry(OUTSIDE, "ToolOutput", PREFIX, 1, 0),
                entry(OUTSIDE, "ToolOutput", SHORTER, 1, 0),
                format!("{OUTSIDE}:2: {OPERATOR_LINE:?} is prefixed by 2 allow-list entries"),
            ],
        ),
        (
            "an entry inside a literal but not its prefix",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE]))],
            &[(OUTSIDE, OperatorMessage, &[INSIDE])],
            vec![
                entry(OUTSIDE, "OperatorMessage", INSIDE, 1, 0),
                unlisted(OUTSIDE, 2),
            ],
        ),
        (
            "an entry prefixing no literal",
            vec![(OUTSIDE, bearing(&[]))],
            &[(OUTSIDE, OperatorMessage, &[PREFIX])],
            vec![entry(OUTSIDE, "OperatorMessage", PREFIX, 1, 0)],
        ),
        (
            "an entry for a file the sweep does not read",
            vec![],
            &[(OUTSIDE, OperatorMessage, &[PREFIX])],
            vec![entry(OUTSIDE, "OperatorMessage", PREFIX, 1, 0)],
        ),
        (
            "an entry whose literal is registered",
            vec![(OUTSIDE, bearing(&[GROUP_TEXT]))],
            &[(OUTSIDE, OperatorMessage, &["Answer with"])],
            vec![entry(OUTSIDE, "OperatorMessage", "Answer with", 1, 0)],
        ),
        (
            "another file's entry allows nothing here",
            vec![(OUTSIDE, bearing(&[OPERATOR_LINE])), (OTHER, bearing(&[]))],
            &[(OTHER, OperatorMessage, &[PREFIX])],
            vec![
                unlisted(OUTSIDE, 2),
                entry(OTHER, "OperatorMessage", PREFIX, 1, 0),
            ],
        ),
    ];
    for (case, sources, allow_list, expected) in rows {
        assert_eq!(
            sweep(&owned(sources), &[GROUP_TEXT], allow_list),
            expected,
            "{case}"
        );
    }
}

/// A `<stem>/<name>.rs` spelling no token is swept beside a prompt-bearing `<stem>.rs` it was
/// split from, and never beside a plain `<stem>.rs` or as a bearing crate root's or `mod.rs`'s
/// own file.
#[test]
fn a_file_split_from_a_prompt_bearing_file_is_swept() {
    const SPLIT: &str = "crates/x/src/stem/name.rs";
    type Row = (&'static str, Vec<(&'static str, String)>, Vec<String>);
    let rows: Vec<Row> = vec![
        (
            "beside a prompt-bearing <stem>.rs",
            vec![
                ("crates/x/src/stem.rs", bearing(&[])),
                (SPLIT, plain(&[OPERATOR_LINE])),
            ],
            vec![format!(
                "{SPLIT}:2: {OPERATOR_LINE:?} is in no registry group and no allow-list entry"
            )],
        ),
        (
            "beside a plain <stem>.rs",
            vec![
                ("crates/x/src/stem.rs", plain(&[])),
                (SPLIT, plain(&[OPERATOR_LINE])),
            ],
            vec![],
        ),
        (
            "beside a prompt-bearing lib.rs",
            vec![
                ("crates/x/src/lib.rs", bearing(&[])),
                ("crates/x/src/name.rs", plain(&[OPERATOR_LINE])),
            ],
            vec![],
        ),
        (
            "beside a prompt-bearing mod.rs",
            vec![
                ("crates/x/src/stem/mod.rs", bearing(&[])),
                (SPLIT, plain(&[OPERATOR_LINE])),
            ],
            vec![],
        ),
    ];
    for (case, sources, expected) in rows {
        assert_eq!(
            sweep(&owned(sources), &[GROUP_TEXT], &[]),
            expected,
            "{case}"
        );
    }
}

// --- the sweep ---

/// The tokens whose spelling on a code line of a file's production text makes the file
/// prompt-bearing by its tokens.
const TOKENS: [&str; 3] = ["SpawnOpts", "SpawnHost", "prompt_surface"];

/// The fewest characters a qualifying literal holds.
const MIN_CHARS: usize = 40;

/// A qualifying literal: the 1-based line it opens on and its decoded value.
type Literal = (usize, String);

/// Every violation of the sweep over the production `sources` against the registry's group
/// `texts` and `allow_list`, sorted: each qualifying literal of a `prompt_surface` module no
/// group text contains, each other qualifying literal no group text contains that no allow-list
/// entry of its file prefixes or that two distinct entry texts prefix, and each entry text listed
/// a different number of times than the literals it alone prefixes.
fn sweep(sources: &[(String, String)], texts: &[&str], allow_list: &[Allowed]) -> Vec<String> {
    let mut violations = Vec::new();
    let mut unregistered: BTreeMap<&str, Vec<Literal>> = BTreeMap::new();
    let swept = sources
        .iter()
        .filter(|(file, text)| prompt_bearing(text) || split_from_prompt_bearing(file, sources));
    for (file, text) in swept {
        for (line, value) in qualifying_literals(text) {
            if texts.iter().any(|group| group.contains(value.as_str())) {
                continue;
            }
            if in_module(file) {
                violations.push(format!("{file}:{line}: {value:?} is in no registry group"));
            } else {
                unregistered
                    .entry(file.as_str())
                    .or_default()
                    .push((line, value));
            }
        }
    }
    let mut files: Vec<&str> = unregistered
        .keys()
        .copied()
        .chain(allow_list.iter().map(|(file, ..)| *file))
        .collect();
    files.sort_unstable();
    files.dedup();
    for file in files {
        let entries: Vec<(Category, &str)> = allow_list
            .iter()
            .filter(|(listed, ..)| *listed == file)
            .flat_map(|(_, category, prefixes)| {
                prefixes.iter().map(move |prefix| (*category, *prefix))
            })
            .collect();
        let literals = unregistered.get(file).map_or(&[][..], Vec::as_slice);
        violations.extend(account(file, literals, &entries));
    }
    violations.sort();
    violations
}

/// One file's allow-list accounting: each of its unregistered `literals` that no entry prefixes
/// or that two distinct entry texts prefix, and each distinct entry text listed a different
/// number of times than the literals it alone prefixes.
fn account(file: &str, literals: &[Literal], entries: &[(Category, &str)]) -> Vec<String> {
    let mut violations = Vec::new();
    let mut prefixed: BTreeMap<&str, usize> = BTreeMap::new();
    for (line, value) in literals {
        let mut matches: Vec<&str> = entries
            .iter()
            .map(|(_, prefix)| *prefix)
            .filter(|prefix| value.starts_with(prefix))
            .collect();
        matches.sort_unstable();
        matches.dedup();
        match matches.as_slice() {
            [prefix] => *prefixed.entry(*prefix).or_default() += 1,
            [] => violations.push(format!(
                "{file}:{line}: {value:?} is in no registry group and no allow-list entry"
            )),
            several => violations.push(format!(
                "{file}:{line}: {value:?} is prefixed by {} allow-list entries",
                several.len()
            )),
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for (category, prefix) in entries {
        if seen.contains(prefix) {
            continue;
        }
        seen.push(*prefix);
        let listed = entries.iter().filter(|(_, other)| other == prefix).count();
        let count = prefixed.get(prefix).copied().unwrap_or(0);
        if listed != count {
            violations.push(format!(
                "{file}: {category:?} entry {prefix:?} is listed {listed} time(s) for {count} literal(s)"
            ));
        }
    }
    violations
}

/// Whether `file` is a crate's `prompt_surface` module.
fn in_module(file: &str) -> bool {
    file.rsplit('/').next() == Some("prompt_surface.rs")
}

/// Whether the production `text` spells one of [`TOKENS`] on a line whose first non-blank
/// characters are not `//`.
fn prompt_bearing(text: &str) -> bool {
    text.lines()
        .any(|line| !is_comment_line(line) && TOKENS.iter().any(|token| line.contains(token)))
}

/// Whether `file`, a `<dir>/<stem>/<name>.rs`, was split from a `<dir>/<stem>.rs` among `sources`
/// that is prompt-bearing by its tokens.
fn split_from_prompt_bearing(file: &str, sources: &[(String, String)]) -> bool {
    file.rsplit_once('/').is_some_and(|(dir, _)| {
        let stem = format!("{dir}.rs");
        sources
            .iter()
            .any(|(other, text)| *other == stem && prompt_bearing(text))
    })
}

/// Each string literal of `text` of at least [`MIN_CHARS`] characters holding a space, as the
/// 1-based line it opens on and its decoded value, in source order. Comments hold none. A CRLF
/// line break reads as LF, as rustc reads it before lexing.
fn qualifying_literals(text: &str) -> Vec<Literal> {
    let chars: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    tokenize(&chars)
        .into_iter()
        .filter(|token| token.kind == RawKind::Lit)
        .filter_map(|token| Some((token.line, string_value(&token.text)?)))
        .filter(|(_, value)| value.chars().count() >= MIN_CHARS && value.contains(' '))
        .collect()
}

/// The value of the string-literal `token` (escaped, raw, or either as bytes), or `None` for a
/// char or number literal: a raw literal's body as written, an escaped one's through
/// [`unescape`].
fn string_value(token: &str) -> Option<String> {
    let token = token.strip_prefix('b').unwrap_or(token);
    if let Some(raw) = token.strip_prefix('r') {
        let hashes = raw.len() - raw.trim_start_matches('#').len();
        return Some(raw[hashes + 1..raw.len() - 1 - hashes].to_string());
    }
    Some(unescape(token.strip_prefix('"')?.strip_suffix('"')?))
}

/// The value of an escaped literal's `body`: each escape decoded as Rust decodes it, and a line
/// continuation (a backslash ending the line) dropping the line break and the whitespace after it.
fn unescape(body: &str) -> String {
    let mut value = String::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            value.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => value.push('\n'),
            Some('t') => value.push('\t'),
            Some('r') => value.push('\r'),
            Some('0') => value.push('\0'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                value.push(char::from(
                    u8::from_str_radix(&hex, 16).expect("a \\x escape"),
                ));
            }
            Some('u') => {
                let hex: String = chars
                    .by_ref()
                    .skip(1)
                    .take_while(|c| *c != '}')
                    .filter(|c| *c != '_')
                    .collect();
                let code = u32::from_str_radix(&hex, 16).expect("a \\u escape");
                value.push(char::from_u32(code).expect("a scalar value"));
            }
            Some('\n' | '\r') => {
                while chars
                    .next_if(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
                    .is_some()
                {}
            }
            Some(other) => value.push(other),
            None => {}
        }
    }
    value
}

/// The built binary renders into an empty project, and each file it renders there is the one this
/// repository holds at the same path: a document that differs, or is missing, is named.
#[test]
fn every_committed_rendered_document_is_its_render() {
    let project = temp_project();
    let stale: Vec<String> = rendered_outputs(&run_rigger_ok(project.path(), &["docs"]))
        .into_iter()
        .filter(|rel| {
            let committed = std::fs::read_to_string(repo_root().join(rel)).ok();
            committed != Some(read_text(&project.path().join(rel)))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "these rendered documents differ from a fresh render or are missing: {stale:?}; run \
         `rigger docs` and commit the result"
    );
}
