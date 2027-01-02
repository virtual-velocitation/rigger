//! The code half resolved near the ids a reader asks about (section 6.3 of the code store
//! addendum): a neighbourhood answer reads the facts that can assert something about its ids,
//! never the whole tree.
//!
//! Resolving a view whole folds what every file asserts ([`crate::code_graph`]). What a file
//! asserts about an id is fixed by the rules: a code id is asserted by its own file, by the files
//! whose mentions of one of its leaves land on it from elsewhere (a tagged reference, a qualified
//! call, and with tests shown a test call), by the files declaring it as a module, and by the
//! design and workflow facts that name it. So an id's node and edges are the whole graph's when
//! exactly those assertions are folded, in file order, under the same filter; its proofs are the
//! test calls of its leaves; and its groupings are read from the view's groupings by id. Each
//! file's assertions are read once and kept for the answer.

use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::code_facts::{Bound, FileFacts, Half, MentionKind, Recorded};
use crate::code_graph::{Asserts, Builder, CodeGraph};
use crate::code_view::{
    Cluster, CodeView, FileRef, Groupings, SettledHalf, Tests, ViewFilter, SETTLED_FILTER,
};
use crate::composed::{
    binds_leaf, cluster_files, id_binds_leaf, in_file, named_by, ordered, provers_of, CodeHalf,
    Indexed,
};
use crate::contextgraph::query::{
    entity_id, is_path_qualified, leaf_of, member_file, path_leaf, placeholder_cut, placeholder_id,
    split_id, split_path,
};
use crate::contextgraph::{
    edges_to, holds_attachment, Edge, Error, Graph, Neighbors, Node, Referrer, Use, KIND_ARTIFACT,
    KIND_CODE_ENTITY, KIND_COMMUNITY, KIND_CONCEPT, KIND_FILE, PLACEHOLDER_SIGIL, REL_IN_COMMUNITY,
    REL_REALIZES, REL_TESTS, TIER_INFERRED,
};
use crate::resolve::{
    def_leaves, local_leaves, IntentLink, IntentNode, ProofCall, Resolver, INTENT_KINDS,
};
use crate::test_view::TESTS_ATTR;

/// The groupings' two arms, in the order they are joined: each cluster's node kind and the
/// relation a member holds to it.
const ARMS: [(&str, &str); 2] = [
    (KIND_COMMUNITY, REL_IN_COMMUNITY),
    (KIND_CONCEPT, REL_REALIZES),
];

/// The concepts' arm.
const CONCEPTS: usize = 1;

/// One assertion a code file makes.
enum Said {
    Node {
        id: String,
        kind: &'static str,
        attrs: Vec<(&'static str, String)>,
        test: bool,
    },
    Link {
        from: String,
        rel: &'static str,
        to: String,
        tier: &'static str,
        test: bool,
    },
}

/// One assertion a design or workflow file writes, as written: whether it is test code is
/// settled as it is replayed ([`CodeGraph::intent_node`], [`CodeGraph::intent_link`]).
enum Written {
    Node(IntentNode),
    Link(IntentLink),
}

/// What one file asserts, in the order asserted, with the assertions touching each id.
struct Fragment<S = Said> {
    said: Vec<S>,
    touching: FxHashMap<String, Vec<u32>>,
}

impl<S> Default for Fragment<S> {
    fn default() -> Self {
        Self {
            said: Vec::new(),
            touching: FxHashMap::default(),
        }
    }
}

impl<S> Fragment<S> {
    /// Holds `said`, which touches `from` and `to`.
    fn hold(&mut self, said: S, from: &str, to: &str) {
        self.said.push(said);
        self.touch(from);
        if to != from {
            self.touch(to);
        }
    }

    /// The last assertion held touches `id`.
    fn touch(&mut self, id: &str) {
        let at = self.said.len() as u32 - 1;
        match self.touching.get_mut(id) {
            Some(held) => held.push(at),
            None => {
                self.touching.insert(id.to_string(), vec![at]);
            }
        }
    }

    /// The assertions touching `id`, in the order held.
    fn said_touching(&self, id: &str) -> impl Iterator<Item = &S> {
        let places = self.touching.get(id).into_iter().flatten();
        places.map(|&at| &self.said[at as usize])
    }
}

impl Fragment {
    /// The assertions touching `id`, folded into `b` in the order said.
    fn replay(&self, id: &str, b: &mut Builder) {
        for said in self.said_touching(id) {
            match said {
                Said::Node {
                    id,
                    kind,
                    attrs,
                    test,
                } => b.node(id, kind, attrs.iter().cloned(), *test),
                Said::Link {
                    from,
                    rel,
                    to,
                    tier,
                    test,
                } => Asserts::link(b, from, rel, to, tier, *test),
            }
        }
    }
}

impl Fragment<Written> {
    /// What the design or workflow file `facts` writes ([`Resolver::intent`]).
    fn written(graph: &CodeGraph, facts: &FileFacts) -> Self {
        let (nodes, links) = graph.resolver().intent(facts);
        let mut fragment = Self::default();
        for n in nodes {
            let id = n.id.clone();
            fragment.hold(Written::Node(n), &id, &id);
        }
        for l in links {
            let (from, to) = (l.from.clone(), l.to.clone());
            fragment.hold(Written::Link(l), &from, &to);
        }
        fragment
    }

    /// The assertions touching `id`, settled and folded into `b` in the order written.
    fn replay(&self, id: &str, graph: &CodeGraph, b: &mut Builder) {
        for written in self.said_touching(id) {
            match written {
                Written::Node(n) => graph.intent_node(n, b),
                Written::Link(l) => graph.intent_link(l, b),
            }
        }
    }
}

impl Asserts for Fragment {
    fn node(
        &mut self,
        id: &str,
        kind: &'static str,
        attrs: impl IntoIterator<Item = (&'static str, String)>,
        test: bool,
    ) {
        let said = Said::Node {
            id: id.to_string(),
            kind,
            attrs: attrs.into_iter().collect(),
            test,
        };
        self.hold(said, id, id);
    }
    fn link(&mut self, from: &str, rel: &'static str, to: &str, tier: &'static str, test: bool) {
        let said = Said::Link {
            from: from.to_string(),
            rel,
            to: to.to_string(),
            tier,
            test,
        };
        self.hold(said, from, to);
    }
}

/// What a code file asserts of its definitions and declarations, with its mentions indexed by
/// the definition enclosing them and by leaf, as places in its mentions in file order.
struct Declared {
    fragment: Fragment,
    enclosed: FxHashMap<u32, Vec<u32>>,
    named: FxHashMap<String, Vec<u32>>,
}

/// The assertions touching one id, folded into a builder in the order said.
struct Touching<'a> {
    id: &'a str,
    b: &'a mut Builder,
}

impl Asserts for Touching<'_> {
    fn node(
        &mut self,
        id: &str,
        kind: &'static str,
        attrs: impl IntoIterator<Item = (&'static str, String)>,
        test: bool,
    ) {
        if id == self.id {
            self.b.node(id, kind, attrs, test);
        }
    }
    fn link(&mut self, from: &str, rel: &'static str, to: &str, tier: &'static str, test: bool) {
        if from == self.id || to == self.id {
            Asserts::link(self.b, from, rel, to, tier, test);
        }
    }
}

/// Which of a file's assertions a source names: its code facts', or its design and workflow
/// facts'. A code file's code assertions come before its intent ones, as the whole graph reads
/// them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Code,
    Intent,
}

/// Which files' assertions a read folds.
#[derive(Clone, Copy)]
struct Reach {
    /// The files whose mentions of one of the id's leaves land on it from elsewhere
    /// ([`State::landing`]).
    landing: bool,
    /// The files declaring the id as a module.
    modules: bool,
}

impl Reach {
    /// This reach's place among the four.
    fn at(self) -> usize {
        usize::from(self.landing) * 2 + usize::from(self.modules)
    }
}

/// The view's groupings, indexed by member and by cluster id.
struct Clusters<'v> {
    arms: [&'v [Cluster]; 2],
    /// Each member's clusters, (arm, place), one per occurrence, in grouping order.
    membership: FxHashMap<&'v str, Vec<(usize, usize)>>,
    /// Each cluster id's clusters, (arm, place), in grouping order.
    ids: FxHashMap<&'v str, Vec<(usize, usize)>>,
}

impl<'v> Clusters<'v> {
    fn new(arms: [&'v [Cluster]; 2]) -> Self {
        let mut membership: FxHashMap<&str, Vec<(usize, usize)>> = FxHashMap::default();
        let mut ids: FxHashMap<&str, Vec<(usize, usize)>> = FxHashMap::default();
        for (arm, clusters) in arms.iter().enumerate() {
            for (at, c) in clusters.iter().enumerate() {
                ids.entry(&c.id).or_default().push((arm, at));
                for m in &c.members {
                    membership.entry(m).or_default().push((arm, at));
                }
            }
        }
        Clusters {
            arms,
            membership,
            ids,
        }
    }

    fn cluster(&self, (arm, at): (usize, usize)) -> &'v Cluster {
        &self.arms[arm][at]
    }

    /// The clusters with the id `id`, (arm, place), in grouping order.
    fn with_id(&self, id: &str) -> &[(usize, usize)] {
        self.ids.get(id).map_or(&[], Vec::as_slice)
    }
}

/// The design and workflow assertions of the view, read when the first id is resolved: few files
/// hold them, and any of them may name any id.
struct Intent {
    /// Each intent-holding file's place and what it writes, in file order.
    fragments: FxHashMap<u32, Fragment<Written>>,
    /// The places whose intent assertions touch each id.
    at: FxHashMap<String, Vec<u32>>,
    /// The ids those assertions touch that bind each leaf.
    leaves: FxHashMap<String, BTreeSet<String>>,
}

/// An id's code node and edges as the whole graph holds them.
struct Resolved {
    node: Option<Node>,
    out: Vec<Edge>,
    incoming: Vec<Edge>,
}

/// The files a resolve folds, by place and part, in file order.
type Sources = Vec<(u32, Part)>;

/// An id's resolves: each distinct set of files folded, with what it resolved to, and the one
/// each reach reads ([`Reach::at`]).
#[derive(Default)]
struct Reads {
    folded: Vec<(Sources, Arc<Resolved>)>,
    reaches: [Option<Arc<Resolved>>; 4],
}

/// What a neighbourhood has read so far.
struct State<'v> {
    view: &'v dyn CodeView,
    graph: CodeGraph<'v>,
    tests: Tests,
    /// The code half the view settles whole, read in place of resolving near an id: offered
    /// under [`SETTLED_FILTER`] alone, the one it is settled under.
    half: Option<&'v dyn SettledHalf>,
    files: Vec<FileRef<'v>>,
    places: FxHashMap<&'v str, u32>,
    intent: Option<Intent>,
    /// The facts of each code file read so far, by place.
    facts: FxHashMap<u32, Arc<Cow<'v, FileFacts>>>,
    /// What each code file read so far asserts of its definitions and declarations, and its
    /// mentions indexed, by place.
    declared: FxHashMap<u32, Arc<Declared>>,
    /// Each file a module declaration reaches, with the places of the files declaring it.
    modules: Option<FxHashMap<String, Vec<u32>>>,
    clusters: Option<Arc<Clusters<'v>>>,
    /// Each id resolved so far.
    resolved: FxHashMap<String, Reads>,
    /// Each (arm, test entity)'s cluster place, the plurality rule's winner.
    attach: FxHashMap<(usize, String), Option<usize>>,
    /// Each code file's test entities with the distinct definitions their calls there prove, by
    /// place.
    proved_in: FxHashMap<u32, Arc<FxHashMap<String, BTreeSet<String>>>>,
    /// The test entities proving each id resolved so far, kept while the filter hides tests.
    provers: FxHashMap<String, Vec<String>>,
    /// Each (arm, cluster id)'s attached test entities, in id order.
    attached: FxHashMap<(usize, String), Arc<Vec<String>>>,
    /// Each (place, id) whose code assertions were read, in the order read.
    #[cfg(test)]
    read_code: Vec<(u32, String)>,
    /// Each place whose proof calls were grouped by caller, in the order grouped.
    #[cfg(test)]
    proof_passes: Vec<u32>,
}

/// The code half of a view under one filter, resolved only near the ids it is asked about, or
/// read from the half the view settles whole when the filter is the default. Its answers are the
/// whole graph's ([`Indexed::resolved`]) but one: it alone answers the ids a path-qualified term
/// locates by what its qualifier keeps ([`CodeHalf::qualified_ids`]), which a half resolved whole
/// leaves none. The reads that need every node (`of_kind`, `whole`) resolve the view whole once.
pub(crate) struct Near<'v> {
    state: Mutex<State<'v>>,
    whole: OnceLock<Indexed>,
}

