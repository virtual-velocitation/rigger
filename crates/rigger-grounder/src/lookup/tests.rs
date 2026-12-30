//! The combined lookup's unit tests: the word rule, name resolution's tiers, the live text scan,
//! the prose index's refresh, the graph half's label and withheld hits, the refused graph and the
//! reply budget, each a table over one check.

use std::collections::BTreeMap;
use std::path::Path;

use super::budget::{self, PROSE_TOP, REPLY_LIMIT, TEXT_TOTAL};
use super::graph::{Answered, Entity, ReferrerSite, Site, TermGraph};
#[cfg(feature = "symbols")]
use super::normalise;
use super::prose::{ProseHit, ProseIndex, Ranked};
use super::text::{self, Scanned, TermText, TextHit};
#[cfg(feature = "symbols")]
use super::{parts, Part, Parts, WordParts};
use super::{words, Lookup, TreeLookup};
use crate::contextgraph::{
    CallGraph, CallNode, Candidate, ContextGraph, Direction, Error, Graph, Located, Node, Referrer,
    KIND_DECISION, REBUILD_OWED,
};
#[cfg(feature = "symbols")]
use crate::contextgraph::{
    KIND_ARCH_DECISION, KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_CONCEPT, KIND_DESIGN_DOC, KIND_FILE,
    REFERRER_LABELS,
};
use crate::text_scan_fixtures::{skip_line, utf16le_with_bom};
use rigger_domain::code_view::{Compared, Tests, TreeSource};
use rigger_domain::composed::Label;
use rigger_store::code::doubles::MemSource;
use rigger_store::code::DirTreeSource;

/// The label [`Held`] answers under: it describes `c1` and withholds nothing.
fn held_label() -> Label {
    Label {
        describes: "c1".to_string(),
        worktree: "W".to_string(),
        compared: Compared::Overlaid(0),
        behind: None,
        withheld: 0,
    }
}

/// `terms` answered under [`held_label`].
fn answered(terms: Vec<TermGraph>) -> Answered {
    let test_hits = vec![0; terms.len()];
    Answered {
        label: held_label(),
        terms,
        test_hits,
    }
}

/// A graph held in memory: its nodes, its calls as (caller, callee) ids, the ids it locates a
/// term to, and each id's referrers and doc.
#[derive(Default)]
struct Held {
    nodes: Vec<Node>,
    calls: Vec<(String, String)>,
    located: BTreeMap<String, Vec<String>>,
    /// The test entities its filter hides.
    hidden_tests: Vec<Node>,
    referrers: BTreeMap<String, Vec<Referrer>>,
    docs: BTreeMap<String, String>,
}

impl ContextGraph for Held {
    fn subgraph(&self, _seed: &[String], _depth: i64) -> Result<Graph, Error> {
        Ok(Graph::default())
    }
    fn resolve(&self, _mention: &str) -> Result<Option<String>, Error> {
        Ok(None)
    }
    fn locate(&self, term: &str) -> Result<Located, Error> {
        Ok(match self.located.get(term) {
            Some(ids) => Located::Many(
                ids.iter()
                    .map(|id| Candidate {
                        id: id.clone(),
                        file: String::new(),
                    })
                    .collect(),
            ),
            None => Located::None,
        })
    }
    fn calls(
        &self,
        seed: &[String],
        direction: Direction,
        _depth: i64,
        _tier_floor: &str,
    ) -> Result<CallGraph, Error> {
        let other = |(caller, callee): &(String, String)| match direction {
            Direction::Up if seed.contains(callee) => Some(caller.clone()),
            Direction::Down if seed.contains(caller) => Some(callee.clone()),
            _ => None,
        };
        // The walk holds its seed at layer 0 and the seed's direct neighbours at layer 1.
        let node = |id: &String| self.nodes.iter().find(|n| &n.id == id).cloned();
        let layered = |layer| {
            move |node| CallNode {
                node,
                layer,
                frontier: None,
            }
        };
        let nodes = seed
            .iter()
            .filter_map(node)
            .map(layered(0))
            .chain(
                self.calls
                    .iter()
                    .filter_map(other)
                    .filter_map(|id| node(&id))
                    .map(layered(1)),
            )
            .collect();
        Ok(CallGraph {
            nodes,
            ..CallGraph::default()
        })
    }
    fn nodes_of_kind(&self, kind: &str) -> Result<Vec<Node>, Error> {
        Ok(self
            .nodes
            .iter()
            .filter(|n| n.kind == kind)
            .cloned()
            .collect())
    }
    fn whole(&self) -> Result<Graph, Error> {
        Ok(Graph {
            nodes: self.nodes.clone(),
            edges: Vec::new(),
        })
    }
    fn hidden_tests(&self) -> Result<Vec<Node>, Error> {
        Ok(self.hidden_tests.clone())
    }
    fn doc(&self, node: &Node) -> Option<String> {
        self.docs.get(&node.id).cloned()
    }
    fn referrers(&self, id: &str, _tests: Tests) -> Vec<Referrer> {
        self.referrers.get(id).cloned().unwrap_or_default()
    }
    fn stamp_label(&self) -> Label {
        held_label()
    }
}

/// The code entity `<file>::<name>`, a function at `line`.
#[cfg(feature = "symbols")]
fn entity(file: &str, name: &str, line: u32) -> Node {
    let attrs = [
        ("name", name),
        ("kind", "function"),
        ("line", &line.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    Node {
        id: format!("{file}::{name}"),
        kind: KIND_CODE_ENTITY.to_string(),
        attrs,
    }
}

/// A decision record summarised as `summary`.
fn decision(id: &str, summary: &str) -> Node {
    Node {
        id: id.to_string(),
        kind: KIND_DECISION.to_string(),
        attrs: [("summary".to_string(), summary.to_string())].into(),
    }
}

/// A fresh tree holding `files`.
fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, body) in files {
        write(dir.path(), path, body);
    }
    dir
}

fn write(root: &Path, path: &str, body: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn terms(list: &[&str]) -> Vec<String> {
    list.iter().map(|t| t.to_string()).collect()
}

/// The lines of `reply`'s `section` (`graph`, `text` or `prose`), its heading excluded.
fn section<'a>(reply: &'a str, section: &str) -> &'a str {
    let start = reply
        .find(&format!("## {section}\n"))
        .unwrap_or_else(|| panic!("no {section} section in:\n{reply}"));
    let body = &reply[start + section.len() + 4..];
    body.find("\n## ").map_or(body, |end| &body[..end])
}

/// The graph [`section`] of a reply to the one term `term`, which matched one entity exactly under
/// [`held_label`]: its block the site line `site`, then `tail`.
fn one_entity_section(term: &str, site: &str, tail: &str) -> String {
    format!(
        "{}\n{}\n\n### {term}\nexact match: 1 entity\n- {site}\n{tail}",
        held_label(),
        budget::GRAPH_FILTERED
    )
}

// --- the word rule -------------------------------------------------------------------------

fn words_are(term: &str, expected: &[&str]) {
    assert_eq!(words(term), expected, "the words of {term:?}");
    #[cfg(feature = "symbols")]
    assert_eq!(normalise(term), expected.concat(), "{term:?} normalised");
}

crate::test_cases! {
    snake_case_splits_at_underscores: words_are("apply_damage", &["apply", "damage"]);
    camel_case_splits_at_case_boundaries: words_are("applyDamage", &["apply", "damage"]);
    pascal_case_splits_at_case_boundaries: words_are("ApplyDamage", &["apply", "damage"]);
    kebab_case_splits_at_hyphens: words_are("apply-damage", &["apply", "damage"]);
    screaming_case_splits_at_underscores: words_are("APPLY_DAMAGE", &["apply", "damage"]);
    an_acronym_ends_before_the_next_word: words_are("HTTPServer", &["http", "server"]);
    a_digit_ends_before_an_uppercase_letter: words_are("utf8Decode", &["utf8", "decode"]);
    a_path_splits_at_every_separator: words_are("a.rs::Foo", &["a", "rs", "foo"]);
}

// --- name resolution -----------------------------------------------------------------------

#[cfg(feature = "symbols")]
fn resolves(term: &str, expected: super::names::Resolved) {
    use super::names::{Held, Names};
    let entities = [
        entity("a.rs", "apply_damage", 3),
        entity("b.rs", "HttpServer", 7),
        entity("c.rs", "parse_config", 1),
        entity("c.rs", "parse_args", 5),
        entity("d.rs", "render", 9),
        entity("e.rs", "go", 2),
        entity("f.rs", "load_state", 4),
        entity("g.rs", "LoadState", 6),
        entity("h.rs", "load_state", 8),
    ];
    let name = |n: &Node| n.attrs["name"].clone();
    let names = Names::build(entities.iter().map(name));
    let read = |wanted: &str| {
        Ok(entities
            .iter()
            .filter(|n| name(n) == wanted)
            .map(|n| n.id.clone())
            .collect())
    };
    let resolved = names.resolve(term, &mut Held::new(&read)).unwrap();
    assert_eq!(resolved, expected, "the term {term:?}");
}

#[cfg(feature = "symbols")]
fn found(tier: super::names::Tier, ids: &[&str]) -> super::names::Resolved {
    super::names::Resolved::Found {
        tier,
        ids: ids.iter().map(|id| id.to_string()).collect(),
    }
}

