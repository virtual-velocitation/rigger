//! Built-in instruction fixtures, shared by the instruction layer's unit tests, the conductor's
//! prompt tests, the binary's tests and the integration suites: the heading a critiquing persona's
//! critique section opens with; the fact the sdet-author's prompt states for a documentation-only
//! round and the sdet-author persona `rigger init` seeds; the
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

/// The section heading a critiquing persona holds the critique method under.
pub const WHEN_YOU_CRITIQUE_HEADING: &str = "## When you critique a spec or a plan";

/// The `sdet-author` persona `rigger init` seeds as `.rigger/agents/sdet-author.md` when the
/// workflow declares it the test author, byte for byte.
pub fn sdet_author_seed() -> String {
    "---\nid: sdet-author\nmodel: opus\ntools: [Read, Edit, Write, Grep, Glob, Bash, \
         Agent]\nisolation: worktree\nrecurse: true\n---\nYou author the periphery tests of \
         ONE unit inside its worktree, after the implementer's\ntests pass and before the \
         gates run: contract, API and integration tests that drive the\nunit from outside. \
         You never author or change a unit test. Find the unit's boundary\nsurface from its \
         diff, write one test per behaviour at that surface.\n\n## A documentation-only \
         round\n\nExtend the existing owner test's needle for the changed \
         sentence, or add no pin; never a new test.\n"
        .to_string()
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

/// The review `tier`'s task `prompt` carries the reviewer `discipline` exactly once and no built-in
/// instruction's body, which reaches the tier through its system prompt.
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
    assert_carries_each_built_in(&format!("the {tier} task prompt"), prompt, 0);
}

/// `text`, which `what` names, carries the body of each built-in instruction exactly `times`
/// times, whitespace normalized.
pub fn assert_carries_each_built_in(what: &str, text: &str, times: usize) {
    let normalized = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let held = normalized(text);
    for (name, body) in rigger::instructions::BUILTIN {
        assert_eq!(
            held.matches(&normalized(body)).count(),
            times,
            "{what} carries the {name:?} built-in {times} time(s); it was:\n{text}"
        );
    }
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
/// heading with the built-in in force and no operator file count, then the built-in `seat` section.
pub const BUILT_IN_SEAT_BLOCK: &str = concat!(
    "# Rigger seat in force: seat\n\n## seat\n",
    include_str!("../../../crates/rigger-domain/src/seat.md")
);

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
