//! Built-in instruction fixtures, shared by the instruction layer's unit tests, the conductor's
//! prompt tests, the binary's shipped-text tests and the integration suites: the working-discipline
//! body's section headings, the grounding method its one-pass section holds, its whole-spec
//! section, the bounded-audit bullet, the gate-verb sentence and the table-driven-tests check its
//! hand-over section holds and the gate clause that check no longer holds, the lookup method its
//! fan-out section holds and the review method its `## When you review` section holds; the
//! communication body's sentences that state the cadence the task prompts leave to it; the
//! critique method the adversary and adjudicator personas hold under their
//! `## When you critique a spec or a plan` section and each persona's share of it; the
//! rule the sdet-author persona states for a documentation-only round and the fact its prompt
//! states instead; the sdet-author persona `rigger init` seeds, which states that rule; the
//! headings a composed system prompt carries, the handbook chapter that lists the built-in entries
//! and their checked-in sources, each entry's body by name, a near name that shadows no
//! built-in, the non-empty bodies that still switch a built-in off, two operator files that shadow
//! nothing, the layers `rigger instructions` prints, the persona an agent definition parses to,
//! the system prompt a spawn with no operator layer is composed to, the composed prompt and the
//! sections alone spelled section by section; an operator instruction file by name and body;
//! where a project keeps the model guidance, the line that reports its write and the operator
//! layer of a project `rigger init` or `rigger setup` scaffolded; and the named-entry operator
//! layer the instruction reporters are read over, with what `rigger instructions`, `rigger
//! validate` and `rigger prime` report on it.

/// The working-discipline body's opening section heading.
pub const ONE_PASS_HEADING: &str = "## One pass, by excellence";

/// The one sentence of the paragraph the working-discipline body's one-pass section holds after
/// its first: what to do with each grounding section a task prompt shows.
pub const GROUNDING_METHOD: &str = "When your task prompt shows the grounding of the files you \
     touch, read their code neighborhood first, honor the design intent that governs them, do not \
     repeat the mistakes in the lessons already learned about them, and address or refute the \
     findings other reviewers have already raised about them.";

/// The working-discipline body's turn's-end section heading.
pub const TURN_END_HEADING: &str = "## Your turn's end is your session's end";

/// The working-discipline body's whole-spec section (spec 200), in its order: the heading, the
/// opening paragraph and its five bullets.
pub const WHOLE_SPEC: [&str; 7] = [
    "## The whole spec",
    "When your task names a spec, read that file whole before you start. The criterion you are \
     given is one line of it: the part your unit builds.",
    "- The test is what is true once the change lands. If the change does what the goal or a \
     constraint forbids, or what the spec leaves out, or leaves something broken or false, the work \
     is not done, whatever the criterion's words say, and putting it right is the builder's.",
    "- A promise in the goal or a constraint that no criterion carries, not built but with nothing \
     worse than before, is not the unit's failure. It is a question about the spec: record it as \
     one.",
    "- Where it cites a document that says what the work is for, read the part it cites.",
    "- A spec states what a person or a caller will observe. Where it names no mechanism, the \
     mechanism is yours to choose with the code in front of you, by the project's engineering \
     principles. Do not treat an unnamed mechanism as a gap in the spec.",
    "- Where it leaves you unable to tell what a person should observe, and its readings would give \
     a person different results, do not build on a guess. Record that as a question and claim that \
     it holds your piece: a `DecisionMade` with its own `id` whose `claim` names the question in \
     `question`, with `\"ground\": \"unclear\"`, the words in `quote` and at least two `readings`. \
     Then end your turn. The piece waits, and its next attempt starts with the answer.",
];

/// The working-discipline body's hand-over section heading.
pub const HAND_OVER_HEADING: &str = "## Hand over a tree the gates only confirm";

/// The three sentences of the hand-over section's bounded-audit bullet, in its order: its bold
/// title, the rule that every site of a rejection's pattern is fixed, and the Check bounding the
/// audit record a REQUIRED pattern item names.
pub const BOUNDED_AUDIT: [&str; 3] = [
    "A whole-tree audit a rejection requires is bounded.",
    "When a rejection's required items name a pattern - one defect shape recurring across sites - \
     every site of that shape is fixed.",
    "Check: the audit record the rejection asks for names each search command you ran with its hit \
     count and each site you fixed with its location at head, and counts the rest; it never lists \
     or dispositions every hit, and a search term found inside a longer identifier is not a hit.",
];

