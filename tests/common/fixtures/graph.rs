//! Context-graph fixtures: nodes, edges, whole graphs and projection doubles.

use std::collections::BTreeMap;

use rigger::contextgraph::query::{card, path_leaf, split_id};
use rigger::contextgraph::{
    CallEdge, CallGraph, ContextGraph, Direction, Edge, Graph, Node, CODE_KIND_MODULE,
    KIND_ARTIFACT, KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_CONCEPT, KIND_DECISION, KIND_FILE,
    KIND_FINDING, KIND_LESSON, REL_ABOUT, REL_CALLS, REL_CONTAINS, REL_GOVERNS, REL_IN_COMMUNITY,
    REL_REALIZES, REL_REFERENCES, TIER_EXTRACTED, TIER_INFERRED,
};

/// The node kind of a unit: run machinery, which no fold projects.
pub const KIND_UNIT: &str = "unit";
/// The edges of run machinery, which no fold projects.
pub const REL_DECIDED: &str = "DECIDED";
pub const REL_TOUCHES: &str = "TOUCHES";
pub const REL_GATED_BY: &str = "GATED_BY";
pub const REL_BLOCKS: &str = "BLOCKS";
pub const REL_ASSIGNED_TO: &str = "ASSIGNED_TO";

/// A `kind` node with no attributes.
pub fn plain(id: &str, kind: &str) -> Node {
    Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: BTreeMap::new(),
    }
}

/// A `kind` node carrying each of `attrs` that has a value (an ingested document's `title`, a
/// code entity's `name`, a display `label`, ...).
pub fn node_with_optional_attrs(id: &str, kind: &str, attrs: &[(&str, Option<&str>)]) -> Node {
    let mut n = plain(id, kind);
    for (key, value) in attrs {
        if let Some(v) = value {
            n.attrs.insert(key.to_string(), v.to_string());
        }
    }
    n
}

/// A `kind` node carrying `attrs`.
pub fn node_with_attrs(id: &str, kind: &str, attrs: &[(&str, &str)]) -> Node {
    Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: attrs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

/// A `kind` node carrying a `summary` attribute, or no attribute at all when `summary` is empty.
pub fn summarized_node(id: &str, kind: &str, summary: &str) -> Node {
    Node {
        id: id.to_string(),
        kind: kind.to_string(),
        attrs: if summary.is_empty() {
            BTreeMap::new()
        } else {
            BTreeMap::from([("summary".to_string(), summary.to_string())])
        },
    }
}

/// A live `rel` edge `from -> to` at confidence `tier`.
pub fn edge(from: &str, to: &str, rel: &str, tier: &str) -> Edge {
    Edge {
        from: from.to_string(),
        to: to.to_string(),
        rel: rel.to_string().into(),
        valid_from: 0,
        valid_to: None,
        source: 0,
        tier: tier.to_string().into(),
    }
}

/// An [`edge`] whose validity ends at `valid_to` (`None`: still live).
pub fn edge_valid_to(from: &str, to: &str, rel: &str, tier: &str, valid_to: Option<i64>) -> Edge {
    Edge {
        valid_to,
        ..edge(from, to, rel, tier)
    }
}

/// A directed-walk `CALLS` edge `from -> to`, marked as a recursion arc when `back`.
pub fn calls_edge(from: &str, to: &str, back: bool) -> CallEdge {
    CallEdge {
        edge: edge(from, to, REL_CALLS, TIER_INFERRED),
        back,
    }
}

/// A unit `hub` referencing `spokes` code entities `<hub>-s<i>`.
pub fn star_graph(hub: &str, spokes: usize) -> Graph {
    let mut nodes = vec![plain(hub, KIND_UNIT)];
    let mut edges = Vec::new();
    for i in 0..spokes {
        let spoke = format!("{hub}-s{i}");
        nodes.push(plain(&spoke, "code-entity"));
        edges.push(edge(hub, &spoke, REL_REFERENCES, TIER_EXTRACTED));
    }
    Graph { nodes, edges }
}

/// `len` unit nodes `n0..` joined into one `REFERENCES` chain `n0 -> n1 -> ...`.
pub fn chain_graph(len: usize) -> Graph {
    let nodes = (0..len)
        .map(|i| plain(&format!("n{i}"), KIND_UNIT))
        .collect();
    let edges = (0..len.saturating_sub(1))
        .map(|i| {
            edge(
                &format!("n{i}"),
                &format!("n{}", i + 1),
                REL_REFERENCES,
                TIER_EXTRACTED,
            )
        })
        .collect();
    Graph { nodes, edges }
}

/// A `(key, value)` pair list (a derivation's membership or labels) as a lookup map.
pub fn pair_map(pairs: &[(String, String)]) -> BTreeMap<String, String> {
    pairs.iter().cloned().collect()
}

/// A `RecordFold` double that owes no rebuild, expanded inside that double's `impl RecordFold`
/// block.
#[macro_export]
macro_rules! record_fold_owes_nothing {
    () => {
        fn rebuild_owed(&self) -> Result<bool, rigger::contextgraph::Error> {
            Ok(false)
        }
    };
}

/// The whole graph and label of a `ContextGraph` double holding no tree: an empty graph and a
/// label that describes no tree and withholds nothing. Expanded inside that double's `impl ContextGraph` block.
#[macro_export]
macro_rules! context_graph_holds_no_tree {
    () => {
        fn whole(&self) -> Result<rigger::contextgraph::Graph, rigger::contextgraph::Error> {
            Ok(rigger::contextgraph::Graph::default())
        }
        fn stamp_label(&self) -> rigger::composed::Label {
            rigger::composed::Label {
                describes: "the double".to_string(),
                worktree: "the double's worktree".to_string(),
                compared: rigger::code_view::Compared::Overlaid(0),
                behind: None,
                withheld: 0,
            }
        }
    };
}

/// What a `ContextGraph` double answers with nothing - an empty subgraph, an unresolved mention
/// and no node of any kind - expanded inside that double's `impl ContextGraph` block.
#[macro_export]
macro_rules! context_graph_reads_nothing {
    () => {
        fn subgraph(
            &self,
            _seed: &[String],
            _depth: i64,
        ) -> Result<rigger::contextgraph::Graph, rigger::contextgraph::Error> {
            Ok(rigger::contextgraph::Graph::default())
        }
        fn resolve(&self, _mention: &str) -> Result<Option<String>, rigger::contextgraph::Error> {
            Ok(None)
        }
        fn nodes_of_kind(
            &self,
            _kind: &str,
        ) -> Result<Vec<rigger::contextgraph::Node>, rigger::contextgraph::Error> {
            Ok(Vec::new())
        }
        $crate::context_graph_holds_no_tree!();
    };
}

/// A `RecordFold` implementing only the trait's REQUIRED methods, each trivially, so every
/// provided method (`apply_batch`, ...) is the trait DEFAULT under test.
pub struct MinimalFold;

impl rigger::contextgraph::RecordFold for MinimalFold {
    fn apply(
        &self,
        _e: &rigger::eventstore::Event,
        _access: rigger::contextgraph::FoldAccess,
    ) -> Result<(), rigger::contextgraph::Error> {
        Ok(())
    }
    record_fold_owes_nothing!();
}

/// A `ContextGraph` implementing only the trait's REQUIRED methods, each answering nothing, so
/// every provided method (`locate`, `calls`) is the trait DEFAULT under test.
pub struct MinimalGraph;

impl rigger::contextgraph::ContextGraph for MinimalGraph {
    context_graph_reads_nothing!();
}

/// The record half `records` read as a context graph with no tree beside it: the composed view
/// over an empty code view, whose label describes the empty tree.
pub fn records_graph(
    records: &dyn rigger::contextgraph::Neighbors,
) -> rigger::composed::Composed<'_> {
    view_graph(records, &empty_view())
}

