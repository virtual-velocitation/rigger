# 144 - a session opens on the project's seat brief

## Goal

The operator's session drives the project's runs, owns its open obligations and lands its work.
It opens on what `rigger prime` prints outside a run (`cmd_prime`, `src/cli/prime.rs:108`): the
count of what is owed (spec 138), the instruction layers in force, and the recent decisions.
Nothing tells it what its job is. A project keeps that job in a host's own memory files, which
rigger cannot print or resolve and which every session of that host reads, lane sessions
included. The instruction layer cannot carry it: `compose` puts every instruction into every
spawn's system prompt, and `definition_hash` pins every instruction.

This spec adds the seat, a text layer whose files shadow a built-in by name under the instruction
layer's rule. One built-in entry, `seat`, ships in the binary, and the project's committed
`.rigger/seat/*.md` files are resolved over it. `rigger prime` prints the resolved text outside a run, after the in-force line. Inside a
run prime prints today's bytes, and no spawn receives the seat.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

| Existing mechanism | Where | What this spec does with it |
|---|---|---|
| Instruction resolver (`resolve_layers`, `Layers`, `LayerState`) | `crates/rigger-domain/src/instructions.rs:115` | It takes its built-in list as `resolve_layers_over(builtin, operator)`. `resolve_layers(operator)` becomes `resolve_layers_over(BUILTIN, operator)`, and its four callers stay as they are. |
| Section printing in `compose` (`push_section`) | `instructions.rs:149` | Its two loops (the built-ins in force, then the operator files) become `pub fn sections(layers: &Layers) -> String`. `compose` calls it with unchanged bytes, and the seat text is `sections` over the seat's layers. |
| Operator loader (`load_instructions`, `INSTRUCTIONS_README`) | `crates/rigger-config-files/src/config_store.rs:101`, `:136` | The body moves into `pub fn load_layer_dir(layer_dir: &Path)`. `load_instructions(dir)` becomes `load_layer_dir` over `<dir>/.rigger/instructions`, and the seat calls it over `<root>/.rigger/seat`. The instruction layer's failure behaviour does not change. |
| Layer root (`instruction_layer_root`, `project_instruction_layer`) | `src/cli/mod.rs:1342`, `:1328` | The seat is read under the same root: the project under the main checkout. |
| Prime's in-force line (`instructions_in_force_line`, `in_force_line`) | `src/cli/prime.rs` | One function lists a `Layers` value's built-ins in force and counts its operator files, for both lines. The instructions line keeps its bytes. |
| Run test (`inside_a_run`) | `src/cli/relaunch.rs:518` | It alone decides whether prime reads and prints the seat. |
| Prompt-surface registry (`prompt_groups` `"prime::cmd_prime"`, `CLASS_TABLE`, `GroupPicks`) | `src/prompt_surface.rs:142`, `src/main.rs:523` | It gains the two seat texts, after `PRIME_OPERATOR_FILES`, in print order. |
| Shipped-text scans (`every_shipped_agent_text`, `the_built_in_layer_and_the_reviewer_discipline_name_no_language`) | `src/cli/setup.rs:5787`, `:5866` | They read `SEAT_BUILTIN` under the label `SEAT_BUILTIN seat`, so the language, mutation-testing and size-limit scans hold the seat text. |
| Definition pin (`definition_hash`) | `config_store.rs:165` | Unchanged. Its instruction sections come from `load_instructions`, which never reads `.rigger/seat/`, so seat files stay outside the pin, as `.rigger/docs-overlay.yml` is. |
| Prose lookup's hidden directories (`HIDDEN_PROSE_DIRS`) | `crates/rigger-grounder/src/lookup/prose.rs:31` | Unchanged. The lookup does not walk `.rigger/seat/`; prime prints the seat whole, and it reaches no spawn. |
| Consumer ignores (`RUNTIME_IGNORES`) | `src/cli/setup.rs:433` | Unchanged. `.rigger/seat/` matches no line, so its files are tracked, as `instructions/` is. |

**MECHANISMS CONSIDERED AND NOT USED.**

- `.rigger/instructions/`: `compose` gives each file to every spawn, so the operator session's job
  would bind every agent, and a seat edit would re-pin the definition.
- A host's memory files: they belong to one host, and every session of that host reads them.
  rigger can neither resolve them against a built-in nor print them.
- A workflow key: `workflow.yml` is under the definition pin, and a text body in YAML would need a
  second resolver.
