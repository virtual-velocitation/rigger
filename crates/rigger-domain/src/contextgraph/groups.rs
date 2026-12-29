//! The code as groups (spec 303): the graph read by files, by code or by concept, as the groups the
//! console's Knowledge view draws, the links between them, and one group opened on its parts. It is
//! the overview's own fold ([`super::query`]'s [`whole_graph_lens_key`] and [`fold_buckets`]) told
//! for a person who asks what the code is made of: a name no definition answers to is no part, nor is
//! a citation the graph holds nothing for, a group's tests stand apart from its parts, and every list
//! is cut at one bound and says how many it has. A pure read of the graph it is handed.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::query::{
    bucket_label_index, fold_buckets, is_test, memory_rail, most_linked_first, node_label,
    node_name, whole_graph_lens_key, Buckets, Lens,
};
use super::{Graph, Node, KIND_ARTIFACT, KIND_CODE_ENTITY, REL_TESTS};

/// The most rows a list of this module holds.
pub const LISTED: usize = 100;

/// A list's first rows, [`LISTED`] at most, and how many it has in all.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Cut<T> {
    pub total: usize,
    pub rows: Vec<T>,
}

impl<T> Cut<T> {
    fn of(mut rows: Vec<T>) -> Self {
        let total = rows.len();
        rows.truncate(LISTED);
        Cut { total, rows }
    }
}

/// The code in one reading ([`code_groups`]).
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CodeGroups {
    /// The groups, the one that holds the most first, then by name.
    pub groups: Cut<CodeGroup>,
    /// The pairs of groups with a link between them, the pair with the most first.
    pub links: Cut<GroupLink>,
    /// The definitions of the code this reading puts in no group.
    pub no_group: Held,
}

/// How many parts something holds, and beside them how many tests, none where the read leaves them
/// out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Held {
    pub parts: usize,
    pub tests: usize,
}

/// What a group is opened by and what it is called: a file's path, or the label of a community or a
/// concept, its key where it has none.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GroupName {
    pub key: String,
    pub name: String,
}

/// One group and what it holds.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct CodeGroup {
    #[serde(flatten)]
    pub group: GroupName,
    #[serde(flatten)]
    pub held: Held,
}

/// How many live links of any relation there are between two groups, in either direction.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GroupLink {
    pub from: GroupName,
    pub to: GroupName,
    pub links: usize,
}

/// One group opened on what it holds ([`open_group`]), each list with its most linked part first.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct OpenGroup {
    pub name: String,
    pub parts: Cut<Part>,
    pub tests: Cut<Part>,
}

/// One part of a group: the id its page is opened by, its name, what it is (a definition's own
/// kind, such as `function`, or its node's), and the names of the other concepts it is also in.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub also_in: Vec<String>,
}

/// Whether `node` is a part a person can open, and not a name the code uses that no definition of
/// its own answers to, nor a citation the graph holds nothing for, such as a line of a file: those
/// only carry the links of what uses or cites them.
fn is_part(node: &Node) -> bool {
    match node.kind.as_str() {
        KIND_CODE_ENTITY => node_name(node).is_some(),
        KIND_ARTIFACT => false,
        _ => true,
    }
}

/// The groups `lens` reads a graph as: which one holds each node, and what each is called.
struct Reading<'g> {
    buckets: Buckets<'g>,
    names: BTreeMap<&'g str, &'g str>,
    /// Each test the read attached to a group of this reading, and that group.
    attached: BTreeMap<&'g str, &'g str>,
}

impl<'g> Reading<'g> {
    fn new(graph: &'g Graph, lens: &'g Lens) -> Self {
        let buckets = Buckets::new(graph, lens);
        let groups: BTreeSet<&str> = buckets.membership.values().copied().collect();
        let attached = (graph.edges.iter())
            .filter(|e| e.rel == REL_TESTS && groups.contains(e.to.as_str()))
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        Reading {
            names: bucket_label_index(graph, &buckets),
            buckets,
            attached,
        }
    }

    /// The key of the group that holds `node`: a test is held by the file that defines it or the
    /// community or concept it is attached to.
    fn group_of(&self, node: &Node) -> Option<String> {
        whole_graph_lens_key(&self.buckets, node)
            .or_else(|| Some((*self.attached.get(node.id.as_str())?).to_string()))
    }

    fn name_of(&self, key: &str) -> String {
        self.names.get(key).copied().unwrap_or(key).to_string()
    }

    fn group(&self, key: String) -> GroupName {
        GroupName {
            name: self.name_of(&key),
            key,
        }
    }
}