/// The one sentence of the working-discipline body's hand-over section that tells an author the
/// gate verb exists: a gate run through `rigger gate <id>` on a commit is recorded, and the driver
/// reuses its verdict for that commit.
pub const GATE_VERB_REUSE: &str = "An author who wants a gate's verdict runs `rigger gate <id>` \
     after committing, and the driver reuses that verdict for the same commit instead of running \
     the gate again.";

/// The Check sentence of the hand-over section's table-driven-tests bullet: an author checks its
/// own added shapes and tables, and no gate run is asked of it.
pub const TABLE_CHECK: &str = "Check: each shape you add was looked up where the project's test \
     helpers live, and each behaviour your tests check over several values reads as one table.";

/// The clause the table-driven-tests bullet's Check held before [`TABLE_CHECK`], sending an author
/// to run the duplication gate itself: no built-in text holds it.
pub const DUPLICATION_GATE_CHECK: &str = "the project's duplication gate is green";

/// The working-discipline body's review section heading.
pub const WHEN_YOU_REVIEW_HEADING: &str = "## When you review";

/// The working-discipline body's fan-out section heading.
pub const FAN_OUT_HEADING: &str = "## Fan out the mechanical work";

/// The two lookup-method sentences the fan-out section's `lookup` bullet ends with, in its order:
/// the combined lookup before grep, then the `grep-fallback:` record a grep over the project's
/// sources owes.
pub const LOOKUP_METHOD: [&str; 2] = [
    "Look things up with the combined lookup (`rigger_graph` `lookup`, or `rigger graph --lookup \
     <term>...`), which answers from the knowledge graph, your working tree and the project's \
     prose in one call, not by grepping the project's sources.",
    "If the graph cannot answer and you fall back to grep over the project's sources, record it \
     with a progress line `grep-fallback: <what the graph did not answer>` through the progress \
     verb your task or your tool list names - one line before moving on - so the gap is visible \
     in the log; filtering your own build or gate output is not a fallback.",
];

/// The eleven review entries the working-discipline body's `## When you review` section holds,
/// in its order: where a reviewer reads the change under review, the review method a reviewer
/// prompt's discipline no longer carries, then the rule that drops a pedantic point (one entry,
/// its sentences too short to count apart), then the review rule - the three classes a blocking
/// finding falls in, every other finding a note, where the run's notes go, how a note is checked
/// and what it owes, and what a blocking finding names.
pub const WHEN_YOU_REVIEW: [&str; 11] = [
    "When your prompt carries a REVIEW PACKET, read the change under review from it - its \
     commits, its changed files and their hunks - and read each file it lists as elided before \
     you judge that file.",
    "Never re-run the gate battery, or any gate the gate evidence shows green on the tree under \
     review: the gates are the instrument that grades the work, and a review judges what they \
     cannot see.",
    "To reproduce a specific suspicion - one named test, a reversion probe, a single targeted test \
     run through the project's test command - create your own throwaway scratch worktree and run \
     it there.",
    "Never run a gate's command as the gate runs it, directly or through a verify helper: the gate \
     evidence in your prompt is that gate's verdict, and a reviewer's run only repeats it at review \
     cost; the one targeted reproduction above is not a gate run.",
    "No pedantry. Before you raise a point, in a review, a critique or a meeting, ask yourself \
     whether it is substantive or pedantic: is it a real flaw that prevents the implementation of \
     the intent, or a point without substance that has no real effect on what will be built? If \
     it is pedantic, drop it.",
    "A finding blocks the change only when it is a real flaw of that kind and is one of three \
     classes: (a) wrong code - the change does the wrong thing or breaks something; (b) a \
     Done-when criterion the change leaves unmet; (c) a missing test for a behaviour a Done-when \
     criterion names.",
    "Every other finding - docs wording, naming, a fact with two homes, test shape, comment \
     density, a record, a principle bent without breaking anything - is a note: raise it with its \
     location; it never fails the unit.",
    "Where the workflow has a check-in stage - a stage that needs the fan-out implement template \
     - that stage fixes the run's notes once, before its gates; without one, the notes stay in the \
     run's log for the operator.",
    "Check each note against the current tree.",
    "A note owes no record beyond the commit that fixes it.",
    "A blocking finding names its class and, for (b) or (c), the criterion it reads; a verdict \
     whose findings are all notes is an approval, and a rejection requires only its blocking \
     findings.",
];

