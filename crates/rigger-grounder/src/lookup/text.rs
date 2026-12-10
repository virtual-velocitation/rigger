//! The live text half: every term searched for literally, with ripgrep's smart case, in every
//! file the caller's tree source lists for a text scan ([`TreeSource::text_files`]), read where it
//! stands in the working tree. A listed path whose file has left the tree, or that reaches it
//! through a symlink, is passed over; one it cannot search whole, binary or unreadable, is
//! counted. Nothing is indexed, so the answer is always the tree's bytes as they stand.
//!
//! [`TreeSource::text_files`]: rigger_domain::code_view::TreeSource::text_files

use std::io::ErrorKind;
use std::path::Path;

use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};

use super::budget::{TEXT_PER_FILE, TEXT_TOTAL};

/// One matching line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextHit {
    /// The file, relative to the tree's root, `/`-separated.
    pub file: String,
    /// The 1-based line number.
    pub line: u64,
    /// The line, its line ending removed.
    pub text: String,
}

/// One term's matches: the lines kept, at most [`TEXT_PER_FILE`] per file and [`TEXT_TOTAL`] in
/// all, and how many lines matched in all.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct TermText {
    pub hits: Vec<TextHit>,
    pub matched: usize,
}

/// A scan's answer: each term's matches, in the order of the terms, and how many listed files
/// it could not search whole.
#[derive(Default)]
pub(crate) struct Scanned {
    pub terms: Vec<TermText>,
    /// The files whose search the searcher reported stopped at a NUL byte, each counted once.
    pub binary: usize,
    /// The listed paths present as no regular file, or whose check or read failed other than by
    /// their leaving the tree.
    pub unreadable: usize,
}

/// What reading one listed path under the root found.
enum Listed {
    /// The bytes of its regular file.
    Read(Vec<u8>),
    /// Present as no regular file, or its check or read failed other than by its leaving the
    /// tree.
    Unreadable,
    /// It left the tree after the listing, or lies behind a symlink.
    PassedOver,
}

/// Scan `files`, each `/`-separated and relative to `root`, in their order, once for every term
/// of `terms`, answering each term's matches in the order of `terms` and the counts of files not
/// searched whole. A file that is gone or lies behind a symlink is passed over uncounted. One
/// present as no regular file, or whose check or read fails other than by its leaving the tree,
/// counts unreadable. One whose search a term stopped at a NUL byte counts binary once, keeping
/// the lines it answered before the stop. Fails only when a term cannot be turned into a literal
/// matcher.
pub(crate) fn scan(root: &Path, files: &[String], terms: &[&str]) -> Result<Scanned, String> {
    let matchers = terms
        .iter()
        .map(|term| literal(term))
        .collect::<Result<Vec<_>, _>>()?;
    let mut scanned = Scanned {
        terms: terms.iter().map(|_| TermText::default()).collect(),
        ..Scanned::default()
    };
    let mut searcher = SearcherBuilder::new()
        .line_number(true)
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .build();
    for file in files {
        let bytes = match read_listed(root, file) {
            Listed::Read(bytes) => bytes,
            Listed::Unreadable => {
                scanned.unreadable += 1;
                continue;
            }
            Listed::PassedOver => continue,
        };
        let mut binary = false;
        for (matcher, term) in matchers.iter().zip(scanned.terms.iter_mut()) {
            binary |= search_file(&mut searcher, matcher, &bytes, file, term);
        }
        scanned.binary += usize::from(binary);
    }
    Ok(scanned)
}

/// Read the listed `file` under `root`, each component checked from the top down: passed over
/// when a component is a symlink or the path left the tree, unreadable when the last component
/// is no regular file or the read fails otherwise.
fn read_listed(root: &Path, file: &str) -> Listed {
    let mut path = root.to_path_buf();
    let mut regular = false;
    for part in file.split('/') {
        path.push(part);
        let kind = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta.file_type(),
            Err(err) => return failed(&err),
        };
        if kind.is_symlink() {
            return Listed::PassedOver;
        }
        regular = kind.is_file();
    }
    if !regular {
        return Listed::Unreadable;
    }
    std::fs::read(&path).map_or_else(|err| failed(&err), Listed::Read)
}

/// A failed check or read of a listed path: passed over when the path left the tree (it or an
/// ancestor is gone, or an ancestor is no directory), else unreadable.
fn failed(err: &std::io::Error) -> Listed {
    match err.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => Listed::PassedOver,
        _ => Listed::Unreadable,
    }
}

/// The literal matcher for `term`, case-insensitive unless the term holds an uppercase letter
/// (ripgrep's smart case).
fn literal(term: &str) -> Result<RegexMatcher, String> {
    RegexMatcherBuilder::new()
        .case_smart(true)
        .fixed_strings(true)
        .build(term)
        .map_err(|e| format!("the term {term:?} is no literal pattern: {e}"))
}

/// A sink handing each match to its [`Lossy`] closure and recording whether the searcher
/// reported binary data, which under [`BinaryDetection::quit`] ends the search there.
struct Matches<F: FnMut(u64, &str) -> Result<bool, std::io::Error>> {
    lossy: Lossy<F>,
    binary: bool,
}

impl<F> Sink for Matches<F>
where
    F: FnMut(u64, &str) -> Result<bool, std::io::Error>,
{
    type Error = std::io::Error;

    fn matched(&mut self, searcher: &Searcher, found: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.lossy.matched(searcher, found)
    }

    fn binary_data(&mut self, _searcher: &Searcher, _offset: u64) -> Result<bool, Self::Error> {
        self.binary = true;
        Ok(true)
    }
}

/// Record `bytes`'s matches of `matcher` into `term`: every match counted, at most
/// [`TEXT_PER_FILE`] of this file's kept while the term keeps fewer than [`TEXT_TOTAL`]. Answers
/// whether the searcher reported binary data, so the search stopped at a NUL byte.
fn search_file(
    searcher: &mut Searcher,
    matcher: &RegexMatcher,
    bytes: &[u8],
    file: &str,
    term: &mut TermText,
) -> bool {
    let mut kept_here = 0;
    let mut sink = Matches {
        lossy: Lossy(|line, text: &str| {
            term.matched += 1;
            if kept_here < TEXT_PER_FILE && term.hits.len() < TEXT_TOTAL {
                kept_here += 1;
                term.hits.push(TextHit {
                    file: file.to_string(),
                    line,
                    text: text.trim_end_matches(['\n', '\r']).to_string(),
                });
            }
            Ok(true)
        }),
        binary: false,
    };
    let _ = searcher.search_slice(matcher, bytes, &mut sink);
    sink.binary
}

/// `path` relative to `root`, `/`-separated on every platform.
pub(crate) fn relative(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