/// The code view of a tree that holds no file.
pub fn empty_view() -> rigger::code_view::FactsView {
    rigger::code_view::FactsView::new(view_stamp("empty", 0, 0), Vec::new())
}

/// The stamp of a test's code view of the tree `tree`, read by an extractor of `fingerprint`.
fn view_stamp(tree: &str, fingerprint: u64, seq: u64) -> rigger::code_facts::Stamp {
    rigger::code_facts::Stamp {
        tip: rigger::code_facts::Tip {
            head: "main".to_string(),
            commit: None,
            tree: tree.to_string(),
        },
        fingerprint,
        seq,
    }
}

/// What a reader knows of a worktree that matches the tree its view describes.
pub fn matching_honesty() -> rigger::composed::Honesty {
    rigger::composed::Honesty {
        worktree: "the worktree".to_string(),
        compared: rigger::code_view::Compared::Overlaid(0),
        behind: None,
    }
}

/// The record half `records` composed with `view`, read from a worktree that matches its tree.
pub fn view_graph<'r>(
    records: &'r dyn rigger::contextgraph::Neighbors,
    view: &dyn rigger::code_view::CodeView,
) -> rigger::composed::Composed<'r> {
    rigger::composed::Composed::new(
        records,
        view,
        rigger::code_view::ViewFilter::default(),
        matching_honesty(),
    )
    .expect("a view composes")
}

/// `records` composed with `view` under `tests` by each code half the composition root wires,
/// named: the whole one, and the one resolved only near the ids it is asked about.
pub fn halves<'r>(
    records: &'r rigger::composed::Indexed,
    view: &'r rigger::code_view::FactsView,
    tests: rigger::code_view::Tests,
) -> [(&'static str, Box<dyn ContextGraph + 'r>); 2] {
    use rigger::composed::Composed;
    let filter = rigger::code_view::ViewFilter { tests };
    let whole = Composed::new(records, view, filter, matching_honesty()).unwrap();
    let near = Composed::near(records, view, filter, matching_honesty(), None).unwrap();
    [("whole", Box::new(whole)), ("near", Box::new(near))]
}

/// The code view of a tree holding exactly `files`, each `(path, source text)` pair read into its
/// facts by `extract` as the code store reads a file.
pub fn files_view(
    extract: &impl rigger::code_view::Extract,
    files: &[(&str, &str)],
) -> rigger::code_view::FactsView {
    let facts = files
        .iter()
        .map(|(path, text)| {
            let entry = rigger::code_view::Entry {
                path: path.to_string(),
                blob: String::new(),
            };
            extract.extract(&entry, text.as_bytes())
        })
        .collect();
    rigger::code_view::FactsView::new(view_stamp("files", extract.fingerprint(), 1), facts)
}

/// An extractor with no doc rule of its own, so it keeps [`Extract::doc_text`]'s default.
///
/// [`Extract::doc_text`]: rigger::code_view::Extract::doc_text
pub struct NoDocRule;