/// The section heading a critiquing persona holds the critique method under.
pub const WHEN_YOU_CRITIQUE_HEADING: &str = "## When you critique a spec or a plan";

/// The critique sentences both the adversary's and the adjudicator's section hold: the section's
/// scope, how a plan critique reads the text, Rules 7 and 8, the blast-radius note, the ownership
/// defects and the overlap rule.
pub const CRITIQUE_METHOD: [&str; 7] = [
    "In a spec or plan critique this section's rules decide which finding blocks; the working \
     discipline's review rule decides a unit diff's findings.",
    "In a plan critique this section's criterion reads as a unit (twin and bundled criteria are \
     twin and bundled units), and Rules 7 and 8 read as written.",
    "- Rule 7 (mitigation ownership): every demanded mitigation must be owned by exactly one unit, \
     with the exclusion named on its neighbors; an unassigned or ambiguously-owned mitigation - \
     two units that will fight over the same concern through the shared context graph - is a \
     reject.",
    "- Rule 8 (open dispositions): a unit must not leave a disposition open for a reviewer to \
     re-litigate; an undecided disposition is a reject.",
    "NOTE on shared blast radius: units whose file footprints OVERLAP are NOT a defect. \
     Overlapping units run in SEPARATE sequential batches (each branches off the prior batch's \
     integrated tree) only where the workflow declares `partition: by-blast-radius` for both; \
     otherwise they run side by side unless one `needs` the other. Either way per-unit worktree \
     isolation keeps every reviewer on its own diff, so overlap reviews independently. Do NOT \
     reject merely because two units touch the same file. Reject a shared-file split ONLY when it \
     is a genuine OWNERSHIP or COHERENCE defect (rule 7) - two units that cannot own their \
     concern cleanly - not for mechanical overlap.",
    "Ownership defects: twin criteria (two checkboxes claiming one concern) and bundling (one \
     checkbox carrying two mitigations) are each a BLOCKING finding.",
    "- Overlap: judge ownership/coherence, not the overlap.",
];

/// The critique sentences the adversary's section alone holds: the three classes the rules fall
/// in, the stance, the two hunts and the ban.
pub const ADVERSARY_CRITIQUE_METHOD: [&str; 6] = [
    "These rules fall in three classes. To a spec only: the two hunts and the ban. To a DAG only: \
     the overlap rule. To both a spec and a DAG: the stance, Rules 7 and 8, \
     the blast-radius note and the ownership defects.",
    "Default to skepticism: assume the author missed something, and try to prove the spec \
     self-contradictory or undecided; never soften a finding to converge. Cite the criterion \
     number or Design block title for every finding.",
    "Run these hunts, and name the hunt in each finding it produces:",
    "- LANDING ORDER: for every ordered pair of criteria (A, B) sharing a command, a store read, a \
     file or a counter, ask \"if A lands first on a tree without B, does A's own text hold?\"; \
     every no is a finding.",
    "- UNDECIDED CORNER: for every criterion's mechanism, walk the corners empty, repeated, \
     reverted, DROPPED (a fact present in an earlier generation and absent in a later one), \
     concurrent, crash-resume, cold start and existing data; each corner no Design sentence \
     decides is a finding.",
    "The ban: a fix is a Design or Global-constraint change, never a criterion edit.",
];

/// The critique sentences the adjudicator's section alone holds: its judging rule, the one home of
/// the "Reject ONLY for" scope, what that scope reads as, and the fix a reject's cause selects.
pub const ADJUDICATOR_JUDGING_RULE: [&str; 3] = [
    "Reject ONLY for a rule 7 (ownership) or rule 8 (open disposition) defect, or a defect in a \
     criterion's own text that no decomposition can remove - never for mechanical blast-radius \
     overlap alone.",
    "A finding stands when it names a Rule 7 ownership defect, a Rule 8 open disposition, a \
     bundled or twin criterion, or a defect in a criterion's own text that no decomposition can \
     remove; mechanical file overlap alone never does; twin and bundled units count as Rule 7 \
     defects.",
    "The fix is the cause rule's: a re-plan for `decomposition-conflict`, the run stopping for \
     `spec-ambiguity`.",
];

