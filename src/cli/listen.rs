//! `rigger listen` (spec 223): the orchestrator of this clone chooses the labels its clone listens to
//! beside those its work gives it, and sees what it listens to and which labels are in use.

use super::say::unknown;
use super::*;
use rigger::labels::{Kind, Label, Listens};
use rigger::listening_store::{self, Listing};
use runscope::stamp::{owned, CloneId};
use std::collections::BTreeSet;

/// How `rigger listen` is given.
const LISTEN_USAGE: &str = "rigger listen | rigger listen [--stop] <label>";

/// What `rigger listen` is asked to do.
enum Asked {
    Show,
    Listen(Label),
    Stop(Label),
}

/// What `args` ask, or why they ask nothing.
fn asked(args: &[String]) -> Result<Asked, String> {
    let (stops, args) = match args {
        [stop, rest @ ..] if stop == "--stop" => (true, rest),
        args => (false, args),
    };
    let asked = match args {
        [] if stops => Err("--stop expects a label".to_string()),
        [] => Ok(Asked::Show),
        [flag, ..] if flag.starts_with("--") => Err(unknown(flag)),
        [label] if stops => label.parse().map(Asked::Stop),
        [label] => label.parse().map(Asked::Listen),
        args => Err(format!("expected one label, got {} arguments", args.len())),
    };
    asked.map_err(|refused| format!("listen: {refused}: {LISTEN_USAGE}"))
}

/// `rigger listen <label>` has this clone listen to `<label>`, `rigger listen --stop <label>` ends that
/// and says what still covers it, refused for a label the clone did not choose, and `rigger listen` prints
/// what the clone listens to and every label named on the project ([`words`]). Refused inside a run
/// ([`relaunch::inside_a_run`]).
pub(crate) fn cmd_listen(args: &[String]) -> Res {
    let asked = asked(args)?;
    if relaunch::inside_a_run() {
        return Err(
            "listen: a session of a run listens to nothing of its own: `rigger listen` is for an \
             orchestrator at its terminal"
                .into(),
        );
    }
    match asked {
        Asked::Show => over_the_run_store(|loc, _, store| {
            let listing = listening_store::listing(store, &this_clone(loc))?;
            println!("{}", words(&listing));
            Ok(())
        }),
        Asked::Listen(label) => on_the_run(|loc, store| {
            match listening_store::listen(store, &this_clone(loc), &label)? {
                true => println!("this clone listens to {label}"),
                false => println!("this clone already chose to listen to {label}"),
            }
            Ok(())
        }),
        Asked::Stop(label) => on_the_run(|loc, store| {
            let (had, listens) = listening_store::stop(store, &this_clone(loc), &label)?;
            let covered = covered(&listens, &label);
            if !had {
                let why = format!("this clone has not chosen to listen to {label}; {covered}");
                return Err(format!("listen: {why}").into());
            }
            println!("ended this clone's choice to listen to {label}; {covered}");
            Ok(())
        }),
    }
}

/// The clone whose store is at `loc`.
fn this_clone(loc: &StoreLocation) -> CloneId {
    owned(clone_stamp(loc).clone_id())
}

/// Which of the listenings `listens` cover `label`, each said to be the clone's choice or its work's.
fn covered(listens: &Listens, label: &Label) -> String {
    let said = |listening: &Label| match listens.chosen.contains(listening) {
        true => format!("{listening} (chosen)"),
        false => format!("{listening} (given by its work)"),
    };
    let covering: Vec<String> = listens.covering(label).map(said).collect();
    match covering.is_empty() {
        true => "none of its listenings covers it".to_string(),
        false => format!("covered by {}", covering.join(", ")),
    }
}

/// What `rigger listen` prints of `listing`: what the clone chose, what its work gives it, and each label
/// named on the project with who chose it. A run live in the clone with no files on record says so.
fn words(listing: &Listing) -> String {
    let Listens { chosen, given } = &listing.listens;
    let has = |kind| given.iter().any(|label| label.kind() == kind);
    let unread = has(Kind::Run) && !has(Kind::File);
    let unread = unread.then(|| "its run's files: not known yet".to_string());
    let who = |names: &BTreeSet<String>| match names.is_empty() {
        true => "no orchestrator".to_string(),
        false => names.iter().cloned().collect::<Vec<_>>().join(", "),
    };
    let named = listing.labels.iter();
    [
        list(
            "this clone chose to listen to",
            "nothing",
            chosen.iter().map(Label::to_string),
        ),
        list(
            "its work has it listen to",
            "nothing",
            given.iter().map(Label::to_string).chain(unread),
        ),
        list(
            "labels named so far, each with the orchestrators that chose it",
            "none",
            named.map(|(label, names)| format!("{label} | {}", who(names))),
        ),
    ]
    .join("\n")
}

/// `heading`, then each of `rows` on a line of its own, or `none` where there is none.
fn list(heading: &str, none: &str, rows: impl Iterator<Item = String>) -> String {
    let rows: String = rows.map(|row| format!("\n- {row}")).collect();
    match rows.is_empty() {
        true => format!("{heading}: {none}"),
        false => format!("{heading}:{rows}"),
    }
}