impl rigger::code_view::Extract for NoDocRule {
    fn fingerprint(&self) -> u64 {
        0
    }

    fn extract(
        &self,
        entry: &rigger::code_view::Entry,
        _bytes: &[u8],
    ) -> rigger::code_facts::FileFacts {
        rigger::code_facts::FileFacts {
            path: entry.path.clone(),
            ..Default::default()
        }
    }
}

/// The subgraph `depth` hops around `seeds` that `records` composed with the code view of a tree
/// holding exactly `files` ([`files_view`], read by `extract`) serves: the extractor and
/// composition an end-to-end test drives.
pub fn files_subgraph(
    records: &dyn rigger::contextgraph::Neighbors,
    extract: &impl rigger::code_view::Extract,
    files: &[(&str, &str)],
    seeds: &[&str],
    depth: i64,
) -> Graph {
    let view = files_view(extract, files);
    let seeds: Vec<String> = seeds.iter().map(|s| s.to_string()).collect();
    ContextGraph::subgraph(&view_graph(records, &view), &seeds, depth).unwrap()
}

/// A view with the groupings a store computes beside its facts.
pub struct Grouped {
    pub facts: rigger::code_view::FactsView,
    pub groupings: rigger::code_view::Groupings,
}

impl rigger::code_view::CodeView for Grouped {
    fn stamp(&self) -> &rigger::code_facts::Stamp {
        self.facts.stamp()
    }
    fn files(&self) -> Box<dyn Iterator<Item = rigger::code_view::FileRef<'_>> + '_> {
        self.facts.files()
    }
    fn file(&self, path: &str) -> Option<std::borrow::Cow<'_, rigger::code_facts::FileFacts>> {
        self.facts.file(path)
    }
    fn defs_named(
        &self,
        leaf: &str,
    ) -> Box<dyn Iterator<Item = rigger::code_view::DefRef<'_>> + '_> {
        self.facts.defs_named(leaf)
    }
    fn mentions_named(
        &self,
        leaf: &str,
    ) -> Box<dyn Iterator<Item = rigger::code_view::MentionRef<'_>> + '_> {
        self.facts.mentions_named(leaf)
    }
    fn groupings(&self) -> &rigger::code_view::Groupings {
        &self.groupings
    }
}

/// The code view of a tree whose files hold exactly `facts`, planted as an extractor would read
/// them: the facts a reader's rule is exercised over without a language's extractor.
pub fn facts_view(facts: Vec<rigger::code_facts::FileFacts>) -> rigger::code_view::FactsView {
    rigger::code_view::FactsView::new(view_stamp("facts", 0, 1), facts)
}