- A `rigger seat` verb, or a section in `rigger instructions` (`render`): prime already prints the
  seat, and `render`'s header says spawns are held to what it lists.
- An event type or log record: the seat is committed files, read on each call.

**THE SEAT LAYER, decided here.**

- The directory is `.rigger/seat/`, under the root `instruction_layer_root` gives. `SEAT_DIR`
  (`"seat"`) sits beside `INSTRUCTIONS_DIR` in `crates/rigger-domain/src/config.rs:30`.
- Every `*.md` file there except `README.md` is a seat file. Seat files are read in filename order
  and named by stem, through the one loader. Any other file is not seat text.
- `SEAT_BUILTIN: &[(&str, &str)] = &[("seat", include_str!("seat.md"))]` sits beside `BUILTIN`.
  Its text is `crates/rigger-domain/src/seat.md`, outside `instructions/`, whose files are the
  spawn layer's sources.
- The layer is `resolve_layers_over(SEAT_BUILTIN, files)`, which shadows by name byte for byte as
  `resolve_layers` does: a `seat.md` whose body is not blank replaces the built-in, a blank one
  switches it off, and every other file is appended in filename order.
- A seat file named like an instruction built-in (`communication.md`) is appended. It shadows
  nothing, since the seat's list holds `seat` alone. `.rigger/instructions/seat.md` is an ordinary
  instruction file.
- The directory is read on each call, with no cache.

**THE BUILT-IN TEXT, decided here.** `crates/rigger-domain/src/seat.md` is exactly:

```text
You hold this project's seat: the operator's session, which keeps the project's declared work
moving until it is done.

- What is owed comes first. `rigger owed` lists the open obligations. Close each with a decision
  that supersedes it and says what was done. For a step you leave for later, open one that names
  its owner, its reason and what closes it.
- Report a state only after you read it at its source in this session. A summary or an earlier
  report is a lead, not a state.
- A session started from a brief follows that brief, not this seat.
```

It names no language, toolchain, host or forge.

**THE BRIEF, decided here.** Outside a run, prime prints, in order: the count line (spec 138),
the in-force line, the seat block, the decisions block, and the spec-lint step when a spec path is
given. All but the seat block keep their bytes.

The seat block is a heading line, then `sections` over the seat's layers:

- The heading line is `PRIME_SEAT_IN_FORCE` (`"# Rigger seat in force: {builtin}{extra}"`).
  - `{builtin}` is `seat`, `seat (replaced)`, or `none` when switched off.
  - `{extra}` is `PRIME_OPERATOR_FILES` over the count of appended files, or nothing when there
    are none.
- Each section is `\n## <name>\n<body, trailing whitespace trimmed>\n`, as `compose` prints it.

Example: with a `seat.md` that replaces the built-in plus `10-lanes.md`, the block is
`# Rigger seat in force: seat (replaced) (+1 operator files)\n\n## seat\n<seat.md>\n\n## 10-lanes\n<10-lanes.md>\n`,
and `# Rigger: recent decisions` follows on the next line.

- **Inside a run** (`inside_a_run`), prime neither reads nor prints the seat, and its bytes are
  today's.
- **No store:** prime prints the count line, the in-force line, the seat block and
  `PRIME_NO_STORE`.
- **A store prime cannot read:** prime prints today's in-force line, then the error, and no seat.
- **A seat read that fails:** this covers a seat file or the seat directory that cannot be read.
  The root is the instruction layer's, which prime resolves first; its failure is the instruction
  layer's failure below.
  - The seat block is one line, `PRIME_SEAT_UNREADABLE` (`"# Rigger seat unreadable: {error}"`).
    `{error}` is the loader's error as it displays, and it names the path.
  - Prime goes on to the decisions block, and its exit status is unchanged.
  - The instruction layer's failure still fails prime before any line, as today.
- **Build order:** a pure `seat_block` over the loaded files or the load's error builds the block
  before the first line prints.

This amends spec 138 in two places: its Design rules out seat text in prime's output, and it orders
the output outside a run as count line, in-force line, decisions block. The count line stays first and
the in-force line second, so `prime_in_force_line` (`tests/common/cli.rs:279`) holds.

