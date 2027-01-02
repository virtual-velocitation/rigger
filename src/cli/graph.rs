use super::{
    community, conductor, configured_grounder, contextgraph, fold_clause, if_any, json_type_name,
    mcpserver, open_graph, open_head, open_project_code_store, over_the_run_store_at,
    owning_graph_to_read, refresh_registry_entry, relaunch, require_store_dir,
    require_store_dir_in, resolve_store, session_spawn, store_to_write_in, tree_source,
    ContextGraph, EventStore, IfMoved, Located, Path, PathBuf, Position, ReadGraph, Res, Sidecar,
    Site, SiteOpens, StoreLocation, StoreSelection,
};
use rigger::code_facts::Recorded;
use rigger::operator_lines;
use rigger_domain::code_view::{tests_hidden_line, Tests, ViewFilter};
use rigger_domain::prompt_surface::{fill, PART_IN};
use rigger_domain::run::part_accounts::parts::{self, Parts};

/// The value of a `--tests` option, `raw`: `exclude`, `include` or `only` through the one parser
/// every reader shares, else the refusal that names the three.
fn tests_option(verb: &str, raw: Option<&String>) -> Result<Tests, String> {
    raw.ok_or_else(|| format!("{verb}: --tests expects exclude, include or only"))?
        .parse()
        .map_err(|e| format!("{verb}: --tests: {e}"))
}

pub(crate) fn cmd_graph(args: &[String]) -> Res {
    // `rigger graph build` is a distinct verb (populate) from the default `--around` inspector
    // read: advance the project's code store to the head, no run required.
    if args.first().map(String::as_str) == Some("build") {
        return cmd_graph_build(&args[1..]);
    }
    // `rigger graph communities` and `rigger graph concepts` report the code store's groupings.
    if args.first().map(String::as_str) == Some("communities") {
        return cmd_graph_communities(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("concepts") {
        return cmd_graph_concepts(&args[1..]);
    }
    let mut around = String::new();
    let mut show = String::new();
    let mut lookup = Vec::new();
    let mut depth: i64 = 2;
    let mut tests = Tests::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tests" => {
                i += 1;
                tests = tests_option("graph", args.get(i))?;
            }
            "--lookup" => {
                while args.get(i + 1).is_some_and(|a| !a.starts_with("--")) {
                    i += 1;
                    lookup.push(args[i].clone());
                }
            }
            "--around" => {
                i += 1;
                around = args.get(i).cloned().unwrap_or_default();
            }
            "--show" => {
                i += 1;
                show = args.get(i).cloned().unwrap_or_default();
            }
            "--depth" => {
                i += 1;
                depth = args.get(i).and_then(|d| d.parse().ok()).unwrap_or(2);
            }
            _ => {}
        }
        i += 1;
    }
    // `rigger graph --show <entity>` is the TEXT half of lookup (spec 58): the definition site and
    // body, beside `--around`'s structural neighborhood. Dispatched before the `--around` guard so
    // a `--show` query needs no `--around`.
    if !show.is_empty() {
        return cmd_graph_show(&show, tests);
    }
    if !lookup.is_empty() {
        return cmd_graph_lookup(&lookup, tests);
    }
    if around.is_empty() {
        return Err(
            "graph: --lookup <term>..., --around <id> or --show <entity> is required".into(),
        );
    }
    let site = Site::here();
    let records = owning_graph_to_read(&site)?;
    let read = ReadGraph::new(&records, &site)?;
    contextgraph::answered(&read, ViewFilter { tests }, |graph| {
        exit_once_printed(print_around(graph, &around, depth))
    })
}

/// End a one-shot read command once `printed` is out and flushed: the reader it opened is freed by
/// the process exit rather than dropped piece by piece first, which cost a read a tenth of its
/// time. A failed answer returns its error as before; a reader that closed the pipe early still
/// exits 0, as `println!`'s broken-pipe report does.
fn exit_once_printed(printed: Res) -> Res {
    printed?;
    match std::io::Write::flush(&mut std::io::stdout()) {
        Ok(()) => std::process::exit(0),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => Err(e.into()),
    }
}

/// `rigger graph --around`'s answer from `graph`: what [`contextgraph::around_answer`] answers
/// for `term` at `depth`, under the label. A walk holding a node prints the test hits it hid, then
/// the subgraph within `depth` hops of the id walked, which the header names: the one definition
/// the term locates, else the term it resolves. When the term locates several definitions it
/// answers show's candidates: the test hits [`contextgraph::show_tests_hidden`] counts, then
/// [`print_candidates`]. When its walk holds no node it answers show's not-found: the test hits
/// that count, then [`print_not_found`].
fn print_around(graph: &dyn ContextGraph, term: &str, depth: i64) -> Res {
    let answer = contextgraph::around_answer(graph, term, depth)?;
    // The label heads the answer (6.1), counting what the reads above withheld.
    println!("{}", graph.stamp_label());
    match answer {
        contextgraph::AroundAnswer::Candidates {
            candidates,
            tests_hidden,
        } => {
            print_tests_hidden(tests_hidden);
            print_candidates("around", term, &candidates);
        }
        contextgraph::AroundAnswer::NotFound { tests_hidden } => {
            print_tests_hidden(tests_hidden);
            print_not_found("around", term, graph, tests_hidden)?;
        }
        contextgraph::AroundAnswer::Walked {
            seed: around,
            unresolved,
            around: neighbourhood,
        } => {
            print_tests_hidden(neighbourhood.tests_hidden);
            println!("subgraph around {around:?} (depth {depth}):");
            print_around_subgraph(&neighbourhood.graph, &around, &unresolved);
        }
    }
    Ok(())
}

/// The line under an answer's label saying how many test hits the tests filter hid, when any
/// did.
fn print_tests_hidden(hidden: usize) {
    if let Some(line) = tests_hidden_line(hidden) {
        println!("{line}");
    }
}

/// The number of newest governing decision/finding nodes `rigger graph --around` prints in full
/// before collapsing the rest into a trailing count (spec 92, u92c6 - "a file's neighborhood is
/// code first"). Ten is a page, not a cliff: enough to read at a glance, small enough that
/// decision spam never crowds the code entities off the screen the way it did before this fix -
/// the u88c1 evidence recorded a loop agent grepping `conductor.rs` because `--around` returned
/// "only generic decision-node spam, not code structure".
const AROUND_GOVERNANCE_CAP: usize = 10;

