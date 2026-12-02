# 136 - the agent that plans a task chooses its model and effort

## Goal

A spawn runs at the model its persona file fixes, and nothing lets the agent that reads the task
choose:

- `build_args` (`crates/rigger-driver/src/driver/claude_code.rs:2212`) passes `--model` from
  `AgentDef::model_for_attempt` (`crates/rigger-domain/src/config.rs:1103`) at `:2223`, and the
  persona's single `fallback_model` at `:2224-2227`.
- The cli driver's `build_args` (`crates/rigger-driver/src/driver/cli.rs:292`) passes `--model`
  only (`:302-306`).
- No launch passes an effort. `AgentDef` (`config.rs:170`) has no effort field.
- The planner's proposal (`UnitProposed`, `crates/rigger-conductor/src/conductor.rs:3518`) and
  the adjudicator's verdict (`Adjudication`, `crates/rigger-domain/src/spawn.rs:446`) carry no
  model or effort.

The host offers two things rigger does not use:

- It lists the models it offers, with their efforts, in answer to an `initialize` control
  request.
- It walks an ordered `--fallback-model a,b` list of at most three models, announcing each
  step on its stream as `system/model_fallback`, which `read_stream` (`claude_code.rs:653`)
  passes over.

This spec makes the agent that reads the task choose:

- the planner states, inside each unit's `UnitProposed`, the models and effort each of the
  unit's agents runs at, with one sentence why;
- rigger gives the planner facts, the host's offered models, and one project-owned guidance
  file. Neither binds: no code checks a choice against the facts or the file;
- the conductor launches the choice. A model that is unavailable at launch falls to the next
  one in the list, inside the host;
- after a failed attempt, the adjudicator's reject may choose the next attempt's models and
  effort. When nobody says anything, the next attempt repeats the last one;
- a spawn with no planner above it runs at its persona's `model:` and `effort:`, or the host
  default;
- each launch's record says what it ran at, who chose it and why, and whether it fell.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Planner proposal (`UnitProposed`, `harvest_proposed`) | `conductor.rs:3518`, `:14308`; refine guard `:14462-14465`, add `:14716` | Carries `run_at`. A refine lays it over where it replaces `needs` (`:14472`). No new event type. |
| Plan gate hold (`with_gate_hold`) | `conductor.rs:14847` | Unchanged. It holds every proposed unit until the plan critique approves, so the plan stage's proposals reach the stage before its first spawn. |
| Per-attempt cascade (`model_ladder`, `model_for_attempt`) | `config.rs:184`, `:1103` | Kept for a persona. A chosen model clears the ladder on the overlaid copy (THE CHOICE). |
| Session fallback (`fallback_model`, `--fallback-model`) | `config.rs:195`, `claude_code.rs:2224-2227` | Carries the later entries of the chosen list (AN UNAVAILABLE CHOICE). |
| Persona parse (`parse_agent`, `parse_yaml_naming_unknown_keys`) | `config.rs:1427`, `:87` | Reads the new `effort:` key (THE LAUNCH). |
| Stage lookup of a spawn's persona (`stage_agent`) | `conductor.rs:6077` | Becomes the one lookup of the agent a unit spawn runs as, overlaid by the choice in force (THE CHOICE). |
| Unit agent listers (`Stage::own_agents`, `ReviewPanel::agent_ids`, `effective_review_panel`, `declared_test_author`, `first_seen`) | `config.rs:1152`, `:654`, `:1344`, `:957`, `:550` | Composed into `Workflow::unit_agent_ids` (THE CHOICE). |
| Failure record (`Adjudication::required`, `split_reject`, `ReviewOutcome`, `charge_failed_attempt`, `failed_body`, `UnitFailed`) | `spawn.rs:521-524`; `conductor.rs:6764`, `:1717`, `:8302`, `:2461`; `crates/rigger-domain/src/ledger.rs:866-882` | A reject's `run_at` reaches the one charge, which writes it on `UnitFailed`. The fold lays it over, as `kept` accumulates (THE NEXT ATTEMPT). |
| Run-wide live state seeded from the log (`compensation_feedback`) | `conductor.rs:4419`, seed `:3734-3752` | `rechosen` sits beside it and is seeded the same way (THE NEXT ATTEMPT). |
| Launch record (`SpawnLaunched`, `launch_as`, `record_launch`) | `crates/rigger-domain/src/progress.rs:161`; `claude_code.rs:344`; `progress_store.rs:48` | Gains what the launch ran at (THE RECORD). |
| Hold sighting (`LaunchId::model`, `sight`) | `claude_code.rs:274`, `:1260` | A fall sets it to the announced fallback, so a hold names the model that ran (AN UNAVAILABLE CHOICE). |
| Session-host start and bounded read (`SessionHost`, `printed`, `READ_BOUND`) | `crates/rigger-driver/src/claude_auth.rs:55`, `:151`; `crates/rigger-driver/src/claude_version.rs:30` | Carries the one facts read (THE FACTS). |
| Spawn host (`SpawnHost`, `resolve_spawn_host`) | `crates/rigger-domain/src/agent.rs:84`; `crates/rigger-driver/src/hooks.rs:88` | Carries the facts to the conductor. |
| Operator instruction layer (`.rigger/instructions/*.md`, `resolve_layers`) | `crates/rigger-domain/src/instructions.rs:115` | Carries the guidance file to every agent (THE GUIDANCE). |
| Scaffold write (`scaffold_project`, `write_if_absent`, `ScaffoldReport::wrote_instructions_readme`) | `src/cli/setup.rs:184`, `:1978`, `:101` | Writes the guidance file where it is absent, and reports it with a flag beside the README's. |
| Model hold (`AgentFailure::ModelNotFound`) | `agent.rs:668-671` | Unchanged. It is the spent list (AN UNAVAILABLE CHOICE). |
| Model stamps (`META_MODEL_ALIAS` through `agent_model`, `META_RESOLVED_MODEL`) | `conductor.rs:4837`; `spawn.rs:685` | The alias now reads the overlaid agent. The resolved model is unchanged. |
| Parked spawn request (`SpawnRequest`, `spawn_request`) | `spawn.rs:562`; `agent.rs:294` | Gains `fallback_model`, `effort` and `chosen_by` (THE RECORD). |
| Live progress line (`record_progress`) and result meta (`spawn_result_from`) | `claude_code.rs:1572`, `:2078` | Show and record a fall (THE RECORD). |
| Model drift monitor (`metrics::model_drift`) | `crates/rigger-domain/src/metrics.rs:1432` | Unchanged. The init line names the first model of the list, so a fall never reads as drift. |
| Definition pin (`definition_hash`) | `crates/rigger-config-files/src/config_store.rs:165` | Already folds `.rigger/instructions/*.md`, so the guidance file is pinned with no new code. |

