# 258: An agent host's facts live in its adapter

## Goal

rigger is to run under any agent host. What is specific to one belongs in its adapter, behind an interface, and
nowhere else. At `e9a26832da` that is not so. Outside the adapter, 35 places that a reading of the tree listed, and 66
more that it missed, name one host or something of its own:

- The domain holds one host's login variables (`crates/rigger-domain/src/spawn.rs:1130`), its tool names
  (`crates/rigger-domain/src/agent.rs:23`, `crates/rigger-domain/src/review.rs:275`), its login command
  (`agent.rs:838`) and the text of its own sessions (`crates/rigger-domain/src/docs.rs:452`).
- The command line builds that host's driver, reads its settings, parses the payload of its hooks and names it by
  name: `src/cli/setup.rs`, `src/cli/validate.rs` and `src/cli/guard.rs`, and nine files more.
- Texts that go to every agent name it (`crates/rigger-domain/src/seat.md:24`), and seeded agents start with its
  models (`src/cli/setup.rs:2482`).

So a second host, another vendor's command or the tool of an open-weight model, cannot be added without an edit to the
domain, the command line and the texts.

The promise: each of these facts is in one adapter. A second host is one more adapter and its arm in the one function
that chooses. And the build fails the next time a host's word is typed outside its adapter, in a name, in a text and
in a path alike.

## What exists today

- **The host's interfaces.** The domain asks a host through `AgentDriver`, `HoldProbe` and `HostPush`, and carries
  what was resolved of it as `SpawnHost` (`agent.rs:95`), which `resolve_spawn_host`
  (`crates/rigger-agent-host/src/hooks.rs:101`) fills once for each command. It already holds one answer as a
  function, `read_helpers`. In the adapter, `SessionHost` (`crates/rigger-agent-host/src/claude_auth.rs:52`) is the
  one value that says which binary the host is. The reads of its login, version and models take it as an argument. The
  command line calls each of those by its module's name, and makes a `SessionHost` in three places.
- **Who may name whom.** An interface that others call is the domain's. An adapter is a type of a listed crate that
  implements one, and production code outside the root may not name it. The boundary audit reads both from the tree
  (spec 256). `deny.toml` lets the root crate alone depend on `rigger-agent-host`, and that crate on `rigger-os` alone
  of the adapters. So the grounder, `rigger-os` and the config loader can only be handed a host's fact.
- **What the record holds.** A failure's category is written on the log and in the progress store in the words of
  `AgentFailure::as_str`, and read back by `from_category`. They are equal to one host's own words today. The counts
  of a session's tokens already have names of rigger's (`USAGE_COUNTS`), which the adapter fills.
- **What this builds on** from spec 257: the rule of `tests/boundary_audit.rs` that an adapter's words stay in it, a
  table with a row for each family, which has the OS's, the code host's, the build tool's and the store's; the names
  that adapters read, which the root hands `BuildEnv::declared`, by `config_store::load`,
  `load_with_gate_requirements` and `parse_template_set`; the words that adapters hand `DocsContext`; and the one
  function that fills the places of `USAGE_TEXT`.

## Design

### The guard

The table gains one row:

| Family | Words | Reads | Home | Lands with |
|---|---|---|---|---|
| Agent host | in any case: `claude`, `anthropic`, `mcp__`, `.mcp.json`, and `opus`, `sonnet` and `haiku` as words; as whole names: `PreToolUse`, `SessionStart`, `hookSpecificOutput`, `hookEventName`, `permissionDecision`, `permissionDecisionReason`, `additionalContext`, `stop_hook_active`, `tool_name`, `tool_input`, `notebook_path`, `NotebookEdit`, `MultiEdit` | all | `crates/rigger-agent-host/` | 8 |

It reads and reports as the table's other rows do: names, and what a literal says, in production code, in embedded
texts and under `scaffold/`, by the line the word is typed on. A name is found wherever it stands: in a path written
in full, in a plain, a grouped or a renamed import, and where it is used after a glob brought it in.

The compiler does the rest. The constants exist in the adapter alone, no inner crate may depend on it, and the root
crate hands on none of its modules by a host's name, a glob's among them.

### The interface