#[cfg(feature = "symbols")]
crate::test_cases! {
    a_bare_name_resolves_exactly: resolves("apply_damage", found(super::names::Tier::Exact, &["a.rs::apply_damage"]));
    a_full_id_resolves_exactly: resolves("a.rs::apply_damage", found(super::names::Tier::Exact, &["a.rs::apply_damage"]));
    a_camel_variant_resolves_as_a_variant: resolves("applyDamage", found(super::names::Tier::Variant, &["a.rs::apply_damage"]));
    a_snake_variant_of_a_pascal_name_resolves_as_a_variant: resolves("http_server", found(super::names::Tier::Variant, &["b.rs::HttpServer"]));
    a_kebab_variant_resolves_as_a_variant: resolves("apply-damage", found(super::names::Tier::Variant, &["a.rs::apply_damage"]));
    a_prefix_resolves_by_prefix: resolves("parse_conf", found(super::names::Tier::Prefix, &["c.rs::parse_config"]));
    a_prefix_reaches_every_name_it_begins: resolves("parse", found(super::names::Tier::Prefix, &["c.rs::parse_args", "c.rs::parse_config"]));
    a_misspelling_resolves_fuzzily: resolves("rendr", found(super::names::Tier::Fuzzy, &["d.rs::render"]));
    a_two_letter_term_allows_no_edit: resolves("gx", super::names::Resolved::Missing { nearest: vec!["go".into()] });
    a_four_letter_term_allows_one_edit_not_two: resolves("rndr", super::names::Resolved::Missing { nearest: vec!["render".into()] });
    a_long_term_allows_two_edits: resolves("aply_damag", found(super::names::Tier::Fuzzy, &["a.rs::apply_damage"]));
    a_missing_name_names_every_name_sharing_its_longest_prefix: resolves("parse_zzzz", super::names::Resolved::Missing { nearest: vec!["parse_args".into(), "parse_config".into()] });
    a_longer_misspelling_resolves_fuzzily: resolves("aply_damage", found(super::names::Tier::Fuzzy, &["a.rs::apply_damage"]));
    a_missing_name_names_its_nearest: resolves("apple", super::names::Resolved::Missing { nearest: vec!["apply_damage".into()] });
    a_name_near_nothing_names_none: resolves("zzz", super::names::Resolved::Missing { nearest: vec![] });
    names_sharing_a_normalised_form_resolve_together_each_entity_once: resolves("load_state", found(super::names::Tier::Exact, &["f.rs::load_state", "g.rs::LoadState", "h.rs::load_state"]));
}

// --- the text half -------------------------------------------------------------------------

/// The tree source of the directory at `root`, which has no git.
fn on_disk(root: &Path) -> Box<dyn TreeSource + Send + Sync> {
    Box::new(DirTreeSource::new(root))
}

/// The files a directory's tree source lists at `root` for a text scan.
fn tree_listing(root: &Path) -> Vec<String> {
    on_disk(root).text_files(root).unwrap()
}

/// A scan's answer of `terms`, with no file it could not search whole.
fn scanned(terms: Vec<TermText>) -> Scanned {
    Scanned {
        terms,
        binary: 0,
        unreadable: 0,
    }
}

/// The (file, line) of each of `found`'s hits.
fn hit_lines(found: &TermText) -> Vec<(String, u64)> {
    found
        .hits
        .iter()
        .map(|h| (h.file.clone(), h.line))
        .collect()
}

/// The text scan of a tree holding `files`, over the files its directory source lists, for
/// `terms`: each term's (file, line) hits and match count.
fn scans(files: &[(&str, &str)], terms: &[&str], expected: &[(&[(&str, u64)], usize)]) {
    let dir = tree(files);
    let found = text::scan(dir.path(), &tree_listing(dir.path()), terms).unwrap();
    let got: Vec<(Vec<(String, u64)>, usize)> = found
        .terms
        .iter()
        .map(|t| (hit_lines(t), t.matched))
        .collect();
    let want: Vec<(Vec<(String, u64)>, usize)> = expected
        .iter()
        .map(|(hits, n)| (hits.iter().map(|(f, l)| (f.to_string(), *l)).collect(), *n))
        .collect();
    assert_eq!(got, want, "the scan of {files:?} for {terms:?}");
}

crate::test_cases! {
    a_lowercase_term_matches_any_case: scans(
        &[("a.rs", "Alpha\nalpha\nbeta\n")], &["alpha"], &[(&[("a.rs", 1), ("a.rs", 2)], 2)]);
    an_uppercase_term_matches_its_case_only: scans(
        &[("a.rs", "Alpha\nalpha\n")], &["Alpha"], &[(&[("a.rs", 1)], 1)]);
    a_term_is_literal_not_a_pattern: scans(
        &[("a.rs", "a.b\naxb\n")], &["a.b"], &[(&[("a.rs", 1)], 1)]);
    each_term_is_answered_in_order: scans(
        &[("a.rs", "one\ntwo\n")], &["two", "one"], &[(&[("a.rs", 2)], 1), (&[("a.rs", 1)], 1)]);
    an_ignored_file_is_not_scanned: scans(
        &[(".gitignore", "out/\n"), ("out/x.rs", "alpha\n"), ("a.rs", "alpha\n")], &["alpha"], &[(&[("a.rs", 1)], 1)]);
    a_file_keeps_its_first_five_lines_and_counts_every_match: scans(
        &[("a.rs", &"alpha\n".repeat(7))], &["alpha"],
        &[(&[("a.rs", 1), ("a.rs", 2), ("a.rs", 3), ("a.rs", 4), ("a.rs", 5)], 7)]);
}

/// A term keeps at most [`TEXT_TOTAL`] lines across the files it matches in, every match counted.
#[test]
fn a_term_keeps_at_most_the_total_lines_across_its_files() {
    let files: Vec<(String, String)> = (0..TEXT_TOTAL / 5 + 1)
        .map(|i| (format!("f{i:02}.rs"), "alpha\n".repeat(5)))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, b)| (f.as_str(), b.as_str()))
        .collect();
    let dir = tree(&refs);
    let found = text::scan(dir.path(), &tree_listing(dir.path()), &["alpha"]).unwrap();
    assert_eq!(found.terms[0].hits.len(), TEXT_TOTAL);
    assert_eq!(found.terms[0].matched, TEXT_TOTAL + 5);
}

/// A scan row: the listing handed to the scan, the terms, the first term's (file, line) hits, the
/// binary and unreadable counts, and the text section's line after its scope line.
type ListingRow<'a> = (
    &'a [&'a str],
    &'a [&'a str],
    &'a [(&'a str, u64)],
    usize,
    usize,
    &'a str,
);

/// The text scan reads the listing it is handed, in its order, and no other file, and counts the
/// listed files it cannot search whole: over a root holding `a.rs` and `left.rs`, each with
/// `alpha`, `b.bin` holding `alpha` then a NUL byte, `u16.txt` holding `alpha` as UTF-16LE text
/// after its byte-order mark, a directory `d`, and on Unix a symlink `ln` to a directory outside
/// the root whose `f.rs` holds `alpha`, a listing answers the lines of `a.rs`, `left.rs` and
/// `u16.txt` it names, in its own order. A listed path no file holds and one under the regular
/// file `a.rs` left the tree after the listing, and one behind a symlinked directory is read
/// through no symlink: each is passed over uncounted and the scan does not fail. `b.bin` answers
/// no line and counts binary once whatever the number of terms, `d` counts unreadable, each count
/// stands alone, and the text section states both counts on the line after its scope line only
/// when one is nonzero.
#[test]
fn a_scan_reads_the_listed_files_alone() {
    let dir = tree(&[
        ("a.rs", "alpha\n"),
        ("left.rs", "alpha\n"),
        ("b.bin", "alpha\0"),
    ]);
    std::fs::write(dir.path().join("u16.txt"), utf16le_with_bom("alpha\n")).unwrap();
    std::fs::create_dir(dir.path().join("d")).unwrap();
    #[cfg(unix)]
    let outside = tree(&[("f.rs", "alpha\n")]);
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), dir.path().join("ln")).unwrap();
    let (binary_alone, unreadable_alone) = (skip_line(1, 0), skip_line(0, 1));
    let two_terms: &[&str] = &["alpha", "Alpha"];
    // (the listing, the terms, the first term's (file, line) hits, binary, unreadable, the line
    // after the scope line)
    let rows: &[ListingRow] = &[
        (&["a.rs"], &["alpha"], &[("a.rs", 1)], 0, 0, ""),
        (
            &["left.rs", "a.rs"],
            &["alpha"],
            &[("left.rs", 1), ("a.rs", 1)],
            0,
            0,
            "",
        ),
        (&["a.rs", "gone.rs"], &["alpha"], &[("a.rs", 1)], 0, 0, ""),
        (&["a.rs", "a.rs/x"], &["alpha"], &[("a.rs", 1)], 0, 0, ""),
        #[cfg(unix)]
        (&["a.rs", "ln/f.rs"], &["alpha"], &[("a.rs", 1)], 0, 0, ""),
        (
            &["a.rs", "b.bin", "d", "gone.rs", "u16.txt"],
            &["alpha"],
            &[("a.rs", 1), ("u16.txt", 1)],
            1,
            1,
            "not searched whole: 1 binary (the search stopped at a NUL byte), 1 unreadable",
        ),
        (&["b.bin"], two_terms, &[], 1, 0, binary_alone.as_str()),
        (&["d"], two_terms, &[], 0, 1, unreadable_alone.as_str()),
    ];
    for (listing, terms, hits, binary, unreadable, skip) in rows {
        let files: Vec<String> = listing.iter().map(|f| f.to_string()).collect();
        let found = text::scan(dir.path(), &files, terms).unwrap();
        let want: Vec<(String, u64)> = hits.iter().map(|(f, l)| (f.to_string(), *l)).collect();
        assert_eq!(
            (
                hit_lines(&found.terms[0]),
                found.terms[0].matched,
                found.binary,
                found.unreadable
            ),
            (want, hits.len(), *binary, *unreadable),
            "the scan of {listing:?} for {terms:?}"
        );
        let reply = budget::reply(terms, Err("x".into()), Ok(found), Err("x".into()));
        assert_eq!(
            section(&reply, "text").lines().nth(1),
            Some(*skip),
            "the text section's line after its scope line for {listing:?}"
        );
    }
}

