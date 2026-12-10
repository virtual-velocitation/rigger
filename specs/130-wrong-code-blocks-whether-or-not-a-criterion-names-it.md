# 130 - wrong code blocks whether or not a criterion names it

## Goal

The built-in review rule, the `## When you review` section of
`crates/rigger-domain/src/instructions/working-discipline.md`, blocks a change on three classes:
(a) wrong code, (b) an unmet Done-when criterion and (c) a missing test for a behaviour a Done-when
criterion names. Reviewers file wrong code as a note when no Done-when criterion names the
behaviour. The task block a review tier or implementer is handed (`TASK_BLOCK`) states that
reading: it calls the criterion "your whole contract" and says the reviewer judges the unit against
exactly its text.

This spec changes exactly these: one clause added to the classes sentence and the fixture entry
that pins it; `TASK_BLOCK`'s parenthetical and the doc comment on `task_block` that restates it; and
one new row and one doc sentence in the test that pins the task prompts' texts. OUT: the other
readings of wrong code, which this spec does not decide, and the texts the Notes list.

## Design

**THE CLASS (A) CLAUSE, decided here.** The classes sentence gains one clause after class (a)'s
gloss and reads, whole: "A finding blocks the change only when it is one of three classes: (a) wrong
code - the change does the wrong thing or breaks something, whether or not a Done-when criterion
names the behaviour, and never for doing what the unit's own criterion prescribes; (b) a Done-when
criterion the change leaves unmet; (c) a missing test for a behaviour a Done-when criterion names."
`WHEN_YOU_REVIEW`'s entry 4 holds the same words. The array keeps its ten entries and its doc. Every
other sentence of the section keeps its words, whitespace aside, so the paragraph may re-wrap.

**WHAT THE CLAUSE DECIDES, decided here.** Two readings. Wrong code is class (a) when no Done-when
criterion names the behaviour the change gets wrong, as it is when one does, and that behaviour is
what the clause's "the behaviour" means. A finding that faults what the unit's own criterion
prescribes is never class (a) for that unit, so the section's next sentence makes it a note. The
clause attaches to (a) alone: class (c) and the note sentence, test shape included, keep their
words. This spec decides no other reading of wrong code: what a constraint violation, a narrowed
gate, moved or older code, a test or fixture, a later round's finding, a standalone review or a
pattern audit counts as.

**THE TASK BLOCK, decided here.** `TASK_BLOCK` reads, whole: `UNIT: {name}\nACCEPTANCE CRITERION
(what this unit must deliver):\n{criterion}\n\n`. The parenthetical loses "this is your whole
contract; the reviewer judges the unit against exactly this text", the reading THE CLASS (A) CLAUSE
replaces, and "verbatim from the spec", false once a planner splits or refines the criterion. It
gains no clause naming what else fails the unit, since each candidate is false somewhere: a gate
fails a unit too, a workflow may have no review stage, and an operator file may replace the
working-discipline built-in. In `task_block`'s doc comment, "the criterion it owns - the exact text
the reviewer judges the unit against - is stated" becomes "the criterion it owns - what the unit
must deliver - is stated". The fill, its slots, the registry row (`FRAMING`) and the block's place
in the prompt are unchanged.

**THE PIN, decided here.** No test holds `TASK_BLOCK`'s words today:
`the_conductor_protocols_are_their_groups_on_each_branch` compares `task_block` with the constant
itself, and `assert_same_id_refine` and `a_split_parts_contract_carries_its_own_owns_sentence`
check only the block's criterion and tail.
`every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in` therefore
gains a tenth row, last: `"the task block"`, the text `task_block` gives for a `Stage` named `u`
whose `coverage` is `c` and which produces nothing, THE TASK BLOCK's bytes with `{name}` as `u` and
`{criterion}` as `c`, and an empty stated set, since no built-in states the cut clause. The `rows`
array's length goes from 9 to 10. The test's doc gains one last sentence: "Spec 130's THE TASK
BLOCK: the task block rendered over one unit keeps its shape byte for byte and carries no review
clause, so its row names no built-in." The loop, its two messages and the comment on `Stated` keep
their words.

## Global constraints

- Hyphens, not em dashes. Both feature lanes green.
- No new event type, config key, verb, record field, prompt text, test file, helper or function.
- The new words hold no phrase of `PRESCRIPTION_PHRASES` and nothing `language_marker_hits` flags.

## Done when