**`SessionHost` becomes the interface**, a trait of the domain in `rigger_domain::agent`, beside `AgentDriver`, under
the same lane condition. Today's struct of that name becomes `ClaudeCode`, its one implementation. The questions may
stand in several small interfaces of the domain, reached through the same choice.

**The host is chosen in one place**, `rigger_agent_host::session_host()`, with one arm. What is chosen may be a plain
type of the adapter's crate, which spec 256 lets the root name. Both functions that build drivers are reached through
it, since building takes what only the root has: a run's or a meeting's, which answers `AgentDriver` and `HoldProbe`,
and the one for a single task. So the drivers built are those of the host chosen, and a second host's arm cannot leave
one out. The command line holds what was chosen and what it answers, and names no module of a host. Which session a
command, a server or a hook is in is answered as the domain's `TypedLines`, which gains the question which session
that is. What the command line asks, and what stands there in its place today:

| It asks the host for | Today |
|---|---|
| The report of its login, its version, and why a version is too old | `validate.rs:31` to `:64`, `src/cli/run.rs:1289` |
| The models it offers | `run.rs:1502` |
| By the two functions: the driver of a run or a meeting, and the one for a single task | `run.rs:1585`, `critique.rs:319`, `src/cli/eval.rs:235` |
| The transcripts a spawn left, and their directory | `critique.rs:924`, `:927`, `run.rs:742` |
| The session a command, a server or a hook is in, how it is pushed to, and how one is started to take a push | `say.rs:170`, `:173`, `:277` to `:442`, `talk.rs:49`, `:58`, `observe.rs:837`, `dashboard.rs:1683` to `:1690`, `guard.rs:1162`, `setup.rs:428`, `mod.rs:6674` |
| The values of a spawn (`resolve_spawn_host`) | `mod.rs:6471` |
| The variables it reads its login from | `gate.rs:260`, `:261`, `crates/rigger-os/src/subprocess.rs:39`, `src/cli/relaunch.rs:115` |
| The tools a seat of a spec's meeting has, and those it is denied | `critique.rs:672`, `:693` |
| The tools of rigger's server in its spelling, and those that edit | `crates/rigger-agent-host/src/driver/claude_code.rs:2409`, `:2528`, `hooks.rs:66` there, `guard.rs:790` |
| What a hook was called about, what the hook answers, and its limits | `guard.rs:34` to `:95`, `:703`, `:789` to `:836`, `:956`, `:1151`, `:1154`, `:1209`, `:1264`, `:1354` |
| What setup installs for it, and the lines that say so | `setup.rs:252` to `:273`, `:415`, `:634`, `:640`, `:736` to `:819`, `:983`, `:1089` to `:1146`, `:1650` to `:1733`, `mod.rs:6364` |
| What is missing of that in a checkout, and its helpers, or why one cannot be read | `validate.rs:634` to `:664`, `:195` |
| The directories git is to ignore, and those that hold its helpers | `setup.rs:470`, `mod.rs:3179`, `crates/rigger-grounder/src/lookup/prose.rs:34`, `:41` |
| The model and the tools a seeded agent starts with | `setup.rs:2482` to `:2633`, `scaffold/rust/set.yml:20` |

The domain goes on asking through its own interfaces:

- **Variables.** `RIGGER_CLAUDE_CODE_OAUTH_TOKEN` is set by operators and stays. What `rigger-os` keeps from every
  child is no longer that name but a rule of the domain: a variable whose name begins `RIGGER_` and ends `_TOKEN`, in
  any case, is a login rigger gives to its agents alone. So no child inherits a second host's either, and nobody can
  forget to say so. Which names are kept from a child is answered by a function over names handed in, and `command`
  hands it the names the process has. `BuildEnv::declared` refuses such a name by the same rule, for each of its
  callers. The host's own variable joins the names the root hands on by the way spec 257 made, so `RESERVED_ENV` holds
  the domain's alone. No variable of rigger's but that one has such a name today. The host sets its own variable on
  what it starts, as today.
