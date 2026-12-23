# 99 - the agent's session is in the log

## Goal

The headless host reads each line of an agent's message stream (`ClaudeCode::read_stream`,
`crates/rigger-driver/src/driver/claude_code.rs`) and writes it to a raw file under the scratch root
(`write_stream_line`, `stream_path`). Of an `assistant` line it records the error class alone
(`message_error`), and of the `result` line the spawn's totals (`spawn_result_from`); no store holds
the text an agent wrote, the tools it called, what they printed or what each message cost. The raw
file goes with the run's agent areas at teardown (`AGENT_AREAS`, `remove_agent_area_entries`,
`src/cli/run.rs`) or with a critique spawn's reap (`reap_spawn`, `src/cli/critique.rs`, through
`remove_transcripts`). So the console (specs 180, 173, 174) has no recorded session to show.

This spec makes exactly these true, and nothing else:

1. In a `rigger run`, each `assistant`, `user` and `system/compact_boundary` line a launch's session
   writes, whether `read_stream`'s loop reads it or `drain_lines` drains it (THE DRAIN), becomes one
   `TranscriptTurn` on the run's stream `turns/<run>` of the progress store, indexed from 0 within
   its launch, carrying its blocks, its message id and its `parent_tool_use_id`.
2. Before a turn is built, each value of the launch's credential set (the agent token, and each
   value of the driver's `handed_env`) is replaced by `[credential]` in every string value of the
   line (object keys untouched).
3. A `tool_result` block keeps at most 32,768 bytes of its output, its head and its tail, with the
   count of bytes left out.
4. Each assistant turn carries its own line's usage, read by the one function `spawn_result_from`
   reads the result's totals with.

OUT: turns of a `rigger critique` session, which records none; the console's reads of turns and a
spawn's token figure (spec 180); reaping a finished run's turns (spec 181); the raw stream file,
which stays as it is; a launch's first message, which the session does not echo; a CLI or MCP read
of turns; the `cli::Driver` host `rigger canary` spawns through, and the hold probe's canary
(`HoldProbe::probe`, `claude_code.rs:1884`), which reads through `read_lines_until`, is no launch
and writes no store; `StepTaken` and a session-file ingester, which no spec records.

## Design

**RELIES ON.** Specs 114, 117 and 125 are not landed; this spec relies on none of them.

| Spec | What spec 99 relies on | What spec 99 changes in it |
|---|---|---|
| 104, 105 | `LaunchId` and its ordinal, recorded as `SpawnLaunched.launch` (`progress.rs`); a relaunch takes the next ordinal (`progress_store::next_launch`) | nothing |
| 143 | `Store::archive_episodes` moves `EPISODIC_TYPES` rows of `events.db` alone | nothing: no `TranscriptTurn` reaches `events.db` |

**EXISTING MECHANISMS JOINED.**

| Mechanism | Where | Use |
|---|---|---|
| `progress::stream_of`, `RunStamped`, `SpawnLaunched` | `crates/rigger-domain/src/progress.rs` | `turns_stream_of` sits beside `stream_of`; `TranscriptTurn` is a `RunStamped` |
| `append_stamped` | `crates/rigger-store-sqlite/src/progress_store.rs:172` | its body becomes `append_stamped_on`, which it and `record_turn` call |
| `Driver::progress_store`, `beat_source` | `claude_code.rs` | turns are written to `progress_store`; `record_turns` is true where `beat_source` is set |
| `read_stream`'s line loop, `drain_lines`, `LaunchId`, `line_kind` | `claude_code.rs` | where a line becomes a turn, and its dispatch |
| `spawn_result_from`'s usage mapping | `claude_code.rs:2166` | becomes `api_usage`, which both read |
| `agent_token`, `apply_agent_credential`, `TokenEnv` | `crates/rigger-driver/src/claude_auth.rs` | the token in the credential set; the test seam over it |
| `AGENT_TOKEN_VAR` | `crates/rigger-domain/src/spawn.rs` | the ambient token's name |
| `StoreSelection::handed_env` | `src/cli/mod.rs:424` | the driver's `handed_env` values join the set |
| `retention::EPISODIC_TYPES` | `crates/rigger-domain/src/retention.rs` | holds `TYPE_TRANSCRIPT_TURN`, last, from Before launch step 3 |
| `write_stream_line`, `stream_path`, `AGENT_AREAS`, `remove_transcripts` | `claude_code.rs`, `src/cli/run.rs` | unchanged |