**THE CHOICE, decided here.**

- `RunAt` (`run_at.rs`, its own domain module, which `config.rs`, `spawn.rs` and `ledger.rs`
  each import, so no two of them import each other) is `{models: Vec<String>, effort: String,
  why: String, by: String}`, with serde derives for the `UnitFailed` body. `RunAtMap` is a
  newtype over `BTreeMap<String, RunAt>` keyed by agent id, so `lay_over` is its own method.
- `RunAt::read_map(value, by)` reads a JSON object of agent id to entry. It keeps an entry
  whose `models` is an array of strings, empties skipped, or whose `effort` is a non-empty
  string. It forces `by`, and drops any other shape without a refusal. The plan critique shows
  what was taken (THE CRITIQUE SEES THE CHOICE).
- `RunAtMap::lay_over(&mut self, later)` replaces each id `later` holds and keeps every other
  id. A `{}` changes nothing. A restatement wins, so a repeat or a revert is a restatement.
- `Stage::run_at: RunAtMap` is `#[serde(skip)]`. `Stage` denies unknown keys (`config.rs:974`),
  so a workflow cannot author it. The harvest rebuilds it from the log.
- `harvest_proposed` reads `UnitProposed::run_at` (`#[serde(default)] serde_json::Value`)
  through `read_map(.., by)`:
  - `by` is the event's `META_SPAWN` stamp, the emitting spawn's id (`<unit>/<role>#<attempt>`,
    `crates/rigger-domain/src/spawn.rs:277`), which the harvest already reads for the episode
    (`conductor.rs:14406`). Where the event holds no stamp, `by` is `proposal`. It is read from
    the event's meta, never from `u.episode`, which falls back to the payload's own field, so
    no payload names its chooser. The stamp names a spawn, not an agent id: a planner's is its
    plan stage's spawn (`plan/implementer#0`, or `plan/replan#<n>` for a re-plan) and a unit
    writer's is `<unit>/implementer#<attempt>`. No code resolves it to an agent id;
  - the add path sets it on the stage it inserts (`conductor.rs:14716`);
  - the refine path lays it over the stage's beside `existing.needs = refined_needs`
    (`:14472`), under the existing guard (`:14462-14465`): a unit proposed, not integrated and
    not terminal.
  - The harvest runs between waves (`:4118`) and at a run's start (`:3984`), never inside a
    wave. A refine reaching a started unit is read from the unit's next entry, never by an
    attempt loop already running.
- The plan protocol teaches the field: `PLAN_UNIT_PROPOSED` gains `run_at` in its data shape,
  and `REPLAN_ID_CONTRACT` says a refine also lays its `run_at` over.
- `Workflow::unit_agent_ids(&Stage)` lists, in order and without repeats (`first_seen`), the
  agents a unit built from a template stage runs: `Stage::own_agents`, then
  `effective_review_panel(st).agent_ids()`, which names the lenses, the adversary and the
  adjudicator, then `defaults.declared_test_author()`. `render_plan_protocol` states these ids
  through `PLAN_UNIT_AGENTS`. An id the planner names that no spawn of the unit uses is never
  looked up, so nothing validates it.
- `AgentDef::running_at(&self, choice: &RunAt, attempt) -> AgentDef` returns a copy:
  - when `models` is non-empty: `model` is `models[0]`, `model_ladder` is cleared, and
    `fallback_model` joins with `,` at most `FALLBACK_PLACES` entries (3, the host's cap,
    Notes), skipping empties and comparing no string: `models[1..]` in order, up to the places
    left once one is kept for the persona's `model_for_attempt(attempt)` where that is
    non-empty; then that model; then the persona's `fallback_model` where a place is left;
  - when `effort` is non-empty: `effort` is the choice's;
  - `chooser` is `"<by>: <why>"`.
- `stage_agent(st, role, agent_id, attempt) -> Result<AgentDef, Error>` returns the persona
  overlaid by the choice in force for `agent_id`: `st.run_at` with the unit's `rechosen` entry
  laid over it (THE NEXT ATTEMPT). Where neither holds the id, it returns the persona
  unchanged. Every unit spawn reads its agent through it, at each lookup. The spawn sites are
  listed in the Notes.
- One agent id in two roles of a unit (a lens that is also the test author) runs at one choice.

**THE CRITIQUE SEES THE CHOICE.** `DAG_UNIT_ROW` gains `run_at=[{choice}]`, filled through
`DAG_CHOICE` (`{agent}: {models} at {effort} ("{why}")`, entries joined by `; `) or
`DAG_NO_CHOICE` where the stage holds none. Decided: the plan-critique panel sees the choice
and may note a missing or poor one in a finding. It never rejects a plan for one, so the
adjudicator's judging rule and the DAG critique texts that state it are unchanged. No code
judges a choice.

**THE FACTS, decided here.** The facts are what let the guidance name no model as a rule: the
agent chooses from what the host states now.