- **Tools.** The domain knows its server's tools by their own names, `rigger_progress` and the others of
  `SPAWN_BOUND_TOOLS`, and the adapter spells them as its host does. The tools that edit, and those of a meeting's
  seat, move to the adapter whole. `SpawnHost` gains `starts_agents`, a function as `read_helpers` is: whether a tool
  lets an agent start agents. `AgentDef::allowed_tools` is handed it by its two callers, `spawn_request` and the
  adapter's `allowed_tools_args`, which both hold a `SpawnHost`.
- **Failures.** `AgentFailure`, its words and its table stay in the domain: they are what the record holds. The
  adapter reads its host's category into an `AgentFailure` wherever rigger acts on it, an unknown one as `Unknown`: a
  retry it sights, a session that ended with no result, and a probe's canary. `classify_failure` takes two of those
  and no text, and `ProbeOutcome::Failed` carries one, so no host's raw word crosses there. Claude Code's words equal
  the record's, so its reading is `from_category`, and no second table is written. Where a login mends a hold, the
  domain's row says so (`DispositionRow::credential`) and the action recorded is the host's, which comes with the
  sighting (a field of `HoldSighting`) or from the probe that failed (a question of `HoldProbe`, which
  `record_failed_probe` is handed the answer of). The words stay `run claude auth login`. The record of a retry,
  `ApiRetry::category`, and the `waiting:` line that prints the same keep the host's own word as its line carried it
  (`crates/rigger-domain/src/progress.rs:655`): nothing decides on that word.
- **Seeds.** A seeded agent's `model:` and `tools:` are slots, `@MODEL@`, `@READS@`, `@RUNS@` and `@WRITES@`, filled
  from the host before a seed is parsed, since `@` begins no value in YAML and its `id` is read by parsing it
  (`seed_id`, `parse_template_set`). The Rust set's implementer has the same slots. A set that spells a model or tools
  out is written as it stands.

### The texts

**The host's words are handed to `DocsContext`** from constants in its adapter, as the store's and the OS's are,
beside `push_start_command`, which it has. `rigger docs --check` finds every committed page as it was.

**A text that goes to every agent names no host.** `working-discipline.md` says that the helpers are on the host's
small and mid models, and that rigger installs them where the host keeps its agents. `seat.md` says that a session
started as `rigger setup` prints it is woken. `choosing-a-model.md` loses its example of one vendor's names.

**The entry of `init` in `USAGE_TEXT` takes the host's words** as the entries that name a store do, from the function
that fills them. What `rigger help` prints does not change.

### What an operator sees that is new

Everything printed or written is the same, byte for byte, but for this:

- Any `RIGGER_..._TOKEN` variable is kept from children and refused under `build.env`, for the reason above.
- The three texts above, as `rigger instructions` and `rigger prime` print them, and in a newly scaffolded
  `workflow.yml` the comment on `grep_guard`, which says "the host's settings". The line for a hook payload that
  cannot be read does not name the event. A project's own files are not rewritten.

### Corners

- **A project set up already.** Its settings, skills, helpers and ignore lines are where they were, and setup finds
  them current. The removal of retired files goes on, from the adapter.
- **A run in flight across the update.** Its records are read as before. Its sessions' hooks run the same commands and
  get the same answers.
- **An older rigger with a newer template set** refuses the set, naming its implementer, and writes nothing: a slot
  does not parse as a model.
- **Lanes and OSes.** Everything new in `rigger-agent-host` has the gate its modules have. `--no-default-features` and
  the core lane build, and nothing here depends on the OS.
- **Tests** may spell a host's words: they stand for the host. They name an adapter's module by the adapter's crate,
  since the root hands on none by a host's name. The stand-ins for a second host are the domain's interfaces, answered
  in the tests.

Why not otherwise:

- *A table of facts in the domain, with one entry for a host.* The domain would hold every host's words.
- *Handing `rigger-os` the name of the variable at the start.* A program that did not would leak the login, and
  nothing would say so.
- *Moving the words of `AgentFailure` to the adapter.* They are on the log, and two hosts must write one word for a
  failure's class and for a hold's cause, which rigger acts on.

## Constraints

- No command, flag, key, event type or crate is added. No record changes its shape.
- No host is added, and no setting chooses one.
- A criterion that only moves code changes no assertion of a test but a path. Text that is to stay is held by the
  tests that hold it today, and where a criterion says that none does, its test is written and passes before the code
  moves.
