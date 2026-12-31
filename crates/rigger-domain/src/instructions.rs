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
/// system prompt: the conductor, the canary runner and a spec's meeting all thread its output,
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
        builtin_body, builtin_section, expected_sections, house_and_team_operator_layer, op,
        rendered_every_file_shadowing_layer, rendered_shadowing_layer, shadowing_operator_layer,
        COMMUNICATION_NEAR_NAME, NON_EMPTY_BLANK_BODIES, REPLACING_COMMUNICATION_BODY,
        SHADOWING_LAYER_ADVISORIES,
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
    /// operator file between those files in place, under the bare heading.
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
                        LayerState::BuiltIn(builtin_body("working-discipline")),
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
