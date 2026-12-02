//! `rigger prime`, what the SessionStart hook runs: outside a run, first the count of the
//! obligations open on the project's log, or `nothing owed` (spec 138); then the instruction layers
//! in force, then the project's recent decisions, rendered from `rigger::prompt_surface`'s
//! `PRIME_*` texts and [`NOTHING_OWED`] after the domain's `INSTRUCTIONS_HEADING` (spec 121,
//! criterion 16). Inside a run it prints no count line.

use super::*;
use rigger::prompt_surface::{
    NOTHING_OWED, PRIME_DECISIONS_HEADER, PRIME_IN_FORCE, PRIME_NONE_YET, PRIME_NO_STORE,
    PRIME_OBLIGATIONS, PRIME_OBLIGATIONS_OVERDUE, PRIME_OPERATOR_FILES,
};
use rigger_domain::obligations;
use rigger_domain::prompt_surface::{fill, INSTRUCTIONS_HEADING};

/// The count line `rigger prime` prints first outside a run: [`NOTHING_OWED`] when `open` is 0,
/// else [`PRIME_OBLIGATIONS`] over `open`, whose `{overdue}` is [`PRIME_OBLIGATIONS_OVERDUE`] over
/// `overdue` when an age bound is declared (`Some`), and nothing when none is (`None`).
fn owed_line(open: usize, overdue: Option<usize>) -> String {
    if open == 0 {
        return NOTHING_OWED.to_string();
    }
    let overdue = overdue.map_or_else(String::new, |k| {
        fill(PRIME_OBLIGATIONS_OVERDUE, &[("k", &k.to_string())])
    });
    fill(
        PRIME_OBLIGATIONS,
        &[("n", &open.to_string()), ("overdue", &overdue)],
    )
}

/// The line `rigger prime` prints after its count line, its first inside a run: the instruction
/// layers in force for this project, read from `instructions::resolve_layers` over its `operator`
/// files, so a session starts knowing
/// which law its agents are held to. It lists the built-ins in force in `BUILTIN` order, a
/// replaced one as `<name> (replaced)` and a switched-off one not at all (`none` when no built-in
/// is in force), and counts only the operator files that shadow no built-in.
fn instructions_in_force_line(operator: &[instructions::Instruction]) -> String {
    let layers = instructions::resolve_layers(operator);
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
    in_force_line(&builtin, layers.operator.len())
}