// --- the prose half ------------------------------------------------------------------------

/// The (kind, place) of each ranked hit.
fn ranked_places(ranked: &Ranked) -> Vec<(String, String)> {
    ranked
        .hits
        .iter()
        .map(|h| (h.kind.clone(), h.place.clone()))
        .collect()
}

/// A prose index over a tree holding `before` ranks `term` to `first`; after `edit` (path, new
/// body, or `None` to remove the file) it ranks it to `then`, from the tree's new bytes.
fn reranks(
    before: &[(&str, &str)],
    term: &str,
    first: &[(&str, &str)],
    edit: (&str, Option<&str>),
    then: &[(&str, &str)],
) {
    let dir = tree(before);
    let mut index = ProseIndex::default();
    let owned = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(k, p)| (k.to_string(), p.to_string()))
            .collect()
    };
    let ranked = index.rank(dir.path(), &[term], Ok(Vec::new())).unwrap();
    assert_eq!(ranked_places(&ranked), owned(first), "before the edit");
    match edit {
        (path, Some(body)) => write(dir.path(), path, body),
        (path, None) => std::fs::remove_file(dir.path().join(path)).unwrap(),
    }
    let ranked = index.rank(dir.path(), &[term], Ok(Vec::new())).unwrap();
    assert_eq!(ranked_places(&ranked), owned(then), "after the edit");
}

crate::test_cases! {
    a_changed_prose_file_is_ranked_from_its_new_text: reranks(
        &[("docs/a.md", "# Intro\nnothing here\n")], "gizmo", &[],
        ("docs/a.md", Some("# Intro\nthe gizmo spins\n")), &[("doc", "docs/a.md:1")]);
    an_added_prose_file_is_ranked: reranks(
        &[("docs/a.md", "# Intro\nnothing\n")], "gizmo", &[],
        ("specs/s.md", Some("# Spec\n\n## Gizmo\nwhy\n")), &[("spec", "specs/s.md:3")]);
    a_removed_prose_file_leaves_the_ranking: reranks(
        &[("docs/a.md", "# Intro\nthe gizmo\n")], "gizmo", &[("doc", "docs/a.md:1")],
        ("docs/a.md", None), &[]);
    a_specs_done_when_items_rank_as_criteria: reranks(
        &[("docs/a.md", "# A\n")], "gizmo", &[],
        ("specs/s.md", Some("# S\n\n## Done when\n\n- [ ] the gizmo spins\n- [ ] other\n")),
        &[("criterion", "specs/s.md:5")]);
    a_code_file_is_not_prose: reranks(
        &[("a.rs", "// gizmo\n")], "gizmo", &[],
        ("skills/x/SKILL.md", Some("# Skill\nuse the gizmo\n")), &[("skill", "skills/x/SKILL.md:1")]);
}

/// A tree holding `files` ranks `term` to the (kind, place) hits `expected`, the first hit's
/// snippet being `snippet`.
fn ranks(files: &[(&str, &str)], term: &str, expected: &[(&str, &str)], snippet: &str) {
    let dir = tree(files);
    let ranked = ProseIndex::default()
        .rank(dir.path(), &[term], Ok(Vec::new()))
        .unwrap();
    let want: Vec<(String, String)> = expected
        .iter()
        .map(|(k, p)| (k.to_string(), p.to_string()))
        .collect();
    assert_eq!(ranked_places(&ranked), want, "{files:?}");
    assert_eq!(
        ranked.hits.first().map(|h| h.snippet.as_str()),
        Some(snippet),
        "{files:?}"
    );
}

crate::test_cases! {
    a_heading_inside_backtick_fences_starts_no_section: ranks(
        &[("docs/a.md", "# Intro\n```\n# gizmo\n```\n")], "gizmo",
        &[("doc", "docs/a.md:1")], "``` # gizmo");
    a_heading_inside_tilde_fences_starts_no_section: ranks(
        &[("docs/a.md", "# Intro\n~~~\n# gizmo\n~~~\n")], "gizmo",
        &[("doc", "docs/a.md:1")], "~~~ # gizmo");
    the_text_before_the_first_heading_is_a_section: ranks(
        &[("docs/a.md", "the gizmo first\n# Other\nnothing\n")], "gizmo",
        &[("doc", "docs/a.md:1")], "the gizmo first");
    a_snippet_is_one_line_its_whitespace_collapsed: ranks(
        &[("docs/a.md", "# Intro\nthe   gizmo\n   spins\n")], "gizmo",
        &[("doc", "docs/a.md:1")], "the gizmo spins");
}

/// The graph's records rank as prose, and records left out are said to be.
#[test]
fn records_rank_as_prose_and_a_left_out_record_set_is_stated() {
    let dir = tree(&[("docs/a.md", "# A\n")]);
    let mut index = ProseIndex::default();
    let ranked = index
        .rank(
            dir.path(),
            &["gizmo"],
            Ok(vec![decision("d1", "keep the gizmo in memory")]),
        )
        .unwrap();
    assert_eq!(
        ranked_places(&ranked),
        vec![("decision".to_string(), "d1".to_string())]
    );
    let ranked = index
        .rank(dir.path(), &["gizmo"], Err("the graph is away".to_string()))
        .unwrap();
    assert_eq!(
        ranked.records_left_out.as_deref(),
        Some("the graph is away")
    );
    assert!(
        ranked.hits.is_empty(),
        "a record held is not ranked while its graph cannot be read"
    );
}

/// Sections that score alike rank in the order their sources were read, however the index
/// spreads them over its segments: the ranking is a total order, the score and then the order
/// read, so one tree and one log always rank to one list.
#[test]
fn sections_that_score_alike_rank_in_the_order_their_sources_were_read() {
    let dir = tree(&[("docs/a.md", "# A\n")]);
    let ids: Vec<String> = (0..4 * PROSE_TOP)
        .rev()
        .map(|i| format!("d{i:02}"))
        .collect();
    let records: Vec<Node> = (ids.iter())
        .map(|id| decision(id, "keep the gizmo in memory"))
        .collect();
    let first_read: Vec<(String, String)> = (ids.iter().take(PROSE_TOP))
        .map(|id| (KIND_DECISION.to_string(), id.clone()))
        .collect();
    for _ in 0..20 {
        let ranked = ProseIndex::default()
            .rank(dir.path(), &["gizmo"], Ok(records.clone()))
            .unwrap();
        assert_eq!(ranked_places(&ranked), first_read);
    }
}

/// A held index ranks ties as a fresh one does, whatever it held before: GIVEN one index
/// refreshed over a log, WHEN it is refreshed again over the log with a source added or changed,
/// THEN its ranking equals a fresh index's over that second log, the tie order hanging on each
/// source's place in the log it was last given and never on when the index first read it.
#[test]
fn a_held_index_ranks_ties_as_a_fresh_index_over_the_same_sources() {
    let dir = tree(&[("docs/a.md", "# A\n")]);
    let tie = "keep the gizmo in memory";
    let log = |first: &[(&str, &str)]| -> Vec<Node> {
        let rest = (0..3 * PROSE_TOP).rev().map(|i| format!("d{i:02}"));
        (first.iter())
            .map(|(id, text)| decision(id, text))
            .chain(rest.map(|id| decision(&id, tie)))
            .collect()
    };
    // (row, the log first read, the log read after it)
    let rows: [(&str, Vec<Node>, Vec<Node>); 3] = [
        ("the same log again", log(&[]), log(&[])),
        (
            "a source added before every tie held",
            log(&[]),
            log(&[("added", tie)]),
        ),
        (
            "a source changed to tie",
            log(&[("changed", "nothing to find")]),
            log(&[("changed", tie)]),
        ),
    ];
    for (row, first, then) in rows {
        let mut held = ProseIndex::default();
        held.rank(dir.path(), &["gizmo"], Ok(first)).unwrap();
        let held = held.rank(dir.path(), &["gizmo"], Ok(then.clone())).unwrap();
        let fresh = ProseIndex::default()
            .rank(dir.path(), &["gizmo"], Ok(then))
            .unwrap();
        assert_eq!(ranked_places(&held), ranked_places(&fresh), "{row}");
    }
}

// --- the whole lookup ----------------------------------------------------------------------