/// Each critiquing persona's agent file, the critique sentences it holds and those it leaves to
/// the other role.
pub fn critique_method_by_persona(
) -> [(&'static str, Vec<&'static str>, &'static [&'static str]); 2] {
    [
        (
            "adversary.md",
            [CRITIQUE_METHOD.as_slice(), &ADVERSARY_CRITIQUE_METHOD].concat(),
            &ADJUDICATOR_JUDGING_RULE,
        ),
        (
            "adjudicator.md",
            [CRITIQUE_METHOD.as_slice(), &ADJUDICATOR_JUDGING_RULE].concat(),
            &ADVERSARY_CRITIQUE_METHOD,
        ),
    ]
}

/// The rule the sdet-author persona's last section states for a round that changed documentation
/// only, and no sdet-author prompt carries: the prompt states only the round's fact.
pub const DOC_ONLY_ROUND_RULE: &str = "Extend the existing owner test's needle for the changed \
     sentence, or add no pin; never a new test.";

/// The `sdet-author` persona `rigger init` seeds as `.rigger/agents/sdet-author.md` when the
/// workflow declares it the test author, byte for byte: its frontmatter, its body, and its
/// `## A documentation-only round` section stating [`DOC_ONLY_ROUND_RULE`] on one line.
pub fn sdet_author_seed() -> String {
    format!(
        "---\nid: sdet-author\nmodel: opus\ntools: [Read, Edit, Write, Grep, Glob, Bash, \
         Agent]\nisolation: worktree\nrecurse: true\n---\nYou author the periphery tests of \
         ONE unit inside its worktree, after the implementer's\ntests pass and before the \
         gates run: contract, API and integration tests that drive the\nunit from outside. \
         You never author or change a unit test. Find the unit's boundary\nsurface from its \
         diff, write one test per behaviour at that surface.\n\n## A documentation-only \
         round\n\n{DOC_ONLY_ROUND_RULE}\n"
    )
}

/// The fact the sdet-author's prompt, and a resumed sdet-author session's task, state on a round
/// that changed documentation only.
pub const DOC_ONLY_ROUND_FACT: &str = "This round changed documentation only.";

/// The sentence a resumed sdet-author session's task closes its later-attempt line with, ahead of
/// the round's fact.
pub const LATER_ATTEMPT_CLOSE: &str = "Bring the periphery tests in line with that change.";

/// The section of `text` that `heading` opens, up to the next `## ` heading or the end of `text`.
pub fn markdown_section<'a>(text: &'a str, heading: &str) -> &'a str {
    let from = text.find(heading).expect("the text carries the heading");
    let rest = &text[from + heading.len()..];
    let to = rest
        .find("\n## ")
        .map_or(text.len(), |at| from + heading.len() + at);
    &text[from..to]
}

/// The review `tier`'s task `prompt` carries the reviewer `discipline` exactly once and none of the
/// review method `## When you review` holds, the method reaching the tier through its system prompt
/// when no operator file replaces or switches off the working discipline.
pub fn assert_task_prompt_carries_only_the_reviewer_contract(
    tier: &str,
    prompt: &str,
    discipline: &str,
) {
    assert_eq!(
        prompt.matches(discipline).count(),
        1,
        "the {tier} task prompt carries the reviewer discipline exactly once; prompt was:\n{prompt}"
    );
    assert_carries_the_review_method(&format!("the {tier} task prompt"), prompt, 0);
}

/// The review `tier`'s whitespace-normalized `system` prompt carries each review sentence
/// `## When you review` holds exactly once.
pub fn assert_system_prompt_carries_the_review_method_once(tier: &str, system: &str) {
    assert_carries_the_review_method(&format!("the {tier} system prompt"), system, 1);
}

/// `text`, which `what` names, carries each review sentence `## When you review` holds exactly
/// `times` times.
pub fn assert_carries_the_review_method(what: &str, text: &str, times: usize) {
    assert_carries_each(what, text, &WHEN_YOU_REVIEW, times);
}