- The code stays as simple as the questions are: a question is added to the interface with its first caller.
- Each criterion leaves every gate green alone. Hyphens, not em dashes.

## Done when

Landing order: 1 to 8. Each needs 1. 5 needs 3, and 8 all the others, since its row finds a word until they have
landed. If it is to be run in two, cut after 5: the first five are what the domain and the hooks know of a host, and
the rest its files, seeds and texts. Until 8 lands the host's words have no guard.

Where two criteria touch one file, they land in this order, each on its own lines:

| File | Lines |
|---|---|
| `src/cli/setup.rs` | 1: how a session is started (`:428`, `:430`). 6: installs, retired files, ignores, their lines. 7: the seeds and the scaffolded workflow (`:313` to `:380`, `:2101` to `:2104`, `:2333` to `:2376`, `:2482` to `:2633`) |
| `src/cli/guard.rs` | 1: the session (`:1162`). 3: the editing tools' new path (`:790`). 5: the rest |
| `src/cli/mod.rs` | 1: `:6471`, and `:6674`, which 8 adds the other words beside. 6: `:3179`, `:6364` |
| `src/cli/validate.rs` | 1: `:31` to `:66`, `:249`. 6: `:195`, `:634` to `:664` |
| `src/cli/critique.rs` | 1: `:32`, `:319`, `:924`, `:927`. 3: `:672`, `:693` |
| `src/cli/dashboard.rs` | 1: `:1683` to `:1690`. 6: `:1659` |
| `crates/rigger-domain/src/agent.rs` | 1: the trait. 3: `:23` to `:34` and `SpawnHost`. 4: `:774` to `:880` |
| `crates/rigger-agent-host/src/driver/claude_code.rs` | 1: how it is built. 3: `:2409`, `:2528`. 4: `:1305` to `:1465`, `:2053` to `:2120` |

- [ ] The command line asks the agent host through the domain's interfaces, one or several, all reached through one
  choice of host (`SessionHost`, `session_host`, `print_claude_login`, `print_session_host_version`, `reap_spawn`,
  `TypedInSession`, `TypedLines`, `ClaudePush`, `spawn_host`). This criterion OWNS what is asked and its interface,
  the one choice, both functions that build drivers, which are reached through what was chosen, the first six rows of
  the interface's table with each place they name, and the end of `src/lib.rs`'s five modules named for a host and of
  its glob over `rigger_agent_host::driver`, which hands on a sixth. The questions of the later rows are theirs.
  Before the code moves, a test through the built binary holds the two lines of `rigger setup` that say how a session
  that can be woken is started, which no test holds today. Proved by it and by these, with no change but paths:
  `validate_reports_the_claude_login_and_warns_only_when_it_gives_no_report` and
  `validate_reports_the_session_host_version_and_warns_below_the_hooks_minimum` in `tests/validate_advisories.rs`,
  `tests/claude_code_launch_wire_periphery.rs`, `tests/claude_code_stream_periphery.rs`,
  `tests/spec_critique_periphery.rs`, `tests/messages_between_clones_periphery.rs` and
  `tests/review_steps_periphery.rs`, which starts the canary. And by the compiler: no module named for a host can be
  reached through `rigger`.
