//! The symbol extraction: a projection of the code tree into definitions, references, and a
//! name-level, per-language cross-reference graph (architecture 5.5). Designed once for its
//! several consumers (the code store's extractor and - in spec 16 - blast-radius).
//! The grounder reads the code store's view; nothing here persists an index.
//!
//! Dependency direction (principle 7): the `model` is PARSER-FREE. tree-sitter is confined to
//! `extract` and `registry`.

pub mod model;

/// Tags-based extraction over an INJECTED `(grammar, tag query)` pair - the ONE place
/// a parse runs.
pub mod extract;

/// Project path rules read off a path alone: the dev-only path predicate and an out-of-line
/// `mod` declaration's candidate files.
pub mod paths;

/// The `extension -> (grammar, tag query)` registry: maps a file to the grammar the
/// extractor injects, for the five shipped languages, with a `--language` override
/// (unit 2).
pub mod registry;

// The `symbols` grounder (unit 4): the `Grounder` interface over the code store's view of the head,
// ranking a definition-name match above a reference above an incidental prose mention.
// The binary's `select_grounder` builds it over the project's code store.
pub mod grounder;

use crate::grounder::symbols::model::Lang;

/// The symbols of the file at `path` under the grammar the registry resolves for that path and
/// `override_lang`, beside the text they were extracted from, or why the grammar cannot tag that
/// text: none when no grammar resolves, an inner none when `source` answers no text. `source` is
/// asked for the text only once a grammar resolves, so a path under no grammar costs no read.
/// This is the ONE place a path's grammar is paired with the extraction its stored symbols come
/// from, so every reader of them, a show surface's body bound included, reads the same symbols
/// from the same text.
pub(crate) fn extracted<S: AsRef<str>>(
    path: &str,
    source: impl FnOnce() -> Option<S>,
    override_lang: Option<Lang>,
) -> Option<Option<(S, Result<model::FileSymbols, String>)>> {
    let grammar = registry::for_path(path, override_lang)?;
    Some(source().map(|text| {
        let symbols = grammar
            .tags()
            .and_then(|tags| extract::extract(text.as_ref(), grammar.lang, tags));
        (text, symbols)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grounder::symbols::model::Kind;

    /// The text is asked for only once a grammar resolves: a path under no grammar answers the
    /// outer none with the text never asked, and a path under a grammar asks exactly once and
    /// hands back the very text it was given beside the symbols extracted from it.
    #[test]
    fn extracted_asks_for_the_text_only_once_a_grammar_resolves() {
        let asked = std::cell::Cell::new(0_u32);
        let source = || {
            asked.set(asked.get() + 1);
            Some(String::from("fn one() {}\n"))
        };

        assert_eq!(extracted("notes.txt", source, None), None);
        assert_eq!(asked.get(), 0, "no grammar resolves, so no text is asked");

        let (text, symbols) = extracted("a.rs", source, None)
            .expect("a grammar resolves for a.rs")
            .expect("the source answers a text");
        assert_eq!(asked.get(), 1, "the text is asked exactly once");
        assert_eq!(text, "fn one() {}\n");
        let symbols = symbols.expect("the handed text extracts");
        assert_eq!(symbols.lang, Lang::Rust);
        let defs: Vec<(&str, Kind, u32)> = symbols
            .defs
            .iter()
            .map(|d| (d.name.as_str(), d.kind, d.line))
            .collect();
        assert_eq!(defs, [("one", Kind::Function, 1)]);
    }
}
