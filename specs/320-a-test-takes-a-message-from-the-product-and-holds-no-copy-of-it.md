# 320: A test takes a message from the product and holds no copy of it

## Goal

The owner's rule is that no test asserts what wording says. A trace on 1 Jan read 631 test
bodies and classed the rest by script. It found about 1,100 tests that prove a behaviour and
pin a sentence on the way, and 15 that assert a sentence and nothing else. Most of the 1,100
are changed as they are next touched; this spec does the part that is cheap now.

- About thirty shared test helpers each hold a hand-written copy of a sentence the product
  prints or hands to an agent. Every test that uses one fails when that sentence is reworded,
  about 300 tests by the trace's count. Re-pointing a helper at the product's own text frees
  all its users in one edit.
- Half of those sentences are built inside the binary (`src/cli`, declared by
  `src/main.rs:8`), where no integration test can name them. That is why the copies exist.
- Fifteen tests assert only wording. Thirteen of them also show which case says something,
  and can keep that without the sentence.

## What exists today

- `tests/` can name the root library `rigger` (`src/lib.rs`) and the workspace crates. It
  already fills a product text with `fill`, as `question_rows` does
  (`tests/common/fixtures/questions.rs`).
- The texts an agent reads are `pub const`s in each crate's `prompt_surface` module, each
  listed in a registry group (`crates/rigger-domain/src/prompt_surface.rs`,
  `crates/rigger-conductor/src/prompt_surface.rs`, `crates/rigger-driver/src/prompt_surface.rs`,
  `src/prompt_surface.rs`).
- The sentences `rigger reset`, `rigger setup`, `rigger graph` and `rigger run` print to an
  operator are `format!` and `println!` literals inside private functions of `src/cli`.
- Eight or more helpers carry a comment that the sentence is spelled whole on purpose, so that a
  sentence added to the product's text is noticed (`question_ask_about`, `ALREADY_ASKED`,
  `ALREADY_DECIDED` in `tests/common/fixtures/questions.rs`).
- The instruction every agent reads says a test compares a message against the product's own
  constant, function or error kind (`.rigger/instructions/tests-prove-behaviour.md`).

## Constraints

- Hyphens, not em dashes.
- Every gate green.
- No character of any sentence the product prints or hands to an agent changes. A sentence
  that moves is moved whole, and the reviewer reads it against the line it left.
- No new event type.
- The comments that say a helper is spelled whole on purpose go: a changed text is read by
  the reviewer of the change, and a test that copies it is what this spec ends.
- A helper keeps its name. Where its sentence is built at run time and the helper is a
  constant today, it becomes a function and its call sites change only to call it. No
  assertion and no expected value changes in any test that uses a helper.
- A helper may move to another fixture file, with what it is built from, so that only crates
  able to name its text compile it. A crate whose own unit tests use a moved helper may gain
  a `#[cfg(test)]` mount and alias in its `lib.rs`. No crate gains a dependency, a
  dev-dependency included.
- A test of the very function a helper would call keeps its own literal: comparing a
  function's output with itself proves nothing. Such tests are not in this spec.

## Done when

- [ ] Each helper in table 1 of Notes takes its sentence from the product item named beside
  it and holds no copy of it. Where the item is a template, the helper fills it with `fill`.
  Files under `tests/` change, and the `#[cfg(test)]` lines Constraints allows; no product
  code does. This criterion adds no test: its proof is that every test using those helpers
  passes with no assertion and no expected value changed. This criterion OWNS the helpers of table 1; a helper whose sentence is built
  in the binary is criterion 2's.