- [ ] a test proves THE CLASS (A) CLAUSE: `the_working_discipline_body_holds_the_review_method_under_when_you_review`
  (`src/cli/setup.rs`) finds `WHEN_YOU_REVIEW` contiguous and once in the working-discipline body,
  with entry 4 holding the classes sentence THE CLASS (A) CLAUSE gives. A body keeping the old
  sentence, or the clause without its last half, fails it, as does one that places the clause
  anywhere else in the sentence.
  `every_review_spawn_receives_each_method_left_to_a_built_in_once_through_its_system_prompt`
  (`tests/unified_traversal_grounding.rs`) reads the same entry and finds it once in each review
  tier's system prompt and never in its task prompt. This criterion OWNS the classes sentence in
  `crates/rigger-domain/src/instructions/working-discipline.md` and `WHEN_YOU_REVIEW`'s entry 4 in
  `tests/common/fixtures/instructions.rs`; `TASK_BLOCK`, the `task_block` doc comment and the new
  row are criterion THE TASK BLOCK SAYS WHAT THE UNIT DELIVERS's, NOT this one's.
- [ ] a test proves THE TASK BLOCK SAYS WHAT THE UNIT DELIVERS: the row THE PIN gives, in
  `every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in`
  (`crates/rigger-conductor/src/conductor/tests.rs`), holds the task block THE TASK BLOCK gives. A
  `TASK_BLOCK` that keeps any part of the old parenthetical fails the row's equality. The
  `task_block` doc comment and the test's doc sentence are accepted as read, since no test reads a
  doc comment. This criterion OWNS `TASK_BLOCK`'s text in `crates/rigger-conductor/src/prompt_surface.rs`,
  the `task_block` doc comment in `crates/rigger-conductor/src/conductor.rs`, and the row with the
  array length and the doc sentence THE PIN gives; the classes sentence and `WHEN_YOU_REVIEW` are
  criterion THE CLASS (A) CLAUSE's, NOT this one's.

## Notes

**Corners:** a producer and a stage owning no criterion still get no task block, as at HEAD. A
session continued across the binary swap keeps the turns it already holds; only text the new binary
builds carries the new words.

**OUT of scope.** Each keeps its words, for the reason given.

- `ReviewRound::blocks`, `split_reject`, `ROUND_OUTSIDE_DELTA`, `REQUIRED_PROTOCOL`, the verdict
  line and its causes: the clause adds no class and no marking, so from round 2 a class (a) finding
  outside the round's delta blocks only when marked `"correctness":true`, as any other finding does.
- `.rigger/agents/adjudicator.md`, `adversary.md`, `architecture-reviewer.md` and `sdet.md`, the
  seed personas in `SCAFFOLD_AGENTS`, and `docs/handbook/agentic-sdlc.md` and `authoring-agents.md`.
  Each defers to the review rule, restates its classes or glosses wrong code as breaking something,
  and none says a reviewer judges only the criterion. `sdet.md`'s criterion paragraph is class (c).
  `engineering-principles.md`'s YAGNI line bounds what is built, not what is judged.
- The "whole contract" lines of the planning skill (`crates/rigger-domain/src/docs.rs`,
  `skills/planning-a-spec/SKILL.md`), `docs/handbook/planning-field-guide.md`, the contract sentence
  of `PLAN_SPLIT_ID_ECHO` and its copy in `tests/common/fixtures/plan_critique.rs`, and the docs of
  `assert_the_latest_refine_text_is_the_units_contract` and its first test case. Each says what text
  becomes a unit's criterion, not what a reviewer judges.
- The task-block bullet of `docs/architecture-addendum-grounding-as-tool.md` and the two comments
  of `every_unit_prompt_leads_with_its_name_and_verbatim_criterion` that say the review tiers judge
  the unit against its criterion. Class (b) keeps each true, and none is `TASK_BLOCK` or the doc of
  `task_block`, the two texts this spec rewrites.
- The word "verbatim" in the docs of `TASK_BLOCK`, `task_block` and `build_prompt_with_failure`: it
  says the block quotes the unit's criterion text unaltered, not that the text is the spec's.
- The canary labels, since each planted item already expects a reject and no clean item has wrong
  code. The check-in stage and its notes, since the clause changes which findings are notes, not
  how a note is handled.

## Landing order

The two criteria, in either order: they share no file, and each passes on either side of the other.

## Before launch (operator)

1. Commit this text and re-pin `tests/spec_lint.rs`'s corpus totals in the same commit.
2. After landing, with no run, critique or spawn live, rebuild and install the binary and run
   `rigger setup` here.
