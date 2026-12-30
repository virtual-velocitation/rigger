//! One part of the project's code as its page shows it (spec 303): what [`part`] reads of one id
//! near it in the context graph. A part is a definition, a file, a concept, or any other thing the
//! graph holds, such as a decision or a document, each with what the graph gives of it.
//!
//! What a part uses and what uses it are one rule read both ways: a use is sure when the graph ties
//! it to exactly one definition, however sure the edge is, and unsure when several fit it
//! ([`crate::contextgraph::Referrer::ambiguous`]), as `rigger graph --lookup` marks it.
//!
//! [`standings`] says of the places a record names (spec 304) which open as such a part.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::query::{
    card, concept_label, file_of, is_part, is_test, member_set, memory_rail, split_id,
};
use super::query::{ConceptRef, GOD_NODE_DEGREE_THRESHOLD};
use super::{entity_site, ContextGraph, Error, Graph, Referrer, Tie, Use};
use super::{KIND_CODE_ENTITY, KIND_CONCEPT, KIND_FILE};
use crate::code_view::Tests;

/// The most entries of any one list a part's page shows.
pub const LISTED: usize = 50;

/// A part is a hub when more other parts than this are sure to use it.
pub const HUB_USED_BY: usize = GOD_NODE_DEGREE_THRESHOLD;

/// What the graph answers of the id an address names.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "found", rename_all = "kebab-case")]
pub enum Found {
    Part(Box<Part>),
    /// The graph holds no part of that id.
    Nothing,
    /// The graph holds it and withholds its code; `why` is what the answer's label says.
    Withheld {
        why: String,
    },
}

/// A list cut to its first [`LISTED`] entries, and how many it held.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Listed<T> {
    pub total: usize,
    pub shown: Vec<T>,
}

impl<T> Listed<T> {
    fn of(items: impl IntoIterator<Item = T>) -> Self {
        let mut shown: Vec<T> = items.into_iter().collect();
        let total = shown.len();
        shown.truncate(LISTED);
        Listed { total, shown }
    }
}

/// One part, as its page shows it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// Whether it is test code.
    pub test: bool,
    /// The file it is defined in, itself for a file; none for a part no file defines.
    pub file: Option<String>,
    /// Whether that file is a part of its own, which its id opens; false for a file itself.
    pub file_opens: bool,
    pub line: Option<u32>,
    /// The name of the group of the code it is in.
    pub group: Option<String>,
    pub concepts: Listed<ConceptRef>,
    pub comment: Comment,
    /// The decisions and findings that name the part itself.
    pub records: Records,
    /// Those that name the file it is in; none for a file, and for a part in none.
    pub file_records: Option<Records>,
    /// What it uses; none for a part that is neither a definition nor a file.
    pub uses: Option<Uses>,
    /// What uses it, counted on definitions alone.
    pub used_by: Option<UsedBy>,
    /// Where the tests are sure to refer to it, counted on definitions of production code alone.
    pub tests: Option<Listed<TestRef>>,
    /// What a file holds, or what realizes a concept, test code last.
    pub holds: Option<Listed<PartRef>>,
}

/// The comment the code carries on a part.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "read", rename_all = "kebab-case")]
pub enum Comment {
    Carried {
        text: String,
    },
    /// The graph reads no comment of a definition the language marks test-only
    /// ([`ContextGraph::doc`]), so it cannot tell whether there is one.
    Unread,
    None,
}

/// How many decisions and findings name one id.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Records {
    pub decisions: usize,
    pub findings: usize,
}

/// Another part a list names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PartRef {
    pub id: String,
    pub kind: String,
    pub test: bool,
}

/// What a part uses, itself left out.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Uses {
    pub sure: Listed<PartRef>,
    /// The names, as the code gives them, of the uses that fit several definitions.
    pub unsure: Listed<String>,
    /// The names the graph ties to no definition of the project.
    pub undefined: Listed<String>,
}

/// What uses a part, itself left out.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct UsedBy {
    /// Its total is the part's count of uses.
    pub sure: Listed<PartRef>,
    /// Those that may be using it, and are not sure to: no part of the count.
    pub unsure: Listed<PartRef>,
    /// The bound the count is above, for a hub.
    pub hub_above: Option<usize>,
}

/// One place a test refers to a part, by a call or any other mention: the test, or its file for a
/// mention outside every definition, and its `file:line`.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TestRef {
    pub test: String,
    pub at: String,
}

