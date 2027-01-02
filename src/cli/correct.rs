//! `rigger correct`: the owner says what a part of the project is for, or accepts the account beside what he
//! said (spec 249). What the decision holds is the domain's ([`parts::owner_says`]); this reads what the part
//! is, in the graph and the working tree, and where the main line is, and records the decision as `rigger emit`
//! does.

use serde_json::json;

use super::{
    cmd_graph_show, conductor, contextgraph, emitted, fold_clause, mcpserver,
    over_the_run_store_at, owning_graph_to_read, recorded_run_base, relaunch, require_store_dir,
    resolve_run_base, stderr_line, EventStore, IfMoved, ReadGraph, Res, Site, StoreLocation,
};
use rigger::contextgraph::{ContextGraph, TYPE_DECISION_MADE};
use rigger::operator_lines;
use rigger_domain::code_view::{Tests, ViewFilter};
use rigger_domain::run::part_accounts::{
    called_now,
    parts::{self, Act, Asked, Parts},
};

const USAGE: &str = "usage: rigger correct <part> \"<words>\", or rigger correct <part> --accept";

/// `rigger correct <part> "<words>"` records that `<part>`, which is what `rigger graph --show` takes, is for
/// what the words say, and `rigger correct <part> --accept` that the account beside the correction that stands
/// is accepted. Either prints what `--show` then says of the part, and on stderr where the record went. Refused
/// inside a run ([`relaunch::inside_a_run`]), for a part `--show` says of nothing what it is for, for an
/// acceptance where no correction stands, and for words the emit guard refuses; none of these records anything.
pub(crate) fn cmd_correct(args: &[String]) -> Res {
    let (part, words) = match args {
        [part, flag] if flag == "--accept" => (part, None),
        [part, words] if !words.starts_with("--") => (part, Some(&**words)),
        _ => return Err(format!("correct: {USAGE}").into()),
    };
    if relaunch::inside_a_run() {
        let why = "the owner alone corrects what a part is for and accepts the account beside it";
        return Err(
            format!("correct: a session of a run does neither: {why}, at a terminal").into(),
        );
    }
    let (loc, selection) = require_store_dir(IfMoved::Refuse)?;
    let site = Site::here();
    let records = owning_graph_to_read(&site)?;
    let read = ReadGraph::new(&records, &site)?;
    over_the_run_store_at(&loc, &selection, |store| {
        let data = contextgraph::answered(&read, ViewFilter::default(), |graph| {
            decision(&loc, store, graph, &site, part, words)
        })?;
        let args = json!({"type": TYPE_DECISION_MADE, "data": data});
        let emitted = emitted(store, &loc, &selection, &site, &args)?;
        let folded = fold_clause(&emitted.fold);
        stderr_line(&operator_lines::emitted_line(
            TYPE_DECISION_MADE,
            emitted.position,
            &folded,
        ));
        Ok(())
    })?;
    cmd_graph_show(part, Tests::default())
}

/// What the decision holds by which the owner says that `part` is for `words`, or, where there are none, accepts
/// the account beside his correction of it, recorded with the main line a run started here would record. A file
/// that line renamed away from `part` is corrected by the name it has there now ([`called_now`]).
fn decision(
    loc: &StoreLocation,
    store: &dyn EventStore,
    graph: &dyn ContextGraph,
    site: &Site,
    part: &str,
    words: Option<&str>,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let repo = loc.repo_root();
    let line = rigger::worktree::InRepo(&repo);
    let parts = graph.code_view().map(Parts::of);
    let parts = parts.as_ref();
    let (tree, located) = (site.tree().ok(), graph.locate(part)?);
    let told = |asked: &Asked| parts::show(store, conductor::STREAM, &line, parts, asked);
    let none = || format!("correct: {part:?} is no file, group, concept or system to say that of");
    mcpserver::what_for(parts, tree.as_deref(), part, &located, told)?.ok_or_else(none)?;

    let (base, chosen) = resolve_run_base(None, std::env::var("RIGGER_BASE").ok().as_deref());
    let base = recorded_run_base(&repo, &base, chosen);
    // Where git cannot tell, the correction is of the part as recorded.
    let commit = rigger::worktree::ref_commit(&repo, &base).ok().flatten();
    let act = words.map_or(Act::Accepts, |words| Act::Corrects {
        words,
        base: &base,
        commit: commit.as_deref(),
    });
    let asked = Asked::of(parts, part);
    let corrects_a_file = words.is_some() && asked.is_none();
    let now = corrects_a_file
        .then(|| called_now(&line, &base, part))
        .flatten();
    // Where this tree holds files at both, the one at `part` is another's that has not landed.
    let holds = |path: &str| tree.as_ref().is_some_and(|tree| tree.join(path).is_file());
    let now = now.filter(|now| !(holds(part) && holds(now)));
    let asked = asked.unwrap_or(Asked::File(now.as_deref().unwrap_or(part)));
    let id = format!("correction-{}", store.new_id());
    let says = parts::owner_says(store, conductor::STREAM, &line, parts, &asked, act, &id)?;
    says.ok_or_else(|| match act {
        Act::Accepts => format!("correct: no correction of {part:?} stands").into(),
        Act::Corrects { .. } => none().into(),
    })
}