- `crates/rigger-driver/src/claude_models.rs` holds `read(host, bound) -> Result<Vec<HostModel>,
  String>` and a pure `parse(printed)`. It is exported beside `claude_version` in
  `crates/rigger-driver/src/lib.rs` and re-exported in `src/lib.rs`, as `claude_version` is.
  - The line `{"type":"control_request","request_id":"r1","request":{"subtype":"initialize"}}`
    is written on the child's stdin through `printed`, which gains an `input: Option<&str>`.
    `None` keeps today's null stdin, and both existing callers (`claude_auth.rs:143`,
    `claude_version.rs:37`) pass it. `Some` pipes the stdin, writes the line and closes it: the
    host answers and exits on that close, and a stdin left open would hold the read to the
    bound. `printed`'s doc ("The child reads no input") changes to match.
  - The argv is `-p --input-format stream-json --output-format stream-json --verbose --tools ""
    --strict-mcp-config --settings {"disableAllHooks":true} --no-session-persistence`.
- `parse` reads the `control_response` line's `response.response.models[]`. It keeps only
  `value`, `description` and `supportedEffortLevels`, with null read as empty. Every other
  field of the answer carries account data: it is dropped unread, and no error quotes the
  answer.
- `HostModel {value, description, efforts}` lives in `agent.rs`. `SpawnHost` gains
  `offered: Option<Vec<HostModel>>`. `resolve_spawn_host`, the one production literal the
  `spawn_host_literals` rule admits (`src/cli/setup.rs:6901`), sets `None`.
- `rigger run` makes its `spawn_host` binding (`src/cli/run.rs:1083`) mutable and sets
  `spawn_host.offered = claude_models::read(&host, READ_BOUND).ok()`, reading the host built at
  `:988`. The `SpawnHost` doc then says this one field is set after the resolution, by the run
  command.
- The bound is `READ_BOUND` (5 s, `claude_version.rs:30`), the bound the version read already
  uses on the same host binary. The read measured 0.83 s on the installed host, with no model
  call.
- `host_models_block(offered)` renders `HOST_MODELS_LEAD` and one `HOST_MODEL_ROW` per model
  (`HOST_MODEL_NO_EFFORTS` for an empty effort list). It renders `HOST_MODELS_UNKNOWN` for
  `None`. The plan protocol and the adjudicator prompt both carry it.
- A failed read never refuses: the run proceeds and the planner is told the list is unknown.

**THE GUIDANCE, decided here.** One project file, `.rigger/instructions/choosing-a-model.md`.
It enters every agent's system prompt through the operator instruction layer, which appends
every operator file after the built-ins, so no README lists it. `scaffold_project` writes it
where it is absent, and `rigger setup` writes it into an existing project the same way. The
binary's copy is this repository's file, embedded through `include_str!` as `HELPER_AGENTS`
embeds the helper files (`crates/rigger-driver/src/hooks.rs:63`). No code reads its words. Its
text:

```markdown
# Choosing a model and effort

The planner chooses, for each unit, the models and effort each of the unit's agents runs at,
and says why in one sentence. After a rejected attempt the adjudicator may choose again for the
next one. Rigger reads none of this file: it is advice to the agent that chooses, and this
project may rewrite it.

- Judging (planning, reviewing, adjudicating) wants the strongest reasoning the host offers.
- Routine writing suits a mid model at high effort.
- Reading and lookups suit the small model.
- A small model never judges.
- When the strongest model is unavailable, use the next strongest at its highest effort.

List more than one model when a unit should not wait on one. The first is tried first, and each
later one runs when the one before it is unavailable. One effort applies to the list.
The host tries at most three models after the first. Rigger keeps one of those places for the
agent's own configured model, as the last resort, so at most three of your models are tried
ahead of it and any you list after them are not tried.

After a failed attempt, choose from the failure's evidence. A defect of reasoning wants a
stronger model or a higher effort; a mechanical miss rarely does. Say nothing to keep the last
choice.

For example, where a host's strongest model is `opus`, its mid model `sonnet` and its small
model `haiku`: a reviewer at `opus` with high effort, and a routine change at `sonnet` with high
effort with `opus` listed after it. These names are examples. Choose from the models the host
states.
```

**THE LAUNCH, decided here.**

- `AgentDef` gains `#[serde(default, deserialize_with = "effort_text")] pub effort: String`,
  read by `parse_agent`. `effort_text` (`config.rs`, beside `AgentDef`) reads a
  `serde_yaml::Value`:
  - a string as written, a number or a boolean as its printed text, and a tagged value as the
    value it tags;
  - a null as empty, as an absent key reads;
  - a sequence or a mapping as empty, so no value of `effort:` fails a persona's load.