/// What `graph`, opened with tests shown, answers of `id`.
pub fn part(graph: &dyn ContextGraph, id: &str) -> Result<Found, Error> {
    let near = graph.subgraph(&[id.to_string()], 1)?;
    let node = near.nodes.iter().find(|n| n.id == id);
    let (Some(node), Some(card)) = (node, card(&near, id)) else {
        let label = graph.stamp_label();
        return Ok(match label.withheld {
            0 => Found::Nothing,
            _ => Found::Withheld {
                why: label.to_string(),
            },
        });
    };
    if !is_part(node) {
        return Ok(Found::Nothing);
    }
    let definition = node.kind == KIND_CODE_ENTITY;
    let test = is_test(node);
    let is_file = node.kind == KIND_FILE;
    let site = entity_site(node, 0);
    let referrers = match definition {
        true => graph.referrers(id, Tests::Include),
        false => Vec::new(),
    };
    let (file_records, file_opens) = match site.file.as_deref().filter(|file| *file != id) {
        Some(file) => {
            let near_file = graph.subgraph(&[file.to_string()], 1)?;
            let opens = (near_file.nodes.iter()).any(|n| n.id == file && is_part(n));
            (Some(Records::naming(&near_file, file)), opens)
        }
        None => (None, false),
    };
    let comment = match graph.doc(node) {
        Some(text) => Comment::Carried { text },
        // The graph bounds the definitions it reads the comments of, and no other.
        None if definition && graph.definition_end(&site)?.is_none() => Comment::Unread,
        None => Comment::None,
    };
    Ok(Found::Part(Box::new(Part {
        id: id.to_string(),
        name: match node.kind == KIND_CONCEPT {
            true => concept_label(node),
            false => card.label,
        },
        kind: site.kind,
        test,
        file: site.file,
        file_opens,
        line: Some(site.line).filter(|line| *line > 0),
        group: card.community,
        concepts: Listed::of(card.concepts),
        comment,
        records: Records::naming(&near, id),
        file_records,
        uses: (definition || is_file).then(|| uses(id, test, graph.uses(id))),
        used_by: definition.then(|| used_by(id, test, &referrers)),
        tests: (definition && !test).then(|| test_refs(&referrers)),
        holds: (is_file || node.kind == KIND_CONCEPT).then(|| holds(&near, id)),
    })))
}

/// Where a place a record names stands in the code as it is today (spec 304).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "stands", rename_all = "kebab-case")]
pub enum Standing {
    /// The graph holds it as a part, which its id opens.
    Part,
    /// The project's folder holds it, or holds the file it is in and the graph nothing of that file.
    Unmapped,
    Gone,
    /// It cannot be told, for the reason `why`.
    Untold {
        why: String,
    },
}

/// Where each of `ids` stands in the code `graph` describes; `in_project` says whether the project's
/// folder holds a path. While the graph withholds its code only a part it still answers can be told.
pub fn standings(
    graph: &dyn ContextGraph,
    ids: &[String],
    in_project: impl Fn(&str) -> bool,
) -> Result<Vec<Standing>, Error> {
    let parts_of = |ids: &[String]| -> Result<BTreeSet<String>, Error> {
        let near = graph.subgraph(ids, 0)?;
        let parts = near.nodes.into_iter().filter(is_part);
        Ok(parts.map(|n| n.id).collect())
    };
    let parts = parts_of(ids)?;
    let label = graph.stamp_label();
    let file = |id: &str| file_of(id).unwrap_or(id).to_string();
    let files = match label.compared.withholds_code() {
        true => BTreeSet::new(),
        false => parts_of(&ids.iter().map(|id| file(id)).collect::<Vec<_>>())?,
    };
    let standing = |id: &String| {
        if parts.contains(id) {
            return Standing::Part;
        }
        if label.compared.withholds_code() {
            return Standing::Untold {
                why: label.to_string(),
            };
        }
        let file = file(id);
        match in_project(id) || (!files.contains(&file) && in_project(&file)) {
            true => Standing::Unmapped,
            false => Standing::Gone,
        }
    };
    Ok(ids.iter().map(standing).collect())
}

impl Records {
    /// How many of `graph`'s decisions and findings name `id`.
    fn naming(graph: &Graph, id: &str) -> Self {
        let rail = memory_rail(graph, id);
        Records {
            decisions: rail.decisions.len(),
            findings: rail.findings.len(),
        }
    }
}

/// What the part `id` uses: the test mentions of a part that is not test code, a test twin's, are
/// no use of its own.
fn uses(id: &str, test: bool, all: Vec<Use>) -> Uses {
    let mut sure = BTreeMap::new();
    let (mut unsure, mut undefined) = (BTreeSet::new(), BTreeSet::new());
    for u in all.into_iter().filter(|u| test || !u.test) {
        match u.tie {
            Tie::One { id: to, .. } if to == id => {}
            Tie::One { id, kind, test } => {
                sure.insert(id.clone(), PartRef { id, kind, test });
            }
            Tie::Several => {
                unsure.insert(u.name);
            }
            Tie::Nothing => {
                undefined.insert(u.name);
            }
        }
    }
    Uses {
        sure: Listed::of(sure.into_values()),
        unsure: Listed::of(unsure),
        undefined: Listed::of(undefined),
    }
}