/// `text`, which `what` names, carries each of `sentences` exactly `times` times.
pub fn assert_carries_each(what: &str, text: &str, sentences: &[&str], times: usize) {
    for sentence in sentences {
        assert_eq!(
            text.matches(sentence).count(),
            times,
            "{what} carries {sentence:?} {times} time(s); it was:\n{text}"
        );
    }
}

/// The communication body's sentence that states when a decision is recorded.
pub const RECORD_EACH_DECISION: &str = "Record EVERY decision the MOMENT you make it by calling \
     the `rigger_emit` tool with type `DecisionMade`.";

/// The communication body's sentence that states when a reviewer's finding is recorded.
pub const RECORD_EACH_FINDING: &str = "If you are a reviewer, record EVERY finding the moment you \
     find it by calling `rigger_emit` with type `ReviewFinding`.";

/// The communication body's sentence that states when the peers' decisions are re-read.
pub const CHECK_THE_PEERS: &str = "Between your actions, CHECK the `rigger_peers` tool (scoped to \
     the files you are touching) to stay aware of what concurrent agents have already decided.";

/// The communication body's two sentences that state what a peer's decision asks: never a silent
/// contradiction, an explicit supersede instead.
pub const SUPERSEDE_A_PEER: [&str; 2] = [
    "NEVER silently contradict a peer's decision.",
    "If you must change a direction a peer already set, SUPERSEDE it explicitly: emit a new \
     `DecisionMade` whose `supersedes` field cites the prior decision's id, and state why.",
];

/// The communication body's progress bullet, sentence by sentence: when a spawn reports a progress
/// line and why, stated once here for every host, whose progress text names only its verb and that
/// verb's arguments.
pub const PROGRESS_CADENCE: [&str; 3] = [
    "After each significant step - a search, a file read, a build, a commit, a decision - report \
     ONE short line of what you just did through the progress verb your task or your tool list \
     names.",
    "This is how an observer sees you working between the milestones you record, so a long silent \
     stretch is never mistaken for a stall.",
    "Keep it flowing WHILE you work; do not batch it at the end.",
];

/// The words every wording of the progress cadence has carried, the bullet above and the frame
/// and tool texts it replaced, in lower case: a text holding none of them, whatever their case,
/// states no cadence in any wording, not only not the bullet's.
pub const PROGRESS_CADENCE_MARKS: [&str; 2] = ["each significant step", "keep it flowing"];

/// `text`, which `what` names, states no progress cadence in any wording: it holds none of
/// [`PROGRESS_CADENCE_MARKS`], whatever their case, each of which the bullet itself holds once.
pub fn assert_states_no_progress_cadence(what: &str, text: &str) {
    assert_carries_each(
        "the progress bullet",
        &PROGRESS_CADENCE.join(" ").to_lowercase(),
        &PROGRESS_CADENCE_MARKS,
        1,
    );
    assert_carries_each(what, &text.to_lowercase(), &PROGRESS_CADENCE_MARKS, 0);
}

/// The heading line the communication built-in opens in a composed system prompt.
pub const COMMUNICATION_SECTION: &str = "\n## communication\n";

/// The heading the communication discipline carried while the conductor appended it after the
/// composed layers, before it became a built-in entry.
pub const RETIRED_COMMUNICATION_HEADING: &str =
    "# Rigger communication discipline (non-negotiable)";

/// The handbook chapter that lists the built-in instruction entries, relative to the repository
/// root.
pub const AUTHORING_AGENTS_HANDBOOK: &str = "docs/handbook/authoring-agents.md";

/// The checked-in source of the built-in instruction entry `name`, relative to the repository
/// root.
pub fn builtin_instruction_source(name: &str) -> String {
    format!("crates/rigger-domain/src/instructions/{name}.md")
}

/// The body of the built-in instruction entry `name`.
pub fn builtin_body(name: &str) -> &'static str {
    match rigger::instructions::BUILTIN
        .iter()
        .find(|(entry, _)| *entry == name)
    {
        Some((_, body)) => body,
        None => panic!("the {name:?} entry is built in"),
    }
}