/// A tree whose `kept.rs` is unchanged since the graph's tree, `edited.rs` was edited since and
/// `gone.rs` deleted since, and whose `added.rs` is new since; each defines a `widget_*`
/// function, and `kept.rs`'s `widget_kept` is called by `edited.rs`'s `widget_edited`, renamed
/// `widget_renamed` in the tree. Beside it the record half, and the code half the graph is read
/// through: the graph's tree overlaid with the files the tree differs in.
#[cfg(feature = "symbols")]
fn diverged() -> (
    tempfile::TempDir,
    rigger_domain::composed::Indexed,
    rigger_store::code::Overlay,
) {
    use rigger_domain::code_facts::{Def, FileFacts, Mention, MentionKind};
    let dir = tree(&[
        ("kept.rs", "fn widget_kept() {}\n"),
        ("edited.rs", "fn widget_renamed() { widget_kept() }\n"),
        ("added.rs", "fn widget_added() {}\n"),
    ]);
    let def = |name: &str| Def {
        local: name.to_string(),
        leaf: name.to_string(),
        kind: "function".to_string(),
        line: 1,
        end_line: 1,
        parent: None,
        test: false,
        doc: None,
    };
    let file = |path: &str, name: &str, mentions: Vec<Mention>| FileFacts {
        path: path.to_string(),
        lang: "rust".to_string(),
        defs: vec![def(name)],
        mentions,
        ..FileFacts::default()
    };
    // The tree the store holds: `edited.rs` then called `widget_kept` from `widget_edited`, and
    // `gone.rs` still stood. The worktree's `edited.rs` calls it from `widget_renamed`.
    let calls_kept = Mention {
        enclosing: Some(0),
        name: "widget_kept".to_string(),
        leaf: "widget_kept".to_string(),
        kind: MentionKind::Call,
        line: 1,
        test: false,
    };
    let stamp = rigger_domain::code_facts::Stamp {
        tip: rigger_domain::code_facts::Tip {
            head: "main".to_string(),
            commit: Some("c1".to_string()),
            tree: "t1".to_string(),
        },
        fingerprint: 0,
        seq: 0,
    };
    let view = rigger_domain::code_view::FactsView::new(
        stamp,
        vec![
            file("edited.rs", "widget_edited", vec![calls_kept.clone()]),
            file("gone.rs", "widget_gone", Vec::new()),
            file("kept.rs", "widget_kept", Vec::new()),
        ],
    );
    let records = rigger_domain::composed::Indexed::new(Graph::default(), Vec::new());
    let diff = rigger_domain::code_view::WorktreeDiff {
        modified: vec!["edited.rs".to_string()],
        deleted: vec!["gone.rs".to_string()],
        untracked: vec!["added.rs".to_string()],
    };
    let changed = vec![
        file("added.rs", "widget_added", Vec::new()),
        file("edited.rs", "widget_renamed", vec![calls_kept]),
    ];
    let overlay = rigger_store::code::Overlay::new(Box::new(view), &diff, changed);
    (dir, records, overlay)
}

/// The record half `records` composed over the code half `view`, which describes the worktree
/// as `compared` says.
#[cfg(feature = "symbols")]
fn composed<'g>(
    records: &'g rigger_domain::composed::Indexed,
    view: &'g dyn rigger_domain::code_view::CodeView,
    compared: Compared,
) -> rigger_domain::composed::Composed<'g> {
    let honesty = rigger_domain::composed::Honesty {
        worktree: "W".to_string(),
        compared,
        behind: None,
    };
    rigger_domain::composed::Composed::new(records, view, Default::default(), honesty).unwrap()
}

/// One overlaid case: the term, the entity lines the graph half shows, what else the graph half
/// says, and what the text half says.
#[cfg(feature = "symbols")]
type OverlaidCase<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a [&'a str]);

/// A file changed, deleted or added in the caller's tree is answered from the tree by both
/// halves: the graph half, under a label naming the tree and the files taken from it, shows
/// what the tree defines and nothing it no longer holds, as the text half does; an unchanged
/// file's hit is kept.
#[cfg(feature = "symbols")]
#[test]
fn a_file_changed_deleted_or_added_is_answered_from_the_tree_by_both_halves() {
    let (dir, records, view) = diverged();
    let lookup = TreeLookup::new(dir.path(), on_disk(dir.path()));
    let cases: [OverlaidCase; 5] = [
        (
            "widget_kept",
            &["kept.rs:1 kept.rs::widget_kept (function)"],
            &[],
            &["kept.rs:1:", "edited.rs:1:"],
        ),
        (
            "widget_edited",
            &[],
            &["no entity named widget_edited"],
            &["no line of your tree holds widget_edited"],
        ),
        (
            "widget_renamed",
            &["edited.rs:1 edited.rs::widget_renamed (function)"],
            &[],
            &["edited.rs:1: fn widget_renamed() { widget_kept() }"],
        ),
        (
            "widget_gone",
            &[],
            &["no entity named widget_gone"],
            &["no line of your tree holds widget_gone"],
        ),
        (
            "widget_added",
            &["added.rs:1 added.rs::widget_added (function)"],
            &[],
            &["added.rs:1: fn widget_added() {}"],
        ),
    ];
    for (term, shown, graph_says, text_says) in cases {
        let graph = composed(&records, &view, Compared::Overlaid(3));
        let reply = lookup
            .lookup(&terms(&[term]), Ok(&graph), Tests::Exclude)
            .unwrap();
        let graph_part = section(&reply, "graph");
        let label = graph.stamp_label();
        assert!(
            label.to_string() == "describes W (c1 + 3 files); groupings describe c1"
                && graph_part.starts_with(&format!("{label}\n")),
            "{term}: the graph half heads with the label naming the tree it describes:\n{reply}"
        );
        for line in shown.iter().chain(graph_says) {
            assert!(
                graph_part.contains(line),
                "{term}: the graph half says {line:?}:\n{reply}"
            );
        }
        if shown.is_empty() {
            assert!(
                !graph_part.contains("\n- "),
                "{term}: the graph half shows no entity:\n{reply}"
            );
        }
        for line in text_says {
            assert!(
                section(&reply, "text").contains(line),
                "{term}: the text half says {line:?}:\n{reply}"
            );
        }
    }
}

/// A multi-term lookup groups every section's answers by term, in the order given.
#[cfg(feature = "symbols")]
#[test]
fn a_multi_term_lookup_groups_each_section_per_term() {
    let (dir, records, view) = diverged();
    let graph = composed(&records, &view, Compared::Overlaid(3));
    let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
        .lookup(
            &terms(&["widget_kept", "widget_added", "widget_kept"]),
            Ok(&graph),
            Tests::Exclude,
        )
        .unwrap();
    for part in ["graph", "text"] {
        let body = section(&reply, part);
        let kept = body.find("### widget_kept\n").expect("widget_kept group");
        let added = body.find("### widget_added\n").expect("widget_added group");
        assert!(
            kept < added,
            "{part}: the groups follow the terms' order:\n{reply}"
        );
        assert_eq!(
            body.matches("### widget_kept\n").count(),
            1,
            "a repeated term is answered once"
        );
    }
}

/// A tree whose names reach every tier: `widget` and the first fifty `item_` names are defined
/// only in `src/edited.rs`, so under a worktree that cannot be compared a term reaching them
/// reaches only withheld entities and falls to the next tier; the three hundred and fifty `item_`
/// names exceed what a prefix gathers. `tests/` holds test entities, one named as a product entity
/// is. The record half holds one code entity of its own, which is never withheld.
#[cfg(feature = "symbols")]
fn named_tree() -> (
    rigger_domain::composed::Indexed,
    rigger_domain::code_view::FactsView,
) {
    use rigger_domain::code_facts::{Def, FileFacts, Mention, MentionKind, Scope, Stamp, Tip};
    let def = |name: &str| Def {
        local: name.to_string(),
        leaf: name.to_string(),
        kind: "function".to_string(),
        line: 1,
        end_line: 1,
        parent: None,
        test: false,
        doc: None,
    };
    let call = |from: u32, to: &str| Mention {
        enclosing: Some(from),
        name: to.to_string(),
        leaf: to.to_string(),
        kind: MentionKind::Call,
        line: 1,
        test: false,
    };
    let file = |path: &str, scope: Scope, names: &[&str], mentions: Vec<Mention>| FileFacts {
        path: path.to_string(),
        lang: "rust".to_string(),
        scope,
        defs: names.iter().map(|n| def(n)).collect(),
        mentions,
        ..FileFacts::default()
    };
    let items = |range: std::ops::Range<u32>| -> Vec<String> {
        range.map(|i| format!("item_{i:03}")).collect()
    };
    let (withheld_items, kept_items) = (items(0..50), items(50..350));
    fn refs(names: &[String]) -> Vec<&str> {
        names.iter().map(String::as_str).collect()
    }
    let mut edited_names = vec!["widget", "alpha_two", "beta"];
    edited_names.extend(refs(&withheld_items));
    let mut files = vec![
        file(
            "src/edited.rs",
            Scope::Product,
            &edited_names,
            vec![call(1, "alpha_one")],
        ),
        file("src/gen.rs", Scope::Product, &refs(&kept_items), Vec::new()),
        file(
            "src/kept.rs",
            Scope::Product,
            &[
                "alpha_one",
                "beta",
                "Gamma",
                "_",
                "parse_config",
                "parse_args",
                "render",
                "widget_extra",
            ],
            vec![call(0, "beta"), call(0, "missing_fn"), call(2, "render")],
        ),
        file(
            "tests/edited.rs",
            Scope::Test,
            &["beta", "checks_edited"],
            vec![call(1, "beta")],
        ),
        file(
            "tests/t.rs",
            Scope::Test,
            &["beta", "alpha_test", "widget_test"],
            vec![call(1, "alpha_one")],
        ),
    ];
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let stamp = Stamp {
        tip: Tip {
            head: "main".to_string(),
            commit: Some("c1".to_string()),
            tree: "t1".to_string(),
        },
        fingerprint: 0,
        seq: 0,
    };
    let recorded = Graph {
        nodes: vec![entity("records.rs", "recorded_fn", 4)],
        edges: Vec::new(),
    };
    let records = rigger_domain::composed::Indexed::new(recorded, Vec::new());
    (
        records,
        rigger_domain::code_view::FactsView::new(stamp, files),
    )
}

/// A graph answering every read as `0` does, its name reads left to their defaults, which read
/// the whole graph: the answer the lookup gave before it read names near its terms.
#[cfg(feature = "symbols")]
struct Defaults<'g>(&'g dyn ContextGraph);

#[cfg(feature = "symbols")]
impl ContextGraph for Defaults<'_> {
    fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, Error> {
        self.0.subgraph(seed, depth)
    }
    fn calls(
        &self,
        seed: &[String],
        direction: Direction,
        depth: i64,
        tier_floor: &str,
    ) -> Result<CallGraph, Error> {
        self.0.calls(seed, direction, depth, tier_floor)
    }
    fn resolve(&self, mention: &str) -> Result<Option<String>, Error> {
        self.0.resolve(mention)
    }
    fn locate(&self, entity: &str) -> Result<Located, Error> {
        self.0.locate(entity)
    }
    fn nodes_of_kind(&self, kind: &str) -> Result<Vec<Node>, Error> {
        self.0.nodes_of_kind(kind)
    }
    fn whole(&self) -> Result<Graph, Error> {
        self.0.whole()
    }
    fn hidden_tests(&self) -> Result<Vec<Node>, Error> {
        self.0.hidden_tests()
    }
    fn doc(&self, node: &Node) -> Option<String> {
        self.0.doc(node)
    }
    fn referrers(&self, id: &str, tests: Tests) -> Vec<Referrer> {
        self.0.referrers(id, tests)
    }
    fn stamp_label(&self) -> Label {
        self.0.stamp_label()
    }
}

