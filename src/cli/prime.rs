//! `rigger prime`, what the SessionStart hook runs: outside a run, first the count of the
//! obligations (spec 138) and of the questions about a spec (spec 201) open on the project's log,
//! [`PRIME_OBLIGATIONS`] or [`NOTHING_OWED`];
//! then, after the domain's `INSTRUCTIONS_HEADING`, the instruction layers in force; outside a run
//! next the seat, the operator session's own layer `.rigger/seat/` resolves over the built-in
//! seat (spec 144), as its in-force line and sections; then the project's recent decisions,
//! rendered from `rigger::prompt_surface`'s other `PRIME_*` texts (spec 121, criterion 16).
//! Inside a run it prints no count line and neither reads nor prints the seat.

use super::{
    conductor, config_store, instructions, over_the_run_store_at, project_instruction_layer,
    spec_lint_next_step, store_if_any, PeerDecision, Res, RIGGER_DIR,
};
use rigger::config::SEAT_DIR;
use rigger::prompt_surface::{
    NOTHING_OWED, PRIME_DECISIONS_HEADER, PRIME_IN_FORCE, PRIME_NONE_YET, PRIME_NO_STORE,
    PRIME_OBLIGATIONS, PRIME_OBLIGATIONS_OVERDUE, PRIME_OPERATOR_FILES, PRIME_QUESTIONS,
    PRIME_SEAT_IN_FORCE, PRIME_SEAT_UNREADABLE,
};
use rigger_domain::obligations;
use rigger_domain::prompt_surface::{fill, INSTRUCTIONS_HEADING};

/// The count line `rigger prime` prints first outside a run: [`NOTHING_OWED`] when `open` and
/// `questions` are 0, else [`PRIME_OBLIGATIONS`] over `open`, whose `{overdue}` is
/// [`PRIME_OBLIGATIONS_OVERDUE`] over `overdue` when an age bound is declared (`Some`), and nothing
/// when none is (`None`), and whose `{questions}` is [`PRIME_QUESTIONS`] over `questions` when one
/// is open.
fn owed_line(open: usize, overdue: Option<usize>, questions: usize) -> String {
    if open == 0 && questions == 0 {
        return NOTHING_OWED.to_string();
    }
    let overdue = overdue.map_or_else(String::new, |k| {
        fill(PRIME_OBLIGATIONS_OVERDUE, &[("k", &k.to_string())])
    });
    let questions = match questions {
        0 => String::new(),
        q => fill(PRIME_QUESTIONS, &[("q", &q.to_string())]),
    };
    fill(
        PRIME_OBLIGATIONS,
        &[
            ("n", &open.to_string()),
            ("overdue", &overdue),
            ("questions", &questions),
        ],
    )
}

/// The line `rigger prime` prints after its count line, its first inside a run: the instruction
/// layers in force for this project, read from `instructions::resolve_layers` over its `operator`
/// files ([`in_force_listing`]), so a session starts knowing which law its agents are held to.
fn instructions_in_force_line(operator: &[instructions::Instruction]) -> String {
    let (builtin, operator_files) = in_force_listing(&instructions::resolve_layers(operator));
    in_force_line(&builtin, operator_files)
}

/// The `{builtin}` listing and the operator file count of an in-force line over `layers`, shared
/// by the instructions' line and the seat's: the built-ins in force in their built-in order, a
/// replaced one as `<name> (replaced)` and a switched-off one not at all (`none` when no built-in
/// is in force), and the count of the operator files that shadow no built-in.
fn in_force_listing(layers: &instructions::Layers) -> (String, usize) {
    let in_force = layers
        .builtins
        .iter()
        .filter_map(|layer| {
            layer
                .state
                .in_force()
                .map(|_| match layer.state.shadow_verb() {
                    Some(verb) => format!("{} ({verb})", layer.name),
                    None => layer.name.to_string(),
                })
        })
        .collect::<Vec<_>>();
    let builtin = if in_force.is_empty() {
        "none".to_string()
    } else {
        in_force.join(", ")
    };
    (builtin, layers.operator.len())
}

/// `template`, an in-force line, filled with `builtin`, the built-ins in force, and in its
/// `{extra}` [`PRIME_OPERATOR_FILES`] over `operator_files` only when an operator file is in force.
fn in_force(template: &str, builtin: &str, operator_files: usize) -> String {
    let extra = match operator_files {
        0 => String::new(),
        operator => fill(PRIME_OPERATOR_FILES, &[("operator", &operator.to_string())]),
    };
    fill(template, &[("builtin", builtin), ("extra", &extra)])
}