- An ignored `effort:` value is not reported, as an unknown persona key is not: no `rigger
  validate` advisory names a persona key rigger ignores, and `AgentDef` admits unknown keys
  (`config.rs:161-168`). A doubled `effort:` key fails the load, as a doubled `model:` key does
  today (serde's duplicate-field refusal). A persona that already carries a scalar `effort:` now
  launches with it.
- `model_args` moves from `claude_code.rs:2183` to sit beside `spawn_config_args`
  (`crates/rigger-driver/src/driver/mod.rs:396`), with a new `effort_args`. Each emits its flag
  and value, or nothing for an empty value.
- The headless `build_args` emits `model_args`, its existing `--fallback-model` and
  `effort_args`.
- The cli driver's `build_args` emits `model_args` (replacing `cli.rs:302-306`) and
  `effort_args`. It passes no `--fallback-model`, as today: it serves only the canary and does
  not read the stream, so a fall there would score a tier at a model nobody recorded.
- `canary_args`, the hold probe (`claude_code.rs:1876`), keeps `model_args` alone.
- `AgentDef` gains `#[serde(skip)] chooser: String`. `chosen_by()` returns `chooser`, else
  `persona` when the persona states a model, ladder or effort, else `host default`.
- `SpawnRequest` gains `fallback_model`, `effort` and `chosen_by`, each `#[serde(default,
  skip_serializing_if = "String::is_empty")]`. `spawn_request` copies them from the agent.

**AN UNAVAILABLE CHOICE, decided here: the host walks an ordered list.**

- Candidate (a), chosen: the chosen `models` launch as `--model models[0] --fallback-model
  <the list `running_at` joins>` (THE CHOICE). The host tries each in order when the one
  before is unavailable. It reports each step as `system/model_fallback` with
  `trigger: model_not_found`. When the list is spent, it ends with `error: model_not_found`
  and exit 1. That is today's `AgentFailure::ModelNotFound` hold, whose fix line
  (`agent.rs:668-671`) stays true: the persona's own model always holds a place in the list,
  so a spent list means that model failed too. A persona with no model ends the list at the
  choice. The operator then gives it one.
  - The host keeps three fallback entries and ignores the rest (Notes). `FALLBACK_PLACES`
    (`config.rs`, beside `running_at`) is that count, with the measurement in its doc. A chosen
    model past the places is not passed. The launch's record names the list that was passed
    (THE RECORD), and the guidance tells the chooser the count.
  - A fall moves the hold's model: the `(system, model_fallback)` arm of `read_stream` sets
    the launch's `LaunchId::model` to the announced `fallback_model`. Its one reader is `sight`
    (`claude_code.rs:1260`), so a hold sighted after a fall names the model that ran, and the
    hold probe asks that model. `canary_args` is unchanged.
  - This covers a model the host stopped offering and a mistyped name. Whether it covers a
    busy model is unverified (Notes); where the host waits on a busy model, the spawn waits.
  - It needs no validation or matching rule in rigger, so no string is compared.
- Candidate (b), rejected: checking each chosen model against the facts at the harvest. It is a
  refusal and a matching rule, the facts' entitlement filtering is unverified, and it gives no
  cover for a model that is unavailable at launch.
- The persona's model follows the choice in the list, so the project's stated default is the
  last resort before a hold. It runs only once every chosen model was unavailable.

**THE NEXT ATTEMPT, decided here: the judge of the failure chooses.**

- Candidate (a), chosen: the adjudicator's reject verdict line may carry
  `"run_at":{"<agent id>":{"models":[..],"effort":"..","why":".."}}`.
  - `Adjudication::parse` reads it through `RunAt::read_map(.., "adjudicator")` into
    `Adjudication::run_at`, beside `required` (`spawn.rs:521-524`).
  - The reject's map travels to the one charge and nowhere else: `split_reject`
    (`conductor.rs:6764`) returns it, `ReviewOutcome` (`:1717`) carries it out of `review_unit`
    (`:6494`), and the attempt loop hands it to `charge_failed_attempt` (`:8302`) at its call
    (`:8274`). No other `UnitFailed` writer passes a map.
  - `charge_failed_attempt` is the one writer of a re-choice. In one call it writes the map as
    `run_at` on the `UnitFailed` body (`failed_body`, `:2461`, omitted when empty) and lays it
    over the unit's entry in `rechosen`, so the log and the live state cannot differ.
  - `rechosen` is a `Mutex<HashMap<String, RunAtMap>>` on `RunCtx`, keyed by unit, beside
    `compensation_feedback` (`:4419`). `drive` seeds it from the ledger's `Unit::run_at`, as it
    seeds `compensation_feedback` (`:3734-3752`). Nothing clears an entry: not
    `drain_compensations`, not a `UnitResumed`, not an approval.
  - The ledger fold (`ledger.rs:866-882`) lays each `UnitFailed`'s `run_at` over
    `Unit::run_at`, as `kept` accumulates (`:877-881`). A body with no map changes nothing. So
    the writers that pass none keep the choice: a compensation revert (`:5047`), the resumed
    Reviewed path's red gates (`:7464`, `:7494`), refused work (`:8382`), a speculation loss
    and its lane breaks (`:9045`, `:9092`), the standalone review loop (`:9557`) and the
    plan-critique gate (`:10726`).
  - The choice in force for a unit is its stage's planned `run_at` with its `rechosen` entry
    laid over it. `stage_agent` is the one reader and reads it at each lookup (THE CHOICE).
    `PriorFailure`, `OpenAttempt` and `logged_prior_failure` hold none of it, so no attempt
    count gates it. Every later spawn of the unit runs at it: a later attempt, a compensated
    unit's re-entry, a speculation re-entry, and the conflict resolution of a resumed approved
    merge (`:7472`).
  - Decided: an adjudicator's entry for an agent wins over the planner's for that agent, a
    later refine included, because the judge of the failure saw its evidence. A refine still
    moves the agents no reject named.
- Candidate (b), prohibited: a compiled ladder.
- Candidate (c), rejected: a re-plan per failure. It is one more spawn per failure, and the
  planner never saw the failure's evidence.
- The re-plan after a plan-critique reject (`re_plan`, `conductor.rs:10350`) runs before any
  unit starts, so the planner's re-emitted `run_at` reaches the units through the harvest.
- Silence repeats, by construction: a red gate, a crash, a compensation, an operator's resume
  and a reject naming no `run_at` write no map, so the choice in force stands. An infra-fault
  reject's map is not taken: its branch `continue`s before the charge (`:8251-8269`). A
  speculation lane's reject is not taken either, as its `required` is not: `LostLanes`
  (`:1810-1895`) gathers neither.
- `adjudicator_contract` (`conductor.rs:15395`) gains `told: Option<ChoiceTold>`, where
  `ChoiceTold` is `(&RunAtMap, &[String], Option<&[HostModel]>)`: the choice in force, the
  agent ids a `run_at` keys by, and the host's list. It is threaded through `run_adjudicator`
  (`:10230`, its one call `:10258`). For `Some` it adds:
  - `NEXT_PROTOCOL`, the optional `run_at` on a reject;
  - `CHOICE_THIS_ATTEMPT`, the attempt's map rendered through `DAG_CHOICE`, or `DAG_NO_CHOICE`;
  - the facts block.

  `review_unit` (`:6643`) passes `Some` with the unit's choice in force and the unit's agent
  ids, and `None` for a speculation lane's adjudicator, whose reject no attempt takes. The
  standalone review loop (`run_fan_out_review_loop`, `:9374`, call `:9449`) passes `None`,
  since nothing carries its verdict into a next attempt. The plan-critique adjudicator spawns
  through `run_reviewer` with the DAG critique prompt (`plan_critique_loop`, `:10520`), so it
  never sees the protocol.

**SPAWNS NO PLANNER CHOOSES FOR.** The plan-stage planner, `re_plan`, the plan critique, the
standalone review loop's tiers, `rigger critique` and the helpers run at their persona's
`model:`, `model_ladder`, `fallback_model` and `effort:`, or the host default. The canary runs
its tiers' personas the same way but passes no `fallback_model`, and a `rigger canary --model`
pin replaces a tier's model. A plan, gate or authored review stage holds an empty `run_at`, so
`stage_agent` returns the persona there with no special case. `re_plan`'s lookup
(`conductor.rs:10357`) stays a persona lookup. Helpers keep the `model:` their files declare.

**THE RECORD, decided here.**

- Every headless spawn parks a `SpawnRequest` naming `model`, `fallback_model`, `effort` and
  `chosen_by`. `chosen_by` is `<spawn id>: <why>` or `proposal: <why>` for a choice the
  harvest read (THE CHOICE), `adjudicator: <why>`, `persona` or `host default`.
- The record of what ran is the launch's. `SpawnLaunched` (`progress.rs:161`) gains `model`,
  `fallback_model`, `effort` and `chosen_by`, each `#[serde(default, skip_serializing_if =
  "String::is_empty")]`. `launch_as` (`claude_code.rs:344`) fills them on the opening record
  from the agent it launches; a closing record leaves them empty. A spawn id is parked once
  (`read_or_park`, `replay.rs:193-212`), so its `SpawnRequest` says what was chosen when it
  was parked. A re-launch of that id after the choice or the persona changed writes a new
  `SpawnLaunched` at the next ordinal with the values that ran.
- `META_MODEL_ALIAS` reads the overlaid agent, because `agent_model` (`conductor.rs:4837`)
  gains the stage and reads through `stage_agent`. Its callers each hold the stage they stamp.
- A fall:
  - the first `system/model_fallback` line of a spawn writes one live progress line through
    `record_progress` (`fell from <original_model> to <fallback_model> (<trigger>)`), the line
    `rigger watch` and the dash show;
  - every later one updates the recorded fallback;
  - `META_MODEL_FELL`, beside `META_RESOLVED_MODEL` (`spawn.rs:685`), is written by
    `spawn_result_from` on the spawn's result meta. It names the last fallback the host
    announced, and is absent when nothing fell;
  - `META_RESOLVED_MODEL` keeps the init line's model.

**WHERE A RULE IS STILL NEEDED, and why prose is not enough.** Each is a mechanism an agent
reading a sentence cannot perform:

- the `run_at` shape read, because a launch needs strings;
- the harvest fold, because a resume must refold the same choice from the log;
- the overlay and its fallback join, because the host takes one argv;
- the charge's write and its fold, because a later process re-enters the unit from the log;
- the fall reader, because only code reads the host's stream;
- the facts read, because only code asks the host.

Everything else is prose an agent reads: the guidance, the plan critique's note on a choice,
and the adjudicator's judgment of the next attempt.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate).
- Both feature lanes green (default features and `--no-default-features`). A new item in
  `config.rs` that only store-gated code calls (`Workflow::unit_agent_ids` is one) carries the
  `cfg_attr` dead-code allowance `effective_review_panel` carries (`config.rs:1343`).
- No new event type. `run_at` rides on `UnitProposed`, the adjudicator's verdict line and
  `UnitFailed`. The record rides on `SpawnRequest`, each launch's `SpawnLaunched`,
  `SpawnResult` meta and the progress line.
- Agnostic: no code compares, orders or interprets a model or effort string. A string reaches
  the host as written, or is shown as written.
- No new code names a model. The guidance file's example and test fixtures are the only new
  places a model alias appears.
- Every new prompt text is a `pub const` in `crates/rigger-conductor/src/prompt_surface.rs`
  with a `CONTRACT:` or `FRAMING:` doc tag and a `prompt_groups` row (`prompt_surface.rs:547`),
  and passes `no_registered_text_spells_a_prescription_phrase_or_a_language_marker`
  (`src/cli/setup.rs:5954`).
- Language-agnostic: the guidance file and every new prompt text name no language. The guidance
  file joins the texts `the_scaffold_a_project_gets_with_no_template_root_names_no_language`
  (`src/cli/setup.rs:5873`) reads, so the existing marker rule checks it.
- OS-agnostic: the facts read starts the host through `SessionHost::command_in` and reads it
  through `ReapedChild`, as every host read already does.
- The facts read is bounded by `READ_BOUND`, and its failure never refuses a run.
- `MIN_HOST_VERSION` stays 2.1.139 (`hooks.rs:301`).

## Done when

- [ ] THE PLANNER STATES EACH AGENT'S CHOICE: a table-driven test proves `harvest_proposed`
  sets a proposal's `run_at` on its unit's `Stage::run_at` and lays a refine's over it per
  agent id, keeping an omitted id's entry. Its rows are an add, a refine restating one id, a
  refine with no `run_at`, a refine of a started unit (taken), a refine of an integrated unit
  (not taken), a malformed entry (dropped) and a resume refolding the log. A second test proves
  `render_plan_protocol` lists `Workflow::unit_agent_ids` through `PLAN_UNIT_AGENTS`. A third
  proves `build_dag_critique_prompt` renders each unit's choice through `DAG_CHOICE`, or
  `DAG_NO_CHOICE` for a stage with none. This criterion OWNS `RunAt` with `read_map`,
  `RunAtMap` with `lay_over`, `Stage::run_at`, `Workflow::unit_agent_ids` and
  `UnitProposed::run_at` with its harvest. It OWNS the `PLAN_UNIT_PROPOSED`,
  `PLAN_UNIT_AGENTS`, `DAG_UNIT_ROW`, `DAG_CHOICE`, `DAG_NO_CHOICE` and `REPLAN_ID_CONTRACT`
  texts with their `prompt_groups` rows, and the prompt sweep's agent-ids row. The facts block
  is criterion THE HOST'S MODELS ARE STATED AS FACTS's, NOT this one's.
- [ ] THE HOST'S MODELS ARE STATED AS FACTS: a table-driven test proves `claude_models::parse`
  reads each offered model's `value`, `description` and effort list from a host's `initialize`
  answer, a null effort list as empty. Its rows are a full answer, a null list, an answer with
  no `models` (an error) and an answer whose other fields carry account text. No output of a
  row carries that text. A unix-only test runs `claude_models::read` against a stand-in host
  that prints a canned answer to the line it is sent, as `claude_version`'s test does. A third
  test proves `render_plan_protocol` carries `host_models_block`: one `HOST_MODEL_ROW` per
  offered model, or `HOST_MODELS_UNKNOWN` when `SpawnHost::offered` is `None`. This criterion
  OWNS `crates/rigger-driver/src/claude_models.rs` with its two exports, `HostModel`,
  `SpawnHost::offered` with its doc and every `SpawnHost` literal's new field, the `input`
  parameter of `printed`, the read in `src/cli/run.rs`, and `host_models_block` with its four
  texts, their `prompt_groups` rows and the prompt sweep's offered-models row. The adjudicator
  prompt's use of the block is criterion
  THE JUDGE CHOOSES THE NEXT ATTEMPT's, NOT this one's.
- [ ] THE GUIDANCE IS A PROJECT FILE: a test proves `scaffold_project` writes
  `.rigger/instructions/choosing-a-model.md` where the file is absent, compared on the bytes of
  this repository's copy. It keeps an existing one unchanged and reports the write. A second
  test proves `rigger instructions` lists the file in the operator layer of a scaffolded
  project. This criterion OWNS `.rigger/instructions/choosing-a-model.md` with the text in THE
  GUIDANCE, the `include_str!` constant and the write in `src/cli/setup.rs`, its
  `ScaffoldReport` field and report line, and the file's place among the texts
  `the_scaffold_a_project_gets_with_no_template_root_names_no_language` reads, with that test's
  file count. The prompt texts that name `run_at` are criteria THE PLANNER STATES EACH AGENT'S
  CHOICE's and THE JUDGE CHOOSES THE NEXT ATTEMPT's, NOT this one's.
- [ ] EACH LAUNCH PASSES ITS MODELS AND EFFORT: a table-driven test proves the agent a driver
  is given decides `--model`, `--fallback-model` and `--effort` in both drivers' `build_args`,
  and `spawn_request`'s `model`, `fallback_model`, `effort` and `chosen_by`. Each is omitted
  when its value is empty, and the cli driver passes no `--fallback-model`. A second test
  proves a parked request written without the three new fields reads them as empty. A third
  proves `parse_agent` reads a persona's `effort:`, with rows for an absent key, a string, a
  number (its printed text) and a sequence (empty, the load succeeds). A fourth proves
  `launch_as` writes the launched agent's four values on the opening `SpawnLaunched`, and that
  a record written without them reads them as empty. This criterion OWNS the four
  `SpawnLaunched` fields with their write in `launch_as`, `AgentDef::effort` with its parse,
  `model_args` and `effort_args` in `crates/rigger-driver/src/driver/mod.rs`, both
  `build_args`, `AgentDef::chooser`, `AgentDef::chosen_by` and the three `SpawnRequest` fields
  with their copy in `spawn_request`. Setting `chooser` is criterion A UNIT'S SPAWN RUNS AT THE
  CHOICE IN FORCE's, NOT this one's.
- [ ] A UNIT'S SPAWN RUNS AT THE CHOICE IN FORCE: a table-driven test proves `stage_agent`
  returns the persona overlaid by its stage's `run_at` entry for that agent id, or the persona
  unchanged where the stage holds none. Its rows cover models only, effort only, both, a
  persona with a ladder at a later attempt, a persona with no model, and a chosen list longer
  than `FALLBACK_PLACES` allows (the persona's model keeps its place and the later chosen
  models are not passed; with no persona model, three chosen models are). A second test drives
  `conductor::run` through a recording driver and proves each row of the Notes' site table
  whose lookup is `stage_agent` launches the overlaid agent of the stage that row names,
  compared on its `model`, `fallback_model`, `effort` and `chooser`. It also proves the plan
  stage launches the planner persona unchanged. This criterion OWNS `AgentDef::running_at`
  with `FALLBACK_PLACES`,
  `stage_agent`'s new signature and its routing of `conductor.rs:7617`, `:8582`, `:9861` and
  `:13108`, and `agent_model` reading through it.
  `rechosen` and its lay-over inside `stage_agent` are criterion THE JUDGE CHOOSES THE NEXT
  ATTEMPT's, NOT this one's.
- [ ] THE JUDGE CHOOSES THE NEXT ATTEMPT: a table-driven test proves an adjudicator reject's
  `run_at` decides what every later spawn of its unit runs at until a later reject states
  another, live and on a resume. Its rows are a reject with a choice, a red gate after it (the
  choice repeats), a reject with none (the choice repeats), a second reject restating one id,
  an infra-fault reject naming a choice (not taken), a compensation revert after a choice (the
  re-entry repeats it, in the same process and on a resume), a resume whose latest
  `UnitFailed` carries no map after an earlier one that did (the choice repeats) and a resumed
  approved merge whose conflict resolution runs at the choice. A second test proves `Adjudication::parse` reads `run_at` and
  reads a line without it as empty. A third proves `adjudicator_contract` renders
  `NEXT_PROTOCOL`, `CHOICE_THIS_ATTEMPT` and the facts block when given a choice, and none of
  them without one. This criterion OWNS `Adjudication::run_at`, its way through `split_reject`
  and `ReviewOutcome` to `charge_failed_attempt`, `run_at` on the `UnitFailed` body with its
  lay-over fold into `Unit::run_at`, and `rechosen` with its seed in `drive` and its lay-over
  inside `stage_agent`. It OWNS the choice parameter of
  `adjudicator_contract` and `run_adjudicator`, and the `NEXT_PROTOCOL` and
  `CHOICE_THIS_ATTEMPT` texts with their `prompt_groups` rows and the prompt sweep's choice
  row. The facts block's texts are
  criterion THE HOST'S MODELS ARE STATED AS FACTS's, NOT this one's.
- [ ] A FALL IS RECORDED AND SHOWN ONCE: a table-driven test proves the headless driver turns a
  stream's `model_fallback` lines into one progress line and one `META_MODEL_FELL` value on the
  spawn's result, neither written when nothing fell. Its rows are no fall, one fall, two falls
  (one progress line, the last fallback recorded), a hold sighted after a fall (the sighting
  names the fallback model) and a spent list ending in `model_not_found`, which records no
  result and classifies as `ModelNotFound`. This criterion OWNS the `(system, model_fallback)`
  arm of `read_stream` with its `LaunchId::model` assignment, `META_MODEL_FELL` in
  `crates/rigger-domain/src/spawn.rs` and its write in `spawn_result_from`. The argv that
  carries the list is criterion EACH LAUNCH PASSES ITS MODELS AND EFFORT's, NOT this one's.
- [ ] THE HANDBOOK DESCRIBES THE CHOICE: `docs/handbook/authoring-agents.md` says the planner
  and the adjudicator choose each unit spawn's model and effort from the guidance file and the
  host's list, and that a persona's `model:` and `effort:` are the default. Verified by a
  reviewer reading the frontmatter table and the model section against THE CHOICE. This
  criterion OWNS that file's `model` row (`:25`), a new `effort` row, the "Model tiering"
  section (`:33-43`) and the two "five frontmatter fields" sentences (`:105`, `:113`), which
  name model aliases only as examples. The guidance file's text is criterion THE GUIDANCE IS A
  PROJECT FILE's, NOT this one's.

## Notes

**Where each spawn's agent comes from** (the table criterion A UNIT'S SPAWN RUNS AT THE CHOICE
IN FORCE tests against). The builder verifies each row against the code.

