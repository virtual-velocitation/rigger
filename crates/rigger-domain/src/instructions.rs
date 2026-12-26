//! Instruction injection: rigger is a harness, so the instructions every spawned agent
//! receives are LAYERED, not hard-coded into personas. A spawn's system prompt is composed by
//! [`compose`] as
//!
//! ```text
//! persona  +  BUILT-IN instructions  +  OPERATOR instructions
//!             (the communication discipline among them)
//! ```
//!
//! The BUILT-IN layer ships inside the binary ([`BUILTIN`]) and reaches every agent rigger
//! spawns anywhere, for every consumer, regardless of persona text, unless replaced or switched
//! off; an operator file named byte for byte as a built-in entry, its body not blank, replaces
//! that entry's body in the entry's place, and one whose body is blank switches the entry off,
//! so neither the entry nor the file is injected ([`resolve_layers`]). The OPERATOR layer is
//! every other `*.md` under `.rigger/instructions/`, in filename order, read by the store-gated
//! loader in `config_store` and carried on `Config::instructions`, so this module stays pure
//! and compiles in the `core` lane. `rigger instructions` prints every layer, each built-in with
//! its state - in force, replaced or switched off - ([`render`]) so an operator can read exactly
//! what their agents are held to; `rigger validate` warns of each shadowed built-in
//! ([`shadow_advisories`]).
//!
//! The resolver takes its built-in list ([`resolve_layers_over`]) and [`sections`] prints the
//! sections of any resolution, so the module also holds the seat's list ([`SEAT_BUILTIN`]),
//! resolved by the same shadowing rule; the seat reaches no spawn.

use crate::config::{INSTRUCTIONS_DIR, RIGGER_DIR};
use crate::prompt_surface::INSTRUCTIONS_HEADING;

/// One instruction section: `name` is the file stem (or the built-in id) and `body` its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub name: String,
    pub body: String,
}

/// The built-in layer, in the order it is injected, each entry unless a same-named operator file
/// replaces or switches it off ([`resolve_layers`]). The first entry is the engineering law
/// the project holds every change to: Clean Architecture, SOLID, DRY, KISS, YAGNI, TDD and
/// BDD where relevant. The second is the working discipline every agent follows: one pass by
/// excellence, reading the whole spec a task names, a turn's end being the session's end (every
/// job waited on inside the turn), the hand-over an author's tree meets before it reports (each
/// outcome with the check that proves it), the review method with the rule that only wrong code,
/// an unmet Done-when criterion or a missing test for a behaviour one names blocks, every other
/// finding a note, dropping a pedantic point before raising it, and fanning mechanical work out to
/// the `lookup` and `verify` helpers.
/// The third is the communication discipline: each decision and finding recorded the moment it
/// is made, peers checked between actions, a peer's decision superseded explicitly.
/// A harness-wide rule lives here once,
/// never copied into persona files; a persona carries only the project's anchors for it.
pub const BUILTIN: &[(&str, &str)] = &[
    (
        "engineering-principles",
        include_str!("instructions/engineering-principles.md"),
    ),
    (
        "working-discipline",
        include_str!("instructions/working-discipline.md"),
    ),
    (
        "communication",
        include_str!("instructions/communication.md"),
    ),
];

/// The seat's built-in list (spec 144): one entry, `seat`, the job of the operator's session,
/// which a same-named seat file replaces or switches off ([`resolve_layers_over`]). It reaches
/// no spawn.
pub const SEAT_BUILTIN: &[(&str, &str)] = &[("seat", include_str!("seat.md"))];

/// What the operator layer made of one built-in entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerState<'a> {
    /// No operator file shadows the entry: its shipped body is in force.
    BuiltIn(&'static str),
    /// An operator file of the same name replaces the entry: the file's body, its leading
    /// U+FEFF stripped, is in force in the entry's place.
    Replaced(&'a str),
    /// An operator file of the same name with a blank body switches the entry off: nothing is
    /// in force in its place.
    SwitchedOff,
}

impl<'a> LayerState<'a> {
    /// The body in force in the entry's place: the shipped body ([`LayerState::BuiltIn`]), the
    /// operator file's ([`LayerState::Replaced`]), or `None` for a switched-off entry.
    pub fn in_force(self) -> Option<&'a str> {
        match self {
            LayerState::BuiltIn(body) | LayerState::Replaced(body) => Some(body),
            LayerState::SwitchedOff => None,
        }
    }

    /// How a same-named operator file shadows the entry, as the reports word it: `replaced`,
    /// `switched off`, or `None` when no operator file shadows it.
    pub fn shadow_verb(self) -> Option<&'static str> {
        match self {
            LayerState::BuiltIn(_) => None,
            LayerState::Replaced(_) => Some("replaced"),
            LayerState::SwitchedOff => Some("switched off"),
        }
    }
}

/// One built-in entry, in the order of the list resolved over, with the state the operator layer
/// left it in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuiltInLayer<'a> {
    pub name: &'static str,
    pub state: LayerState<'a>,
}

/// The resolved layers: every entry of the built-in list resolved over, with its state, then the
/// operator files that shadow no entry of it, in the order given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layers<'a> {
    pub builtins: Vec<BuiltInLayer<'a>>,
    pub operator: Vec<&'a Instruction>,
}