/// What uses the part `id`: test code only when the part is test code, which nothing else can use.
fn used_by(id: &str, test: bool, referrers: &[Referrer]) -> UsedBy {
    let users = |ambiguous: bool| -> BTreeMap<&str, PartRef> {
        (referrers.iter())
            .filter(|r| r.ambiguous == ambiguous && r.site != id && (test || !r.test))
            .map(|r| {
                let user = PartRef {
                    id: r.site.clone(),
                    kind: r.kind.clone(),
                    test: r.test,
                };
                (r.site.as_str(), user)
            })
            .collect()
    };
    let (sure, mut unsure) = (users(false), users(true));
    unsure.retain(|site, _| !sure.contains_key(site));
    UsedBy {
        hub_above: (sure.len() > HUB_USED_BY).then_some(HUB_USED_BY),
        sure: Listed::of(sure.into_values()),
        unsure: Listed::of(unsure.into_values()),
    }
}

/// Where the tests among `referrers` are sure to refer to the part, each place once, in the order
/// of the files and their lines.
fn test_refs(referrers: &[Referrer]) -> Listed<TestRef> {
    let places: BTreeSet<(&str, u32, &str)> = (referrers.iter())
        .filter(|r| r.test && !r.ambiguous)
        .map(|r| (split_id(&r.site).0, r.line, r.site.as_str()))
        .collect();
    Listed::of(places.into_iter().map(|(file, line, test)| TestRef {
        test: test.to_string(),
        at: format!("{file}:{line}"),
    }))
}