| Site | Lookup | Runs at |
|---|---|---|
| implementer, `run_single_stage` (`conductor.rs:7297`, lookup `:7617`) | `stage_agent` (routed here) | the unit's choice in force |
| reviewers through `reviewer_spawn_opts` (`:6099`, lookup `:6124`) | `stage_agent` | the unit's choice in force |
| test author (`:7021`) | `stage_agent` | the unit's choice in force |
| adjudicator, `review_unit` (`:6494`) calling `run_adjudicator` (`:6643`), which spawns through `run_reviewer` | `stage_agent` through `:9861` | the unit's choice in force |
| `run_reviewer` (`:9830`, lookup `:9861`) | `stage_agent` (routed here) | the stage it is given; empty for a gate or authored review stage, so the persona |
| speculation lanes, `run_speculation` (`:8567`, lookup `:8582`), entered outside the attempt loop (`:5878`) | `stage_agent` (routed here) | the unit's choice in force |
| conflict resolution, `spawn_conflict_resolution_implementer` (`:13098`, lookup `:13108`) | `stage_agent` (routed here) | the unit's choice in force, from each caller: the loop (`:8183`, the caller the test drives), a resumed merge (`:7472`) and a speculation winner (`:8924`) |
| plan-stage planner | its stage's lookup | the persona (a plan stage holds no `run_at`) |
| `re_plan` (`:10350`, lookup `:10357`) | persona lookup, unchanged | the persona |
| plan critique, `plan_critique_loop` (`:10520`), where the workflow has a plan-critique gate | `run_reviewer` on the gate stage | the persona |
| standalone review loop, `run_fan_out_review_loop` (`:9374`) | `run_reviewer` on its stage | the persona |
| `rigger critique` (`src/cli/critique.rs`) | persona | the persona |
| canary (`run_canary`, cli driver) | persona after model pins | the persona |
| helpers (`HELPER_AGENTS`) | their files | their files' `model:` |