/// Resolve the instruction layer: [`resolve_layers_over`] over [`BUILTIN`].
pub fn resolve_layers(operator: &[Instruction]) -> Layers<'_> {
    resolve_layers_over(BUILTIN, operator)
}

/// Resolve every entry of `builtin` against `operator`, the one authority for shadowing. An
/// operator file whose `name` equals an entry's name byte for byte (case-sensitive, never
/// trimmed) shadows that entry and leaves the operator layer: a body that is not blank -
/// empty once one leading U+FEFF is stripped and Unicode White_Space trimmed - replaces it
/// ([`LayerState::Replaced`]), a blank one switches it off ([`LayerState::SwitchedOff`]).
/// Every other file, a near name or an entry of another list included, stays in the operator
/// layer in the order given.
pub fn resolve_layers_over<'a>(
    builtin: &[(&'static str, &'static str)],
    operator: &'a [Instruction],
) -> Layers<'a> {
    let shadows = |ins: &Instruction, name: &str| ins.name == name;
    let builtins = builtin
        .iter()
        .map(|&(name, body)| BuiltInLayer {
            name,
            state: match operator.iter().find(|ins| shadows(ins, name)) {
                Some(ins) => match without_bom(&ins.body) {
                    blank if blank.trim().is_empty() => LayerState::SwitchedOff,
                    body => LayerState::Replaced(body),
                },
                None => LayerState::BuiltIn(body),
            },
        })
        .collect();
    let operator = operator
        .iter()
        .filter(|ins| !builtin.iter().any(|&(name, _)| shadows(ins, name)))
        .collect();
    Layers { builtins, operator }
}

/// `body` with its one leading U+FEFF (a byte-order mark) stripped.
fn without_bom(body: &str) -> &str {
    body.strip_prefix('\u{feff}').unwrap_or(body)
}

/// Compose `persona` followed by the built-in layer and then `operator`, as [`sections`] prints
/// them over [`resolve_layers`], beneath [`INSTRUCTIONS_HEADING`], which is printed even when no
/// section follows it. An empty persona still receives every built-in not switched off; an empty
/// operator layer adds nothing after the built-ins. It is the one authority for every spawn's
/// system prompt: the conductor, the canary runner and the spec critic all thread its output,
/// appending nothing after it.
pub fn compose(persona: &str, operator: &[Instruction]) -> String {
    let mut out = String::from(persona);
    out.push_str("\n\n");
    out.push_str(INSTRUCTIONS_HEADING);
    out.push('\n');
    out.push_str(&sections(&resolve_layers(operator)));
    out
}

/// The sections of `layers`, each under its own `## <name>` heading after a blank line, its body
/// with trailing whitespace trimmed: every built-in entry in force or replaced in list order (a
/// switched-off one prints none), then every operator file in order. Nothing for no section.
pub fn sections(layers: &Layers) -> String {
    let mut out = String::new();
    for layer in &layers.builtins {
        if let Some(body) = layer.state.in_force() {
            push_section(&mut out, layer.name, body);
        }
    }
    for ins in &layers.operator {
        push_section(&mut out, &ins.name, &ins.body);
    }
    out
}

/// The text `rigger instructions` prints, read from [`resolve_layers`]: every built-in in
/// [`BUILTIN`] order labelled with its state - `(built-in)` with its shipped body, `(replaced by
/// .rigger/instructions/<name>.md)` with the operator file's body, or `(switched off by
/// .rigger/instructions/<name>.md)` with no body - then each operator file that shadows no
/// built-in, by name, or `(none)` when no such file remains.
pub fn render(operator: &[Instruction]) -> String {
    let layers = resolve_layers(operator);
    let mut out = String::new();
    out.push_str(INSTRUCTIONS_HEADING);
    out.push_str("\n\nBuilt-in:\n");
    for layer in &layers.builtins {
        let label = shadowed_by(layer).unwrap_or_else(|| "built-in".to_string());
        let heading = format!("{} ({label})", layer.name);
        match layer.state.in_force() {
            Some(body) => push_section(&mut out, &heading, body),
            None => push_heading(&mut out, &heading),
        }
    }
    out.push_str(&format!(
        "\nOperator ({}, filename order):\n",
        operator_path("*.md")
    ));
    if layers.operator.is_empty() {
        out.push_str("(none)\n");
    }
    for ins in layers.operator {
        push_section(&mut out, &ins.name, &ins.body);
    }
    out
}

/// One warning line per built-in an operator file replaces or switches off, in [`BUILTIN`]
/// order, read from [`resolve_layers`]: `warning: built-in instruction <name> is replaced by
/// .rigger/instructions/<name>.md` or `... is switched off by .rigger/instructions/<name>.md`.
/// A layer that shadows no built-in yields none. `rigger validate` prints each to stderr and
/// still succeeds.
pub fn shadow_advisories(operator: &[Instruction]) -> Vec<String> {
    resolve_layers(operator)
        .builtins
        .iter()
        .filter_map(|layer| {
            shadowed_by(layer)
                .map(|by| format!("warning: built-in instruction {} is {by}", layer.name))
        })
        .collect()
}