impl<'v> Near<'v> {
    pub(crate) fn new(view: &'v dyn CodeView, filter: ViewFilter) -> Self {
        let files: Vec<FileRef<'v>> = view.files().collect();
        let places = (files.iter().enumerate())
            .map(|(at, f)| (f.path, at as u32))
            .collect();
        Near {
            state: Mutex::new(State {
                view,
                graph: CodeGraph::new(view, filter),
                tests: filter.tests,
                half: (filter == SETTLED_FILTER)
                    .then(|| view.settled()?.half())
                    .flatten(),
                files,
                places,
                intent: None,
                facts: FxHashMap::default(),
                declared: FxHashMap::default(),
                modules: None,
                clusters: None,
                resolved: FxHashMap::default(),
                attach: FxHashMap::default(),
                proved_in: FxHashMap::default(),
                provers: FxHashMap::default(),
                #[cfg(test)]
                read_code: Vec::new(),
                #[cfg(test)]
                proof_passes: Vec::new(),
                attached: FxHashMap::default(),
            }),
            whole: OnceLock::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State<'v>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The view resolved whole, with its groupings joined on: what [`Indexed`] reads the whole
    /// code half from.
    fn resolved_whole(&self) -> &Indexed {
        self.whole.get_or_init(|| {
            let state = self.state();
            Indexed::resolved(&state.graph, state.view.groupings())
        })
    }
}

impl<'v> State<'v> {
    /// The place of the code file `path`.
    fn code_place(&self, path: &str) -> Option<u32> {
        let &at = self.places.get(path)?;
        (self.files[at as usize].half == Half::Code).then_some(at)
    }

    /// The design and workflow assertions of every file holding them.
    fn intent(&mut self) -> &Intent {
        if self.intent.is_none() {
            let mut fragments = FxHashMap::default();
            let mut at: FxHashMap<String, Vec<u32>> = FxHashMap::default();
            let mut leaves: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
            for (place, f) in self.files.iter().enumerate() {
                if !f.intent {
                    continue;
                }
                let Some(facts) = self.view.intent_facts(f.path) else {
                    continue;
                };
                let fragment = Fragment::written(&self.graph, &facts);
                for id in fragment.touching.keys() {
                    at.entry(id.clone()).or_default().push(place as u32);
                    if let Some(rest) = split_id(id).1 {
                        for leaf in [Some(rest), leaf_of(id)].into_iter().flatten() {
                            let held = leaves.entry(leaf.to_string()).or_default();
                            held.insert(id.clone());
                        }
                    }
                }
                fragments.insert(place as u32, fragment);
            }
            self.intent = Some(Intent {
                fragments,
                at,
                leaves,
            });
        }
        self.intent.as_ref().expect("read above")
    }

    /// The facts of the code file at `place`.
    fn facts(&mut self, place: u32) -> Option<Arc<Cow<'v, FileFacts>>> {
        if let Some(held) = self.facts.get(&place) {
            return Some(Arc::clone(held));
        }
        let facts = Arc::new(self.view.file(self.files[place as usize].path)?);
        self.facts.insert(place, Arc::clone(&facts));
        Some(facts)
    }

    /// The file node, entities and declared edges of the code file at `place`
    /// ([`CodeGraph::code_nodes`], [`CodeGraph::code_declared`]), and its mentions indexed.
    fn declared(&mut self, place: u32, facts: &FileFacts) -> Arc<Declared> {
        if let Some(held) = self.declared.get(&place) {
            return Arc::clone(held);
        }
        let tests = self.tests != Tests::Exclude;
        let mut fragment = Fragment::default();
        self.graph.code_nodes(facts, tests, &mut fragment, None);
        self.graph.code_declared(facts, tests, &mut fragment);
        let mut enclosed: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        let mut named: FxHashMap<String, Vec<u32>> = FxHashMap::default();
        for (at, m) in facts.mentions.iter().enumerate() {
            if let Some(d) = m.enclosing {
                enclosed.entry(d).or_default().push(at as u32);
            }
            match named.get_mut(m.leaf.as_str()) {
                Some(held) => held.push(at as u32),
                None => {
                    named.insert(m.leaf.clone(), vec![at as u32]);
                }
            }
        }
        let declared = Arc::new(Declared {
            fragment,
            enclosed,
            named,
        });
        self.declared.insert(place, Arc::clone(&declared));
        declared
    }

    /// The code assertions touching `id` that the code file at `place` makes, folded into `b`:
    /// its definitions' and declarations', then its mentions' ([`CodeGraph::code`] asserts the
    /// mentions' edges between the two, but no mention's edge is a declaration's, so the fold is
    /// the same). Only the mentions that can touch `id` are resolved: in `id`'s own file, every
    /// mention when `id` is the file, else the mentions its definitions enclose; in any file, the
    /// mentions of `named`, the leaves a mention lands on `id` by.
    fn code(&mut self, place: u32, id: &str, named: &[&str], b: &mut Builder) {
        let Some(facts) = self.facts(place) else {
            return;
        };
        let declared = self.declared(place, &facts);
        declared.fragment.replay(id, b);
        let (file, rest) = split_id(id);
        let own = facts.path == file;
        let mut at: Vec<u32> = if own && rest.is_none() {
            (0..facts.mentions.len() as u32).collect()
        } else {
            let enclosing = (facts.defs.iter().enumerate())
                .filter(|(_, d)| own && Some(d.local.as_str()) == rest)
                .filter_map(|(d, _)| declared.enclosed.get(&(d as u32)));
            let of_leaves = named.iter().filter_map(|leaf| declared.named.get(*leaf));
            enclosing.chain(of_leaves).flatten().copied().collect()
        };
        at.sort_unstable();
        at.dedup();
        let mentions = at.iter().map(|&at| &facts.mentions[at as usize]);
        let tests = self.tests != Tests::Exclude;
        let mut touching = Touching { id, b };
        #[cfg(test)]
        self.read_code.push((place, id.to_string()));
        self.graph
            .code_mentions(&facts, mentions, tests, &mut touching);
    }

    /// The places of the code files declaring `path` as a module.
    fn declaring(&mut self, path: &str) -> Vec<u32> {
        if self.modules.is_none() {
            let mut modules: FxHashMap<String, Vec<u32>> = FxHashMap::default();
            for (place, f) in self.files.iter().enumerate() {
                if f.half != Half::Code || !f.modules {
                    continue;
                }
                let Some(declared) = self.view.modules(f.path) else {
                    continue;
                };
                let resolver = self.graph.resolver();
                for decl in declared.iter() {
                    if let Some(target) = resolver.module_target(f.path, decl) {
                        let held = modules.entry(target.to_string()).or_default();
                        if held.last() != Some(&(place as u32)) {
                            held.push(place as u32);
                        }
                    }
                }
            }
            self.modules = Some(modules);
        }
        let modules = self.modules.as_ref().expect("read above");
        modules.get(path).cloned().unwrap_or_default()
    }

    /// The leaves of the definitions settling the code entity `id`; none for any other id.
    fn leaves_of(&mut self, id: &str) -> Vec<String> {
        let (file, Some(local)) = split_id(id) else {
            return Vec::new();
        };
        let Some(facts) = self.code_place(file).and_then(|at| self.facts(at)) else {
            return Vec::new();
        };
        def_leaves(&facts, local)
    }

    /// The places of the code files whose mentions of one of `leaves`, the leaves of `id`, can land
    /// on a definition in another file: those holding a tagged reference to one or a qualified
    /// call of one (`Q::leaf`, `Q.leaf`, which lands on the one candidate its qualifier keeps in
    /// whatever file defines it, [`Resolver::lands_elsewhere`]), and, with tests shown, a test
    /// call of one the proof rule credits to `id`, the one definition such a call lands on in
    /// another file ([`Resolver::proving_calls`]).
    fn landing(&self, id: &str, leaves: &[String]) -> Vec<u32> {
        let mut places = Vec::new();
        for leaf in leaves {
            for m in self.view.mentions_named(leaf) {
                if m.file.half == Half::Code && Resolver::lands_elsewhere(&m) {
                    places.extend(self.code_place(m.file.path));
                }
            }
            if self.tests != Tests::Exclude {
                for m in self.graph.resolver().proving_calls(id, leaf) {
                    places.extend(self.code_place(m.file.path));
                }
            }
        }
        places
    }

    /// The files whose assertions `reach` folds for `id`, in file order, and the leaves of the
    /// definitions settling `id`.
    fn sources(&mut self, id: &str, reach: Reach) -> (Sources, Vec<String>) {
        let mut sources: Sources = Vec::new();
        let (file, rest) = split_id(id);
        let own = self.code_place(file);
        sources.extend(own.map(|at| (at, Part::Code)));
        let leaves = self.leaves_of(id);
        if reach.landing {
            let landing = self.landing(id, &leaves);
            sources.extend(landing.into_iter().map(|at| (at, Part::Code)));
        }
        if reach.modules && rest.is_none() && own.is_some() {
            let declaring = self.declaring(file);
            sources.extend(declaring.into_iter().map(|at| (at, Part::Code)));
        }
        let intent = self.intent().at.get(id).cloned().unwrap_or_default();
        sources.extend(intent.into_iter().map(|at| (at, Part::Intent)));
        sources.sort_unstable();
        sources.dedup();
        (sources, leaves)
    }

    /// `id` resolved from the assertions of `sources`, as the whole graph holds it.
    fn resolve(&mut self, id: &str, sources: &[(u32, Part)], leaves: &[String]) -> Resolved {
        let mut named: Vec<&str> = leaves.iter().map(String::as_str).collect();
        // A placeholder is asserted by the calls to the leaf of the name it is keyed by.
        named.extend(leaf_of(id));
        named.extend(placeholder_cut(id).map(|(_, leaf)| leaf));
        let mut b = Builder::default();
        for &(place, part) in sources {
            match part {
                Part::Code => self.code(place, id, &named, &mut b),
                Part::Intent => {
                    let intent = self.intent.as_ref().expect("read above");
                    intent.fragments[&place].replay(id, &self.graph, &mut b);
                }
            }
        }
        if !leaves.is_empty() {
            let (evidence, callers): (Vec<String>, Vec<Option<String>>) =
                (self.graph.resolver().proofs_of(id))
                    .into_iter()
                    .map(|c| (c.evidence, c.caller))
                    .unzip();
            let provers: Vec<String> = callers.into_iter().flatten().collect();
            if !evidence.is_empty() {
                b.prove(id, &evidence);
            }
            if self.tests == Tests::Exclude && !provers.is_empty() {
                self.provers.insert(id.to_string(), provers);
            }
        }
        let Graph { nodes, edges } = b.into_graph(self.tests);
        let out = edges.iter().filter(|e| e.from == id).cloned().collect();
        let incoming = edges.into_iter().filter(|e| e.to == id).collect();
        Resolved {
            node: nodes.into_iter().find(|n| n.id == id),
            out,
            incoming,
        }
    }

    /// `id` resolved from the assertions `reach` folds: resolved once for each distinct set of
    /// files the reaches it is read at fold, and read once per reach.
    fn resolved(&mut self, id: &str, reach: Reach) -> Arc<Resolved> {
        if let Some(held) = self
            .resolved
            .get(id)
            .and_then(|r| r.reaches[reach.at()].as_ref())
        {
            return Arc::clone(held);
        }
        let (sources, leaves) = self.sources(id, reach);
        let folded = (self.resolved.get(id).into_iter())
            .flat_map(|r| &r.folded)
            .find(|(folded, _)| *folded == sources)
            .map(|(_, resolved)| Arc::clone(resolved));
        let resolved = match folded {
            Some(resolved) => resolved,
            None => {
                let resolved = Arc::new(self.resolve(id, &sources, &leaves));
                let held = self.resolved.entry(id.to_string()).or_default();
                held.folded.push((sources, Arc::clone(&resolved)));
                resolved
            }
        };
        let held = self.resolved.entry(id.to_string()).or_default();
        held.reaches[reach.at()] = Some(Arc::clone(&resolved));
        resolved
    }

    /// The code node `id`, without the groupings.
    fn code_node(&mut self, id: &str) -> Option<Node> {
        // A test file a product module declaration reaches is product code; shown alone, a node
        // is shown when an edge reaches it.
        let only = self.tests == Tests::Only;
        let test_file = split_id(id).1.is_none() && self.graph.resolver().is_test_file(id);
        let reach = Reach {
            landing: only,
            modules: only || test_file,
        };
        self.resolved(id, reach).node.clone()
    }

    /// The code edges from `id`: only its own file and the intent facts assert them, so the
    /// resolve that reads the node of a product id reads them.
    fn code_out(&mut self, id: &str) -> Arc<Resolved> {
        let reach = Reach {
            landing: false,
            modules: false,
        };
        self.resolved(id, reach)
    }

    /// The code edges into `id`.
    fn code_incoming(&mut self, id: &str) -> Arc<Resolved> {
        let reach = Reach {
            landing: true,
            modules: true,
        };
        self.resolved(id, reach)
    }

    fn clusters(&mut self) -> Arc<Clusters<'v>> {
        let view = self.view;
        let clusters = self.clusters.get_or_insert_with(|| {
            let g = view.groupings();
            Arc::new(Clusters::new([&g.communities, &g.concepts]))
        });
        Arc::clone(clusters)
    }

    /// The test entities of the code file at `place` with the distinct definitions their calls
    /// there prove, its proof calls grouped by caller in one pass.
    fn proved_in(&mut self, place: u32) -> Arc<FxHashMap<String, BTreeSet<String>>> {
        if let Some(held) = self.proved_in.get(&place) {
            return Arc::clone(held);
        }
        let path = self.files[place as usize].path;
        #[cfg(test)]
        self.proof_passes.push(place);
        let mut proved: FxHashMap<String, BTreeSet<String>> = FxHashMap::default();
        for c in self.graph.resolver().proofs_in(path) {
            if let Some(caller) = c.caller {
                proved.entry(caller).or_default().insert(c.target);
            }
        }
        let proved = Arc::new(proved);
        self.proved_in.insert(place, Arc::clone(&proved));
        proved
    }

    /// The place in `arm` of the cluster the test entity `test` is attached to: the plurality of
    /// the distinct definitions it proves, a tie to the earliest cluster
    /// ([`crate::test_view::TestAttachment`]).
    fn attach(&mut self, arm: usize, test: &str) -> Option<usize> {
        let key = (arm, test.to_string());
        if let Some(&held) = self.attach.get(&key) {
            return held;
        }
        let (file, _) = split_id(test);
        let won = match self.code_place(file) {
            Some(place) => {
                let proved = self.proved_in(place);
                let clusters = self.clusters();
                let mut votes: std::collections::BTreeMap<usize, usize> = Default::default();
                for target in proved.get(test).into_iter().flatten() {
                    for &(a, at) in clusters
                        .membership
                        .get(target.as_str())
                        .into_iter()
                        .flatten()
                    {
                        if a == arm {
                            *votes.entry(at).or_default() += 1;
                        }
                    }
                }
                votes
                    .into_iter()
                    .fold(None, |best: Option<(usize, usize)>, (at, n)| match best {
                        Some((_, most)) if most >= n => best,
                        _ => Some((at, n)),
                    })
                    .map(|(at, _)| at)
            }
            None => None,
        };
        self.attach.insert(key, won);
        won
    }

