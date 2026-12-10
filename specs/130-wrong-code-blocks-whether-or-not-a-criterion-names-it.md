# 130 - wrong code blocks whether or not a criterion names it

## Goal

The built-in review rule, the `## When you review` section of
`crates/rigger-domain/src/instructions/working-discipline.md`, blocks a change on three classes:
(a) wrong code, (b) an unmet Done-when criterion and (c) a missing test for a behaviour a Done-when
criterion names. Reviewers file wrong code as a note when no Done-when criterion names the
behaviour. The task block every review tier and implementer is handed (`TASK_BLOCK`) states that
reading: it calls the criterion "your whole contract" and says the reviewer judges the unit against
exactly its text.

This spec changes exactly these: one clause added to the classes sentence and the fixture entry
that pins it; `TASK_BLOCK`'s parenthetical and the doc comment on `task_block` that restates it; and
one new row, with its doc, in the test that pins the task prompts' texts. OUT: the other readings of
wrong code, which stay as at HEAD, and the texts the Notes list.

## Design

**THE CLASS (A) CLAUSE, decided here.** The classes sentence gains one clause after class (a)'s
gloss and reads, whole: "A finding blocks the change only when it is one of three classes: (a) wrong
code - the change does the wrong thing or breaks something, whether or not a Done-when criterion
names the behaviour; (b) a Done-when criterion the change leaves unmet; (c) a missing test for a
behaviour a Done-when criterion names." `WHEN_YOU_REVIEW`'s entry 4 holds the same words. The array
keeps its ten entries and its doc. Every other sentence of the section keeps its words, whitespace
aside, so the paragraph may re-wrap.

**WHAT THE CLAUSE DECIDES, decided here.** One reading: wrong code is class (a) when no Done-when
criterion names the behaviour it gets wrong, as it is when one does. The clause attaches to (a)
alone. Class (c) still blocks only on a behaviour a Done-when criterion names, and the note
sentence, test shape included, keeps its words. Every other reading of wrong code stays as at HEAD,
and this spec decides none of them: what a constraint violation, a narrowed gate, moved or older
code, a test or fixture, a later round's finding, a standalone review or a pattern audit counts as.

**THE TASK BLOCK, decided here.** `TASK_BLOCK` reads, whole: `UNIT: {name}\nACCEPTANCE CRITERION
(verbatim from the spec - what this unit must deliver):\n{criterion}\n\n`. The parenthetical loses
"this is your whole contract; the reviewer judges the unit against exactly this text", the reading
the clause removes. It gains no clause naming what else fails the unit, since each candidate is
false somewhere: a gate fails a unit too, a workflow may have no review stage, and an operator file
may replace the working-discipline built-in. In `task_block`'s doc comment, "the criterion it owns -
the exact text the reviewer judges the unit against - is stated" becomes "the criterion it owns -
what the unit must deliver - is stated". The fill and its slots, the skip for a producer or a stage
owning no criterion, the registry row (`FRAMING`) and the block's place in the prompt are unchanged.

**THE PIN, decided here.** No test holds `TASK_BLOCK`'s words today. The "a unit's task" row of
`the_conductor_protocols_are_their_groups_on_each_branch` compares `task_block` with the constant
itself, `assert_same_id_refine` checks only the block's tail, and
`a_split_parts_contract_carries_its_own_owns_sentence` checks only its criterion and OWNS sentence.
`every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in` therefore
gains a tenth row, last: `"the task block"`, the text `task_block` gives for a `Stage` named `u`
whose `coverage` is `c` and which produces nothing, THE TASK BLOCK's bytes with `{name}` as `u` and
`{criterion}` as `c`, and `[(discipline, WHEN_YOU_REVIEW[4])]` as stated, since the cut clause spoke
for the review rule. The `rows` array's length goes from 9 to 10. In the test's doc, "over one node
and the run notes over one note" becomes "over one node, the run notes over one note and the task
block over one unit", and "and the notes' review rule" becomes "and the notes' and the task block's
review rule".

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- No new event type, config key, verb, record field, prompt text, test file, helper or function.
- The new words hold no phrase of `PRESCRIPTION_PHRASES` and nothing `language_marker_hits` flags.