/// Print a `rigger graph --around` subgraph CODE FIRST (spec 92, u92c6). Before this fix
/// [`cmd_graph`] printed every node and edge of the neighborhood in one
/// undifferentiated, unbounded list - a decision or finding node is indistinguishable in shape
/// from a code entity, and a file governed by dozens of rounds' worth of decisions buried its
/// own structure under them (the u88c1 evidence this criterion fixes).
///
/// Two sections, never interleaved:
/// - CODE FIRST: every node that is NOT a [`contextgraph::KIND_DECISION`] /
///   [`contextgraph::KIND_FINDING`] - a file, a code entity, a design doc, a community, anything
///   structural - sorted by id for a deterministic read, followed by every edge whose BOTH
///   endpoints are in that same set (a decision's `GOVERNS` / a finding's `ABOUT` edge, which
///   always terminates on a narrative node, is never one of these - the narrative section speaks
///   for itself as a node list).
/// - GOVERNING DECISIONS/FINDINGS, separately and capped: every [`contextgraph::KIND_DECISION`] /
///   [`contextgraph::KIND_FINDING`] node, ranked NEWEST first and capped to
///   [`AROUND_GOVERNANCE_CAP`], with a trailing count of however many more this subgraph held.
///   "Newest" is the event log POSITION of the node's OWN `GOVERNS` (decision) / `ABOUT`
///   (finding) edge - via [`conductor::recency_by_own_edge`], the SAME from-side-only core
///   `conductor::write_capped_section` dates the prompt's decisions/lessons/findings sections
///   with - never an edge that merely touches the node as `to` (a superseded decision's
///   inbound `SUPERSEDES` edge carries its superseder's fresh position, which would let the
///   stale decision crowd a live one out of the cap if it counted).
///
/// The queried node `around`'s line is followed by `  unresolved <count>`, the count of its
/// `unresolved` leaves (spec 117), when it lists any; no other node prints one.
fn print_around_subgraph(g: &contextgraph::Graph, around: &str, unresolved: &[String]) {
    use std::collections::{BTreeMap, BTreeSet};

    let is_narrative =
        |kind: &str| kind == contextgraph::KIND_DECISION || kind == contextgraph::KIND_FINDING;

    let mut code_nodes: Vec<&contextgraph::Node> =
        g.nodes.iter().filter(|n| !is_narrative(&n.kind)).collect();
    code_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let code_ids: BTreeSet<&str> = code_nodes.iter().map(|n| n.id.as_str()).collect();

    for n in &code_nodes {
        println!("  node {:<24} {}", n.id, n.kind);
        if n.id == around && !unresolved.is_empty() {
            println!("  unresolved {}", unresolved.len());
        }
    }
    for e in &g.edges {
        if code_ids.contains(e.from.as_str()) && code_ids.contains(e.to.as_str()) {
            println!("  edge {} -{}-> {}", e.from, e.rel, e.to);
        }
    }

    // Recency per node: the SAME from-side-only core `write_capped_section` uses for the
    // prompt's decisions/lessons/findings sections (`conductor::recency_by_own_edge`), never a
    // scan of every edge touching a node as either endpoint. A decision is dated off its own
    // `GOVERNS` edge, a finding off its own `ABOUT` edge - both point node -> file, so `from`
    // is always the narrative node itself. Keying on either endpoint (as an earlier version of
    // this function did) let a superseded decision inherit its superseder's fresh position
    // through the inbound `SUPERSEDES` edge (`from` = the new decision, `to` = the superseded
    // one) and crowd a genuinely live decision out of the newest-`AROUND_GOVERNANCE_CAP` slice
    // while printing the stale one as if current - the exact bug class `write_capped_section`'s
    // own doc comment already fixed once; this reuses that fix rather than re-deriving it.
    let mut recency: BTreeMap<&str, Position> =
        conductor::recency_by_own_edge(g, contextgraph::REL_GOVERNS);
    for (id, pos) in conductor::recency_by_own_edge(g, contextgraph::REL_ABOUT) {
        let slot = recency.entry(id).or_insert(0);
        *slot = (*slot).max(pos);
    }

    let mut narrative_nodes: Vec<&contextgraph::Node> =
        g.nodes.iter().filter(|n| is_narrative(&n.kind)).collect();
    narrative_nodes.sort_by(|a, b| {
        let ra = recency.get(a.id.as_str()).copied().unwrap_or(0);
        let rb = recency.get(b.id.as_str()).copied().unwrap_or(0);
        // Newest (highest position) first; the id breaks a tie so the page is deterministic.
        rb.cmp(&ra).then_with(|| a.id.cmp(&b.id))
    });

    if !narrative_nodes.is_empty() {
        println!();
        let shown = narrative_nodes.len().min(AROUND_GOVERNANCE_CAP);
        println!(
            "  {} governing decision(s)/finding(s) (newest {shown} shown):",
            narrative_nodes.len()
        );
        for n in narrative_nodes.iter().take(AROUND_GOVERNANCE_CAP) {
            println!("  node {:<24} {}", n.id, n.kind);
        }
        let rest = narrative_nodes.len().saturating_sub(AROUND_GOVERNANCE_CAP);
        if rest > 0 {
            println!(
                "  (+{rest} more decision(s)/finding(s) not shown - {})",
                rigger_conductor::prompt_surface::RECORD_RECOVERY
            );
        }
    }
}

/// The upper bound on how many body lines `rigger graph --show` prints (spec 58): the definition's
/// extent comes from the code store's own extraction ([`locate_definition_extent`]: a declared
/// extractor's `end_line`, else the grammar's own node boundary), but a very long body is clamped
/// to this window so the surface never dumps an unbounded body. A clamp is announced with an explicit note (the
/// omitted-line count), so a bounded body is never mistaken for the whole definition.
const SHOW_MAX_BODY_LINES: u32 = 60;

/// The decision, lesson or finding `id` names, read from the run store's log by its id
/// ([`Sidecar::logged_site`], which keeps an obligation, a question, an answer and a claim `rigger
/// peers` leaves out), for an id the graph no longer holds: a `rigger reset --runs` prune drops a superseded run's
/// records from the graph, and the log keeps every decision, lesson and finding. A project with no
/// store yet holds no such record.
fn logged_site(
    site: &Site,
    id: &str,
) -> Result<Option<contextgraph::EntitySite>, Box<dyn std::error::Error>> {
    let logged = over_the_log(site, |store| {
        Sidecar::logged_site(store, conductor::STREAM, id)
    })?;
    Ok(logged.flatten())
}

/// `located`, a node the graph holds, with the question about a spec its id raised, answered or
/// claimed on, when it did any, whole with every answer and claim, read from the run store's log
/// ([`Sidecar::stated_question`]).
fn with_its_question(
    site: &Site,
    located: contextgraph::EntitySite,
) -> Result<contextgraph::EntitySite, Box<dyn std::error::Error>> {
    Sidecar::stated_question(located, |id| {
        let raised = over_the_log(site, |store| {
            Sidecar::records_stating(store, conductor::STREAM, id)
        })?;
        Ok(raised.unwrap_or_default())
    })
}