- [ ] Each sentence in table 2 of Notes has one home, a `pub fn` or `pub const` in the new
  library module `operator_lines` of the root package (`src/operator_lines.rs`, declared in
  `src/lib.rs`); the binary prints it from there, and the helper beside it in the table calls
  it and holds no copy. `spec_defect_halt` is made `pub` where it is and moves nowhere. What
  each command prints is unchanged. This criterion adds no test: its proof is that every test
  using those helpers passes with no assertion and no expected value changed, and the
  reviewer reads each moved sentence against the line it left. Landed as one piece, because
  a sentence moved without its helper re-pointed leaves two copies, which is what the
  criterion ends. This criterion OWNS `operator_lines`, the `src/cli` lines it takes and the
  helpers of table 2; it adds nothing to a `prompt_surface` registry, since no agent reads
  these lines.
- [ ] The fifteen tests in table 3 of Notes hold no sentence. The two marked remove are
  removed. Each of the other thirteen keeps every assertion it makes that holds no sentence,
  and in place of the sentence asserts what the table says remains; where the table names a
  constant to add, it is private to the file it is used in.
  This criterion OWNS those fifteen tests; the helpers are criteria 1's and 2's.

## Notes

PS is `crates/rigger-domain/src/prompt_surface.rs`. Helpers are under `tests/common/` unless a
path says otherwise. Line numbers are of main at `8a08e08`.

Table 1, the product's text a test can name today:

| Helper | Takes its sentence from |
|---|---|
| `what_an_answer_does` (`fixtures/questions.rs:38`) | `ANY_ANSWER_DOES` (PS:404) |
| `waiting_on` (`fixtures/questions.rs:46`) | `Waiting::line` (`crates/rigger-domain/src/questions.rs:758`) |
| `waiting_hold` (`fixtures/questions.rs:54`) | `WAITING_HOLD` (PS:631) |
| `told_line` (`fixtures/questions.rs:164`) | `QUESTIONS_ASKED_ROW`, `QUESTIONS_ASKED_STANDS`, `QUESTIONS_ASKED_OPEN` (PS:664-671) |
| `ALREADY_ASKED` (`fixtures/questions.rs:155`) | `QUESTIONS_ASKED` (PS:654) |
| `ALREADY_DECIDED` (`fixtures/questions.rs:198`) | `DECIDED_BEFORE` (PS:683) |
| `decision_line` (`fixtures/questions.rs:204`) | `TELLING_DECISION` (PS:690) |
| `question_ask_about` (`fixtures/questions.rs:105`), which moves with `ask_counts` to `fixtures/plan_critique.rs`, a file the conductor and the root alone compile | `QUESTION_ASK` (`crates/rigger-conductor/src/prompt_surface.rs:340`), its `{spec}` filled as the conductor fills it, as a JSON string |
| the strings of `ground_rows` (`fixtures/questions.rs:628`), the four it accepts included | `CLAIM_LACKS_GROUND`, `CLAIM_LACKS_CONTRADICTION`, `CLAIM_LACKS_HARM`, `CLAIM_LACKS_UNCLEAR` (PS:501-514); `CLAIM_CONTRADICTION` with `CLAIM_TEXT`, `CLAIM_FORCES`, `CLAIM_HARM`, `CLAIM_UNCLEAR` with `CLAIM_READING` (PS) |
| the refusals of `claim_rows` (`fixtures/questions.rs:725`) | `CLAIM_REFUSED_LACKS`, `CLAIM_REFUSED_RULES`, `CLAIM_REFUSED_HELD`, `CLAIM_REFUSED_NO_QUESTION` (PS:364-392), `ANSWER_REFUSED_RULES` (PS:346) |
| `unsure_text`, `answered_text`, `claimed_text` (`cli.rs:2186`-`:2199`) | `ANSWER_UNKNOWN_LINE` (PS:425), `ANSWER_LINE`, `CLAIM_LINE` (PS) |
| `question_line` (`cli.rs:2138`), and the `(replaced)` mark of `answers_said` (`cli.rs:2178`) | `QUESTION_LINE`, `QUESTION_CHOICE`, `ANSWER_REPLACED` (PS) |
| `REBUILD_OWED_TEXT` (`cli.rs:2632`) | `contextgraph::REBUILD_OWED` (`crates/rigger-domain/src/contextgraph.rs`) |
| `SAID_AT_WORK` (`cli.rs:1919`) | `TELLING_MESSAGES` (PS:697) |
| `HEARD_OF_THE_OWNER`, `HEARD` (`tests/messages_between_clones_periphery.rs:71`, `:62`) | `OWNERS_WORDS` (PS:733), `MESSAGES` (PS) |
| `not_a_grain` (`lens.rs:149`) | the `Display` of `NotAGrain` (`crates/rigger-domain/src/community.rs:62`) |
| `not_folded` (`fixtures/fold.rs:273`) | `contextgraph::not_folded` (`crates/rigger-domain/src/contextgraph.rs:1002`) |
| the tail of `emit_folded_line`, `EMIT_FOLDED_ENDING` | `contextgraph::fold_clause` (`contextgraph.rs:1007`) |
| `progress_frame`, `cli_progress_frame`, `headless_progress_frame`, `DRIVER_SEPARATOR` (`fixtures/spawn.rs:237`-`:260`), which move to a fixture file the driver and the root alone compile | in `crates/rigger-driver/src/prompt_surface.rs`: `PROGRESS_LINE` (`:14`) for `progress_frame`, `CLI_PROGRESS_VERB` (`:18`) for `cli_progress_frame`, `STREAM_PROGRESS_VERB` (`:23`) for `headless_progress_frame`, and `PROGRESS_FRAME` (`:10`) filled with an empty task for `DRIVER_SEPARATOR` |

