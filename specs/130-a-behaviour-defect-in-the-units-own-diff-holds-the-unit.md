# 130 - a behaviour defect in the unit's own diff holds the unit

## Goal

The built-in review rule, the `## When you review` section of
`crates/rigger-domain/src/instructions/working-discipline.md`, blocks a change on wrong code, which
it glosses as the change doing the wrong thing or breaking something. The gloss leaves four
readings open, and under each of them a reviewer files a behaviour defect in the unit's own diff as
a note. The unit then integrates with the defect open and the check-in fixes it later. The four
readings are:

- the defect breaks no test or gate;
- no Done-when criterion names the behaviour;
- the code looks older than the unit;
- the spec does not say what the code must do there.

This spec rewrites the rule's words so that they state two things. A behaviour defect in the unit's
own diff is wrong code, a blocking class. A blocking finding of that class names the input or state
that reaches the defect. It changes exactly two sentences of that section and the two entries of
the test fixture `WHEN_YOU_REVIEW` that pin them.

OUT of scope:

- the project and seed personas;
- the handbook pages;
- the adjudicator's verdict line and the conductor's reading of it;
- the check-in stage and its notes;
- an operator file that replaces or switches off the working-discipline built-in;
- a finding against a spec's own text.

## Design

**THE ONE MECHANISM, decided here.** The review already sorts each upheld finding into one of two
classes:

- **Blocking.** The adjudicator puts the finding in its verdict's `required` list and rejects, and
  the unit goes back for another round. It does not integrate while the finding is open.
- **Note.** Every other upheld finding is a note. The workflow's check-in stage, where it has one,
  fixes the run's notes once.

The review rule's words decide which class a finding goes in. The built-in instruction layer
composes them, once, into the system prompt of every review tier: the lens, the adversary and the
adjudicator. This spec changes those words and nothing else.

No code mechanism is added. A check that a behaviour defect never reaches the notes would need a
class on each finding, and the verdict carries none. The adjudicator's reading of the rule is
therefore the gate, the same trust the rule places in it for an unmet criterion or a missing test.

**THE REVIEW RULE'S WORDS, decided here.** Two sentences of the `## When you review` section are
replaced in place. Every other sentence of the section keeps its bytes and its place. That includes
the note sentence, which begins "Every other finding".

1. The classes sentence becomes:

   > A finding blocks the change only when it is one of three classes: (a) wrong code - a
   > behaviour defect in the unit's own diff, that is, code the diff adds or changes doing, on an
   > input or state that can reach it, something other than what the spec states or, where the spec
   > is silent, what its callers need, or code the diff leaves alone breaking because of the diff,
   > however unusual the input or small the effect and whether or not a Done-when criterion names
   > the behaviour; (b) a Done-when criterion the change leaves unmet; (c) a missing test for a
   > behaviour a Done-when criterion names.

2. The naming sentence becomes:

   > A blocking finding names its class and, for (a), the input or state that reaches the defect,
   > for (b) or (c), the criterion it reads; a verdict whose findings are all notes is an approval,
   > and a rejection requires only its blocking findings.

**THE READING, decided here.** Each case below falls in exactly one class by the words alone.
"Sentence 1" and "sentence 2" are the two sentences above.

| Case | Class | What decides it |
|---|---|---|
| Code the diff adds that mishandles an unusual but reachable input. Its effect is small and no criterion names it. | (a) | Sentence 1's closing conditions: the input's rarity, the effect's size and a criterion's silence do not matter. |
| Code the diff leaves alone that now breaks because of the diff. Example: a shared test build that no longer compiles because of a platform-gated parser the diff adds. | (a) | Sentence 1's second branch: untouched code that the diff breaks. |
| Code on which the spec is silent, which does something its callers do not need. | (a) | Sentence 1's measure: the spec decides first, and the callers decide where the spec is silent. |
| A defect in lines the diff leaves alone, in a file the diff changes, which the diff neither reaches nor worsens. | note | Neither branch of sentence 1 holds it, so the unchanged note sentence takes it. The diff is read by line, not by file. |
| Code that does what the spec states, where the reviewer holds that the spec is wrong. | not (a) | Sentence 1's measure puts the spec first. A finding against the spec's text is outside this rule, and the verdict's `spec-ambiguity` cause keeps its meaning. |
| A suspected defect for which the reviewer can name no input or state that reaches it. | not (a) | Sentence 1's reach condition fails, and sentence 2 makes the reaching input part of an (a) finding. |
| A design principle bent while no behaviour is wrong. | note | The unchanged note sentence. |