/// A near name of the `communication` built-in: its name with a trailing space, which shadows
/// nothing and appends as an operator file.
pub const COMMUNICATION_NEAR_NAME: &str = "communication ";

/// Operator file bodies other than the empty one that are blank once one leading U+FEFF is
/// stripped and Unicode White_Space trimmed, so a same-named file holding one switches its
/// built-in off: a lone byte order mark, ASCII whitespace, and a byte order mark before an em
/// space.
pub const NON_EMPTY_BLANK_BODIES: [&str; 3] = ["\u{feff}", " \t\n", "\u{feff}\u{2003}\n"];

/// The persona the agent definition `agent_file` parses to: the markdown body after its front
/// matter.
pub fn persona(agent_file: &str) -> String {
    rigger::config::parse_agent(agent_file.as_bytes())
        .unwrap()
        .prompt
}

/// The built-in entry `name` as a `(name, body)` section of [`expected_composed_prompt`].
pub fn builtin_section(name: &'static str) -> (&'static str, &'static str) {
    (name, builtin_body(name))
}

/// The system prompt a spawn of the agent defined by `agent_file` receives with no operator
/// layer: `compose`'s output over the persona the definition parses to.
pub fn composed_system_prompt(agent_file: &str) -> String {
    rigger::instructions::compose(&persona(agent_file), &[])
}

/// The system prompt `compose` must return over `persona`, spelled without calling it: the
/// persona, the bare heading, then each named section in order, its body with trailing
/// whitespace trimmed.
pub fn expected_composed_prompt(persona: &str, sections: &[(&str, &str)]) -> String {
    format!(
        "{persona}\n\n{}\n{}",
        rigger_domain::prompt_surface::INSTRUCTIONS_HEADING,
        expected_sections(sections)
    )
}

/// The text `sections` must return, spelled without calling it: each named section in order,
/// `\n## <name>\n` then its body with trailing whitespace trimmed and a newline.
pub fn expected_sections(sections: &[(&str, &str)]) -> String {
    sections
        .iter()
        .map(|(name, body)| format!("\n## {name}\n{}\n", body.trim_end()))
        .collect()
}

/// The line that opens the operator layer `rigger instructions` prints, with the blank line before
/// it.
pub const RENDERED_OPERATOR_HEADING: &str =
    "\nOperator (.rigger/instructions/*.md, filename order):\n";

/// The heading `rigger instructions` gives the communication built-in when no operator file
/// shadows it.
pub const RENDERED_COMMUNICATION_SECTION: &str = "\n## communication (built-in)\n";

/// The body of the operator file that replaces the communication built-in in
/// [`shadowing_operator_layer`].
pub const REPLACING_COMMUNICATION_BODY: &str = "Log each decision in the team channel.";

/// The body of the operator file of [`shadowing_operator_layer`] that shadows no built-in.
pub const UNSHADOWING_STYLE_BODY: &str = "Keep the house style.";

/// An operator instruction file named `name` with `body`, as the loader reads it.
pub fn op(name: &str, body: &str) -> rigger::instructions::Instruction {
    rigger::instructions::Instruction {
        name: name.into(),
        body: body.into(),
    }
}

/// Two operator files that shadow no built-in, in filename order: `10-house`, then `20-team`.
pub fn house_and_team_operator_layer() -> Vec<rigger::instructions::Instruction> {
    vec![op("10-house", "House rule."), op("20-team", "Team rule.")]
}

/// The named-entry fixture the instruction reporters are read over, in filename order as the
/// loader returns it: `30-style`, which shadows no built-in; `communication`, replacing that
/// built-in; and an empty `working-discipline`, switching that built-in off. The
/// `engineering-principles` built-in stays in force.
pub fn shadowing_operator_layer() -> Vec<rigger::instructions::Instruction> {
    [
        ("30-style", Some(UNSHADOWING_STYLE_BODY)),
        ("communication", Some(REPLACING_COMMUNICATION_BODY)),
        ("working-discipline", None),
    ]
    .into_iter()
    .map(|(name, body)| op(name, body.unwrap_or_default()))
    .collect()
}