Table 2, sentences built in the binary today:

| Helper | Where the binary builds the sentence |
|---|---|
| `LOST_FOLD_REBUILD_LINE`, `OLDER_RULE_REBUILD_LINE`, `BOTH_CAUSES_REBUILD_LINE` (`cli.rs:2610`-`:2620`) | `src/cli/setup.rs:1521` |
| `REBUILT_LINE`, `rebuilt_through_the_head` (`cli.rs:2636`-`:2640`) | `src/cli/setup.rs:1533`, `rebuild_progress_line` (`setup.rs`) |
| `pruned_from_the_rebuilt_graph` (`cli.rs`) | `pruned_line` (`src/cli/hygiene.rs:1275`), `setup.rs:1534` |
| `caught_up_line`, `catch_up_skipped_line`, `catch_up_failed_line` (`fixtures/cursor.rs:173`-`:189`), which move to a fixture file the root alone compiles | `src/cli/setup.rs:1598`-`:1620` |
| `SEEDING_SKIPPED_LINE` (`cli.rs:2664`) | `src/cli/setup.rs:1545` |
| `LOG_LEFT_AS_IT_STANDS_LINE` (`cli.rs:3077`) | `src/cli/hygiene.rs:655` |
| `moved_away` (`cli.rs:3102`) | `moved_away` (`src/cli/onto.rs:30`), with `ONTO_USAGE`, which it is built from |
| `item_deleted_line`, `item_kept_line` (`fixtures/item_reap.rs:75`, `:103`) | `src/cli/hygiene.rs:1538`, `:1542` |
| `closed_unit_line` (`fixtures/item_reap.rs:67`) | `src/cli/hygiene.rs:1354` |
| `STEP_LOCK_REASON` (`fixtures/liveness.rs:6`) | `live_writer_reasons` (`src/cli/hygiene.rs:721`) |
| `refused_new_run` (`cli.rs:1334`) | `src/cli/run.rs:2193` |
| the head of `emit_folded_line` | `src/cli/graph.rs:984` |
| `spec_defect_halt_text` (`fixtures/plan_critique.rs:210`) | the private function `spec_defect_halt` (`crates/rigger-conductor/src/conductor.rs:3704`) |

Table 3, the fifteen tests that assert only wording:

| Test | What remains |
|---|---|
| `prior_failure_summary_names_only_the_halted_commit_when_it_is_the_sole_failure` (`crates/rigger-conductor/src/conductor/tests.rs:1739`) | the summary contains the commit it was given |
| `district_purpose_uses_the_curated_table_when_present` (`crates/rigger-console/src/console/map.rs:1283`) | two names of one district answer alike, and a curated name answers something other than itself |
| `each_peers_contract_states_the_line_and_its_rank` (`crates/rigger-dash/src/mcpserver.rs:2455`) | remove |
| `a_refusal_says_what_a_grain_is` (`crates/rigger-domain/src/community.rs:785`) | the refusal contains the value refused |
| `each_label_names_its_referenced_by_entry` (`crates/rigger-domain/src/contextgraph.rs:2312`) | each `REFERRED_BY` entry ends with its label of `REFERRER_LABELS` |
| `a_launch_watched_for_a_keeper_that_failed_its_probe_says_so` (`crates/rigger-driver/src/driver/claude_code.rs:4311`) | exactly one line, containing the probe's own reason |
| `a_launch_whose_host_chose_no_containment_says_so` (`claude_code.rs:4319`) | exactly one line, not the line of a failed probe |
| `a_host_without_process_descriptors_says_its_sessions_are_signalled_by_pid` (`crates/rigger-process/src/reap.rs:2754`) | the line contains the reason it was given |
| `a_kernel_without_process_descriptors_says_so` (`reap.rs:3744`) | the reason differs from a refused descriptor's and holds no error text |
| `a_refused_process_descriptor_names_the_error` (`reap.rs:3749`) | the reason contains the error's own text |
| `format_stats_spawn_timing_reports_no_spawns_when_none_recorded` (`src/cli/mod.rs:12836`) | the output holds a private constant added for the line at `src/cli/mod.rs:3466`, which the two tests below it read too |
| `init_with_the_rust_set_writes_and_names_its_implementer` (`src/cli/setup.rs:3907`) | the file written equals the implementer text of `scaffold/rust/set.yml`, read from that file; which agent files are written and reported, and which stages run the implementer, stay asserted |
| `scaffold_summary_names_the_appended_ignore_lines_as_keeping_runtime_files_untracked` (`src/cli/setup.rs:4314`) | one line, containing the entries added |
| `rigger_help_of_a_command_prints_only_its_usage_entry` (`tests/cli.rs:28424`) | the output equals the whole entry `usage_entries_of` takes for that command from what `rigger help` prints; the exit status and the empty stdout stay asserted |
| `each_sentence_of_a_copy_is_spelled_once_in_the_page` (`tests/console_saved_copy_periphery.rs:710`) | remove |

## Out

- The other tests that pin a sentence on the way to proving a behaviour, about 1,100. Each is
  changed when the piece that touches it rewords what it pins, as the instruction says.
- `refusal_line` (`tests/common/cli.rs:3088`). It adds the `rigger: ` prefix and holds no
  sentence.
- `REFUSED_DECLARATIONS` (`tests/common/fixtures/build_env.rs:84`), with `WRAPPER_RETIRED` and
  `CACHE_DIR_RETIRED` beside it. The table is the only literal the test of
  `BuildEnv::declared` itself has, and several of its rows differ in the refusal alone.
- `RETRIES_BY_ITSELF` (`tests/common/fixtures/events.rs:282`). Its file is compiled in the core lane,
  which leaves out the module that holds the product's constant.
- Copies the trace saw and did not trace to their product line: `kept_branch_line`,
  `HOLDS_LATER_COMMITS`, `no_commit_is_the_item`, the `GIT_LISTS_` constants,
  `one_registration_reason`, `live_run_refusal_line`, `reclaimed_line`,
  `unresolved_scratch_root_refusal`, `nameless_copy_refusal`, `LANGUAGE_NEUTRAL_IMPLEMENTER`,
  `printed_of_questions` and `moved` (`tests/common/episodes.rs:117`). They wait for a piece
  that touches them.
- Sentences of the console page, which are in its script and not in Rust.
- The seven sweeps of `src/cli/setup.rs` that ban listed words in shipped text. A reworded
  text does not fail them unless it uses a banned word.