/// The terms of [`named_tree`] every tier, withheld hit and test hit is reached by.
#[cfg(feature = "symbols")]
const NAMED_TERMS: [&str; 22] = [
    "alpha",
    "alpha_one",
    "AlphaOne",
    "beta",
    "Gamma",
    "gamma",
    "widget",
    "widgit",
    "item",
    "item_0",
    "item_05",
    "rendr",
    "parse",
    "src/kept.rs::beta",
    "src/kept.rs::%missing_fn",
    "src/edited.rs::widget",
    "missing_fn",
    "recorded_fn",
    "_",
    "zzz",
    "alpha_test",
    "checks_edited",
];

/// THE LOOKUP READS NEAR ITS TERMS: under every filter, a view that describes the worktree and
/// one whose worktree cannot be compared, the graph half read near its terms answers every term,
/// and counts its test hits, as it did reading the whole graph. The terms reach each tier, a best
/// tier whose every hit is withheld (which falls to the next), the nearest names of a missing
/// term (never a withheld one), an id, a placeholder, a record-half entity, and test hits.
#[cfg(feature = "symbols")]
#[test]
fn the_graph_half_read_near_its_terms_answers_as_the_whole_graph_does() {
    use rigger_domain::code_view::{Compared, Tests, ViewFilter};
    use rigger_domain::composed::{Composed, Honesty};
    let (records, view) = named_tree();
    let honesty = |compared: Compared| Honesty {
        worktree: "W".to_string(),
        compared,
        behind: None,
    };
    for compared in [Compared::Overlaid(2), Compared::Uncomparable] {
        for tests in [Tests::Exclude, Tests::Include, Tests::Only] {
            let filter = ViewFilter { tests };
            let whole = Composed::new(&records, &view, filter, honesty(compared)).unwrap();
            let near = Composed::near(&records, &view, filter, honesty(compared), None).unwrap();
            let want = super::graph::answer(&NAMED_TERMS, &Defaults(&whole), tests).unwrap();
            let got = super::graph::answer(&NAMED_TERMS, &near, tests).unwrap();
            let at = format!("{tests:?} {compared:?}");
            for (i, term) in NAMED_TERMS.iter().enumerate() {
                assert_eq!(got.terms[i], want.terms[i], "{at} {term}");
            }
            assert_eq!(got.test_hits, want.test_hits, "{at}");
            if tests == Tests::Exclude {
                pinned(&got, compared);
            }
        }
    }
}

/// A view that records every file it is asked for.
#[cfg(feature = "symbols")]
struct Counting {
    view: rigger_domain::code_view::FactsView,
    read: std::sync::Mutex<Vec<String>>,
}

#[cfg(feature = "symbols")]
impl rigger_domain::code_view::CodeView for Counting {
    fn stamp(&self) -> &rigger_domain::code_facts::Stamp {
        self.view.stamp()
    }
    fn files(&self) -> Box<dyn Iterator<Item = rigger_domain::code_view::FileRef<'_>> + '_> {
        self.view.files()
    }
    fn file(
        &self,
        path: &str,
    ) -> Option<std::borrow::Cow<'_, rigger_domain::code_facts::FileFacts>> {
        self.read.lock().unwrap().push(path.to_string());
        self.view.file(path)
    }
    fn defs_named(
        &self,
        leaf: &str,
    ) -> Box<dyn Iterator<Item = rigger_domain::code_view::DefRef<'_>> + '_> {
        self.view.defs_named(leaf)
    }
    fn mentions_named(
        &self,
        leaf: &str,
    ) -> Box<dyn Iterator<Item = rigger_domain::code_view::MentionRef<'_>> + '_> {
        self.view.mentions_named(leaf)
    }
    fn groupings(&self) -> &rigger_domain::code_view::Groupings {
        self.view.groupings()
    }
    fn def_leaves(&self) -> Vec<String> {
        self.view.def_leaves()
    }
}

/// THE LOOKUP NEVER READS THE WHOLE GRAPH: each row looks terms up over a neighbourhood, counted
/// from before the graph is opened, and says whether `src/gen.rs`, which no term names, is read.
/// The lookup reads it only when its name reads fall to their whole-graph defaults.
#[cfg(feature = "symbols")]
#[test]
fn the_graph_half_reads_no_file_its_terms_do_not_reach() {
    use rigger_domain::code_view::{Compared, ViewFilter};
    use rigger_domain::composed::{Composed, Honesty};
    let terms = [
        "beta",
        "widget",
        "widgit",
        "rendr",
        "AlphaOne",
        "alpha_test",
        "zzz",
    ];
    let cases: [(&str, bool, bool); 2] = [("near", false, false), ("defaults", true, true)];
    for (case, defaults, reads_gen) in cases {
        let (records, view) = named_tree();
        let view = Counting {
            view,
            read: std::sync::Mutex::new(Vec::new()),
        };
        let honesty = Honesty {
            worktree: "W".to_string(),
            compared: Compared::Overlaid(1),
            behind: None,
        };
        let near = Composed::near(&records, &view, ViewFilter::default(), honesty, None).unwrap();
        let graph: &dyn ContextGraph = if defaults { &Defaults(&near) } else { &near };
        super::graph::answer(&terms, graph, Tests::default()).unwrap();
        let read = view.read.lock().unwrap();
        assert_eq!(
            read.iter().any(|f| f == "src/gen.rs"),
            reads_gen,
            "{case}: {read:?}"
        );
    }
}

/// The rows [`the_graph_half_read_near_its_terms_answers_as_the_whole_graph_does`] reaches, read
/// off its answer under the default filter.
#[cfg(feature = "symbols")]
fn pinned(got: &Answered, compared: Compared) {
    let of = |term: &str| &got.terms[NAMED_TERMS.iter().position(|t| *t == term).unwrap()];
    let tier_and_reached = |term: &str| match of(term) {
        TermGraph::Found { tier, reached, .. } => (*tier, *reached),
        TermGraph::Missing { .. } => ("missing", 0),
    };
    let hits = |term: &str| got.test_hits[NAMED_TERMS.iter().position(|t| *t == term).unwrap()];
    let missing = ("missing", 0);
    // Each row: the term, its tier and reach over the view of the worktree, and over a worktree
    // that cannot be compared, which withholds every code entity: only the record half's own
    // entity is found, and a missing term's nearest names are the record half's.
    let rows = [
        ("widget", ("exact", 1), missing),
        // The prefix gathers 256 of the 350 `item_` names.
        ("item", ("prefix", 256), missing),
        ("AlphaOne", ("case or separator variant", 1), missing),
        ("rendr", ("fuzzy", 1), missing),
        ("recorded_fn", ("exact", 1), ("exact", 1)),
        ("src/kept.rs::%missing_fn", ("exact", 1), missing),
        ("widgit", ("fuzzy", 1), missing),
    ];
    let overlaid = compared == Compared::Overlaid(2);
    for (term, over_the_worktree, uncomparable) in rows {
        let want = if overlaid {
            over_the_worktree
        } else {
            uncomparable
        };
        assert_eq!(tier_and_reached(term), want, "{compared:?} {term}");
    }
    let (nearest, test_hits, label) = if overlaid {
        (
            None,
            [2, 1, 1],
            "describes W (c1 + 2 files); groupings describe c1",
        )
    } else {
        (
            Some(vec!["recorded_fn".to_string()]),
            [0, 0, 0],
            "describes c1; W cannot be compared; 363 withheld",
        )
    };
    if let Some(nearest) = nearest {
        let want = TermGraph::Missing { nearest };
        assert_eq!(of("rendr"), &want, "never a withheld name");
    }
    assert_eq!(
        [hits("beta"), hits("alpha_test"), hits("checks_edited")],
        test_hits,
        "{compared:?}: a withheld test hit is not counted"
    );
    assert_eq!(got.label.to_string(), label);
}

/// The reason a caller that could not open its graph hands the lookup in its place.
const UNOPENED: &str = "the context graph could not be opened: disk full";

/// A half that cannot answer states why in its own section and leaves the others answering: a
/// graph that owes its rebuild, or that the caller could not open, is handed to the lookup as the
/// reason there is none, and a tree source that cannot list the tree's files is the text section's
/// reason, while the prose half still ranks.
#[test]
fn a_half_that_cannot_answer_states_why() {
    let dir = tree(&[
        ("a.rs", "fn gizmo() {}\n"),
        ("docs/a.md", "# Gizmo\nthe gizmo\n"),
    ]);
    // (the graph's reason, the tree source, the text section's last line)
    let cases: [(&str, Box<dyn TreeSource + Send + Sync>, &str); 3] = [
        (REBUILD_OWED, on_disk(dir.path()), "docs/a.md:2: the gizmo"),
        (UNOPENED, on_disk(dir.path()), "docs/a.md:2: the gizmo"),
        (
            UNOPENED,
            Box::new(MemSource::default()),
            "not answered: a memory source has no worktree",
        ),
    ];
    for (reason, source, text) in cases {
        let reply = TreeLookup::new(dir.path(), source)
            .lookup(&terms(&["gizmo"]), Err(reason.to_string()), Tests::Exclude)
            .unwrap();
        assert_eq!(
            section(&reply, "graph"),
            format!("not answered: {reason}\n"),
            "the graph section states {reason:?}:\n{reply}"
        );
        assert_eq!(
            section(&reply, "text").lines().last(),
            Some(text),
            "the text section ends {text:?}:\n{reply}"
        );
        assert!(
            section(&reply, "prose").contains("prose:doc docs/a.md:1"),
            "{reply}"
        );
    }
}