/// What `read` answers over the run store `site` resolves, or `None` for a project with no store. The
/// read of the graph before it has said of a record that moved that it did.
fn over_the_log<R>(
    site: &Site,
    read: impl FnOnce(&dyn rigger::eventstore::EventStore) -> Result<R, rigger::eventstore::Error>,
) -> Result<Option<R>, Box<dyn std::error::Error>> {
    let Some((loc, selection)) = if_any(require_store_dir_in(site, IfMoved::Leave))? else {
        return Ok(None);
    };
    over_the_run_store_at(&loc, &selection, |store| Ok(Some(read(store)?)))
}

/// `rigger graph --lookup <term>...`: the combined lookup, the same reply `rigger_graph`'s
/// `lookup` serves, answered from the owning repository's graph and the caller's own tree.
fn cmd_graph_lookup(terms: &[String], tests: Tests) -> Res {
    use rigger::lookup::Lookup as _;
    let site = Site::here();
    let tree = site.tree()?;
    let lookup = rigger::lookup::TreeLookup::new(tree.clone(), tree_source(&site, &tree)?);
    match owning_graph_to_read(&site) {
        Ok(records) => {
            let read = ReadGraph::new(&records, &site)?;
            contextgraph::answer_unowed(&records, &read, ViewFilter { tests }, |graph| {
                exit_once_printed(
                    lookup
                        .lookup(terms, graph.map_err(|e| e.0), tests)
                        .map(|reply| print!("{reply}"))
                        .map_err(Into::into),
                )
            })
        }
        Err(e) => {
            let reply = lookup.lookup(
                terms,
                Err(format!("the context graph could not be opened: {e}")),
                tests,
            )?;
            print!("{reply}");
            Ok(())
        }
    }
}

/// `rigger graph --show <entity>` (spec 58, criterion 1) - the TEXT half of graph lookup, beside
/// `--around`'s structural neighborhood. It resolves the entity through the composed graph's
/// locate ([`rigger_domain::composed::locate`]: a full `<file>::<path>` id, a bare name matched
/// as a definition's leaf, a path such as `Struct.field` matched by its id suffix, a pre-spec
/// flat `<file>::<name>` matched as a leaf in that file, or else a path-qualified term such as
/// `T::new` matched as the definitions of its leaf its qualifier keeps), then:
///
/// - ONE match: prints the definition SITE (`file:line`), the entity's KIND and one-hop DEGREE, its
///   remaining `site_fields` entries one line each ([`print_entity_site`]; a node naming no file
///   prints no site, no body and no note, and one that raised or answered a question about a spec
///   prints that question whole with every answer, read from the log, [`with_its_question`]), and
///   the definition BODY read from the WORKING TREE at that location - line-numbered and bounded by
///   the extent the code store's own extraction derives ([`locate_definition_extent`]: a declared
///   extractor's `end_line`, else the grammar's own node boundary), clamped to a max window. A
///   missing file, a line past end-of-file, no definition of the node's name and kind at its line,
///   a nameless node, or a source the grammar cannot tag degrades to the site plus an explicit
///   note, never an error (the recorded graph facts are still shown; only the body is
///   unavailable, and the surface says so). Of a file, the group and the concepts it is in follow and
///   what it is for; of a group or a concept, what that is for ([`mcpserver::what_for`]).
/// - MANY matches (an ambiguous bare name, path, flat `<file>::<name>` or qualified term): LISTS
///   the sorted candidates, each with its file, and prints NO body - the graph's honesty rule is
///   never to guess among candidates.
/// - NONE: for a file the graph holds no node of, for the system, `.`, and for the address of an earlier
///   account of a part, what each is for, else a not-found note (never an error), [`print_not_found`],
///   the same not-found an `--around` whose walk holds no node answers.
///
/// It writes no record and no file of its own: it reads the projection, the log for a record's id and
/// for what was told of a file or a part, git for what of that is on the main line and what reached it there
/// since, and the working tree, and a declared extractor's answer through a session it closes, though its
/// read, as every reader's, may advance the code store and memo a changed file's facts; deterministic for a given tree, graph, log,
/// history and extractor.
pub(super) fn cmd_graph_show(entity: &str, tests: Tests) -> Res {
    let site = Site::here();
    let records = owning_graph_to_read(&site)?;
    let read = ReadGraph::new(&records, &site)?;
    contextgraph::answered(&read, ViewFilter { tests }, |graph| {
        exit_once_printed(print_show(&site, graph, entity))
    })
}

/// `rigger graph --show`'s answer from `graph`: the label, then where `entity` is defined. A
/// query that names only tests the filter hid answers with their count alone.
fn print_show(site: &Site, graph: &dyn ContextGraph, entity: &str) -> Res {
    let located = graph.locate(entity)?;
    // A body is read from the caller's own tree ([`Site::tree`]), as every lookup answers, and
    // bounded through the extractors the project root's workflow declares
    // ([`Site::project_root`]), the root the code store extracts over.
    let tree = site.tree();
    let root = site.project_root();
    let hidden = contextgraph::show_tests_hidden(graph, entity, &located)?;
    // The label heads the answer (6.1), counting what the locate withheld.
    println!("{}", graph.stamp_label());
    print_tests_hidden(hidden);
    let held = tree.as_deref().ok();
    let repo = root.as_ref().ok().and_then(|root| root.to_str());
    let line = rigger::worktree::InTree {
        repo: repo.unwrap_or_default(),
        tree: &held.map_or_else(String::new, |tree| tree.to_string_lossy().into_owned()),
    };
    let parts = graph.code_view().map(Parts::of);
    let told = mcpserver::what_for(parts.as_ref(), held, entity, &located, |asked| {
        let told = over_the_log(site, |store| {
            parts::show(store, conductor::STREAM, &line, parts.as_ref(), asked)
        });
        told.map(Option::flatten)
    })?;
    match located {
        Located::None => match logged_site(site, entity)? {
            Some(site) => {
                print_entity_site(&tree, &root, &site, None);
                println!("  ({})", rigger::sidecar::LOGGED_SITE_NOTE);
            }
            None if told.is_some() => println!("show {entity}"),
            None => print_not_found("show", entity, graph, hidden)?,
        },
        Located::Many(cands) => print_candidates("show", entity, &cands),
        Located::One(found) => {
            let stored_end = graph.definition_end(&found)?;
            let found = with_its_question(site, found)?;
            print_entity_site(&tree, &root, &found, stored_end);
        }
    }
    let Some(mcpserver::WhatFor { account, around }) = told else {
        return Ok(());
    };
    for part in around.into_iter().flatten() {
        println!("{}", fill(PART_IN, &[("part", &part.named())]));
    }
    for line in account {
        println!("{line}");
    }
    Ok(())
}