**THE WORD.** A spawn holds a `{unit}/{role}` seat (`seat`,
`crates/rigger-graph-sqlite/src/contextgraph/mod.rs:202`). The operator's session holds the
project's seat in the same sense. No code name collides: the new names are `SEAT_DIR`,
`SEAT_BUILTIN`, `PRIME_SEAT_IN_FORCE`, `PRIME_SEAT_UNREADABLE`, `seat_block`, `sections`,
`resolve_layers_over` and `load_layer_dir`.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green.
- No new event type, config key, verb, cache or record.
- OS-agnostic: the seat is read through the existing loader's standard file reads. No behaviour is
  specific to one language.
- Bytes and reapers: rigger writes no byte under `.rigger/seat/`, since no scaffold and no verb
  writes there. The operator's files are committed, and git retains them. Prime's output is stdout
  alone. No reaper is owed.
- These keep their bytes: `compose`, `render`, `shadow_advisories`, `definition_hash`, and prime
  inside a run.
- Line numbers are read at 510de8ca9; a unit finds code by its name.

## Done when

- [ ] THE RESOLVER TAKES ITS BUILT-IN LIST: a table-driven test in `instructions.rs` proves what
  `resolve_layers_over(SEAT_BUILTIN, files)` resolves. Rows: no file, `seat` built-in and no
  operator file; `seat.md` with a body, `seat` replaced by it; each `NON_EMPTY_BLANK_BODIES` body
  as `seat.md`, `seat` switched off; `communication.md`, appended with `seat` built-in (a resolver
  that consulted `BUILTIN` would shadow it); `Seat.md`, appended; `10-a.md` and `20-b.md`,
  appended in that order. A second table proves `resolve_layers(x)` and
  `resolve_layers_over(BUILTIN, x)` hold the same built-in names and states and the same operator
  names in order, over `house_and_team_operator_layer` and `shadowing_operator_layer`, and that
  `sections` over the seat rows prints `## seat` and each appended file's section in order, and
  nothing for a switched-off `seat`. The existing `compose`, `render` and `shadow_advisories`
  tests pass unchanged. This criterion OWNS `resolve_layers_over`, `sections`, `SEAT_BUILTIN`, the
  text file THE BUILT-IN TEXT gives, and both tables. The scans are criterion THE SEAT TEXT IS A
  SHIPPED TEXT's, NOT this one's.
- [ ] THE SEAT IS READ FROM ITS OWN DIRECTORY, OUTSIDE THE PIN: a table-driven test in
  `config_store.rs` proves what `load_layer_dir` returns over `<dir>/.rigger/seat`. Rows:
  `seat.md`, `10-a.md`, `README.md` and `notes.txt` present, the files `10-a` then `seat`; no
  directory, an empty list; `.rigger/seat` written as a file, an error whose text holds that
  path as the OS displays it. A second test proves `definition_hash` over a project returns the same value
  before and after `.rigger/seat/seat.md` and `.rigger/seat/10-a.md` are added, and that
  `load_instructions` over a project holding `.rigger/instructions/seat.md` returns an instruction
  named `seat`. The existing `load_instructions` tests pass unchanged. This criterion OWNS
  `load_layer_dir`, `SEAT_DIR`, `load_instructions` delegating to it, and both tests. Resolution is
  criterion THE RESOLVER TAKES ITS BUILT-IN LIST's, NOT this one's.
- [ ] THE SEAT TEXT IS A SHIPPED TEXT: `every_shipped_agent_text` carries `SEAT_BUILTIN` under the
  label `SEAT_BUILTIN seat`, and `the_built_in_layer_and_the_reviewer_discipline_name_no_language`
  reads the `BUILTIN ` and `SEAT_BUILTIN ` labels and asserts it read `BUILTIN.len() +
  SEAT_BUILTIN.len() + reviewer.len()` texts, so a seat text naming a language marker fails it
  and a label the filter misses fails the count. The mutation-testing and size-limit scans read
  the seat text through the same helper. This criterion OWNS the label and the filter and count
  change. The text itself is criterion THE RESOLVER TAKES ITS BUILT-IN LIST's, and the handbook
  paragraph criterion PRIME OPENS AN OPERATOR SESSION ON THE SEAT's, NOT this one's.