**`SpawnHost` literals that gain `offered`** (criterion THE HOST'S MODELS ARE STATED AS FACTS):
`hooks.rs:88` (production, `None`), and the test literals at `hooks.rs:1289`,
`crates/rigger-driver/src/driver/mod.rs:582`, `crates/rigger-driver/src/driver/cli.rs:1210`,
`crates/rigger-conductor/src/canary_store.rs:2350`, `tests/common/fixtures/spawn.rs:33` and
`tests/plan_stage_commit_landing_periphery.rs:699`. `SpawnHost` derives no `Default`, so each
names the field.

**The prompt sweep.** The sweep's rows (`conductor.rs:61667-61695`) render
`render_plan_protocol` and `adjudicator_contract` against their texts. Each criterion that adds
a parameter passes its empty value in the existing rows and adds one row that fills it: agent
ids, offered models, a choice. So every new text is swept. The other callers of
`render_plan_protocol` are `:13224` (production) and a test at `:23908`.

**Corners decided above, collected:**

- **Empty**: no `run_at` anywhere. Every spawn runs at its persona, as today, and the record
  says `persona` or `host default`.
- **Repeated**: the same proposal twice lays the same entries over, and a later restatement
  wins.
- **Reverted**: a revert is a restatement, before the unit starts by the planner or after a
  failure by the adjudicator.
- **DROPPED**:
  - a refine or a reject that omits an id keeps that id's entry;
  - a malformed entry is dropped from the read and shows as no choice in the plan critique;
  - an infra-fault reject's map is dropped: it never reaches the charge;
  - a chosen model past the fallback places is not passed, and the launch's record names the
    list that was;
  - the standalone review loop's verdict carries no map, since no next attempt reads one;
  - a speculation lane's reject carries none, as it carries no `required` (`conductor.rs:8889`);
  - a workflow stage that authors `run_at` fails its load as an unknown key.
- **Concurrent**:
  - one agent id in two roles shares one choice, and the lanes of a speculation group share the
    unit's choice in force. The model hold stays run-wide;
  - the emit surface admits `UnitProposed` from any spawn (`EMITTABLE_TYPES`,
    `crates/rigger-dash/src/mcpserver.rs:803`). A refine of a started unit is taken at the next
    harvest, as it moves `needs` today, and reaches the unit's next entry. It is recorded under
    the emitting spawn's id (THE CHOICE), so the record names who chose. An adjudicator's entry for the same
    id still wins, since `rechosen` is laid over the stage's map. Decided: no check of the
    emitter.
- **Crash-resume**: the harvest at the run's start refolds `run_at` from the log, so a resume
  reads every refine logged before the crash at the unit's re-entry, which is its next entry.
  `drive` seeds `rechosen` from the fold, which laid every `UnitFailed`'s map over the ones
  before it, so a later failure with no map erases nothing. A spawn id re-launched at a changed
  choice keeps its parked request and writes a new `SpawnLaunched` (THE RECORD). The facts are
  read again by the relaunching `rigger run`.
- **Cold start**: a project without the guidance file runs with no guidance until `rigger setup`
  writes it. A host that does not answer the facts read gives `HOST_MODELS_UNKNOWN`.
- **Existing data**: `UnitProposed`, `UnitFailed`, `SpawnRequest` and `SpawnLaunched` records
  written before this spec read their new fields as empty. A persona that pins `model:` runs unchanged. No persona
  in this repository declares `effort:`, so no current launch gains `--effort` until a choice
  states one.
- **A persona ladder**: a persona's `model_ladder` is the persona's own per-attempt default,
  kept as written. Where nothing chose a model, a later attempt runs its ladder's entry, as
  today. A chosen model clears the ladder on the overlaid copy, so a choice repeats across
  attempts. Rigger compiles no ladder of its own.

**Host facts, verified on the installed host (2.1.332):**

- The facts command answers in 0.83 s with no model call. It lists 14 models, each with
  `value`, `resolvedModel`, `displayName`, `description`, `supportsEffort` and
  `supportedEffortLevels`, which may be null. The answer also carries account data.
- `--fallback-model a,b` walks in order, one `model_fallback` line per step with
  `trigger: model_not_found`. The init line names the first model and comes before any
  `model_fallback` line.
- The host keeps three fallback entries: with five unavailable names after an unavailable
  first model, it tried three and ended on the third (measured on 2.1.333). Its documentation
  says the cap applies after it removes duplicates.
- A spent list ends with `error: model_not_found`, an `is_error` result and exit 1.
- `--effort` takes `low`, `medium`, `high`, `xhigh` and `max`. An unsupported one is silent and
  an unknown one warns on stderr.
- `--resume <session> --model X --effort Y` honours the new model.
- A fallback naming the main model is accepted, so the join removes no repeat.

**Unverified, each a risk the builder records if it bites:**

- whether hosts at 2.1.139 accept `initialize`, `--effort` and a comma-separated fallback list.
  An older host that refuses `--effort` fails the spawn. Only a chosen or persona effort emits
  the flag;
- whether the offered list is filtered by the account's entitlement;
- whether `--effort` carries to a fallback model;
- whether a busy (429 or 529) main model falls or waits, and what a fully busy list does;
- whether hooks fire on the facts read under `disableAllHooks`.

**Code risks, decided and recorded:**

- an imported persona that carries an `effort:` scalar now launches with it, and one that
  carries a sequence or a mapping launches with none;
- a `UnitProposed` another agent emits, a unit's own implementer included, is taken as a
  choice under that spawn's id and reaches a started unit's next entry.

**Out of scope**:

- the canary runs at its personas' own settings, as today;
- a scorecard column over `chosen_by`;
- recording a fall under the cli driver, which passes no fallback list.

## Landing order

1. THE PLANNER STATES EACH AGENT'S CHOICE, THE GUIDANCE IS A PROJECT FILE, EACH LAUNCH PASSES
   ITS MODELS AND EFFORT and A FALL IS RECORDED AND SHOWN ONCE are independent.
   - Adding `.rigger/instructions/choosing-a-model.md` is a definition change that the run's
     own landing re-pins.
   - An adjudicator that reads the file before THE JUDGE CHOOSES THE NEXT ATTEMPT lands may
     put `run_at` on its verdict line. `Adjudication::parse` reads named keys only, so the
     running binary ignores it. No planner spawns once the plan is approved, and `UnitProposed`
     admits unknown keys.
2. - THE HOST'S MODELS ARE STATED AS FACTS after THE PLANNER STATES EACH AGENT'S CHOICE, since
     both change `render_plan_protocol`'s parameters.
   - A UNIT'S SPAWN RUNS AT THE CHOICE IN FORCE needs THE PLANNER STATES EACH AGENT'S CHOICE
     (`Stage::run_at`, `RunAt`) and EACH LAUNCH PASSES ITS MODELS AND EFFORT
     (`AgentDef::chooser`, `AgentDef::effort`).
3. THE JUDGE CHOOSES THE NEXT ATTEMPT needs A UNIT'S SPAWN RUNS AT THE CHOICE IN FORCE (the
   stage the spawns read) and THE HOST'S MODELS ARE STATED AS FACTS (`host_models_block`).
4. THE HANDBOOK DESCRIBES THE CHOICE last.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary, then run `rigger setup` in this repository.
   The setup writes nothing new here, since the guidance file landed, but refreshes the
   installed hooks.