/// The answer `rigger graph --<verb>` prints for a `term` no entity in `graph` answers: the
/// not-found line, then what the term is nearest to ([`rigger::lookup::nearest`]); nothing
/// when `tests_hidden` test hits the filter hid answer it, whose count is the answer.
fn print_not_found(verb: &str, term: &str, graph: &dyn ContextGraph, tests_hidden: usize) -> Res {
    if tests_hidden > 0 {
        return Ok(());
    }
    println!(
        "{verb} {term:?}: no such entity in the graph (has it been built? try `rigger graph build`)"
    );
    let near = rigger::lookup::nearest(term, graph)?;
    println!("  {}", rigger::lookup::nearest_line(&near));
    Ok(())
}

/// The answer `rigger graph --<verb>` prints for a `term` several definitions answer: the count of
/// `cands` and a line per candidate, its id and file, never a guess among them.
fn print_candidates(verb: &str, term: &str, cands: &[contextgraph::Candidate]) {
    println!(
        "{verb} {term:?}: {} candidates - the name is ambiguous, re-run --{verb} on one id:",
        cands.len()
    );
    for c in cands {
        println!("  {}   ({})", c.id, c.file);
    }
}

/// Print one located node for `rigger graph --show` (spec 58; spec 92 criterion 1, FRESH ON EVERY
/// INTEGRATION, for the header; spec 119, SHOW IS ONE RENDERER): `show <id>`, the site/kind/degree
/// header, one `  <entry> <value>` line per remaining [`contextgraph::site_fields`] entry, then the
/// line-numbered body read from `tree` and bounded through [`locate_definition_extent`] over the
/// project at `root` ([`definition_body`]) - or an explicit note (no definition of the node's name
/// and kind at its line, a nameless node, an unavailable root, or a source the grammar cannot
/// tag) in place of the body, so the surface is never silently wrong
/// (a graceful degrade, never an error). A node naming no file has no line: its header reads
/// `  kind K degree D` with no `site:` part, and it prints no body and no note, [`definition_body`]
/// never called.
///
/// The body is bounded by the node's `name` attr and its kind (spec 119, ONE EXTENT), never a cut
/// of the id, since a file id holds a `.` and an impl header id a `::`, and by its id path, the
/// rest half of the id's one cut ([`contextgraph::query::split_id`]; spec 119, IDS FOLLOW THE
/// LANGUAGE'S PATH), so `T::new` bounds its own body, never `U::new`'s; an id with no `::` gives
/// none, bounded by name, kind and line alone. A node with no `name` at a non-zero line gets the
/// "no production definition named" note with its id in place of the name, here, ahead of
/// [`locate_definition_extent`]; one at line 0
/// keeps [`definition_body`]'s `source unavailable`. `stored_end` is the end the graph's facts
/// bound the definition to, when they hold one ([`ContextGraph::definition_end`]).
fn print_entity_site(
    tree: &Result<PathBuf, String>,
    root: &Result<PathBuf, String>,
    site: &contextgraph::EntitySite,
    stored_end: Option<u32>,
) {
    println!("show {}", site.id);
    let Some(file) = site.file.as_deref() else {
        println!("  kind {}   degree {}", site.kind, site.degree);
        print_site_entries(site);
        return;
    };
    let name = contextgraph::query::attrs_name(&site.attrs);
    let body = match name {
        None if site.line != 0 => {
            ShowBody::Note(Unbounded::Missing.note(&site.id, None, &site.kind, file, site.line))
        }
        // A named node, or a nameless one at line 0, which `definition_body` refuses before it
        // reads a name.
        name => definition_body(
            tree,
            root,
            file,
            Recorded {
                name: name.unwrap_or_default(),
                path: contextgraph::query::split_id(&site.id).1,
                kind: &site.kind,
                line: site.line,
            },
            stored_end,
        ),
    };
    match body {
        ShowBody::Lines {
            lines,
            omitted,
            extent_end,
        } => {
            print_site_header(site, file);
            print_site_entries(site);
            for (n, text) in lines {
                println!("  {n:>6} | {text}");
            }
            if omitted > 0 {
                // The extent ran past the max window: print an explicit clamp note (the omitted
                // count and the extent's true last line) so a bounded body is never read as whole.
                println!(
                    "  (body clamped to {SHOW_MAX_BODY_LINES} lines; {omitted} more line(s) omitted, through line {extent_end})"
                );
            }
        }
        ShowBody::Note(reason) => {
            print_site_header(site, file);
            print_site_entries(site);
            println!("  ({reason})");
        }
    }
}

/// Why `rigger graph --show` bounds no body for a located definition (spec 119, ONE EXTENT),
/// printed as one note in place of the body ([`Unbounded::note`]).
enum Unbounded {
    /// No production definition (one outside test code) of the label's name and kind, at its id
    /// path when it has one, sits at its line, or the node is nameless and no definition can be
    /// sought for it.
    Missing,
    /// Any other reason, already worded: a source the grammar cannot tag.
    Note(String),
}

impl Unbounded {
    /// The note for a definition labelled `label` - its name, or a nameless node's id - at the id
    /// path `path` when one was sought ([`sought`]), of kind `kind` recorded at `line` of `file`.
    fn note(self, label: &str, path: Option<&str>, kind: &str, file: &str, line: u32) -> String {
        match self {
            Unbounded::Missing => format!(
                "no production definition {} of kind {kind} at line {line} of {file}",
                sought(label, path)
            ),
            Unbounded::Note(why) => why,
        }
    }
}

/// How a show note names the definition it sought (spec 119, IDS FOLLOW THE LANGUAGE'S PATH):
/// `named "<label>"`, then ` at path "<path>"` when the id carried a path, the one
/// [`extract::extent_in`](rigger::grounder::symbols::extract::extent_in) filters by.
fn sought(label: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("named {label:?} at path {path:?}"),
        None => format!("named {label:?}"),
    }
}

/// The site/kind/degree header line of a node naming `file` (spec 92 criterion 1), at the line
/// the node holds.
fn print_site_header(site: &contextgraph::EntitySite, file: &str) {
    println!(
        "  site: {}:{}   kind {}   degree {}",
        file, site.line, site.kind, site.degree
    );
}

/// One `  <entry> <value>` line per [`contextgraph::site_fields`] entry the header does not print
/// (spec 119, SHOW IS ONE RENDERER), in the list's order, a value's newlines collapsed to spaces
/// so each entry stays one line (the MCP key carrying it verbatim).
fn print_site_entries(site: &contextgraph::EntitySite) {
    for (entry, value) in contextgraph::site_fields(site) {
        // The header's entries; every entry after them is a string value.
        if matches!(entry, "file" | "line" | "kind" | "degree") {
            continue;
        }
        if let serde_json::Value::String(text) = value {
            println!("  {entry} {}", text.replace('\n', " "));
        }
    }
}

