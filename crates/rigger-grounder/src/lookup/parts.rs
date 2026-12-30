//! The parts of the code a list of words names, for a surface that lists the parts themselves: the
//! graph half's own answer ([`graph::answer`]) of each word, with neither the text nor the prose
//! half read.

use serde::Serialize;

use super::graph::{self, Entity, TermGraph};
use crate::contextgraph::query::{node_file, split_id};
use crate::contextgraph::{place_text, ContextGraph};
use rigger_domain::code_view::Tests;

/// The most words one answer looks up: each is a read of the graph, and the dash answers one request
/// at a time.
const WORDS: usize = 12;

/// What the graph half answers of a list of words.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Parts {
    /// The first [`WORDS`] words, each once, in the order given.
    pub words: Vec<WordParts>,
    /// How many words were given, each counted once.
    pub asked: usize,
    /// The graph's label, which counts what the whole answer withheld, when it withheld any.
    pub withheld: Option<String>,
}

/// The parts one word names, as the graph section of the lookup's reply lists them.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WordParts {
    pub word: String,
    /// The parts read of those the word reached, in the reply's order.
    pub parts: Vec<Part>,
    /// How many parts the word reached in all.
    pub reached: usize,
    /// The nearest names, for a word that reached no part and is near one.
    pub nearest: Vec<String>,
    /// How many tests the word reaches, which are not listed.
    pub tests_hidden: usize,
}

/// One part a word names.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub id: String,
    /// Its name within the file its id names, the whole id where that names none.
    pub name: String,
    pub kind: String,
    /// Where it is defined ([`place_text`]), a file or a whole document at itself; `None` when its
    /// kind names no file ([`node_file`]).
    pub at: Option<String>,
}

/// The parts each of the first [`WORDS`] of `words` names in `graph`, or why it names none.
pub fn parts(words: &[String], graph: &dyn ContextGraph) -> Result<Parts, String> {
    let mut words = super::distinct_terms(words);
    let asked = words.len();
    words.truncate(WORDS);
    let answered = graph::answer(&words, graph, Tests::default())?;
    let label = answered.label;
    Ok(Parts {
        words: (words.iter().zip(answered.terms).zip(answered.test_hits))
            .map(|((word, found), tests_hidden)| {
                let (entities, reached, nearest) = match found {
                    TermGraph::Found {
                        entities, reached, ..
                    } => (entities, reached, Vec::new()),
                    TermGraph::Missing { nearest } => (Vec::new(), 0, nearest),
                };
                WordParts {
                    word: word.to_string(),
                    parts: entities.into_iter().map(part).collect(),
                    reached,
                    nearest,
                    tests_hidden,
                }
            })
            .collect(),
        asked,
        withheld: (label.withheld > 0).then(|| label.to_string()),
    })
}

/// `entity` as a part.
fn part(entity: Entity) -> Part {
    let site = entity.site;
    let at = match site.file {
        Some((file, line)) => Some(place_text(&file, line)),
        // The site leaves out a file that is the node itself.
        None => node_file(&site.kind, &site.id).map(str::to_string),
    };
    Part {
        name: split_id(&site.id).1.unwrap_or(&site.id).to_string(),
        kind: site.kind,
        id: site.id,
        at,
    }
}