/// A build without code extraction states that its graph holds no code entity, and still ranks
/// the graph's records as prose.
#[cfg(not(feature = "symbols"))]
#[test]
fn a_build_without_code_extraction_states_its_graph_holds_no_code() {
    let dir = tree(&[("a.rs", "fn gizmo() {}\n")]);
    let graph = Held {
        nodes: vec![decision("d1", "keep the gizmo")],
        ..Held::default()
    };
    let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
        .lookup(&terms(&["gizmo"]), Ok(&graph), Tests::Exclude)
        .unwrap();
    assert!(
        section(&reply, "graph").starts_with(
            "not answered: this rigger build carries no code extraction (the `symbols` feature)"
        ),
        "{reply}"
    );
    assert!(
        section(&reply, "prose").contains("- prose:decision d1: keep the gizmo\n"),
        "{reply}"
    );
}

/// The whole lookup ranks the graph's records among the tree's prose.
#[test]
fn a_lookup_ranks_the_graphs_records_as_prose() {
    let dir = tree(&[]);
    let graph = Held {
        nodes: vec![decision("d1", "keep the gizmo in memory")],
        ..Held::default()
    };
    let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
        .lookup(&terms(&["gizmo"]), Ok(&graph), Tests::Exclude)
        .unwrap();
    assert!(
        section(&reply, "prose").contains("- prose:decision d1: keep the gizmo in memory\n"),
        "{reply}"
    );
}

/// No term to look up is the one error.
#[test]
fn a_lookup_of_no_term_is_refused() {
    let dir = tree(&[]);
    for list in [&[][..], &["", "  "]] {
        assert!(TreeLookup::new(dir.path(), on_disk(dir.path()))
            .lookup(&terms(list), Err(UNOPENED.to_string()), Tests::Exclude)
            .is_err());
    }
}

// --- the reply budget ----------------------------------------------------------------------

/// The worst case each section can be handed for `n` terms: every term reaching the most entities,
/// each with the longest doc, the most callees and the most referrers under two labels, each
/// marked ambiguous (a block one term's share of the graph section still holds), the most lines
/// kept of the longest length with the largest counts of files not searched whole, and the top
/// prose results at their longest.
fn worst_case(n: usize) -> (Vec<String>, String) {
    let terms: Vec<String> = (0..n)
        .map(|i| format!("term_{i}_{}", "x".repeat(40)))
        .collect();
    let refs: Vec<&str> = terms.iter().map(String::as_str).collect();
    let long = "y".repeat(100);
    let site = |i: usize| Site {
        id: format!("src/{long}/f{i}.rs::{long}"),
        kind: "function".to_string(),
        file: Some((format!("src/{long}/f{i}.rs"), 12)),
        test: false,
    };
    let referrer = |i: usize| ReferrerSite {
        site: site(i),
        ambiguous: true,
    };
    let graph = refs
        .iter()
        .map(|_| TermGraph::Found {
            tier: "exact",
            entities: (0..super::budget::GRAPH_ENTITIES)
                .map(|i| Entity {
                    site: site(i),
                    doc: Some(long.clone()),
                    referrers: vec![
                        ("called by", (0..40).map(referrer).collect()),
                        ("reads", (0..40).map(referrer).collect()),
                    ],
                    callees: (0..40).map(site).collect(),
                })
                .collect(),
            reached: 500,
            unread: 492,
        })
        .collect();
    let text = refs
        .iter()
        .map(|_| TermText {
            hits: (0..TEXT_TOTAL)
                .map(|i| TextHit {
                    file: format!("src/{long}/t{i}.rs"),
                    line: 1,
                    text: long.clone(),
                })
                .collect(),
            matched: 10_000,
        })
        .collect();
    let prose = Ranked {
        hits: (0..super::budget::PROSE_TOP)
            .map(|i| ProseHit {
                kind: "spec".to_string(),
                place: format!("specs/{i}.md:1"),
                title: long.clone(),
                snippet: long.clone(),
            })
            .collect(),
        matched: 900,
        records_left_out: None,
    };
    let text = Scanned {
        terms: text,
        binary: usize::MAX,
        unreadable: usize::MAX,
    };
    let reply = budget::reply(&refs, Ok(answered(graph)), Ok(text), Ok(prose));
    (terms, reply)
}

/// The skip line of [`worst_case`]'s text section, whose counts are both the largest.
fn worst_skip_line() -> String {
    skip_line(usize::MAX, usize::MAX)
}

/// The worst-case reply for `n` terms stays under the limit and states each cut.
fn worst_case_is_bounded(n: usize, cuts: &[&str]) {
    let (_, reply) = worst_case(n);
    assert!(
        reply.chars().count() <= REPLY_LIMIT,
        "{n} terms: {} characters",
        reply.chars().count()
    );
    for cut in cuts {
        assert!(reply.contains(cut), "{n} terms: the reply states {cut:?}");
    }
}

crate::test_cases! {
    one_worst_case_term_is_bounded_with_every_cut_stated: worst_case_is_bounded(1, &[
        "entities dropped to the graph section's size bound",
        "entities not read past the first",
        "(+30 more)",
        "matching lines shown",
        "top 10 of 900 matching sections shown",
        &worst_skip_line(),
    ]);
    eight_worst_case_terms_are_bounded:
        worst_case_is_bounded(8, &["matching lines shown", &worst_skip_line()]);
    two_hundred_terms_are_cut_whole_and_say_so: worst_case_is_bounded(200, &[
        &format!("truncated: the reply reached its {REPLY_LIMIT}-character bound"),
    ]);
}

/// `n` referrers at sites `<prefix>0 (fn)` .. with no file, none ambiguous.
fn sites(prefix: &str, n: usize) -> Vec<ReferrerSite> {
    (0..n)
        .map(|i| ReferrerSite {
            site: Site {
                id: format!("{prefix}{i}"),
                kind: "fn".to_string(),
                file: None,
                test: false,
            },
            ambiguous: false,
        })
        .collect()
}

/// `n` items `<prefix>0<suffix>` .., the first ten joined by `sep`, then ` (+N more)` for the
/// rest: an edge line's expected listing.
fn listed(prefix: &str, suffix: &str, n: usize, sep: &str) -> String {
    let shown: Vec<String> = (0..n.min(10))
        .map(|i| format!("{prefix}{i}{suffix}"))
        .collect();
    let more = if n > 10 {
        format!(" (+{} more)", n - 10)
    } else {
        String::new()
    };
    format!("{}{more}", shown.join(sep))
}

/// A reply every section of which fits its bounds is laid out whole, with no cut stated.
#[test]
fn a_reply_within_every_bound_is_laid_out_whole() {
    let graph = vec![
        TermGraph::Missing {
            nearest: vec!["neat".to_string(), "nearby".to_string()],
        },
        TermGraph::Missing { nearest: vec![] },
        TermGraph::Found {
            tier: "prefix",
            entities: vec![Entity {
                site: Site {
                    id: "a.rs::hit".to_string(),
                    kind: "function".to_string(),
                    file: Some(("a.rs".to_string(), 3)),
                    test: false,
                },
                doc: Some("Hits the mark.\nIts second line.".to_string()),
                referrers: vec![("called by", sites("c", 12)), ("reads", sites("r", 12))],
                callees: vec![
                    Site {
                        id: "b.rs::x".to_string(),
                        kind: "fn".to_string(),
                        file: Some(("b.rs".to_string(), 0)),
                        test: false,
                    },
                    Site {
                        id: "b.rs::y".to_string(),
                        kind: "fn".to_string(),
                        file: Some(("b.rs".to_string(), 0)),
                        test: false,
                    },
                ],
            }],
            reached: 1,
            unread: 0,
        },
    ];
    let hit = |file: &str, line: u64, text: &str| TextHit {
        file: file.to_string(),
        line,
        text: text.to_string(),
    };
    let text = vec![
        TermText {
            hits: vec![],
            matched: 0,
        },
        TermText {
            hits: vec![hit("a.rs", 1, "far away")],
            matched: 1,
        },
        TermText {
            hits: vec![hit("a.rs", 3, "fn hit() {}"), hit("b.rs", 9, "hit()")],
            matched: 2,
        },
    ];
    let prose = Ranked {
        hits: vec![
            ProseHit {
                kind: "doc".to_string(),
                place: "docs/a.md:1".to_string(),
                title: "Hit".to_string(),
                snippet: "the hit".to_string(),
            },
            ProseHit {
                kind: "decision".to_string(),
                place: "d1".to_string(),
                title: String::new(),
                snippet: "keep hit".to_string(),
            },
        ],
        matched: 2,
        records_left_out: None,
    };
    let reply = budget::reply(
        &["near", "far", "hit"],
        Ok(answered(graph)),
        Ok(scanned(text)),
        Ok(prose),
    );
    let expected = format!(
        "# lookup: near, far, hit

## graph
{label}
{filtered}

### near
no entity named near; nearest: neat, nearby

### far
no entity named far; the graph holds no near name

### hit
prefix match: 1 entity
- a.rs:3 a.rs::hit (function)
  Hits the mark.
  called by: {callers}
  reads: {readers}
  calls: b.rs b.rs::x (fn); b.rs b.rs::y (fn)

## text
A literal, smart-case scan of your working tree's regular files: those git's index holds, and those git neither holds nor ignores, outside a nested repository or submodule, whose path has no dot-named part or is .rigger/workflow.yml (with no git, those its .gitignore files keep by that path rule). No file is read through a symlink.

### near
no line of your tree holds near

### far
a.rs:1: far away

### hit
a.rs:3: fn hit() {{}}
b.rs:9: hit()

## prose
Prose and the graph's records ranked by relevance to all the terms together.
- prose:doc docs/a.md:1 \"Hit\": the hit
- prose:decision d1: keep hit
",
        label = held_label(),
        filtered = budget::GRAPH_FILTERED,
        callers = listed("c", " (fn)", 12, "; "),
        readers = listed("r", " (fn)", 12, "; "),
    );
    assert_eq!(reply, expected);
}