/// What `rigger instructions` prints over [`shadowing_operator_layer`], spelled without calling
/// `render`: each built-in in `BUILTIN` order with its state, then the one unshadowed file.
pub fn rendered_shadowing_layer() -> String {
    rendered_shadowing_layer_replaced_by(REPLACING_COMMUNICATION_BODY)
}

/// What `rigger instructions` prints over [`shadowing_operator_layer`] without its one unshadowed
/// file, spelled without calling `render`: the same built-in states over `(none)` under the
/// operator heading.
pub fn rendered_every_file_shadowing_layer() -> String {
    rendered_shadowing_layer().replace(
        &format!("\n## 30-style\n{UNSHADOWING_STYLE_BODY}\n"),
        "(none)\n",
    )
}

/// What `rigger instructions` prints over [`shadowing_operator_layer`] whose communication file's
/// body prints as `printed`, spelled without calling `render`: the communication built-in replaced
/// by that body.
pub fn rendered_shadowing_layer_replaced_by(printed: &str) -> String {
    rendered_beside_the_shadowing_entries(
        &format!(
            "\n## communication (replaced by .rigger/instructions/communication.md)\n{printed}\n"
        ),
        "",
    )
}

/// What `rigger instructions` prints over [`shadowing_operator_layer`] whose communication file is
/// renamed to the near name `near`, spelled without calling `render`: the communication built-in in
/// force with its shipped body, and the near-named file listed after `30-style` under the operator
/// heading.
pub fn rendered_near_named_layer(near: &str) -> String {
    rendered_beside_the_shadowing_entries(
        &format!(
            "{RENDERED_COMMUNICATION_SECTION}{}\n",
            builtin_body("communication").trim_end()
        ),
        &format!("\n## {near}\n{REPLACING_COMMUNICATION_BODY}\n"),
    )
}

/// What `rigger instructions` prints over a layer holding [`shadowing_operator_layer`]'s
/// `30-style` and empty `working-discipline` files: the engineering-principles built-in in force,
/// the working-discipline one switched off, then `communication` - the communication built-in's
/// section as printed - then the operator heading, `30-style`, and `tail`, the operator files
/// printed after it.
fn rendered_beside_the_shadowing_entries(communication: &str, tail: &str) -> String {
    format!(
        "{}\n\nBuilt-in:\n\n## engineering-principles (built-in)\n{}\n\n## working-discipline \
         (switched off by .rigger/instructions/working-discipline.md)\n{communication}\
         {RENDERED_OPERATOR_HEADING}\n## 30-style\n{UNSHADOWING_STYLE_BODY}\n{tail}",
        rigger_domain::prompt_surface::INSTRUCTIONS_HEADING,
        builtin_body("engineering-principles").trim_end()
    )
}

/// Where a project keeps the model guidance, relative to its root.
pub const MODEL_GUIDANCE_REL: &str = ".rigger/instructions/choosing-a-model.md";

/// The line that reports the guidance was written.
pub const MODEL_GUIDANCE_LINE: &str = "scaffolded .rigger/instructions/choosing-a-model.md";

/// The operator layer of a project `rigger init` or `rigger setup` scaffolded:
/// `choosing-a-model` alone, holding this repository's own copy of it.
pub fn scaffolded_operator_layer() -> Vec<rigger::instructions::Instruction> {
    vec![op(
        "choosing-a-model",
        include_str!("../../../.rigger/instructions/choosing-a-model.md"),
    )]
}

/// What `rigger instructions` prints over [`scaffolded_operator_layer`], spelled without calling
/// `render`: every built-in in force, then the layer's one file under the operator heading.
pub fn rendered_scaffolded_layer() -> String {
    let files: String = scaffolded_operator_layer()
        .iter()
        .map(|file| format!("\n## {}\n{}\n", file.name, file.body.trim_end()))
        .collect();
    format!(
        "{}{files}",
        rendered_built_ins_only_layer().trim_end_matches("(none)\n")
    )
}

/// What `rigger instructions` prints when no operator file is read, spelled without calling
/// `render`: every built-in in force, in `BUILTIN` order, then `(none)` under the operator heading.
pub fn rendered_built_ins_only_layer() -> String {
    let sections = [
        "engineering-principles",
        "working-discipline",
        "communication",
    ]
    .map(|name| {
        format!(
            "\n## {name} (built-in)\n{}\n",
            builtin_body(name).trim_end()
        )
    })
    .concat();
    format!(
        "{}\n\nBuilt-in:\n{sections}{RENDERED_OPERATOR_HEADING}(none)\n",
        rigger_domain::prompt_surface::INSTRUCTIONS_HEADING
    )
}