- [ ] PRIME OPENS AN OPERATOR SESSION ON THE SEAT: a table-driven periphery test,
  `prime_outside_a_run_prints_the_seat_after_the_instructions_in_force` in `tests/cli.rs`, takes
  one project step by step and after each step pins `rigger prime`'s whole stdout and exit
  status. Rows: no store and no `.rigger/seat/`, `nothing owed`, the in-force line, the built-in
  seat block and `PRIME_NO_STORE`; a store holding one decision, the decisions block after the
  seat; a `seat.md` with a body, `seat (replaced)`; `10-lanes.md`, `README.md` and `notes.txt`
  added, `(+1 operator files)` and a `## 10-lanes` section alone; `communication.md` added, a
  `## communication` section with the in-force line unchanged; `.rigger/instructions/seat.md`
  added, `(+1 operator files)` on the in-force line with the seat block unchanged; a blank
  `seat.md`, `none` and no `## seat` section; a run started (`seed_run_events` with
  `TYPE_RUN_STARTED`) and no run variable set, the seat block; `.rigger/seat` replaced by a file,
  whose row pins every line but the third, which starts `# Rigger seat unreadable: ` and holds
  that path as the OS displays it (the io error's words are the OS's), then exit 0; with that
  file in place, `SPAWN_ENV` set, then `GATE_SOCKET_ENV` set, spec 138's inside-a-run bytes with
  no seat line and exit 0; `events.db` overwritten with bytes that are not a database, the
  in-force line alone, then the error, exit non-zero.
  `the_prime_output_is_its_groups_on_each_branch` gains rows picking
  `PRIME_SEAT_IN_FORCE` and `PRIME_SEAT_UNREADABLE`, so the `GroupPicks` drop guard holds. This
  criterion OWNS `seat_block`, the read in `cmd_prime`, both texts with their registry and
  `CLASS_TABLE` rows, the shared in-force listing, prime's module doc, `USAGE_TEXT`'s prime entry,
  and a `docs/handbook/authoring-agents.md` paragraph after the one on reading the composed
  layers: the directory and its resolution, prime printing the seat outside a run only, and the
  seat reaching no spawn and sitting outside the definition pin. That paragraph carries no
  `Source: ` line, so `the_handbook_lists_every_built_in_entry_in_order_with_its_source` passes
  unchanged. It also OWNS three test updates: `opened` in
  `prime_outside_a_run_opens_with_what_is_owed_then_the_instructions_in_force` gains the built-in
  seat block; `prime_names_the_instructions_in_force_after_what_is_owed_on_the_recent_decisions_path`
  expects the seat heading third; and the three `.skip(2)` reads in
  `tests/one_shot_reads_periphery.rs` (`:447`, `:939`, `:1302`) read from the
  `# Rigger: recent decisions` line on. The layer and the loader are the first two criteria's,
  NOT this one's.

## Notes

**Corners decided above, collected:**

- **Empty**: no `.rigger/seat/` gives the built-in. A blank `seat.md` alone prints `none`.
- **Repeated, Reverted, Concurrent, Crash-resume**: each prime call reads the directory again and
  persists nothing, so two calls over one tree print the same bytes, a removed file is gone from
  the next call, and an edit made during a read shows in the next session.
- **DROPPED**: an unreadable seat prints its error in its place, never a thinner text with no word.
  A non-`.md` file and `README.md` are not seat text.
- **Cold start, Existing data**: a project without `.rigger/seat/`, this one at 510de8ca9
  included, gets the built-in. `rigger init` scaffolds nothing for the seat.
- **A linked worktree** reads the main checkout's seat, as it reads its instruction layer
  (`instruction_layer_root`). A seat edit in a worktree shows once it lands.
- **A session a brief started outside a run** (an operator-launched lane session) gets the seat.
  The built-in text's last line hands it to its brief.

**OUT of scope:** a driver verdict in the brief, relaunch reporting, acknowledged anomalies,
hand-off obligations, a step-lock audit, and a lane session's own brief.

**Not pins, checked at 510de8ca9:** `compose`, `render`, `shadow_advisories` and
`instructions_in_force_line` call `resolve_layers`; `load_with_gate_requirements`
(`config_store.rs:78`), `definition_hash` and `project_instruction_layer` call
`load_instructions`. All keep their spelling. The handbook is
hand-written, not rendered by `rigger docs`.

## Landing order

1. THE RESOLVER TAKES ITS BUILT-IN LIST: it declares `SEAT_BUILTIN` and `sections`.
2. THE SEAT IS READ FROM ITS OWN DIRECTORY, OUTSIDE THE PIN, beside 3. It touches only
   `config_store.rs` and `config.rs`.
3. THE SEAT TEXT IS A SHIPPED TEXT: it reads `SEAT_BUILTIN`.
4. PRIME OPENS AN OPERATOR SESSION ON THE SEAT, last: it calls all three.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here.