/// The code view of a tree by the parts its code and its documents are in: `groups` and `concepts`, each by
/// its members, named by the first of them and numbered in their order; `cites`, each a document or a comment
/// with what it cites; and `others`, which are in no part. Every file of any of these ids holds each
/// definition, document and comment that one of them names in it; one that ends `.md` is a document's.
pub fn view_of_parts(
    groups: &[&[&str]],
    concepts: &[&[&str]],
    cites: &[(&str, &str)],
    others: &[&str],
) -> Grouped {
    use rigger::code_facts::{DocConcept, DocLink, FileFacts, Half};
    use rigger::code_view::{Cluster, Groupings};
    use rigger::contextgraph::query::{referenced_id, split_id};
    let held = groups.concat().into_iter().chain(concepts.concat());
    let held = held.chain(cites.iter().map(|(from, _)| *from));
    let mut of_file: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for id in held.chain(others.iter().copied()) {
        if referenced_id(id) == id {
            let file = split_id(id).0.split('#').next().unwrap();
            let ids = of_file.entry(file).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    let facts = of_file.into_iter().map(|(file, ids)| {
        let defs = ids
            .iter()
            .filter_map(|id| Some((split_id(id).1?, "function")));
        let is_document = file.ends_with(".md");
        let told = ids.iter().filter(|id| is_document || id.contains('#'));
        let links = cites.iter().filter(|(from, _)| ids.contains(from));
        FileFacts {
            half: if is_document {
                Half::Design
            } else {
                Half::Code
            },
            doc_concepts: told
                .map(|id| DocConcept {
                    kind: rigger::contextgraph::KIND_DESIGN_DOC.to_string(),
                    id: id.to_string(),
                    title: id.to_string(),
                })
                .collect(),
            doc_links: links
                .map(|(from, to)| DocLink {
                    from: from.to_string(),
                    rel: rigger::contextgraph::REL_SPECIFIES.to_string(),
                    to: to.to_string(),
                })
                .collect(),
            ..planted_file(file, &defs.collect::<Vec<_>>(), &[], &[])
        }
    });
    let numbered = |kind: &str, parts: &[&[&str]]| {
        let part = |(at, members): (usize, &&[&str])| Cluster {
            id: format!("{kind}/1/{at}"),
            label: members[0].to_string(),
            resolution: 1.0,
            hash: String::new(),
            members: members.iter().map(|member| member.to_string()).collect(),
        };
        parts.iter().enumerate().map(part).collect()
    };
    let groupings = Groupings {
        communities: numbered("community", groups),
        concepts: numbered("concept", concepts),
    };
    Grouped {
        facts: facts_view(facts.collect()),
        groupings,
    }
}

/// A planted Rust file at `path`, as its extractor would read it: each `(leaf, kind)` of `defs` a
/// file-level definition on its own line from line 1, each `(caller, callee)` of `calls` a call to
/// `callee` inside the definition named `caller` on that definition's line, and each of `refs` a
/// caller-less reference to the name on line 1. A file under `tests/` is test scope, as the registry's
/// path rule reads it.
pub fn planted_file(
    path: &str,
    defs: &[(&str, &str)],
    calls: &[(&str, &str)],
    refs: &[&str],
) -> rigger::code_facts::FileFacts {
    use rigger::code_facts::{Def, FileFacts, Mention, MentionKind, Scope};
    let index_of = |leaf: &str| {
        defs.iter()
            .position(|(name, _)| *name == leaf)
            .unwrap_or_else(|| panic!("{path}: no definition {leaf} holds a call"))
    };
    let mention = |enclosing: Option<u32>, leaf: &str, kind: MentionKind, line: u32| Mention {
        enclosing,
        name: leaf.to_string(),
        leaf: leaf.to_string(),
        kind,
        line,
        test: false,
    };
    let calls = calls.iter().map(|(caller, callee)| {
        let at = index_of(caller) as u32;
        mention(Some(at), callee, MentionKind::Call, at + 1)
    });
    let refs = refs
        .iter()
        .map(|leaf| mention(None, leaf, MentionKind::Call, 1));
    FileFacts {
        path: path.to_string(),
        lang: "rust".to_string(),
        scope: if path.starts_with("tests/") {
            Scope::Test
        } else {
            Scope::Product
        },
        defs: defs
            .iter()
            .zip(1u32..)
            .map(|((leaf, kind), line)| Def {
                local: leaf.to_string(),
                leaf: leaf.to_string(),
                kind: kind.to_string(),
                line,
                end_line: line,
                parent: None,
                test: false,
                doc: None,
            })
            .collect(),
        mentions: calls.chain(refs).collect(),
        ..Default::default()
    }
}

/// `file` with each `(enclosing, name, leaf)` of `mentions` added as a mention of `kind` written
/// `name`, of the leaf `leaf`, on line 1, inside the definition named `enclosing`, or at file
/// level when that is empty.
fn with_mentions(
    mut file: rigger::code_facts::FileFacts,
    kind: rigger::code_facts::MentionKind,
    mentions: &[(&str, &str, &str)],
) -> rigger::code_facts::FileFacts {
    for (enclosing, name, leaf) in mentions {
        let enclosing = (!enclosing.is_empty()).then(|| {
            let at = file.defs.iter().position(|d| d.leaf == *enclosing);
            at.unwrap_or_else(|| {
                panic!(
                    "{}: no definition {enclosing} holds a {kind:?} mention",
                    file.path
                )
            }) as u32
        });
        file.mentions.push(rigger::code_facts::Mention {
            enclosing,
            name: name.to_string(),
            leaf: leaf.to_string(),
            kind: kind.clone(),
            line: 1,
            test: false,
        });
    }
    file
}

/// `file` with each `(enclosing, leaf)` of `refs` added as a mention of `leaf` tagged `tag`
/// ([`with_mentions`]): a reference that calls nothing.
pub fn with_tagged(
    file: rigger::code_facts::FileFacts,
    tag: &str,
    refs: &[(&str, &str)],
) -> rigger::code_facts::FileFacts {
    let refs: Vec<(&str, &str, &str)> = refs.iter().map(|(at, leaf)| (*at, *leaf, *leaf)).collect();
    let kind = rigger::code_facts::MentionKind::Tagged(tag.to_string());
    with_mentions(file, kind, &refs)
}

/// `file` with each `(enclosing, name, leaf)` of `calls` added as a call written `name` of the
/// leaf `leaf` ([`with_mentions`]): a call whose written name may carry a qualifier, as
/// `CodeView.file` does.
pub fn with_calls(
    file: rigger::code_facts::FileFacts,
    calls: &[(&str, &str, &str)],
) -> rigger::code_facts::FileFacts {
    with_mentions(file, rigger::code_facts::MentionKind::Call, calls)
}

/// `file` with each `(enclosing, leaf)` of `uses` added as a `use` of `leaf` ([`with_tagged`]).
pub fn with_uses(
    file: rigger::code_facts::FileFacts,
    uses: &[(&str, &str)],
) -> rigger::code_facts::FileFacts {
    with_tagged(file, rigger::contextgraph::REF_KIND_USE, uses)
}

/// Define `leaf` of `kind` at `line` of `file`, nested in the definition named `parent`: a member
/// whose local name is the parent's local name, `::` and `leaf`, as its extractor reads it.
pub fn define_member(
    file: &mut rigger::code_facts::FileFacts,
    parent: &str,
    leaf: &str,
    kind: &str,
    line: u32,
) {
    let at = file.defs.iter().position(|d| d.leaf == parent);
    let at = at.unwrap_or_else(|| panic!("{}: no definition {parent} holds {leaf}", file.path));
    let local = format!("{}::{leaf}", file.defs[at].local);
    file.defs.push(rigger::code_facts::Def {
        local,
        leaf: leaf.to_string(),
        kind: kind.to_string(),
        line,
        end_line: line,
        parent: Some(at as u32),
        test: false,
        doc: None,
    });
}

/// A planted tree: the files a test's code view holds, each built up as its extractor would read
/// it - a design doc for a `.md` path, a Rust file ([`planted_file`]) otherwise.
#[derive(Default)]
pub struct PlantedTree {
    pub files: Vec<rigger::code_facts::FileFacts>,
}

impl PlantedTree {
    /// The planted file at `path`, added empty when the tree holds none.
    pub fn file(&mut self, path: &str) -> &mut rigger::code_facts::FileFacts {
        if let Some(i) = self.files.iter().position(|f| f.path == path) {
            return &mut self.files[i];
        }
        let mut file = planted_file(path, &[], &[], &[]);
        if path.ends_with(".md") {
            file.lang = "markdown".to_string();
            file.half = rigger::code_facts::Half::Design;
        }
        self.files.push(file);
        self.files.last_mut().unwrap()
    }

    /// Define the file-level `leaf` of `kind` at `line` of `path`.
    pub fn define(&mut self, path: &str, leaf: &str, kind: &str, line: u32) {
        self.file(path).defs.push(rigger::code_facts::Def {
            local: leaf.to_string(),
            leaf: leaf.to_string(),
            kind: kind.to_string(),
            line,
            end_line: line,
            parent: None,
            test: false,
            doc: None,
        });
    }

    /// The design-intent concept `id` of `kind` titled `title`, yielded by the document `id`
    /// names (its text before any `#`).
    pub fn concept(&mut self, kind: &str, id: &str, title: &str) {
        let doc = id.split('#').next().unwrap();
        self.file(doc)
            .doc_concepts
            .push(rigger::code_facts::DocConcept {
                kind: kind.to_string(),
                id: id.to_string(),
                title: title.to_string(),
            });
    }

    /// A design-intent link of `rel` from the concept `from` to the tree file `to`, yielded by
    /// the document `from` names.
    pub fn link(&mut self, from: &str, rel: &str, to: &str) {
        self.file(to);
        let doc = from.split('#').next().unwrap();
        self.file(doc).doc_links.push(rigger::code_facts::DocLink {
            from: from.to_string(),
            rel: rel.to_string(),
            to: to.to_string(),
        });
    }

    /// A design-intent concept plus a typed code-binding link of `rel` to the tree file `to`, so
    /// a traversal seeded on `to` reaches the concept.
    pub fn design_intent(&mut self, kind: &str, id: &str, title: &str, rel: &str, to: &str) {
        self.concept(kind, id, title);
        self.link(id, rel, to);
    }

    /// The code view of the planted tree.
    pub fn view(&self) -> rigger::code_view::FactsView {
        facts_view(self.files.clone())
    }

    /// The subgraph `depth` hops around `seeds` that `records` composed with the planted tree
    /// serves.
    pub fn subgraph(
        &self,
        records: &dyn rigger::contextgraph::Neighbors,
        seeds: &[String],
        depth: i64,
    ) -> Graph {
        ContextGraph::subgraph(&view_graph(records, &self.view()), seeds, depth).unwrap()
    }
}

/// An opener of the record half composed with the code view it holds ([`view_graph`]), whatever
/// the filter: the context a test wires where the composition root wires the code store's.
pub struct ViewedRecords<'a, V = rigger::code_view::FactsView> {
    pub records: &'a dyn rigger::contextgraph::Neighbors,
    pub view: V,
}

impl<V: rigger::code_view::CodeView> rigger::contextgraph::OpenGraph for ViewedRecords<'_, V> {
    /// A copy of the view it holds, compared with a worktree that matches its tree.
    fn head(&self) -> Result<rigger::code_view::Head, String> {
        let files = (self.view.files())
            .filter_map(|f| self.view.file(f.path))
            .map(std::borrow::Cow::into_owned)
            .collect();
        Ok(matching_head(Grouped {
            facts: rigger::code_view::FactsView::new(self.view.stamp().clone(), files),
            groupings: self.view.groupings().clone(),
        }))
    }

    fn head_in(&self, worktree: &std::path::Path) -> Result<rigger::code_view::Head, String> {
        self.head().map(|head| opened_in(head, worktree))
    }

    fn open_on(
        &self,
        head: &rigger::code_view::Head,
        _filter: rigger::code_view::ViewFilter,
    ) -> Result<Box<dyn ContextGraph + '_>, rigger::contextgraph::Error> {
        Ok(Box::new(view_graph(self.records, &*head.view)))
    }
}