/// The parts the file or concept `id` holds, by id, test code after the rest.
fn holds(near: &Graph, id: &str) -> Listed<PartRef> {
    let mut held: Vec<PartRef> = (member_set(near, id).into_iter())
        .filter(|n| is_part(n))
        .map(|n| PartRef {
            id: n.id.clone(),
            kind: entity_site(n, 0).kind,
            test: is_test(n),
        })
        .collect();
    held.sort_by_key(|p| p.test);
    Listed::of(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_facts::{Def, DocConcept, DocLink, FileFacts, Half, Scope};
    use crate::code_view::{Cluster, Compared, FactsView, Groupings, ViewFilter};
    use crate::composed::tests::{honest, Grouped, LangMarked, Lines};
    use crate::composed::{Composed, DocReader, Indexed};
    use crate::contextgraph::{
        Graph, KIND_DECISION, KIND_DESIGN_DOC, KIND_FINDING, KIND_LESSON, KIND_RATIONALE,
        REL_ABOUT, REL_GOVERNS, REL_SPECIFIES, TIER_EXTRACTED,
    };
    use crate::resolve::tests::{call, code, def, qualified_call, stamp, tagged};
    use crate::test_support::{edge, plain};

    /// `src/a.rs::run`, documented, calls `helper` twice, itself, `draw`, which `src/b.rs` and
    /// `src/d.rs` both define, and `println`, which no file defines, and names the type `Canvas` of
    /// `src/b.rs`; `src/a.rs`, documented, imports `Canvas`. `src/c.rs::paint` calls `run`, a
    /// `draw` and `Canvas::draw`, so it is sure to use `src/b.rs::Canvas::draw` and may use it by
    /// the bare name too, and `src/c.rs` calls `run` outside every definition. The test
    /// `src/a.rs::tests::checks` calls `run` twice and the test helper `made`; `tests/it.rs` calls
    /// `run` from a test and outside every definition, and its test names `Canvas` on line 10 and
    /// twice on line 3, and calls a `draw`; beside it stand a documented helper, one that is not and
    /// a constant, none of them marked as a test. The test `src/a.rs::alone` stands outside
    /// `tests`. The document `docs/d.md` cites `runner.rs:9`, which nothing else names, and has a
    /// section; a remark stands in `page.html`, a file nothing else is read of.
    fn files() -> Vec<FileFacts> {
        let documented = |span: (u32, u32), d: Def| Def {
            doc: Some(span),
            ..d
        };
        let a = FileFacts {
            doc: Some((1, 1)),
            ..code(
                "src/a.rs",
                "rust",
                Scope::Product,
                vec![
                    documented((3, 3), def("run", "function", 4, None, false)),
                    def("helper", "function", 12, None, false),
                    def("tests", "module", 20, None, true),
                    documented(
                        (21, 21),
                        def("tests::checks", "function", 22, Some(2), true),
                    ),
                    def("tests::made", "function", 30, Some(2), true),
                    def("alone", "function", 40, None, true),
                ],
                vec![
                    call("helper", Some(0), 5, false),
                    call("helper", Some(0), 6, false),
                    call("draw", Some(0), 7, false),
                    call("println", Some(0), 8, false),
                    call("run", Some(0), 9, false),
                    tagged("type", "Canvas", Some(0), 4),
                    tagged("use", "Canvas", None, 2),
                    call("run", Some(3), 23, true),
                    call("run", Some(3), 24, true),
                    call("made", Some(3), 25, true),
                ],
            )
        };
        let mut b = code(
            "src/b.rs",
            "rust",
            Scope::Product,
            vec![
                def("Canvas", "type", 2, None, false),
                def("Canvas::draw", "function", 5, Some(0), false),
            ],
            vec![],
        );
        b.defs[1].leaf = "draw".into();
        let c = code(
            "src/c.rs",
            "rust",
            Scope::Product,
            vec![def("paint", "function", 3, None, false)],
            vec![
                call("run", Some(0), 4, false),
                call("draw", Some(0), 5, false),
                qualified_call("Canvas::draw", 6, false),
                call("run", None, 9, false),
            ],
        );
        let d = code(
            "src/d.rs",
            "rust",
            Scope::Product,
            vec![def("draw", "function", 1, None, false)],
            vec![],
        );
        let it = code(
            "tests/it.rs",
            "rust",
            Scope::Test,
            vec![
                def("it_runs", "function", 1, None, true),
                documented((20, 20), def("drawn", "function", 21, None, false)),
                def("blank", "function", 24, None, false),
                def("WIDE", "constant", 27, None, false),
            ],
            vec![
                call("run", Some(0), 2, true),
                call("run", None, 9, true),
                tagged("type", "Canvas", Some(0), 10),
                tagged("type", "Canvas", Some(0), 3),
                tagged("type", "Canvas", Some(0), 3),
                call("draw", Some(0), 4, true),
            ],
        );
        let doc = FileFacts {
            path: "docs/d.md".into(),
            lang: "markdown".into(),
            half: Half::Design,
            doc_concepts: vec![
                DocConcept {
                    kind: KIND_DESIGN_DOC.into(),
                    id: "docs/d.md".into(),
                    title: "D".into(),
                },
                DocConcept {
                    kind: KIND_DESIGN_DOC.into(),
                    id: "docs/d.md#why".into(),
                    title: "Why".into(),
                },
                DocConcept {
                    kind: KIND_RATIONALE.into(),
                    id: "page.html#L7".into(),
                    title: "Remark".into(),
                },
            ],
            doc_links: vec![DocLink {
                from: "docs/d.md".into(),
                rel: REL_SPECIFIES.into(),
                to: "runner.rs:9".into(),
            }],
            ..Default::default()
        };
        vec![a, b, c, d, it, doc]
    }

    /// The tree of `files` with `run` and `helper` in the community `the runners`, and `run`,
    /// `src/b.rs`, `docs/d.md` and what that cites realizing the concept `running`.
    fn tree(files: Vec<FileFacts>) -> Grouped {
        let cluster = |id: &str, label: &str, members: &[&str]| Cluster {
            id: id.into(),
            label: label.into(),
            resolution: 1.0,
            hash: "h".into(),
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        Grouped {
            facts: FactsView::new(stamp(), files),
            groupings: Groupings {
                communities: vec![cluster(
                    "community/1/0",
                    "the runners",
                    &["src/a.rs::run", "src/a.rs::helper"],
                )],
                concepts: vec![cluster(
                    "concept/1/0",
                    "running",
                    &["src/a.rs::run", "src/b.rs", "docs/d.md", "runner.rs:9"],
                )],
            },
        }
    }

    /// One decision, one finding and one lesson naming `src/a.rs::run`, two decisions and one
    /// finding naming `src/a.rs`, and a decision governing a path the tree does not hold.
    fn records() -> Indexed {
        let kinds = [
            ("dec-1", KIND_DECISION),
            ("dec-2", KIND_DECISION),
            ("dec-3", KIND_DECISION),
            ("f1", KIND_FINDING),
            ("f2", KIND_FINDING),
            ("l1", KIND_LESSON),
        ];
        let names = [
            ("dec-1", "src/a.rs::run", REL_GOVERNS),
            ("f1", "src/a.rs::run", REL_ABOUT),
            ("l1", "src/a.rs::run", REL_ABOUT),
            ("dec-2", "src/a.rs", REL_GOVERNS),
            ("dec-3", "src/a.rs", REL_GOVERNS),
            ("f2", "src/a.rs", REL_ABOUT),
            ("dec-3", "docs/gone.md", REL_GOVERNS),
        ];
        let graph = Graph {
            nodes: kinds.map(|(id, kind)| plain(id, kind)).to_vec(),
            edges: names
                .map(|(from, to, rel)| edge(from, to, rel, TIER_EXTRACTED))
                .to_vec(),
        };
        Indexed::new(graph, Vec::new())
    }

    /// What the graph of `view`, compared with its worktree as `compared` says, answers of `id`.
    fn read(view: &Grouped, compared: Compared, id: &str) -> Found {
        asked(view, compared, |graph| part(graph, id).unwrap())
    }

    /// What `ask` answers from the graph of `view`, compared with its worktree as `compared` says.
    fn asked<T>(view: &Grouped, compared: Compared, ask: impl FnOnce(&dyn ContextGraph) -> T) -> T {
        let lines = Lines(vec![
            ("src/a.rs", (1, 1), "//! The runner."),
            ("src/a.rs", (3, 3), "/// Runs."),
            ("src/a.rs", (21, 21), "/// Checks."),
            ("tests/it.rs", (20, 20), "/// Draws."),
        ]);
        let docs = DocReader {
            lines: &lines,
            extract: &LangMarked,
        };
        let filter = ViewFilter {
            tests: Tests::Include,
        };
        let records = records();
        let near = Composed::near(&records, view, filter, honest(compared), Some(docs)).unwrap();
        ask(&near)
    }

    /// The part `id` of the tree of [`files`], read from a worktree that matches it.
    fn opened(id: &str) -> Part {
        opened_of(&tree(files()), id)
    }

    fn opened_of(view: &Grouped, id: &str) -> Part {
        match read(view, Compared::Overlaid(0), id) {
            Found::Part(part) => *part,
            other => panic!("{id}: {other:?}"),
        }
    }

    fn list<T>(shown: Vec<T>) -> Listed<T> {
        Listed {
            total: shown.len(),
            shown,
        }
    }

    fn names(shown: &[&str]) -> Listed<String> {
        list(shown.iter().map(|s| s.to_string()).collect())
    }

    /// Parts as (id, kind), none of them test code.
    fn parts(shown: &[(&str, &str)]) -> Listed<PartRef> {
        list(
            shown
                .iter()
                .map(|&(id, kind)| part_ref(id, kind, false))
                .collect(),
        )
    }

    fn part_ref(id: &str, kind: &str, test: bool) -> PartRef {
        PartRef {
            id: id.into(),
            kind: kind.into(),
            test,
        }
    }

    fn records_of(decisions: usize, findings: usize) -> Records {
        Records {
            decisions,
            findings,
        }
    }

    /// The whole of one part: GIVEN `src/a.rs::run`, THEN its page has its name, kind, place,
    /// group, concept and comment, what it uses once each and itself never, the sure told from
    /// the unsure and the undefined, its users less the tests and less itself, every test that
    /// refers to it with each place it does, and the records naming it apart from those naming its file, the lesson in
    /// neither.
    #[test]
    fn a_definition_opens_with_all_the_graph_gives_of_it() {
        let test_ref = |test: &str, at: &str| TestRef {
            test: test.into(),
            at: at.into(),
        };
        let want = Part {
            id: "src/a.rs::run".into(),
            name: "run".into(),
            kind: "function".into(),
            test: false,
            file: Some("src/a.rs".into()),
            file_opens: true,
            line: Some(4),
            group: Some("the runners".into()),
            concepts: list(vec![ConceptRef {
                id: "concept/1/0".into(),
                label: "running".into(),
            }]),
            comment: Comment::Carried {
                text: "rust: /// Runs.".into(),
            },
            records: records_of(1, 1),
            file_records: Some(records_of(2, 1)),
            uses: Some(Uses {
                sure: parts(&[
                    ("src/a.rs::helper", "function"),
                    ("src/b.rs::Canvas", "type"),
                ]),
                unsure: names(&["draw"]),
                undefined: names(&["println"]),
            }),
            used_by: Some(UsedBy {
                sure: parts(&[("src/c.rs", "file"), ("src/c.rs::paint", "function")]),
                unsure: parts(&[]),
                hub_above: None,
            }),
            tests: Some(list(vec![
                test_ref("src/a.rs::tests::checks", "src/a.rs:23"),
                test_ref("src/a.rs::tests::checks", "src/a.rs:24"),
                test_ref("tests/it.rs::it_runs", "tests/it.rs:2"),
                test_ref("tests/it.rs", "tests/it.rs:9"),
            ])),
            holds: None,
        };
        assert_eq!(opened("src/a.rs::run"), want);
    }

    /// Both ends of one use agree. A use tied to one definition is in the user's sure uses and in
    /// the used part's sure users; one that several definitions fit is a name in the user's unsure
    /// uses and leaves the user in each fitting part's unsure users, so a part whose every use is
    /// unsure has no user counted; a part sure to use another by one mention is not listed again
    /// for a mention that only may name it.
    #[test]
    fn both_ends_of_a_use_say_the_same_of_it() {
        let used_by = |id: &str| opened(id).used_by.unwrap();
        let uses = |id: &str| opened(id).uses.unwrap();
        let paint = uses("src/c.rs::paint");
        assert_eq!(
            paint.sure,
            parts(&[
                ("src/a.rs::run", "function"),
                ("src/b.rs::Canvas::draw", "function")
            ])
        );
        assert_eq!(paint.unsure, names(&["draw"]));
        assert_eq!(paint.undefined, names(&[]));

        // (the part, its sure users, its unsure users)
        type Users = &'static [(&'static str, &'static str)];
        let rows: [(&str, Users, Users); 4] = [
            ("src/a.rs::helper", &[("src/a.rs::run", "function")], &[]),
            (
                "src/b.rs::Canvas",
                &[("src/a.rs", "file"), ("src/a.rs::run", "function")],
                &[],
            ),
            (
                "src/b.rs::Canvas::draw",
                &[("src/c.rs::paint", "function")],
                &[("src/a.rs::run", "function")],
            ),
            (
                "src/d.rs::draw",
                &[],
                &[
                    ("src/a.rs::run", "function"),
                    ("src/c.rs::paint", "function"),
                ],
            ),
        ];
        for (id, sure, unsure) in rows {
            let got = used_by(id);
            assert_eq!(got.sure, parts(sure), "{id}: sure");
            assert_eq!(got.unsure, parts(unsure), "{id}: unsure");
        }
    }

    /// A tree whose `src/hub.rs::hub` calls itself and is called by `users` definitions of files
    /// of their own, the first of them twice, and by two tests, and calls each of those definitions.
    fn hub(users: usize) -> Grouped {
        let made = |i: usize| format!("made{i:02}");
        let mut calls = vec![call("hub", Some(0), 2, false)];
        calls.extend((0..users).map(|i| call(&made(i), Some(0), 3, false)));
        let mut files = vec![code(
            "src/hub.rs",
            "rust",
            Scope::Product,
            vec![def("hub", "function", 1, None, false)],
            calls,
        )];
        for i in 0..users {
            let mentions = [4, 5]
                .into_iter()
                .take(if i == 0 { 2 } else { 1 })
                .map(|line| call("hub", Some(0), line, false));
            files.push(code(
                &format!("src/{}.rs", made(i)),
                "rust",
                Scope::Product,
                vec![def(&made(i), "function", 3, None, false)],
                mentions.collect(),
            ));
        }
        files.push(code(
            "tests/it.rs",
            "rust",
            Scope::Test,
            vec![
                def("one", "function", 1, None, true),
                def("two", "function", 5, None, true),
            ],
            vec![call("hub", Some(0), 2, true), call("hub", Some(1), 6, true)],
        ));
        tree(files)
    }

    /// The count of a part's uses is of the other production parts sure to use it, each once
    /// however often it does, whatever the page shows of them: a part is a hub from one above the
    /// bound, and a list is cut at [`LISTED`] while its total still counts every entry.
    #[test]
    fn a_part_is_a_hub_above_the_bound_and_every_list_is_cut_with_its_total() {
        // (how many use it and it uses, how many of each are shown, the bound a hub is above)
        for (many, shown, hub_above) in [
            (0, 0, None),
            (1, 1, None),
            (5, 5, None),
            (6, 6, Some(5)),
            (50, 50, Some(5)),
            (51, 50, Some(5)),
        ] {
            let part = opened_of(&hub(many), "src/hub.rs::hub");
            let made = |i: usize| {
                let made = format!("made{i:02}");
                part_ref(&format!("src/{made}.rs::{made}"), "function", false)
            };
            let want = Listed {
                total: many,
                shown: (0..shown).map(made).collect(),
            };
            let used_by = part.used_by.unwrap();
            assert_eq!(used_by.sure, want, "{many} users");
            assert_eq!(used_by.hub_above, hub_above, "{many} users");
            assert_eq!(part.uses.unwrap().sure, want, "{many} uses");
        }
    }

    /// A part that is test code: its users are the test code that uses it, since only test code
    /// can, and are counted, and no test count of its own is claimed.
    #[test]
    fn a_part_of_the_tests_is_used_by_tests() {
        let made = opened("src/a.rs::tests::made");
        assert!(made.test);
        assert_eq!(
            made.used_by.unwrap().sure,
            list(vec![part_ref("src/a.rs::tests::checks", "function", true)])
        );
        assert_eq!(made.tests, None);

        let checks = opened("src/a.rs::tests::checks");
        assert_eq!(
            checks.uses.unwrap().sure,
            list(vec![
                part_ref("src/a.rs::run", "function", false),
                part_ref("src/a.rs::tests::made", "function", true),
            ])
        );
        assert!(!opened("src/a.rs::helper").test);
    }

    /// A comment is said unread of a part the code marks as a test alone, whether it carries one or
    /// not, since the graph reads none there. Any other part's comment is read, that of a helper or
    /// a constant of a test file as that of production code, so where there is none it is said.
    #[test]
    fn a_comment_is_unread_of_what_the_code_marks_as_a_test_alone() {
        let carried = |text: &str| Comment::Carried { text: text.into() };
        // (the part, whether it is test code, its comment)
        for (id, test, comment) in [
            ("src/a.rs::run", false, carried("rust: /// Runs.")),
            ("src/a.rs::helper", false, Comment::None),
            ("tests/it.rs::drawn", true, carried("rust: /// Draws.")),
            ("tests/it.rs::blank", true, Comment::None),
            ("tests/it.rs::WIDE", true, Comment::None),
            ("tests/it.rs::it_runs", true, Comment::Unread),
            ("src/a.rs::tests::checks", true, Comment::Unread),
            ("src/a.rs::tests::made", true, Comment::Unread),
        ] {
            let part = opened(id);
            assert_eq!((part.test, part.comment), (test, comment), "{id}");
        }
    }

    /// A test twin's uses are a test's, though its id is the product definition's: they are no use
    /// of the product part, and at the other end a test that calls, not a user.
    #[test]
    fn a_test_twin_s_uses_are_no_use_of_the_product_part() {
        let view = tree(vec![code(
            "src/t.rs",
            "rust",
            Scope::Product,
            vec![
                def("go", "function", 1, None, false),
                def("go", "function", 9, None, true),
                def("aid", "function", 20, None, false),
                def("only_tested", "function", 30, None, false),
            ],
            vec![
                call("aid", Some(0), 2, false),
                call("only_tested", Some(1), 10, true),
            ],
        )]);
        let go = opened_of(&view, "src/t.rs::go");
        assert!(!go.test);
        assert_eq!(
            go.uses.unwrap().sure,
            parts(&[("src/t.rs::aid", "function")])
        );
        let tested = opened_of(&view, "src/t.rs::only_tested");
        assert_eq!(tested.used_by.unwrap().sure, parts(&[]));
        assert_eq!(
            tested.tests.unwrap(),
            list(vec![TestRef {
                test: "src/t.rs::go".into(),
                at: "src/t.rs:10".into(),
            }])
        );
    }

    /// The tests of a part are all those sure to refer to it, whatever they do with it, each place
    /// once and in the order of the files and their lines: a type that a test names is referred to as
    /// a function that one calls is, and a test that may mean either of two parts is in neither's.
    #[test]
    fn the_tests_of_a_part_are_those_sure_to_refer_to_it() {
        // (the part, the places of `tests/it.rs::it_runs` that refer to it)
        let rows: [(&str, &[&str]); 4] = [
            ("src/b.rs::Canvas", &["tests/it.rs:3", "tests/it.rs:10"]),
            ("src/b.rs::Canvas::draw", &[]),
            ("src/d.rs::draw", &[]),
            ("src/a.rs::helper", &[]),
        ];
        for (id, places) in rows {
            let want = (places.iter())
                .map(|at| TestRef {
                    test: "tests/it.rs::it_runs".into(),
                    at: at.to_string(),
                })
                .collect();
            assert_eq!(opened(id).tests, Some(list(want)), "{id}");
        }
    }

    /// A file opens with what it holds, test code last, its own uses, those outside every
    /// definition, and its own comment and records, which are given once; its users and tests are
    /// its definitions' to count. A test file is test code.
    #[test]
    fn a_file_opens_with_what_it_holds_and_uses() {
        let file = opened("src/a.rs");
        assert_eq!(
            (file.name.as_str(), file.kind.as_str()),
            ("src/a.rs", "file")
        );
        assert_eq!((file.file.as_deref(), file.line), (Some("src/a.rs"), None));
        assert_eq!(
            file.comment,
            Comment::Carried {
                text: "rust: //! The runner.".into()
            }
        );
        assert_eq!(file.records, records_of(2, 1));
        assert_eq!(file.file_records, None);
        assert_eq!(
            file.uses.unwrap(),
            Uses {
                sure: parts(&[("src/b.rs::Canvas", "type")]),
                unsure: names(&[]),
                undefined: names(&[]),
            }
        );
        assert_eq!((file.used_by, file.tests), (None, None));
        assert_eq!(
            file.holds.unwrap(),
            list(vec![
                part_ref("src/a.rs::helper", "function", false),
                part_ref("src/a.rs::run", "function", false),
                part_ref("src/a.rs::alone", "function", true),
                part_ref("src/a.rs::tests", "module", true),
                part_ref("src/a.rs::tests::checks", "function", true),
                part_ref("src/a.rs::tests::made", "function", true),
            ])
        );
        assert!(!file.test);

        let tests = opened("tests/it.rs");
        assert!(tests.test);
        assert_eq!(
            tests.uses.unwrap().sure,
            parts(&[("src/a.rs::run", "function")])
        );
        assert_eq!(
            tests.comment,
            Comment::None,
            "a test file's own comment is read"
        );
    }

    /// A concept opens with what realizes it, the decision governing one of its members among them
    /// and a citation the graph holds nothing for left out, and that decision with its concept;
    /// neither is defined in the code, so neither is said to use or be used.
    #[test]
    fn a_part_the_code_does_not_define_opens_with_what_the_graph_has() {
        let bare = |id: &str, name: &str, kind: &str| Part {
            id: id.into(),
            name: name.into(),
            kind: kind.into(),
            test: false,
            file: None,
            file_opens: false,
            line: None,
            group: None,
            concepts: list(vec![]),
            comment: Comment::None,
            records: records_of(0, 0),
            file_records: None,
            uses: None,
            used_by: None,
            tests: None,
            holds: None,
        };
        assert_eq!(
            opened("concept/1/0"),
            Part {
                holds: Some(parts(&[
                    ("dec-1", "decision"),
                    ("docs/d.md", "design-doc"),
                    ("src/a.rs::run", "function"),
                    ("src/b.rs", "file"),
                ])),
                ..bare("concept/1/0", "running", "concept")
            }
        );
        assert_eq!(
            opened("dec-1"),
            Part {
                concepts: list(vec![ConceptRef {
                    id: "concept/1/0".into(),
                    label: "running".into(),
                }]),
                ..bare("dec-1", "dec-1", "decision")
            }
        );
    }

    /// The file a part is defined in opens where the graph holds it as a part, and does not where it
    /// holds nothing of it but the part; a file is not said to open from itself.
    #[test]
    fn a_part_says_whether_the_file_it_is_defined_in_opens() {
        // (the part, its file, whether that opens)
        for (id, file, opens) in [
            ("src/a.rs::run", "src/a.rs", true),
            ("docs/d.md#why", "docs/d.md", true),
            ("page.html#L7", "page.html", false),
            ("src/a.rs", "src/a.rs", false),
        ] {
            let part = opened(id);
            assert_eq!(
                (part.file.as_deref(), part.file_opens),
                (Some(file), opens),
                "{id}"
            );
            if file != id {
                let holds = matches!(
                    read(&tree(files()), Compared::Overlaid(0), file),
                    Found::Part(_)
                );
                assert_eq!(holds, opens, "{file}: its own address agrees");
            }
        }
    }

    /// An id the graph holds nothing for, one only a record or a document cites, a placeholder a use
    /// lands on, a group of the code and an empty id name no part; a part whose code is withheld is held, and is answered with the
    /// label's own reason and nothing else, which an id the graph does not hold never is.
    #[test]
    fn an_id_that_is_no_part_and_a_part_withheld_are_told_apart() {
        for id in [
            "src/a.rs::Nope",
            "src/gone.rs",
            "docs/gone.md",
            "runner.rs:9",
            "src/a.rs::%draw",
            "src/a.rs::%println",
            "community/1/0",
            "",
        ] {
            let got = read(&tree(files()), Compared::Overlaid(0), id);
            assert_eq!(got, Found::Nothing, "{id:?}");
        }
        for (id, want) in [
            (
                "src/a.rs::run",
                Found::Withheld {
                    why: "describes t; W cannot be compared; 1 withheld".into(),
                },
            ),
            (
                "src/a.rs",
                Found::Withheld {
                    why: "describes t; W cannot be compared; 7 withheld".into(),
                },
            ),
            ("src/a.rs::Nope", Found::Nothing),
        ] {
            let got = read(&tree(files()), Compared::Uncomparable, id);
            assert_eq!(got, want, "{id}: not compared");
        }
    }

    /// WHERE A PLACE STANDS IN THE CODE (spec 304): a part the graph holds is one, whatever its kind;
    /// what it holds none for is unmapped where the project's folder holds it, or holds the file it is
    /// in and the graph holds nothing of that file, and gone elsewhere, a definition or a section of a
    /// file the graph reads among those. Nothing asked is nothing answered.
    #[test]
    fn a_place_is_a_part_or_unmapped_or_gone() {
        use Standing::{Gone, Part, Unmapped};
        let folder = ["src", "src/a.rs", "docs/d.md", "Cargo.toml", "page.html"];
        let rows = [
            ("src/a.rs", Part),
            ("src/a.rs::run", Part),
            ("src/a.rs::tests::checks", Part),
            ("docs/d.md", Part),
            ("docs/d.md#why", Part),
            ("concept/1/0", Part),
            ("dec-1", Part),
            ("page.html#L7", Part),
            ("src", Unmapped),
            ("Cargo.toml", Unmapped),
            ("Cargo.toml::dependencies", Unmapped),
            ("page.html", Unmapped),
            ("page.html#L9", Unmapped),
            ("src/a.rs::Nope", Gone),
            ("src/a.rs::%draw", Gone),
            ("docs/d.md#old", Gone),
            ("docs/gone.md", Gone),
            ("src/gone.rs", Gone),
            ("src/gone.rs::f", Gone),
            ("runner.rs:9", Gone),
            ("a remark", Gone),
        ];
        let ids: Vec<String> = rows.iter().map(|(id, _)| id.to_string()).collect();
        let stand = |ids: &[String]| {
            let in_project = |place: &str| folder.contains(&place);
            asked(&tree(files()), Compared::Overlaid(0), |graph| {
                standings(graph, ids, in_project).unwrap()
            })
        };
        let read: Vec<(&str, Standing)> = ids.iter().map(String::as_str).zip(stand(&ids)).collect();
        assert_eq!(read, rows);
        assert_eq!(stand(&[]), []);
    }

    /// While the graph withholds its code, where a place stands cannot be told, for the reason its label
    /// gives, whether it is withheld, in the project's folder or in neither; a part that is no code is
    /// still one.
    #[test]
    fn a_place_cannot_be_told_while_the_code_is_withheld() {
        let untold = || Standing::Untold {
            why: "describes t; W cannot be compared; 1 withheld".into(),
        };
        let rows = [
            ("src/a.rs::run", untold()),
            ("dec-1", Standing::Part),
            ("src", untold()),
            ("src/gone.rs", untold()),
        ];
        let ids = rows.each_ref().map(|(id, _)| id.to_string());
        let read = asked(&tree(files()), Compared::Uncomparable, |graph| {
            standings(graph, &ids, |place| place == "src").unwrap()
        });
        assert_eq!(read, rows.map(|(_, standing)| standing));
    }
}