/// One term's entity blocks of `lengths` characters each against the graph section's size
/// bound: the first `shown` are shown, and `cut` is the note on the rest, if any.
fn graph_blocks_kept(lengths: &[usize], shown: usize, cut: Option<&str>) {
    // A block is `- <id> (f)\n`: its id's length plus seven.
    let entities: Vec<Entity> = lengths
        .iter()
        .enumerate()
        .map(|(i, &len)| Entity {
            site: Site {
                id: format!("{i}{}", "e".repeat(len - 8)),
                kind: "f".to_string(),
                file: None,
                test: false,
            },
            doc: None,
            referrers: vec![],
            callees: vec![],
        })
        .collect();
    let graph = vec![TermGraph::Found {
        tier: "exact",
        reached: entities.len(),
        entities,
        unread: 0,
    }];
    let reply = budget::reply(
        &["t"],
        Ok(answered(graph)),
        Err("x".into()),
        Err("x".into()),
    );
    let part = section(&reply, "graph");
    assert_eq!(part.matches("\n- ").count(), shown, "{lengths:?}");
    match cut {
        Some(cut) => assert!(part.contains(cut), "{lengths:?} states {cut:?}"),
        None => assert!(!part.contains("truncated:"), "{lengths:?} states no cut"),
    }
}

crate::test_cases! {
    blocks_filling_the_graph_bound_exactly_are_all_shown:
        graph_blocks_kept(&[budget::GRAPH_CHARS / 2, budget::GRAPH_CHARS / 2], 2, None);
    a_block_one_character_past_the_graph_bound_is_dropped: graph_blocks_kept(
        &[budget::GRAPH_CHARS / 2, budget::GRAPH_CHARS / 2 + 1], 1,
        Some("truncated: 1 entity dropped to the graph section's size bound"));
}

/// One term's `lines` matching lines, each a fortieth of the text section's characters: the
/// first `shown` are shown, and any left over are said dropped.
fn text_lines_kept(lines: usize, shown: usize) {
    assert_eq!(
        budget::TEXT_CHARS % 40,
        0,
        "forty lines fill the bound exactly"
    );
    // A line is `<file>:1: <text>\n`: its file's and text's lengths plus five.
    let file_chars = budget::TEXT_CHARS / 40 - budget::LINE_CHARS - 5;
    let hits = (0..lines)
        .map(|i| TextHit {
            file: format!("{i:02}{}", "f".repeat(file_chars - 2)),
            line: 1,
            text: "y".repeat(budget::LINE_CHARS),
        })
        .collect();
    let text = vec![TermText {
        hits,
        matched: lines,
    }];
    let reply = budget::reply(&["t"], Err("x".into()), Ok(scanned(text)), Err("x".into()));
    let part = section(&reply, "text");
    assert_eq!(part.matches(":1: ").count(), shown, "{lines} lines");
    let cut = format!("truncated: {shown} of {lines} matching lines shown");
    assert_eq!(part.contains(&cut), shown < lines, "{lines} lines: {cut:?}");
    assert_eq!(part.contains("truncated:"), shown < lines, "{lines} lines");
}

crate::test_cases! {
    lines_filling_the_text_bound_exactly_are_all_shown: text_lines_kept(40, 40);
    a_line_past_the_text_bound_is_dropped: text_lines_kept(41, 40);
}

/// Three terms of twenty matching lines each share the text section's lines as evenly as they
/// go, the first terms taking the remainder.
#[test]
fn terms_share_the_text_lines_evenly_the_first_taking_the_remainder() {
    let text: Vec<TermText> = (0..3)
        .map(|_| TermText {
            hits: (0..20)
                .map(|i| TextHit {
                    file: "a.rs".to_string(),
                    line: i + 1,
                    text: "t".to_string(),
                })
                .collect(),
            matched: 20,
        })
        .collect();
    let reply = budget::reply(
        &["a", "b", "c"],
        Err("x".into()),
        Ok(scanned(text)),
        Err("x".into()),
    );
    let shown: Vec<&str> = section(&reply, "text")
        .lines()
        .filter_map(|line| line.strip_prefix("truncated: "))
        .map(|line| &line[..line.find(" matching").unwrap()])
        .collect();
    assert_eq!(
        TEXT_TOTAL, 50,
        "fifty lines split 17, 17, 16 among three terms"
    );
    assert_eq!(shown, ["17 of 20", "17 of 20", "16 of 20"]);
}

/// A reply of `lines` lines of a hundred characters each, held under the reply's limit, keeps
/// its first `kept` lines and states how many it dropped.
fn held_under(lines: usize, kept: usize) {
    let line = format!("{}\n", "x".repeat(99));
    let reply = budget::held_under_limit(line.repeat(lines));
    let expected = if kept == lines {
        line.repeat(lines)
    } else {
        format!(
            "{}\ntruncated: the reply reached its {REPLY_LIMIT}-character bound; {} of {lines} lines dropped. Pass fewer terms.\n",
            line.repeat(kept),
            lines - kept
        )
    };
    assert_eq!(reply, expected, "{lines} lines");
}

crate::test_cases! {
    a_reply_at_the_limit_is_kept_whole: held_under(REPLY_LIMIT / 100, REPLY_LIMIT / 100);
    a_reply_past_the_limit_keeps_the_lines_that_leave_room_for_its_note:
        held_under(REPLY_LIMIT / 100 + 1, (REPLY_LIMIT - budget::NOTE_ROOM) / 100);
}

/// The referrer at `site`, of `kind`, listed under `label` for a mention at `line`.
#[cfg(feature = "symbols")]
fn referrer(
    site: &str,
    kind: &str,
    label: &'static str,
    line: u32,
    test: bool,
    ambiguous: bool,
) -> Referrer {
    Referrer {
        site: site.to_string(),
        kind: kind.to_string(),
        label,
        line,
        test,
        ambiguous,
    }
}

/// A term the graph locates but no name reaches is answered by what it locates: each entity's
/// doc, its referrers under each label in the labels' order, whatever order the graph lists them
/// in, each at its mention's line, marked `[test]` when it is test code and then `?` when it is
/// ambiguous, a file referrer by its file, and its direct callees with none of the walk's seed
/// among them.
#[cfg(feature = "symbols")]
#[test]
fn a_located_term_is_answered_with_its_doc_referrers_and_callees() {
    let (dir, graph) = (
        tree(&[("a.rs", "fn target() { callee() }\n")]),
        Held {
            nodes: vec![entity("a.rs", "target", 1), entity("c.rs", "callee", 1)],
            calls: vec![("a.rs::target".to_string(), "c.rs::callee".to_string())],
            located: [("the-alias".to_string(), vec!["a.rs::target".to_string()])].into(),
            referrers: [(
                "a.rs::target".to_string(),
                vec![
                    referrer("b.rs::reader", "function", "reads", 4, false, false),
                    referrer("b.rs::caller", "function", "called by", 2, false, false),
                    referrer("b.rs", KIND_FILE, "reads", 9, false, true),
                    referrer("b.rs::checks", "function", "called by", 6, true, true),
                ],
            )]
            .into(),
            docs: [("a.rs::target".to_string(), "Aims.\nMore.".to_string())].into(),
            ..Held::default()
        },
    );
    let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
        .lookup(&terms(&["the-alias"]), Ok(&graph), Tests::Include)
        .unwrap();
    let expected = one_entity_section(
        "the-alias",
        "a.rs:1 a.rs::target (function)",
        "  Aims.\n  called by: b.rs:2 b.rs::caller (function); b.rs:6 b.rs::checks (function) \
         [test] ?\n  reads: b.rs:4 b.rs::reader (function); b.rs:9 b.rs (file) ?\n  calls: c.rs:1 \
         c.rs::callee (function)\n",
    );
    assert_eq!(section(&reply, "graph"), expected);
}

/// Every tag has its label (spec 117, READERS): an entity whose referrers the graph lists under one
/// label of the label table lists them on one line under that label, and one with more referrers
/// under a label than the cap lists the first ten and then `(+N more)`.
#[cfg(feature = "symbols")]
#[test]
fn every_tag_has_its_label() {
    let one = "b.rs:7 b.rs::r0 (function)";
    let ten = listed("b.rs:7 b.rs::r", " (function)", 10, "; ");
    // (the referrers' label, how many there are, the line the entity lists them on)
    let rows = (REFERRER_LABELS.iter())
        .map(|&(_, label)| (label, 1, format!("  {label}: {one}\n")))
        .chain([
            ("called by", 10, format!("  called by: {ten}\n")),
            ("called by", 11, format!("  called by: {ten} (+1 more)\n")),
        ]);
    for (label, n, printed) in rows {
        let site = |i| referrer(&format!("b.rs::r{i}"), "function", label, 7, false, false);
        let graph = Held {
            nodes: vec![entity("a.rs", "target", 1)],
            located: [("target".to_string(), vec!["a.rs::target".to_string()])].into(),
            referrers: [("a.rs::target".to_string(), (0..n).map(site).collect())].into(),
            ..Held::default()
        };
        let answered = super::graph::answer(&["target"], &graph, Tests::Exclude);
        let reply = budget::reply(&["target"], answered, Err("x".into()), Err("x".into()));
        let expected = one_entity_section("target", "a.rs:1 a.rs::target (function)", &printed);
        assert_eq!(section(&reply, "graph"), expected, "{label}, {n} referrers");
    }
}