- [ ] A host's login variables are named by its adapter, and no child inherits a login meant for agents
  (`AGENT_TOKEN_VAR`, `RIGGER_AGENT_TOKEN_VAR`, `RESERVED_ENV`, `BuildEnv::declared`, `subprocess::command`,
  `CREDENTIALS_ENV`). This criterion OWNS the rule for `RIGGER_..._TOKEN`, a function of the domain over a name, its
  two callers, the function over names handed in that `command` asks, the host's variable among the names the root
  hands on, and the table of credentials in `src/cli/relaunch.rs`, which takes its first row from the host. The ways
  the names are handed on are spec 257's. A table beside the rule holds today's variable, one of a made-up second
  host, each in two cases of its letters, and two names it does not match: one that lacks the prefix, and
  `RIGGER_RUN`, which lacks the ending. A table in `crates/rigger-os/src/subprocess.rs` drives the function over names
  handed in, with both of those variables among others and with none, and touches no shared environment. On a real
  child, through the built binary, with today's variable and a made-up `RIGGER_OTHER_TOKEN` set in that process alone,
  a gate that prints its environment under `rigger gate` shows neither, and shows a variable that the rule does not
  name. The same test shows the same of a git child of that `rigger` process, since with no such name set the test
  over the four constructors has nothing to assert, and a git child built outside `command` would pass every other
  test. And `rigger validate` refuses `RIGGER_OTHER_TOKEN` under `build.env` in the words it has for a name that
  rigger sets. Both host rows of `REFUSED_DECLARATIONS` stay, and its readers hand in the host's variable beside the
  store's. Four tests read today's constant and no longer do. In `subprocess.rs`,
  `git_in_anchors_git_at_the_directory` and `shell_command_is_the_hosts_shell_given_the_run_in_the_directory` assert
  the whole list of what the child's environment changes: the names that function answers for this process's, removed,
  and what each sets and removes of its own. So they give the same result where the operator has set the login
  variable. `no_constructor_passes_the_agents_login_token_on` asserts that each of the four constructors removes every
  name that function answers for this process's. `exec_runner_never_hands_a_gate_the_agents_login_token` in
  `rigger-gates` spells the variable, sets it, and asserts that the gate sees it empty.
  `launch_hands_the_rigger_named_token_to_the_spawn_only` and the relaunch tests of `tests/cli.rs` change no
  expectation.
- [ ] The domain names no host's tool (`SPAWN_PROGRESS_TOOL`, `SPAWN_BOUND_TOOLS`, `CRITIC_TOOLS`,
  `CRITIC_DENIED_TOOLS`, `EDITING_TOOLS`, `is_fan_out_tool`, `allowed_tools`, `SpawnHost`). This criterion OWNS the
  spelling of a server's tool, the tools that edit, those of a meeting's seat, `starts_agents`, and both callers of
  `allowed_tools`. These hold the same lists, with no change but paths:
  `run_hosts_its_agents_granting_each_launch_its_bound_tools` in `tests/cli.rs`,
  `a_critique_launch_carries_the_spawn_hooks_on_its_own_settings` and
  `a_turn_persists_under_the_literal_content_hash_with_its_seats_request_and_words` in
  `tests/spec_critique_periphery.rs`, and
  `allowed_tools_chain_the_agent_the_helpers_and_the_bound_tools_each_name_once` in the adapter.
  `recurse_false_strips_fan_out_tools` and `recurse_true_keeps_fan_out_tools` hand in the host's function. The test in
  `rigger-servers` that each bound tool is one the server registers reads the names as the server has them. A test
  beside `spawn_request` holds, with a host whose tool for it has another name, that an agent that may not start
  agents is not given that tool, and that one which may is.
- [ ] A host's failure is read by its adapter, and the login that mends a hold is the host's (`AgentFailure`,
  `classify_failure`, `sight_retry`, `no_result_class`, `HoldSighting`, `record_hold_sighting`, `record_failed_probe`,
  `HoldProbe`, `ProbeOutcome`, `api_retry_fields`, `DispositionRow`). This criterion OWNS who reads a category, what
  `ProbeOutcome::Failed` carries, where the login's words come from, and the one production caller of each of the four
  functions whose arguments change: `classify_failure`, `record_hold_sighting` and the question of `HoldProbe` in the
  adapter's driver, `record_failed_probe` in `crates/rigger-conductor/src/hold_controller.rs`. A table beside
  `record_hold_sighting` holds, with a host whose login command is another, that the action of each credential cause
  is that command, from a sighting and from a failed probe alike, and every other cause's is the table's.
  `every_category_maps_to_its_decided_disposition_action_and_person` and
  `a_holds_cause_reads_the_table_api_unstable_and_operator_included` change one expectation: the row of a login says
  that a login mends it, and no command. `a_sighting_holds_the_run_and_a_done_run_releases_the_hold` and
  `a_run_logs_its_workers_first_fall_and_records_and_holds_on_the_last` in `tests/cli.rs`, which hold `run claude auth
  login` on the record, and the holds of `tests/claude_code_stream_periphery.rs` change none.
  `a_probe_reads_a_credential_holds_login_then_runs_its_canary_within_the_delay`, beside the adapter's reading, holds
  each failed probe as an `AgentFailure`, and gains a canary whose category rigger does not know, which is `Unknown`.
  `tests/claude_code_stream_periphery.rs` gains a retry whose category rigger does not know: it is printed and
  recorded in the host's word. One test reads a hold recorded before.
