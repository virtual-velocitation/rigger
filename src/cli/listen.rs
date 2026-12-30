//! `rigger listen` (spec 223): the orchestrator of this clone chooses the labels its clone listens to
//! beside those its work gives it, and sees what it listens to and which labels are in use.

use super::say::unknown;
use super::talk::{Did, Done};
use super::*;
use rigger::labels::{Label, Listens};
use rigger::listening::Asked;
use rigger::listening_store::{self, Listing};
use runscope::stamp::{owned, CloneId};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// How `rigger listen` is given.
const LISTEN_USAGE: &str = "rigger listen [--json] | rigger listen [--json] [--stop] <label>";

/// What `args` ask, and whether for JSON, or why they ask nothing.
fn asked(args: &[String]) -> Result<(Asked, bool), String> {
    let given = args.len();
    let args: Vec<&str> = (args.iter().map(String::as_str))
        .filter(|arg| *arg != "--json")
        .collect();
    let json = args.len() < given;
    let (stops, args) = match &args[..] {
        ["--stop", rest @ ..] => (true, rest),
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
    let asked = asked.map(|asked| (asked, json));
    asked.map_err(|refused| format!("listen: {refused}: {LISTEN_USAGE}"))
}

/// `rigger listen <label>` has this clone listen to `<label>`, `rigger listen --stop <label>` ends that
/// and says what still covers it, refused for a label the clone did not choose, and `rigger listen` prints
/// what the clone listens to and every label named on the project ([`words`]). With `--json` each prints
/// the same as a program reads it.
pub(crate) fn cmd_listen(args: &[String]) -> Res {
    let (asked, json) = asked(args)?;
    act(asked, IfMoved::Say)?.print(json);
    Ok(())
}

/// Do what `asked` asks. Refused inside a run ([`relaunch::inside_a_run`]), and where the record moved for
/// a choice or its end; the listing then does `if_moved`.
pub(super) fn act(asked: Asked, if_moved: IfMoved) -> Did {
    if relaunch::inside_a_run() {
        return Err(
            "listen: a session of a run listens to nothing of its own: `rigger listen` is for an \
             orchestrator at its terminal"
                .into(),
        );
    }
    match asked {
        Asked::Show => {
            let (loc, selection) = require_store_dir(if_moved)?;
            over_the_run_store_at(&loc, &selection, |store| {
                let listing = listening_store::listing(store, &this_clone(&loc))?;
                Ok(Done {
                    words: words(&listing),
                    view: view(&listing),
                })
            })
        }
        Asked::Listen(label) => on_the_run(|loc, store| {
            let new = listening_store::listen(store, &this_clone(loc), &label)?;
            Ok(Done {
                words: match new {
                    true => format!("this clone listens to {label}"),
                    false => format!("this clone already chose to listen to {label}"),
                },
                view: json!({"chosen": label, "new": new}),
            })
        }),
        Asked::Stop(label) => on_the_run(|loc, store| {
            let (had, listens) = listening_store::stop(store, &this_clone(loc), &label)?;
            let by = covering(&listens, &label);
            let covered = covered(&by);
            if !had {
                let why = format!("this clone has not chosen to listen to {label}; {covered}");
                return Err(format!("listen: {why}").into());
            }
            Ok(Done {
                words: format!("ended this clone's choice to listen to {label}; {covered}"),
                view: json!({"ended": label, "covered_by": by}),
            })
        }),
    }
}

/// The clone whose store is at `loc`.
fn this_clone(loc: &StoreLocation) -> CloneId {
    owned(clone_stamp(loc).clone_id())
}

/// The listenings of `listens` that cover `label`, each said to be the clone's choice or its work's.
fn covering<'a>(listens: &'a Listens, label: &'a Label) -> BTreeMap<&'a Label, &'static str> {
    let whose = |listening| match listens.chosen.contains(listening) {
        true => "chosen",
        false => "given by its work",
    };
    let by = listens.covering(label);
    by.map(|listening| (listening, whose(listening))).collect()
}

/// `by`, what covers a label ([`covering`]), in words.
fn covered(by: &BTreeMap<&Label, &str>) -> String {
    let by = by.iter().map(|(label, whose)| format!("{label} ({whose})"));
    let by: Vec<String> = by.collect();
    match by.is_empty() {
        true => "none of its listenings covers it".to_string(),
        false => format!("covered by {}", by.join(", ")),
    }
}

/// `listing` as a program reads it: what [`words`] says, and whether the files of the run live in the
/// clone are known, null with none live ([`Listens::files_known`]).
fn view(listing: &Listing) -> Value {
    json!({
        "chosen": listing.listens.chosen,
        "given": listing.listens.given,
        "files_known": listing.listens.files_known(),
        "labels": listing.labels,
    })
}

/// What `rigger listen` prints of `listing`: what the clone chose, what its work gives it, and each label
/// named on the project with who chose it. A run live in the clone none of whose files is known says so.
fn words(listing: &Listing) -> String {
    let Listens { chosen, given } = &listing.listens;
    let unknown = listing.listens.files_known() == Some(false);
    let unknown = unknown.then(|| "its run's files: none known".to_string());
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
            given.iter().map(Label::to_string).chain(unknown),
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
