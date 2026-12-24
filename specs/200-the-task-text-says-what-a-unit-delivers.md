# 200: The task text says what a unit delivers

## Goal

Every agent that works on or reviews a unit is told two things that cannot both be true. The task
text says the unit's criterion "is your whole contract; the reviewer judges the unit against exactly
this text" (`crates/rigger-conductor/src/prompt_surface.rs:249-250`). This project's instruction,
handed to the same agent, says the criterion "is not the whole of what you are asked", and that the
spec's Goal, its constraints and what it puts out "bind you as the criterion does"
(`.rigger/instructions/30-the-whole-spec.md:3-8`). An agent that believes the task text can hand
over, or approve, work that does what its spec forbids.

rigger's built-in engineering principles contradict it too. They say to "Build exactly what the
criterion names" and to remove "Anything the criterion does not require" that no caller uses
(`crates/rigger-domain/src/instructions/engineering-principles.md:32-34`), so an agent can remove
what keeps its change from doing what the Goal or a constraint forbids.

In any other project nothing tells an agent to read the spec at all, and in none does the task text
say where the spec is. Afterwards every agent that works from a spec, in any project, is told where
the spec is, to read it whole, and that its criterion is the unit's share of it.

## What exists today

- `TASK_BLOCK` (`crates/rigger-conductor/src/prompt_surface.rs:249`) opens the task text of every
  unit agent, implementers and reviewers alike, with the unit's name and its criterion. A planner
  and a stage with no criterion get none (`crates/rigger-conductor/src/conductor.rs:9533-9539`).
- It calls the criterion "verbatim from the spec", which is false once a planner refines it.
- The doc comment on `task_block` (`crates/rigger-conductor/src/conductor.rs:9527-9532`) repeats the
  claim: the criterion is "the exact text the reviewer judges the unit against". So does the design
  document that describes the block (`docs/architecture-addendum-grounding-as-tool.md:146`).
- No test holds the block's words. One compares `task_block` with the constant itself
  (`crates/rigger-conductor/src/conductor/tests.rs:45704-45707`); others check only the name, the
  criterion or the block's end (`:4198`, `:4514`, `:7066`). The test that holds nine other task
  texts byte for byte has no row for it (`:27640`).
- No test holds the principle's words. `the_built_in_law_names_every_principle_the_project_holds`
  (`crates/rigger-domain/src/instructions.rs:325`) checks only that the text says "YAGNI".
- No built-in instruction says to read the spec. The nearest says to read "the whole criterion"
  (`crates/rigger-domain/src/instructions/working-discipline.md:4-5`). A new project is seeded with
  one instruction file, on choosing a model (`src/cli/setup.rs:2047`).
- The spec's path is recorded when a run starts (`crates/rigger-domain/src/run.rs:144`) and is in no
  task text (`crates/rigger-conductor/src/conductor/prompt_context.rs:339-367`). A run can start
  from a spec that is not committed (`src/cli/mod.rs:2578` looks up only paths its criteria name),
  and that spec is not in the tree its agents work in.

## Constraints

- The whole new value of `TASK_BLOCK` is
  `UNIT: {name}\nACCEPTANCE CRITERION (what this unit must deliver):\n{criterion}\n\n`.
- Who gets the block, its two slots and its `FRAMING` label do not change. The criterion is still
  quoted unaltered, so "verbatim" stays where it says that.
- The two texts that repeat the claim change too. In the `task_block` doc comment, "the exact
  text the reviewer judges the unit against" becomes "what the unit must deliver". In the design
  document, "the exact text the review tiers judge the unit against, which they receive in the same
  block" becomes "what the unit must deliver, which the review tiers receive in the same block".
- The first test in Done when gains a tenth and last row, `"the task block"`. It renders
  `task_block` for a `Stage` named `u` whose `coverage` is `c` and which produces nothing. It names
  no built-in and expects this literal, never read from `TASK_BLOCK`:
  `UNIT: u\nACCEPTANCE CRITERION (what this unit must deliver):\nc\n\n`.
- The whole YAGNI paragraph of the built-in becomes these four lines, and no other line changes:

  ```
  **YAGNI.** Build exactly the unit's share of what the spec asks for: its criterion, within the
  spec's goal and constraints. No speculative parameter, interface method, config key, feature flag
  or "for later" abstraction. Anything the spec does not ask for and no caller uses is removed
  before review.
  ```