/// `graph` read by `lens` as groups. The links between two are the overview's
/// ([`super::query::clustered_overview`]): every live link of any relation, a link to a name or
/// a citation that is no part counted with the group it stands in, where that group has a part.
pub fn code_groups(graph: &Graph, lens: &Lens) -> CodeGroups {
    let reading = Reading::new(graph, lens);
    let mut held: BTreeMap<String, Held> = BTreeMap::new();
    let mut no_group = Held::default();
    for node in graph.nodes.iter().filter(|n| is_part(n)) {
        let into = match reading.group_of(node) {
            Some(key) => held.entry(key).or_default(),
            None if node.kind == KIND_CODE_ENTITY => &mut no_group,
            None => continue,
        };
        if is_test(node) {
            into.tests += 1;
        } else {
            into.parts += 1;
        }
    }
    let mut groups: Vec<CodeGroup> = (held.into_iter())
        .map(|(key, held)| CodeGroup {
            group: reading.group(key),
            held,
        })
        .collect();
    groups.sort_by(|a, b| {
        let size = |g: &CodeGroup| Reverse(g.held.parts + g.held.tests);
        (size(a), &a.group.name).cmp(&(size(b), &b.group.name))
    });

    let (_, mut links) = fold_buckets(
        graph.nodes.iter(),
        &graph.edges,
        |n| whole_graph_lens_key(&reading.buckets, n),
        is_part,
        &reading.names,
    );
    links.sort_by_key(|link| Reverse(link.weight));
    let links = links.into_iter().map(|link| GroupLink {
        from: reading.group(link.from),
        to: reading.group(link.to),
        links: link.weight,
    });
    CodeGroups {
        groups: Cut::of(groups),
        links: Cut::of(links.collect()),
        no_group,
    }
}

/// The group `key` names in `graph` read by `lens`, opened on its parts and its tests; no part and
/// no test where the graph holds no such group.
pub fn open_group(graph: &Graph, key: &str, lens: &Lens) -> OpenGroup {
    let reading = Reading::new(graph, lens);
    let held: BTreeMap<&str, &Node> = (graph.nodes.iter())
        .filter(|n| is_part(n) && reading.group_of(n).as_deref() == Some(key))
        .map(|n| (n.id.as_str(), n))
        .collect();
    let (tests, parts): (Vec<&Node>, Vec<&Node>) =
        most_linked_first(graph, &held.keys().copied().collect())
            .into_iter()
            .map(|id| held[id])
            .partition(|n| is_test(n));
    let listed = |nodes: Vec<&Node>| {
        let Cut { total, rows } = Cut::of(nodes);
        let rows = (rows.into_iter())
            .map(|n| part(graph, &reading, key, n))
            .collect();
        Cut { total, rows }
    };
    OpenGroup {
        name: reading.name_of(key),
        parts: listed(parts),
        tests: listed(tests),
    }
}