/// An entity's doc is shown by its first line alone, under its site line, and only when that line
/// holds text.
fn doc_line_shown(doc: Option<&str>, shown: &str) {
    let entity = Entity {
        site: Site {
            id: "a.rs::hit".to_string(),
            kind: "function".to_string(),
            file: Some(("a.rs".to_string(), 3)),
            test: false,
        },
        doc: doc.map(str::to_string),
        referrers: vec![],
        callees: vec![],
    };
    let graph = vec![TermGraph::Found {
        tier: "exact",
        entities: vec![entity],
        reached: 1,
        unread: 0,
    }];
    let reply = budget::reply(
        &["hit"],
        Ok(answered(graph)),
        Err("x".into()),
        Err("x".into()),
    );
    let expected = one_entity_section("hit", "a.rs:3 a.rs::hit (function)", shown);
    assert_eq!(section(&reply, "graph"), expected, "{doc:?}");
}

crate::test_cases! {
    a_doc_shows_its_first_line_alone: doc_line_shown(Some("Holds it.\nMore of it."), "  Holds it.\n");
    an_empty_doc_shows_no_line: doc_line_shown(Some(""), "");
    a_doc_whose_first_line_is_empty_shows_no_line: doc_line_shown(Some("\nMore."), "");
    a_doc_whose_first_line_is_blank_shows_no_line: doc_line_shown(Some("   \nMore."), "");
    no_doc_shows_no_line: doc_line_shown(None, "");
}

/// A term the graph locates to a node that is not a code entity - a file, a community, a design
/// section - is answered under that node's own kind, never as a code entity, its file named when
/// it is not the node itself.
#[cfg(feature = "symbols")]
#[test]
fn a_located_node_is_answered_under_its_own_kind() {
    let bare = |id: &str, kind: &str| Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: BTreeMap::new(),
    };
    // (the located node's id, its kind, the line the graph half answers it with)
    let cases = [
        ("a.rs", KIND_FILE, "- a.rs (file)\n"),
        (
            "community/1/0",
            KIND_COMMUNITY,
            "- community/1/0 (community)\n",
        ),
        (
            "docs/d.md#intent",
            KIND_DESIGN_DOC,
            "- docs/d.md docs/d.md#intent (design-doc)\n",
        ),
    ];
    for (id, kind, line) in cases {
        let graph = Held {
            nodes: vec![bare(id, kind)],
            located: [(id.to_string(), vec![id.to_string()])].into(),
            ..Held::default()
        };
        let dir = tree(&[("a.rs", "fn a() {}\n")]);
        let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
            .lookup(&terms(&[id]), Ok(&graph), Tests::Exclude)
            .unwrap();
        let expected = format!("exact match: 1 entity\n{line}");
        assert!(
            section(&reply, "graph").contains(&expected),
            "{id}: {reply}"
        );
    }
}

/// One test-hit case: the term, the product entities and the hidden test entities the graph
/// holds, and the lines the graph half must hold.
#[cfg(feature = "symbols")]
type TestHitCase<'a> = (&'a str, &'a [&'a str], &'a [&'a str], &'a [&'a str]);

/// A lookup answers the product hits it shows and the test hits its filter hides as a separate
/// count, naming the filter that shows them. Each row: the term, the product entities and the
/// hidden test entities the graph holds, and the lines the graph half must hold.
#[cfg(feature = "symbols")]
#[test]
fn lookup_reports_test_hits_as_a_separate_count() {
    let cases: [TestHitCase; 4] = [
        (
            "widget",
            &["widget"],
            &["tests/t.rs::widget", "tests/u.rs::widget"],
            &[
                "exact match: 1 entity\n- w.rs:1 w.rs::widget (function)\n",
                "2 test hits not shown; the tests filter (include or only) shows them\n",
            ],
        ),
        (
            "widget",
            &["widget"],
            &["tests/t.rs::widget_ok"],
            &["1 test hit not shown; the tests filter (include or only) shows them\n"],
        ),
        (
            "widget",
            &[],
            &["tests/t.rs::widget"],
            &[
                "no entity named widget; the graph holds no near name\n",
                "1 test hit not shown; the tests filter (include or only) shows them\n",
            ],
        ),
        ("widget", &["widget"], &[], &["exact match: 1 entity\n"]),
    ];
    for (term, product, hidden, expected) in cases {
        let graph = Held {
            nodes: product.iter().map(|n| entity("w.rs", n, 1)).collect(),
            hidden_tests: hidden
                .iter()
                .map(|id| {
                    let (file, name) = id.split_once("::").unwrap();
                    entity(file, name, 1)
                })
                .collect(),
            ..Held::default()
        };
        let dir = tree(&[("w.rs", "fn widget() {}\n")]);
        let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
            .lookup(&terms(&[term]), Ok(&graph), Tests::Exclude)
            .unwrap();
        let part = section(&reply, "graph");
        for line in expected {
            assert!(
                part.contains(line),
                "{hidden:?}: wants {line:?} in:\n{part}"
            );
        }
        if hidden.is_empty() {
            assert!(
                !part.contains("test hit"),
                "no hidden test, no count:\n{part}"
            );
        }
    }
}

/// A term reaching more entities than the graph half reads says how many it left unread.
#[cfg(feature = "symbols")]
#[test]
fn a_term_reaching_more_entities_than_are_read_says_how_many_were_not() {
    let reached = super::budget::GRAPH_ENTITIES + 2;
    let nodes = (0..reached)
        .map(|i| Node {
            id: format!("dup.rs::m{i}::dup"),
            ..entity("dup.rs", "dup", 1)
        })
        .collect();
    let (dir, graph) = (
        tree(&[("dup.rs", "fn dup() {}\n")]),
        Held {
            nodes,
            ..Held::default()
        },
    );
    let reply = TreeLookup::new(dir.path(), on_disk(dir.path()))
        .lookup(&terms(&["dup"]), Ok(&graph), Tests::Exclude)
        .unwrap();
    let part = section(&reply, "graph");
    for line in [
        format!("exact match: {reached} entities\n"),
        format!(
            "truncated: 2 entities not read past the first {} shown",
            super::budget::GRAPH_ENTITIES
        ),
    ] {
        assert!(
            part.contains(&line),
            "the graph half says {line:?}:\n{reply}"
        );
    }
}

// --- the parts of a list of words ----------------------------------------------------------

/// Each part [`parts`] names carries its id, its name within its file, its kind and where it is
/// defined: the file and line the graph records, the file alone where it records no line, a file and
/// a whole document at themselves, and none for a kind that names no file.
#[cfg(feature = "symbols")]
#[test]
fn a_part_says_its_name_its_kind_and_where_it_is_defined() {
    let bare = |id: &str, kind: &str| Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: BTreeMap::new(),
    };
    let method = Node {
        id: "a.rs::T<'a>::new".to_string(),
        ..entity("a.rs", "new", 7)
    };
    // (the node, its name, its kind, where it is defined)
    let cases = [
        (method, "T<'a>::new", "function", Some("a.rs:7")),
        (entity("a.rs", "f", 0), "f", "function", Some("a.rs")),
        (bare("a.rs", KIND_FILE), "a.rs", KIND_FILE, Some("a.rs")),
        (
            bare("docs/d.md#intent", KIND_DESIGN_DOC),
            "docs/d.md#intent",
            KIND_DESIGN_DOC,
            Some("docs/d.md"),
        ),
        (
            bare("docs/d.md", KIND_DESIGN_DOC),
            "docs/d.md",
            KIND_DESIGN_DOC,
            Some("docs/d.md"),
        ),
        (
            bare("docs/adr/1.md", KIND_ARCH_DECISION),
            "docs/adr/1.md",
            KIND_ARCH_DECISION,
            Some("docs/adr/1.md"),
        ),
        (
            bare("community/1/0", KIND_COMMUNITY),
            "community/1/0",
            KIND_COMMUNITY,
            None,
        ),
        (
            bare("concept/1/0", KIND_CONCEPT),
            "concept/1/0",
            KIND_CONCEPT,
            None,
        ),
    ];
    for (node, name, kind, at) in cases {
        let id = node.id.clone();
        let graph = Held {
            nodes: vec![node],
            located: [("word".to_string(), vec![id.clone()])].into(),
            ..Held::default()
        };
        let part = Part {
            id,
            name: name.to_string(),
            kind: kind.to_string(),
            at: at.map(str::to_string),
        };
        let word = WordParts {
            word: "word".to_string(),
            parts: vec![part],
            reached: 1,
            nearest: vec![],
            tests_hidden: 0,
        };
        let found = Parts {
            words: vec![word],
            asked: 1,
            withheld: None,
        };
        assert_eq!(
            parts(&terms(&[" word ", "", "word"]), &graph),
            Ok(found),
            "{name}"
        );
    }
}

/// As many words as the bound are all answered, and of more the first ones are, in their order, with
/// how many words there are in all, a word given twice counted once.
#[cfg(feature = "symbols")]
#[test]
fn the_words_answered_are_bounded_and_the_rest_are_counted() {
    let named = |n: usize| -> Vec<String> { (0..n).map(|i| format!("w{i}")).collect() };
    // (how many words are given, how many are answered)
    for (given, answered) in [(0, 0), (1, 1), (12, 12), (13, 12), (40, 12)] {
        let twice = [named(given), named(given)].concat();
        let found = parts(&twice, &Held::default()).unwrap();
        let words: Vec<String> = found.words.into_iter().map(|w| w.word).collect();
        assert_eq!((words, found.asked), (named(answered), given), "{given}");
    }
}