/// The outcome of bounding a located definition's body for `rigger graph --show` (spec 58; spec 92
/// criterion 1).
enum ShowBody {
    /// The line-numbered body window from the node's line. `omitted` is how many lines were
    /// dropped past the [`SHOW_MAX_BODY_LINES`] clamp (`0` when the whole extent fit), and
    /// `extent_end` is the extent's true last line, so the caller can print an honest clamp note
    /// when `omitted > 0`.
    Lines {
        lines: Vec<(u32, String)>,
        omitted: u32,
        extent_end: u32,
    },
    /// No body could be shown; the string is the human reason (no definition of the node's name
    /// and kind at its line, a nameless node, or a source the grammar cannot tag).
    /// Printed in place of the body so the show surface degrades honestly, never guessing or
    /// silently truncating.
    Note(String),
}

/// Bound and read a located definition's body from the WORKING TREE for `rigger graph --show`
/// (spec 58; spec 92 criterion 1, FRESH ON EVERY INTEGRATION). The file is read relative to `tree`,
/// the caller's own tree ([`Site::tree`]: its git top-level, so a `--show` launched from a
/// subdirectory still finds it, else the directory outside a git context).
///
/// The extent is derived as the code store derives it, never by a hand-rolled per-language lexer:
/// [`locate_definition_extent`] takes the `end_line` the extractor declared in the workflow of the
/// project at `root` answers for the file's extension, and otherwise resolves the file's grammar
/// via the symbols registry and reads the definition's line range from the grammar's OWN
/// tree-sitter node boundary. So a braced language's closing brace, a Python block's dedent, a Go backtick raw string, and a JS
/// single-quote string carrying a lone `{` are all bounded correctly by the parser - including a
/// signature that itself carries a brace (a struct-destructuring parameter, an `= {}` default) and
/// a definition that CONTAINS a nested `fn`/item (its extent spans the child, never truncates at
/// it). The window is `[start, extent]`, `start` the `recorded` definition's line, clamped by
/// [`SHOW_MAX_BODY_LINES`]; a clamp reports its omitted-line count so a bounded body is never read
/// as whole. A `stored_end`, the extent the graph's facts hold for the definition
/// ([`ContextGraph::definition_end`], the bound the same declared extractor or grammar gave when
/// the file was extracted), bounds the body without extracting the file again.
///
/// Returns [`ShowBody::Note`] - the caller prints it in place of the body, never an error - when the
/// body cannot be shown honestly: the `start` line is `0` or past end-of-file, `tree` or `root`
/// is unavailable, the file cannot be read, the tree holds no production definition (one outside test code) of the `recorded` name and kind
/// at its id path, when it has one, at `start`, or the grammar cannot tag the source. It never
/// GUESSES a body from a structural next-definition bound.
fn definition_body(
    tree: &Result<PathBuf, String>,
    root: &Result<PathBuf, String>,
    file: &str,
    recorded: Recorded,
    stored_end: Option<u32>,
) -> ShowBody {
    let start = recorded.line;
    // A line of 0 never named a real source line: degrade before any read. (Also covers a
    // reference-only graph entity with no definition site of its own.)
    if start == 0 {
        return ShowBody::Note(format!(
            "source unavailable at {file}:{start}; the recorded location may be stale"
        ));
    }
    let (path, root) = match (tree, root) {
        (Ok(tree), Ok(root)) => (tree.join(file), root),
        (Err(why), _) | (Ok(_), Err(why)) => {
            return ShowBody::Note(format!("source unavailable at {file}:{start}: {why}"))
        }
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return ShowBody::Note(format!(
            "source unavailable at {file}:{start}; the recorded location may be stale"
        ));
    };
    let all: Vec<&str> = text.lines().collect();
    let total = all.len() as u32;
    if start > total {
        // The line is past end-of-file.
        return ShowBody::Note(format!(
            "source unavailable at {file}:{start}; the recorded location may be stale"
        ));
    }
    // The extent's end: the one the graph's facts stored, the project's extractor's bound read
    // when the file was extracted, else through the ONE extent authority the code store extracts
    // by. A miss (no such definition at the line, or a source the grammar cannot tag) is an
    // explicit note, never a guessed body.
    let located = match stored_end {
        Some(end) => Ok(end),
        None => {
            #[cfg(test)]
            tests::EXTENT_LOCATES.with(|n| n.set(n.get() + 1));
            locate_definition_extent(root, file, &text, recorded)
        }
    };
    let extent_end = match located {
        Ok(end) => end.min(total),
        Err(why) => {
            let Recorded {
                name, path, kind, ..
            } = recorded;
            return ShowBody::Note(why.note(name, path, kind, file, start));
        }
    };
    // The max window: never dump an unbounded body. A clamp keeps the extent's true end so the
    // caller can announce the omitted lines.
    let window_cap = start.saturating_add(SHOW_MAX_BODY_LINES).saturating_sub(1);
    let printed_end = extent_end.max(start).min(window_cap);
    let omitted = extent_end.saturating_sub(printed_end);
    let lines = (start..=printed_end)
        .map(|n| (n, all[(n - 1) as usize].to_string()))
        .collect();
    ShowBody::Lines {
        lines,
        omitted,
        extent_end,
    }
}

/// The 1-based, inclusive last line of the `recorded` definition, by its name and kind at its line,
/// at its id path when it has one (spec 58; spec 119, ONE EXTENT and IDS FOLLOW THE
/// LANGUAGE'S PATH), in `file` holding `source`, read as the code store reads it over the project
/// at `root` (spec 125, THE EXTRACTOR PROTOCOL): its definitions are those the project's
/// extractor gives the file
/// ([`ProjectExtractor::defs`](rigger_grounder::facts::ProjectExtractor::defs)), the one routing
/// an advance reads files through, so the workflow definition holds none, a file whose extension
/// an extractor the root's workflow declares lists is bounded by that extractor's answer alone,
/// asked through a session started in `root`, a declaration named as a bundled language replaces
/// its grammar, and any other file is read by the grammar the symbols registry resolves for its
/// path, so a `.tsx` file keeps its TSX grammar. The bound is
/// [`extract::extent_in`](rigger::grounder::symbols::extract::extent_in), the ONE extent
/// authority, which reads production definitions only, those outside test code.
///
/// Returns the [`Unbounded`] reason - the caller degrades to a note - when no such production
/// definition sits at its line, and a worded one when the grammar cannot tag the source. A failed
/// answer holds no definition, as the code store holds none for that file, and a file neither a
/// declaration nor a grammar covers holds none: the code view extracts through the same routing,
/// so it holds no entity there, and the miss is no production definition.
fn locate_definition_extent(
    root: &Path,
    file: &str,
    source: &str,
    recorded: Recorded,
) -> Result<u32, Unbounded> {
    use rigger::grounder::symbols::extract;
    use rigger_grounder::facts::ProjectExtractor;
    let defs = ProjectExtractor::of(root)
        .defs(file, source)
        .map_err(Unbounded::Note)?;
    extract::extent_in(&defs, recorded).ok_or(Unbounded::Missing)
}