/// What shadows `layer`: `replaced by <file>` or `switched off by <file>`, the file being the
/// operator file named as the built-in, or `None` for a built-in no operator file shadows.
fn shadowed_by(layer: &BuiltInLayer) -> Option<String> {
    layer
        .state
        .shadow_verb()
        .map(|verb| format!("{verb} by {}", operator_path(&format!("{}.md", layer.name))))
}

/// `file` under the operator layer's directory, as the reports name it.
pub fn operator_path(file: &str) -> String {
    format!("{RIGGER_DIR}/{INSTRUCTIONS_DIR}/{file}")
}

fn push_section(out: &mut String, name: &str, body: &str) {
    push_heading(out, name);
    out.push_str(body.trim_end());
    out.push('\n');
}

/// A section's `## <name>` heading line, after a blank line.
fn push_heading(out: &mut String, name: &str) {
    out.push_str("\n## ");
    out.push_str(name);
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        assert_carries_the_review_method, builtin_body, builtin_section, expected_sections,
        house_and_team_operator_layer, op, rendered_every_file_shadowing_layer,
        rendered_shadowing_layer, shadowing_operator_layer, CHECK_THE_PEERS,
        COMMUNICATION_NEAR_NAME, NON_EMPTY_BLANK_BODIES, PROGRESS_CADENCE, RECORD_EACH_DECISION,
        RECORD_EACH_FINDING, REPLACING_COMMUNICATION_BODY, SHADOWING_LAYER_ADVISORIES,
        SUPERSEDE_A_PEER,
    };

    #[test]
    fn compose_places_persona_then_builtin_then_operator_in_order() {
        let persona = "You are the persona.";
        let sys = compose(persona, &house_and_team_operator_layer());
        let persona = sys.find(persona).expect("persona leads");
        let heading = sys
            .find(INSTRUCTIONS_HEADING)
            .expect("the instructions heading follows the persona");
        let builtin = sys
            .find("## engineering-principles")
            .expect("the built-in layer is present");
        let house = sys
            .find("## 10-house")
            .expect("the first operator file follows the built-ins");
        let team = sys
            .find("## 20-team")
            .expect("the second operator file follows the first");
        assert!(
            persona < heading && heading < builtin && builtin < house && house < team,
            "layers must appear in injection order; got:\n{sys}"
        );
        assert!(
            sys.contains("House rule.") && sys.contains("Team rule."),
            "operator bodies are carried verbatim"
        );
    }

    #[test]
    fn an_empty_persona_still_receives_every_built_in_layer() {
        let sys = compose("", &[]);
        assert!(
            sys.starts_with("\n\n# Rigger instructions"),
            "no persona means the layers open the prompt; got: {sys:?}"
        );
        for (name, body) in BUILTIN {
            assert!(
                sys.contains(&format!("## {name}")),
                "built-in {name:?} must be present"
            );
            assert!(
                sys.contains(body.trim_end()),
                "built-in {name:?} body must be carried verbatim"
            );
        }
    }

    #[test]
    fn the_built_in_law_names_every_principle_the_project_holds() {
        let (_, body) = BUILTIN[0];
        for phrase in [
            "Clean Architecture",
            "SOLID",
            "DRY",
            "KISS",
            "\n\n**YAGNI.** Build exactly the unit's share of what the spec asks for: its criterion, \
             within the\nspec's goal and constraints. No speculative parameter, interface method, \
             config key, feature flag\nor \"for later\" abstraction. Anything the spec does not ask \
             for and no caller uses is removed\nbefore review.\n\n",
            "TDD",
            "BDD",
        ] {
            assert!(
                body.contains(phrase),
                "the built-in law must name {phrase:?}"
            );
        }
    }

    #[test]
    fn the_built_in_layer_is_the_law_then_the_working_discipline_then_communication() {
        let names: Vec<&str> = BUILTIN.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "engineering-principles",
                "working-discipline",
                "communication"
            ],
            "the built-in layer is exactly the law, the working discipline and the communication \
             discipline, in that order"
        );
    }

    /// Spec 120, criterion 14: the third built-in entry, which the layer-order test above names
    /// `communication`, carries the communication discipline's body verbatim: the old conductor
    /// constant's every line after its heading line, with the progress bullet spec 121 lands
    /// after its last bullet, the progress cadence's one home now that every host's progress
    /// text names only its verb and that verb's arguments.
    #[test]
    fn the_third_built_in_is_the_communication_discipline_verbatim() {
        let body = format!(
            "You are one of several agents working concurrently against a shared event log. \
                 Other agents act on what you record, live - so your communication is part of the \
                 work, not an afterthought.\n\
                 - {RECORD_EACH_DECISION} Emit immediately, one decision at a time - never batch \
                 them up to the end of your turn, because a concurrent agent must see your \
                 decision while it is still acting.\n\
                 - {RECORD_EACH_FINDING} Do not hold findings back to a final summary.\n\
                 - {CHECK_THE_PEERS} Do this before you commit to a direction, not after.\n\
                 - {supersede} Diverging silently splits the work; superseding explicitly keeps \
                 every agent on one story.\n\
                 - {progress}\n\
                 The exact JSON shapes for these emits are given in your task instructions; this \
                 section governs the DISCIPLINE and cadence - follow it on every turn.\n",
            supersede = SUPERSEDE_A_PEER.join(" "),
            progress = PROGRESS_CADENCE.join(" ")
        );
        assert_eq!(
            BUILTIN.get(2).map(|(_, body)| *body),
            Some(body.as_str()),
            "the third built-in carries the communication discipline's body verbatim"
        );
    }

    /// The built-in working discipline's body.
    fn working_discipline() -> &'static str {
        builtin_body("working-discipline")
    }

    /// The persona this module's `compose` tests compose over and [`expected_prompt`] expects;
    /// only the tests of the persona's place and of an empty persona name their own.
    const PERSONA: &str = "P.";

    /// The prompt `compose(PERSONA, ..)` must return: the persona, the bare
    /// [`INSTRUCTIONS_HEADING`], then each named section in order, its body with trailing
    /// whitespace trimmed.
    fn expected_prompt(sections: &[(&str, &str)]) -> String {
        crate::test_support::expected_composed_prompt(PERSONA, sections)
    }

    /// Spec 120, criterion 2: an operator file named as a built-in byte for byte replaces that
    /// built-in's body in place, under the built-in's own heading; the file never also appends,
    /// and the layers open under the bare heading with no "(non-negotiable)" anywhere.
    #[test]
    fn a_same_named_operator_file_replaces_the_built_in_body_in_place_under_the_bare_heading() {
        let body = "Our team posts every decision in the run channel.\n- One line each.";
        let sys = compose(PERSONA, &[op("communication", body)]);
        assert_eq!(
            sys,
            expected_prompt(&[
                builtin_section("engineering-principles"),
                builtin_section("working-discipline"),
                ("communication", body),
            ]),
            "the replacing body sits byte for byte in the communication section, in the \
             built-in's place, and is not appended again"
        );
        assert!(
            !sys.contains("(non-negotiable)"),
            "no \"(non-negotiable)\" remains anywhere in the composed prompt; got:\n{sys}"
        );
    }

    /// A replacing body is printed with its one leading U+FEFF (a byte-order mark) stripped; the
    /// strip takes one only, so a second leading U+FEFF is the body's own text and stays.
    #[test]
    fn a_replacing_body_is_printed_without_its_leading_byte_order_mark() {
        for (file_body, printed) in [
            ("\u{feff}House discipline.", "House discipline."),
            (
                "\u{feff}\u{feff}Team discipline.",
                "\u{feff}Team discipline.",
            ),
        ] {
            let sys = compose(PERSONA, &[op("working-discipline", file_body)]);
            assert_eq!(
                sys,
                expected_prompt(&[
                    builtin_section("engineering-principles"),
                    ("working-discipline", printed),
                    builtin_section("communication"),
                ]),
                "the replacing body {file_body:?} loses its one leading byte-order mark and nothing else"
            );
        }
    }

    /// A name that differs from a built-in's by case or a trailing space shadows nothing: the
    /// built-in stays and the file appends after the built-ins, in the order given.
    #[test]
    fn a_near_name_shadows_nothing_and_appends_after_the_built_ins() {
        let sys = compose(
            PERSONA,
            &[
                op("Communication", "Case rule."),
                op(COMMUNICATION_NEAR_NAME, "Space rule."),
            ],
        );
        assert_eq!(
            sys,
            expected_prompt(&[
                builtin_section("engineering-principles"),
                builtin_section("working-discipline"),
                builtin_section("communication"),
                ("Communication", "Case rule."),
                (COMMUNICATION_NEAR_NAME, "Space rule."),
            ]),
            "a case change or a trailing space is another name, appended as an operator file"
        );
    }

    /// Spec 120, criterion 3: a same-named file whose body is blank once one leading U+FEFF is
    /// stripped and Unicode White_Space trimmed switches its built-in off: neither the built-in's
    /// section nor the file's is injected, and every other section is unchanged.
    #[test]
    fn a_blank_same_named_file_switches_its_built_in_off() {
        for blank in std::iter::once(Default::default()).chain(NON_EMPTY_BLANK_BODIES) {
            let sys = compose(PERSONA, &[op("engineering-principles", blank)]);
            assert_eq!(
                sys,
                expected_prompt(&[
                    builtin_section("working-discipline"),
                    builtin_section("communication"),
                ]),
                "the blank body {blank:?} injects no section for the built-in or the file"
            );
        }
    }

    /// The strip that decides blankness takes one leading U+FEFF only: a body of two is the
    /// second U+FEFF, not blank, so it replaces the built-in rather than switching it off.
    #[test]
    fn a_body_of_two_byte_order_marks_replaces_rather_than_switches_off() {
        let sys = compose(PERSONA, &[op("engineering-principles", "\u{feff}\u{feff}")]);
        assert_eq!(
            sys,
            expected_prompt(&[
                ("engineering-principles", "\u{feff}"),
                builtin_section("working-discipline"),
                builtin_section("communication"),
            ]),
            "one U+FEFF survives the strip, so the body is not blank and replaces"
        );
    }

    /// Two blank same-named files switch two built-ins off and leave the third built-in and the
    /// operator file between those files in place, under the bare heading; the review method the
    /// working discipline's `## When you review` section holds goes with it.
    #[test]
    fn two_blank_same_named_files_switch_two_built_ins_off_and_leave_the_operator_layer() {
        let sys = compose(
            PERSONA,
            &[
                op("communication", "\u{3000}"),
                op("40-ops", "Ops rule."),
                op("working-discipline", "\u{2028}"),
            ],
        );
        assert_eq!(
            sys,
            expected_prompt(&[
                builtin_section("engineering-principles"),
                ("40-ops", "Ops rule."),
            ]),
            "the two switched-off built-ins and their files print nothing; the rest is unchanged"
        );
        assert_carries_the_review_method("the prompt with working-discipline off", &sys, 0);
    }

    /// With every built-in switched off and no other operator file, the prompt is the persona
    /// and the bare heading alone.
    #[test]
    fn the_heading_stays_when_every_built_in_is_switched_off() {
        let sys = compose(
            PERSONA,
            &[
                op("engineering-principles", "\u{a0}"),
                op("working-discipline", "\u{feff} "),
                op("communication", "\u{85}"),
            ],
        );
        assert_eq!(
            sys,
            expected_prompt(&[]),
            "the heading is printed though no section remains"
        );
    }

    #[test]
    fn the_working_discipline_carries_one_pass_and_the_fan_out_helpers() {
        let body = working_discipline();
        for heading in [
            crate::test_support::ONE_PASS_HEADING,
            crate::test_support::FAN_OUT_HEADING,
        ] {
            assert_eq!(
                body.matches(heading).count(),
                1,
                "the working discipline carries {heading:?} exactly once"
            );
        }
        for phrase in [
            "`lookup` (Haiku, graph-only): ONE instance PER GRAPH NODE",
            "`verify` (Sonnet, with a shell): ONE instance",
            "`.claude/agents/`",
            "never over files",
        ] {
            assert!(
                body.contains(phrase),
                "the fan-out section must name {phrase:?}"
            );
        }
        // Only a gate command takes a machine-wide build slot; an agent's build does not, so
        // the verify helper runs one at a time because builds compete for the machine, never
        // because they hold a slot.
        // Read by its words, so a rewrap of the markdown never moves either verdict.
        let words = body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            words.contains("the machine-wide build slots belong to gate commands alone"),
            "the verify rule must name who holds the build slots"
        );
        assert!(
            !words.contains("builds hold the machine-wide build slots"),
            "an agent's build holds no machine-wide build slot"
        );
        // Narrowing an instrument is named for any gate, and the verify helper for any run,
        // never one gate's tool.
        for phrase in [
            "ONE instance for a build, a test run or a reproduction.",
            "Narrowing any gate's instrument (an exclusion list, a skip attribute, a lint \
             suppression, a lowered threshold, a filter that hides a case, a deleted or weakened \
             test, a `--force`)",
            "deleting the code a finding lives in",
            "is the same defect as the finding it hides and a failure even when the gate goes \
             green - the adversary and the adjudicator treat it as one.",
        ] {
            assert!(
                words.contains(phrase),
                "the working discipline must say {phrase:?}"
            );
        }
        // A blocked command is an error naming its alternative, never the end of the turn.
        assert!(
            words.contains(
                "A denied or blocked command comes back to you as an error that names its \
                 alternative; your turn is not over - use the alternative."
            ),
            "the working discipline must send a blocked agent to the alternative its error names"
        );
    }

    /// A headless spawn's session ends with its turn: the discipline states that once, in a
    /// section every agent reads, as the outcome (every job waited on inside the turn) and its
    /// check, and the denied-command sentence hangs under it, then the git-refusal paragraph: a
    /// refused git step or a held stop is fixed at its cause, never forced past, and no work the
    /// task produced is reset, deleted or discarded past it, while a leftover that is not the
    /// task's output may be taken out of the tree; another unit's branch or worktree is never
    /// touched. Read by its words, so a rewrap never moves a verdict.
    #[test]
    fn the_working_discipline_states_once_that_a_turns_end_is_the_sessions_end() {
        let body = working_discipline();
        use crate::test_support::TURN_END_HEADING as HEADING;
        assert_eq!(
            body.matches(HEADING).count(),
            1,
            "the working discipline carries {HEADING:?} exactly once"
        );
        let words = body.split_whitespace().collect::<Vec<_>>().join(" ");
        for phrase in [
            "When you end your turn the process exits and nothing re-invokes you",
            "a job you start in the background and any watch you arm die with the process",
            "So you wait for every job inside your turn - a foreground command, or an \
             `until`-loop that polls its output - and read its result before you write a word \
             of your report.",
            "A command the host moves to the background when it reaches its timeout is such a \
             job",
            "Check: when you end your turn, no job you started is running and every claim in \
             your report names the output it rests on.",
            "When git refuses a step, or your session's stop is held over the state of your \
             tree, your turn is not over either: read the message, find the cause and fix the \
             cause, then end as your task asks.",
            "Never force past a refusal, and never reset, delete or discard work your task \
             produced to get past one; a leftover that is not your task's output, such as a \
             scratch file, may be taken out of the tree.",
            "Never touch another unit's branch or worktree.",
        ] {
            assert!(
                words.contains(phrase),
                "the turn's-end section must say {phrase:?}"
            );
        }
        let section = words
            .find(HEADING)
            .expect("the turn's-end section is present");
        let denied = words
            .find("A denied or blocked command comes back to you")
            .expect("the denied-command sentence is present");
        let refused = words
            .find("When git refuses a step")
            .expect("the git-refusal paragraph is present");
        let hand_over = words
            .find(crate::test_support::HAND_OVER_HEADING)
            .expect("the hand-over section is present");
        assert!(
            section < denied && denied < refused && refused < hand_over,
            "the denied-command sentence, then the git-refusal paragraph, hang under the \
             turn's-end section"
        );
    }

    /// The hand-over section states each outcome an author's tree must meet before it reports,
    /// with the check that proves it, and no check owes a record: the checks the change needs
    /// run in the author's worktree, each to completion inside the turn; generated files
    /// committed with their inputs; tests table-driven - the cases of one behaviour over different
    /// values rows of one table, never copies of a test function - and each table, fixture,
    /// helper, builder or oracle added existing once, looked up where the test helpers live and
    /// moved to the shared home when a second test home needs it, duplication the author did not
    /// write named as the tree's debt and never lifted, a lift's call-site rewrite never making a
    /// statement the author's, checked by each added shape having been looked up where the test
    /// helpers live and each behaviour reading as one table, no gate run asked; every
    /// sentence about the changed behaviour true at head, checked by reading the changed files'
    /// module docs and the docs of the changed items and of their callers, read from the graph at
    /// depth 1, against head, a renamed or retired name's old spelling counted to zero or each
    /// remaining occurrence named; nothing added that nothing reads; the red test's body
    /// untouched by the green commit; every fact the production delta states - a SQL conjunct
    /// inside a query string included - with one home the author names; a whole-tree audit a
    /// rejection's pattern item requires fixing every site of the shape, its record bounded to
    /// each search with its hit count and each site fixed, never every hit listed or
    /// dispositioned, a search term found inside a longer identifier no hit; and a probe that
    /// edits the tree - the sharpest case of a turn's end being the session's end - run to
    /// completion and restored before the turn ends; and the gate verb named, whose verdict on a
    /// commit the driver reuses. No sentence-walk record, witness, rule
    /// search, one-home line or lens re-derivation is owed, and no hand mutation rule or
    /// per-literal shape search is carried. Read by its words, so a rewrap never moves a verdict.
    #[test]
    fn the_working_discipline_states_each_hand_over_outcome_and_its_check() {
        let body = working_discipline();
        assert_eq!(
            body.matches(crate::test_support::HAND_OVER_HEADING).count(),
            1,
            "the working discipline carries the hand-over section exactly once"
        );
        let words = body.split_whitespace().collect::<Vec<_>>().join(" ");
        for phrase in [
            "run the checks your change needs yourself, in your worktree, before you report; the \
             checks owe no record.",
            "The gates confirm, never discover.",
            "The stage's gates run the full battery on your committed tree and are the \
             authority: you run only the checks your change needs",
            "a gate failure comes back as the next round's finding",
            "regenerated and committed in the same commit that changed its inputs",
            "`git status --porcelain` is empty at head",
            "Tests are table-driven, and a test-side shape you add exists once.",
            "Cases that check one behaviour over different values are rows of one table run by \
             one body, never copies of a test function that differ only in their values; a case \
             for a behaviour an existing table covers is a row added to that table.",
            "A table, fixture, helper, builder or oracle you add is looked up first where the \
             project's test helpers live and reused when it exists; when a second test home \
             needs one the first already spells, it moves to the shared home and both call it, \
             no assertion or expected value changed.",
            "Duplication you did not write is the tree's debt: your hand-over names it and you \
             do not lift it, and a lift's call-site rewrite does not make a statement yours.",
            "Every sentence about the changed behaviour is true at head.",
            "module docs, test names, test docs, assertion messages and operator docs say what \
             the code at head does",
            "Check: read the module doc of each file the change touches, and the doc of each item \
             it touches and of each caller of that item, which the project's graph names at depth \
             1 (`rigger graph --around <file>::<item> --depth 1`), against the code at head, \
             leaving each true or fixing it",
            "when you rename or retire a name, walk every spelling of the old term through the \
             tree",
            "The old spelling occurs zero times in the tree outside git history, counted over \
             every root",
            "test docs, test comments and assertion messages are sentences too",
            "or your hand-over names each remaining occurrence as a deliberate mention with its \
             reason",
            "Nothing is added that nothing reads.",
            "makes the red test pass without rewriting its body",
            "Every fact your production delta states has one home.",
            "A predicate is a boolean expression or a SQL conjunct, one inside a query string, a \
             format string or a macro argument the production code executes included, read as \
             the code's own expression, each operator and literal of it. Check: name its home.",
            "A probe that edits your tree is over before your turn is.",
            "runs to completion and restores the tree before your turn ends, never as a \
             detached or background job",
            "the attempt checkpoint commits whatever the worktree holds when your session ends \
             handing its work over",
            "the sharpest case of the rule that your turn's end is your session's end",
            "each run to completion inside your turn",
        ]
        .into_iter()
        .chain(crate::test_support::BOUNDED_AUDIT)
        .chain([
            crate::test_support::GATE_VERB_REUSE,
            crate::test_support::TABLE_CHECK,
        ]) {
            assert!(
                words.contains(phrase),
                "the hand-over section must say {phrase:?}"
            );
        }
        // No check owes a record: the walk, its witnesses, its rule searches, its one-home lines
        // and a reviewing lens's re-derivation of them are gone from the built-in layer, which
        // carries the review rule that makes a misstated sentence or a second spelling a note.
        for retired in [
            "<unit>-sentence-walk",
            "one-home line",
            "witness",
            "rule search",
            "walked set",
            "re-derive",
            "BLOCKING",
            "The record is owed on every change",
            "review-complete record",
        ] {
            assert!(
                !words.contains(retired),
                "the working discipline owes no per-unit record or lens re-derivation: {retired:?}"
            );
        }
        // The hand-over owes no record of hand-applied mutations; rigger's core is agnostic to
        // the mutation testing a project may wire as a gate of its own.
        assert!(
            !words.contains("Every mutable token") && !words.contains("<unit>-mutant-probes"),
            "the hand-over section carries no hand mutation rule"
        );
        // The item's callers come from the graph at depth 1; a bare `--around` answers the
        // item's whole file neighbourhood, so the check never names the graph undepthed.
        assert!(
            !words.contains("(the project's graph, or your persona's fallback)"),
            "the caller read must name the graph's depth"
        );
        // Tests are table-driven and a twin is a review note, so the hand-over owes no
        // per-literal shape search and no per-statement shape record.
        assert!(
            !words.contains("One search per literal")
                && !words.contains("The record is owed for every test-side shape"),
            "the hand-over owes no per-literal shape search and no per-statement shape record"
        );
    }

    #[test]
    fn every_built_in_section_heading_has_exactly_one_home() {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (name, body) in BUILTIN {
            for line in body.lines().filter(|l| l.starts_with("## ")) {
                if let Some((other, _)) = seen.iter().find(|(_, h)| *h == line) {
                    panic!("{line:?} is in both {other:?} and {name:?}; a rule has one home");
                }
                seen.push((name, line));
            }
        }
        assert!(
            seen.len() >= 4,
            "the law and the discipline each carry their sections; got {seen:?}"
        );
    }

    #[test]
    fn compose_places_the_working_discipline_after_the_law_and_before_the_operator_layer() {
        let sys = compose(PERSONA, &house_and_team_operator_layer()[..1]);
        let law = sys.find("## engineering-principles").expect("the law");
        let discipline = sys.find("## working-discipline").expect(
            "the working discipline reaches this spawn, which no operator file switches off",
        );
        let house = sys.find("## 10-house").expect("the operator file");
        assert!(
            law < discipline && discipline < house,
            "law, then discipline, then operator; got:\n{sys}"
        );
    }

    #[test]
    fn render_lists_built_in_then_operator_and_says_none_for_an_empty_operator_layer() {
        let none = render(&[]);
        assert!(
            none.contains("Built-in")
                && none.contains("## engineering-principles")
                && none.contains("(none)"),
            "an empty operator layer renders as (none); got:\n{none}"
        );
        let some = render(&house_and_team_operator_layer()[..1]);
        assert!(
            !some.contains("(none)") && some.contains("## 10-house"),
            "operator files render by name; got:\n{some}"
        );
        assert!(
            some.find("engineering-principles").unwrap() < some.find("10-house").unwrap(),
            "built-ins render first"
        );
    }

    /// Over the named-entry fixture, `render` prints the built-in kept in force with its shipped
    /// body, the replaced one with the operator file's body and the switched-off one with no body,
    /// each labelled with its state, then the one file that shadows nothing.
    #[test]
    fn render_names_each_built_in_of_the_fixture_as_in_force_replaced_or_switched_off() {
        assert_eq!(
            render(&shadowing_operator_layer()),
            rendered_shadowing_layer(),
            "each built-in is printed with its state and only the unshadowed file is an operator file"
        );
    }

    /// An operator layer whose every file shadows a built-in leaves no operator file to print.
    #[test]
    fn render_says_none_when_every_operator_file_shadows_a_built_in() {
        assert_eq!(
            render(&shadowing_operator_layer()[1..]),
            rendered_every_file_shadowing_layer(),
            "an all-shadowing operator layer renders as (none)"
        );
    }

    /// `shadow_advisories` names each built-in an operator file replaces or switches off, in
    /// `BUILTIN` order, and nothing for a layer that shadows none: an empty one, a near name, or a
    /// file of another name.
    #[test]
    fn shadow_advisories_name_each_shadowed_built_in_and_nothing_else() {
        assert_eq!(
            shadow_advisories(&shadowing_operator_layer()),
            SHADOWING_LAYER_ADVISORIES,
            "one advisory per replaced or switched-off built-in"
        );
        for layer in [
            Vec::new(),
            vec![op(COMMUNICATION_NEAR_NAME, REPLACING_COMMUNICATION_BODY)],
            shadowing_operator_layer()[..1].to_vec(),
        ] {
            assert_eq!(
                shadow_advisories(&layer),
                Vec::<String>::new(),
                "a layer that shadows no built-in advises nothing: {layer:?}"
            );
        }
    }

    /// What a resolution holds, by name: each built-in entry's name and state in list order,
    /// then the names of the appended operator files in order.
    fn resolved<'a>(layers: &Layers<'a>) -> (Vec<(&'static str, LayerState<'a>)>, Vec<&'a str>) {
        (
            layers.builtins.iter().map(|l| (l.name, l.state)).collect(),
            layers
                .operator
                .iter()
                .map(|ins| ins.name.as_str())
                .collect(),
        )
    }

    /// One seat row: its label, the files `.rigger/seat/` holds in filename order, the state
    /// `resolve_layers_over(SEAT_BUILTIN, ..)` leaves the `seat` entry in, the names of the files
    /// it appends in order, and the `(name, body)` sections `sections` prints over that.
    type SeatRow = (
        String,
        Vec<Instruction>,
        LayerState<'static>,
        Vec<&'static str>,
        Vec<(&'static str, &'static str)>,
    );

    /// The seat rows: no file; a `seat.md` with a body; a blank `seat.md`, the empty body then
    /// each of [`NON_EMPTY_BLANK_BODIES`]; a `communication.md`, which the seat's list does not
    /// hold; a near name `Seat.md`; and two other files in filename order.
    fn seat_rows() -> Vec<SeatRow> {
        let seat = SEAT_BUILTIN[0].1;
        let replacing = "Keep every lane moving.\n";
        let mut rows: Vec<SeatRow> = vec![
            (
                "no file".into(),
                Vec::new(),
                LayerState::BuiltIn(seat),
                Vec::new(),
                vec![("seat", seat)],
            ),
            (
                "seat.md with a body".into(),
                vec![op("seat", replacing)],
                LayerState::Replaced(replacing),
                Vec::new(),
                vec![("seat", replacing)],
            ),
        ];
        rows.extend(
            std::iter::once("")
                .chain(NON_EMPTY_BLANK_BODIES)
                .map(|blank| -> SeatRow {
                    (
                        format!("seat.md with the blank body {blank:?}"),
                        vec![op("seat", blank)],
                        LayerState::SwitchedOff,
                        Vec::new(),
                        Vec::new(),
                    )
                }),
        );
        rows.extend([
            (
                "communication.md".into(),
                vec![op("communication", "Post in the channel.")],
                LayerState::BuiltIn(seat),
                vec!["communication"],
                vec![("seat", seat), ("communication", "Post in the channel.")],
            ),
            (
                "Seat.md".into(),
                vec![op("Seat", "Case rule.")],
                LayerState::BuiltIn(seat),
                vec!["Seat"],
                vec![("seat", seat), ("Seat", "Case rule.")],
            ),
            (
                "10-a.md and 20-b.md".into(),
                vec![op("10-a", "A rule."), op("20-b", "B rule.")],
                LayerState::BuiltIn(seat),
                vec!["10-a", "20-b"],
                vec![("seat", seat), ("10-a", "A rule."), ("20-b", "B rule.")],
            ),
        ]);
        rows
    }

    /// Spec 144: the resolver takes its built-in list, so over [`SEAT_BUILTIN`] a `seat.md`
    /// replaces or switches off the `seat` entry by the instruction layer's rule, and every other
    /// file - one named as an instruction built-in, or a near name - is appended in order.
    #[test]
    fn resolve_layers_over_the_seat_list_shadows_seat_alone_and_appends_every_other_file() {
        for (label, files, seat, appended, _) in seat_rows() {
            assert_eq!(
                resolved(&resolve_layers_over(SEAT_BUILTIN, &files)),
                (vec![("seat", seat)], appended),
                "{label}: the seat entry's state and the appended files, in order"
            );
        }
    }

    /// Spec 144: `resolve_layers` is the resolver over [`BUILTIN`], so both resolve an operator
    /// layer to the same built-in states and the same appended files; and `sections` prints the
    /// seat entry in force, then each appended file, and nothing for a switched-off `seat`.
    #[test]
    fn resolve_layers_is_the_resolver_over_builtin_and_sections_prints_each_section_in_force() {
        let principles = builtin_body("engineering-principles");
        for (label, layer, builtins, appended) in [
            (
                "house_and_team_operator_layer",
                house_and_team_operator_layer(),
                vec![
                    ("engineering-principles", LayerState::BuiltIn(principles)),
                    (
                        "working-discipline",
                        LayerState::BuiltIn(working_discipline()),
                    ),
                    (
                        "communication",
                        LayerState::BuiltIn(builtin_body("communication")),
                    ),
                ],
                vec!["10-house", "20-team"],
            ),
            (
                "shadowing_operator_layer",
                shadowing_operator_layer(),
                vec![
                    ("engineering-principles", LayerState::BuiltIn(principles)),
                    ("working-discipline", LayerState::SwitchedOff),
                    (
                        "communication",
                        LayerState::Replaced(REPLACING_COMMUNICATION_BODY),
                    ),
                ],
                vec!["30-style"],
            ),
        ] {
            let expected = (builtins, appended);
            assert_eq!(
                resolved(&resolve_layers(&layer)),
                expected,
                "resolve_layers over {label}"
            );
            assert_eq!(
                resolved(&resolve_layers_over(BUILTIN, &layer)),
                expected,
                "resolve_layers_over(BUILTIN, ..) over {label}"
            );
        }
        for (label, files, _, _, printed) in seat_rows() {
            assert_eq!(
                sections(&resolve_layers_over(SEAT_BUILTIN, &files)),
                expected_sections(&printed),
                "{label}: the sections in force, in order"
            );
        }
    }
}