/// The head of `view`, compared with a worktree that matches its tree.
pub fn matching_head(view: impl rigger::code_view::CodeView + 'static) -> rigger::code_view::Head {
    rigger::code_view::Head {
        view: Box::new(view),
        compared: rigger::code_view::Compared::Overlaid(0),
        behind: None,
        worktree: std::path::PathBuf::new(),
        extract: None,
    }
}

/// What opens the code view for an emit that needs none.
pub fn no_head() -> Result<rigger::code_view::Head, String> {
    panic!("the code view was opened")
}

/// `head` as opened for `worktree`: a double's [`OpenGraph::head_in`] over the head it opens.
///
/// [`OpenGraph::head_in`]: rigger::contextgraph::OpenGraph::head_in
pub fn opened_in(
    head: rigger::code_view::Head,
    worktree: &std::path::Path,
) -> rigger::code_view::Head {
    rigger::code_view::Head {
        worktree: worktree.to_path_buf(),
        ..head
    }
}

/// An opener of the record half it holds read as [`records_graph`], whatever the filter: the
/// context a test wires where the composition root wires the code store's.
pub struct RecordsOnly<'a>(pub &'a dyn rigger::contextgraph::Neighbors);

impl rigger::contextgraph::OpenGraph for RecordsOnly<'_> {
    /// A view that holds no file, as [`records_graph`] composes over.
    fn head(&self) -> Result<rigger::code_view::Head, String> {
        Ok(matching_head(empty_view()))
    }

    fn head_in(&self, worktree: &std::path::Path) -> Result<rigger::code_view::Head, String> {
        self.head().map(|head| opened_in(head, worktree))
    }

    fn open_on(
        &self,
        head: &rigger::code_view::Head,
        _filter: rigger::code_view::ViewFilter,
    ) -> Result<Box<dyn ContextGraph + '_>, rigger::contextgraph::Error> {
        Ok(Box::new(view_graph(self.0, &*head.view)))
    }
}