/// `rigger graph build` - advance the project's code store to the head, from a cold checkout or
/// a live one. It writes the store a writer resolves ([`store_to_write_in`]): at the project root
/// the root's `.rigger/`, created when absent as a run does; from a subdirectory or a linked
/// worktree the `.rigger/` at the project root, refusing where the root holds none. It records
/// nothing in the log: the code half is the snapshot the advance writes, never an event.
fn cmd_graph_build(_args: &[String]) -> Res {
    let site = Site::here();
    let (loc, selection) = store_to_write_in(&site)?;
    resolve_store(&selection, &loc.record())?;
    open_graph(&loc, &loc.identity_in(&site)?, &selection, "graph build")?;
    let opened = open_project_code_store(rigger_code_store::code::Mode::Write)?;
    println!("graph build: {}", opened.line());
    opened.warn_if_behind();
    Ok(())
}

/// `rigger graph communities [--resolution <r>]` - a read-only report of the code store's
/// communities: the coupling layer of the production view, detected at advance at the default
/// grain and computed here on demand at any other. It records nothing: groupings have one writer,
/// the advance that stores them in the snapshot.
fn cmd_graph_communities(args: &[String]) -> Res {
    report_groupings(
        "communities",
        args,
        |g| &g.communities,
        |n| format!("{n} communit{}", if n == 1 { "y" } else { "ies" }),
    )
}

/// `rigger graph concepts [--resolution <r>]` - a read-only report of the code store's concepts:
/// the tree's intent layer, derived at advance at the default grain and computed here on demand
/// at any other. It records nothing.
fn cmd_graph_concepts(args: &[String]) -> Res {
    report_groupings(
        "concepts",
        args,
        |g| &g.concepts,
        |n| format!("{n} concept{}", if n == 1 { "" } else { "s" }),
    )
}

/// One `rigger graph <verb> [--resolution <r>] [--tests <t>]` report: parse the positive, finite
/// resolution (defaulting to the stored grain), open the code store as a reader, and print the
/// clusters `pick` selects - a summary line, then each cluster's id, member count, label and
/// attached test count, and under `include` or `only` the tests attached to it.
fn report_groupings(
    verb: &str,
    args: &[String],
    pick: impl Fn(&rigger_domain::code_view::Groupings) -> &Vec<rigger_domain::code_view::Cluster>,
    counted: impl Fn(usize) -> String,
) -> Res {
    let (resolution, tests) = report_options(verb, args)?;
    let site = Site::here();
    let head = open_head(&site, &site.tree()?)?;
    let view = &*head.view;
    let lines = {
        let computed = rigger_domain::groupings::computed_at(view, resolution);
        let groupings = computed.as_ref().unwrap_or_else(|| view.groupings());
        let clusters = pick(groupings);
        let members: usize = clusters.iter().map(|c| c.members.len()).sum();
        let resolver = rigger_domain::resolve::Resolver::new(view);
        let attached =
            rigger_domain::test_view::TestAttachment::new(resolver.proof_calls(), clusters);
        let mut lines = vec![format!(
            "graph {verb}: {} over {members} node(s) at resolution {}",
            counted(clusters.len()),
            community::grain(resolution)
        )];
        for c in clusters {
            let n = attached.count(&c.id);
            // `only` reports the tests alone, grouped by the cluster they prove.
            if tests == Tests::Only && n == 0 {
                continue;
            }
            let noun = if n == 1 { "test" } else { "tests" };
            let tail = if n > 0 {
                format!("\t{n} {noun}")
            } else {
                String::new()
            };
            lines.push(format!("{}\t{}\t{}{tail}", c.id, c.members.len(), c.label));
            if tests != Tests::Exclude {
                lines.extend(attached.tests_of(&c.id).map(|t| format!("  test {t}")));
            }
        }
        lines
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// What `args` ask `rigger graph <verb>` for: the `--resolution` grain, a positive, finite number
/// ([`community::DEFAULT_RESOLUTION`] when none is given), and the `--tests` setting.
fn report_options(verb: &str, args: &[String]) -> Result<(f64, Tests), Box<dyn std::error::Error>> {
    let mut resolution = community::DEFAULT_RESOLUTION;
    let mut tests = Tests::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--resolution" => {
                i += 1;
                let raw = args.get(i).cloned().unwrap_or_default();
                resolution = community::parse_resolution(&raw)
                    .map_err(|bad| format!("graph {verb}: {bad}"))?;
            }
            "--tests" => {
                i += 1;
                tests = tests_option(&format!("graph {verb}"), args.get(i))?;
            }
            other => {
                return Err(format!("graph {verb}: unknown argument {other:?}").into());
            }
        }
        i += 1;
    }
    Ok((resolution, tests))
}