/// The instructions-in-force line over `builtin`, the built-ins in force, and the count of
/// `operator_files`: the domain's [`INSTRUCTIONS_HEADING`], then [`PRIME_IN_FORCE`] ([`in_force`]).
fn in_force_line(builtin: &str, operator_files: usize) -> String {
    format!(
        "{INSTRUCTIONS_HEADING}{}",
        in_force(PRIME_IN_FORCE, builtin, operator_files)
    )
}

/// The seat block `rigger prime` prints outside a run after its in-force line, ending in a newline
/// (spec 144), over the seat files `loaded` from `.rigger/seat/`: [`PRIME_SEAT_IN_FORCE`] over
/// the layers `instructions::resolve_layers_over` resolves from them over the built-in seat
/// ([`in_force_listing`]), then those layers' sections (`instructions::sections`); or, when the
/// seat directory or a seat file could not be read, [`PRIME_SEAT_UNREADABLE`] over the read's
/// error alone.
fn seat_block<E: std::fmt::Display>(loaded: Result<Vec<instructions::Instruction>, E>) -> String {
    match loaded {
        Ok(files) => {
            let layers = instructions::resolve_layers_over(instructions::SEAT_BUILTIN, &files);
            let (builtin, operator_files) = in_force_listing(&layers);
            format!(
                "{}\n{}",
                in_force(PRIME_SEAT_IN_FORCE, &builtin, operator_files),
                instructions::sections(&layers)
            )
        }
        Err(error) => format!(
            "{}\n",
            fill(PRIME_SEAT_UNREADABLE, &[("error", &error.to_string())])
        ),
    }
}

/// The decisions lines `rigger prime` prints after its in-force line, each ending in a newline:
/// [`PRIME_NO_STORE`]
/// for a project with no store (`None`), else [`PRIME_DECISIONS_HEADER`], then a `- <id>:
/// <summary>` line per `shown` decision, or [`PRIME_NONE_YET`] when none shows.
fn decisions_block(shown: Option<&[PeerDecision]>) -> String {
    let Some(shown) = shown else {
        return format!("{PRIME_NO_STORE}\n");
    };
    let lines: String = shown
        .iter()
        .map(|d| format!("- {}: {}\n", d.id, d.summary))
        .collect();
    let none_yet = if shown.is_empty() {
        format!("{PRIME_NONE_YET}\n")
    } else {
        String::new()
    };
    format!("{PRIME_DECISIONS_HEADER}\n{lines}{none_yet}")
}