## Done when

- [ ] a test proves THE CLASS (A) CLAUSE: `the_working_discipline_body_holds_the_review_method_under_when_you_review`
  (`src/cli/setup.rs`) finds `WHEN_YOU_REVIEW` contiguous and once in the working-discipline body,
  with entry 4 holding the classes sentence THE CLASS (A) CLAUSE gives. A body keeping the old
  sentence fails it, as does one that places the clause anywhere else in the sentence.
  `every_review_spawn_receives_each_method_left_to_a_built_in_once_through_its_system_prompt`
  (`tests/unified_traversal_grounding.rs`) reads the same entry and finds it once in each review
  tier's system prompt and never in its task prompt. This criterion OWNS the classes sentence in
  `crates/rigger-domain/src/instructions/working-discipline.md` and `WHEN_YOU_REVIEW`'s entry 4 in
  `tests/common/fixtures/instructions.rs`; `TASK_BLOCK`, the `task_block` doc comment and the new
  row are criterion THE TASK BLOCK SAYS WHAT THE UNIT DELIVERS's, NOT this one's.
- [ ] a test proves THE TASK BLOCK SAYS WHAT THE UNIT DELIVERS: the row THE PIN gives, in
  `every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in`
  (`crates/rigger-conductor/src/conductor/tests.rs`), holds the task block THE TASK BLOCK gives. A
  `TASK_BLOCK` that keeps the old parenthetical, or either half of it, fails the row's equality. The
  `task_block` doc comment and the test's doc are accepted as read, since no test reads a doc
  comment. This criterion
  OWNS `TASK_BLOCK`'s text in `crates/rigger-conductor/src/prompt_surface.rs`, the `task_block` doc
  comment in `crates/rigger-conductor/src/conductor.rs`, and the row with the array length and the
  test doc THE PIN gives; the classes sentence and `WHEN_YOU_REVIEW` are criterion THE CLASS (A)
  CLAUSE's, NOT this one's.

## Notes

**Corners:** a producer and a stage owning no criterion still get no task block, as at HEAD.

**OUT of scope.** Each keeps its words, for the reason given.

- `ReviewRound::blocks`, `split_reject` and `ROUND_OUTSIDE_DELTA`: from round 2 a finding outside
  the round's delta blocks only when the adjudicator marks it `"correctness":true`. The clause adds
  no class and no marking, so a later round treats wrong code as it does at HEAD. The same holds for
  `REQUIRED_PROTOCOL`, the verdict line and its causes.
- `.rigger/agents/adjudicator.md`, `adversary.md`, `architecture-reviewer.md` and `sdet.md`, the
  seed personas in `SCAFFOLD_AGENTS`, and `docs/handbook/agentic-sdlc.md` and `authoring-agents.md`.
  Each defers to the review rule, restates its classes or glosses wrong code as breaking something,
  and none says a reviewer judges only the criterion. `sdet.md`'s criterion paragraph is class (c).
- `engineering-principles.md`'s YAGNI line, which bounds what is built, not what is judged.
- The "whole contract" lines of the planning skill (`crates/rigger-domain/src/docs.rs`,
  `skills/planning-a-spec/SKILL.md`), `docs/handbook/planning-field-guide.md` and the doc of
  `assert_the_latest_refine_text_is_the_units_contract`. Each says a criterion is copied whole as a
  unit's text, not what a reviewer judges.
- The canary labels: each planted item already expects a reject, and no clean item has wrong code.
- The check-in stage and its notes, and a finding against a spec's own text.

## Landing order

The two criteria, in either order. They share no file. The new row reads entry 4 as the tree holds
it, so it passes on either side of THE CLASS (A) CLAUSE.

## Before launch (operator)

1. In one commit, replace `specs/130-a-behaviour-defect-in-the-units-own-diff-holds-the-unit.md`
   with this spec under its new name and re-pin `tests/spec_lint.rs`'s corpus totals.
2. After landing, with no run, critique or spawn live, rebuild and install the binary and run
   `rigger setup` here.