/// The instructions-in-force line over `builtin`, the built-ins in force, and the count of
/// `operator_files`: the domain's [`INSTRUCTIONS_HEADING`], then [`PRIME_IN_FORCE`], whose
/// `{extra}` is [`PRIME_OPERATOR_FILES`] only when an operator file is in force.
fn in_force_line(builtin: &str, operator_files: usize) -> String {
    let extra = match operator_files {
        0 => String::new(),
        operator => fill(PRIME_OPERATOR_FILES, &[("operator", &operator.to_string())]),
    };
    format!(
        "{INSTRUCTIONS_HEADING}{}",
        fill(PRIME_IN_FORCE, &[("builtin", builtin), ("extra", &extra)])
    )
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
/// exactly as it was - no lint mention. The decisions shown are the ten newest that are not
/// obligations (spec 138), newest first.
///
/// It reads the store before it prints (spec 138). Outside a run ([`super::relaunch::inside_a_run`])
/// its first line is [`owed_line`]: the obligations [`obligations::open`] folds over the same typed
/// read of every decision, each judged overdue by [`obligations::overdue`] against the bound
/// [`super::workflow_defaults`] reads, a workflow it cannot read counting as no bound; with no store
/// it is [`NOTHING_OWED`]. Over a store it cannot resolve, open or read, it prints the in-force
/// line alone and returns the error.
pub(crate) fn cmd_prime(args: &[String]) -> Res {
    let spec_path = args.first();
    // A session started in a subdirectory or a unit worktree of a git repository reads the
    // instruction layer of the project at or above its place in the main checkout, never a
    // worktree's own, and outside git the layer at the cwd, with or without a store and inside a
    // gate's store fence alike ([`project_instruction_layer`]); its store and identity come from
    // the one store-location authority every courier resolves through.
    let in_force = instructions_in_force_line(&project_instruction_layer()?);
    let read = store_if_any().and_then(|store| {
        let Some((loc, selection)) = store else {
            return Ok(None);
        };
        // Every run's decisions BY TYPE on this project's run stream (spec 101): a session
        // start reads the decisions it prints and nothing else - no derived event, no other
        // project's.
        let decisions = over_the_run_store_at(&loc, &selection, |store| {
            Ok(store.read_stream_typed(
                conductor::STREAM,
                0,
                rigger::eventstore::TypeSelection::Only(&[contextgraph::TYPE_DECISION_MADE]),
            )?)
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
    if !super::relaunch::inside_a_run() {
        let line = match &read {
            None => NOTHING_OWED.to_string(),
            Some((loc, decisions)) => {
                let bound = obligations::bound(&super::workflow_defaults(loc).0);
                let open = obligations::open(decisions, std::time::SystemTime::now());
                let overdue = bound.map(|_| {
                    open.iter()
                        .filter(|o| obligations::overdue(o.age, bound))
                        .count()
                });
                owed_line(open.len(), overdue)
            }
        };
        println!("{line}");
    }
    println!("{in_force}");
    let shown = read.map(|(_, decisions)| {
        decisions
            .iter()
            .rev()
            .filter(|e| !obligations::is_obligation(e))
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

    /// `rigger prime`'s hook form (no spec argument) is its groups concatenated in registry order
    /// on each branch: inside a run, no count line over no store, a store with no decision, and a
    /// store with two, each beside an operator file count of none or some; outside one, the count
    /// line first over nothing open, two open with no age bound declared, one open within a declared
    /// bound, and three open with one past it. The render composes the seams `cmd_prime` prints, `owed_line` when outside a
    /// run, then `in_force_line` then `decisions_block`, with no store read; the binary's whole
    /// stdout is pinned through the periphery. The built-ins in force and the decisions are
    /// `{slot}` values; the counts, numbers, take fixed ones. The heading is the domain's
    /// `instructions::compose` group, and the line breaks and the decision line's skeleton are
    /// the test's.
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
            live: true,
        };
        let two = [
            decision("{id1}", "{summary1}"),
            decision("{id2}", "{summary2}"),
        ];
        type Row<'a> = (
            &'a str,
            Option<(usize, Option<usize>)>,
            usize,
            Option<&'a [PeerDecision]>,
            String,
        );
        let obligations = |n: &str, overdue: &str| {
            fill(
                &pick(&["PRIME_OBLIGATIONS"]),
                &[("n", n), ("overdue", overdue)],
            )
        };
        let rows: [Row; 7] = [
            (
                "inside a run, no store, no operator file",
                None,
                0,
                None,
                format!("{}\n{}\n", in_force(""), pick(&["PRIME_NO_STORE"])),
            ),
            (
                "inside a run, a store with no decision, three operator files",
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
                Some((0, Some(0))),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n{}\n",
                    pick(&["NOTHING_OWED"]),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, two open and no bound declared",
                Some((2, None)),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n{}\n",
                    obligations("2", ""),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
            (
                "outside a run, one open, none past the declared bound",
                Some((1, Some(0))),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n{}\n",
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
                Some((3, Some(1))),
                0,
                Some(&[]),
                format!(
                    "{}\n{}\n{}\n{}\n",
                    obligations(
                        "3",
                        &fill(&pick(&["PRIME_OBLIGATIONS_OVERDUE"]), &[("k", "1")])
                    ),
                    in_force(""),
                    pick(&["PRIME_DECISIONS_HEADER"]),
                    pick(&["PRIME_NONE_YET"]),
                ),
            ),
        ];
        for (case, owed, operator, shown, expected) in rows {
            let count = owed.map_or_else(String::new, |(open, overdue)| {
                format!("{}\n", owed_line(open, overdue))
            });
            let render = format!(
                "{count}{}\n{}",
                in_force_line("{builtin}", operator),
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
        use crate::test_support::op;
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