/// `rigger prime [<spec>]` - print recent decisions (what the SessionStart hook runs), and,
/// when a spec path is given, the DISCOVERABILITY next step naming the spec lint (spec 66,
/// criterion 5) so an operator or agent about to drive `rigger run <spec>` finds `rigger
/// validate <spec>` instead of stumbling onto it by accident. `args.first()` is the spec
/// path; the bare `rigger prime` the installed hook actually runs carries none, and stays
/// exactly as it was - no lint mention. The decisions shown are the ten newest that are no
/// obligation of the operator's, no question, no answer to one, no claim on one and no piece's account
/// ([`rigger_domain::telling::is_listed`]), and no message between orchestrators ([`rigger::messages`]), which a session is given by its hook,
/// newest first.
///
/// It reads the store before it prints (spec 138). Over a store it cannot resolve, open or read,
/// it prints the in-force line alone and returns the error. Outside a run
/// ([`super::relaunch::inside_a_run`]) it then reads the seat from `.rigger/seat/` under the
/// project whose instruction layer it reports and builds the [`seat_block`] before it prints;
/// a seat directory or a seat file it cannot read prints its error line and prime goes on. Its
/// first line there is [`owed_line`]: the obligations [`obligations::open`] folds over the same
/// typed read of every decision, each judged overdue by [`obligations::overdue`] against the
/// bound [`super::workflow_defaults`] reads, a workflow it cannot read counting as no bound, and
/// the questions [`rigger_domain::questions::open`] folds over that read, none judged overdue; with
/// no store it is [`owed_line`] over none open, [`NOTHING_OWED`]. The seat block follows the
/// in-force line.
pub(crate) fn cmd_prime(args: &[String]) -> Res {
    let spec_path = args.first();
    // A session started in a subdirectory or a unit worktree of a git repository reads the
    // instruction layer of the project at or above its place in the main checkout, never a
    // worktree's own, and outside git the layer at the cwd, with or without a store and inside a
    // gate's store fence alike ([`project_instruction_layer`]); its store and identity come from
    // the one store-location authority every courier resolves through.
    let (root, layer) = project_instruction_layer()?;
    let in_force = instructions_in_force_line(&layer);
    let read = store_if_any().and_then(|store| {
        let Some((loc, selection)) = store else {
            return Ok(None);
        };
        // Every run's decisions BY TYPE on this project's run stream (spec 101): a session
        // start reads the decisions it prints and nothing else - no derived event, no other
        // project's.
        let decisions = over_the_run_store_at(&loc, &selection, |store| {
            Ok(rigger::run::read_decisions(store, conductor::STREAM)?)
        })?;
        Ok(Some((loc, decisions)))
    });
    let read = match read {
        Ok(read) => read,
        Err(error) => {
            println!("{in_force}");
            return Err(error);
        }
    };
    let outside_a_run = !super::relaunch::inside_a_run();
    let seat = outside_a_run.then(|| {
        seat_block(config_store::load_layer_dir(
            &root.join(RIGGER_DIR).join(SEAT_DIR),
        ))
    });
    if outside_a_run {
        let (open, overdue, questions) = read.as_ref().map_or((0, None, 0), |(loc, decisions)| {
            let bound = obligations::bound(&super::workflow_defaults(loc).0);
            let open = obligations::open(decisions, std::time::SystemTime::now());
            let overdue = bound.map(|_| {
                open.iter()
                    .filter(|o| obligations::overdue(o.age, bound))
                    .count()
            });
            let questions = rigger_domain::questions::open(decisions).len();
            (open.len(), overdue, questions)
        });
        println!("{}", owed_line(open, overdue, questions));
    }
    println!("{in_force}");
    if let Some(seat) = &seat {
        print!("{seat}");
    }
    let shown = read.map(|(_, decisions)| {
        decisions
            .iter()
            .rev()
            .filter(|e| {
                rigger_domain::telling::is_listed(e) && rigger::messages::message(e).is_none()
            })
            .filter_map(|e| serde_json::from_slice::<PeerDecision>(&e.data).ok())
            .take(10)
            .collect::<Vec<_>>()
    });
    print!("{}", decisions_block(shown.as_deref()));
    if let Some(spec) = spec_path {
        println!("{}", spec_lint_next_step(spec));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt_surface_fixtures::{assert_renders, GroupPicks};
    use crate::test_support::{op, BUILT_IN_SEAT_BLOCK};

    /// `rigger prime`'s hook form (no spec argument) is its groups concatenated in registry order
    /// on each branch: inside a run, no count line and no seat block over no store, a store with
    /// no decision, and a store with two, each beside an operator file count of none or some;
    /// outside one, the count line first over nothing open, two open with no age bound declared,
    /// one open within a declared bound, three open with one past it, two questions open and no
    /// obligation, and one of each with the obligation past the bound, each with the built-in seat
    /// block after the in-force line, then a seat replaced beside one more seat file, and a
    /// seat that cannot be read. The render composes the seams `cmd_prime` prints, `owed_line`
    /// when outside a run, then `in_force_line`, then `seat_block` when outside a run, then
    /// `decisions_block`, with no store or seat read; the binary's whole stdout is pinned through
    /// the periphery. The built-ins in force, the seat files, the seat's error and the decisions
    /// are `{slot}` values; the counts, numbers, take fixed ones. The heading is the domain's
    /// `instructions::compose` group, the built-in seat block is the shared fixture's, and the
    /// line breaks, the section skeleton and the decision line's skeleton are the test's.
    #[test]
    fn the_prime_output_is_its_groups_on_each_branch() {
        let picks = GroupPicks::new(rigger::prompt_surface::prompt_groups());
        let pick = |names: &[&str]| picks.rendered("prime::cmd_prime", names);
        let heading = GroupPicks::new(rigger_domain::prompt_surface::prompt_groups())
            .rendered("instructions::compose", &["INSTRUCTIONS_HEADING"]);
        let in_force = |extra: &str| {
            format!(
                "{heading}{}",
                fill(&pick(&["PRIME_IN_FORCE"]), &[("extra", extra)])
            )
        };
        let operator_files = |n: &str| fill(&pick(&["PRIME_OPERATOR_FILES"]), &[("operator", n)]);
        let decision = |id: &str, summary: &str| PeerDecision {
            id: id.to_string(),
            summary: summary.to_string(),
            governs: Vec::new(),
        };
        let two = [
            decision("{id1}", "{summary1}"),
            decision("{id2}", "{summary2}"),
        ];
        type Seat<'a> = Option<Result<Vec<instructions::Instruction>, &'a str>>;
        type Row<'a> = (
            &'a str,
            Option<(usize, Option<usize>, usize)>,
            Seat<'a>,
            usize,
            Option<&'a [PeerDecision]>,
            String,
        );
        let owed = |n: &str, overdue: &str, questions: &str| {
            fill(
                &pick(&["PRIME_OBLIGATIONS"]),
                &[("n", n), ("overdue", overdue), ("questions", questions)],
            )
        };
        let obligations = |n: &str, overdue: &str| owed(n, overdue, "");
        let questions = |q: &str| fill(&pick(&["PRIME_QUESTIONS"]), &[("q", q)]);
        let built_in_seat = || Some(Ok(Vec::new()));
        let rows: [Row; 11] = [
            (
                "inside a run, no store, no operator file",
                None,
                None,
                0,
                None,
                format!("{}\n{}\n", in_force(""), pick(&["PRIME_NO_STORE"])),
            ),
            (
                "inside a run, a store with no decision, three operator files",
                None,
                None,
                3,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n",
                    in_force(&operator_files("3")),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "inside a run, a store with two decisions, one operator file",
                None,
                None,
                1,
                Some(&two),
                format!(
                    "{}\n{}\n- {{id1}}: {{summary1}}\n- {{id2}}: {{summary2}}\n",
                    in_force(&operator_files("1")),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                ),
            ),
            (
                "outside a run, nothing open under a declared bound",
                Some((0, Some(0), 0)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    pick(&["NOTHING_OWED"]),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, two open and no bound declared",
                Some((2, None, 0)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    obligations("2", ""),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, one open, none past the declared bound",
                Some((1, Some(0), 0)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    obligations(
                        "1",
                        &fill(&pick(&["PRIME_OBLIGATIONS_OVERDUE"]), &[("k", "0")])
                    ),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, three open, one past the declared bound",
                Some((3, Some(1), 0)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    obligations(
                        "3",
                        &fill(&pick(&["PRIME_OBLIGATIONS_OVERDUE"]), &[("k", "1")])
                    ),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, no obligation and two questions open, no bound declared",
                Some((0, None, 2)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    owed("0", "", &questions("2")),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, one obligation past the declared bound beside one question",
                Some((1, Some(1), 1)),
                built_in_seat(),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{BUILT_IN_SEAT_BLOCK}{}\n{}\n",
                    owed(
                        "1",
                        &fill(&pick(&["PRIME_OBLIGATIONS_OVERDUE"]), &[("k", "1")]),
                        &questions("1")
                    ),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, the seat replaced beside one more seat file",
                Some((0, None, 0)),
                Some(Ok(vec![op("seat", "{seat}"), op("{name}", "{body}")])),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n\n## seat\n{{seat}}\n\n## {{name}}\n{{body}}\n{}\n{}\n",
                    pick(&["NOTHING_OWED"]),
                    in_force(""),
                    fill(
                        &pick(&["PRIME_SEAT_IN_FORCE"]),
                        &[
                            ("builtin", "seat (replaced)"),
                            ("extra", &operator_files("1"))
                        ]
                    ),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, a seat that cannot be read",
                Some((0, None, 0)),
                Some(Err("{error}")),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n{}\n{}\n",
                    pick(&["NOTHING_OWED"]),
                    in_force(""),
                    pick(&["PRIME_SEAT_UNREADABLE"]),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
        ];
        for (case, owed, seat, operator, shown, expected) in rows {
            let count = owed.map_or_else(String::new, |(open, overdue, questions)| {
                format!("{}\n", owed_line(open, overdue, questions))
            });
            let render = format!(
                "{count}{}\n{}{}",
                in_force_line("{builtin}", operator),
                seat.map_or_else(String::new, seat_block),
                decisions_block(shown)
            );
            assert_renders(case, &render, &expected);
        }
    }

    /// `rigger prime`'s in-force line lists the built-ins in force over the named-entry fixture, a
    /// replaced one marked and a switched-off one left out, and counts only the operator files
    /// that shadow no built-in: one, then none once the unshadowed file is dropped.
    #[test]
    fn the_in_force_line_names_each_built_in_s_state_and_counts_only_unshadowed_files() {
        use crate::test_support::{shadowing_operator_layer, SHADOWING_LAYER_IN_FORCE_LINE};
        assert_eq!(
            instructions_in_force_line(&shadowing_operator_layer()),
            SHADOWING_LAYER_IN_FORCE_LINE,
            "the replaced built-in is marked, the switched-off one omitted, one file counted"
        );
        assert_eq!(
            instructions_in_force_line(&shadowing_operator_layer()[1..]),
            "# Rigger instructions in force: engineering-principles, communication (replaced) - \
             see rigger instructions",
            "a file that shadows a built-in is never counted as an operator file"
        );
    }

    /// With every built-in switched off, `rigger prime`'s in-force line says none is in force.
    #[test]
    fn the_in_force_line_says_none_when_every_built_in_is_switched_off() {
        let off = |name| op(name, Default::default());
        assert_eq!(
            instructions_in_force_line(&[
                off("communication"),
                off("engineering-principles"),
                off("working-discipline"),
            ]),
            "# Rigger instructions in force: none - see rigger instructions",
            "no built-in is in force and no operator file remains"
        );
    }
}