    /// The test entities attached to the clusters of `arm` with the id `id`, in id order.
    fn attached_to(&mut self, arm: usize, id: &str) -> Arc<Vec<String>> {
        let key = (arm, id.to_string());
        if let Some(held) = self.attached.get(&key) {
            return Arc::clone(held);
        }
        let clusters = self.clusters();
        let members: BTreeSet<&str> = (clusters.with_id(id).iter())
            .filter(|(a, _)| *a == arm)
            .flat_map(|&c| clusters.cluster(c).members.iter().map(String::as_str))
            .collect();
        // A test call proves one member: its caller is the test entity enclosing it, or its
        // file, and none for test code inside a product entity.
        let mut callers = BTreeSet::new();
        for m in &members {
            let calls = self.graph.resolver().proofs_of(m);
            callers.extend(calls.into_iter().filter_map(|c| c.caller));
        }
        let mut tests = Vec::new();
        for t in callers {
            if self
                .attach(arm, &t)
                .is_some_and(|at| clusters.arms[arm][at].id == id)
            {
                tests.push(t);
            }
        }
        let tests = Arc::new(tests);
        self.attached.insert(key, Arc::clone(&tests));
        tests
    }

    /// The node `id`: the last cluster with that id, carrying its attached test count, else the
    /// code node.
    fn node(&mut self, id: &str) -> Option<Node> {
        if let Some(half) = self.half {
            return half.node(id);
        }
        let clusters = self.clusters();
        let Some(&(arm, at)) = clusters.with_id(id).last() else {
            return self.code_node(id);
        };
        let c = clusters.cluster((arm, at));
        let mut attrs: std::collections::BTreeMap<String, String> = [
            ("hash", c.hash.clone()),
            ("label", c.label.clone()),
            ("resolution", crate::community::grain(c.resolution)),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .into();
        let count = self.attached_to(arm, id).len();
        if count > 0 {
            attrs.insert(TESTS_ATTR.to_string(), count.to_string());
        }
        Some(Node {
            id: id.to_string(),
            kind: ARMS[arm].0.to_string(),
            attrs,
        })
    }

    /// Whether the half holds a node `id`.
    fn holds(&mut self, id: &str) -> bool {
        if let Some(half) = self.half {
            return half.node(id).is_some();
        }
        !self.clusters().with_id(id).is_empty() || self.code_node(id).is_some()
    }

    /// The edges from `id`: its code edges, its memberships and its tests' attachments.
    fn out(&mut self, id: &str) -> Vec<Edge> {
        if let Some(half) = self.half {
            return half.out(id);
        }
        let mut edges = self.code_out(id).out.clone();
        if let Some(node) = self.code_node(id) {
            let clusters = self.clusters();
            let memberships = clusters.membership.get(id).map_or(&[][..], Vec::as_slice);
            for (arm, (_, rel)) in ARMS.into_iter().enumerate() {
                if holds_attachment(&node.kind, rel) {
                    for &(a, at) in memberships.iter().filter(|(a, _)| *a == arm) {
                        edges.push(inferred(id, rel, &clusters.cluster((a, at)).id));
                    }
                }
                if self.tests != Tests::Exclude {
                    if let Some(at) = self.attach(arm, id) {
                        edges.push(inferred(id, REL_TESTS, &clusters.arms[arm][at].id));
                    }
                }
            }
        }
        ordered(edges)
    }

    /// The edges into `id`: its code edges, and into a cluster its members' and its tests'.
    fn incoming(&mut self, id: &str) -> Vec<Edge> {
        if let Some(half) = self.half {
            return half.incoming(id);
        }
        let mut edges = self.code_incoming(id).incoming.clone();
        let clusters = self.clusters();
        for (arm, (_, rel)) in ARMS.into_iter().enumerate() {
            let with_id: Vec<(usize, usize)> = (clusters.with_id(id).iter())
                .filter(|(a, _)| *a == arm)
                .copied()
                .collect();
            if with_id.is_empty() {
                continue;
            }
            for c in with_id {
                for m in &clusters.cluster(c).members {
                    if self
                        .code_node(m)
                        .is_some_and(|n| holds_attachment(&n.kind, rel))
                    {
                        edges.push(inferred(m, rel, id));
                    }
                }
            }
            if self.tests != Tests::Exclude {
                for t in self.attached_to(arm, id).iter() {
                    if self.code_node(t).is_some() {
                        edges.push(inferred(t, REL_TESTS, id));
                    }
                }
            }
        }
        ordered(edges)
    }

    /// The named code entities of the file `file`, in id order.
    fn members(&mut self, file: &str) -> Vec<Node> {
        if let Some(half) = self.half {
            return half.members(file);
        }
        let Some(place) = self.code_place(file) else {
            return Vec::new();
        };
        let Some(facts) = self.facts(place) else {
            return Vec::new();
        };
        // A file's named entities are its definitions': a placeholder carries no name.
        let mut ids: Vec<String> = (facts.defs.iter())
            .map(|d| entity_id(file, &d.local))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut nodes = Vec::new();
        for id in ids {
            nodes.extend(self.node(&id).filter(|n| member_file(n) == Some(file)));
        }
        nodes
    }

    /// The nodes bound by `leaf` ([`binds_leaf`]), in id order: the definitions named `leaf`,
    /// the placeholders of calls to it, keyed by it or by the qualified name a call writes, the
    /// entities whose id ends in it, and the design and workflow ids and cluster ids it binds.
    fn leaf_nodes(&mut self, leaf: &str) -> Vec<Node> {
        if let Some(half) = self.half {
            return half.leaf_nodes(leaf);
        }
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for d in self.view.defs_named(leaf) {
            if d.file.half == Half::Code {
                ids.insert(entity_id(d.file.path, d.local));
            }
        }
        // An entity's id rest is its local path, its parent chain then its leaf joined by `::`, or
        // by `.` for a dotted member (`Base.area`): the definitions whose local is `leaf` (or
        // `leaf` behind the sigil) are named by one of its `::` suffixes or by its path leaf.
        let sigiled = format!("{PLACEHOLDER_SIGIL}{leaf}");
        for local in [leaf, sigiled.as_str()] {
            let names: BTreeSet<&str> = local_leaves(local).chain([path_leaf(local)]).collect();
            for name in names {
                for d in self.view.defs_named(name) {
                    if d.file.half == Half::Code && d.local == local {
                        ids.insert(entity_id(d.file.path, d.local));
                    }
                }
            }
        }
        // A placeholder is keyed by the leaf a call writes or by its qualified name, and binds
        // both and the leaf of the qualified one; the text behind the sigil binds its id's rest.
        let called = [Some(leaf), leaf.strip_prefix(PLACEHOLDER_SIGIL)];
        for called in called.into_iter().flatten() {
            for named in BTreeSet::from([called, path_leaf(called)]) {
                for m in self.view.mentions_named(named) {
                    if m.file.half != Half::Code || m.kind != MentionKind::Call {
                        continue;
                    }
                    for key in [
                        placeholder_id(m.file.path, named),
                        placeholder_id(m.file.path, m.name),
                    ] {
                        if id_binds_leaf(&key, leaf) {
                            ids.insert(key);
                        }
                    }
                }
            }
        }
        ids.extend(
            self.intent()
                .leaves
                .get(leaf)
                .into_iter()
                .flatten()
                .cloned(),
        );
        let clusters = self.clusters();
        ids.extend(
            (clusters.ids.keys())
                .filter(|id| id_binds_leaf(id, leaf))
                .map(|id| id.to_string()),
        );
        let mut nodes = Vec::new();
        for id in ids {
            nodes.extend(self.node(&id).filter(|n| binds_leaf(n, leaf)));
        }
        nodes
    }
}

/// The inferred edge `from` -`rel`-> `to` the groupings join on.
fn inferred(from: &str, rel: &'static str, to: &str) -> Edge {
    Edge {
        from: from.to_string(),
        to: to.to_string(),
        rel: rel.into(),
        valid_from: 0,
        valid_to: None,
        source: 0,
        tier: TIER_INFERRED.into(),
    }
}

/// Whether a code half can hold a node of `kind`: a file, a code entity, an artifact, a design
/// or workflow node, or a cluster.
fn holds_kind(kind: &str) -> bool {
    [
        KIND_FILE,
        KIND_CODE_ENTITY,
        KIND_ARTIFACT,
        KIND_COMMUNITY,
        KIND_CONCEPT,
    ]
    .contains(&kind)
        || INTENT_KINDS.contains(&kind)
}

impl Neighbors for Near<'_> {
    // Once a read has resolved the view whole, every read answers from that whole.
    fn node(&self, id: &str) -> Result<Option<Node>, Error> {
        match self.whole.get() {
            Some(whole) => whole.node(id),
            None => Ok(self.state().node(id)),
        }
    }
    fn out(&self, id: &str) -> Result<Vec<Edge>, Error> {
        match self.whole.get() {
            Some(whole) => whole.out(id),
            None => Ok(self.state().out(id)),
        }
    }
    /// Read at the ends asked for from the half the view settles whole, else kept from every
    /// edge of `id`.
    fn out_within(&self, id: &str, within: &BTreeSet<String>) -> Result<Vec<Edge>, Error> {
        if let Some(whole) = self.whole.get() {
            return whole.out_within(id, within);
        }
        let mut state = self.state();
        if let Some(half) = state.half {
            return Ok(half.out_within(id, within));
        }
        Ok(edges_to(state.out(id), within))
    }
    fn incoming(&self, id: &str) -> Result<Vec<Edge>, Error> {
        match self.whole.get() {
            Some(whole) => whole.incoming(id),
            None => Ok(self.state().incoming(id)),
        }
    }
    fn members(&self, file: &str) -> Result<Vec<Node>, Error> {
        match self.whole.get() {
            Some(whole) => whole.members(file),
            None => Ok(self.state().members(file)),
        }
    }
    fn leaf_nodes(&self, leaf: &str) -> Result<Vec<Node>, Error> {
        match self.whole.get() {
            Some(whole) => whole.leaf_nodes(leaf),
            None => Ok(self.state().leaf_nodes(leaf)),
        }
    }
    fn of_kind(&self, kind: &str) -> Result<Vec<Node>, Error> {
        if !holds_kind(kind) {
            return Ok(Vec::new());
        }
        self.resolved_whole().of_kind(kind)
    }
    /// A view records no reference rows, so it holds no unresolved leaf.
    fn unresolved(&self, _node: &Node) -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }
    fn aliases(&self) -> Result<Vec<(String, String)>, Error> {
        Ok(Vec::new())
    }
    fn whole(&self) -> Result<Graph, Error> {
        self.resolved_whole().whole()
    }
}