- In the test that checks for "YAGNI", that phrase becomes the whole new paragraph and the blank
  line on each side. A project that replaces a built-in with its own file keeps its own words.
- One prompt text is added, `SPEC: {path}\n`, labelled `FRAMING` in the prompt registry. In a run
  started from a spec, the first task text of every agent the run starts holds it once: right before
  `UNIT:` where the text has one, else as its first line. That covers the planner, the plan's
  critics, every stage's authors and reviewers whether or not the stage states a criterion, and the
  agent that resolves a merge conflict. A run started with no spec prints no such line.
- `{path}` is the recorded path where the agent's tree holds a file there, whatever its text: the
  tree is where an amendment to a live run's spec is committed, so the agent reads the spec as its
  run now has it. Where the tree holds no file there, it is the absolute path of the file the run
  was last started from.
- `working-discipline` gains this section, right after its one-pass section. A built-in of its own
  would also change every list of the built-ins and the tests that hold them. The question it tells an
  agent to record gets its road from spec 201; the section holds without it.

  ```
  ## The whole spec

  When your task names a spec, read that file whole before you start. The criterion you are given is
  one line of it: the part your unit builds.

  - The test is what is true once the change lands. If the change does what the goal or a constraint
    forbids, or what the spec leaves out, or leaves something broken or false, the work is not done,
    whatever the criterion's words say, and putting it right is the builder's.
  - A promise in the goal or a constraint that no criterion carries, not built but with nothing worse
    than before, is not the unit's failure. It is a question about the spec: record it as one.
  - Where it cites a document that says what the work is for, read the part it cites.
  - A spec states what a person or a caller will observe. Where it names no mechanism, the mechanism
    is yours to choose with the code in front of you, by the project's engineering principles. Do not
    treat an unnamed mechanism as a gap in the spec.
  - Where it leaves you unable to tell what a person should observe, record that as a question before
    you build on a guess.
  ```

- `.rigger/instructions/30-the-whole-spec.md` is deleted in the same change: the section replaces it. The
  unit that deletes it runs after the one that adds the `SPEC:` line.
- The handbook (`docs/handbook/authoring-agents.md:100`, `docs/handbook/tools-and-context.md:97`)
  and the doc comment on `BUILTIN` say what is added. Documents and comments are checked by reading.
- No new event type, config key, verb, flag or test file. Hyphens, not em dashes. The new words
  assume no language, workflow, project layout or operating system. A session continued across the
  change of binary keeps the turns it already holds.

## Done when

- [ ] a test proves a unit's task text calls its criterion what the unit must deliver, with none of the removed words.
  The test is
  `every_task_prompt_text_keeps_its_shape_and_leaves_its_cadence_and_method_to_a_built_in`, through
  the tenth row the constraints give. This criterion is the one owner of `TASK_BLOCK`'s words.
- [ ] a test proves the built-in YAGNI principle bounds what is built by what the spec asks for, in the words the constraints give.
  The test is `the_built_in_law_names_every_principle_the_project_holds`. This criterion is the one
  owner of that paragraph.
- [ ] a test proves each agent's first task text names the run's spec by a path that opens from where that agent works.
  A table in `crates/rigger-conductor/src/conductor/tests.rs` covers the planner, a plan critic, an
  author and a reviewer of a stage with a criterion and of one without, and a conflict resolver,
  each with the spec in the agent's tree, with it outside, and with no spec.
  This criterion is the one owner of the `SPEC:` line.
- [ ] a test proves every agent rigger starts is told to read the whole spec its task names, in the words the constraints give.
  `the_working_discipline_holds_each_moved_method_in_its_slot` (`src/cli/setup.rs`) finds it in
  place. `every_review_spawn_receives_each_method_left_to_a_built_in_once_through_its_system_prompt`
  (`tests/unified_traversal_grounding.rs`) finds it once in each reviewer's system prompt. This
  criterion is the one owner of that section and of deleting this project's own file.

## Out

- The review rule: which findings block a change, and whether wrong code blocks when no criterion
  names it. Spec 130 decides that.
- A spec whose text in the agent's tree differs from the file its criteria were read from at the
  start. The line names the tree's file; saying so at the start is owed separately.
- What the planner is told about criteria, and test comments that say a reviewer judges a unit
  against its criterion, keep their words, which stay true.
- The lines of the planning skill and the planning field guide that call a criterion "a unit's whole
  contract" are advice to the author of a spec. They are revisited when the form of a spec is.