- [ ] What a hook was called about is read, and what it answers is written, by the host's adapter
  (`GuardDecision::hook_output`, `grep_guard_decision`, `guard_write_target`, `guard_write_read_target`,
  `what_is_due`, `tell_output`, `cmd_hook_stop`, `STOP_HOOK_TIMEOUT_SECS`, `ADDED_CONTEXT_CAP`). This criterion OWNS
  the reading of a payload into what rigger asks of it (a search, a command line, a write to a path, a path that
  cannot be read, another tool; the session; whether a helper made the call; whether a stop was held before) and the
  writing of a refusal, of words to add, of a held stop and of nothing, with the exit status that blocks a call
  (`src/cli/guard.rs:956`). What rigger decides of each stays in `src/cli/guard.rs`. `rigger hook stop-failure` reads
  no payload: its `--class` is a word of the record, and it stays. These go through the built binary and change
  nothing: in `tests/cli.rs` `grep_guard_denies_every_grep_tool_path_end_to_end`,
  `grep_guard_is_inert_outside_a_rigger_project_and_degrades_to_allow_on_malformed_input`,
  `guard_write_covers_notebook_edit_and_ignores_other_tools`,
  `guard_write_denies_every_malformed_payload_shape_completely` and, for the exit status,
  `guard_write_exits_the_blocking_code_on_every_transport_failure`; `tests/stop_hook_periphery.rs`; and
  `tests/telling_periphery.rs`. The case of a call that a helper makes stands in the last
  (`tests/telling_periphery.rs:789`). The unit tests of `guard_write_target` and `guard_write_read_target` move with
  the reading.
- [ ] Where a host keeps its files, and what setup puts there, is the adapter's (`install_into_claude_settings`,
  `install_operator_mcp`, `skill_install_path`, `remove_retired_driver_files`, `RETIRED_SYMBOLS_INDEX`,
  `session_hooks_advisory`, `resolved_helpers`, `RUNTIME_IGNORES`, `helper_copies`, `HIDDEN_PROSE_DIRS`,
  `KIND_BY_DIR`, `TreeLookup::new`). This criterion OWNS the paths, the installs with the lines that report them, the
  advisories, the two callers of `helper_copies` (`definition_pathspecs`, and the check for uncommitted edits of the
  definition), and handing the lookup the directories of helpers at both of its callers, `src/cli/graph.rs:306` and
  `src/cli/dashboard.rs:1659`. The retired files that are not the host's (`.rigger/symbols`, `.rigger/shim`) stay with
  setup. The one write of `settings.json` in `scaffold_project` goes through the same installer as the others. Before
  the code moves, a test through the built binary holds every line that `rigger init` and then `rigger setup` print
  and the list of files they leave, over an empty project, one set up before, one that holds settings of its own and
  one that holds the retired files: the lines for the prime hook and the helpers are held by none today.
  `setup_registers_the_operator_mcp_server_and_lookup_hook`,
  `setup_edits_only_its_own_lookup_hook_whether_the_grep_guard_is_declared_or_not`,
  `setup_installs_every_registry_skill_into_the_consumer_project` in `tests/cli.rs` and
  `validate_advises_when_the_checkout_has_no_hooks_installed` and
  `validate_fails_naming_an_operators_helper_copy_that_does_not_parse` in
  `tests/claude_code_spawn_config_periphery.rs` change nothing. No test holds how a helper's file is ranked, so two
  are written: before the move, one through `rigger graph --lookup`, that a helper's file is answered as a persona;
  and after it one beside `TreeLookup`, that a directory handed in is, and that none is where none is handed in.