impl CodeHalf for Near<'_> {
    fn view(&self) -> Option<&dyn CodeView> {
        Some(self.state().view)
    }
    fn groupings(&self) -> &Groupings {
        let view = self.state().view;
        view.groupings()
    }
    fn holds(&self, id: &str) -> bool {
        match self.whole.get() {
            Some(whole) => whole.holds(id),
            None => self.state().holds(id),
        }
    }
    fn concepts_of_within(&self, member: &str, within: Option<&BTreeSet<String>>) -> Vec<String> {
        let mut state = self.state();
        let clusters = state.clusters();
        let memberships = clusters.membership.get(member).into_iter().flatten();
        let concepts: Vec<String> = memberships
            .filter(|(arm, _)| *arm == CONCEPTS)
            .map(|&c| clusters.cluster(c).id.clone())
            .filter(|c| within.is_none_or(|ids| ids.contains(c)))
            .collect();
        match concepts.is_empty() || !state.holds(member) {
            true => Vec::new(),
            false => concepts,
        }
    }
    fn concept_members(&self, concept: &str) -> Vec<String> {
        let mut state = self.state();
        let clusters = state.clusters();
        let mut members = Vec::new();
        for &c in clusters
            .with_id(concept)
            .iter()
            .filter(|(a, _)| *a == CONCEPTS)
        {
            for m in &clusters.cluster(c).members {
                if state.holds(m) {
                    members.push(m.clone());
                }
            }
        }
        members
    }
    fn hidden_tests(&self) -> Vec<Node> {
        self.state().graph.hidden_tests()
    }
    /// The view's definition leaves: every entity is named by its definition's leaf.
    fn entity_names(&self) -> Vec<String> {
        self.state().view.def_leaves()
    }
    fn hidden_tests_named(&self, name: &str) -> Vec<Node> {
        self.state().graph.hidden_tests_named(name)
    }
    /// Read from the file's facts, the ones its nodes are resolved from.
    fn definition_end(&self, file: &str, recorded: Recorded) -> Option<u32> {
        let mut state = self.state();
        let place = state.code_place(file)?;
        let facts = state.facts(place)?;
        recorded.widest_end(facts.defs.iter().map(Bound::from))
    }
    /// Read from the file's facts, the ones its nodes are resolved from.
    fn doc_span(&self, file: &str, recorded: Option<Recorded>) -> Option<(String, (u32, u32))> {
        let mut state = self.state();
        let place = state.code_place(file)?;
        let facts = state.facts(place)?;
        let span = match recorded {
            None => facts.doc,
            Some(recorded) => recorded.widest(&facts.defs)?.doc,
        }?;
        Some((facts.lang.clone(), span))
    }
    /// Read from the proofs read resolving `ids`; once the view is resolved whole, from the proof
    /// calls that read; and over a settled half, which resolves no id, from each id's proofs.
    fn hidden_provers(&self, ids: &[String]) -> Vec<String> {
        let state = self.state();
        if state.tests != Tests::Exclude {
            return Vec::new();
        }
        let resolver = state.graph.resolver();
        let proofs: Cow<[ProofCall]> = match (self.whole.get(), state.half) {
            (Some(_), _) => Cow::Borrowed(resolver.proof_calls()),
            (None, Some(_)) => {
                Cow::Owned(ids.iter().flat_map(|id| resolver.proofs_of(id)).collect())
            }
            (None, None) => {
                let proofs = (state.provers.iter()).flat_map(|(id, provers)| {
                    provers.iter().map(move |p| (id.as_str(), p.as_str()))
                });
                return provers_of(proofs, ids);
            }
        };
        provers_of(
            proofs
                .iter()
                .filter_map(|c| Some((c.target.as_str(), c.caller.as_deref()?))),
            ids,
        )
    }
    /// Read from the mentions of `leaf` alone.
    fn placeholder_callers(&self, id: &str, leaf: &str) -> Vec<String> {
        let state = self.state();
        match state.tests {
            Tests::Exclude => state.graph.resolver().placeholder_callers(id, leaf),
            Tests::Include | Tests::Only => Vec::new(),
        }
    }
    /// Asked of the resolver when walked, never read ahead.
    fn down_hop(&self, id: &str) -> Option<Vec<String>> {
        self.state().graph.down_hop(id)
    }
    /// One decision per term, over every code definition of the view, shown and hidden: none
    /// unless `term` is path-qualified and no definition's leaf, id suffix or file names it
    /// ([`named_by`]'s first three steps), else the definitions of its leaf its qualifier keeps
    /// ([`Resolver::qualified_ids`]).
    fn qualified_ids(&self, term: &str) -> Vec<String> {
        let (Some(qualifier), leaf) = split_path(term) else {
            return Vec::new();
        };
        if !is_path_qualified(term) {
            return Vec::new();
        }
        let state = self.state();
        let resolver = state.graph.resolver();
        let every = |leaf: &str, file: Option<&str>| -> Result<Vec<String>, Error> {
            Ok((resolver.candidates(leaf).iter())
                .map(|c| c.id.clone())
                .filter(|id| in_file(id, file))
                .collect())
        };
        if named_by(term, every, &|_| Vec::new()).is_ok_and(|named| named.is_empty()) {
            resolver.qualified_ids(qualifier, leaf)
        } else {
            Vec::new()
        }
    }
    /// Read from the mentions of the id's leaves alone.
    fn referrers(&self, id: &str) -> Vec<Referrer> {
        self.state().graph.resolver().referrers(id)
    }
    /// Read from the facts of the id's file and the definitions its mentions name.
    fn uses(&self, id: &str) -> Vec<Use> {
        self.state().graph.resolver().uses(id)
    }
    fn summarised_files(&self, id: &str) -> Vec<String> {
        let (members, tests) = {
            let mut state = self.state();
            let clusters = state.clusters();
            let held = clusters.with_id(id).to_vec();
            let members: Vec<String> = (held.iter())
                .flat_map(|&c| clusters.cluster(c).members.clone())
                .collect();
            let mut tests = Vec::new();
            for (arm, _) in held {
                tests.extend(state.attached_to(arm, id).iter().cloned());
            }
            (members, tests)
        };
        cluster_files(members.iter(), tests.iter().map(String::as_str), |m| {
            Neighbors::node(self, m).ok().flatten()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_facts::{Def, DocLink, FileFacts, Mention, ModuleDecl};
    use crate::code_view::{Compared, DefRef, FactsView, MentionRef, Proofs, Settled, SettledHalf};
    use crate::composed::tests::CountingRecords;
    use crate::composed::{Composed, Honesty, Whole, WholeMemo};
    use crate::contextgraph::query::node_name;
    use crate::contextgraph::{
        ContextGraph, Direction, KIND_DECISION, KIND_FINDING, KIND_LESSON, REL_ABOUT, REL_GOVERNS,
        REL_SPECIFIES, REL_SUPERSEDES, TIER_AMBIGUOUS, TIER_EXTRACTED,
    };
    use crate::resolve::tests::{fixture, narrowing_fixture, settled_rows, stamp};
    use crate::resolve::ProofCall;
    use crate::test_support::Grouped;
    use crate::test_support::{edge, matching_honesty, plain};
    use std::borrow::Cow;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Asserts two answers are the same, by their debug text: nodes and edges are compared
    /// field by field.
    macro_rules! same {
        ($got:expr, $want:expr $(, $($at:tt)+)?) => {
            assert_eq!(format!("{:#?}", $got), format!("{:#?}", $want) $(, $($at)+)?)
        };
    }

    fn cluster(id: &str, label: &str, members: &[&str]) -> Cluster {
        Cluster {
            id: id.into(),
            label: label.into(),
            resolution: 1.0,
            hash: format!("h-{label}"),
            members: members.iter().map(|m| m.to_string()).collect(),
        }
    }

    /// The resolver's fixture, which holds a case of every rule, with a product module
    /// declaration reaching a test file and groupings over it: a community holding a member
    /// twice, a cluster id named twice, members of every kind (one a test entity, one missing),
    /// and test entities whose proofs vote for clusters, a tie among them.
    fn view() -> Grouped {
        let base = fixture();
        let mut files: Vec<FileFacts> = (base.files())
            .map(|f| base.file(f.path).expect("listed").into_owned())
            .collect();
        let b = files.iter_mut().find(|f| f.path == "src/b.rs").unwrap();
        b.modules.push(ModuleDecl {
            name: "it".into(),
            def: 0,
            test: false,
            as_root: vec!["tests/missing.rs".into(), "tests/it.rs".into()],
            as_child: vec!["tests/missing.rs".into(), "tests/it.rs".into()],
            path_attr: false,
        });
        let groupings = Groupings {
            communities: vec![
                cluster(
                    "community/1/0",
                    "first",
                    &[
                        "src/a.rs::run",
                        "src/a.rs::helper",
                        "src/b.rs::compute",
                        "src/b.rs",
                        "docs/d.md",
                    ],
                ),
                cluster(
                    "community/1/1",
                    "second",
                    &[
                        "src/b.rs::draw",
                        "src/c.rs::draw",
                        "src/a.rs::run",
                        "src/a.rs::run",
                        "src/a.rs::tests::checks",
                        "src/a.rs::%draw",
                    ],
                ),
                cluster("community/1/2", "third", &["src/a.rs::helper"]),
                cluster("community/1/0", "again", &["scripts/t.py::assist"]),
            ],
            concepts: vec![
                cluster(
                    "concept/1/0",
                    "design",
                    &["docs/d.md", "src/b.rs", "src/a.rs::run", "stage/plan"],
                ),
                cluster(
                    "concept/1/1",
                    "drawing",
                    &["src/c.rs::draw", "src/b.rs::compute", "missing/x.rs::gone"],
                ),
            ],
        };
        Grouped {
            facts: FactsView::new(stamp(), files),
            groupings,
        }
    }

    /// The resolver's tree of qualified mentions, with no groupings.
    fn qualified() -> Grouped {
        Grouped {
            facts: narrowing_fixture(),
            groupings: Groupings::default(),
        }
    }

    const FILTERS: [Tests; 3] = [Tests::Exclude, Tests::Include, Tests::Only];

    /// `view` holding what a store settles at advance as rows, as a resolver computes them over
    /// it: a read of it takes the rows and computes neither. It offers a settled code half only
    /// when one is given ([`Settles::with_half`]).
    struct Settles {
        view: Grouped,
        test_files: Vec<String>,
        proofs: Vec<ProofCall>,
        half: Option<Indexed>,
        /// How many ids it was asked for, and definitions, mentions, nodes and edges it handed
        /// out, since last [`Settles::taken`].
        read: AtomicUsize,
    }

    impl Settles {
        fn of(view: Grouped) -> Self {
            let (test_files, proofs) = settled_rows(&view);
            assert!(!proofs.is_empty(), "the fixture holds proofs");
            Settles {
                view,
                test_files,
                proofs,
                half: None,
                read: AtomicUsize::new(0),
            }
        }

        /// How much was read since last asked.
        fn taken(&self) -> usize {
            self.read.swap(0, Ordering::Relaxed)
        }

        /// `rows`, read for one id asked.
        fn rows<T>(&self, rows: Vec<T>) -> Vec<T> {
            self.read.fetch_add(1 + rows.len(), Ordering::Relaxed);
            rows
        }

        /// These rows, offering `half` as the code half settled whole.
        fn with_half(self, half: Indexed) -> Self {
            Settles {
                half: Some(half),
                ..self
            }
        }

        /// The code half offered.
        fn offered(&self) -> &Indexed {
            self.half
                .as_ref()
                .expect("a half is read only when offered")
        }
    }

    /// `view`'s rows with its code half settled whole as a store settles it: resolved under the
    /// default filter, its groupings joined on.
    fn halved(view: Grouped) -> Settles {
        let half = Indexed::resolved(
            &CodeGraph::new(&view, ViewFilter::default()),
            view.groupings(),
        );
        Settles::of(view).with_half(half)
    }

    impl CodeView for Settles {
        fn stamp(&self) -> &crate::code_facts::Stamp {
            self.view.stamp()
        }
        fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
            self.view.files()
        }
        fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
            let facts = self.view.file(path)?;
            let read = 1 + facts.defs.len() + facts.mentions.len();
            self.read.fetch_add(read, Ordering::Relaxed);
            Some(facts)
        }
        /// The modules alone, as a store decodes them.
        fn modules(&self, path: &str) -> Option<Cow<'_, [ModuleDecl]>> {
            let modules = self.view.modules(path)?;
            self.read.fetch_add(1 + modules.len(), Ordering::Relaxed);
            Some(modules)
        }
        fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
            Box::new(self.rows(self.view.defs_named(leaf).collect()).into_iter())
        }
        fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
            Box::new(
                self.rows(self.view.mentions_named(leaf).collect())
                    .into_iter(),
            )
        }
        fn groupings(&self) -> &Groupings {
            self.view.groupings()
        }
        fn settled(&self) -> Option<&dyn Settled> {
            Some(self)
        }
    }

    impl Settled for Settles {
        fn test_files(&self) -> Vec<&str> {
            self.test_files.iter().map(String::as_str).collect()
        }
        fn proofs(&self, of: Proofs<'_>) -> Vec<ProofCall> {
            (self.proofs.iter())
                .filter(|c| match of {
                    Proofs::All => true,
                    Proofs::Of(id) => c.target == id,
                    Proofs::In(path) => c.file() == Some(path),
                })
                .cloned()
                .collect()
        }
        fn half(&self) -> Option<&dyn SettledHalf> {
            self.half.as_ref().map(|_| self as &dyn SettledHalf)
        }
    }

    impl SettledHalf for Settles {
        fn node(&self, id: &str) -> Option<Node> {
            let node = self.offered().node(id).unwrap();
            self.rows(node.into_iter().collect()).pop()
        }
        fn out(&self, id: &str) -> Vec<Edge> {
            self.rows(self.offered().out(id).unwrap())
        }
        fn out_within(&self, id: &str, within: &BTreeSet<String>) -> Vec<Edge> {
            self.rows(self.offered().out_within(id, within).unwrap())
        }
        fn incoming(&self, id: &str) -> Vec<Edge> {
            self.rows(self.offered().incoming(id).unwrap())
        }
        fn members(&self, file: &str) -> Vec<Node> {
            self.rows(self.offered().members(file).unwrap())
        }
        fn leaf_nodes(&self, leaf: &str) -> Vec<Node> {
            self.rows(self.offered().leaf_nodes(leaf).unwrap())
        }
    }

    /// Every id worth asking about: the whole graph's nodes and edge ends under every filter, and
    /// ids no graph holds.
    fn ids(view: &Grouped) -> BTreeSet<String> {
        let mut ids: BTreeSet<String> = [
            "missing",
            "src/a.rs::%nothing",
            "community/1/9",
            "tests/missing.rs",
        ]
        .map(String::from)
        .into();
        for tests in FILTERS {
            let g = Whole::new(view, ViewFilter { tests }).whole().unwrap();
            ids.extend(g.nodes.into_iter().map(|n| n.id));
            for e in g.edges {
                ids.insert(e.from);
                ids.insert(e.to);
            }
        }
        ids
    }

    /// Every leaf an id or node of `ids` can be bound by.
    fn leaves(view: &Grouped, ids: &BTreeSet<String>) -> BTreeSet<String> {
        let mut leaves: BTreeSet<String> = ["nothing", "%draw", "Widget"].map(String::from).into();
        for id in ids {
            if let Some(rest) = split_id(id).1 {
                leaves.insert(rest.to_string());
                leaves.extend(rest.strip_prefix(PLACEHOLDER_SIGIL).map(String::from));
            }
        }
        for f in view.files() {
            for d in &view.file(f.path).unwrap().defs {
                leaves.insert(d.leaf.clone());
            }
        }
        leaves
    }

    /// THE NEIGHBOURHOOD IS THE WHOLE GRAPH, READ NEAR AN ID: under every filter, every read of
    /// every id the whole graph holds (and of ids it does not) answers what the whole graph,
    /// groupings joined on, answers. It covers every resolver rule row (calls, inferred and
    /// ambiguous placeholders, frontiers, tagged references, CONTAINS, module declarations,
    /// proofs, design and workflow links) and the groupings' memberships and test attachments.
    /// Each id is read once from a neighbourhood shared across reads and once from a fresh one,
    /// so no answer depends on what was read before it. The view is read from its facts, from its
    /// settled rows, and from its settled rows with the code half settled whole. The same sweep
    /// runs over the resolver's tree of qualified mentions, whose callers a neighbourhood folds.
    #[test]
    fn a_neighbourhood_answers_what_the_whole_graph_answers_under_every_filter() {
        let whole_graph = Whole::new(&view(), ViewFilter::default()).whole().unwrap();
        let tiers: BTreeSet<&str> = whole_graph.edges.iter().map(|e| e.tier.as_str()).collect();
        assert!(tiers.contains(TIER_AMBIGUOUS) && tiers.contains(TIER_INFERRED));
        // (the tree, how it is made)
        let trees = [("rules", view as fn() -> Grouped), ("qualified", qualified)];
        for (tree, make) in trees {
            let view = make();
            let ids = ids(&view);
            let leaves = leaves(&view, &ids);
            let (settles, halved) = (Settles::of(make()), halved(make()));
            for (tests, (held, read)) in FILTERS.into_iter().flat_map(|t| {
                [
                    (t, ("facts", &view as &dyn CodeView)),
                    (t, ("settled", &settles)),
                    (t, ("settled half", &halved)),
                ]
            }) {
                let filter = ViewFilter { tests };
                let whole = Whole::new(&view, filter);
                same!(
                    Whole::new(read, filter).whole().unwrap(),
                    whole.whole().unwrap()
                );
                let shared = Near::new(read, filter);
                let one = |near: &Near, id: &str, when: &str| {
                    let at = format!("{tree} {tests:?} {held} {when} {id}");
                    same!(near.node(id).unwrap(), whole.node(id).unwrap(), "node {at}");
                    same!(near.out(id).unwrap(), whole.out(id).unwrap(), "out {at}");
                    let (got, want) = (near.incoming(id).unwrap(), whole.incoming(id).unwrap());
                    same!(got, want, "incoming {at}");
                    let (got, want) = (near.members(id).unwrap(), whole.members(id).unwrap());
                    same!(got, want, "members {at}");
                    same!(near.holds(id), whole.holds(id), "holds {at}");
                    same!(near.concepts_of(id), whole.concepts_of(id), "concepts {at}");
                    let (got, want) = (near.concept_members(id), whole.concept_members(id));
                    same!(got, want, "concept members {at}");
                };
                for id in &ids {
                    one(&shared, id, "shared");
                    one(&Near::new(read, filter), id, "fresh");
                }
                for leaf in &leaves {
                    let (got, want) = (shared.leaf_nodes(leaf).unwrap(), whole.leaf_nodes(leaf));
                    same!(got, want.unwrap(), "{tree} {tests:?} leaf {leaf}");
                }
                for kind in [
                    KIND_CODE_ENTITY,
                    KIND_FILE,
                    KIND_COMMUNITY,
                    "decision",
                    "nothing",
                ] {
                    let (got, want) = (shared.of_kind(kind).unwrap(), whole.of_kind(kind));
                    same!(got, want.unwrap(), "{tree} {tests:?} kind {kind}");
                }
                same!(shared.whole().unwrap(), whole.whole().unwrap());
                same!(
                    shared.hidden_tests(),
                    whole.hidden_tests(),
                    "{tree} {tests:?}"
                );
                // Resolved whole by the reads above, the neighbourhood answers from the whole.
                for id in &ids {
                    one(&shared, id, "settled");
                }
            }
        }
    }

    /// What a reader knows of a worktree its view compares with as `compared`.
    fn honesty(compared: Compared) -> Honesty {
        Honesty {
            compared,
            ..matching_honesty()
        }
    }

    /// Composed over a neighbourhood answers every search as composed over the whole graph: the
    /// subgraph, the walks both ways, the referrers, the lookup of a definition by its leaf or id,
    /// the hidden tests and the hidden tests proving what a subgraph shows, the view read from its
    /// facts, its settled rows, and its settled rows with the code half settled whole. They answer
    /// apart in one fact, what a path-qualified term's qualifier keeps, and so in its two reads:
    /// the term's locate, `a_qualified_term_locates_what_its_qualifier_keeps`'s, and the hidden
    /// tests its show counts, `tests/graph_show_periphery.rs`'s
    /// `a_qualified_term_answers_what_its_qualifier_keeps_under_every_filter`'s. What a part uses is
    /// no search, and is answered near it alone ([`Composed::near`]).
    #[test]
    fn composed_near_answers_every_search_as_composed_whole() {
        let view = view();
        let records = Indexed::default();
        let seeds = [
            "src/a.rs::run",
            "src/a.rs",
            "src/b.rs::draw",
            "src/c.rs::Widget",
            "community/1/0",
            "docs/d.md",
            "tests/it.rs",
        ];
        let (settles, halved) = (Settles::of(self::view()), halved(self::view()));
        for (tests, (held, read)) in FILTERS.into_iter().flat_map(|t| {
            [
                (t, ("facts", &view as &dyn CodeView)),
                (t, ("settled", &settles)),
                (t, ("settled half", &halved)),
            ]
        }) {
            let filter = ViewFilter { tests };
            let whole = Composed::new(&records, &view, filter, matching_honesty()).unwrap();
            let near = Composed::near(&records, read, filter, matching_honesty(), None).unwrap();
            for seed in seeds {
                let at = format!("{tests:?} {held} {seed}");
                same!(
                    near.referrers(seed, tests),
                    whole.referrers(seed, tests),
                    "referrers {at}"
                );
                let seed = [seed.to_string()];
                for depth in [1, 2, 3] {
                    let at = format!("{tests:?} {held} {seed:?} {depth}");
                    let (got, want) = (near.subgraph(&seed, depth), whole.subgraph(&seed, depth));
                    let (got, want) = (got.unwrap(), want.unwrap());
                    let shown: Vec<String> = want.nodes.iter().map(|n| n.id.clone()).collect();
                    same!(got, want, "subgraph {at}");
                    let (got, want) = (near.hidden_provers(&shown), whole.hidden_provers(&shown));
                    same!(got.unwrap(), want.unwrap(), "hidden provers {at}");
                    for direction in [Direction::Up, Direction::Down] {
                        for floor in [TIER_INFERRED, TIER_AMBIGUOUS] {
                            let got = near.calls(&seed, direction, depth, floor).unwrap();
                            let want = whole.calls(&seed, direction, depth, floor).unwrap();
                            same!(got, want, "calls {at}");
                        }
                    }
                }
            }
            for query in ["run", "draw", "src/b.rs::draw", "Widget", "nothing"] {
                let (got, want) = (near.locate(query), whole.locate(query));
                same!(got.unwrap(), want.unwrap(), "{tests:?} locate {query}");
            }
            let (got, want) = (near.hidden_tests(), whole.hidden_tests());
            same!(got.unwrap(), want.unwrap());
            // Every name an entity carries is listed, and each name reads the entities, shown
            // and hidden, the whole graph's named so.
            let (listed, named) = (near.entity_names().unwrap(), whole.entity_names().unwrap());
            let shown = whole.nodes_of_kind(KIND_CODE_ENTITY).unwrap();
            let hidden = whole.hidden_tests().unwrap();
            let carried = |n: &Node| node_name(n).map(str::to_string);
            for name in shown.iter().chain(&hidden).filter_map(carried) {
                assert!(
                    listed.contains(&name) && named.contains(&name),
                    "{tests:?} {name}"
                );
            }
            for name in listed
                .iter()
                .chain(&named)
                .map(String::as_str)
                .chain(["nothing"])
            {
                let want = |nodes: &[Node]| -> Vec<Node> {
                    let named = nodes.iter().filter(|n| node_name(n) == Some(name));
                    named.cloned().collect()
                };
                for graph in [&near as &dyn ContextGraph, &whole] {
                    let at = format!("{tests:?} named {name}");
                    same!(graph.entities_named(name).unwrap(), want(&shown), "{at}");
                    same!(
                        graph.hidden_tests_named(name).unwrap(),
                        want(&hidden),
                        "{at}"
                    );
                }
            }
            same!(near.stamp_label(), whole.stamp_label());
        }
    }

    /// A NEIGHBOURHOOD READS THE SETTLED HALF UNDER THE DEFAULT FILTER ALONE: over rows offering a
    /// code half settled whole, here an empty one, a read of a node, its edges both ways, a file's
    /// members and a leaf's nodes answers from the half while tests are hidden, so it answers
    /// nothing; under a filter that shows tests the half is passed over and the view is resolved
    /// as the whole graph answers.
    #[test]
    fn a_neighbourhood_reads_the_settled_half_under_the_default_filter_alone() {
        let settles = Settles::of(view()).with_half(Indexed::default());
        let (id, file, leaf) = ("src/a.rs::run", "src/a.rs", "run");
        let read = |half: &dyn CodeHalf| {
            let read = (
                half.node(id).unwrap(),
                half.out(id).unwrap(),
                half.incoming(id).unwrap(),
                half.members(file).unwrap(),
                half.leaf_nodes(leaf).unwrap(),
                half.holds(id),
            );
            format!("{read:#?}")
        };
        type Read = (
            Option<Node>,
            Vec<Edge>,
            Vec<Edge>,
            Vec<Node>,
            Vec<Node>,
            bool,
        );
        let none = format!("{:#?}", Read::default());
        for tests in FILTERS {
            let filter = ViewFilter { tests };
            let want = match tests {
                Tests::Exclude => none.clone(),
                Tests::Include | Tests::Only => {
                    let whole = read(&Whole::new(&view(), filter));
                    assert_ne!(whole, none, "{tests:?}: the whole graph holds the reads");
                    whole
                }
            };
            assert_eq!(read(&Near::new(&settles, filter)), want, "{tests:?}");
        }
    }

    /// HIDDEN PROVERS ARE COUNTED FROM THE PROOFS READ: under exclude, the distinct test entities
    /// proving the nodes asked about, a test proving two counted once; none when tests are shown
    /// or the worktree cannot be compared. The whole graph and a neighbourhood count alike, a
    /// neighbourhood from the proofs it read showing those nodes, reading nothing more of the
    /// view, before and after it is resolved whole.
    #[test]
    fn hidden_provers_are_the_distinct_tests_proving_the_nodes_shown_while_tests_are_hidden() {
        let records = Indexed::default();
        let (run, helper) = ("src/a.rs::run", "src/a.rs::helper");
        let (compared, uncomparable) = (Compared::Overlaid(0), Compared::Uncomparable);
        let cases: &[(Tests, Compared, &[&str], usize)] = &[
            // checks, checks_run and it_works call run; checks calls helper too.
            (Tests::Exclude, compared, &[run], 3),
            (Tests::Exclude, compared, &[helper], 1),
            (Tests::Exclude, compared, &[run, helper], 3),
            (
                Tests::Exclude,
                compared,
                &["src/b.rs::compute", "src/a.rs", "docs/d.md", "missing"],
                0,
            ),
            (Tests::Include, compared, &[run, helper], 0),
            (Tests::Only, compared, &[run, helper], 0),
            (Tests::Exclude, uncomparable, &[run, helper], 0),
        ];
        let settles = Settles::of(view());
        for &(tests, compared, ids, want) in cases {
            let filter = ViewFilter { tests };
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            let counting = Counting {
                view: view(),
                reads: Mutex::new(Vec::new()),
                settles: None,
            };
            for (held, read) in [("facts", &counting as &dyn CodeView), ("settled", &settles)] {
                let at = format!("{tests:?} {compared:?} {held} {ids:?}");
                let whole = Composed::new(&records, read, filter, honesty(compared)).unwrap();
                assert_eq!(
                    whole.hidden_provers(&ids).unwrap().len(),
                    want,
                    "whole {at}"
                );
                let near = Composed::near(&records, read, filter, honesty(compared), None).unwrap();
                near.subgraph(&ids, 1).unwrap();
                counting.taken();
                assert_eq!(near.hidden_provers(&ids).unwrap().len(), want, "near {at}");
                assert_eq!(
                    counting.taken(),
                    Vec::<String>::new(),
                    "near reads more {at}"
                );
                near.whole().unwrap();
                counting.taken();
                assert_eq!(
                    near.hidden_provers(&ids).unwrap().len(),
                    want,
                    "near whole {at}"
                );
                assert_eq!(
                    counting.taken(),
                    Vec::<String>::new(),
                    "whole reads more {at}"
                );
            }
        }
    }

    /// HIDDEN PLACEHOLDER CALLERS ARE THE TESTS CALLING THROUGH A PLACEHOLDER: under exclude, for
    /// a definition among the nodes asked about, the distinct test entities whose call lands on a
    /// placeholder bound to its leaf (`deep_helper` calls `draw`, which two files define, so the
    /// call proves neither), each counted once and never a prover (`run`'s tests prove it);
    /// nothing for a node that is no call target; none when tests are shown or the worktree
    /// cannot be compared. The whole graph and a neighbourhood count alike, before and after the
    /// neighbourhood is resolved whole.
    #[test]
    fn hidden_placeholder_callers_are_the_tests_calling_through_a_placeholder() {
        let records = Indexed::default();
        let (run, draw, other) = ("src/a.rs::run", "src/b.rs::draw", "src/c.rs::draw");
        let (compared, uncomparable) = (Compared::Overlaid(0), Compared::Uncomparable);
        let cases: &[(Tests, Compared, &[&str], usize)] = &[
            (Tests::Exclude, compared, &[draw], 1),
            (Tests::Exclude, compared, &[draw, other], 1),
            (Tests::Exclude, compared, &[run, draw], 1),
            (Tests::Exclude, compared, &[run], 0),
            (
                Tests::Exclude,
                compared,
                &["src/b.rs::Config::draw", "src/a.rs::%draw", "missing"],
                0,
            ),
            (Tests::Include, compared, &[run, draw], 0),
            (Tests::Only, compared, &[run, draw], 0),
            (Tests::Exclude, uncomparable, &[run, draw], 0),
        ];
        let settles = Settles::of(view());
        let facts = view();
        for &(tests, compared, ids, want) in cases {
            let filter = ViewFilter { tests };
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            for (held, read) in [("facts", &facts as &dyn CodeView), ("settled", &settles)] {
                let at = format!("{tests:?} {compared:?} {held} {ids:?}");
                let whole = Composed::new(&records, read, filter, honesty(compared)).unwrap();
                assert_eq!(
                    whole.hidden_placeholder_callers(&ids).unwrap().len(),
                    want,
                    "whole {at}"
                );
                let near = Composed::near(&records, read, filter, honesty(compared), None).unwrap();
                near.subgraph(&ids, 1).unwrap();
                assert_eq!(
                    near.hidden_placeholder_callers(&ids).unwrap().len(),
                    want,
                    "near {at}"
                );
                near.whole().unwrap();
                assert_eq!(
                    near.hidden_placeholder_callers(&ids).unwrap().len(),
                    want,
                    "near whole {at}"
                );
            }
        }
    }

    /// A view that records every file, definition and mention read of it, holding settled rows
    /// when `settles` does.
    struct Counting {
        view: Grouped,
        reads: Mutex<Vec<String>>,
        settles: Option<Settles>,
    }

    impl Counting {
        fn taken(&self) -> Vec<String> {
            std::mem::take(&mut *self.reads.lock().unwrap())
        }
    }

    impl CodeView for Counting {
        fn stamp(&self) -> &crate::code_facts::Stamp {
            self.view.stamp()
        }
        fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
            self.view.files()
        }
        fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
            self.reads.lock().unwrap().push(format!("file {path}"));
            self.view.file(path)
        }
        fn intent_facts(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
            self.reads.lock().unwrap().push(format!("intent {path}"));
            self.view.intent_facts(path)
        }
        fn modules(&self, path: &str) -> Option<Cow<'_, [ModuleDecl]>> {
            self.reads.lock().unwrap().push(format!("modules {path}"));
            self.view.modules(path)
        }
        fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
            self.reads.lock().unwrap().push(format!("defs {leaf}"));
            self.view.defs_named(leaf)
        }
        fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
            self.reads.lock().unwrap().push(format!("mentions {leaf}"));
            self.view.mentions_named(leaf)
        }
        fn groupings(&self) -> &Groupings {
            self.view.groupings()
        }
        fn settled(&self) -> Option<&dyn Settled> {
            self.settles.as_ref().map(|s| s as &dyn Settled)
        }
    }

    /// Each row: an id, and every file, definition and mention a read of its node and edges
    /// makes, counted from before the resolver is built: building it reads the files declaring a
    /// module held elsewhere. A definition reads its own file, the design and workflow facts, the
    /// files holding a tagged reference to or a qualified call of its leaf, and the mentions of
    /// that leaf; it resolves only the mentions it encloses and those of its leaf, so the
    /// definitions read are those of the leaves it names and its own. A file reads itself, the
    /// design files and the files declaring modules, and resolves the mentions it holds alone.
    #[test]
    fn a_neighbourhood_reads_one_ids_file_and_its_leaf_only() {
        let opened = [
            // The modules of the files declaring one held elsewhere, which the resolver reads.
            "modules src/a.rs",
            "modules src/a_tests.rs",
            "modules src/b.rs",
            // The design and workflow facts of the files holding them, which every read reads.
            "intent .rigger/workflow.yml",
            "intent docs/d.md",
            "intent tests/it.rs",
        ];
        let cases: &[(&str, &[&str])] = &[
            (
                "src/c.rs::Widget",
                &[
                    "defs Widget",
                    "file src/b.rs",
                    "file src/c.rs",
                    "mentions Widget",
                ],
            ),
            (
                "src/a.rs::run",
                &[
                    // run calls helper, compute and draw and tags Shape.
                    "defs Shape",
                    "defs compute",
                    "defs draw",
                    "defs helper",
                    "defs run",
                    "file src/a.rs",
                    // Tests there call run.
                    "file src/a_tests.rs",
                    "file tests/it.rs",
                    "mentions run",
                ],
            ),
            (
                "src/sub.rs",
                // The file declaring it, whose declaration's edge it folds, and itself.
                &["file src/a.rs", "file src/sub.rs"],
            ),
        ];
        for (id, want) in cases {
            let view = Counting {
                view: view(),
                reads: Mutex::new(Vec::new()),
                settles: None,
            };
            let near = Near::new(&view, ViewFilter::default());
            near.node(id).unwrap();
            near.out(id).unwrap();
            near.incoming(id).unwrap();
            let mut got: Vec<String> = view.taken();
            got.sort();
            got.dedup();
            let mut want: Vec<String> = want.iter().map(|r| r.to_string()).collect();
            want.extend(opened.map(String::from));
            want.sort();
            want.dedup();
            assert_eq!(got, want, "{id}");
        }
    }

    /// Each row, with tests shown: an id, a file holding an unqualified test call of one of its
    /// leaves, and whether a read of the id's node and edges reads that file's facts. An
    /// unqualified test call lands on a definition in another file only where the proof rule
    /// credits it with the call, so a file whose such call the rule credits elsewhere, or to none,
    /// is never read for the id.
    #[test]
    fn a_test_call_is_read_for_the_definition_its_proof_credits_alone() {
        let cases = [
            (
                "a test call credited to none",
                "src/b.rs::compute",
                "tests/it.rs",
                false,
            ),
            (
                "a test call credited to the id",
                "src/a.rs::run",
                "tests/it.rs",
                true,
            ),
        ];
        for (name, id, file, want) in cases {
            let view = Counting {
                view: view(),
                reads: Mutex::new(Vec::new()),
                settles: None,
            };
            let near = Near::new(
                &view,
                ViewFilter {
                    tests: Tests::Include,
                },
            );
            view.taken();
            near.node(id).unwrap();
            near.out(id).unwrap();
            near.incoming(id).unwrap();
            let read = view.taken().contains(&format!("file {file}"));
            assert_eq!(read, want, "{name}: {id} reads {file}");
        }
    }

    /// An id whose reaches fold the same files is resolved once: `run` is tagged and called
    /// qualified nowhere and is no file a module declaration reaches, so its edges in fold the
    /// files its node and edges out fold, and reading them reads no file's assertions again.
    #[test]
    fn an_id_its_reaches_fold_alike_is_resolved_once() {
        let view = view();
        let id = "src/a.rs::run";
        let near = Near::new(&view, ViewFilter::default());
        near.node(id).unwrap();
        near.out(id).unwrap();
        let first = std::mem::take(&mut near.state().read_code);
        assert!(!first.is_empty(), "the first read reads its own file");
        near.incoming(id).unwrap();
        assert_eq!(near.state().read_code, Vec::new());
    }

    /// Over a view that settles its proofs, a cluster's node, which counts the tests attached to
    /// it, reads no file's facts: the settled rows name each member's proofs and each test's
    /// calls.
    #[test]
    fn a_settled_clusters_node_reads_no_files_facts() {
        let groupings = view().groupings().clone();
        let clusters = groupings.communities.iter().chain(&groupings.concepts);
        let mut counted = 0;
        for cluster in clusters {
            let view = Counting {
                view: view(),
                reads: Mutex::new(Vec::new()),
                settles: Some(Settles::of(view())),
            };
            let near = Near::new(&view, ViewFilter::default());
            view.taken();
            let node = near.node(&cluster.id).unwrap().expect("a cluster's node");
            counted += usize::from(node.attrs.contains_key(TESTS_ATTR));
            let files: Vec<String> = (view.taken().into_iter())
                .filter(|r| r.starts_with("file "))
                .collect();
            assert_eq!(files, Vec::<String>::new(), "{}", cluster.id);
        }
        assert!(counted > 0, "the fixture attaches tests to a cluster");
    }

    /// A cluster's node attaches each test from one pass over its file's proof calls, however
    /// many of that file's tests prove a member: two tests of `tests/it.rs` call `run`, which
    /// two communities hold, and each place's calls are passed over once, settled or not.
    #[test]
    fn a_cluster_s_tests_are_attached_from_one_pass_over_each_file_s_proofs() {
        let base = view();
        let mut files: Vec<FileFacts> = (base.files())
            .map(|f| base.file(f.path).expect("listed").into_owned())
            .collect();
        let it = files.iter_mut().find(|f| f.path == "tests/it.rs").unwrap();
        let second = it.defs.len() as u32;
        let mut draws = it.defs[0].clone();
        (draws.local, draws.leaf, draws.line, draws.end_line) =
            ("it_draws".into(), "it_draws".into(), 10, 10);
        it.defs.push(draws);
        let mut calls_run = it.mentions[0].clone();
        (calls_run.enclosing, calls_run.line) = (Some(second), 11);
        it.mentions.push(calls_run);
        let two_tests = || Grouped {
            facts: FactsView::new(stamp(), files.clone()),
            groupings: base.groupings().clone(),
        };
        for settled in [false, true] {
            let view = Counting {
                view: two_tests(),
                reads: Mutex::new(Vec::new()),
                settles: settled.then(|| Settles::of(two_tests())),
            };
            let near = Near::new(&view, ViewFilter::default());
            let place = near.state().places["tests/it.rs"];
            let groupings = view.groupings();
            for cluster in groupings.communities.iter().chain(&groupings.concepts) {
                near.node(&cluster.id).unwrap();
            }
            let passes = std::mem::take(&mut near.state().proof_passes);
            let mut once = passes.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(passes.len(), once.len(), "settled {settled}: {passes:?}");
            assert!(passes.contains(&place), "settled {settled}: {passes:?}");
        }
    }

    /// A read of a code half and its whole answer.
    enum Read {
        /// [`Neighbors::incoming`] at the id: its edges, in order.
        Incoming(&'static str, Vec<Edge>),
        /// [`Neighbors::out`] at the id: its edges, in order.
        Out(&'static str, Vec<Edge>),
        /// [`Neighbors::leaf_nodes`] of the leaf: its nodes' ids, in order.
        Leaf(&'static str, &'static [&'static str]),
        /// [`CodeHalf::placeholder_callers`] of the id and its leaf: the hidden test callers, in
        /// order.
        Callers(&'static str, &'static str, &'static [&'static str]),
    }

    /// A QUALIFIER NAMING NO DEFINITION reaches the reads of both code halves (spec 117, RESOLVER
    /// AT READ): over the resolver's qualifier fixture, the whole graph and a neighbourhood
    /// answer each read with no node or edge of a path-qualified mention whose qualifier names
    /// no definition (`AtomicU64::new` beside the project's `Cursor::new`,
    /// `AtomicU64::fetch_add`, `ErrorKind::NotFound`), from product and test code alike, and
    /// with what the unqualified rule gives a member qualifier
    /// (`Request.GetClientIp`, `Request.Missing`, `Models.Shape`) and a path qualifier naming a
    /// product type (`Gauge::load`). A path qualifier that keeps a candidate links it whatever
    /// it names (the test call `FakeStore::open`). Both halves hide the same test caller behind
    /// the placeholder of a test call whose path qualifier names a product type
    /// (`Gauge::unload`), and none behind one naming only another language's type
    /// (`Atomic::unload`).
    #[test]
    fn a_qualifier_naming_no_definition_reaches_neither_half_and_a_member_one_falls_back() {
        use crate::contextgraph::{REL_CALLS, REL_CONTAINS, REL_REFERENCES, TIER_EXTRACTED};
        use crate::resolve::tests::qualifier_fixture;
        use crate::test_support::edge;
        let view = qualifier_fixture();
        let handle = "src/handler.cs::Handler.Handle";
        let get_client_ip = "src/handler.cs::%GetClientIp";
        // (what the answer shows, the filter, the read and its whole answer)
        let cases: [(&str, Tests, Read); 11] = [
            (
                "no call lands on the project definition of a path qualifier's leaf",
                Tests::Exclude,
                Read::Incoming(
                    "src/cursor.rs::Cursor::new",
                    vec![edge(
                        "src/cursor.rs::Cursor",
                        "src/cursor.rs::Cursor::new",
                        REL_CONTAINS,
                        TIER_EXTRACTED,
                    )],
                ),
            ),
            (
                "a leaf binds no placeholder of a path qualifier naming none",
                Tests::Exclude,
                Read::Leaf("new", &["src/cursor.rs::Cursor::new"]),
            ),
            (
                "a path qualifier naming none past a leaf nothing defines makes no edge",
                Tests::Exclude,
                Read::Out("src/seq.rs::next", vec![]),
            ),
            (
                "a leaf nothing defines binds no placeholder, from product or test code",
                Tests::Include,
                Read::Leaf("fetch_add", &[]),
            ),
            (
                "a path qualifier naming a product type keeps the unqualified rule, and a \
                 variant reference whose qualifier names none makes no edge",
                Tests::Exclude,
                Read::Out(
                    "src/app.rs::main",
                    vec![edge(
                        "src/app.rs::main",
                        "src/app.rs::%load",
                        REL_CALLS,
                        TIER_INFERRED,
                    )],
                ),
            ),
            (
                "a test call whose path qualifier, a test type, keeps that type's own method",
                Tests::Include,
                Read::Out(
                    "tests/store.rs::opens",
                    vec![edge(
                        "tests/store.rs::opens",
                        "tests/support.rs::FakeStore::open",
                        REL_CALLS,
                        TIER_EXTRACTED,
                    )],
                ),
            ),
            (
                "a test call whose path qualifier names a product type hides its caller behind a \
                 placeholder, one whose qualifier names only another language's type none",
                Tests::Exclude,
                Read::Callers(
                    "tests/gauge.rs::%unload",
                    "unload",
                    &["tests/gauge.rs::drains"],
                ),
            ),
            (
                "a member qualifier naming none binds its leaf's placeholder",
                Tests::Exclude,
                Read::Leaf(
                    "GetClientIp",
                    &[
                        "src/handler.cs::%GetClientIp",
                        "src/http.cs::HttpExtensions.GetClientIp",
                    ],
                ),
            ),
            (
                "a member qualifier naming none calls its leaf's placeholder",
                Tests::Exclude,
                Read::Incoming(
                    get_client_ip,
                    vec![
                        edge(
                            "src/handler.cs",
                            get_client_ip,
                            REL_REFERENCES,
                            TIER_INFERRED,
                        ),
                        edge(handle, get_client_ip, REL_CALLS, TIER_INFERRED),
                    ],
                ),
            ),
            (
                "member qualifiers naming none keep the unqualified rule, a call or a reference",
                Tests::Exclude,
                Read::Out(
                    handle,
                    vec![
                        edge(handle, get_client_ip, REL_CALLS, TIER_INFERRED),
                        edge(
                            handle,
                            "src/handler.cs::%Missing",
                            REL_CALLS,
                            TIER_AMBIGUOUS,
                        ),
                        edge(handle, "src/http.cs::Shape", REL_REFERENCES, TIER_INFERRED),
                    ],
                ),
            ),
            (
                "a member-qualified type reference naming none lands on its one type",
                Tests::Exclude,
                Read::Incoming(
                    "src/http.cs::Shape",
                    vec![
                        edge(handle, "src/http.cs::Shape", REL_REFERENCES, TIER_INFERRED),
                        edge(
                            "src/http.cs",
                            "src/http.cs::Shape",
                            REL_CONTAINS,
                            TIER_EXTRACTED,
                        ),
                    ],
                ),
            ),
        ];
        let ids = |nodes: Vec<Node>| nodes.into_iter().map(|n| n.id).collect::<Vec<_>>();
        for (shows, tests, read) in &cases {
            let filter = ViewFilter { tests: *tests };
            let (whole, near) = (Whole::new(&view, filter), Near::new(&view, filter));
            for (half, graph) in [("whole", &whole as &dyn CodeHalf), ("near", &near)] {
                let at = format!("{half} {tests:?}: {shows}");
                match read {
                    Read::Incoming(id, want) => same!(graph.incoming(id).unwrap(), want, "{at}"),
                    Read::Out(id, want) => same!(graph.out(id).unwrap(), want, "{at}"),
                    Read::Leaf(leaf, want) => {
                        assert_eq!(ids(graph.leaf_nodes(leaf).unwrap()), *want, "{at}")
                    }
                    Read::Callers(id, leaf, want) => {
                        assert_eq!(graph.placeholder_callers(id, leaf), *want, "{at}")
                    }
                }
            }
        }
    }

    /// A QUALIFIED TERM LOCATES WHAT ITS QUALIFIER KEEPS (spec 161): a path-qualified term the
    /// first three steps of [`crate::composed::locate`] answer nothing for locates the definitions
    /// of its leaf its qualifier keeps, on the near half, which holds the resolver; the whole
    /// half answers none, the declared difference. A member-qualified term (`T.x`) is not
    /// path-qualified and locates none. Each row, over the resolver's narrowing fixture: the half,
    /// the filter, the term and the outcome with its ids.
    #[test]
    fn a_qualified_term_locates_what_its_qualifier_keeps() {
        use crate::contextgraph::Located;
        use crate::test_support::halves;
        let view = narrowing_fixture();
        let records = Indexed::default();
        let stamp = vec!["src/code_view.rs::CodeView::stamp".to_string()];
        let new = vec!["src/code_view.rs::FactsView::new".to_string()];
        let cases = [
            ("near", Tests::Exclude, "FactsView::stamp", ("one", stamp)),
            (
                "near",
                Tests::Exclude,
                "FactsView::new",
                ("one", new.clone()),
            ),
            ("whole", Tests::Exclude, "FactsView::new", ("one", new)),
            ("near", Tests::Exclude, "Composed::decode", ("none", vec![])),
            (
                "whole",
                Tests::Exclude,
                "Composed::decode",
                ("none", vec![]),
            ),
            ("near", Tests::Exclude, "::new", ("none", vec![])),
            ("whole", Tests::Exclude, "::new", ("none", vec![])),
            ("near", Tests::Only, "FactsView::stamp", ("none", vec![])),
            (
                "whole",
                Tests::Exclude,
                "FactsView::stamp",
                ("none", vec![]),
            ),
            ("near", Tests::Exclude, "FactsView.stamp", ("none", vec![])),
        ];
        let located = |half: &str, tests, term: &str| {
            let graph = (halves(&records, &view, tests).into_iter())
                .find_map(|(name, graph)| (name == half).then_some(graph))
                .expect("a named half");
            match graph.locate(term).unwrap() {
                Located::One(site) => ("one", vec![site.id]),
                Located::Many(sites) => ("many", sites.into_iter().map(|c| c.id).collect()),
                Located::None => ("none", vec![]),
            }
        };
        let got: Vec<_> = (cases.iter())
            .map(|(half, tests, term, _)| (*half, *tests, *term, located(half, *tests, term)))
            .collect();
        let want: Vec<_> = cases.into_iter().collect();
        assert_eq!(got, want);
    }

    /// NEAR FOLDS QUALIFIED CALLERS (spec 117, RESOLVER AT READ): a call written `Q::leaf` whose
    /// qualifier keeps one candidate lands on it EXTRACTED from any file, so `--around` that
    /// candidate ([`crate::contextgraph::around`]) over a neighbourhood ([`Composed::near`])
    /// answers what it answers over the whole graph ([`Composed::new`]), the caller in another
    /// file included. Each row, over the resolver's narrowing fixture: what the answer shows, the
    /// filter, the seed and the `CALLS` edges into it the whole graph draws, the product caller
    /// `Composed::open` of `FactsView::new` and the test caller `opens` of `FactsView::files`,
    /// beside `Composed::open`, whose `CodeView::files` keeps it among several candidates and is
    /// walked up through their placeholder.
    #[test]
    fn near_folds_qualified_callers() {
        use crate::contextgraph::{around, REL_CALLS, TIER_EXTRACTED};
        use crate::test_support::{edge, halves};
        let view = narrowing_fixture();
        let records = Indexed::default();
        let (new, open) = (
            "src/code_view.rs::FactsView::new",
            "src/composed.rs::Composed::open",
        );
        let (files, opens) = ("src/code_view.rs::FactsView::files", "tests/open.rs::opens");
        let cases = [
            (
                "a product caller in another file",
                Tests::Exclude,
                new,
                vec![edge(open, new, REL_CALLS, TIER_EXTRACTED)],
            ),
            (
                "a product caller in another file, tests shown",
                Tests::Include,
                new,
                vec![edge(open, new, REL_CALLS, TIER_EXTRACTED)],
            ),
            (
                "a product caller of a product definition, neither shown with tests alone",
                Tests::Only,
                new,
                vec![],
            ),
            (
                "a test caller in another file hidden, a caller through a placeholder shown",
                Tests::Exclude,
                files,
                vec![edge(open, files, REL_CALLS, TIER_INFERRED)],
            ),
            (
                "a test caller in another file, tests shown",
                Tests::Include,
                files,
                vec![
                    edge(opens, files, REL_CALLS, TIER_EXTRACTED),
                    edge(open, files, REL_CALLS, TIER_INFERRED),
                ],
            ),
            (
                "a test caller in another file, tests alone",
                Tests::Only,
                files,
                vec![edge(opens, files, REL_CALLS, TIER_EXTRACTED)],
            ),
        ];
        for (shows, tests, seed, want) in cases {
            let [(_, whole), (_, near)] = halves(&records, &view, tests);
            let seed = [seed.to_string()];
            let at = format!("{tests:?} {}: {shows}", seed[0]);
            let drawn = around(&*whole, &seed, 2).unwrap();
            let callers: Vec<Edge> = (drawn.graph.edges.iter())
                .filter(|e| e.rel == REL_CALLS && e.to == seed[0])
                .cloned()
                .collect();
            same!(callers, want, "whole {at}");
            let got = around(&*near, &seed, 2).unwrap();
            same!(got.graph, drawn.graph, "near {at}");
            assert_eq!(got.tests_hidden, drawn.tests_hidden, "near {at}");
        }
    }

    /// A MODULE ROOT IS DECIDED AT READ in both code halves (spec 117): over the resolver's
    /// module-root fixture, the edges into a file, from the whole graph and from a neighbourhood
    /// folding the files declaring it, are the `CONTAINS` edges of the declarations reaching it
    /// through the list their declaring file's place picks ([`crate::resolve::Resolver::module_target`]); a file
    /// only a declaration's other list names has none.
    #[test]
    fn a_module_is_folded_from_the_files_whose_place_reaches_it() {
        use crate::contextgraph::{REL_CONTAINS, TIER_EXTRACTED};
        use crate::resolve::tests::module_root_fixture;
        use crate::test_support::edge;
        let view = module_root_fixture();
        let contains = |from: &str, to: &str| edge(from, to, REL_CONTAINS, TIER_EXTRACTED);
        // (what the answer shows, the filter, the file and the edges into it)
        let cases: [(&str, Tests, &str, Vec<Edge>); 12] = [
            (
                "a root's declaration reaches its `as_root` file",
                Tests::Exclude,
                "src/bin/x.rs",
                vec![contains("src/bin/tool.rs", "src/bin/x.rs")],
            ),
            (
                "a root's declaration reaches no file at its `as_child` path",
                Tests::Exclude,
                "src/bin/tool/x.rs",
                vec![],
            ),
            (
                "a root's test-only declaration reaches its `as_root` file, tests shown",
                Tests::Include,
                "src/bin/tests.rs",
                vec![contains("src/bin/tool.rs", "src/bin/tests.rs")],
            ),
            (
                "a file a `#[path]` declaration reaches declares as a root",
                Tests::Exclude,
                "src/p/z.rs",
                vec![contains("src/p/y.rs", "src/p/z.rs")],
            ),
            (
                "a file a plain declaration reaches declares as a child",
                Tests::Exclude,
                "src/p/z/w.rs",
                vec![contains("src/p/z.rs", "src/p/z/w.rs")],
            ),
            (
                "a child's declaration reaches no file at its `as_root` path",
                Tests::Exclude,
                "src/p/w.rs",
                vec![],
            ),
            (
                "a reached `mod.rs` file declares as a child",
                Tests::Exclude,
                "src/code/advance.rs",
                vec![contains("src/code/mod.rs", "src/code/advance.rs")],
            ),
            (
                "a file two roots reach plain and by `#[path]` is folded from both",
                Tests::Exclude,
                "src/m.rs",
                vec![
                    contains("src/lib.rs", "src/m.rs"),
                    contains("src/main.rs", "src/m.rs"),
                ],
            ),
            (
                "a file the first root in path order reaches by `#[path]` declares as a root",
                Tests::Exclude,
                "src/n.rs",
                vec![contains("src/m.rs", "src/n.rs")],
            ),
            (
                "a file the first root in path order reaches plain declares as a child",
                Tests::Exclude,
                "src/bin/shared/k.rs",
                vec![contains("src/bin/shared.rs", "src/bin/shared/k.rs")],
            ),
            (
                "a file a deeper `#[path]` declaration reaches after a root's plain one declares \
                 as a child",
                Tests::Exclude,
                "src/deep/leaf.rs",
                vec![contains("src/deep.rs", "src/deep/leaf.rs")],
            ),
            (
                "a cycle no root reaches starts at its first file in path order, as a root",
                Tests::Exclude,
                "src/s.rs",
                vec![contains("src/r.rs", "src/s.rs")],
            ),
        ];
        for (shows, tests, file, want) in &cases {
            let filter = ViewFilter { tests: *tests };
            let (whole, near) = (Whole::new(&view, filter), Near::new(&view, filter));
            for (half, graph) in [("whole", &whole as &dyn CodeHalf), ("near", &near)] {
                same!(
                    graph.incoming(file).unwrap(),
                    want,
                    "{half} {file}: {shows}"
                );
            }
        }
    }

    /// [`view`] with `docs/e.md`, whose links govern a member of a concept, name a finding by
    /// its id, name `src/a.rs` and name `src/c.rs` by its alias `the-c`, and with `src/a.rs` holding `more` further definitions, each
    /// calling `helper` there and naming `compute` of `src/b.rs`, as `run` and the file do already.
    fn grown(more: usize) -> Grouped {
        let base = view();
        let mut files: Vec<FileFacts> = (base.files())
            .map(|f| base.file(f.path).expect("listed").into_owned())
            .collect();
        let a = files.iter_mut().find(|f| f.path == "src/a.rs").unwrap();
        let mention = |leaf: &str, kind, at| Mention {
            enclosing: Some(at),
            name: leaf.into(),
            leaf: leaf.into(),
            kind,
            line: 100,
            test: false,
        };
        for n in 0..more {
            let at = a.defs.len() as u32;
            let name = format!("more_{n}");
            a.defs.push(Def {
                local: name.clone(),
                leaf: name,
                ..a.defs[0].clone()
            });
            a.mentions.push(mention("helper", MentionKind::Call, at));
            let tag = MentionKind::Tagged("use".into());
            a.mentions.push(mention("compute", tag, at));
        }
        let link = |rel: &str, to: &str| DocLink {
            from: "docs/e.md".into(),
            rel: rel.into(),
            to: to.into(),
        };
        files.push(FileFacts {
            path: "docs/e.md".into(),
            lang: "markdown".into(),
            half: Half::Design,
            doc_links: vec![
                link(REL_GOVERNS, "docs/d.md"),
                link(REL_SPECIFIES, "find src/sub.rs"),
                link(REL_SPECIFIES, "src/a.rs"),
                link(REL_SPECIFIES, "the-c"),
            ],
            ..Default::default()
        });
        Grouped {
            facts: FactsView::new(stamp(), files),
            groupings: base.groupings().clone(),
        }
    }

    /// The records about each of `ids`: `dec <id>` governs it, `find <id>` is about that
    /// decision, and `old <id>` is the decision `dec <id>` replaced; a decision governing each
    /// alias, `the-doc` for `docs/d.md` and `the-file` for `src/a.rs`; the alias `the-c` for
    /// `src/c.rs`; a lesson two findings are about; and `lone` and `f-lone`, a decision and a
    /// finding with no edge.
    fn records_of(ids: &BTreeSet<String>) -> Indexed {
        records_aliased(ids, &[])
    }

    /// [`records_of`] with `more` aliases, each as (alias, canonical id).
    fn records_aliased(ids: &BTreeSet<String>, more: &[(&str, &str)]) -> Indexed {
        let mut rows = Graph::default();
        let mut hold = |id: &str, kind: &str, rel: &str, to: &str| {
            rows.nodes.push(plain(id, kind));
            if !to.is_empty() {
                rows.edges.push(edge(id, to, rel, TIER_EXTRACTED));
            }
        };
        for id in ids
            .iter()
            .map(String::as_str)
            .chain(["the-doc", "the-file"])
        {
            let (dec, old) = (format!("dec {id}"), format!("old {id}"));
            hold(&dec, KIND_DECISION, REL_GOVERNS, id);
            hold(&dec, KIND_DECISION, REL_SUPERSEDES, &old);
            hold(&old, KIND_DECISION, "", "");
            hold(&format!("find {id}"), KIND_FINDING, REL_ABOUT, &dec);
        }
        hold("lesson", KIND_LESSON, "", "");
        hold("f-1", KIND_FINDING, REL_ABOUT, "lesson");
        hold("f-2", KIND_FINDING, REL_ABOUT, "lesson");
        hold("lone", KIND_DECISION, "", "");
        hold("f-lone", KIND_FINDING, "", "");
        let aliases = [
            ("the-doc", "docs/d.md"),
            ("the-file", "src/a.rs"),
            ("the-c", "src/c.rs"),
        ];
        let aliases = (aliases.iter().chain(more))
            .map(|(alias, id)| (alias.to_string(), id.to_string()))
            .collect();
        Indexed::new(rows, aliases)
    }

    /// What a state request draws of `graph`: its decisions and findings, and the edges saying
    /// one of them replaces another.
    fn drawn(graph: Graph) -> (Vec<Node>, Vec<(String, String)>) {
        let kinds = [KIND_DECISION, KIND_FINDING];
        let nodes: Vec<Node> = (graph.nodes.into_iter())
            .filter(|n| kinds.contains(&n.kind.as_str()))
            .collect();
        let holds = |id: &String| nodes.iter().any(|n| n.id == *id);
        let edges = (graph.edges.into_iter())
            .filter(|e| e.rel == REL_SUPERSEDES && holds(&e.from) && holds(&e.to))
            .map(|e| (e.from, e.to))
            .collect();
        (nodes, edges)
    }

    /// THE RECORDS AROUND A RUN ARE THOSE TWO HOPS REACH: GIVEN a decision governing every id the
    /// code half holds, each replacing another and with a finding about it, WHEN the records
    /// around each id, each pair of them, each alias and records with and without edges are read,
    /// THEN they are the decisions, the findings and the replacements the walk two hops over the
    /// whole graph answers: over the settled half, over a view that settles none, and over one
    /// whose half is held, for a worktree that matches, differs or cannot be compared, and with
    /// an alias whose old path, a concept's member, is still a file of the tree or is the id
    /// another alias names, as a file renamed twice leaves.
    #[test]
    fn the_records_around_seeds_are_those_two_hops_reach() {
        let live = [("src/b.rs", "src/sub.rs")];
        // `the-file` names `src/a.rs`, and `the-doc` the concept's member `docs/d.md`.
        let twice = [("src/a.rs", "src/b.rs"), ("docs/d.md", "src/c.rs")];
        for (tree, view, aliases) in [
            ("rules", grown(1), &[][..]),
            ("a live file's alias", grown(1), &live),
            ("an alias's alias", grown(1), &twice),
            ("qualified", qualified(), &[]),
        ] {
            let ids = ids(&view);
            let records = records_aliased(&ids, aliases);
            let mut seeds: Vec<Vec<String>> = ids.iter().map(|id| vec![id.clone()]).collect();
            let every: Vec<String> = ids.iter().cloned().collect();
            seeds.extend(every.windows(2).map(<[String]>::to_vec));
            for id in [
                "the-doc",
                "the-file",
                "dec src/a.rs",
                "old src/a.rs",
                "f-1",
                "lone",
                "f-lone",
            ] {
                seeds.push(vec![id.to_string()]);
            }
            seeds.push(Vec::new());
            let memo = WholeMemo::new(WholeMemo::BOUND);
            let halved = halved(Grouped {
                facts: self::FactsView::new(
                    stamp(),
                    (view.files())
                        .map(|f| view.file(f.path).expect("listed").into_owned())
                        .collect(),
                ),
                groupings: view.groupings().clone(),
            });
            for compared in [
                Compared::Overlaid(0),
                Compared::Overlaid(1),
                Compared::Uncomparable,
            ] {
                let filter = ViewFilter::default();
                let whole = Composed::new(&records, &view, filter, honesty(compared)).unwrap();
                for seeds in &seeds {
                    let want = drawn(whole.subgraph(seeds, 2).unwrap());
                    let reads = [
                        ("settled half", &halved as &dyn CodeView, None),
                        ("facts", &view, None),
                        ("held", &view, Some(&memo)),
                    ];
                    for (held, read, memo) in reads {
                        let honesty = honesty(compared);
                        let (got, _) =
                            Composed::records_around(&records, read, honesty, seeds, memo).unwrap();
                        same!(drawn(got), want, "{tree} {compared:?} {held} {seeds:?}");
                    }
                }
            }
        }
    }

    /// Each way a record is reached two hops from a seed, one row a seed: the ids whose governing
    /// decision is answered are the seed and what one hop from it reaches, and nothing further.
    #[test]
    fn a_record_is_answered_for_each_way_two_hops_reach_it() {
        let view = grown(0);
        let records = records_of(&ids(&view));
        // (the way, the seed, the ids whose governing decision is answered)
        let cases: [(&str, &str, &[&str]); 11] = [
            ("a file's members, the placeholders its calls land on and a doc naming it", "src/a.rs", &["docs/e.md", "src/a.rs", "src/a.rs::%compute", "src/a.rs::%draw", "src/a.rs::%vanish", "src/a.rs::Shape", "src/a.rs::helper", "src/a.rs::run", "src/a.rs::sub", "the-file"]),
            ("another file's entity a file names, a doc naming it, and its concept's governed members", "src/b.rs", &["community/1/0", "concept/1/0", "docs/d.md", "src/a.rs::Shape", "src/a.rs::run", "src/b.rs", "src/b.rs::Config", "src/b.rs::Config::draw", "src/b.rs::compute", "src/b.rs::draw", "stage/plan", "the-doc"]),
            ("an entity's file", "src/b.rs::draw", &["community/1/1", "src/b.rs", "src/b.rs::draw"]),
            ("a module declaration's file", "src/a.rs::sub", &["src/a.rs", "src/a.rs::sub", "src/sub.rs", "the-file"]),
            ("a file's module declaration", "src/sub.rs", &["src/a.rs::sub", "src/sub.rs", "src/sub.rs::Widget", "src/sub.rs::sub_fn"]),
            ("a doc's links both ways", "docs/d.md", &["concept/1/0", "docs/d.md", "docs/e.md", "src/a.rs::run", "src/b.rs", "stage/plan", "the-doc"]),
            ("a doc governing a concept's member and naming a file by its alias", "docs/e.md", &["concept/1/0", "docs/d.md", "docs/e.md", "find src/sub.rs", "src/a.rs", "src/a.rs::run", "src/b.rs", "src/c.rs", "src/sub.rs", "stage/plan", "the-c", "the-doc", "the-file"]),
            ("a decision's file and concept, never its concept's links", "dec docs/d.md", &["concept/1/0", "docs/d.md", "src/a.rs::run", "src/b.rs", "stage/plan", "the-doc"]),
            ("a concept", "concept/1/0", &["concept/1/0", "docs/d.md", "docs/e.md", "src/a.rs::run", "src/b.rs", "stage/plan", "the-doc"]),
            ("an alias, which names no node", "the-file", &[]),
            ("a record a doc names", "find src/sub.rs", &["docs/e.md", "find src/sub.rs", "src/sub.rs"]),
        ];
        for (way, seed, want) in cases {
            let seeds = [seed.to_string()];
            let (graph, _) =
                Composed::records_around(&records, &view, matching_honesty(), &seeds, None)
                    .unwrap();
            let governed: Vec<&str> = (graph.nodes.iter())
                .filter_map(|n| n.id.strip_prefix("dec "))
                .collect();
            assert_eq!(governed, want, "{way}: {seed}");
        }
    }

    /// The label of the records around a run counts the nodes its own two hops withheld: GIVEN a
    /// worktree that cannot be compared and a decision governing every id the code half holds,
    /// WHEN the records around each id and each decision are read, THEN the label counts no more
    /// than the walk's, and a file no record near the seed names is never counted.
    #[test]
    fn the_records_around_a_seed_count_no_node_withheld_past_the_two_hops() {
        let view = grown(0);
        let every = ids(&view);
        let records = records_of(&every);
        let honesty = || honesty(Compared::Uncomparable);
        let withheld = |seed: &str| {
            let seeds = [seed.to_string()];
            let (_, label) =
                Composed::records_around(&records, &view, honesty(), &seeds, None).unwrap();
            let walk = Composed::new(&records, &view, ViewFilter::default(), honesty()).unwrap();
            walk.subgraph(&seeds, 2).unwrap();
            (label.withheld, walk.stamp_label().withheld)
        };
        // (the seed, the nodes the read counts withheld, the nodes the walk does)
        for (seed, read, walk) in [
            // The file it governs.
            ("dec src/a.rs", 1, 1),
            // The doc it governs and the concept it realizes through it.
            ("dec docs/d.md", 2, 2),
            // A withheld seed, and of its members, which the walk counts, none.
            ("src/a.rs", 1, 5),
            // The records one hop from it, which name the file.
            ("find src/a.rs", 1, 1),
            ("f-1", 0, 0),
        ] {
            assert_eq!(withheld(seed), (read, walk), "{seed}: (the read, the walk)");
        }
        for id in &every {
            for seed in [id.clone(), format!("dec {id}")] {
                let (read, walk) = withheld(&seed);
                assert!(
                    read <= walk,
                    "{seed}: the read counts {read}, the walk {walk}"
                );
            }
        }
    }

    /// What a state request reads does not grow with the entities of the files its run names:
    /// GIVEN a run whose records name `src/a.rs`, and records of earlier runs about entities it
    /// holds and calls, WHEN the file gains 40 definitions, each calling and naming others, THEN
    /// the read asks for as many ids and is handed as many rows as before and answers the same
    /// records. Over a view that settles no half, a read after the first is handed none.
    #[test]
    fn the_records_around_a_file_are_read_without_the_files_entities() {
        let records = records_of(&ids(&grown(0)));
        let seeds = ["dec src/a.rs", "src/a.rs"].map(String::from);
        let read = |view: &Settles, memo: Option<&WholeMemo>| {
            view.taken();
            let honesty = matching_honesty();
            let (graph, _) =
                Composed::records_around(&records, view, honesty, &seeds, memo).unwrap();
            (view.taken(), drawn(graph))
        };
        let (few, many) = (halved(grown(0)), halved(grown(40)));
        let ((few_read, few_drawn), (many_read, many_drawn)) =
            (read(&few, None), read(&many, None));
        assert!(!few_drawn.0.is_empty(), "the read answers records");
        same!(many_drawn, few_drawn);
        assert_eq!(many_read, few_read, "rows read with 40 more definitions");

        let (memo, facts) = (WholeMemo::new(WholeMemo::BOUND), Settles::of(grown(40)));
        same!(read(&facts, Some(&memo)).1, few_drawn);
        let (again, drawn) = read(&facts, Some(&memo));
        same!(drawn, few_drawn);
        assert_eq!(again, 0, "rows a held half's read takes from the view");
    }

    /// Nor does what it asks of the record half: GIVEN the run and the records of
    /// `the_records_around_a_file_are_read_without_the_files_entities`, WHEN the file gains 40
    /// definitions, THEN the read asks the record half for as many ids as before, where the walk
    /// asks for each definition more than once.
    #[test]
    fn the_records_around_a_file_ask_the_record_half_for_none_of_its_entities() {
        let seeds = ["dec src/a.rs", "src/a.rs"].map(String::from);
        let asked = |more: usize, walks: bool| {
            let records = CountingRecords::new(records_of(&ids(&grown(0))));
            let view = halved(grown(more));
            let honesty = matching_honesty();
            if walks {
                let walk = Composed::new(&records, &view, ViewFilter::default(), honesty).unwrap();
                walk.subgraph(&seeds, 2).unwrap();
            } else {
                Composed::records_around(&records, &view, honesty, &seeds, None).unwrap();
            }
            records.asked()
        };
        assert_eq!(asked(40, false), asked(0, false), "the read");
        assert!(asked(40, true) >= asked(0, true) + 80, "the walk");
    }
}