/// The context graph's reads over a record half, read as [`records_graph`]: for a test that folds
/// records and reads them back.
pub trait RecordsRead {
    fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, rigger::contextgraph::Error>;
    fn calls(
        &self,
        seed: &[String],
        direction: Direction,
        depth: i64,
        tier_floor: &str,
    ) -> Result<CallGraph, rigger::contextgraph::Error>;
    fn locate(
        &self,
        entity: &str,
    ) -> Result<rigger::contextgraph::Located, rigger::contextgraph::Error>;
    fn resolve(&self, mention: &str) -> Result<Option<String>, rigger::contextgraph::Error>;
    fn nodes_of_kind(&self, kind: &str) -> Result<Vec<Node>, rigger::contextgraph::Error>;
}

impl<T: rigger::contextgraph::Neighbors> RecordsRead for T {
    fn subgraph(&self, seed: &[String], depth: i64) -> Result<Graph, rigger::contextgraph::Error> {
        rigger::contextgraph::ContextGraph::subgraph(&records_graph(self), seed, depth)
    }
    fn calls(
        &self,
        seed: &[String],
        direction: Direction,
        depth: i64,
        tier_floor: &str,
    ) -> Result<CallGraph, rigger::contextgraph::Error> {
        rigger::contextgraph::ContextGraph::calls(
            &records_graph(self),
            seed,
            direction,
            depth,
            tier_floor,
        )
    }
    fn locate(
        &self,
        entity: &str,
    ) -> Result<rigger::contextgraph::Located, rigger::contextgraph::Error> {
        rigger::contextgraph::ContextGraph::locate(&records_graph(self), entity)
    }
    fn resolve(&self, mention: &str) -> Result<Option<String>, rigger::contextgraph::Error> {
        rigger::contextgraph::ContextGraph::resolve(&records_graph(self), mention)
    }
    fn nodes_of_kind(&self, kind: &str) -> Result<Vec<Node>, rigger::contextgraph::Error> {
        rigger::contextgraph::ContextGraph::nodes_of_kind(&records_graph(self), kind)
    }
}

/// The id of spoke `i` of a many-spoke graph fixture: a code entity in `file`, zero-padded so the
/// ids sort in spoke order.
pub fn spoke_id(file: &str, i: usize) -> String {
    format!("{file}::s{i:05}")
}

/// Every `GOVERNS` edge in `graph_edges` as a sorted `(from, to, source, valid_from)` list.
pub fn governs(graph_edges: &[Edge]) -> Vec<(String, String, u64, i64)> {
    let mut out: Vec<_> = graph_edges
        .iter()
        .filter(|e| e.rel == rigger::contextgraph::REL_GOVERNS)
        .map(|e| (e.from.clone(), e.to.clone(), e.source, e.valid_from))
        .collect();
    out.sort();
    out
}

/// The tier of the one edge with relation `rel` landing on `to`, out of a subgraph.
pub fn edge_tier(g: &Graph, rel: &str, to: &str) -> String {
    let matches: Vec<&Edge> = g
        .edges
        .iter()
        .filter(|e| e.rel == rel && e.to == to)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one {rel} edge to {to}; got {matches:?}"
    );
    matches[0].tier.to_string()
}

/// The call walk of `p` from `seed` in `direction`, five hops deep, at the inferred floor.
pub fn call_walk(p: &dyn ContextGraph, seed: &str, direction: Direction) -> CallGraph {
    p.calls(&[seed.to_string()], direction, 5, TIER_INFERRED)
        .unwrap()
}

/// The ids of the files the UP view of `p` from `seed` lists referenced but not called.
pub fn referenced_not_called_ids(p: &dyn ContextGraph, seed: &str) -> Vec<String> {
    let up = call_walk(p, seed, Direction::Up);
    up.referenced_not_called.into_iter().map(|n| n.id).collect()
}

/// The reached nodes of a `CallGraph` carrying a frontier, each with its candidates, sorted.
pub fn call_frontiers(cg: &CallGraph) -> Vec<(String, Vec<String>)> {
    let mut marked: Vec<(String, Vec<String>)> = cg
        .nodes
        .iter()
        .filter_map(|n| Some((n.node.id.clone(), n.frontier.clone()?)))
        .collect();
    marked.sort();
    marked
}

/// The reached node ids of a `CallGraph`, sorted, for a stable membership assertion.
pub fn call_node_ids(cg: &CallGraph) -> Vec<String> {
    let mut v: Vec<String> = cg.nodes.iter().map(|n| n.node.id.clone()).collect();
    v.sort();
    v
}