/// `rigger ground "<query>" [<k>]` - run the project's configured grounder (the
/// same one the `run` path builds from `defaults.grounder` via
/// [`select_grounder`](super::select_grounder)) over the repo and print up to `k` (default 8) relevant
/// entities, one per line as `file:line: <text> (degree N)`. This is the CLI surface a
/// native-workflow agent (which has Bash, not the MCP grounding tool) uses to ground.
///
/// The page (spec 92 criterion 3, RANKED BY INTENT) is `Grounder::ground_ranked` - ranked
/// exact-name-match first, then by the matched token's tree-wide commonness, then the
/// existing definition-over-reference tier, DEDUPLICATED so every call site of one function
/// occupies a single line carrying its degree. Before printing it, `Grounder::has_strong_match`
/// gates a WEAK query (`k > 0` and every match is tree-wide-common, or there is no match at
/// all) to the honest "no entity matches strongly" line instead of noise; `k == 0` is the
/// caller explicitly asking for nothing, so it stays silent rather than printing that line. A
/// non-structural grounder (grep / nop) has no commonness concept, so it is always "strong" and
/// prints its usual (undeduplicated, degree-0) rows - byte-for-byte the prior behavior.
pub(crate) fn cmd_ground(args: &[String]) -> Res {
    let query = args
        .first()
        .ok_or("ground: expected a query: rigger ground \"<query>\" [<k>]")?;
    // `--tests <exclude|include|only>` may stand anywhere after the query; the rest is `[<k>]`.
    let mut tests = Tests::default();
    let mut rest = Vec::new();
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--tests" {
            tests = tests_option("ground", it.next())?;
        } else {
            rest.push(a);
        }
    }
    let k: usize = match rest.first() {
        Some(s) => s
            .parse()
            .map_err(|e| format!("ground: <k> must be a non-negative integer, got {s:?}: {e}"))?,
        None => 8,
    };
    if rest.len() > 1 {
        return Err(format!(
            "ground: expected at most a query and k, got {} arguments",
            rest.len() + 1
        )
        .into());
    }
    let grounder = configured_grounder(SiteOpens::new)?;
    // The rows and their honesty label (6.1) come from one read of the code store.
    let grounded = grounder.ground_ranked_labelled(query, k, tests);
    match grounded.rows {
        None => println!("no entity matches strongly for {query:?}"),
        Some(rows) => {
            for r in rows {
                println!(
                    "{}:{}: {} (degree {})",
                    r.loc.file, r.loc.line, r.loc.text, r.degree
                );
            }
        }
    }
    // The label travels with every answer; stderr keeps the rows themselves clean.
    if let Some(label) = grounded.label {
        eprintln!("{label}");
    }
    // The test hits the filter left out, counted apart from the rows above.
    if let Some(line) = tests_hidden_line(grounded.tests_hidden) {
        eprintln!("{line}");
    }
    Ok(())
}

/// `rigger emit <type> '<json-object>'` - append an event `{type: <type>, data:
/// <parsed json>}` to the project's event store AND fold it into the context graph,
/// EXACTLY as the MCP `rigger_emit` tool does (both call [`mcpserver::emit_event`]).
/// The store and graph are opened the way `rigger run` opens them - the namespaced
/// per-project event store and the `graph.db` projector on the `conductor::STREAM`.
/// A bad / non-object JSON payload, or a record the shared core's emit guard refuses before the
/// append (`rigger::contextgraph::check_emit`, whose doc lists what it refuses), is a clear error
/// to stderr with a non-zero exit. After the emitted line, whoever claims that a question holds a
/// piece, or answers one, is told what comes of it ([`rigger::questions::told_of_claim`],
/// [`relaunch::take_answer`]), and an answer that leaves a piece of this clone's own run no
/// open question brings that run back where it is not going.
pub(crate) fn cmd_emit(args: &[String]) -> Res {
    // Optional `--spawn <id>`: stamp the emit with the EMITTING spawn's id
    // ([`META_SPAWN`](conductor::META_SPAWN)) at RECORD time. An agent's `rigger emit` is
    // otherwise unattributable once the conductor reads it back (the conductor never touched
    // it), so the verdict-channel-mismatch backstop (spec 18, unit 3) could not tell a GATING
    // adjudicator's OWN approve from a concurrent sibling's by position alone. A caller threads
    // the worker's own spawn id here, exactly as the cli emit callback and the spawn MCP server
    // stamp their emits, so the recording the conductor later reads already names its emitting
    // spawn and is correlated by identity, never a shared-stream position.
    // Without the flag, or with an empty one, the spawn id the host exported to its worker
    // ([`session_spawn`]) stamps the emit, so an agent session's emit is
    // attributed whatever it passes; the operator's own shell exports none, and an empty one
    // attributes nothing.
    let mut spawn: Option<String> = None;
    let mut positional: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--spawn" {
            spawn = Some(
                it.next()
                    .ok_or("emit: --spawn expects a spawn id: rigger emit --spawn <id> <type> '<json-object>'")?
                    .clone(),
            );
        } else {
            positional.push(a);
        }
    }
    let spawn = session_spawn(spawn.as_deref());
    let typ = positional
        .first()
        .ok_or("emit: expected a type: rigger emit [--spawn <id>] <type> '<json-object>'")?;
    let json_arg = positional
        .get(1)
        .ok_or("emit: expected a JSON object: rigger emit [--spawn <id>] <type> '<json-object>'")?;
    if positional.len() > 2 {
        return Err(format!(
            "emit: expected a type and a single JSON object, got {} arguments",
            positional.len()
        )
        .into());
    }
    let data: serde_json::Value = serde_json::from_str(json_arg)
        .map_err(|e| format!("emit: <json-object> is not valid JSON: {e}"))?;
    if !data.is_object() {
        return Err(format!(
            "emit: <json-object> must be a JSON object, got {}",
            json_type_name(&data)
        )
        .into());
    }

    // Resolve the EXISTING store (walk up; refuse if none) rather than fabricating one
    // in the wrong cwd, and scope it by the RESOLVED root's identity (not the cwd's), so
    // a walked-up write lands in the stream the conductor reads - see [`require_store_dir`].
    let (loc, selection) = require_store_dir(IfMoved::Refuse)?;
    // Spec 62 (couriers count as activity): re-stamp this project's registry heartbeat before
    // the real work below, so the instance stays discoverable even if this emit is the only
    // traffic in the run for a while. Best-effort/warn-only; never fails the emit.
    refresh_registry_entry(&loc, &selection);
    let site = Site::here();
    over_the_run_store_at(&loc, &selection, |store| {
        // Same args shape the MCP tool receives, so the append - the shared core both surfaces
        // call - behaves identically here and over MCP. A non-empty spawn id (the flag's, else the
        // exported one) rides in `meta.spawn`, the same key the spawn-bound MCP server
        // writes.
        let mut tool_args = serde_json::json!({ "type": typ, "data": data });
        if let Some(spawn) = spawn {
            let mut meta = serde_json::Map::new();
            meta.insert(
                conductor::META_SPAWN.to_string(),
                serde_json::Value::String(spawn),
            );
            tool_args
                .as_object_mut()
                .expect("json! built an object")
                .insert("meta".to_string(), serde_json::Value::Object(meta));
        }
        let emitted = emitted(store, &loc, &selection, &site, &tool_args)?;
        println!(
            "{}",
            operator_lines::emitted_line(typ, emitted.position, &fold_clause(&emitted.fold))
        );
        // Whoever claims that a question holds a piece is told at once what the claim holds.
        if let Some(claim) = emitted.claim {
            println!("{claim}");
        }
        // Whoever answers a question is told at once of each piece that waited for it, and the answer
        // brings back a run that is not going.
        let decision = *typ == rigger::contextgraph::TYPE_DECISION_MADE;
        let told =
            decision.then(|| relaunch::take_answer(store, &loc.dir, &data, emitted.position));
        if let Some(told) = told.flatten() {
            println!("{told}");
        }
        Ok(())
    })
}

