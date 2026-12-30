//! The combined lookup engine (the `Lookup` interface's one implementation): one call answers a list
//! of terms from three sources at once, each in its own labelled section of one bounded reply.
//!
//! - `graph`: each term resolved against the code graph's entity names ([`names`]) and answered
//!   with its definition site, its doc, its referrers under each label (test ones only under the
//!   include and only tests modes) and its callees,
//!   under the graph's label, which says the graph describes the caller's tree, or withholds and
//!   counts every code hit when that tree cannot be compared ([`graph`]).
//! - `text`: a live literal scan of the files the caller's tree source lists, no index
//!   ([`text`]).
//! - `prose`: the tree's prose and the graph's records ranked by relevance ([`prose`]).
//!
//! Every section is answered from the tree at the engine's root, the caller's own working tree,
//! and the one reply budget ([`budget`]) bounds the whole reply. A surface that lists the parts the
//! terms name, and no more, takes the graph half's answer alone ([`parts()`]).

mod budget;
mod graph;
#[cfg(feature = "symbols")]
mod names;
mod parts;
mod prose;
mod text;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::contextgraph::ContextGraph;
pub use parts::{parts, Part, Parts, WordParts};
use rigger_domain::code_view::{Tests, TreeSource};
pub use rigger_domain::lookup::Lookup;

/// The combined lookup over the working tree at one root: the caller's own tree, whose tree
/// source lists the files its text scan reads. It keeps one thing between calls, the in-memory
/// prose index, which each call brings up to date with the tree's prose and the graph's records
/// before it ranks.
pub struct TreeLookup {
    root: PathBuf,
    source: Box<dyn TreeSource + Send + Sync>,
    prose: Mutex<prose::ProseIndex>,
}

impl TreeLookup {
    /// The lookup over the working tree at `root`, its text scan reading the files `source` lists
    /// there, beside an empty prose index. `root` is the top of its checkout (a git top level,
    /// else the directory itself), the directory `source` names its files from, so each listed
    /// file is read where it stands.
    pub fn new(root: impl Into<PathBuf>, source: Box<dyn TreeSource + Send + Sync>) -> TreeLookup {
        TreeLookup {
            root: root.into(),
            source,
            prose: Mutex::new(prose::ProseIndex::default()),
        }
    }

    /// The tree this lookup answers from.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Lookup for TreeLookup {
    fn lookup(
        &self,
        terms: &[String],
        graph: Result<&dyn ContextGraph, String>,
        tests: Tests,
    ) -> Result<String, String> {
        let terms = distinct_terms(terms);
        if terms.is_empty() {
            return Err("lookup: pass one or more non-empty terms".to_string());
        }
        let graph_half = graph.clone().and_then(|g| graph::answer(&terms, g, tests));
        let text_half = (self.source.text_files(&self.root))
            .and_then(|files| text::scan(&self.root, &files, &terms));
        let records = graph.and_then(prose::records);
        let prose_half = self
            .prose
            .lock()
            .map_err(|_| "the prose index is poisoned by an earlier failed lookup".to_string())
            .and_then(|mut index| index.rank(&self.root, &terms, records));
        Ok(budget::reply(&terms, graph_half, text_half, prose_half))
    }
}

/// What `term` is nearest to when [`ContextGraph::locate`] resolves it to nothing, named as the
/// graph section names it: the ids a case or separator variant, a prefix or a misspelling of it
/// reaches, else the names sharing its longest prefix, none when the graph holds no near name.
/// `None` in a build without code extraction, whose graph holds no code entity to be near.
pub fn nearest(
    term: &str,
    graph: &dyn ContextGraph,
) -> Result<Option<Vec<String>>, crate::contextgraph::Error> {
    graph::nearest(term.trim(), graph)
}

/// How a reply names what a term no entity carries is nearest to: `nearest: a, b`, or that the
/// graph holds no near name.
pub fn nearest_line(nearest: &[String]) -> String {
    if nearest.is_empty() {
        "the graph holds no near name".to_string()
    } else {
        format!("nearest: {}", nearest.join(", "))
    }
}

/// The non-empty terms of `terms`, trimmed, each once, in the order given.
fn distinct_terms(terms: &[String]) -> Vec<&str> {
    let mut seen = std::collections::BTreeSet::new();
    terms
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && seen.insert(*t))
        .collect()
}

/// The lowercase words of `term`, split at every character that is not a letter or digit and at
/// every case boundary (`applyDamage`, `apply_damage`, `apply-damage` and `ApplyDamage` are all
/// `apply`, `damage`; `HTTPServer` is `http`, `server`): the one word rule name resolution and the
/// prose query share.
pub(crate) fn words(term: &str) -> Vec<String> {
    let chars: Vec<char> = term.chars().collect();
    let mut out = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let boundary = c.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase()
                    || p.is_ascii_digit()
                    || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
            });
        if boundary && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        word.extend(c.to_lowercase());
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The normalised form of a name: its [`words`] run together, so every spelling of one name
/// across snake, camel, kebab and letter case is one key. Read in one pass over its letters and
/// digits, lowercased, which is what joining its words yields without splitting it first.
#[cfg(feature = "symbols")]
pub(crate) fn normalise(term: &str) -> String {
    term.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests;