- [ ] A seeded agent gets its model and its tools from the host (`SCAFFOLD_AGENTS`, `write_seed_agents`, `seed_id`,
  `parse_template_set`, `scaffold/rust/set.yml`). This criterion OWNS the slots, their filling at each place that
  reads a seed's text, and the comment on `grep_guard` in the scaffolded workflow. Before the slots are put in, a test
  through the built binary holds, with no template set and with the Rust one, the exact list of files that `rigger
  init` writes, each agent file's `model`, each one's `tools` in order, and that no slot is left in any file. It
  passes unchanged after: only the test author's are spelled out today (`sdet_author_seed`), and the Rust set's are
  read from the set (`rust_set_implementer`). Each test that reads a seed's text from the source reads it filled. That
  a seed's prose did not move the reviewer reads from the diff. Another test holds that the comment names no host, and
  that a set which spells its model and its tools out is written as it stands.
  `an_argument_or_a_set_the_command_refuses_writes_nothing` in `tests/init_template_sets_periphery.rs` changes
  nothing.
- [ ] No text rigger renders or embeds names the host outside its adapter, and the suite fails where one does, or
  where code does (`DocsContext`, `docs_context`, `render_using_rigger_skill`, `GUARD_WRITE_PAYLOAD_UNREADABLE`,
  `USAGE_TEXT`, `BUILTIN`, `SEAT_BUILTIN`). This criterion OWNS the host's words in `DocsContext`, the changes to
  `working-discipline.md`, `seat.md` and `choosing-a-model.md`, the host's words in the entry of `init`, the guard's
  row for an agent host, and each other word that the row finds at launch. Before the words move, a test through the
  built binary holds the entry that `rigger help init` prints. Another holds that in a project that `rigger init` has
  just made, what `rigger instructions` and `rigger prime` print names no host.
  `guard_write_exits_the_blocking_code_on_every_transport_failure` in `tests/cli.rs` holds the new line for a payload
  that cannot be read. `rigger docs --check` is clean. The rule's table gains, reported: `claude` in a literal, in a
  name, in a path written in full, in a grouped import, in one renamed with `use .. as`, and in `claude_code::Driver`
  used after a glob; `mcp__rigger__rigger_say`, `.mcp.json`, `Haiku` in an embedded text, `model: opus` under
  `scaffold/`, `tool_input`, and `stop_hook_active` typed alone; not reported: `clause`, `mcp_server`, `octopus`,
  `tool_names`, `tool_inputs`, a comment, a test, and each of the reported words in `crates/rigger-agent-host/`. The
  reviewer reads the three changed texts for their sense.

## Notes

- **This lands after specs 256, 255 and 257**, in that order. 256 derives the adapters from the tree, so `ClaudeCode`
  and the host's drivers are held with no row. 255 moves the openings of the progress store in `src/cli/guard.rs`, and
  not the reading of a payload beside them. Nothing those three move or make names a host.
- Lines are cited as they stand on the main line at `e9a26832da`, before specs 256, 255 and 257 are built. The named
  item decides. Where no crate is given, `spawn.rs`, `agent.rs`, `gate.rs` and `docs.rs` are the domain's, and
  `mod.rs`, `setup.rs`, `validate.rs`, `guard.rs`, `run.rs`, `critique.rs`, `say.rs`, `talk.rs`, `observe.rs` and
  `dashboard.rs` the command line's.
- **The guard does not hold a host's word that is an ordinary one**: of its tools `Read`, `Write` and `Agent`, and of
  a hook's payload `agent_id`, `decision`, `block` and `cwd`. Once 3, 5 and 7 have landed none is typed outside the
  adapter for a host's sake, and the reviewer of a change that types one is the guard.
- `StopFailure` is a type on rigger's record and keeps its name.
- The pages of `docs/` and this repository's own `.rigger/` name the host this project uses. The guard does not read
  them, but for the texts the binary embeds.

## Out

- A second host's adapter, and a setting that chooses one.
- An OS's, a code host's, a build tool's and a store's facts, which are spec 257's, and the places in `src/cli/` that
  branch on the store.
- Renaming a crate.
- Moving the renderers of documents out of the domain.
- A comment that names a host where the code beside it no longer does. Those beside what this moves are put right with
  it.