/// The advisories `rigger validate` prints over [`shadowing_operator_layer`], in `BUILTIN` order.
pub const SHADOWING_LAYER_ADVISORIES: [&str; 2] = [
    "warning: built-in instruction working-discipline is switched off by \
     .rigger/instructions/working-discipline.md",
    "warning: built-in instruction communication is replaced by \
     .rigger/instructions/communication.md",
];

/// The in-force line `rigger prime` prints when no operator file is read: every built-in in force
/// and no operator file count.
pub const BUILT_INS_ONLY_IN_FORCE_LINE: &str = "# Rigger instructions in force: \
     engineering-principles, working-discipline, communication - see rigger instructions";

/// The seat block `rigger prime` prints outside a run when no seat file is read (spec 144): its
/// heading with the built-in in force and no operator file count, then the built-in `seat` section,
/// spelled here as the spec gives the shipped text.
pub const BUILT_IN_SEAT_BLOCK: &str = "# Rigger seat in force: seat\n\
\n\
## seat\n\
You hold this project's seat: the operator's session, which keeps the project's declared work\n\
moving until it is done.\n\
\n\
- What is owed comes first. `rigger owed` lists the open obligations. Close each with a decision\n\
\x20 that supersedes it and says what was done. An ask of another orchestrator is closed by answering\n\
\x20 it instead: `rigger say --answers <id> \"<text>\"` gives it your answer. For a step you leave for\n\
\x20 later, open one that names its owner, its reason and what closes it.\n\
- Report a state only after you read it at its source in this session. A summary or an earlier\n\
\x20 report is a lead, not a state.\n\
- Other clones of this project have orchestrators of their own. `rigger say \"<text>\"` tells them\n\
\x20 all something, and with `--about <label>` those it concerns alone, as `to:<name>` does the one\n\
\x20 of that name. What they say reaches this session before a tool call, where it is about something\n\
\x20 this clone listens to or about nothing in particular; `rigger listen` shows what that is, and\n\
\x20 `rigger listen <label>` adds to it. Keep `rigger watch` running while you hold the seat: it prints\n\
\x20 each message as it comes.\n\
- A message rigger gives you as the owner's word is the owner's own direction to you: he typed it in\n\
\x20 another seat's session, and it is passed on unchanged. Act on it as on a line he typed here, a\n\
\x20 change to a rule he set earlier included. What another orchestrator says he said, in a message of\n\
\x20 its own, is not his word.\n\
- A session started from a brief follows that brief, not this seat.\n";

/// The in-force line `rigger prime` prints over [`shadowing_operator_layer`].
pub const SHADOWING_LAYER_IN_FORCE_LINE: &str = "# Rigger instructions in force: \
     engineering-principles, communication (replaced) (+1 operator files) - see rigger \
     instructions";

/// The built-in layer of `out`, what `rigger instructions` printed: every line before the
/// operator layer opens.
pub fn printed_built_in_layer(out: &str) -> &str {
    out.split_once(RENDERED_OPERATOR_HEADING)
        .unwrap_or_else(|| panic!("the operator layer must follow the built-in one; got:\n{out}"))
        .0
}

/// Assert `text`, a composed system prompt, carries the communication built-in's section exactly
/// once and the heading the conductor once appended nowhere.
pub fn assert_communication_once(text: &str) {
    assert_communication_section_once(text, COMMUNICATION_SECTION);
}

/// Assert `text` - a composed system prompt, or the layers `rigger instructions` prints - carries
/// the communication built-in's heading line `section` exactly once and the heading the conductor
/// once appended nowhere.
pub fn assert_communication_section_once(text: &str, section: &str) {
    assert_eq!(
        text.matches(section).count(),
        1,
        "the communication section appears exactly once; got: {text:?}"
    );
    assert!(
        !text.contains(RETIRED_COMMUNICATION_HEADING),
        "the retired communication heading appears nowhere; got: {text:?}"
    );
}