**THE PINS, decided here.** `WHEN_YOU_REVIEW` in `tests/common/fixtures/instructions.rs` keeps its
ten entries. Its entries 4 and 9, counted from zero, become sentences 1 and 2, wrapped the way the
file wraps its strings.

No index moves, so the following stay true and are not changed:

- the fixture's doc comment;
- the doc of `the_working_discipline_body_holds_the_review_method_under_when_you_review`;
- the slice `WHEN_YOU_REVIEW[6..9]` in
  `every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in`, which
  still names the check-in, check-each-note and no-record sentences;
- the `BUILTIN` doc comment in `crates/rigger-domain/src/instructions.rs`.

## Global constraints

- Use hyphens, not em dashes. U+2014 fails the style gate.
- Both feature lanes stay green.
- Add no function, type, constant, event type, verdict field, config key or verb. Only the two
  sentences and their two fixture entries change.
- The new words name no programming language, tool or build system. These tests read the built-in
  text and pass unchanged:
  - `the_built_in_layer_and_the_reviewer_discipline_name_no_language` (`src/cli/setup.rs`);
  - `instructions_prints_a_built_in_layer_that_names_no_language` (`tests/cli.rs`);
  - `no_size_limit_sentence_ships_in_any_agent_instruction_or_handbook_text` (`src/cli/setup.rs`).

## Done when

- [ ] a test proves the shipped working-discipline built-in holds THE REVIEW RULE'S WORDS in place:
  `the_working_discipline_body_holds_the_review_method_under_when_you_review` in
  `src/cli/setup.rs`, unchanged, matches the whole `## When you review` section against
  `WHEN_YOU_REVIEW` carrying THE PINS' two entries. A body or a fixture that keeps an old sentence
  fails it, and so does one changed alone.
  `every_review_spawn_receives_each_method_left_to_a_built_in_once_through_its_system_prompt` in
  `tests/unified_traversal_grounding.rs`, unchanged, shows that the lens, the adversary and the
  adjudicator each receive each new sentence once in the system prompt and never in the task
  prompt. This criterion OWNS the two sentences in
  `crates/rigger-domain/src/instructions/working-discipline.md` and entries 4 and 9 of
  `WHEN_YOU_REVIEW` in `tests/common/fixtures/instructions.rs`.

## Notes

**Corners.**

- A reviewer whose rule comes from an operator file replacing the working-discipline built-in reads
  that file's words, not these.
- A base defect in code the diff leaves alone, which the diff newly reaches or worsens, is the
  diff's. Sentence 1's second branch covers it.
- A finding that names its class as (a) but gives no reaching input does not meet sentence 2.
  Whether to uphold it is the adjudicator's call, as it is for a (b) finding that names no
  criterion.

**OUT of scope.** These keep their words, and each stays true under the new sentences.

- `.rigger/agents/adjudicator.md`, `adversary.md`, `architecture-reviewer.md` and `sdet.md`, and the
  seed personas in `src/cli/setup.rs`'s `SCAFFOLD_AGENTS`. Each defers to the review rule or
  restates its three classes.
- `docs/handbook/agentic-sdlc.md` and `docs/handbook/authoring-agents.md`, which restate the three
  classes.
- The `.rigger/workflow.yml` comment on the review panel.
- The verdict line's `required`, `upheld` and `cause` fields and the conductor's checks on them.
- `UPHELD_PROTOCOL`, `UPHELD_NOTES`, `REQUIRED_PROTOCOL` and `REVIEW_FINDING_PROTOCOL` in
  `crates/rigger-conductor/src/prompt_surface.rs`.
- The check-in stage, `notes_block`, and the run-notes header and closing.
- Any count or metric of findings in the run evaluation.

**Landing order.** One unit, in two commits.

1. The red commit changes the two fixture entries. The setup pin then fails on the base body.
2. The green commit changes the two sentences in `working-discipline.md`, and the pin passes.

No function is added, so no interim tree carries one.

**Before launch (operator).**

1. The commit that adds this spec re-pins `tests/spec_lint.rs`'s corpus totals.
2. After landing, rebuild and install the binary and run `rigger setup` here. The built-in is
   compiled into the binary, so a run reads the new words only from a rebuilt one.