/// The `(from, to)` endpoints of a `CallGraph`'s edges, sorted.
pub fn call_edge_pairs(cg: &CallGraph) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = cg
        .edges
        .iter()
        .map(|e| (e.edge.from.clone(), e.edge.to.clone()))
        .collect();
    v.sort();
    v
}

/// The layer a `CallGraph` places node `id` at, if it holds it.
pub fn call_layer(cg: &CallGraph, id: &str) -> Option<i64> {
    cg.nodes.iter().find(|n| n.node.id == id).map(|n| n.layer)
}

/// Whether a `CallGraph`'s `from -> to` edge is a back edge, if it holds one.
pub fn call_back_edge(cg: &CallGraph, from: &str, to: &str) -> Option<bool> {
    cg.edges
        .iter()
        .find(|e| e.edge.from == from && e.edge.to == to)
        .map(|e| e.back)
}

/// A code entity `combat.rs::fire` carrying a governing decision `d1`, an ABOUT finding `f1`, an
/// ABOUT lesson `l1` (build-process memory, which the memory rail excludes) and its own live
/// `REALIZES` edge to the concept `concept/combat` (the direction a MEMBER carries toward the
/// concept it realizes). A second, unrelated file `other.rs` carries none of it, for the empty
/// case.
pub fn subject_graph() -> Graph {
    let rel = |from: &str, to: &str, rel: &str| edge(from, to, rel, TIER_INFERRED);
    Graph {
        nodes: vec![
            plain("combat.rs::fire", KIND_CODE_ENTITY),
            plain("other.rs", KIND_FILE),
            summarized_node("d1", KIND_DECISION, "use the shared authority"),
            summarized_node("f1", KIND_FINDING, "the finding content"),
            summarized_node("l1", KIND_LESSON, "the lesson content"),
            node_with_attrs(
                "concept/combat",
                KIND_CONCEPT,
                &[("label", "combat resolution")],
            ),
        ],
        edges: vec![
            rel("d1", "combat.rs::fire", REL_GOVERNS),
            rel("f1", "combat.rs::fire", REL_ABOUT),
            rel("l1", "combat.rs::fire", REL_ABOUT),
            rel("combat.rs::fire", "concept/combat", REL_REALIZES),
        ],
    }
}

/// A code-entity DEFINITION node: its `name` attr marks it a real definition (not a bare
/// placeholder), exactly as the extraction fold records.
pub fn def_node(id: &str, name: &str) -> Node {
    node_with_optional_attrs(
        id,
        KIND_CODE_ENTITY,
        &[("title", None), ("name", Some(name))],
    )
}

/// A code-entity node whose `name` attr is present and EMPTY: no definition, since an empty name
/// reads as absent (spec 119), so it resolves as a bare placeholder does.
pub fn empty_named_node(id: &str) -> Node {
    node_with_attrs(id, KIND_CODE_ENTITY, &[("name", "")])
}

/// A code-entity definition named by its id's leaf (`src/a.rs::foo` named `foo`): [`def_node`]
/// over [`split_id`]'s rest half, the shape the extraction fold gives a flat definition.
pub fn leaf_named_node(id: &str) -> Node {
    def_node(id, split_id(id).1.expect("a code-entity id holds `::`"))
}

/// A small two-module + decision graph a route dispatch is proven over: the named definitions
/// ([`leaf_named_node`]) `src/a/mod.rs::foo` and `::bar` and `src/b/mod.rs::baz`, and a decision
/// `d1`, with the live references `foo -> bar` (one file), `bar -> baz` (across files) and
/// `d1 -> foo` (touching the decision no file cluster holds).
pub fn two_module_graph() -> Graph {
    let refs = |from: &str, to: &str| edge(from, to, REL_REFERENCES, TIER_EXTRACTED);
    Graph {
        nodes: vec![
            leaf_named_node("src/a/mod.rs::foo"),
            leaf_named_node("src/a/mod.rs::bar"),
            leaf_named_node("src/b/mod.rs::baz"),
            plain("d1", KIND_DECISION),
        ],
        edges: vec![
            refs("src/a/mod.rs::foo", "src/a/mod.rs::bar"),
            refs("src/a/mod.rs::bar", "src/b/mod.rs::baz"),
            refs("d1", "src/a/mod.rs::foo"),
        ],
    }
}

/// A code-entity DEFINITION node of code kind `kind`, named by its id's leaf ([`leaf_named_node`]):
/// what the extraction fold records for a definition of that kind.
pub fn kinded_def_node(id: &str, kind: &str) -> Node {
    let mut node = leaf_named_node(id);
    node.attrs.insert("kind".to_string(), kind.to_string());
    node
}

/// The community a test built by [`one_community_graph`] holds its members in, and the first
/// community the seeded community fixture labels.
pub const ONE_COMMUNITY: &str = "community/1/0";

/// A code kind string outside `CODE_KIND_PRECEDENCE`, which ranks with `other`.
pub const UNLISTED_KIND: &str = "alien";
/// A second code kind string outside `CODE_KIND_PRECEDENCE`, sorting after [`UNLISTED_KIND`] and
/// `other`.
pub const LATER_UNLISTED_KIND: &str = "zeta";

/// A graph of the one community node `community` followed by `members`, each held by a live
/// inferred `IN_COMMUNITY` edge in `members` order: the subject a re-projection folds.
pub fn one_community_graph(community: &str, members: Vec<Node>) -> Graph {
    let edges = members
        .iter()
        .map(|m| edge(&m.id, community, REL_IN_COMMUNITY, TIER_INFERRED))
        .collect();
    let mut nodes = vec![plain(community, KIND_COMMUNITY)];
    nodes.extend(members);
    Graph { nodes, edges }
}

