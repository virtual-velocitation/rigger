# 138 - what is owed is on the log

## Goal

Measured at 8143f3f70:

- Nothing owed is on the log. The log has types for what was decided, learned and found
  (`CARRY_OVER_TYPES`, `crates/rigger-domain/src/run/read.rs:24`), and no record marks a step
  someone still owes. The list of what is owed is kept by hand outside the project, and an
  operator step a landed spec left went unowned for nine days.
- `rigger prime` (`cmd_prime`, `src/cli/prime.rs:79`) names nothing owed. It prints the
  instructions-in-force line, a header and the ten newest `DecisionMade` summaries.

This spec moves that to:

- an obligation is a record on the log, with an owner, a reason and what closes it;
- `rigger owed` lists the open ones;
- `rigger prime`, outside a run, opens with one line, `open obligations: <N> - rigger owed lists
  them`, or `nothing owed`;
- `rigger watch` raises one older than an age the project declares.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Decision record (`DecisionMade`, the fold's DTO) | `crates/rigger-graph-sqlite/src/contextgraph/mod.rs:27` | Carries `owed`. The DTO is unchanged and passes over the key. No new event type. |
| Emit guard (`check_emit`, `refuse_a_record_naming_no_location`, `refuse_another_authors_id`) | `contextgraph/mod.rs:179`, `:191`, `:219` | Gains one step between those two (THE OBLIGATION STEP). |
| Emit surfaces (`emit_event`, `append_emit`; `cmd_emit`; `emit_agent`) | `crates/rigger-dash/src/mcpserver.rs:829`, `:845`; `src/cli/graph.rs:877`; `crates/rigger-conductor/src/conductor.rs:4777` | Unchanged. Each runs `check_emit`. `cmd_emit` stamps from `SPAWN_ENV`, so an agent session's emit is stamped and the operator's shell's is not. |
| Run read (`read_run`, `read_current_run`) | `crates/rigger-domain/src/run/read.rs:69`, `:101` | Hands the fold every `DecisionMade` from position 0 in log order (THE LEDGER). `read_current_run` and the watch poll split one read through a new pure `current_of` (WATCH). |
| Peer read (`Sidecar::read`) | `crates/rigger-driver/src/sidecar.rs:274` | Drops an obligation from its one read (NOT A PEER DECISION). |
| Prime's decision read | `src/cli/prime.rs:96-108` | Drops an obligation before its ten. |
| Workflow defaults (`Defaults`, `config_store::read_scratch_defaults`, `scratch_defaults`) | `crates/rigger-domain/src/config.rs:885`; `crates/rigger-config-files/src/config_store.rs:392`; `src/cli/mod.rs:1712` | `Defaults` gains `obligation_age_bound`. A new `workflow_defaults` becomes the binary's one fail-soft read, and `scratch_defaults` calls it (THE AGE BOUND). |
| Watch (`Signal`, `WatchInputs`, `detect`, `Dedup`) | `crates/rigger-domain/src/watch.rs:152`, `:342`, `:519`, `:723` | `Signal` gains `ObligationOverdue` (WATCH). |
| Watch poll (`watch_poll_over`) | `src/cli/mod.rs:3612` | Folds the obligations from its one read. |
| Watch skill render (`render_watch_a_run_skill`, `DocsContext`, `docs_context`) | `crates/rigger-domain/src/docs.rs:1242`, `:40`; `src/cli/mod.rs:5821` | Names the signal. |
| Inside-a-run test (`relaunch_a_dead_driver`'s three markers) | `src/cli/relaunch.rs:521-527` | Becomes one function prime calls too (PRIME). |
| Prompt registries (`prompt_groups`, `CLASS_TABLE`) | `crates/rigger-domain/src/prompt_surface.rs:114`; `src/prompt_surface.rs:112`; `src/main.rs:513` | Hold every new text. |
| Aged-row seed (`common::fixtures::insert_aged_rows`) | `tests/common/fixtures/sqlite.rs:143` | Seeds every obligation a test dates past the bound. No unit adds another seed. |

**THE OBLIGATION RECORD, decided here.**

- An obligation is a `DecisionMade` carrying `owed {owner, reason, closes}`, three non-empty
  strings: who owes it, why, and what closes it. Its `summary` states the step, and its id is the
  writer's slug, as for any decision.
- `crates/rigger-domain/src/obligations.rs` (new, ungated, pure) declares `Owed` once. It also
  declares `Decision {id, summary, supersedes, owed: Option<Owed>}`, the one view of a
  `DecisionMade` this spec reads. `Owed` admits unknown keys. An `owed` of `null` is no `owed`.
- The fold's DTO is not widened. Each reader's view names only the fields it reads, as
  `PeerDecision` does, so the shape of `owed` is spelled once.
- `obligations::is_obligation(&Event)` is true for a `DecisionMade` whose payload parses to a
  `Decision` with `owed` set.
- An id is open while its newest `DecisionMade` carries `owed` and no later `DecisionMade` names
  it in `supersedes`. A decision whose `supersedes` names the id, with a summary that says what
  was done, closes it. Restating the id without `owed` also closes it.
- Restating the id with `owed` updates it, and the newest fields win. Its age counts from the
  `recorded_at` of the id's FIRST record carrying `owed`, across any close and reopen.
- Open state comes from the fold, never from the LIVE label (`RunOf`, `is_live`). An obligation
  opened in an earlier run is still open.

**THE OBLIGATION STEP, decided here.** `check_emit` gains one step, after
`refuse_a_record_naming_no_location` and before `refuse_another_authors_id`. The rule is one pure
function in `obligations`, and its texts live in the domain registry.

- For a `DecisionMade`, it refuses an `owed` of the wrong shape (not an object, a missing field,
  a non-string field), from any writer.
- For a `DecisionMade`, it refuses an `owed` whose `owner`, `reason` or `closes` is empty, from
  any writer.
- It refuses a stamped emit (`META_SPAWN` non-empty: a run's spawn) that carries `owed`, names an
  open obligation in `supersedes`, or restates an open obligation's id as any carry-over type
  (`DecisionMade`, `LessonLearned`, `ReviewFinding`). The ledger is the operator's. A spawn
  records what it found as a decision or finding of its own.
- The shape check and the writer rule both read `owed: null` as absent. It passes the shape
  check, and a stamped emit carrying it does not carry `owed`.

It runs before the id step, so a spawn it refuses is never told to supersede, as the id step's
refusal tells it.

- A stamped carry-over emit reads the run once (`run::read::read_run`), and the id step judges
  over that same read.
- The step finds the open ids by calling `obligations::open` over that read with a fixed `now`
  (`UNIX_EPOCH`) and reading only the ids it returns. It reads no clock and adds no second fold.
- An unstamped emit reads nothing beyond what it reads today, and the writer rule passes it.
- The stamp is attribution, not authentication. A process with no stamp writes as the operator,
  inside a run or not. These are accepted:
  - a gate subprocess, a shell with an empty `SPAWN_ENV`, and `rigger emit --spawn ""` inside a
    spawn;
  - the sdet author's and each speculation lane's relayed emits, whose callers pass `META_ACTOR`
    alone (`conductor.rs:7138-7140`, `:8727-8729`).
- No conductor write carries `owed`.

The texts are `OBLIGATION_REFUSED_SHAPE`, `OBLIGATION_REFUSED_EMPTY` and
`OBLIGATION_REFUSED_SPAWN`, in group `obligations::refuse_emit`. The spawn text names which of
the three it met and never says to supersede.

**THE LEDGER, decided here.**

- `obligations::open(events, now) -> Vec<Obligation>` is the one fold. It takes any read holding
  every `DecisionMade` in log order: `read_run`, or prime's typed read from position 0.
  - It returns the open obligations oldest first, ordered by each id's first `owed` record.
  - Each `Obligation {id, summary, owed, age}` carries its age, saturating at zero.
  - It passes over events of other types.
  - It skips a `DecisionMade` whose payload does not parse as `Decision`. Such a record opens,
    restates and closes nothing.
  - A `--fresh` start appends a `RunStarted` and deletes nothing. `reset --runs` prunes only the
    graph (`reset_runs`, `src/cli/hygiene.rs:918`). Neither changes what the fold reads.
- `obligations::overdue(age, bound)` is the one judgment: true when a bound is declared and the
  age is greater than it. `line`, prime's count and `detect` all call it.
- `obligations::line(&Obligation, bound)` is the one renderer, through `OBLIGATION_LINE`:
  `<age>s <id>[ OVERDUE] <owner>: <summary> (why: <reason>; closes: <closes>)`.
  - The age is printed in whole seconds, the unit the bound is declared in.
  - ` OVERDUE` is `OBLIGATION_OVERDUE`. Both texts are in group `obligations::line`.
- `rigger owed` (`cmd_owed` in `src/cli/observe.rs`, beside `cmd_peers`) reads the store through
  `store_if_any` and `read_run`.
  - It prints each open obligation through `line`, oldest first, or `nothing owed`, then the
    bound line. With no store it prints `nothing owed` alone.
  - It reads no argument, as `rigger version` does. It appends nothing and takes no lock.
    `check_point` (`src/cli/relaunch.rs:503`) answers `Never` for it, so it relaunches nothing.
  - It joins `SUBCOMMANDS` (`src/main.rs:40`), the dispatch and `USAGE_TEXT` (`:208`). The
    using-rigger skill and handbook page render the command list from `SUBCOMMANDS`, so the
    same commit re-renders them.

**THE AGE BOUND, decided here.**

- The bound is `defaults.obligation_age_bound` in `.rigger/workflow.yml`: integer seconds,
  `#[serde(default)]`, as `max_wall_clock` is (`config.rs:939`).
  - `obligations::bound(&Defaults)` reads it. Absent or 0 is no bound.
  - rigger ships no value, and no scaffold writes one.
  - `docs/handbook/authoring-loops.md` "The knobs that matter" gains the key's entry: what it
    bounds, that it is in seconds, and that absent or 0 is no bound.
- `rigger owed` prints the bound line, which is one of three:
  - with a bound: `an obligation older than <bound>s is overdue (defaults.obligation_age_bound in
    .rigger/workflow.yml)`;
  - with none: `no obligation age bound declared (defaults.obligation_age_bound in
    .rigger/workflow.yml): nothing is marked overdue`;
  - over a workflow `workflow_defaults` cannot read: `the obligation age bound could not be read
    from .rigger/workflow.yml: <error>`, and the obligations print as with no bound.
- `fn workflow_defaults(loc: &StoreLocation) -> (Defaults, Option<config::Error>)` (new, in
  `src/cli/mod.rs` beside `scratch_defaults`) is the binary's one call of
  `config_store::read_scratch_defaults`. It returns the workflow's `Defaults` and no error, or the
  default `Defaults` and the `config::Error` that read returns.
  - `scratch_defaults` becomes a call of it and keeps its `(workdir, max_retries)` return and
    its callers. Its doc names `workflow_defaults` as its read.
  - `rigger owed`, prime and the watch poll each call it once. Prime and the poll take the
    `Defaults` alone, so an unreadable workflow counts as no bound. `rigger owed` prints the
    error in its unreadable line.
  - No caller spells `read_scratch_defaults(..).unwrap_or_default()`. `rigger reset`'s
    fail-closed `read_scratch_workdir` is untouched.
- `Defaults` denies unknown keys (`config.rs:883-885`), so a binary older than this spec refuses
  a workflow that declares the key. The key is set after install (Before launch).

**NOT A PEER DECISION, decided here.**

- `Sidecar::read` (`crates/rigger-driver/src/sidecar.rs:274`) is the one place the sidecar
  builds its records from the log (`seen: run::read::read_run(..)`, `:275-276`). It drops every
  event `is_obligation` marks before it keeps the read.
  - `rigger_peers` (`mcpserver.rs:509`), `rigger peers` (`cmd_peers`, `src/cli/observe.rs:614`)
    and every other reader of a read sidecar then list none.
  - `PeerDecision::collect` labels provenance over the same filtered slice, and no run boundary is
    dropped, so the labels stay aligned.
  - `is_ceremony` (`:208`) and review verdicts are untouched.
  - `Sidecar::logged_site` (`:305`) reads by id and is untouched, so `rigger graph --show <id>`
    still resolves an obligation. Its doc (`:299-304`) is restated: its by-id read keeps an
    obligation, which `Sidecar::read` drops.
  - `docs/architecture.md` "Live awareness, concretely" (`:854`) is restated: the peer read
    leaves out every obligation.
- Prime reads decisions through its own typed read (`src/cli/prime.rs:96-102`). It drops an
  obligation at that read, before `.take(10)` (`:107-108`), inside and outside a run.
- A closer that carries no `owed` is listed by both. A record that carries `owed` and names an
  open obligation in `supersedes` is itself an obligation: it closes that one, opens its own id,
  and both drop it like any obligation.
- The graph folds an obligation as a decision node. The dash console shows it as one, and
  `graph_context` (`crates/rigger-conductor/src/conductor.rs:13648`) renders one that carries
  `governs` under `DECISIONS_HEADER` in every prompt grounded on the files it governs
  (`write_capped_decisions`, `:16749`). Both are accepted.
- Prime's count line is PRIME's, not this block's.

**PRIME, decided here.**

- Inside a run, prime prints no new line, and over a log holding no obligation its bytes are
  today's. "Inside a run" means any of `SPAWN_ENV`, `STORE_FENCE_ENV` or `GATE_SOCKET_ENV` is
  set.
  - That test moves out of `relaunch_a_dead_driver` (`src/cli/relaunch.rs:521-527`) into one
    `pub(crate) fn inside_a_run` in the same file.
  - Both callers use it. Prime calls it by path (`super::relaunch::inside_a_run`), and
    `workflow_defaults` as `super::workflow_defaults`, so U3 does not touch `src/cli/mod.rs`.
- Outside a run, prime prints one line first, before the instructions-in-force line:
  - `open obligations: <N> (<K> overdue) - rigger owed lists them` with a bound declared;
  - `open obligations: <N> - rigger owed lists them` with none;
  - `nothing owed` when none is open or no store exists.

  `N` folds `obligations::open` over prime's existing typed read, and `K` counts through
  `overdue`. The bound comes from `workflow_defaults`. There is no verdict, no seat text and no
  other header.
- Prime reads the store before it prints. Over a store it cannot open or read, the count line is
  left out: the in-force line prints, then the error, as today.
  - An `events.db` whose bytes are not a database fails at the open. `resolve_store`
    (`src/cli/mod.rs:841`) opens it through `Store::open`, whose `open_connection` runs `PRAGMA
    journal_mode=WAL` (`crates/rigger-store-sqlite/src/sqlite.rs:15`). SQLite answers `file is
    not a database`, which `over_the_run_store_at` (`src/cli/mod.rs:1990`) returns through its
    `?`. `watch_streaming_survives_a_transient_store_read_failure_and_recovers`
    (`tests/watchdog_cli_periphery.rs:337`) makes that fault by overwriting `events.db`, and
    `common::fixtures::NOT_A_DATABASE` (`tests/common/fixtures/fold.rs:270`) holds SQLite's text.
- The texts are `pub const`s in `src/prompt_surface.rs`:
  - `PRIME_OBLIGATIONS`, `open obligations: {n}{overdue} - rigger owed lists them`;
  - `PRIME_OBLIGATIONS_OVERDUE`, ` ({k} overdue)`, which fills `{overdue}` as
    `PRIME_OPERATOR_FILES` fills `PRIME_IN_FORCE`'s `{extra}`.

  The `prime::cmd_prime` group (`:127-133`) lists them, then `NOTHING_OWED`, all ahead of
  `PRIME_IN_FORCE`, so each branch renders in registry order.
- `USAGE_TEXT`'s prime entry and prime's module doc name the line.
- The sidecar drop and prime's decision-list drop are NOT A PEER DECISION's, not this block's.

**WATCH, decided here.**

- `Signal` gains `ObligationOverdue`, declared last, so it sorts after `CiRed`.
  - Its name `obligation overdue` is `OBLIGATION_OVERDUE_SIGNAL`, in the domain registry, group
    `watch::detect`.
  - Its response, `OBLIGATION_OVERDUE_RESPONSE`, is in the same group: do what it owes, then emit
    a `DecisionMade` whose `supersedes` names it.
- `WatchInputs` gains `obligations: &[Obligation]` and `obligation_age_bound: Option<Duration>`.
  `detect` raises one anomaly for each obligation `overdue` judges true:
  - its subject is the id, its magnitude 0 (so `Dedup` prints it once while it stands), and its
    detail is `obligations::line`;
  - with no bound, `detect` raises none.
  - The line repeats the id and the overdue mark, since its subject is the id and its detail is
    `line`. That is accepted, so `line` stays the one renderer, unchanged.
- `watch_poll_over` replaces `read_current_run` with one `read_run`, so the poll stays one read.
  - `run/read.rs` gains one pure split, `current_of(&[Event]) -> (Vec<Event>, String)`: the
    current run's slice and id. `read_current_run` and the poll both call it, so the composition
    stays in one place. The poll folds `obligations::open` over the whole read.
  - It calls `workflow_defaults` once, in place of its `scratch_defaults` call, and takes
    `workdir` and the bound from that one read.
- Criterion WATCH RAISES AN OVERDUE OBLIGATION's watch test asserts only that the
  `obligation overdue` line is present or absent. Over a log with no run, `--once` may print other
  lines, such as `DeadDriver`'s.
- These docs are restated, each where it accounts for the signals, the poll's read or its
  config read:
  - the watch module doc (`watch.rs:1-24`), the `Signal` enum doc (`:145-150`) and
    `Signal::response`'s doc (`:203-211`) name the signal;
  - the `WatchInputs` doc (`:335-341`), its `run_events` field doc (`:343-345`) and
    `watch_poll_over`'s doc (`src/cli/mod.rs:3609-3611`) say every signal but `ObligationOverdue`
    reads the current run's slice, and that signal reads the open obligations folded over the
    same one `read_run`;
  - `read_current_run`'s doc (`run/read.rs:97-100`) names `current_of`;
  - `scratch_defaults`' doc (`src/cli/mod.rs:1689-1711`) no longer lists `watch_poll` as a
    caller, and `cmd_watch`'s doc (`src/cli/observe.rs:531-535`) names the poll's config read as
    `workflow_defaults`.
- The skill's "FIRST instruction" paragraph names the signal.
  - The paragraph gains one sentence beside its hold sentence, read through a new `DocsContext`
    fact, `obligation_signal: WatchSignalFact`, which `docs_context` fills from
    `Signal::ObligationOverdue`.
  - `watch_signals` stays the five manual-look signals, so the skill's count of five is
    unchanged.
  - `skills/rigger-watch-a-run/SKILL.md` is re-rendered.
- `USAGE_TEXT`'s watch entry is unchanged. It already leaves the hold checks out.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate).
- No new event type. An obligation rides `DecisionMade`.
- Both feature lanes green (default features and `--no-default-features`). No new item needs
  the `cfg_attr` dead-code allowance `pin_model` carries (`config.rs:1157`), because each new
  item is one of these:
  - a `pub` item of the ungated, pure `pub mod obligations`, or `run::read::current_of`;
  - a `pub` field (`Defaults::obligation_age_bound`, the `DocsContext` and `WatchInputs`
    fields);
  - store-gated code: the guard step, under `check_emit`'s gate, and `cmd_owed`, prime and the
    poll, in the store-gated binary;
  - `workflow_defaults`, which `scratch_defaults` calls, so it is live wherever
    `scratch_defaults` is.
  A non-`pub` item in an ungated module that only store-gated code calls would need the
  allowance; this spec adds none.
- Every new prompt or operator text meets all of these:
  - it is a `pub const` with a `CONTRACT:` or `FRAMING:` doc tag;
  - it has a `prompt_groups` row and a `CLASS_TABLE` row in its registry: the domain's, or
    `src/prompt_surface.rs` with `src/main.rs:513`;
  - it passes `no_registered_text_spells_a_prescription_phrase_or_a_language_marker`
    (`src/cli/setup.rs`);
  - the unit that adds it extends its registry's module doc and `prompt_groups` doc, which list
    that registry's texts (`src/prompt_surface.rs:1-4`, `:107-111`;
    `crates/rigger-domain/src/prompt_surface.rs:8-10`, `:112-113`).
- Agnostic: every new text names rigger's own commands and keys only, and no language.
- OS-agnostic: the spec opens nothing but the log and `.rigger/workflow.yml`, through
  `EventStore` and `read_scratch_defaults`.
- One home per rule: one record shape (`Owed`), one guard step, one fold (`open`), one judgment
  (`overdue`), one renderer (`line`), one inside-a-run test, one fail-soft workflow-defaults read
  (`workflow_defaults`).
- A commit that changes a text a skill or handbook page renders from re-renders them in it
  (`committed_registry_docs_are_in_sync_with_a_fresh_render`, `src/cli/mod.rs:7339`).
- Every test persists in its own temp root, and no test reads the operator's store.
  - `unfenced` (`tests/common/mod.rs`) strips all three run markers, so a binary test runs
    outside a run unless it sets one.
  - A test of prime inside a run sets `SPAWN_ENV`.
  - A test that dates an obligation past the bound seeds it through `insert_aged_rows`, on the
    run stream, as `tests/heartbeat_write_read_agree_periphery.rs` does.
- A line citation names a symbol at 8143f3f70. Where the two disagree, the symbol governs.

## Done when

- [ ] AN OBLIGATION LANDS THROUGH THE EMIT CORE: a table-driven test proves, through
  `emit_event`, the one core `rigger emit` and the `rigger_emit` MCP tool both call, that an
  unstamped `DecisionMade` carrying `owed {owner, reason, closes}` appends and folds as a
  decision node, and so do one whose `owed` carries an unknown extra key and one whose `owed` is
  `null`. Its refusal rows are an `owed` that is not an object, one missing a field, one with a
  non-string field, and one with an empty owner, reason or closes: `check_emit` refuses each with
  its text, and nothing is appended. A second test proves `is_obligation` over a decision with
  `owed`, one without, one with `owed: null`, and a non-decision event. This criterion OWNS
  `Owed`, `Decision`, `is_obligation`, the shape and empty-field refusals, and
  `OBLIGATION_REFUSED_SHAPE` and `OBLIGATION_REFUSED_EMPTY` with their rows. The stamped-writer
  rule is criterion ONLY THE OPERATOR WRITES THE LEDGER's, NOT this one's.
- [ ] ONLY THE OPERATOR WRITES THE LEDGER: a table-driven test proves `check_emit` refuses five
  stamped emits, with nothing appended: a `DecisionMade` that carries `owed`, one that restates
  an open obligation's id without `owed`, one whose `supersedes` names an open obligation, and a
  `LessonLearned` and a `ReviewFinding` that reuse an open obligation's id. Each refusal is
  `OBLIGATION_REFUSED_SPAWN`'s text, not the id step's, and none says to supersede. The same five
  rows pass unstamped. A stamped decision whose `supersedes` names a closed obligation's id passes
  this step, and so does a stamped decision carrying `owed: null`. A stamped decision unrelated to
  any obligation passes with one run read. This criterion OWNS the writer rule, its fixed-`now`
  call of `open`, `OBLIGATION_REFUSED_SPAWN` with its row, and the step's place before the id
  step. Open state is criterion THE OPEN FOLD's, NOT this one's.
- [ ] THE OPEN FOLD: a table-driven test over events in log order proves `obligations::open`
  keeps one opened before a later `RunStarted`, which is what a later run or a `--fresh` start
  appends. Its other rows prove it drops one a later decision supersedes and one restated
  without `owed`, takes the newest fields of one restated with `owed` at its first record's age,
  reopens one restated with `owed` after its close, aged from its first `owed` record, opens
  nothing for a closer naming an id that is not open, skips a `DecisionMade` that does not parse
  as `Decision` without closing the id it names, passes over a decision with no `owed` and a
  non-decision event, and returns the rest oldest first. It gives a `recorded_at` later than
  `now` age zero. A store test proves the fold over `read_run` keeps an obligation opened
  before the latest `RunStarted`. The fold reads the log alone, so `reset --runs`, which prunes
  only the graph, changes nothing it returns. This criterion OWNS `open` and `Obligation`.
  Printing is criterion THE AGE BOUND MARKS OVERDUE's, NOT this one's.
- [ ] THE AGE BOUND MARKS OVERDUE: a table-driven test proves `Defaults` parses
  `obligation_age_bound` from workflow YAML, and `bound` reads absent and 0 as no bound and `n`
  as `n` seconds. A second proves `overdue` is true for an age above the bound, false at the
  bound and false with no bound, and `line` renders through `OBLIGATION_LINE` in whole seconds,
  with ` OVERDUE` exactly when `overdue` is true. A third proves `workflow_defaults` returns a
  readable workflow's `Defaults` with no error, and the default `Defaults` with the read's error
  over a workflow that does not parse, and that `scratch_defaults` returns that read's `workdir`
  and `max_retries`. This criterion OWNS `Defaults::obligation_age_bound`, `bound`, `overdue`,
  `line`, `workflow_defaults`, `scratch_defaults` calling it, `OBLIGATION_LINE` and
  `OBLIGATION_OVERDUE` with their rows, and the key's entry in `docs/handbook/authoring-loops.md`.
  Each command's printing is criteria RIGGER OWED LISTS WHAT IS OWED, RIGGER PRIME COUNTS WHAT IS
  OWED and WATCH RAISES AN OVERDUE OBLIGATION's, NOT this one's.
- [ ] RIGGER OWED LISTS WHAT IS OWED: a periphery test drives the built binary over a temp
  project and proves `rigger owed` prints `nothing owed` alone over no store. After `rigger
  emit` of two obligations and a closer for one, it prints the open one through
  `obligations::line`, then the no-bound line. With `defaults.obligation_age_bound: 3600` it
  prints the bound line, and an obligation seeded past the bound through `insert_aged_rows` is
  marked OVERDUE. Over an unreadable workflow it prints the unreadable line. No `rigger owed`
  call changes the store's event count. A second test proves `SUBCOMMANDS` and `USAGE_TEXT` list
  `owed`. This criterion OWNS `cmd_owed`, `NOTHING_OWED`, `OWED_BOUND`, `OWED_NO_BOUND` and
  `OWED_BOUND_UNREADABLE` with their `observe::cmd_owed` rows, the `SUBCOMMANDS`, dispatch and
  `USAGE_TEXT` entries, and the re-rendered using-rigger pages. Prime's line is criterion RIGGER
  PRIME COUNTS WHAT IS OWED's, NOT this one's.
- [ ] NOT A PEER DECISION: a test over a log holding an obligation, a closer of it carrying no
  `owed`, a second obligation and its closer carrying `owed`, and two other decisions proves the
  `rigger_peers` reply (`peers_json` over `Sidecar::read`) lists the closer carrying no `owed`
  and the two decisions, with their LIVE/HISTORICAL labels unchanged, and no record carrying
  `owed`, while `Sidecar::logged_site` still resolves the first obligation's id. A periphery test
  proves `rigger prime` with `SPAWN_ENV` set, over a log holding an obligation and a decision,
  lists the decision and not the obligation. This criterion OWNS the sidecar drop, prime's
  decision-list drop, the `logged_site` doc and the `docs/architecture.md` paragraph. Prime's
  count line is criterion RIGGER PRIME COUNTS WHAT IS OWED's, NOT this one's.
- [ ] RIGGER PRIME COUNTS WHAT IS OWED: a periphery test proves `rigger prime` outside a run
  prints first `nothing owed` over no store and over a store with none open,
  `open obligations: 1 - rigger owed lists them` with no bound, and
  `open obligations: 1 (1 overdue) - rigger owed lists them` with one seeded past a declared
  bound, each followed by the in-force line. Over a store whose `events.db` is then overwritten
  with bytes that are not a database, as the poll-failure test in
  `tests/watchdog_cli_periphery.rs` overwrites it, prime's stdout is the in-force line alone, and
  it exits non-zero with stderr carrying `common::fixtures::NOT_A_DATABASE`. With `SPAWN_ENV`
  set, over a log holding no obligation, prime's stdout is the in-force line then the decisions
  block, as at the base. This criterion OWNS the count line and its read order, `inside_a_run`,
  prime's unchanged bytes inside a run, and `PRIME_OBLIGATIONS` and `PRIME_OBLIGATIONS_OVERDUE`
  with their rows. It also owns `NOTHING_OWED`'s prime row, the prime `USAGE_TEXT` entry and
  module doc, and the update of every test that reads prime's stdout by position (Code risks
  lists them). The sidecar drop and prime's decision-list drop are criterion NOT A PEER
  DECISION's, NOT this one's.
- [ ] WATCH RAISES AN OVERDUE OBLIGATION: a table-driven test proves `detect` raises one
  `ObligationOverdue` for each obligation past the bound, with its id as subject,
  `obligations::line` as detail and `OBLIGATION_OVERDUE_RESPONSE` as response. It raises none
  for one at the bound and none with no bound, and the signal sorts after `CiRed`. A periphery
  test proves `rigger watch --once` over a temp project whose log holds no `RunStarted` prints
  the `obligation overdue` line for an obligation seeded past a declared bound, and no such line
  with the key absent. The skill render test proves `skills/rigger-watch-a-run/SKILL.md` names
  the signal and its response. This criterion OWNS `Signal::ObligationOverdue`, the
  `WatchInputs` fields with their poll wiring, `current_of`, `OBLIGATION_OVERDUE_SIGNAL` and
  `OBLIGATION_OVERDUE_RESPONSE` with their rows, the `DocsContext` fact, the re-rendered skill,
  and every doc WATCH restates. Prime's overdue count is criterion RIGGER PRIME COUNTS WHAT IS
  OWED's, NOT this one's.

## Notes

**Corners decided above, collected:**

- Empty:
  - With no store, `rigger owed` prints `nothing owed` alone, prime prints `nothing owed` then
    today's lines, and watch prints `NO_RUN_RECORDED_LINE` as today.
  - With a store but no run, `read_run` reads every decision, so the fold sees all of them.
    `rigger watch` polls as it does today, since `detect` has no early return, and raises an
    overdue obligation. Criterion WATCH RAISES AN OVERDUE OBLIGATION's watch test seeds no
    `RunStarted`.
  - With no obligation, both commands print `nothing owed`.
- Repeated:
  - The same id emitted twice with `owed` updates the obligation. The newest fields win, and the
    age counts from the first record.
  - The same closer emitted twice: the second names an id no longer open, so it is an ordinary
    decision.
- Reverted: a restatement with `owed` after a close reopens the obligation, aged from the id's
  FIRST `owed` record, not from the reopen.
- Dropped:
  - A closer naming an id that is not open is an ordinary decision and opens or closes nothing.
  - An `owed` with unknown extra keys lands, and its extra keys are ignored.
  - An `owed` of `null` is no obligation, from any writer.
  - A `DecisionMade` that does not parse as `Decision` opens, restates and closes nothing.
- Concurrent:
  - Two emits are ordered by the log, and the fold is pure over log order.
  - A stamped emit judged against a read that an operator emit then overtakes is accepted, as
    the id step's read is.
- Crash-resume: nothing is held outside the log, and every reader refolds on each call.
- Cold start:
  - A log older than this spec carries no `owed`, so nothing is owed.
  - A workflow without the key prints the no-bound line.
- Existing data: an operator who restates a used decision id with `owed` passes, because the id
  step never refuses an unstamped emit. The record becomes an obligation aged from itself. Peers
  keep listing the id's earlier record, a decision that was made, since the drop is per record.
- Windows and macOS: the spec opens no file but the log and `.rigger/workflow.yml`, through the
  existing interfaces.

**Code risks, decided and recorded:**

- Prime's first line changes outside a run. Tests that read prime's stdout by position break
  deterministically, because `unfenced` strips every run marker. Criterion RIGGER PRIME COUNTS
  WHAT IS OWED updates them:
  - `prime_first_line` and its doc (`tests/common/cli.rs:275-277`), with its callers
    `assert_prime_names_the_shadowing_layer_states` (`:376-384`) and `tests/cli.rs:32617`,
    `:32750`;
  - `tests/cli.rs:32630-32650`, which reads prime's stdout through `out.lines()` directly;
  - the names `prime_first_line_names_the_instructions_in_force_on_the_absent_db_path`
    (`tests/cli.rs:32617`) and `..._on_the_recent_decisions_path` (`:32630`);
  - the three `.skip(1)` prime reads in `tests/one_shot_reads_periphery.rs` (`:453`, `:950`,
    `:1313`).

  `tests/store_resolution_cli.rs`, `tests/statusline_command_periphery.rs` and
  `tests/claude_code_spawn_config_periphery.rs` read prime by substring, by root-against-subdir
  equality, by hook text or by stderr, so they stand.
- The decision-list drop applies inside a run too, so a spawn's session start over a log holding
  obligations shows ten decisions that are not obligations.
- An obligation that carries `governs` reaches every prompt `graph_context` grounds on the files
  it governs, as a decision that governs them. Accepted, and the operator's emits carry no
  `governs` (Before launch).
- `rigger watch` over an unreadable workflow raises no obligation. `rigger owed` says why.

**Out of scope**, each a following spec:

- the hand-off obligation: a spec's `## Hand-off` section, `RunStarted.hand_off` and the
  conductor's write of it;
- the seat layer and the full session brief;
- the driver verdict, and everything about relaunch and status;
- acknowledged anomalies and `owed.signal`: `Owed` carries no `signal` field here, and the
  obligation step checks no signal;
- the step-lock take audit.

## Landing order

| Unit | Criteria | Files | After |
|---|---|---|---|
| U1 | AN OBLIGATION LANDS THROUGH THE EMIT CORE, ONLY THE OPERATOR WRITES THE LEDGER, THE OPEN FOLD, THE AGE BOUND MARKS OVERDUE | `crates/rigger-domain/src/obligations.rs` (new), `crates/rigger-domain/src/lib.rs`, `src/lib.rs` (its `pub use`), `crates/rigger-domain/src/config.rs`, `crates/rigger-domain/src/prompt_surface.rs`, `crates/rigger-graph-sqlite/src/contextgraph/mod.rs`, `crates/rigger-dash/src/mcpserver.rs` (tests), `src/cli/mod.rs` (`workflow_defaults`), `docs/handbook/authoring-loops.md` | - |
| U2 | RIGGER OWED LISTS WHAT IS OWED | `src/cli/observe.rs`, `src/main.rs`, `src/prompt_surface.rs`, `tests/cli.rs`, `skills/using-rigger/SKILL.md`, `docs/handbook/using-rigger.md` | U1 |
| U3 | NOT A PEER DECISION, RIGGER PRIME COUNTS WHAT IS OWED | `crates/rigger-driver/src/sidecar.rs`, `crates/rigger-dash/src/mcpserver.rs` (tests), `docs/architecture.md`, `src/cli/prime.rs`, `src/cli/relaunch.rs`, `src/prompt_surface.rs`, `src/main.rs`, `tests/common/cli.rs`, `tests/cli.rs`, `tests/one_shot_reads_periphery.rs` | U1, U2 |
| U4 | WATCH RAISES AN OVERDUE OBLIGATION | `crates/rigger-domain/src/watch.rs`, `crates/rigger-domain/src/run/read.rs`, `crates/rigger-domain/src/docs.rs`, `crates/rigger-domain/src/prompt_surface.rs`, `src/cli/mod.rs`, `src/cli/observe.rs` (the `cmd_watch` doc), `skills/rigger-watch-a-run/SKILL.md`, `tests/watchdog_cli_periphery.rs`, `tests/reset_derived_compaction_periphery.rs` (its `DocsContext` literal) | U1, U2 |

1. U1 first, alone.
2. U2 after U1, alone.
3. U3 and U4 side by side, after U2. They share no file.
   - U3 follows U2 because both edit `src/main.rs` (U2 the `owed` entries, U3 the prime entry,
     each its own texts' `CLASS_TABLE` rows), `src/prompt_surface.rs` and `tests/cli.rs`.
   - U4 follows U2 because both edit `src/cli/observe.rs` (U2 `cmd_owed`, U4 the `cmd_watch`
     doc).
   - U2 reaches `src/main.rs` through the `pub(crate) use observe::*` that `src/cli/mod.rs:70`
     already holds, and U2 and U3 call `workflow_defaults` as `super::workflow_defaults`.
   - U3 reaches `inside_a_run` by path. So after U1, `src/cli/mod.rs` is U4's alone.
   - U3's two criteria share `src/cli/prime.rs`, so they are one unit.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary, then run `rigger setup` in this repository.
   Between runs, set `defaults.obligation_age_bound` in `.rigger/workflow.yml`.
3. Then, from the operator's shell, move each open item of the list of what is owed, kept by
   hand outside the project, onto the log: one `rigger emit DecisionMade` per item, carrying
   `owed` and no `governs`.