/// `node` as a part of the group `key`.
fn part(graph: &Graph, reading: &Reading, key: &str, node: &Node) -> Part {
    let also_in = if reading.buckets.is_shared(&node.id) {
        (memory_rail(graph, &node.id).concepts.into_iter())
            .filter(|concept| concept.id != key)
            .map(|concept| concept.label)
            .collect()
    } else {
        Vec::new()
    };
    let own_kind = (node.kind == KIND_CODE_ENTITY).then(|| node.attrs.get("kind"));
    Part {
        id: node.id.clone(),
        name: node_label(node),
        kind: own_kind.flatten().unwrap_or(&node.kind).clone(),
        also_in,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{
        Edge, KIND_COMMUNITY, KIND_CONCEPT, KIND_DECISION, KIND_DESIGN_DOC, KIND_FILE, REL_CALLS,
        REL_GOVERNS, REL_IN_COMMUNITY, REL_REALIZES, REL_REFERENCES, REL_SPECIFIES, TIER_EXTRACTED,
        TIER_INFERRED,
    };
    use crate::test_support::{edge, edge_valid_to, kinded_def_node, node_with_attrs, plain};
    use serde_json::{json, Value};

    /// Three product files and a test file, read whole with its tests shown: `run` and `help` call
    /// each other, `help` by a name that is no definition of its own file (`%run`); `%gone` and
    /// `%only` are names no definition answers to, the second alone in its community; `lone` is in
    /// no community and `idle` proves nothing; one call no longer stands. Of the concepts' members
    /// `src/a.rs` is in the first two, which are of one size, and the second concept has no title;
    /// the third holds one decision and three pieces of text the design cites that the graph holds
    /// nothing for, and the fourth holds such a citation alone.
    fn graph() -> Graph {
        let test = |id: &str| {
            let mut node = kinded_def_node(id, "function");
            node.attrs.insert("test".to_string(), "true".to_string());
            node
        };
        let link = |from: &str, to: &str, rel: &str| edge(from, to, rel, TIER_INFERRED);
        Graph {
            nodes: vec![
                kinded_def_node("src/a.rs::run", "function"),
                kinded_def_node("src/a.rs::Kind", "enum"),
                kinded_def_node("src/b.rs::help", "function"),
                kinded_def_node("src/c.rs::lone", "function"),
                plain("src/b.rs::%run", KIND_CODE_ENTITY),
                plain("src/c.rs::%gone", KIND_CODE_ENTITY),
                plain("src/c.rs::%only", KIND_CODE_ENTITY),
                test("tests/t.rs::checks"),
                test("tests/t.rs::idle"),
                plain("src/a.rs", KIND_FILE),
                node_with_attrs("docs/d.md", KIND_DESIGN_DOC, &[("title", "The design")]),
                node_with_attrs("d1", KIND_DECISION, &[("summary", "why it runs")]),
                plain("d2", KIND_DECISION),
                plain("src/a.rs:12", KIND_ARTIFACT),
                plain("src/a.rs:14-20", KIND_ARTIFACT),
                plain("notes/gone.md", KIND_ARTIFACT),
                plain("notes/alone.md", KIND_ARTIFACT),
                node_with_attrs("community/1/0", KIND_COMMUNITY, &[("label", "run")]),
                node_with_attrs("community/1/1", KIND_COMMUNITY, &[("label", "help")]),
                node_with_attrs("community/1/2", KIND_COMMUNITY, &[("label", "only")]),
                node_with_attrs("concept/1/0", KIND_CONCEPT, &[("label", "The design")]),
                plain("concept/1/1", KIND_CONCEPT),
                node_with_attrs("concept/1/2", KIND_CONCEPT, &[("label", "Cited")]),
                node_with_attrs("concept/1/3", KIND_CONCEPT, &[("label", "Alone")]),
            ],
            edges: vec![
                link("src/a.rs::run", "community/1/0", REL_IN_COMMUNITY),
                link("src/a.rs::Kind", "community/1/0", REL_IN_COMMUNITY),
                link("src/b.rs::%run", "community/1/0", REL_IN_COMMUNITY),
                link("src/c.rs::%gone", "community/1/0", REL_IN_COMMUNITY),
                link("src/b.rs::help", "community/1/1", REL_IN_COMMUNITY),
                link("src/c.rs::%only", "community/1/2", REL_IN_COMMUNITY),
                link("docs/d.md", "concept/1/0", REL_REALIZES),
                link("src/a.rs", "concept/1/0", REL_REALIZES),
                link("src/a.rs", "concept/1/1", REL_REALIZES),
                link("d1", "concept/1/1", REL_REALIZES),
                link("d2", "concept/1/2", REL_REALIZES),
                link("src/a.rs:12", "concept/1/2", REL_REALIZES),
                link("src/a.rs:14-20", "concept/1/2", REL_REALIZES),
                link("notes/gone.md", "concept/1/2", REL_REALIZES),
                link("notes/alone.md", "concept/1/3", REL_REALIZES),
                link("docs/d.md", "src/a.rs:12", REL_SPECIFIES),
                link("docs/d.md", "notes/gone.md", REL_SPECIFIES),
                link("docs/d.md", "notes/alone.md", REL_SPECIFIES),
                link("src/a.rs::run", "src/b.rs::help", REL_CALLS),
                link("src/b.rs::help", "src/b.rs::%run", REL_CALLS),
                link("src/b.rs::help", "src/c.rs::%only", REL_CALLS),
                edge_valid_to(
                    "src/b.rs::help",
                    "src/a.rs::Kind",
                    REL_REFERENCES,
                    TIER_EXTRACTED,
                    Some(9),
                ),
                link("tests/t.rs::checks", "src/a.rs::run", REL_CALLS),
                link("tests/t.rs::checks", "community/1/0", REL_TESTS),
                link("tests/t.rs::checks", "concept/1/0", REL_TESTS),
                link("docs/d.md", "src/a.rs", REL_SPECIFIES),
                link("d1", "src/a.rs", REL_GOVERNS),
            ],
        }
    }

    /// [`graph`] as a read that leaves the tests out holds it.
    fn without_tests() -> Graph {
        let mut graph = graph();
        graph.nodes.retain(|n| !n.id.starts_with("tests/"));
        graph.edges.retain(|e| !e.from.starts_with("tests/"));
        graph
    }

    fn lens(name: &str) -> Lens {
        Lens::from_query(Some(name), None)
    }

    /// Each reading, with the tests shown and left out: its groups, the largest first and then by
    /// name, each with its name and how many parts and tests it has; the links between them, the
    /// most first; and how many definitions are in none. A name no definition answers to is no part
    /// and makes no group, though what uses it links the groups, and neither is a citation the graph
    /// holds nothing for, whose links count the same; a call that no longer stands links none.
    #[test]
    fn the_code_reads_as_groups_with_their_parts_and_the_links_between_them() {
        let group = |key: &str, name: &str, parts: usize, tests: usize| json!({"key": key, "name": name, "parts": parts, "tests": tests});
        let link = |from: [&str; 2], to: [&str; 2], links: usize| {
            json!({
                "from": {"key": from[0], "name": from[1]},
                "to": {"key": to[0], "name": to[1]},
                "links": links,
            })
        };
        let (a, b, t) = (["src/a.rs"; 2], ["src/b.rs"; 2], ["tests/t.rs"; 2]);
        let (run, help) = (["community/1/0", "run"], ["community/1/1", "help"]);
        let (design, untitled) = (["concept/1/0", "The design"], ["concept/1/1"; 2]);
        let cited = ["concept/1/2", "Cited"];
        // (the reading, whether its tests are shown, its groups, its links, what is in no group)
        type Case = (&'static str, bool, Vec<Value>, Vec<Value>, [usize; 2]);
        let cases: [Case; 6] = [
            (
                "files",
                true,
                vec![
                    group(a[0], a[1], 2, 0),
                    group(t[0], t[1], 0, 2),
                    group(b[0], b[1], 1, 0),
                    group("src/c.rs", "src/c.rs", 1, 0),
                ],
                vec![link(a, b, 2), link(a, t, 1)],
                [0, 0],
            ),
            (
                "files",
                false,
                vec![
                    group(a[0], a[1], 2, 0),
                    group(b[0], b[1], 1, 0),
                    group("src/c.rs", "src/c.rs", 1, 0),
                ],
                vec![link(a, b, 2)],
                [0, 0],
            ),
            (
                "code",
                true,
                vec![group(run[0], run[1], 2, 1), group(help[0], help[1], 1, 0)],
                vec![link(run, help, 2)],
                [1, 1],
            ),
            (
                "code",
                false,
                vec![group(run[0], run[1], 2, 0), group(help[0], help[1], 1, 0)],
                vec![link(run, help, 2)],
                [1, 0],
            ),
            (
                "concepts",
                true,
                vec![
                    group(design[0], design[1], 2, 1),
                    group(cited[0], cited[1], 1, 0),
                    group(untitled[0], untitled[1], 1, 0),
                ],
                vec![link(design, cited, 2), link(design, untitled, 1)],
                [4, 1],
            ),
            (
                "concepts",
                false,
                vec![
                    group(design[0], design[1], 2, 0),
                    group(cited[0], cited[1], 1, 0),
                    group(untitled[0], untitled[1], 1, 0),
                ],
                vec![link(design, cited, 2), link(design, untitled, 1)],
                [4, 0],
            ),
        ];
        for (name, shown, groups, links, [parts, tests]) in cases {
            let graph = if shown { graph() } else { without_tests() };
            assert_eq!(
                json!(code_groups(&graph, &lens(name))),
                json!({
                    "groups": {"total": groups.len(), "rows": groups},
                    "links": {"total": links.len(), "rows": links},
                    "no_group": {"parts": parts, "tests": tests},
                }),
                "{name}, tests shown: {shown}"
            );
        }
    }

    /// A graph with nothing in it has no group, no link and nothing outside a group.
    #[test]
    fn an_empty_graph_has_no_group() {
        for name in ["files", "code", "concepts"] {
            assert_eq!(
                json!(code_groups(&Graph::default(), &lens(name))),
                json!({
                    "groups": {"total": 0, "rows": []},
                    "links": {"total": 0, "rows": []},
                    "no_group": {"parts": 0, "tests": 0},
                }),
                "{name}"
            );
        }
    }

    /// An opened group: its name, its parts, those with the most links within it first, each with
    /// its kind and the other concepts it is in, and its tests apart from them. A key that names no
    /// group opens on no part.
    #[test]
    fn an_opened_group_lists_its_parts_and_its_tests_apart() {
        let row = |id: &str, name: &str, kind: &str, also_in: &[&str]| json!({"id": id, "name": name, "kind": kind, "also_in": also_in});
        let run = row("src/a.rs::run", "run", "function", &[]);
        let kind = row("src/a.rs::Kind", "Kind", "enum", &[]);
        let checks = row("tests/t.rs::checks", "checks", "function", &[]);
        let idle = row("tests/t.rs::idle", "idle", "function", &[]);
        // (the reading, the group's key, its name, its parts, its tests)
        type Case = (
            &'static str,
            &'static str,
            &'static str,
            Vec<Value>,
            Vec<Value>,
        );
        let cases: [Case; 8] = [
            (
                "code",
                "community/1/0",
                "run",
                vec![run.clone(), kind.clone()],
                vec![checks.clone()],
            ),
            (
                "files",
                "src/a.rs",
                "src/a.rs",
                vec![kind.clone(), run.clone()],
                vec![],
            ),
            (
                "files",
                "tests/t.rs",
                "tests/t.rs",
                vec![],
                vec![checks.clone(), idle],
            ),
            (
                "concepts",
                "concept/1/0",
                "The design",
                vec![
                    row("docs/d.md", "The design", "design-doc", &[]),
                    row("src/a.rs", "src/a.rs", "file", &["concept/1/1"]),
                ],
                vec![checks],
            ),
            (
                "concepts",
                "concept/1/1",
                "concept/1/1",
                vec![row("d1", "why it runs", "decision", &[])],
                vec![],
            ),
            (
                "concepts",
                "concept/1/2",
                "Cited",
                vec![row("d2", "d2", "decision", &[])],
                vec![],
            ),
            ("concepts", "concept/1/3", "Alone", vec![], vec![]),
            ("code", "community/1/2", "only", vec![], vec![]),
        ];
        for (name, key, called, parts, tests) in cases {
            assert_eq!(
                json!(open_group(&graph(), key, &lens(name))),
                json!({
                    "name": called,
                    "parts": {"total": parts.len(), "rows": parts},
                    "tests": {"total": tests.len(), "rows": tests},
                }),
                "{name}: {key}"
            );
        }
    }

    /// Every list holds [`LISTED`] rows at most and says how many there are: whole at the bound,
    /// cut by one past it. The rows kept are the first in the list's order: the group, the pair and
    /// the part with the most.
    #[test]
    fn a_list_past_its_bound_is_cut_and_says_how_many_there_are() {
        for total in [LISTED, LISTED + 1] {
            // A chain of files, each calling the next, whose last definition is called twice and
            // whose last file holds a second one.
            let id = |n: usize| format!("src/f{n:03}.rs::f");
            let mut nodes: Vec<Node> = (0..=total)
                .map(|n| kinded_def_node(&id(n), "function"))
                .collect();
            nodes.push(kinded_def_node(
                &id(total).replace("::f", "::g"),
                "function",
            ));
            let call = |from: usize| edge(&id(from), &id(from + 1), REL_CALLS, TIER_EXTRACTED);
            let mut edges: Vec<Edge> = (0..total).map(call).collect();
            edges.push(call(total - 1));
            let read = code_groups(&Graph { nodes, edges }, &Lens::Files);
            assert_eq!(
                [
                    (read.groups.total, read.groups.rows.len()),
                    (read.links.total, read.links.rows.len())
                ],
                [(total + 1, LISTED), (total, LISTED)],
            );
            let last = format!("src/f{total:03}.rs");
            assert_eq!(
                (&read.groups.rows[0].group.key, read.groups.rows[0].held),
                (&last, Held { parts: 2, tests: 0 })
            );
            assert_eq!(
                (&read.links.rows[0].to.key, read.links.rows[0].links),
                (&last, 2)
            );

            // One file of `total` definitions, the last of them called by the first.
            let id = |n: usize| format!("src/one.rs::f{n:03}");
            let one = Graph {
                nodes: (0..total)
                    .map(|n| kinded_def_node(&id(n), "function"))
                    .collect(),
                edges: vec![edge(&id(0), &id(total - 1), REL_CALLS, TIER_EXTRACTED)],
            };
            let parts = open_group(&one, "src/one.rs", &Lens::Files).parts;
            assert_eq!((parts.total, parts.rows.len()), (total, LISTED));
            assert_eq!(
                [0, 1, 2].map(|n| parts.rows[n].id.clone()),
                [id(0), id(total - 1), id(1)]
            );
        }
    }
}