/// The `file` row of the card [`card`] gives `id` in `graph`: `None` when `id` has no card or its
/// card names no file.
pub fn card_file(graph: &Graph, id: &str) -> Option<String> {
    card(graph, id).and_then(|c| c.file)
}

/// THE MEMBER RULE's nested method (spec 119): a definition two levels into its file `a.rs`.
pub const NESTED_METHOD: &str = "a.rs::T::new";
/// The flat id `<file>::<leaf>` of [`NESTED_METHOD`]'s leaf in its file: the id a decision holds
/// by leaf alone.
pub const FLAT_LEAF_ID: &str = "a.rs::new";
/// A file-level definition beside [`NESTED_METHOD`] in its file.
pub const FILE_MATE: &str = "a.rs::mate";
/// The placeholder of [`NESTED_METHOD`]'s leaf in its file: a nameless code entity.
pub const LEAF_PLACEHOLDER: &str = "a.rs::%new";
/// A bare parent in [`NESTED_METHOD`]'s file: a nameless code entity a child's parent edge made.
pub const BARE_PARENT: &str = "a.rs::P";
/// An `artifact` in [`NESTED_METHOD`]'s file range, the kind a finding's mention settles.
pub const RANGE_ARTIFACT: &str = "a.rs::x";
/// A target of the extensionless file `Makefile`.
pub const MAKE_TARGET: &str = "Makefile::all";
/// A definition whose file no node of [`member_graph`] holds.
pub const FILELESS_MEMBER: &str = "c.rs::U::run";

/// The file half of the code-entity id `id` ([`split_id`]): the file it is a member of.
pub fn file_half(id: &str) -> &str {
    split_id(id).0
}

/// The file declaring `mod x;` (spec 117, MODULE ROOTS AT READ).
pub const DECLARING_FILE: &str = "src/lib.rs";
/// The `mod` node of [`DECLARING_FILE`]'s `mod x;`.
pub const MOD_NODE: &str = "src/lib.rs::x";
/// The first candidate file of [`MOD_NODE`]'s declaration.
pub const MODULE_FILE: &str = "src/x.rs";
/// The second candidate file of [`MOD_NODE`]'s declaration, the directory-module form.
pub const DIR_MODULE_FILE: &str = "src/x/mod.rs";
/// The fn `y` a module file defines, here [`MODULE_FILE`]'s.
pub const MODULE_FN: &str = "src/x.rs::y";

/// A module declaration's graph (spec 117): [`DECLARING_FILE`] containing [`MOD_NODE`], whose
/// module row's `CONTAINS` reaches the `file` node [`MODULE_FILE`].
pub fn module_graph() -> Graph {
    Graph {
        nodes: vec![
            plain(DECLARING_FILE, KIND_FILE),
            kinded_def_node(MOD_NODE, CODE_KIND_MODULE),
            plain(MODULE_FILE, KIND_FILE),
        ],
        edges: vec![
            edge(DECLARING_FILE, MOD_NODE, REL_CONTAINS, TIER_EXTRACTED),
            edge(MOD_NODE, MODULE_FILE, REL_CONTAINS, TIER_EXTRACTED),
        ],
    }
}

/// The one live module edge from [`MOD_NODE`] onto `file`, `extracted`, as `(from, to, tier)`.
pub fn declared(file: &str) -> Vec<(String, String, String)> {
    declared_edges(&[(MOD_NODE, file)])
}

/// The live module edges `pairs` names, each `(mod node, file)` pair one `extracted` `CONTAINS`,
/// as `(from, to, tier)`, sorted.
pub fn declared_edges(pairs: &[(&str, &str)]) -> Vec<(String, String, String)> {
    let mut edges: Vec<_> = (pairs.iter())
        .map(|(from, to)| (from.to_string(), to.to_string(), TIER_EXTRACTED.to_string()))
        .collect();
    edges.sort();
    edges
}

/// THE MEMBER RULE's graph (spec 119), holding no edge, so no `CONTAINS` reaches any node: the
/// file of [`NESTED_METHOD`] beside that method, [`FILE_MATE`], [`LEAF_PLACEHOLDER`], [`BARE_PARENT`] and
/// [`RANGE_ARTIFACT`]; the file of [`MAKE_TARGET`] beside that target; and [`FILELESS_MEMBER`].
/// Each definition and the artifact carry their path's leaf as `name` ([`def_node`]), so only the
/// artifact's kind keeps it from membership.
pub fn member_graph() -> Graph {
    let named = |id: &str| def_node(id, path_leaf(id));
    let mut artifact = named(RANGE_ARTIFACT);
    artifact.kind = KIND_ARTIFACT.to_string();
    Graph {
        nodes: vec![
            plain(file_half(NESTED_METHOD), KIND_FILE),
            named(NESTED_METHOD),
            named(FILE_MATE),
            plain(LEAF_PLACEHOLDER, KIND_CODE_ENTITY),
            plain(BARE_PARENT, KIND_CODE_ENTITY),
            artifact,
            plain(file_half(MAKE_TARGET), KIND_FILE),
            named(MAKE_TARGET),
            named(FILELESS_MEMBER),
        ],
        edges: Vec::new(),
    }
}