**CONSIDERED AND NOT USED.** Turns on `progress/<run>`: `progress::read_run` reads that stream whole
for each reader, the dash's console stream on every poll among them, and `reconcile_open_launches`
reads every run's at each start through `read_all`, which has no type filter. A `critique-` run-id
prefix as the test for recording: the host would read meaning into an id. A `turn_sink` store
handle: it would be set exactly where `beat_source` is, to the store `progress_store` already holds.
Masking per block: a credential sits in a tool input as readily as in a result. Masking every value
the launch is handed: `harness_env` carries the spawn id and a wait ceiling and `opts.env` the build
environment, whose paths an agent prints. Usage on a message's first turn alone (a per-launch
`seen`): the lines of a message never differ in usage (USAGE PER LINE), so clearing the later copies
records less than the stream wrote, and a reader still folds by message id across launches (spec
180). Deleting the raw file at recording: a failed turn write would leave no copy. Recording a
launch's first message through `--replay-user-messages`: it changes the wire every launch reads, and
a first launch's prompt is already `SpawnRequested.prompt`.

**THE TURN RECORD, decided here.** `progress::TranscriptTurn`, a `RunStamped` whose `EVENT_TYPE` is
Before launch step 3's `TYPE_TRANSCRIPT_TURN`, holds `spawn`; `launch` (`u32`, its ordinal); `index`
(`u64`, its order in its launch, from 0); `role` (`assistant`, `user` or `system`); `message` (an
assistant line's `message.id`, else empty); `parent` (the line's `parent_tool_use_id`, empty when
null or absent); `blocks`; and, from C3, `usage`. The event's `recorded_at` is the turn's time. Each
block is a JSON object whose `kind` names it, by the wire block's `type`: `text` as `text {text}`;
`tool_use` as `tool_call {id, name, input}`, the input whole (an edit's old and new text, a shell
command); `tool_result` as `tool_result {id, content, is_error}`, gaining `tail` and `omitted` in
C4; `thinking` as `thinking {bytes}`, its byte count, never the text; any other type
(`redacted_thinking`, `image`) as `other {type}`. A `system/compact_boundary` line's one block is
`compact {trigger, pre_tokens, post_tokens}` from its `compact_metadata`, `post_tokens` absent when
the line carries none. `progress::turns_stream_of(run)` answers `turns/<run>`.

**THE LINE, decided here.** `turn_from_line(line: &Value, secrets: &[String], spawn: &str, launch:
u32, index: u64) -> Option<TranscriptTurn>` sits in `claude_code.rs`, so the host's wire format
stays out of `rigger-domain`. It first takes `redacted(line, secrets)`: a copy of the line in which
each occurrence of each non-empty value of `secrets` inside a string value is replaced by
`[credential]`, the longest value first, object keys untouched. Then, by `line_kind`: `assistant` is
role `assistant`, `message` its `message.id` (empty when absent), a block per element of
`message.content`; `user` is role `user`, a string `message.content` one `text` block, an array a
block per element, any other content or no `message` no block; `system/compact_boundary` is role
`system` with one `compact` block; any other line is `None`. A `tool_result`'s output is its
`content` when that is a string, else its text parts joined in order with "\n", a part of another
type written `[<type>]`; an absent or null `content` is "", and an absent `is_error` is false.

**THE CAP, decided here (C4).** `cap(text) -> (String, String, u64)` answers an output up to 32,768
bytes as itself, "" and 0. Of a longer one it keeps a head ending at the last UTF-8 character
boundary at or before byte 16,384 and a tail starting at the first boundary at or after `len -
16,384`, so the kept bytes never exceed 32,768, and answers `len` minus the bytes kept. A
`tool_result` holds them as `content`, `tail` and `omitted`. No other block is capped.

**THE CREDENTIAL SET, decided here.** Read once per launch: `claude_auth::agent_secret()` (new,
`pub(crate)`) answers `agent_token()`, the value `apply_agent_credential` sets as `AGENT_TOKEN_VAR`,
else a non-empty `AGENT_TOKEN_VAR` the host inherits, which the launch inherits too; then each
non-empty value of the driver's `handed_env` (a server-backed store's connection string; none on
sqlite). The set is these alone, never `harness_env` or `opts.env` (`claude_code.rs:420-425`); a
non-UTF-8 value cannot occur in a JSON line and is left out. The docs of `apply_agent_credential`
("held nowhere else") and `agent_token_set` say the host also holds the value for the launch, to
mask it in turns, and writes no copy of its own; the raw stream file and an unparseable line's
progress record keep what the session printed.