/// What `args`, in the shape the MCP tool receives, ask to be emitted from `site`, appended to the run stream of
/// `store`, the one `loc` and `selection` name, as every emit is ([`mcpserver::emit_event`]). The event goes on
/// the log FIRST; `graph.db` is opened only after (spec 101), and a fold that cannot happen is reported as not
/// folded, with the reason, instead of claimed.
pub(super) fn emitted(
    store: &dyn EventStore,
    loc: &StoreLocation,
    selection: &StoreSelection,
    site: &Site,
    args: &serde_json::Value,
) -> Result<mcpserver::Emitted, Box<dyn std::error::Error>> {
    let tree = site.tree()?;
    let line = rigger::worktree::InTree {
        repo: &loc.repo_root(),
        tree: &tree.to_string_lossy(),
    };
    let head = || open_head(site, &tree);
    let graph = || loc.graph(selection);
    Ok(mcpserver::emit_event(
        store,
        conductor::STREAM,
        &line,
        &head,
        graph,
        args,
    )?)
}

#[cfg(test)]
mod tests {
    use super::super::{RIGGER_DIR, WORKFLOW_FILE};
    use super::*;
    use std::cell::Cell;

    thread_local! {
        /// How many times this thread's [`definition_body`] bounded an extent through the grammar.
        pub(super) static EXTENT_LOCATES: Cell<u32> = const { Cell::new(0) };
    }

    /// A body the graph's facts bound is read without bounding it again: GIVEN a file defining
    /// `alpha` over its first three lines, WHEN its body is read with the end the facts stored and
    /// with none, THEN the stored end bounds the body with no extent located, and with none the
    /// grammar locates it once.
    #[test]
    fn a_stored_end_bounds_the_body_without_locating_it() {
        let dir = tempfile::tempdir().unwrap();
        let source = "fn alpha() {\n    1\n}\nfn beta() {}\n";
        std::fs::write(dir.path().join("a.rs"), source).unwrap();
        let tree = Ok(dir.path().to_path_buf());
        // (case, the stored end, the extents located)
        let cases = [("a stored end", Some(3), 0), ("no stored end", None, 1)];
        for (case, stored_end, locates) in cases {
            EXTENT_LOCATES.with(|n| n.set(0));
            let alpha = Recorded {
                name: "alpha",
                path: Some("alpha"),
                kind: "function",
                line: 1,
            };
            let read = definition_body(&tree, &tree, "a.rs", alpha, stored_end);
            let printed = match read {
                ShowBody::Lines {
                    lines,
                    omitted: 0,
                    extent_end: 3,
                } => Some(lines.into_iter().map(|(n, _)| n).collect::<Vec<_>>()),
                _ => None,
            };
            assert_eq!(
                (EXTENT_LOCATES.with(Cell::get), printed),
                (locates, Some(vec![1, 2, 3])),
                "{case}"
            );
        }
    }

    /// The show surface over a project whose workflow declares extractors (spec 125).
    #[cfg(unix)]
    mod declared {
        use super::*;
        use crate::test_support::{
            answer_defining_at, request_for, root_dir_of, workflow_declaring_extractors,
            write_file, StubExtractor,
        };
        use rigger::contextgraph::CODE_KIND_FUNCTION;

        /// A Rust function over two lines, which the bundled grammar bounds at its second.
        const RUST_MAIN: &str = "fn main() {\n}\n";

        /// A DECLARED EXTRACTOR GROUNDS ITS LANGUAGE on the show surface (spec 125, criterion 8): with
        /// the project root's workflow declaring the stub extractor, `locate_definition_extent` bounds
        /// the function `main` of a file whose extension the declaration lists by the `end_line` of the
        /// stub's answer - for an extension no grammar covers, and for `rs` under a declaration named
        /// `rust`, which replaces the bundled grammar - asking it once, through one session started in
        /// the root and closed after; an answer that fails bounds nothing, never falling back to the
        /// grammar; and a file no declaration lists is bounded by its bundled grammar, the stub never
        /// started though it holds an answer for it.
        #[test]
        fn a_declared_extension_bounds_its_body_by_its_extractors_end_line() {
            // (the extractor's name, its extensions, the file, its text, the stub's answer for it,
            // the function's line, its extent or the note in its place, whether the stub was asked)
            let rows = [
                (
                    "zig",
                    "[zig]",
                    "a.zig",
                    "const a = 1;\npub fn main() void {\n    a;\n}\n",
                    answer_defining_at("a.zig", "main", 2, 4),
                    2,
                    Ok(4),
                    true,
                ),
                (
                    "rust",
                    "[rs]",
                    "a.rs",
                    RUST_MAIN,
                    answer_defining_at("a.rs", "main", 1, 3),
                    1,
                    Ok(3),
                    true,
                ),
                (
                    "rust",
                    "[rs]",
                    "a.rs",
                    RUST_MAIN,
                    r#"{"path":"a.rs","error":"no parser"}"#.to_string(),
                    1,
                    Err(
                        r#"no production definition named "main" at path "main" of kind function at line 1 of a.rs"#
                            .to_string(),
                    ),
                    true,
                ),
                (
                    "zig",
                    "[zig]",
                    "a.rs",
                    RUST_MAIN,
                    answer_defining_at("a.rs", "main", 1, 3),
                    1,
                    Ok(2),
                    false,
                ),
            ];
            for (name, extensions, file, text, answer, line, extent, asked) in rows {
                let stub_dir = tempfile::tempdir().expect("tempdir");
                let project = tempfile::tempdir().expect("tempdir");
                let stub = StubExtractor::new(stub_dir.path());
                stub.answers(file, &answer);
                write_file(
                    &project.path().join(RIGGER_DIR).join(WORKFLOW_FILE),
                    workflow_declaring_extractors(&stub.declaring(name, extensions)).as_bytes(),
                );
                let row = format!("{file} under {name} over {extensions}");
                assert_eq!(
                    locate_definition_extent(
                        project.path(),
                        file,
                        text,
                        Recorded {
                            name: "main",
                            path: Some("main"),
                            kind: CODE_KIND_FUNCTION,
                            line
                        }
                    )
                    .map_err(|why| why.note(
                        "main",
                        Some("main"),
                        CODE_KIND_FUNCTION,
                        file,
                        line
                    )),
                    extent,
                    "{row}: the extent"
                );
                let session = if asked {
                    (
                        vec![root_dir_of(project.path())],
                        vec![request_for(file, text)],
                        vec!["ended".to_string()],
                    )
                } else {
                    (Vec::new(), Vec::new(), Vec::new())
                };
                assert_eq!(
                    (stub.starts(), stub.requests(), stub.ends()),
                    session,
                    "{row}: one session in the root, asked once and closed, or none"
                );
            }
        }
    }
}
