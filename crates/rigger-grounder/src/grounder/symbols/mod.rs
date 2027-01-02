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

/// The `symbols` grounder (unit 4): the `Grounder` interface over the code store's view of the head,
/// ranking a definition-name match above a reference above an incidental prose mention.
/// The binary's `select_grounder` builds it over the project's code store.
pub mod grounder;

use crate::grounder::symbols::model::{Lang, SymbolIndex};
use crate::grounder::{relative_path, walk_guarded};
use std::ops::ControlFlow;
use std::path::Path;

/// Build the whole-project index over `root`: walk the tree with the SHARED scoped walk
/// (`walk_guarded`, the same walk grep and the ingests use, so they never diverge on
/// which files count), and for each file whose extension the registry resolves, read it and
/// extract its symbols under its normalized relative path. A file whose extension is unregistered
/// is skipped without being read; a file that cannot be read or fails to extract contributes no
/// entry; a parse that recovers to no symbols contributes an empty one. None of them crashes the
/// walk. `override_lang` forces one language for every file (the `--language` override); `None`
/// auto-detects per extension.
pub fn build_index(root: &str, override_lang: Option<Lang>) -> SymbolIndex {
    let mut idx = SymbolIndex::default();
    let _ = walk_guarded(Path::new(root), &mut |path| {
        let rel = relative_path(Path::new(root), path);
        index_one_file(root, &rel, &mut idx, override_lang);
        ControlFlow::Continue(())
    });
    idx
}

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

/// Extract the single file at relative path `rel` (under `root`) into `idx`, keyed by `rel`, if
/// the registry resolves a grammar for it. This is the ONE per-file indexing authority of the
/// whole-tree `build_index`. The file is read only once a grammar resolves, and its symbols are
/// [`extracted`] from that text.
///
/// The miss arms keep the index equal to what a fresh `build_index` over the current tree holds,
/// and none of them crashes the walk:
/// - an UNRESOLVED extension leaves `idx` untouched and the file unread, whether or not it could
///   be read - a fresh build never indexes such a file;
/// - under a grammar, a file that can no longer be READ (deleted, unreadable or not UTF-8) or that
///   fails to EXTRACT (a tags-query failure) has its entry REMOVED via
///   [`SymbolIndex::remove_file`];
/// - a parse that recovers to NO symbols still returns `Ok` and INSERTS an empty entry (replacing
///   any prior one).
pub fn index_one_file(root: &str, rel: &str, idx: &mut SymbolIndex, override_lang: Option<Lang>) {
    let read = || std::fs::read_to_string(Path::new(root).join(rel)).ok();
    match extracted(rel, read, override_lang) {
        None => {}
        Some(Some((_, Ok(fs)))) => idx.insert_file(rel.to_string(), fs),
        Some(None | Some((_, Err(_)))) => idx.remove_file(rel),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grounder::symbols::model::{Def, Kind};

    /// Every definition named `name` across `idx` - the tests' observer of what an index holds.
    fn defs_named<'a>(idx: &'a SymbolIndex, name: &str) -> Vec<&'a Def> {
        idx.files()
            .values()
            .flat_map(|f| f.defs.iter())
            .filter(|d| d.name == name)
            .collect()
    }

    #[test]
    fn indexing_a_file_again_replaces_only_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn one() {}\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "fn two() {}\n").unwrap();
        let mut idx = build_index(root, None);
        // Change only a.rs; index just that file again.
        std::fs::write(dir.path().join("a.rs"), "fn oneprime() {}\n").unwrap();
        index_one_file(root, "a.rs", &mut idx, None);
        assert_eq!(defs_named(&idx, "oneprime").len(), 1); // a.rs's new symbol is in
        assert!(defs_named(&idx, "one").is_empty()); // a.rs's old symbol is gone (entry replaced)
        assert_eq!(defs_named(&idx, "two").len(), 1); // b.rs untouched
    }

    #[test]
    fn indexing_a_deleted_file_removes_its_symbols_and_equals_a_fresh_build() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn gone_symbol() {}\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "fn kept_symbol() {}\n").unwrap();
        let mut idx = build_index(root, None);
        assert_eq!(defs_named(&idx, "gone_symbol").len(), 1);

        // Delete a.rs, then index JUST it again. The gone file's stale symbols must be PURGED,
        // not left describing a file that no longer exists.
        std::fs::remove_file(dir.path().join("a.rs")).unwrap();
        index_one_file(root, "a.rs", &mut idx, None);

        // The deleted file's symbol is gone and its entry is dropped; the untouched file stands.
        assert!(defs_named(&idx, "gone_symbol").is_empty());
        assert!(!idx.files().contains_key("a.rs"));
        assert_eq!(defs_named(&idx, "kept_symbol").len(), 1);

        // The incremental index over the deletion EQUALS a fresh whole-tree build over the
        // surviving tree (which never visits the gone file either).
        let fresh = build_index(root, None);
        assert_eq!(idx, fresh);
    }

    /// A path no grammar resolves is left alone without its file being asked for: an entry the
    /// index holds for it stands whether the file reads or cannot be read at all.
    #[test]
    fn an_entry_under_no_grammar_stands_whether_or_not_its_file_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "fn in_prose() {}\n").unwrap();
        // Indexed under a forced language, as a `--language` override indexes it.
        let mut idx = SymbolIndex::default();
        index_one_file(root, "notes.txt", &mut idx, Some(Lang::Rust));
        let forced = idx.clone();
        assert_eq!(defs_named(&idx, "in_prose").len(), 1);

        index_one_file(root, "notes.txt", &mut idx, None);
        assert_eq!(idx, forced, "a file no grammar resolves is untouched");

        // A directory at the path cannot be read as text under any uid.
        std::fs::remove_file(dir.path().join("notes.txt")).unwrap();
        std::fs::create_dir(dir.path().join("notes.txt")).unwrap();
        index_one_file(root, "notes.txt", &mut idx, None);
        assert_eq!(
            idx, forced,
            "no grammar resolves, so the unreadable path is never asked for"
        );

        // The same unreadable path under a grammar has its entry removed.
        index_one_file(root, "notes.txt", &mut idx, Some(Lang::Rust));
        assert_eq!(
            idx,
            SymbolIndex::default(),
            "an unreadable file's entry goes once a grammar resolves"
        );
    }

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

    #[test]
    fn build_index_walks_the_tree_and_skips_unparseable_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn parse() {}\n").unwrap();
        // Unregistered extension -> skipped entirely.
        std::fs::write(dir.path().join("b.txt"), "not code\n").unwrap();
        // Malformed source -> tree-sitter recovers to partial/empty symbols, never a crash.
        std::fs::write(dir.path().join("c.rs"), "fn (((").unwrap();
        let idx = build_index(dir.path().to_str().unwrap(), None);
        // The parseable file's definition is indexed with its kind.
        assert!(defs_named(&idx, "parse")
            .iter()
            .any(|d| d.kind == Kind::Function));
        assert!(idx.files().contains_key("a.rs"));
        // The unregistered file is never indexed.
        assert!(!idx.files().contains_key("b.txt"));
    }
}