**THE HOST, decided here.** `Driver` gains `record_turns: bool`: true in `run_cli`
(`src/cli/run.rs`, beside `beat_source: Some(&progress)`), false in `CriticHost::critique`, in
`Driver::default()` and in each test literal a row does not set; turns go to `progress_store`. Per
launch, `read_stream` holds `Option<LaunchTurns { secrets, index: u64 }>`, `Some` only with
`record_turns` and a non-empty `opts.run_id`. Each line the loop parses (after the parse at :889,
before `match line_kind(&v)` at :895) goes to the launch's recording: `turn_from_line` at `index`; a
turn built is written through `progress_store::record_turn(self.progress_store, run_id, &turn)`, and
`index` grows by one, written or not. The write's `Err` is dropped, as `record_progress`'s is, so a
failed write never fails the spawn and leaves a gap in its launch's indexes. `record_turn(store,
run_id, turn) -> Result<Position, Error>` appends to `turns_stream_of(run_id)` through
`append_stamped_on(store, stream, run_id, report, what)`, the private body `append_stamped` keeps
for `stream_of(run_id)`. The stub session `write_critique_session` writes
(`tests/common/repo.rs:173`; `write_critique_stub`'s doc, :140) gains one assistant line of one
`text` block and no `error` between its init and its result, so C1's critique row reads a session
that would record a turn were `record_turns` true.

**THE DRAIN, decided here.** `drain_lines` gains the launch's `Option<&mut LaunchTurns>` and records
each line it parses through the same recording, continuing the launch's index, at both endings that
call it, each of a resumed launch still awaiting its `system/init`: the stop of such a session
(:799) and the read error with no result (:1083). A drained `system/init` builds no turn and changes
no closure: `session_gone` when unheld (:801, :1085), the held close (:803-809, :1087) otherwise;
the drained turns stay the closed launch's, and the fallback's fresh launch takes the next ordinal,
its turns from index 0 again. The C2 fixtures' first assistant line stands for lines the real wire
writes after an init.

**USAGE PER LINE, decided here (C3).** `progress::Usage { input, output, cache_creation, cache_read
}` (`u64` each) serializes as `spawn_result_from` writes `meta.usage` today. `api_usage(v: &Value)
-> Usage` (`claude_code.rs`) reads `input_tokens`, `output_tokens`, `cache_creation_input_tokens`
and `cache_read_input_tokens`, a missing one as 0; `spawn_result_from` writes `meta.usage` through
it, the JSON unchanged, and `turn_from_line` gives each assistant line whose `message.usage` is a
JSON object its `usage`, never cleared. A finished spawn's figures stay `meta.usage`; the console's
one figure is spec 180's. Observed in the survey (Notes; decision
`ruling-console-one-token-figure`), asserted by no test: the lines of one message id never differ in
usage; a message spans one to three lines, one per content block; a line's `output` is the count at
its message's stream start, and the final output appears on no assistant line (summed once per id,
0.7 to 15% of the result's); input and both cache counts, summed once per distinct id, equal the
result's in 15 of 19 sessions, and the 4 that differ called the server-side advisor tool, which the
result counts and no line carries; a later attempt resuming an earlier attempt's session, as a new
spawn id and process, reports its own process's usage alone and repeats no message id of the earlier
one. No line carried a non-null `parent_tool_use_id`, and no spawn a second launch file: sub-agent
lines and a relaunch's result are not asserted.

**THE READERS, decided here.** No reader of the progress store reads a turn: each names
`progress/<run>` (`stream_of`, as `progress::read_run`, `launch_records` and the gate script's
`progress_rows` do) or the `progress` prefix (`reconcile_open_launches`, `src/cli/run.rs:931`,
scoped to `proj-<id>-progress`, which no `proj-<id>-turns/` stream starts with), and none reads the
store unprefixed. No migration moves a turn: `migrate_identity_at` renames `events.db` streams
alone, and `run_cli` runs it on sqlite (`src/cli/run.rs:1049`) before opening `progress.db` (:1051).

**THE DOCS, decided here.** Each site is restated by the criterion named. Spec 180 owns the
addendum's token-burn sentence (§3 :185-187) and `crates/rigger-dash/src/dash.rs:2720-2723`, spec
181 its finding link (§3 :188-189).

| Site | Restated to say | Criterion |
|---|---|---|
| `docs/architecture-addendum-claude-code-integration.md` §4.2, the `assistant`, `user` row, and "The raw stream is written beside the spawn's scratch and deleted once its turns are recorded." | in a loop run each such line and each `system/compact_boundary` the loop reads appends one `TranscriptTurn` to `turns/<run>`, credentials masked; the raw stream goes with the run's agent areas at teardown or a critique's spawn reap, never a source of turns | C1 |
| the same row; `drain_lines`' doc; `spawn_result_from`'s doc | a drained line is recorded too; each assistant turn carries its line's usage; `meta.usage` is written through `api_usage` | C2; C3 |
| `docs/architecture-addendum-mission-control.md` §3 "Transcript sources", "What is recorded", "When" | the host is the one source (no editor-session source, no tailer, no ingestion at `rigger result` or `rigger step`); THE TURN RECORD and THE LINE on `turns/<run>`; the credential mask | C1 |
| §3 "What is recorded", its cap clause and its per-message usage clause | the cap as THE CAP; each assistant turn's usage as its line's | C4; C3 |
| §1 :39-41, §9 :548, §10 :555 | steps are recorded by no spec; no ingestion writes the progress store; no ingester records a session not found | C1 |
| the Delivery row for 99, and "Seven specs and one amendment." (:584) | this spec's four claims; the sentence without a count | C1 |
| `crates/rigger-domain/src/docs.rs:986-990`, the `progress.db` bullet, and the re-rendered `skills/rigger-reset-store/SKILL.md` | the file also holds each loop run's session turns on `turns/<run>`, their only recorded copy | C1 |
| `docs/handbook/tools-and-context.md:68` | progress lines sit on `progress/<run>`, and a loop run's session turns on `turns/<run>` beside it | C1 |
| `claude_code.rs:1025-1031` (`read_stream`'s `_` arm) and `:106-111` (`Driver::progress_store`); `progress.rs` module doc (1-21) and `RunStamped` doc (56-59) | user turns are recorded as turns; the store also takes `TranscriptTurn` | C1 |

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- New names: those the four criteria OWN, and `TYPE_TRANSCRIPT_TURN`. One new event type,
  `TranscriptTurn`, a progress-store record never appended to `events.db`, declared once by Before
  launch step 3's commit; no unit diff adds a `TYPE_` const. No config key, verb or flag.
- No interim tree carries a non-test function no non-test code calls.
- An operator line or string a criterion adds to a file `tests/prompt_surface_sweep.rs` qualifies
  takes its `ALLOW_LIST` entry in that criterion.
- No recorded real session is committed: each row states the lines it needs in its own table.

## Done when

- [ ] a test proves A SESSION'S TURNS ARE IN THE LOG. A `turn_from_line` table in `claude_code.rs`
  over lines in the recorded shape: an assistant line's text, an `Edit` call kept whole as
  `tool_call`, a thinking block as its byte count and a `redacted_thinking` block as `other`; a set
  `parent_tool_use_id` as `parent` and a null one as empty; an assistant line with no id as an empty
  `message`; a user line's string content as one `text` block, and null content as no block; a
  string tool result; two text parts and an `image` part as "a\nb\n[image]"; no `content` and no
  `is_error` as "" and false; a compact boundary with and without `post_tokens`; `system/init`,
  `system/api_retry` and `result` lines as `None`; a tool result printing
  `CLAUDE_CODE_OAUTH_TOKEN=<token>`, a `Bash` input echoing the token and a connection string
  holding it, each holding `[credential]` with the rest intact; an empty value changing nothing. An
  `agent_secret` table in `claude_auth.rs` under `TokenEnv`: the rigger-named token alone, the
  ambient alone, both (the rigger-named), neither and an empty one (none). Under `TokenEnv`, a
  scripted session (`tests/fixtures/claude-code-scripted-stream-agent.sh`) whose tool result prints
  the rigger-named token records `[credential]`. In `tests/claude_code_stream_periphery.rs`: a
  launch with `record_turns` records one turn per assistant, user and compact line on `turns/<run>`,
  indexed from 0 under its ordinal, and `progress::read_run` of the run reads none; a relaunch's
  turns carry the next ordinal from 0; a launch without `record_turns`, and one with an empty run
  id, record none; a `handed_env` value a tool prints is `[credential]`. In
  `tests/spec_critique_periphery.rs`, a critique over its stub session, whose assistant line would
  build a turn, leaves no `TranscriptTurn` in `progress.db`. This criterion OWNS `TranscriptTurn`
  with every field but `usage`, `tail` and `omitted`; `turns_stream_of`; the stub's assistant line;
  `turn_from_line`; `redacted`; `agent_secret` and its two docs; `append_stamped_on`; `record_turn`;
  `record_turns` at every literal; `LaunchTurns`; the loop's recording; THE READERS; its DOCS rows;
  and these rows. THE DRAIN is C2's, USAGE PER LINE C3's and THE CAP C4's.
- [ ] a test proves A DRAINED LINE IS A TURN. `tests/fixtures/claude-code-resume-ending-agent.sh`
  gains `silent-then-spoke` and `unreadable-then-spoke`, which print an assistant line first and,
  where `silent-then-retried` and `unreadable-then-retried` print their retry line, an assistant
  line and a user line. In `tests/claude_code_stream_periphery.rs`, a launch with `record_turns`
  ending each way (the first under a bounded agent, as the `silent-then-retried` row) records the
  first line at index 0 and the drained two at 1 and 2 under one ordinal. This criterion OWNS THE
  DRAIN, its DOCS rows, the two endings and these rows.
- [ ] a test proves A TURN CARRIES ITS LINE'S USAGE. An `api_usage` table in `claude_code.rs`: four
  keys read, a missing key and a null usage as 0. In the `turn_from_line` table, an assistant line
  carrying `message.usage` holds it and a user line holds none. In `claude_code.rs`'s tests, a
  launch's recording fed three lines of one message id and one of another writes four turns, the
  three of the one id each carrying its usage and id unchanged. `spawn_result_from`'s three tests
  pass unchanged. This criterion OWNS `Usage`, `api_usage`, the `usage` field, `spawn_result_from`'s
  switch, its DOCS rows and these rows.
- [ ] a test proves A TOOL RESULT KEEPS ITS HEAD AND TAIL. A `cap` table in `claude_code.rs`: a
  32,768-byte output whole, "" and 0; a 40,000-byte output as a 16,384-byte head and tail and 7,232;
  a head cut inside a multi-byte character ending at the boundary before it and a tail cut inside
  one starting at the boundary after it, the kept bytes at most 32,768 and the count `len` minus
  them. In the `turn_from_line` table, a 40,000-byte tool result holds the head as `content`, the
  tail as `tail` and 7,232 as `omitted`. This criterion OWNS THE CAP, `cap`, the `tail` and
  `omitted` fields, its DOCS row and these rows, NOT C1's recording.

## Notes

**The usage survey.** `~/.cache/rigger/drafts/console/usage_survey.py --table <files>`, run read
only over the 19 finished session streams of one run, prints numbers only.

**Existing tests that touch these surfaces.**

| Test | Before | After |
|---|---|---|
| `the_episodic_and_perception_lists_are_exactly_the_decided_ones`, `every_declared_event_type_sits_in_exactly_one_class_list` (`tests/event_classes_are_one_table.rs`) | 21 episodic types, "twenty-one" | `TranscriptTurn` appended last, "twenty-two"; the second passes with the entry (Before launch, step 3) |
| `folding_every_episodic_type_leaves_the_served_graph_as_it_stood_and_a_decision_after_them_lands` (`tests/event_classes_periphery.rs:141`) | `pos` 41, "twenty-one"; d2 at 42 (:193, :208, :212) | 42, "twenty-two"; d2, its expected edge and its message at 43 (Before launch, step 3) |
| `folding_each_episodic_type_writes_its_applied_row_and_leaves_the_projection_unchanged` (`crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs`); `the_store_refuses_exactly_the_types_the_class_table_answers_derived` (`tests/derived_append_refusal_periphery.rs`); the `episodes_archived` rows and the episodic filter at `tests/cli.rs:15332` | | unchanged: one more iteration; `TranscriptTurn` is not derived; none reaches `events.db` |
| `spawn_result_from`'s three tests (`claude_code.rs`) | | unchanged: `api_usage` writes the same JSON (C3) |
| each `Driver` literal: `claude_code.rs`'s `Default` (:172-183), its one there, whose test literals take it from `..Driver::default()`; `src/cli/critique.rs`, `src/cli/run.rs`, `tests/claude_code_launch_wire_periphery.rs` (4), `tests/claude_code_spawn_config_periphery.rs` (1), `tests/claude_code_stream_periphery.rs` (8) | | gains `record_turns` (C1) |
| every test reading the critique stub session: `tests/spec_critique_periphery.rs` through `stub`, `stub_then` (:189, :194) and `write_critique_stub_reporting`, 42 of whose `assert_eq`s compare stdout or stderr whole; `tests/new_run_critique_refusal_periphery.rs` (stdout whole at :1091) and `tests/plan_critique_spec_defect_stop_periphery.rs:457`, through `write_critique_stub_then` and `tests/common/cli.rs`'s `record_critique` (:991) and `record_clean_critique` (:1011, stdout whole) | an init and a result | unchanged: the host reads an assistant line only through `message_error` (`claude_code.rs:968-970`), none for a line with no `error`, and a critique records no turn, so stdout, stderr and the result stay as they were (C1) |
| the `HeldEnding` rows (`tests/claude_code_stream_periphery.rs`) | | unchanged: `record_turns` is false; C2 adds its rows beside them |
| `launch_applies_opts_env_and_inherits_the_ambient_credential_untouched`, `launch_hands_the_rigger_named_token_to_the_spawn_only` (`claude_code.rs`) | | unchanged: the set masks turns, never the environment |
| `tests/prompt_surface_sweep.rs`'s `ALLOW_LIST` | | an entry for each qualifying line a criterion adds |

**Corners.**

- Concurrent: parallel spawns append to one `turns/<run>` under distinct `spawn` values, each launch
  with its own `LaunchTurns`. Each append is one short transaction, so the other writers on
  `progress.db` (`record_launch`, which fails its launch on a busy store, `SupervisorBeat`, an
  agent's `rigger progress`) wait well under `busy_timeout`; a lost write is a gap in its indexes.
- Repeated: the host builds each line once. Crash: a host that dies mid-launch leaves the turns
  written before it. Relaunch: it takes the next ordinal, so its turns never share a key with an
  earlier launch's, and they open on the session's reply, its first message not being echoed.
- Lost: as at HEAD, a line still in the channel becomes no turn at the silence stop (:811), the
  launch-fault stop (:941), the child-exited exit (:833), the post-result silence break (:838-846),
  a read error after the result (:864-870) or one on a launch not awaiting init (:881).
- Credential: a value split across two strings, or printed transformed, is not matched. Recorded as
  printed: an inherited credential other than the agent token (`ANTHROPIC_API_KEY`, which
  `launch_applies_opts_env_and_inherits_the_ambient_credential_untouched` shows inherited), a token
  handed through `opts.env`, and a credential a tool reads from a file. A launch on a stored login
  has an empty set on sqlite.
- Usage: a failed turn write loses that line's reading alone; a resumed session repeats no message
  id of an earlier one (USAGE PER LINE), so a fold by id counts each message once. A sub-agent's
  turns would be the spawn's, marked by `parent`; none has been observed.
- Growth: until spec 181 lands, every run's turns stay in `progress.db`, `tool_call` inputs and text
  whole; spec 181's reaper removes them. Existing data: a run's turns start at its first launch
  under a spec-99 binary; no reader presents a partial run's turns as the whole run.

## Landing order

C1, then C2, C3 and C4 in any order: each extends C1's recording, and each interim tree records
every loop-read line as C1 leaves it.

## Before launch (operator)

1. Amend specs 95 and 97 so neither relies on `StepTaken` or a session-file ingester.
2. Commit this spec on `main` with `tests/spec_lint.rs` re-pinned.
3. Before `rigger run` starts, land one commit on `main` and merge it into the run branch:
   `progress::TYPE_TRANSCRIPT_TURN = "TranscriptTurn"`, `pub`, with its doc, beside
   `TYPE_SUPERVISOR_BEAT` (`progress.rs:579`); it appended last to `retention::EPISODIC_TYPES`
   (`retention.rs:105`, 22 entries), its `pub` non-test reader, so no dead-code or clippy gate fails
   on that commit alone; and Notes rows 1-2's re-pins, so the class tests pass. Both
   `no-new-event-type` forms (`.rigger/gates/content.sh:147-185`) then diff from a base declaring
   the value and pass on every later tree. No criterion owns these lines.
